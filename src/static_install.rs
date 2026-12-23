//! Static install: build blib without running Makefile.PL/Build.PL or make.
//!
//! Two ways in:
//! - the dist opts in with `x_static_install: 1` (the CPAN static install spec, as cpanm/cpm);
//! - bead's opt-out heuristic: a pure-Perl dist whose Build.PL is Module::Build::Tiny's,
//!   or whose Makefile.PL is a plain WriteMakefile call, is built the same way. Anything
//!   that looks dynamic (XS/C, *.PL generators, prompts, conditionals, share dirs, custom
//!   MY:: sections...) takes the normal configure/build path.

use crate::meta::Meta;
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// x_static_install: 1 (or a Module::Build::Tiny dist): lib .pm/.pod, script/, share/
    Spec,
    /// a plain ExtUtils::MakeMaker dist: all files under lib/, EXE_FILES
    MakeMaker,
}

/// Should this dist be installed statically, and how?
pub fn mode(dir: &Path, meta: &Meta) -> Option<Mode> {
    if !dir.join("META.json").is_file() {
        return None;
    }
    if meta.x_static_install == Some(1) {
        return Some(Mode::Spec);
    }
    if meta.x_static_install == Some(0) {
        return None;
    }
    // bead's own guess: only where the author's toolchain declared the prereqs final
    // (MakeMaker writes dynamic_config 1 unless told otherwise; Dist::Zilla writes 0)
    if meta.dynamic_config != Some(false) {
        return None;
    }
    if !dir.join("lib").is_dir() || has_dynamic_files(dir) {
        return None;
    }
    let build_pl = dir.join("Build.PL");
    let makefile_pl = dir.join("Makefile.PL");
    if build_pl.exists() {
        let text = std::fs::read_to_string(&build_pl).ok()?;
        return is_plain_mbt(&text).then_some(Mode::Spec);
    }
    let text = std::fs::read_to_string(&makefile_pl).ok()?;
    (is_dzil_makemaker(&text) && eumm_exe_files(dir).is_some() && !has_toplevel_modules(dir)).then_some(Mode::MakeMaker)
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

fn is_plain_mbt(text: &str) -> bool {
    let lines = code_lines(text);
    lines.iter().all(|l| {
        let l = l.trim_end_matches(';').trim();
        l.starts_with("use ")
            && (l.contains("Module::Build::Tiny")
                || l == "use strict"
                || l == "use warnings"
                || l.starts_with("use 5")
                || l.starts_with("use v5")
                // Module-Build-Tiny's own Build.PL loads itself from lib/
                || l == "use lib 'lib'"
                || l == "use lib \"lib\"")
            || l == "Build_PL()"
            || l == "Build_PL"
    }) && lines.iter().any(|l| l.contains("Build_PL"))
}

/// Keys Dist::Zilla's [MakeMaker] writes into %WriteMakefileArgs. Any other key (PM, XS,
/// INC, PL_FILES, ...) asks MakeMaker for more than copying lib/.
const DZIL_ARGS: &[&str] = &[
    "ABSTRACT", "AUTHOR", "BUILD_REQUIRES", "CONFIGURE_REQUIRES", "DISTNAME", "EXE_FILES", "LICENSE", "MIN_PERL_VERSION", "NAME",
    "PREREQ_PM", "TEST_REQUIRES", "VERSION", "test",
];

/// What follows the two hashes in Dist::Zilla's [MakeMaker] Makefile.PL, line by line.
const DZIL_TAIL: &str = "unless ( eval { ExtUtils::MakeMaker->VERSION(6.63_03) } ) {
delete $WriteMakefileArgs{TEST_REQUIRES};
delete $WriteMakefileArgs{BUILD_REQUIRES};
$WriteMakefileArgs{PREREQ_PM} = \\%FallbackPrereqs;
}
delete $WriteMakefileArgs{CONFIGURE_REQUIRES}
unless eval { ExtUtils::MakeMaker->VERSION(6.52) };
WriteMakefile(%WriteMakefileArgs);
";

/// Is this exactly the Makefile.PL Dist::Zilla's [MakeMaker] plugin writes: `use strict;`,
/// `use warnings;`, an optional `use 5.x;`, `use ExtUtils::MakeMaker x;`, the two hashes as
/// literal data (with only the keys it writes) and its fixed tail? Nothing else is guessed:
/// any other Makefile.PL runs, as with cpanm.
fn is_dzil_makemaker(text: &str) -> bool {
    let code = code_lines(text).join("\n") + "\n";
    let mut r = code.as_str();
    let Some(rest) = r.strip_prefix("use strict;\nuse warnings;\n") else { return false };
    r = rest;
    let version_line = |r: &str, prefix: &str| -> Option<usize> {
        let line = &r[..r.find('\n')?];
        let v = line.strip_prefix(prefix)?.strip_suffix(';')?.trim();
        v.chars().all(|c| c.is_ascii_digit() || matches!(c, '.' | '_' | 'v')).then_some(line.len() + 1)
    };
    if let Some(n) = version_line(r, "use 5").or_else(|| version_line(r, "use v5")) {
        r = &r[n..];
    }
    let Some(n) = version_line(r, "use ExtUtils::MakeMaker") else { return false };
    r = &r[n..];
    let Some(rest) = r.strip_prefix("my %WriteMakefileArgs = ") else { return false };
    let Some((keys, rest)) = literal_list(rest) else { return false };
    if !keys.iter().all(|k| DZIL_ARGS.contains(&k.as_str())) {
        return false;
    }
    let Some(rest) = rest.strip_prefix(";\nmy %FallbackPrereqs = ") else { return false };
    let Some((_, rest)) = literal_list(rest) else { return false };
    rest.strip_prefix(";\n") == Some(DZIL_TAIL)
}

/// A `( ... )` of literal data only: quoted strings (a `"..."` interpolating nothing), numbers,
/// `=>`, `,` and nested `{ }` / `[ ]`. Returns its top-level keys and the text after `)`.
fn literal_list(text: &str) -> Option<(Vec<String>, &str)> {
    let b = text.as_bytes();
    if b.first() != Some(&b'(') {
        return None;
    }
    let mut stack = vec![b')'];
    let mut keys = vec![];
    let mut last_string: Option<String> = None;
    let mut i = 1;
    while i < b.len() {
        let c = b[i];
        match c {
            b' ' | b'\t' | b'\n' | b'\r' => {
                i += 1;
                continue; // a key may be followed by space before =>
            }
            b',' => i += 1,
            b'=' if b.get(i + 1) == Some(&b'>') => {
                if stack.len() == 1
                    && let Some(k) = last_string.take()
                {
                    keys.push(k);
                }
                i += 2;
                continue;
            }
            b'(' | b'{' | b'[' => {
                stack.push(match c { b'(' => b')', b'{' => b'}', _ => b']' });
                i += 1;
            }
            b')' | b'}' | b']' => {
                if stack.pop() != Some(c) {
                    return None;
                }
                i += 1;
                if stack.is_empty() {
                    return Some((keys, &text[i..]));
                }
            }
            b'\'' | b'"' => {
                let mut s = String::new();
                i += 1;
                loop {
                    let d = *b.get(i)?;
                    if d == b'\\' {
                        s.push(*b.get(i + 1)? as char);
                        i += 2;
                    } else if d == c {
                        i += 1;
                        break;
                    } else if c == b'"' && (d == b'$' || d == b'@') {
                        return None; // interpolation
                    } else {
                        s.push(d as char);
                        i += 1;
                    }
                }
                last_string = Some(s);
                continue;
            }
            b'0'..=b'9' | b'.' | b'_' => {
                while i < b.len() && (b[i].is_ascii_digit() || matches!(b[i], b'.' | b'_')) {
                    i += 1;
                }
            }
            _ => return None,
        }
        last_string = None;
    }
    None
}

/// Why a dist isn't installed statically (for `bead debug static DIR`).
pub fn explain(dir: &Path) -> String {
    let meta = crate::meta::Meta::load(&dir.join("META.json")).unwrap_or_default();
    if let Some(m) = mode(dir, &meta) {
        return format!("static: {m:?}");
    }
    if !dir.join("META.json").is_file() {
        return "no META.json".into();
    }
    if meta.x_static_install == Some(0) {
        return "x_static_install: 0".into();
    }
    if meta.dynamic_config != Some(false) {
        return "dynamic_config is not 0".into();
    }
    if !dir.join("lib").is_dir() {
        return "no lib/".into();
    }
    if has_dynamic_files(dir) {
        return "XS/C sources or *.PL generators".into();
    }
    if dir.join("Build.PL").exists() {
        return "Build.PL is not plain Module::Build::Tiny".into();
    }
    if has_toplevel_modules(dir) {
        return "top-level .pm/.pl files".into();
    }
    match std::fs::read_to_string(dir.join("Makefile.PL")) {
        Ok(t) if !is_dzil_makemaker(&t) => "Makefile.PL is not Dist::Zilla's [MakeMaker] template".into(),
        Ok(_) if eumm_exe_files(dir).is_none() => "EXE_FILES can't be read".into(),
        Ok(_) => "installs statically".into(),
        Err(_) => "no Makefile.PL".into(),
    }
}

/// XS/C sources or file generators anywhere outside the test and bundled-module dirs.
fn has_dynamic_files(dir: &Path) -> bool {
    fn walk(d: &Path, top: &Path) -> bool {
        let Ok(rd) = std::fs::read_dir(d) else { return false };
        for e in rd.flatten() {
            let p = e.path();
            let name = e.file_name().to_string_lossy().into_owned();
            if p.is_dir() {
                if d == top && matches!(name.as_str(), "t" | "xt" | "inc" | "blib" | "local" | ".git" | "eg" | "examples" | "author") {
                    continue;
                }
                if walk(&p, top) {
                    return true;
                }
                continue;
            }
            let lower = name.to_ascii_lowercase();
            if [".xs", ".c", ".h", ".cc", ".cpp", ".cxx", ".y", ".swg", ".i", ".inl", ".o", ".ccs"].iter().any(|x| lower.ends_with(x)) {
                return true;
            }
            if name.ends_with(".PL") && !(d == top && (name == "Makefile.PL" || name == "Build.PL")) {
                return true;
            }
            if d == top && (name == "typemap" || name == "MANIFEST.SKIP.PL") {
                return true;
            }
        }
        false
    }
    walk(dir, dir)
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

/// Files EUMM's libscan would skip.
fn skip_lib_file(name: &str) -> bool {
    name.ends_with('~') || name.ends_with(".bak") || name.ends_with(".orig") || name.ends_with(".rej") || name.ends_with(".swp") || name.ends_with(".PL") || name == ".exists" || name.starts_with(".#")
}

/// Scripts listed in EXE_FILES: `EXE_FILES => [ 'a', "b" ]`, `[ qw(a b) ]` or a glob of a
/// dir, the key quoted or not. None when the list can't be read for certain (a variable, a
/// map, a name that isn't a file, EXE_FILES mentioned twice): the dist then takes the
/// normal configure/build path, so a script is never silently left out.
fn eumm_exe_files(dir: &Path) -> Option<Vec<PathBuf>> {
    let text = std::fs::read_to_string(dir.join("Makefile.PL")).ok()?;
    let mut found = text.match_indices("EXE_FILES");
    let Some((i, _)) = found.next() else { return Some(vec![]) };
    if found.next().is_some() {
        return None;
    }
    // EXE_FILES['"]? => [ ... ]
    let rest = text[i + "EXE_FILES".len()..].trim_start_matches(['\'', '"']).trim_start();
    let rest = rest.strip_prefix("=>")?.trim_start().strip_prefix('[')?;
    let body = &rest[..rest.find(']')?];
    let mut out = vec![];
    if body.contains("glob") {
        let mut any = false;
        for d in ["script", "bin"] {
            if body.contains(&format!("{d}/")) {
                walk_files(&dir.join(d), &mut out);
                any = true;
            }
        }
        return any.then_some(out);
    }
    let mut words = vec![];
    let mut rest = body.trim();
    while !rest.is_empty() {
        if let Some(r) = rest.strip_prefix("qw") {
            let r = r.trim_start();
            let open = r.chars().next()?;
            let close = match open { '(' => ')', '[' => ']', '{' => '}', '<' => '>', c => c };
            let end = r[1..].find(close)?;
            words.extend(r[1..1 + end].split_whitespace().map(String::from));
            rest = r[1 + end + 1..].trim_start();
        } else {
            // a quoted name; anything else (a variable, a function call) is None
            let q = rest.chars().next().filter(|c| *c == '\'' || *c == '"')?;
            let end = rest[1..].find(q)?;
            let w = &rest[1..1 + end];
            if q == '"' && (w.contains('$') || w.contains('@')) {
                return None;
            }
            words.push(w.to_string());
            rest = rest[1 + end + 1..].trim_start();
        }
        rest = rest.trim_start_matches(',').trim_start();
    }
    for w in words {
        let p = dir.join(&w);
        if !p.is_file() {
            return None;
        }
        out.push(p);
    }
    Some(out)
}

/// .pm/.pl/.pod files at the top of the dist (not Makefile.PL, test.pl): MakeMaker installs
/// them next to NAME's module, which the static path doesn't do.
fn has_toplevel_modules(dir: &Path) -> bool {
    std::fs::read_dir(dir).into_iter().flatten().flatten().any(|e| {
        let n = e.file_name().to_string_lossy().into_owned();
        e.path().is_file() && n != "test.pl" && (n.ends_with(".pm") || n.ends_with(".pl") || n.ends_with(".pod"))
    })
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

/// Install a script into blib/script with its shebang pointing at `perl` (fixin).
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

/// Build blib/ (the `./Build build` / `make` step).
pub fn build(dir: &Path, meta: &Meta, mode: Mode, perl: &Path) -> std::io::Result<()> {
    let blib = dir.join("blib");
    let lib = dir.join("lib");
    let mut files = vec![];
    walk_files(&lib, &mut files);
    for f in files {
        let rel = f.strip_prefix(&lib).unwrap();
        let name = f.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let wanted = match mode {
            Mode::Spec => name.ends_with(".pm") || name.ends_with(".pod"),
            Mode::MakeMaker => !skip_lib_file(&name),
        };
        if wanted {
            copy_file(&f, &blib.join("lib").join(rel))?;
        }
    }
    let scripts = match mode {
        Mode::Spec => {
            let mut s = vec![];
            walk_files(&dir.join("script"), &mut s);
            s
        }
        Mode::MakeMaker => eumm_exe_files(dir).unwrap_or_default(),
    };
    for s in scripts {
        let name = s.file_name().unwrap();
        install_script(&s, &blib.join("script").join(name), perl)?;
    }
    if mode == Mode::Spec {
        let share = dir.join("share");
        let mut sf = vec![];
        walk_files(&share, &mut sf);
        for f in sf {
            let rel = f.strip_prefix(&share).unwrap();
            copy_file(&f, &blib.join("lib/auto/share/dist").join(&meta.name).join(rel))?;
        }
    }
    std::fs::create_dir_all(blib.join("arch"))?;
    Ok(())
}

/// The test files, as the build tool would pick them.
pub fn test_files(dir: &Path, mode: Mode) -> Vec<String> {
    let t = dir.join("t");
    let mut files = vec![];
    match mode {
        Mode::Spec => walk_files(&t, &mut files),
        Mode::MakeMaker => {
            if let Ok(rd) = std::fs::read_dir(&t) {
                files = rd.flatten().map(|e| e.path()).filter(|p| p.is_file()).collect();
            }
        }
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

    const DZIL: &str = r#"# This file was automatically generated by Dist::Zilla::Plugin::MakeMaker v6.031.
use strict;
use warnings;

use 5.006;

use ExtUtils::MakeMaker;

my %WriteMakefileArgs = (
  "ABSTRACT" => "Minimal try/catch with proper preservation of \$\@",
  "AUTHOR" => "Jesse Luehrs <doy\@tozt.net>",
  "CONFIGURE_REQUIRES" => {
    "ExtUtils::MakeMaker" => 0
  },
  "DISTNAME" => "Try-Tiny",
  "EXE_FILES" => [
    "bin/try"
  ],
  "LICENSE" => "mit",
  "MIN_PERL_VERSION" => "5.006",
  "NAME" => "Try::Tiny",
  "PREREQ_PM" => {
    "Exporter" => "5.57",
    "strict" => 0
  },
  "VERSION" => "0.32",
  "test" => {
    "TESTS" => "t/*.t"
  }
);


my %FallbackPrereqs = (
  "Exporter" => "5.57",
  "strict" => 0
);


unless ( eval { ExtUtils::MakeMaker->VERSION(6.63_03) } ) {
  delete $WriteMakefileArgs{TEST_REQUIRES};
  delete $WriteMakefileArgs{BUILD_REQUIRES};
  $WriteMakefileArgs{PREREQ_PM} = \%FallbackPrereqs;
}

delete $WriteMakefileArgs{CONFIGURE_REQUIRES}
  unless eval { ExtUtils::MakeMaker->VERSION(6.52) };

WriteMakefile(%WriteMakefileArgs);
"#;

    #[test]
    fn shebang_perl() {
        for l in ["/usr/bin/perl", " /usr/local/bin/perl -w", "perl", "/opt/perl5.36.0", "/usr/bin/perl5.34.1 -T"] {
            assert!(shebang_is_perl(l), "{l}");
        }
        for l in ["/usr/bin/env perl", "/bin/sh", "/usr/bin/env -S perl -w", "/usr/bin/perlbrew", ""] {
            assert!(!shebang_is_perl(l), "{l}");
        }
    }

    #[test]
    fn dzil_makemaker_template() {
        assert!(is_dzil_makemaker(DZIL));
        assert!(is_dzil_makemaker(&DZIL.replace("use 5.006;\n", "")));
        assert!(is_dzil_makemaker(&DZIL.replace("use ExtUtils::MakeMaker;", "use ExtUtils::MakeMaker 6.30;")));
        // anything else runs Makefile.PL
        assert!(!is_dzil_makemaker(&DZIL.replace("\"VERSION\" => \"0.32\",", "\"VERSION\" => \"0.32\",\n  \"XS\" => {},")));
        assert!(!is_dzil_makemaker(&DZIL.replace("\"DISTNAME\" => \"Try-Tiny\",", "\"DISTNAME\" => \"$name\",")));
        assert!(!is_dzil_makemaker(&DZIL.replace("\"strict\" => 0\n  },", "\"strict\" => $x\n  },")));
        assert!(!is_dzil_makemaker(&DZIL.replace("WriteMakefile(%WriteMakefileArgs);", "WriteMakefile(%WriteMakefileArgs);\nsub MY::postamble { '' }")));
        assert!(!is_dzil_makemaker(&DZIL.replace("use warnings;\n", "use warnings;\nuse File::ShareDir::Install;\ninstall_share dist => 'share';\n")));
        assert!(!is_dzil_makemaker(&DZIL.replace("my %FallbackPrereqs", "$WriteMakefileArgs{PREREQ_PM}{X} = 1 if $^O eq 'MSWin32';\nmy %FallbackPrereqs")));
        assert!(!is_dzil_makemaker("use strict;\nuse ExtUtils::MakeMaker;\nWriteMakefile(NAME => 'Foo::Bar', VERSION_FROM => 'lib/Foo/Bar.pm');\n"));
    }

    #[test]
    fn plain_build_pl() {
        assert!(is_plain_mbt("use 5.008001;\nuse strict;\nuse Module::Build::Tiny 0.035;\nBuild_PL();\n"));
        assert!(is_plain_mbt("use strict;\nuse lib 'lib';\nuse Module::Build::Tiny 0.034;\nBuild_PL();\n"));
        assert!(!is_plain_mbt("use Module::Build;\nModule::Build->new(module_name => 'X')->create_build_script;\n"));
    }
}

/// R10's hybrid backend: after Makefile.PL has run (so dynamic configuration and MYMETA
/// are honored), a Makefile that only copies Perl files is "built" natively from its own
/// pm_to_blib map and EXE_FILES, without make (which costs ~100ms per dist, mostly the
/// perl it starts for pm_to_blib). None, with the reason, when make is needed.
pub struct MakefilePlan {
    pub pm: Vec<(String, String)>,
    pub exe: Vec<String>,
}

pub fn makefile_plan(dir: &Path) -> Result<MakefilePlan, String> {
    let mk = std::fs::read_to_string(dir.join("Makefile")).map_err(|e| e.to_string())?;
    if let Ok(pl) = std::fs::read_to_string(dir.join("Makefile.PL"))
        && let Some(sub) = my_overrides(&pl).into_iter().find(|s| !HARMLESS_MY_OVERRIDES.contains(&s.as_str()))
    {
        return Err(format!("Makefile.PL overrides MY::{sub}"));
    }
    let var = |name: &str| -> Option<String> {
        let mut lines = mk.lines();
        while let Some(l) = lines.next() {
            if let Some(rest) = l.strip_prefix(name).and_then(|r| r.trim_start().strip_prefix('=')) {
                let mut v = rest.trim().to_string();
                while v.ends_with('\\') {
                    v.pop();
                    v.push(' ');
                    v.push_str(lines.next().unwrap_or("").trim());
                }
                return Some(v.trim().to_string());
            }
        }
        None
    };
    for v in ["XS_FILES", "C_FILES", "O_FILES", "H_FILES", "PM_FILTER", "MYEXTLIB", "OBJECT"] {
        if var(v).is_some_and(|x| !x.is_empty()) {
            return Err(format!("{v} is set"));
        }
    }
    if var("INST_LIB").as_deref() != Some("blib/lib") {
        return Err("INST_LIB isn't blib/lib".into());
    }
    let mut share: Vec<(String, String)> = vec![];
    // sections that run code at make time must be empty; a postamble may add rules for
    // targets a blib build doesn't make (tests, install hooks, release targets)
    for section in ["postamble", "processPL", "subdirs"] {
        let marker = format!("# --- MakeMaker {section} section:");
        if let Some(i) = mk.find(&marker) {
            let body = &mk[i + marker.len()..];
            let end = [body.find("# --- MakeMaker"), body.find("\n# End.")].into_iter().flatten().min().unwrap_or(body.len());
            let body = &body[..end];
            let busy = if section == "postamble" {
                // File::ShareDir::Install's postamble only copies share files: we can too
                postamble_build_target(body).is_some()
                    && match sharedir_postamble(body, &var("DISTNAME").unwrap_or_default()) {
                        Some(pairs) => {
                            share = pairs;
                            false
                        }
                        None => true,
                    }
            } else {
                body.lines().any(|l| !l.trim().is_empty() && !l.trim_start().starts_with('#'))
            };
            if busy {
                return Err(format!("the {section} section isn't empty"));
            }
        }
    }
    // pm_to_blib({@ARGV}, ...) -- 'src' 'dst' \ ...
    // the pm_to_blib rule's own command (a postamble can run pm_to_blib too)
    let rule = mk.find("\npm_to_blib :").or_else(|| mk.find("\npm_to_blib:")).ok_or("no pm_to_blib rule")?;
    let start = rule + mk[rule..].find("pm_to_blib({@ARGV}").ok_or("no pm_to_blib rule")?;
    let after = &mk[start..];
    let args_at = after.find(" -- ").ok_or("unexpected pm_to_blib rule")?;
    let words = pm_to_blib_words(&mut after[args_at + 4..].lines());
    if words.len() % 2 != 0 {
        return Err("odd pm_to_blib map".into());
    }
    let mut pm = vec![];
    // the Makefile's own map, then the share files a File::ShareDir::Install postamble copies
    let pairs = words.chunks(2).map(|p| (p[0].clone(), p[1].clone())).chain(share);
    for (src, to) in pairs {
        let dst = to.replace("$(INST_LIB)", "blib/lib").replace("$(INST_ARCHLIB)", "blib/arch");
        if src.contains("$(") || dst.contains("$(") || !dst.starts_with("blib/") || src.contains("..") {
            return Err(format!("can't follow {src} -> {to}"));
        }
        pm.push((src, dst));
    }
    let exe: Vec<String> = var("EXE_FILES").unwrap_or_default().split_whitespace().map(String::from).collect();
    if exe.iter().any(|e| e.contains("$(") || e.contains("..")) {
        return Err("EXE_FILES uses variables".into());
    }
    Ok(MakefilePlan { pm, exe })
}

/// MakeMaker methods a Makefile.PL may override without changing what `make` (pure_all)
/// builds: the Makefile we read already reflects any change to the PM map, and postamble
/// is checked on its own.
const HARMLESS_MY_OVERRIDES: &[&str] = &[
    "postamble", "test", "test_via_harness", "test_via_script", "dist", "dist_basics", "dist_ci", "dist_core", "distdir",
    "distsignature", "distmeta", "metafile", "metafile_target", "manifest", "manifypods", "ppd", "install", "clean", "realclean",
    "libscan",
];

/// Subs a Makefile.PL defines as MY::name or inside `package MY`.
fn my_overrides(pl: &str) -> Vec<String> {
    let mut out = vec![];
    // the brace depth `package MY` was declared at: it lasts until that block closes (a
    // `{ package MY; ... }` block, or to the end of the file at the top level)
    let mut in_my: Option<i32> = None;
    let mut depth = 0i32;
    for line in code_lines(pl) {
        if let Some(p) = line.strip_prefix("package ") {
            in_my = (p.trim_end_matches([';', '{', ' ']).trim() == "MY").then_some(depth);
        }
        let name = |rest: &str| rest.split(|c: char| !(c.is_alphanumeric() || c == '_')).next().unwrap_or("").to_string();
        if let Some(i) = line.find("MY::") {
            let n = name(&line[i + 4..]);
            if !n.is_empty() && (line.contains("sub ") || line.contains('*')) {
                out.push(n);
            }
        } else if in_my.is_some() {
            if let Some(rest) = line.strip_prefix("sub ") {
                out.push(name(rest.trim()));
            } else if let Some(rest) = line.strip_prefix('*')
                && rest.contains("= sub")
            {
                out.push(name(rest));
            }
        }
        for c in line.chars() {
            match c {
                '{' => depth += 1,
                '}' => {
                    depth -= 1;
                    if in_my.is_some_and(|d| depth < d) {
                        in_my = None;
                    }
                }
                _ => {}
            }
        }
    }
    out
}

/// The quoted 'src' 'dst' words of a pm_to_blib command, from the text after its ` -- `
/// through its backslash continuation lines.
fn pm_to_blib_words<'a>(lines: &mut impl Iterator<Item = &'a str>) -> Vec<String> {
    let mut words = vec![];
    for line in lines {
        let cont = line.trim_end().ends_with('\\');
        let l = line.trim().trim_end_matches('\\');
        for w in l.split_whitespace() {
            words.push(w.trim_matches('\'').to_string());
        }
        if !cont {
            break;
        }
    }
    words
}

/// File::ShareDir::Install's postamble: `config::` rules whose only commands copy share
/// files into blib with pm_to_blib. The (src, dst) pairs, or None for any other postamble.
fn sharedir_postamble(body: &str, distname: &str) -> Option<Vec<(String, String)>> {
    const CMD: &str = "$(NOECHO) $(ABSPERLRUN) -MExtUtils::Install -e 'pm_to_blib({@ARGV}, '\\''$(INST_LIB)'\\'')' -- ";
    let mut pairs = vec![];
    let mut lines = body.lines();
    while let Some(l) = lines.next() {
        let t = l.trim();
        if t.is_empty() || t.starts_with('#') || (!l.starts_with('\t') && matches!(t, "config::" | "config ::")) {
            continue;
        }
        let rest = l.strip_prefix('\t')?.strip_prefix(CMD)?;
        let mut first = std::iter::once(rest).chain(&mut lines);
        let words = pm_to_blib_words(&mut first);
        if words.is_empty() || words.len() % 2 != 0 {
            return None;
        }
        for w in words.chunks(2) {
            let dst = w[1].replace("$(DISTNAME)", distname).replace("$(INST_LIB)", "blib/lib");
            pairs.push((w[0].clone(), dst));
        }
    }
    (!pairs.is_empty()).then_some(pairs)
}

/// Targets `make` builds on the way to blib: a postamble rule for one of them means make is needed.
const BUILD_TARGETS: &[&str] = &[
    "all", "pure_all", "config", "pm_to_blib", "subdirs", "linkext", "dynamic", "static", "blibdirs", "pure_nolink",
    "manifypods", "$(FIRST_MAKEFILE)", "Makefile", "$(INST_LIB)", "$(INST_ARCHLIB)", "$(INST_SCRIPT)", "$(INST_BIN)",
];

fn postamble_build_target(body: &str) -> Option<String> {
    for l in body.lines() {
        if l.starts_with('\t') || l.trim_start().starts_with('#') || l.trim().is_empty() {
            continue;
        }
        let Some((targets, _)) = l.split_once(':') else { continue };
        if targets.contains('=') {
            continue; // a variable
        }
        for t in targets.split_whitespace() {
            if BUILD_TARGETS.contains(&t) || t.starts_with("blib") || t.starts_with("$(INST_") {
                return Some(t.to_string());
            }
        }
    }
    None
}

/// Build blib from a plan: what `make` (pure_all) would produce for these dists.
pub fn build_from_plan(dir: &Path, plan: &MakefilePlan, perl: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    for (src, dst) in &plan.pm {
        let (src, dst) = (dir.join(src), dir.join(dst));
        copy_file(&src, &dst)?;
        // as ExtUtils::Install::pm_to_blib: read-only, executable if the source was
        let x = std::fs::metadata(&src)?.permissions().mode() & 0o111;
        std::fs::set_permissions(&dst, std::fs::Permissions::from_mode(0o444 | if x != 0 { 0o111 } else { 0 }))?;
    }
    for e in &plan.exe {
        let src = dir.join(e);
        let name = src.file_name().ok_or_else(|| std::io::Error::other("bad EXE_FILES entry"))?;
        install_script(&src, &dir.join("blib/script").join(name), perl)?;
    }
    for d in ["blib/lib", "blib/arch", "blib/script"] {
        std::fs::create_dir_all(dir.join(d))?;
    }
    Ok(())
}

#[cfg(test)]
mod makefile_plan_tests {
    use super::*;

    const PURE: &str = "INST_LIB = blib/lib\nOBJECT = \nLDFROM = $(OBJECT)\nXS_FILES = \nEXE_FILES = bin/foo\n\
# --- MakeMaker postamble section:\n\n\n# End.\n\
pm_to_blib : $(FIRST_MAKEFILE) $(TO_INST_PM)\n\
\t$(NOECHO) $(ABSPERLRUN) -MExtUtils::Install -e 'pm_to_blib({@ARGV}, '\\''$(INST_LIB)/auto'\\'', q[$(PM_FILTER)], '\\''$(PERM_DIR)'\\'')' -- \\\n\
\t  'lib/Foo.pm' 'blib/lib/Foo.pm' \\\n\
\t  'lib/Foo/Bar.pm' '$(INST_LIB)/Foo/Bar.pm' \n\
\t$(NOECHO) $(TOUCH) pm_to_blib\n";

    fn plan(makefile: &str) -> Result<MakefilePlan, String> {
        let d = std::env::temp_dir().join(format!("bead-mkplan-{}-{:?}", std::process::id(), std::thread::current().id()).replace(['(', ')'], ""));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("Makefile"), makefile).unwrap();
        let p = makefile_plan(&d);
        let _ = std::fs::remove_dir_all(&d);
        p
    }

    fn exe(makefile_pl: &str, files: &[&str]) -> Option<Vec<String>> {
        let d = std::env::temp_dir().join(format!("bead-exe-{}-{:?}", std::process::id(), std::thread::current().id()).replace(['(', ')'], ""));
        let _ = std::fs::remove_dir_all(&d);
        for f in files {
            std::fs::create_dir_all(d.join(f).parent().unwrap()).unwrap();
            std::fs::write(d.join(f), "#!perl\n").unwrap();
        }
        std::fs::write(d.join("Makefile.PL"), makefile_pl).unwrap();
        let r = eumm_exe_files(&d).map(|v| v.iter().map(|p| p.strip_prefix(&d).unwrap().display().to_string()).collect());
        let _ = std::fs::remove_dir_all(&d);
        r
    }

    #[test]
    fn exe_files_parse() {
        let files = ["bin/a", "bin/b"];
        // Dist::Zilla style: the key is quoted
        assert_eq!(exe("my %A = (\n  \"EXE_FILES\" => [\n    \"bin/a\",\n    \"bin/b\"\n  ],\n);\n", &files), Some(vec!["bin/a".into(), "bin/b".into()]));
        assert_eq!(exe("WriteMakefile(EXE_FILES => ['bin/a'], NAME => 'X');\n", &files), Some(vec!["bin/a".into()]));
        assert_eq!(exe("WriteMakefile(EXE_FILES => [ qw(bin/a bin/b) ]);\n", &files), Some(vec!["bin/a".into(), "bin/b".into()]));
        assert_eq!(exe("WriteMakefile(NAME => 'X');\n", &files), Some(vec![]));
        // anything uncertain: None, so the dist runs Makefile.PL
        assert_eq!(exe("WriteMakefile(EXE_FILES => \\@scripts);\n", &files), None);
        assert_eq!(exe("WriteMakefile(EXE_FILES => [ map { \"bin/$_\" } qw(a b) ]);\n", &files), None);
        assert_eq!(exe("WriteMakefile(EXE_FILES => ['bin/missing']);\n", &files), None);
        assert_eq!(exe("WriteMakefile(EXE_FILES => [\"bin/$x\"]);\n", &files), None);
    }

    #[test]
    fn sharedir_postamble_is_followed() {
        let share = "config::\n\t$(NOECHO) $(ABSPERLRUN) -MExtUtils::Install -e 'pm_to_blib({@ARGV}, '\\''$(INST_LIB)'\\'')' -- \\\n\
\t  'share/a.pl' '$(INST_LIB)/auto/share/dist/$(DISTNAME)/a.pl' \\\n\
\t  'share/b.pl' '$(INST_LIB)/auto/share/dist/$(DISTNAME)/b.pl'\n\n";
        let mk = PURE.replace("postamble section:\n\n", &format!("postamble section:\n{share}")).replace("EXE_FILES", "DISTNAME = Foo-Bar\nEXE_FILES");
        let p = plan(&mk).unwrap();
        assert!(p.pm.contains(&("share/a.pl".into(), "blib/lib/auto/share/dist/Foo-Bar/a.pl".into())));
        assert!(p.pm.contains(&("share/b.pl".into(), "blib/lib/auto/share/dist/Foo-Bar/b.pl".into())));
        assert!(p.pm.contains(&("lib/Foo.pm".into(), "blib/lib/Foo.pm".into())));
        // anything else in the rule still needs make
        assert!(plan(&mk.replace("/b.pl'\n", "/b.pl'\n\techo hi\n")).is_err());
    }

    #[test]
    fn xs_promotions_parse() {
        let pl = "  $MM_ARGS{PREREQ_PM}{'Cpanel::JSON::XS'} = '2.3310';\nrequires('Package::Stash::XS', '0.26') if can_xs();\n    runtime_requires('Ref::Util::XS');\n    test_requires('Test::XS');\nrecommends => { 'Foo::XS' => 1 },\n# requires('Commented::XS');\nrequires 'Bare::XS';\n";
        assert_eq!(xs_promotions(pl), vec!["Cpanel::JSON::XS", "Package::Stash::XS", "Ref::Util::XS", "Bare::XS"]);
    }

    #[test]
    fn my_overrides_parse() {
        assert_eq!(my_overrides("package MY;\nsub test_via_harness {\n}\nsub postamble { 1 }\n"), vec!["test_via_harness", "postamble"]);
        assert_eq!(my_overrides("sub MY::postamble { '' }\n*MY::pm_to_blib = sub {};\n"), vec!["postamble", "pm_to_blib"]);
        assert!(my_overrides("use ExtUtils::MakeMaker;\nWriteMakefile(NAME => 'X');\n").is_empty());
        // a `package MY` inside a block ends with the block (Ref-Util)
        let pl = "if (1) {\n  package MY;\n  no warnings;\n  *install = sub {\n  };\n}\nsub _add_prereq {\n}\n";
        assert_eq!(my_overrides(pl), vec!["install"]);
    }

    #[test]
    fn pure_perl_makefile() {
        let p = plan(PURE).unwrap();
        assert_eq!(p.pm, vec![("lib/Foo.pm".into(), "blib/lib/Foo.pm".into()), ("lib/Foo/Bar.pm".into(), "blib/lib/Foo/Bar.pm".into())]);
        assert_eq!(p.exe, vec!["bin/foo".to_string()]);
    }

    #[test]
    fn refuses_what_needs_make() {
        assert!(plan(&PURE.replace("XS_FILES = ", "XS_FILES = Foo.xs")).is_err());
        assert!(plan(&PURE.replace("OBJECT = ", "OBJECT = $(BASEEXT)$(OBJ_EXT)")).is_err());
        assert!(plan(&PURE.replace("postamble section:\n\n", "postamble section:\nconfig ::\n\techo hi\n")).is_err());
        assert!(plan(&PURE.replace("postamble section:\n\n", "postamble section:\nfulltest: test\n\techo hi\ninstall ::\n\techo\n")).is_ok());
        assert!(plan(&format!("{PURE}# --- MakeMaker subdirs section:\nsubdirs ::\n\tcd xs && $(MAKE) all\n")).is_err());
        assert!(plan(&PURE.replace("'lib/Foo.pm' 'blib/lib/Foo.pm'", "'lib/Foo.pm' '$(INST_FOO)/Foo.pm'")).is_err());
    }
}
