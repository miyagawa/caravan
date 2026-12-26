//! Static install, for dists that opt in with `x_static_install: 1` (the CPAN static install
//! spec, as cpm and `cpanm --static-install`): blib is built from lib/, script/, share/ and
//! module-share/ without running Build.PL/Makefile.PL or make. Every other dist runs its own
//! build tool.

use crate::meta::Meta;
use std::path::{Path, PathBuf};

/// Does this dist opt in to static install? `meta` is its META.json, or its META.yml when
/// there's none (as Menlo and cpm read it)
pub fn opts_in(dir: &Path, meta: &Meta) -> bool {
    (dir.join("META.json").is_file() || dir.join("META.yml").is_file()) && meta.x_static_install == Some(1)
}

/// Why a dist isn't installed statically (for `bead debug static DIR`).
pub fn explain(dir: &Path) -> String {
    let Some((_, meta)) = crate::meta::Meta::load_first(dir, &["META.json", "META.yml"]) else { return "no META.json or META.yml".into() };
    if opts_in(dir, &meta) {
        "static: x_static_install: 1".into()
    } else {
        "no x_static_install: 1".into()
    }
}

/// MYMETA.json for a static install, as Menlo::Builder::Static writes it from the META it
/// read: META.json as is, or a META.yml's data (bead and CPAN::Meta read its meta-spec)
pub fn write_mymeta(dir: &Path) -> bool {
    if dir.join("META.json").is_file() {
        return std::fs::copy(dir.join("META.json"), dir.join("MYMETA.json")).is_ok();
    }
    let Ok(text) = std::fs::read_to_string(dir.join("META.yml")) else { return false };
    let Ok(v) = crate::meta::yaml_to_json(&text) else { return false };
    serde_json::to_string_pretty(&v).ok().is_some_and(|j| std::fs::write(dir.join("MYMETA.json"), j).is_ok())
}

fn walk_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    let mut ents: Vec<_> = rd.flatten().collect();
    ents.sort_by_key(|e| e.file_name());
    for e in ents {
        let p = e.path();
        if p.is_dir() {
            let n = e.file_name();
            if n == "CVS" || n == ".svn" || n == ".git" || n == "RCS" || n == "SCCS" {
                continue;
            }
            walk_files(&p, out);
        } else if p.is_file() {
            out.push(p);
        }
    }
}

fn copy_file(from: &Path, to: &Path) -> std::io::Result<()> {
    if let Some(p) = to.parent() {
        std::fs::create_dir_all(p)?;
    }
    let _ = std::fs::remove_file(to);
    std::fs::copy(from, to)?;
    // blib files are read-only in EUMM; keep them writable (the artifact repository copies them around)
    Ok(())
}

/// Every file under a dir, as File::Find finds them (nothing skipped), sorted
fn find_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    let mut ents: Vec<_> = rd.flatten().collect();
    ents.sort_by_key(|e| e.file_name());
    for e in ents {
        let p = e.path();
        if p.is_dir() {
            find_files(&p, out);
        } else if p.is_file() {
            out.push(p);
        }
    }
}

/// perl's -T, roughly: no NUL in the first block
fn is_text(data: &[u8]) -> bool {
    !data[..data.len().min(512)].contains(&0)
}

/// ExtUtils::Helpers' make_executable: a text file's `#!...perl` line, matched as
/// `\A#!\s*(?:/\S+/)?perl\b(.*)`, becomes `$Config{startperl}` plus the rest of the line as
/// written (`#!/usr/bin/env perl`, `#!/bin/sh` and `#!/usr/bin/perl5.36` stay); then +x.
fn fix_shebang(data: &[u8], startperl: &str) -> Option<Vec<u8>> {
    if !is_text(data) {
        return None;
    }
    let rest = data.strip_prefix(b"#!")?;
    let nl = rest.iter().position(|&b| b == b'\n').unwrap_or(rest.len());
    let line = std::str::from_utf8(&rest[..nl]).ok()?;
    let l = line.trim_start();
    let cmd_end = l.find(char::is_whitespace).unwrap_or(l.len());
    // (?:/\S+/)? then perl: the last path element of the first word, which must start "perl"
    let after = match l[..cmd_end].rfind('/') {
        Some(i) if l.starts_with('/') => &l[i + 1..cmd_end],
        Some(_) => return None,
        None => &l[..cmd_end],
    };
    let tail = after.strip_prefix("perl")?;
    // \b: perl not followed by a word character
    if tail.starts_with(|c: char| c.is_alphanumeric() || c == '_') {
        return None;
    }
    let tail_at = line.len() - l.len() + (l[..cmd_end].len() - after.len()) + 4;
    let mut out = startperl.as_bytes().to_vec();
    out.extend_from_slice(&rest[tail_at..]);
    Some(out)
}

fn install_script(from: &Path, to: &Path, startperl: &str) -> std::io::Result<()> {
    let data = std::fs::read(from)?;
    if let Some(p) = to.parent() {
        std::fs::create_dir_all(p)?;
    }
    let _ = std::fs::remove_file(to);
    std::fs::write(to, fix_shebang(&data, startperl).unwrap_or(data))?;
    use std::os::unix::fs::PermissionsExt;
    let mode = std::fs::metadata(from)?.permissions().mode();
    std::fs::set_permissions(to, std::fs::Permissions::from_mode((mode | 0o111) & 0o7777))?;
    Ok(())
}

/// Build blib/ (the `./Build build` step) as App::cpm::Builder::Static (after
/// Module::Build::Tiny 0.053) does: lib's .pm and .pod files, script/ (subdirs kept, *.pod
/// left to the man pages), share/ as the dist's share dir, module-share/ as module share
/// dirs. A dist whose modules use AutoLoader has them copied by ExtUtils::Install's
/// pm_to_blib, in perl, which autosplits them as cpm does (PER-110).
pub fn build(dir: &Path, meta: &Meta, perl: &Path, startperl: &str) -> std::io::Result<()> {
    let blib = dir.join("blib");
    let mut lib = vec![];
    find_files(&dir.join("lib"), &mut lib);
    let lib: Vec<PathBuf> = lib.into_iter().filter(|f| f.extension().is_some_and(|e| e == "pm" || e == "pod")).collect();
    let autoload = lib.iter().any(|f| f.extension().is_some_and(|e| e == "pm") && std::fs::read(f).is_ok_and(|d| d.windows(10).any(|w| w == b"AutoLoader")));
    if autoload {
        let rels: Vec<String> = lib.iter().filter_map(|f| f.strip_prefix(dir).ok()).map(|r| r.to_string_lossy().into_owned()).collect();
        let st = std::process::Command::new(perl)
            .args(["-MExtUtils::Install=pm_to_blib", "-e", r#"pm_to_blib({ map { $_ => "blib/$_" } @ARGV }, "blib/lib/auto")"#])
            .args(&rels)
            .current_dir(dir)
            .env_remove("PERL5OPT")
            .stdout(std::process::Stdio::null())
            .status()?;
        if !st.success() {
            return Err(std::io::Error::other(format!("pm_to_blib exited with {st}")));
        }
        // pm_to_blib leaves them 0444; keep blib writable like the rest (the artifact repository copies it)
        let mut made = vec![];
        find_files(&blib.join("lib"), &mut made);
        use std::os::unix::fs::PermissionsExt;
        for f in made {
            if let Ok(m) = std::fs::metadata(&f) {
                let _ = std::fs::set_permissions(&f, std::fs::Permissions::from_mode(m.permissions().mode() | 0o200));
            }
        }
    } else {
        for f in &lib {
            copy_file(f, &blib.join(f.strip_prefix(dir).unwrap()))?;
        }
    }
    let mut scripts = vec![];
    find_files(&dir.join("script"), &mut scripts);
    for s in scripts.iter().filter(|s| s.extension().is_none_or(|e| e != "pod")) {
        install_script(s, &blib.join(s.strip_prefix(dir).unwrap()), startperl)?;
    }
    for (src, dest) in [("share", blib.join("lib/auto/share/dist").join(&meta.name)), ("module-share", blib.join("lib/auto/share/module"))] {
        let src = dir.join(src);
        let mut files = vec![];
        find_files(&src, &mut files);
        for f in files {
            copy_file(&f, &dest.join(f.strip_prefix(&src).unwrap()))?;
        }
    }
    std::fs::create_dir_all(blib.join("arch"))?;
    Ok(())
}

/// cpm's contains_pod: a text file with a line starting =head, =pod or =item
fn has_pod(path: &Path) -> bool {
    let Ok(bytes) = std::fs::read(path) else { return false };
    is_text(&bytes) && String::from_utf8_lossy(&bytes).lines().any(|l| ["=head", "=pod", "=item"].iter().any(|p| l.starts_with(p)))
}

/// The man pages, as cpm's build_manpages makes them (cpanm --man-pages, or -l), from the
/// dist's own files: lib's .pm/.pod with POD become blib/libdoc/Foo::Bar.$man3ext, script's
/// (and script/*.pod) blib/bindoc/foo.$man1ext, through ExtUtils::Command::MM's pod2man (one
/// perl per section). Paths are relative to the dist, so the page titles are Foo::Bar.
pub fn manify(dir: &Path, perl: &Path, man1ext: &str, man3ext: &str) -> std::io::Result<()> {
    let blib = dir.join("blib");
    let rel = |f: &Path| f.strip_prefix(dir).unwrap().to_path_buf();
    let mut lib = vec![];
    find_files(&dir.join("lib"), &mut lib);
    let mut pairs3 = vec![];
    for f in lib.iter().filter(|f| has_pod(f)) {
        let r = f.strip_prefix(dir.join("lib")).unwrap().to_string_lossy().into_owned();
        let Some(stem) = r.strip_suffix(".pm").or_else(|| r.strip_suffix(".pod")) else { continue };
        pairs3.push((rel(f), PathBuf::from("blib/libdoc").join(format!("{}.{man3ext}", stem.replace('/', "::")))));
    }
    let mut scripts = vec![];
    find_files(&dir.join("script"), &mut scripts);
    let pairs1: Vec<(PathBuf, PathBuf)> = scripts
        .iter()
        .filter(|f| has_pod(f))
        .filter_map(|f| Some((rel(f), PathBuf::from("blib/bindoc").join(format!("{}.{man1ext}", f.file_name()?.to_string_lossy())))))
        .collect();
    for (section, pairs) in [(man3ext, pairs3), (man1ext, pairs1)] {
        if pairs.is_empty() {
            continue;
        }
        std::fs::create_dir_all(blib.join(pairs[0].1.strip_prefix("blib").unwrap()).parent().unwrap())?;
        let st = std::process::Command::new(perl)
            .args(["-MExtUtils::Command::MM", "-e", "pod2man", "--", &format!("--section={section}"), "--perm_rw=644", "-u"])
            .args(pairs.iter().flat_map(|(i, o)| [i.as_os_str(), o.as_os_str()]))
            .current_dir(dir)
            .stdout(std::process::Stdio::null())
            .status()?;
        if !st.success() {
            return Err(std::io::Error::other(format!("pod2man exited with {st}")));
        }
    }
    Ok(())
}

/// The test files, as the build tool would pick them: t/**/*.t for a Build.PL dist,
/// t/*.t for MakeMaker.
pub fn test_files(dir: &Path, recursive: bool) -> Vec<String> {
    let t = dir.join("t");
    let mut files = vec![];
    if recursive {
        walk_files(&t, &mut files);
    } else if let Ok(rd) = std::fs::read_dir(&t) {
        files = rd.flatten().map(|e| e.path()).filter(|p| p.is_file()).collect();
    }
    let mut out: Vec<String> = files
        .iter()
        .filter(|p| p.extension().map(|e| e == "t").unwrap_or(false))
        .filter_map(|p| p.strip_prefix(dir).ok().map(|r| r.to_string_lossy().into_owned()))
        .collect();
    out.sort();
    out
}

/// The `install` step: ExtUtils::Install copies blib into the install base and writes the
/// .packlist, under the main module's path as EUMM does (auto/LWP/.packlist for libwww-perl)
pub fn install(perl: &Path, dir: &Path, base: &Path, archname: &str, main_module: &str, settings: &crate::settings::Settings) -> anyhow::Result<()> {
    let packlist = base.join("lib/perl5").join(archname).join("auto").join(main_module.replace("::", "/")).join(".packlist");
    crate::store::rollout(perl, dir, base, archname, Some(packlist), settings)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shebang_as_make_executable() {
        let f = |l: &str| fix_shebang(format!("{l}\nprint 1;\n").as_bytes(), "#!/P/perl").map(|o| String::from_utf8(o).unwrap());
        assert_eq!(f("#!/usr/bin/perl -w").as_deref(), Some("#!/P/perl -w\nprint 1;\n"));
        assert_eq!(f("#!perl").as_deref(), Some("#!/P/perl\nprint 1;\n"));
        assert_eq!(f("#! /usr/local/bin/perl  -T").as_deref(), Some("#!/P/perl  -T\nprint 1;\n"));
        for l in ["#!/usr/bin/env perl", "#!/bin/sh", "#!/usr/bin/perl5.36", "#!/usr/bin/perlbrew", "print 1"] {
            assert_eq!(f(l), None, "{l}");
        }
    }
}
