//! Paths a build bakes into its files: an XS module's link to a shared library of another
//! artifact (Mach-O install names, ELF rpaths, libtool's .la files), rewritten for where the
//! files end up.

use super::*;

/// After an artifact's files went into `layout` (by rollout, or the dist's own `make
/// install`): libtool archives and the install names / RUNPATHs of XS modules that name the
/// artifact repository name the lib instead.
pub fn relink_installed(dir: &Path, layout: &Layout, files: &[PathBuf]) {
    let manifest = Manifest::read(dir).unwrap_or_else(|| Manifest::scan(dir));
    relink(dir, &manifest, layout, files);
}

pub(super) fn relink(dir: &Path, manifest: &Manifest, layout: &Layout, files: &[PathBuf]) {
    if !cfg!(any(target_os = "macos", target_os = "linux")) {
        return;
    }
    let Some(store) = dir.parent().and_then(Path::parent).and_then(Path::parent) else { return };
    let to_dir = blib_targets(manifest, layout);
    // libtool archives: artifact paths in them become the lib's, as cpanm's are
    for f in files.iter().filter(|f| f.extension().is_some_and(|e| e == "la")) {
        rewrite_la(f, &|p: &str| {
            let rest = Path::new(p).strip_prefix(store).ok()?;
            let parts: Vec<_> = rest.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect();
            let i = parts.iter().position(|c| c == "blib")?;
            let target = to_dir(parts.get(i + 1)?)?.join(parts[i + 2..].iter().collect::<PathBuf>());
            let target = std::path::absolute(&target).ok()?;
            target.exists().then(|| target.display().to_string())
        });
    }
    // where a rolled-out file is in the artifact
    let src_of = |f: &Path| -> Option<PathBuf> {
        ["arch", "lib", "script", "bin"].into_iter().find_map(|d| {
            let to = to_dir(d)?;
            let s = dir.join("blib").join(d).join(f.strip_prefix(&to).ok()?);
            s.exists().then_some(s)
        })
    };
    for f in files.iter().filter(|f| may_be_macho(f)) {
        if cfg!(target_os = "macos") {
            relink_macho(f, store, &to_dir);
        } else {
            relink_elf(f, src_of(f).as_deref(), store, &to_dir);
        }
    }
}

/// Files that can't be Mach-O or ELF binaries, by extension, so the rollout doesn't open each
/// one. A versioned shared library (libtickit.so.3) ends in what looks like a man section.
pub(super) fn may_be_macho(file: &Path) -> bool {
    file.file_name().is_some_and(|n| n.to_string_lossy().contains(".so."))
        || !matches!(
        file.extension().and_then(|e| e.to_str()),
        Some("pm" | "pod" | "pl" | "PL" | "pmc" | "h" | "json" | "yml" | "yaml" | "txt" | "packlist" | "ix" | "al" | "t" | "html" | "css" | "js" | "xml" | "tt" | "3pm" | "1" | "3")
    )
}

/// A rolled-out XS module can point into the artifact repository for a shared library another dist
/// built, Alien:: ones mostly (an rpath to Alien-TidyHTML5's blib, Carmel #61), and then
/// breaks once the copy moves to a host without the artifact repository. Such paths are rewritten to
/// @loader_path-relative ones into the same layout (where that dist is rolled out too),
/// and the file is signed again (arm64 refuses unsigned code). Best effort: without
/// otool/install_name_tool it stays as it was.
pub(super) fn relink_macho(file: &Path, store: &Path, to_dir: &dyn Fn(&str) -> Option<PathBuf>) {
    use std::io::Read;
    let mut magic = [0u8; 4];
    if file.is_symlink() || std::fs::File::open(file).and_then(|mut f| f.read_exact(&mut magic)).is_err() {
        return;
    }
    if !matches!(magic, [0xcf, 0xfa, 0xed, 0xfe] | [0xca, 0xfe, 0xba, 0xbe] | [0xce, 0xfa, 0xed, 0xfe]) {
        return;
    }
    let Some(dir) = file.parent() else { return };
    let map = |p: &str| rolled_out(p, store, to_dir, dir).map(|r| format!("@loader_path/{}", r.display()));
    let id = |p: &str| Path::new(p).starts_with(store).then(|| format!("@rpath/{}", Path::new(p).file_name().unwrap_or_default().to_string_lossy()));
    edit_macho(file, &store.to_string_lossy(), &map, &id);
}

/// Change a Mach-O file's load commands that name a path containing `needle`: LC_RPATH and
/// the LC_*_DYLIB loads through `map`, its own LC_ID_DYLIB through `id` (None keeps one),
/// with install_name_tool, then re-sign it ad hoc.
pub(super) fn edit_macho(file: &Path, needle: &str, map: &dyn Fn(&str) -> Option<String>, id: &dyn Fn(&str) -> Option<String>) {
    let Ok(bytes) = std::fs::read(file) else { return };
    let macho = matches!(bytes.get(..4), Some([0xcf, 0xfa, 0xed, 0xfe] | [0xca, 0xfe, 0xba, 0xbe] | [0xce, 0xfa, 0xed, 0xfe]));
    if !macho || !bytes.windows(needle.len()).any(|w| w == needle.as_bytes()) {
        return;
    }
    let Ok(out) = std::process::Command::new("otool").arg("-l").arg(file).output() else { return };
    let text = String::from_utf8_lossy(&out.stdout);
    let mut args: Vec<String> = vec![];
    let mut cmd = "";
    for line in text.lines().map(str::trim) {
        if let Some(c) = line.strip_prefix("cmd ") {
            cmd = c;
        } else if let Some(v) = line.strip_prefix("path ").or_else(|| line.strip_prefix("name ")) {
            let p = v.rsplit_once(" (offset").map_or(v, |(p, _)| p);
            if cmd == "LC_ID_DYLIB" {
                if let Some(new) = id(p) {
                    args.extend(["-id".into(), new]);
                }
            } else if let Some(new) = map(p) {
                match cmd {
                    "LC_RPATH" => args.extend(["-rpath".into(), p.into(), new]),
                    "LC_LOAD_DYLIB" | "LC_LOAD_WEAK_DYLIB" | "LC_REEXPORT_DYLIB" => args.extend(["-change".into(), p.into(), new]),
                    _ => {}
                }
            }
        }
    }
    if args.is_empty() {
        return;
    }
    let quiet = |c: &mut std::process::Command| c.stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).status().is_ok_and(|s| s.success());
    if quiet(std::process::Command::new("install_name_tool").args(&args).arg(file)) {
        quiet(std::process::Command::new("codesign").args(["-f", "-s", "-"]).arg(file));
        crate::trace::mark(|| format!("relinked {}", file.display()));
    }
}

/// Rewrite the paths in a libtool archive (.la): its `libdir` and the libraries and `-L`
/// dirs in `dependency_libs`, through `map` (None keeps a path). Written only on a change.
pub fn rewrite_la(file: &Path, map: &dyn Fn(&str) -> Option<String>) {
    let Ok(text) = std::fs::read_to_string(file) else { return };
    let mut changed = false;
    let out: Vec<String> = text
        .lines()
        .map(|line| {
            let field = |key: &str| line.strip_prefix(key).and_then(|v| v.strip_prefix('\'')).and_then(|v| v.strip_suffix('\''));
            if let Some(v) = field("libdir=") {
                if let Some(n) = map(v) {
                    changed = true;
                    return format!("libdir='{}'", trim_slash(&n));
                }
            } else if let Some(v) = field("dependency_libs=") {
                let toks: Vec<String> = v
                    .split(' ')
                    .map(|t| {
                        let (pre, path) = t.strip_prefix("-L").map_or(("", t), |p| ("-L", p));
                        match (path.starts_with('/'), map(path).map(|n| trim_slash(&n))) {
                            (true, Some(n)) => {
                                changed = true;
                                format!("{pre}{n}")
                            }
                            _ => t.to_string(),
                        }
                    })
                    .collect();
                return format!("dependency_libs='{}'", toks.join(" "));
            }
            line.to_string()
        })
        .collect();
    if changed {
        let mut body = out.join("\n");
        if text.ends_with('\n') {
            body.push('\n');
        }
        let _ = crate::atomic::rewrite(file, body);
    }
}

/// A path without the trailing '/' that joining an empty one leaves, and with no `//`
pub(super) fn trim_slash(p: &str) -> String {
    let mut s = p.to_string();
    while s.contains("//") {
        s = s.replace("//", "/");
    }
    if s.len() > 1 { s.trim_end_matches('/').to_string() } else { s }
}

/// A fresh artifact names the lib it was built for (INSTALL_BASE, caravan's staging lib, which
/// is never filled): libtool writes it as the libdir of its .la files and the install name
/// of its shared libraries, and the libraries linked against them load them from there; its
/// .la files, and on Linux the RUNPATH of an XS module linked against an Alien library (Tickit.so
/// against libtickit), also name the dependencies' work dirs. Nothing is there later, so the
/// next link fails, or the module doesn't load. Point them into the artifact repository: a
/// path under `staging_arch` to this artifact's blib/arch when it has it, else to the closure
/// artifact that has it; a dir that resolves into an artifact (a work dir left as a symlink to
/// the artifact repository) to where it resolves. An ELF RUNPATH entry is rewritten in place, so it gets the
/// shorter of an `$ORIGIN`-relative path and the artifact repository path. Rollout then makes them the lib's.
pub fn fix_staging_paths(artifact: &Path, staging_arch: &Path, closure: &[PathBuf]) {
    let arch = artifact.join("blib/arch");
    let mut files = vec![];
    walk_files(&arch, &mut files);
    let (las, others): (Vec<PathBuf>, Vec<PathBuf>) = files.into_iter().partition(|f| f.extension().is_some_and(|e| e == "la"));
    let in_staging = |p: &str| -> Option<String> {
        let rel = Path::new(p).strip_prefix(staging_arch).ok()?;
        let own = arch.join(rel);
        if own.exists() {
            return Some(own.display().to_string());
        }
        closure.iter().map(|c| c.join("blib/arch").join(rel)).find(|c| c.exists()).map(|c| c.display().to_string())
    };
    if cfg!(target_os = "macos") {
        let needle = staging_arch.to_string_lossy();
        for f in others.iter().filter(|f| may_be_macho(f) && !f.is_symlink()) {
            // a library's own install name is where it is in the artifact repository
            let id = |p: &str| Path::new(p).strip_prefix(staging_arch).ok().map(|_| f.display().to_string());
            edit_macho(f, &needle, &in_staging, &id);
        }
    }
    let map = |p: &str| -> Option<String> {
        let path = Path::new(p);
        if path.starts_with(staging_arch) {
            return in_staging(p);
        }
        let real = std::fs::canonicalize(path).ok()?;
        (real != path && closure.iter().chain(std::iter::once(&artifact.to_path_buf())).any(|c| real.starts_with(c))).then(|| real.display().to_string())
    };
    if cfg!(target_os = "linux") {
        // the shorter of the relative and the artifact repository path, so it more likely fits
        for f in others.iter().filter(|f| may_be_macho(f) && !f.is_symlink()) {
            let Some(dir) = f.parent().and_then(|d| std::fs::canonicalize(d).ok()) else { continue };
            let rel = |p: &str| -> Option<String> {
                let target = std::fs::canonicalize(map(p)?).ok()?;
                let relative = format!("$ORIGIN/{}", relative_path(&dir, &target).display());
                let absolute = target.display().to_string();
                Some(if absolute.len() < relative.len() { absolute } else { relative })
            };
            edit_elf(f, &rel);
        }
    }
    for la in &las {
        rewrite_la(la, &map);
    }
}

/// An artifact path's rolled-out location (<builds>/<AUTHOR>/<Dist>/blib/<d>/REST -> to_dir(d)/REST),
/// relative to `dir`. The library's dist may not be rolled out: Alien:: dists are often
/// configure-time requirements only, yet their shared libraries are loaded at run time, so
/// it's copied there then.
pub(super) fn rolled_out(p: &str, store: &Path, to_dir: &dyn Fn(&str) -> Option<PathBuf>, dir: &Path) -> Option<PathBuf> {
    let rest = Path::new(p).strip_prefix(store).ok()?;
    let parts: Vec<_> = rest.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect();
    let i = parts.iter().position(|c| c == "blib")?;
    let target = to_dir(parts.get(i + 1)?)?.join(parts[i + 2..].iter().collect::<PathBuf>());
    let (dir, target) = (std::path::absolute(dir).ok()?, std::path::absolute(&target).ok()?);
    if !target.exists() && std::fs::symlink_metadata(&target).is_err() {
        let src = Path::new(p);
        if src.is_dir() {
            let _ = copy_tree(src, &target);
        } else if let Some(parent) = target.parent() {
            let _ = std::fs::create_dir_all(parent);
            let _ = copy_tree_file(src, &target);
        }
    }
    Some(relative_path(&dir, &target))
}

/// Linux's side of relink_macho: an ELF's DT_RUNPATH / DT_RPATH entries into the artifact repository become
/// `$ORIGIN`-relative ones into the layout, written in place (padded with NULs) when they fit,
/// which they do unless the rollout is deeper than the artifact repository. An entry is into the artifact repository when
/// it's an artifact repository path, a `$ORIGIN`-relative one (fix_staging_paths writes those), resolved from
/// `src`, the file's own place in the artifact repository, or a work dir that resolves into the artifact repository.
pub(super) fn relink_elf(file: &Path, src: Option<&Path>, store: &Path, to_dir: &dyn Fn(&str) -> Option<PathBuf>) {
    let Some(dir) = file.parent() else { return };
    let real_store = std::fs::canonicalize(store).ok();
    let map = |e: &str| -> Option<String> {
        let p = match e.strip_prefix("$ORIGIN") {
            Some(rest) => normalize_path(&src?.parent()?.join(rest.trim_start_matches('/'))),
            None if Path::new(e).starts_with(store) => PathBuf::from(e),
            None if e.starts_with('/') => {
                let real = std::fs::canonicalize(e).ok()?;
                store.join(real.strip_prefix(real_store.as_ref()?).ok()?)
            }
            None => return None,
        };
        rolled_out(&p.to_string_lossy(), store, to_dir, dir).map(|r| format!("$ORIGIN/{}", r.display()))
    };
    edit_elf(file, &map);
}

/// Rewrite an ELF file's DT_RUNPATH / DT_RPATH entries through `map` (None keeps one), in
/// place, into a fresh file so a hard link elsewhere keeps its bytes. 64-bit little-endian
/// ELF only; anything else stays as it was.
pub(super) fn edit_elf(file: &Path, map: &dyn Fn(&str) -> Option<String>) {
    if file.is_symlink() {
        return;
    }
    let Ok(mut bytes) = std::fs::read(file) else { return };
    if bytes.len() < 64 || bytes[..4] != [0x7f, b'E', b'L', b'F'] {
        return;
    }
    let edits = elf_rpath_edits(&bytes, map);
    if edits.is_empty() {
        return;
    }
    for (off, new) in edits {
        bytes[off..off + new.len()].copy_from_slice(&new);
    }
    if crate::atomic::rewrite(file, &bytes).is_ok() {
        crate::trace::mark(|| format!("relinked {}", file.display()));
    }
}

/// The in-place edits that rewrite `bytes`' DT_RUNPATH / DT_RPATH strings: (offset, new bytes,
/// as long as the old string, NUL-padded). An entry `map` returns None for is kept; a string
/// that would grow is left alone.
pub(super) fn elf_rpath_edits(bytes: &[u8], map: &dyn Fn(&str) -> Option<String>) -> Vec<(usize, Vec<u8>)> {
    // ELFCLASS64, little-endian
    if bytes.len() < 64 || bytes[4] != 2 || bytes[5] != 1 {
        return vec![];
    }
    let u16_at = |o: usize| bytes.get(o..o + 2).map(|b| u16::from_le_bytes([b[0], b[1]]) as usize);
    let u32_at = |o: usize| bytes.get(o..o + 4).map(|b| u32::from_le_bytes(b.try_into().unwrap()));
    let u64_at = |o: usize| bytes.get(o..o + 8).map(|b| u64::from_le_bytes(b.try_into().unwrap()) as usize);
    let (Some(phoff), Some(phentsize), Some(phnum)) = (u64_at(0x20), u16_at(0x36), u16_at(0x38)) else { return vec![] };
    // (vaddr, offset, filesz) of each PT_LOAD; the PT_DYNAMIC segment's file range
    let mut loads = vec![];
    let mut dynamic = None;
    for i in 0..phnum {
        let ph = phoff + i * phentsize;
        let (Some(ty), Some(off), Some(vaddr), Some(filesz)) = (u32_at(ph), u64_at(ph + 8), u64_at(ph + 16), u64_at(ph + 32)) else { return vec![] };
        match ty {
            1 => loads.push((vaddr, off, filesz)),
            2 => dynamic = Some((off, filesz)),
            _ => {}
        }
    }
    let Some((doff, dsize)) = dynamic else { return vec![] };
    let mut strtab = None;
    let mut paths = vec![];
    for e in (doff..doff + dsize).step_by(16) {
        let (Some(tag), Some(val)) = (u64_at(e), u64_at(e + 8)) else { break };
        match tag {
            0 => break,
            5 => strtab = Some(val),
            15 | 29 => paths.push(val),
            _ => {}
        }
    }
    let Some(strtab) = strtab.and_then(|a| loads.iter().find(|(v, _, n)| a >= *v && a < v + n).map(|(v, o, _)| a - v + o)) else { return vec![] };
    let mut out = vec![];
    for p in paths {
        let start = strtab + p;
        let Some(len) = bytes.get(start..).and_then(|b| b.iter().position(|&c| c == 0)) else { continue };
        let Ok(old) = std::str::from_utf8(&bytes[start..start + len]) else { continue };
        let new = old.split(':').map(|e| map(e).unwrap_or_else(|| e.to_string())).collect::<Vec<_>>().join(":");
        if new == old || new.len() > len {
            continue;
        }
        let mut b = new.into_bytes();
        b.resize(len, 0);
        out.push((start, b));
    }
    out
}

// ELF files and libtool's .la files are Unix's
#[cfg(all(test, unix))]
mod elf_tests {
    use super::elf_rpath_edits;

    /// A minimal ELF64 LE: one PT_LOAD over the whole file, a PT_DYNAMIC with DT_STRTAB and
    /// DT_RUNPATH, and the string table
    fn tiny_elf(runpath: &str) -> (Vec<u8>, usize) {
        let mut b = vec![0u8; 0x400];
        b[..4].copy_from_slice(b"\x7fELF");
        b[4] = 2;
        b[5] = 1;
        b[0x20..0x28].copy_from_slice(&64u64.to_le_bytes());
        b[0x36..0x38].copy_from_slice(&56u16.to_le_bytes());
        b[0x38..0x3a].copy_from_slice(&2u16.to_le_bytes());
        let ph = |b: &mut Vec<u8>, at: usize, ty: u32, off: u64, vaddr: u64, size: u64| {
            b[at..at + 4].copy_from_slice(&ty.to_le_bytes());
            b[at + 8..at + 16].copy_from_slice(&off.to_le_bytes());
            b[at + 16..at + 24].copy_from_slice(&vaddr.to_le_bytes());
            b[at + 32..at + 40].copy_from_slice(&size.to_le_bytes());
        };
        // loaded at 0x1000: vaddr = offset + 0x1000
        ph(&mut b, 64, 1, 0, 0x1000, 0x400);
        ph(&mut b, 120, 2, 0x100, 0x1100, 48);
        let ent = |b: &mut Vec<u8>, at: usize, tag: u64, val: u64| {
            b[at..at + 8].copy_from_slice(&tag.to_le_bytes());
            b[at + 8..at + 16].copy_from_slice(&val.to_le_bytes());
        };
        ent(&mut b, 0x100, 5, 0x1180);
        ent(&mut b, 0x110, 29, 1);
        b[0x181..0x181 + runpath.len()].copy_from_slice(runpath.as_bytes());
        (b, 0x181)
    }

    #[test]
    fn runpath() {
        let old = "/store/builds/A/Alien-X-1/blib/arch/auto/share/dist/Alien-X/lib:/usr/lib";
        let (b, at) = tiny_elf(old);
        let map = |p: &str| p.starts_with("/store/").then(|| "$ORIGIN/../../share/lib".to_string());
        let edits = elf_rpath_edits(&b, &map);
        assert_eq!(edits.len(), 1);
        let (off, new) = &edits[0];
        assert_eq!(*off, at);
        assert_eq!(new.len(), old.len(), "rewritten in place");
        assert_eq!(std::str::from_utf8(&new[..new.iter().position(|&c| c == 0).unwrap()]).unwrap(), "$ORIGIN/../../share/lib:/usr/lib");
        // nothing into the artifact repository, or a longer string: no edit
        assert!(elf_rpath_edits(&tiny_elf("/usr/lib").0, &map).is_empty());
        assert!(elf_rpath_edits(&tiny_elf("/store/x").0, &|_| Some("x".repeat(40))).is_empty());
        // not ELF64 LE
        let mut be = b.clone();
        be[5] = 2;
        assert!(elf_rpath_edits(&be, &map).is_empty());
    }

    fn runpath_of(file: &std::path::Path) -> String {
        let b = std::fs::read(file).unwrap();
        let s = &b[0x181..];
        String::from_utf8(s[..s.iter().position(|&c| c == 0).unwrap()].to_vec()).unwrap()
    }

    /// An XS module linked against an Alien library names the Alien's work dir (a symlink into
    /// the artifact repository) in its RUNPATH: import makes it `$ORIGIN`-relative into the artifact repository,
    /// and rollout makes that relative into the layout.
    #[test]
    fn runpath_through_a_work_dir() {
        use std::path::Path;
        let t = std::env::temp_dir().join(format!("be-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&t);
        let (store, staging) = (t.join("s"), t.join("tmp/install-1/arch"));
        let (alien, xs) = (store.join("A/Alien-L-1"), store.join("A/Mod-1"));
        std::fs::create_dir_all(alien.join("blib/arch")).unwrap();
        std::fs::create_dir_all(xs.join("blib/arch/auto/Mod")).unwrap();
        std::fs::create_dir_all(t.join("w/1798159005.3839480/.unpack-Alien-L-1.tar.gz")).unwrap();
        crate::platform::symlink(&alien, t.join("w/1798159005.3839480/.unpack-Alien-L-1.tar.gz/Alien-L-1")).unwrap();
        let so = xs.join("blib/arch/auto/Mod/Mod.so");
        let work = t.join("w/1798159005.3839480/.unpack-Alien-L-1.tar.gz/Alien-L-1/blib/arch").display().to_string();
        std::fs::write(&so, tiny_elf(&format!("{work}:/usr/lib")).0).unwrap();
        super::fix_staging_paths(&xs, &staging, std::slice::from_ref(&alien));
        // the shorter of the two
        let (rel, abs) = ("$ORIGIN/../../../../../Alien-L-1/blib/arch".to_string(), format!("{}/blib/arch", std::fs::canonicalize(&alien).unwrap().display()));
        if cfg!(target_os = "linux") {
            assert_eq!(runpath_of(&so), format!("{}:/usr/lib", if abs.len() < rel.len() { &abs } else { &rel }));
        }
        std::fs::write(&so, tiny_elf(&format!("{rel}:/usr/lib")).0).unwrap();
        let arch = t.join("l/arch");
        std::fs::create_dir_all(arch.join("auto/Mod")).unwrap();
        let rolled = arch.join("auto/Mod/Mod.so");
        std::fs::copy(&so, &rolled).unwrap();
        let to_dir = |d: &str| (d == "arch").then(|| arch.clone());
        super::relink_elf(&rolled, Some(&so), &store, &to_dir);
        assert_eq!(runpath_of(&rolled), "$ORIGIN/../..:/usr/lib");
        // a work dir path left in an older artifact is mapped too
        std::fs::write(&rolled, tiny_elf(&work).0).unwrap();
        super::relink_elf(&rolled, Some(&so), &store, &to_dir);
        assert_eq!(runpath_of(&rolled), "$ORIGIN/../..");
        assert!(super::may_be_macho(Path::new("libtickit.so.3")) && !super::may_be_macho(Path::new("man1/ack.1")));
        let _ = std::fs::remove_dir_all(&t);
    }
}

#[cfg(all(test, unix))]
mod la_tests {
    use super::fix_staging_paths;

    #[test]
    fn la_paths_into_the_store() {
        let t = std::env::temp_dir().join(format!("caravan-la-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&t);
        let (staging, a, dep) = (t.join("tmp/install-1/lib/perl5/arch"), t.join("store/A/Alien-A-1"), t.join("store/B/Alien-B-1"));
        std::fs::create_dir_all(a.join("blib/arch")).unwrap();
        std::fs::create_dir_all(dep.join("blib/arch")).unwrap();
        std::fs::write(dep.join("blib/arch/libb.la"), "").unwrap();
        let s = staging.display();
        std::fs::write(a.join("blib/arch/liba.la"), format!("# x\ndependency_libs=' -L/nowhere {s}/libb.la -lm'\ninstalled=yes\nlibdir='{s}'\n")).unwrap();
        fix_staging_paths(&a, &staging, std::slice::from_ref(&dep));
        let out = std::fs::read_to_string(a.join("blib/arch/liba.la")).unwrap();
        assert_eq!(out, format!("# x\ndependency_libs=' -L/nowhere {}/blib/arch/libb.la -lm'\ninstalled=yes\nlibdir='{}/blib/arch'\n", dep.display(), a.display()));
        let _ = std::fs::remove_dir_all(&t);
    }
}
