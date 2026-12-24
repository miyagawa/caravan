//! Static install, for dists that opt in with `x_static_install: 1` (the CPAN static install
//! spec, as cpm and `cpanm --static-install`): blib is built from lib/, script/ and share/
//! without running Build.PL/Makefile.PL or make. Every other dist runs its own build tool.

use crate::meta::Meta;
use std::path::{Path, PathBuf};

/// Does this dist opt in to static install?
pub fn opts_in(dir: &Path, meta: &Meta) -> bool {
    dir.join("META.json").is_file() && meta.x_static_install == Some(1)
}

/// `::XS` modules a dynamic Makefile.PL adds to its prereqs when it can build XS:
/// `requires('Foo::XS'`, `runtime_requires('Foo::XS'` (Module::Install style helpers) and
/// `{PREREQ_PM}{'Foo::XS'}` (JSON::MaybeXS, Package::Stash, Ref::Util). A guess, for starting
/// them early: what gets installed still follows MYMETA.
pub fn xs_promotions(makefile_pl: &str) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    for line in code_lines(makefile_pl) {
        let mut rest = line;
        while let Some(i) = rest.find(['\'', '"']) {
            let q = rest.as_bytes()[i] as char;
            let before = rest[..i].trim_end();
            let after = &rest[i + 1..];
            let Some(end) = after.find(q) else { break };
            let name = &after[..end];
            rest = &after[end + 1..];
            // requires / runtime_requires, not test_requires / build_requires
            let word = before.trim_end_matches(['(', ' ']).rsplit(|c: char| !(c.is_alphanumeric() || c == '_')).next().unwrap_or("");
            let call = word == "requires" || word == "runtime_requires";
            let prereq_pm = before.ends_with("{PREREQ_PM}{");
            if (call || prereq_pm)
                && name.ends_with("::XS")
                && name.split("::").all(|p| !p.is_empty() && p.chars().all(|c| c.is_alphanumeric() || c == '_'))
                && !out.iter().any(|m| m == name)
            {
                out.push(name.to_string());
            }
        }
    }
    out
}

fn code_lines(text: &str) -> Vec<&str> {
    let mut out = vec![];
    let mut pod = false;
    for line in text.lines() {
        if line.starts_with('=') {
            pod = !line.starts_with("=cut");
            continue;
        }
        if pod {
            continue;
        }
        if line.starts_with("__END__") || line.starts_with("__DATA__") {
            break;
        }
        let l = line.trim();
        if l.is_empty() || l.starts_with('#') {
            continue;
        }
        out.push(l);
    }
    out
}

/// Why a dist isn't installed statically (for `bead debug static DIR`).
pub fn explain(dir: &Path) -> String {
    let meta = crate::meta::Meta::load(&dir.join("META.json")).unwrap_or_default();
    if opts_in(dir, &meta) {
        "static: x_static_install: 1".into()
    } else if !dir.join("META.json").is_file() {
        "no META.json".into()
    } else {
        "no x_static_install: 1".into()
    }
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
    // blib files are read-only in EUMM; keep them writable (the store copies them around)
    Ok(())
}

/// `#!` line (without `#!`) whose interpreter is perl: `/usr/bin/perl -w`, `perl5.36`, not
/// `/usr/bin/env perl` (MakeMaker: the command's basename matches ^perl(\z|[^a-z])).
fn shebang_is_perl(line: &str) -> bool {
    let cmd = line.split_whitespace().next().unwrap_or("");
    let base = cmd.rsplit('/').next().unwrap_or("");
    base.strip_prefix("perl").is_some_and(|rest| !rest.starts_with(|c: char| c.is_ascii_lowercase()))
}

fn install_script(from: &Path, to: &Path, perl: &Path) -> std::io::Result<()> {
    let data = std::fs::read(from)?;
    // as ExtUtils::MakeMaker's fixin (and ExtUtils::Helpers for Module::Build::Tiny): only an
    // interpreter that is perl is replaced, its arguments kept; `#!/usr/bin/env perl` and
    // `#!/bin/sh` stay as they are
    let fixed = match data.iter().position(|&b| b == b'\n') {
        Some(nl) if data.starts_with(b"#!") && shebang_is_perl(&String::from_utf8_lossy(&data[2..nl])) => {
            let first = String::from_utf8_lossy(&data[2..nl]).into_owned();
            let args = first.trim().split_once(char::is_whitespace).map(|(_, a)| a.trim().to_string()).unwrap_or_default();
            let mut out = format!("#!{}{}\n", perl.display(), if args.is_empty() { String::new() } else { format!(" {args}") }).into_bytes();
            out.extend_from_slice(&data[nl + 1..]);
            out
        }
        _ => data,
    };
    if let Some(p) = to.parent() {
        std::fs::create_dir_all(p)?;
    }
    let _ = std::fs::remove_file(to);
    std::fs::write(to, fixed)?;
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(to, std::fs::Permissions::from_mode(0o755))?;
    Ok(())
}

/// Build blib/ (the `./Build build` step): lib's .pm and .pod files, script/, share/.
pub fn build(dir: &Path, meta: &Meta, perl: &Path) -> std::io::Result<()> {
    let blib = dir.join("blib");
    let lib = dir.join("lib");
    let mut files = vec![];
    walk_files(&lib, &mut files);
    for f in files {
        let rel = f.strip_prefix(&lib).unwrap();
        let name = f.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        if name.ends_with(".pm") || name.ends_with(".pod") {
            copy_file(&f, &blib.join("lib").join(rel))?;
        }
    }
    let mut scripts = vec![];
    walk_files(&dir.join("script"), &mut scripts);
    for s in scripts {
        let name = s.file_name().unwrap();
        install_script(&s, &blib.join("script").join(name), perl)?;
    }
    let share = dir.join("share");
    let mut sf = vec![];
    walk_files(&share, &mut sf);
    for f in sf {
        let rel = f.strip_prefix(&share).unwrap();
        copy_file(&f, &blib.join("lib/auto/share/dist").join(&meta.name).join(rel))?;
    }
    std::fs::create_dir_all(blib.join("arch"))?;
    Ok(())
}

/// Whether a file has POD, as MakeMaker decides what to manify
fn has_pod(path: &Path) -> bool {
    let Ok(bytes) = std::fs::read(path) else { return false };
    String::from_utf8_lossy(&bytes).lines().any(|l| {
        l.strip_prefix('=').is_some_and(|r| r.starts_with("pod") || r.starts_with("item") || (r.starts_with("head") && r[4..].starts_with(|c: char| c.is_ascii_digit())))
    })
}

/// The man pages, as MakeMaker's manifypods makes them (cpanm --man-pages, or -l): blib/lib's
/// .pm/.pod files with POD become blib/libdoc/Foo::Bar.$man3ext, blib/script's become
/// blib/bindoc/foo.$man1ext, through ExtUtils::Command::MM's pod2man (one perl per section).
pub fn manify(dir: &Path, perl: &Path, man1ext: &str, man3ext: &str) -> std::io::Result<()> {
    let blib = dir.join("blib");
    let mut lib = vec![];
    walk_files(&blib.join("lib"), &mut lib);
    let mut pairs3 = vec![];
    for f in lib {
        let rel = f.strip_prefix(blib.join("lib")).unwrap().to_string_lossy().into_owned();
        let Some(stem) = rel.strip_suffix(".pm").or_else(|| rel.strip_suffix(".pod")) else { continue };
        if rel.starts_with("auto/") || !has_pod(&f) {
            continue;
        }
        pairs3.push((f.clone(), blib.join("libdoc").join(format!("{}.{man3ext}", stem.replace('/', "::")))));
    }
    let mut scripts = vec![];
    walk_files(&blib.join("script"), &mut scripts);
    let pairs1: Vec<(PathBuf, PathBuf)> = scripts
        .into_iter()
        .filter(|f| has_pod(f))
        .filter_map(|f| {
            let name = f.file_name()?.to_string_lossy().into_owned();
            Some((f, blib.join("bindoc").join(format!("{name}.{man1ext}"))))
        })
        .collect();
    for (section, pairs) in [(man3ext, pairs3), (man1ext, pairs1)] {
        if pairs.is_empty() {
            continue;
        }
        if let Some(p) = pairs[0].1.parent() {
            std::fs::create_dir_all(p)?;
        }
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

/// The `install` step: copy blib into the install base and write the .packlist, under the
/// main module's path as EUMM does (auto/LWP/.packlist for libwww-perl)
pub fn install(dir: &Path, base: &Path, archname: &str, main_module: &str) -> anyhow::Result<()> {
    let mut installed = vec![];
    crate::store::rollout(dir, base, archname, |f| installed.push(f.display().to_string()))?;
    let module_path = main_module.replace("::", "/");
    let packlist = base.join("lib/perl5").join(archname).join("auto").join(module_path).join(".packlist");
    if let Some(p) = packlist.parent() {
        std::fs::create_dir_all(p)?;
    }
    installed.sort();
    installed.dedup();
    let mut text = installed.join("\n");
    if !text.is_empty() {
        text.push('\n');
    }
    std::fs::write(packlist, text)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shebang_perl() {
        for l in ["/usr/bin/perl", " /usr/local/bin/perl -w", "perl", "/opt/perl5.36.0", "/usr/bin/perl5.34.1 -T"] {
            assert!(shebang_is_perl(l), "{l}");
        }
        for l in ["/usr/bin/env perl", "/bin/sh", "/usr/bin/env -S perl -w", "/usr/bin/perlbrew", ""] {
            assert!(!shebang_is_perl(l), "{l}");
        }
    }
}
