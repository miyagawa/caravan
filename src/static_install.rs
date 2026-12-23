//! Static install: build blib without running Makefile.PL/Build.PL or make.
//!
//! Two ways in:
//! - the dist opts in with `x_static_install: 1` (the CPAN static install spec, as cpanm/cpm);
//! - copper's opt-out heuristic: a pure-Perl dist whose Build.PL is Module::Build::Tiny's,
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
pub fn mode(dir: &Path, meta: &Meta, opt_in_only: bool) -> Option<Mode> {
    if !dir.join("META.json").is_file() {
        return None;
    }
    if meta.x_static_install == Some(1) {
        return Some(Mode::Spec);
    }
    if opt_in_only || meta.x_static_install == Some(0) {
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
    is_plain_eumm(&text).then_some(Mode::MakeMaker)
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
        l.starts_with("use ") && (l.contains("Module::Build::Tiny") || l == "use strict" || l == "use warnings" || l.starts_with("use 5") || l.starts_with("use v5"))
            || l == "Build_PL()"
            || l == "Build_PL"
    }) && lines.iter().any(|l| l.contains("Build_PL"))
}

/// Whole words in Makefile.PL that mean it does more than declare metadata.
const EUMM_BLOCK_WORDS: &[&str] = &[
    "PM", "INC", "DIR", "LIBS", "DEFINE", "OBJECT", "XS", "CONFIGURE", "TESTS", "INSTALLDIRS", "MAN1PODS", "MAN3PODS",
    "PL_FILES", "PM_FILTER", "XSMULTI", "CCFLAGS", "LDFROM", "MYEXTLIB", "TYPEMAPS", "C", "H", "prompt", "system", "exec",
    "exit", "die", "warn", "chdir", "mkdir", "unlink", "rename", "open", "sub", "do", "eval", "local", "require", "BEGIN",
    "can_cc", "check_lib", "if", "unless", "for", "foreach", "while", "elsif", "else", "glob_exe",
];

/// Substrings with the same meaning.
const EUMM_BLOCK_SUBSTR: &[&str] = &[
    "$^O", "MY::", "postamble", "Alien", "CheckLib", "`", "ExtUtils::Depends", "PkgConfig", "ShareDir", "Devel::",
    "%Config", "Config{", "ENV{", "@ARGV", "$ARGV", "inc::Module::Install", "File::", "Getopt",
];

fn is_plain_eumm(text: &str) -> bool {
    eumm_blocker(text).is_none()
}

/// Lines of Dist::Zilla's (and similar generators') standard compatibility boilerplate.
fn is_boilerplate(l: &str) -> bool {
    l.contains("ExtUtils::MakeMaker->VERSION")
        || l.starts_with("delete $WriteMakefileArgs{")
        || l.starts_with("$WriteMakefileArgs{PREREQ_PM} = \\%FallbackPrereqs")
        || l.trim_end_matches(';') == "}"
        || l.trim_end_matches(',') == "\"test\" => {" || l.trim_end_matches(',') == "'test' => {" || l.trim_end_matches(',') == "test => {"
        || ["\"TESTS\" => \"t/*.t\"", "'TESTS' => 't/*.t'", "TESTS => 't/*.t'", "TESTS => \"t/*.t\""].iter().any(|x| l.trim_end_matches(',') == *x)
}

/// The first line that makes a Makefile.PL not plain, if any.
pub fn eumm_blocker(text: &str) -> Option<String> {
    let lines: Vec<&str> = code_lines(text).into_iter().filter(|l| !is_boilerplate(l)).collect();
    if !lines.iter().any(|l| l.contains("WriteMakefile")) {
        return Some("no WriteMakefile".into());
    }
    for orig in &lines {
        let stripped = strip_strings(orig);
        let l = &stripped.as_str();
        if EUMM_BLOCK_SUBSTR.iter().any(|b| l.contains(b)) {
            return Some(orig.to_string());
        }
        let words: Vec<&str> = l.split(|c: char| !c.is_alphanumeric() && c != '_').collect();
        let is_perl_version_require = l.starts_with("require ") && l.trim_start_matches("require ").trim().starts_with(|c: char| c.is_ascii_digit() || c == 'v');
        if !is_perl_version_require && words.iter().any(|w| EUMM_BLOCK_WORDS.contains(w)) {
            return Some(orig.to_string());
        }
        if l.starts_with("use ") {
            let m = l.trim_start_matches("use ").trim_end_matches(';').trim();
            let ok = m.starts_with("ExtUtils::MakeMaker") || m == "strict" || m.starts_with("warnings") || m.starts_with('5') || m.starts_with("v5");
            if !ok {
                return Some(orig.to_string());
            }
        }
    }
    None
}

/// The line with the contents of '...' and "..." literals removed (interpolating "$x" is
/// kept as a variable so `"$ENV{X}"` still counts).
fn strip_strings(l: &str) -> String {
    let mut out = String::new();
    let mut q: Option<char> = None;
    let mut esc = false;
    for c in l.chars() {
        match q {
            Some(qc) => {
                if esc {
                    esc = false;
                } else if c == '\\' {
                    esc = true;
                } else if c == qc {
                    q = None;
                    out.push(c);
                } else if qc == '"' && (c == '$' || c == '@') {
                    out.push(c);
                }
            }
            None => {
                if c == '\'' || c == '"' {
                    q = Some(c);
                }
                out.push(c);
            }
        }
    }
    out
}

/// Why a dist isn't installed statically (for `copper debug static DIR`).
pub fn explain(dir: &Path) -> String {
    let meta = crate::meta::Meta::load(&dir.join("META.json")).unwrap_or_default();
    if let Some(m) = mode(dir, &meta, false) {
        return format!("static: {:?}", m);
    }
    if !dir.join("META.json").is_file() {
        return "no META.json".into();
    }
    if meta.x_static_install == Some(0) {
        return "x_static_install: 0".into();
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
    match std::fs::read_to_string(dir.join("Makefile.PL")) {
        Ok(t) => format!("Makefile.PL: {}", eumm_blocker(&t).unwrap_or_default()),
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

/// Scripts listed in EXE_FILES (quoted strings naming existing files, or a glob of a dir).
fn eumm_exe_files(dir: &Path) -> Vec<PathBuf> {
    let Ok(text) = std::fs::read_to_string(dir.join("Makefile.PL")) else { return vec![] };
    let Some(i) = text.find("EXE_FILES") else { return vec![] };
    let rest = &text[i..];
    let end = rest.find(']').map(|e| e + 1).unwrap_or(rest.len());
    let chunk = &rest[..end];
    let mut out = vec![];
    if chunk.contains("glob") {
        for d in ["script", "bin"] {
            if chunk.contains(&format!("{}/", d)) {
                walk_files(&dir.join(d), &mut out);
            }
        }
        return out;
    }
    let mut cur = String::new();
    let mut q: Option<char> = None;
    for c in chunk.chars() {
        match q {
            None if c == '\'' || c == '"' => {
                q = Some(c);
                cur.clear();
            }
            Some(qc) if c == qc => {
                q = None;
                let p = dir.join(&cur);
                if p.is_file() {
                    out.push(p);
                }
            }
            Some(_) => cur.push(c),
            None => {
                // qw(...)
            }
        }
    }
    if out.is_empty() {
        if let Some(s) = chunk.find("qw") {
            let body: String = chunk[s + 2..].chars().skip(1).take_while(|c| !matches!(c, ')' | ']' | '}' | '/' | '|')).collect();
            for w in body.split_whitespace() {
                let p = dir.join(w);
                if p.is_file() {
                    out.push(p);
                }
            }
        }
    }
    out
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
fn install_script(from: &Path, to: &Path, perl: &Path) -> std::io::Result<()> {
    let data = std::fs::read(from)?;
    let fixed = match data.iter().position(|&b| b == b'\n') {
        Some(nl) if data.starts_with(b"#!") && String::from_utf8_lossy(&data[..nl]).contains("perl") => {
            let first = String::from_utf8_lossy(&data[2..nl]).into_owned();
            let args = first.trim().split_once(char::is_whitespace).map(|(_, a)| a.trim().to_string()).unwrap_or_default();
            let mut out = format!("#!{}{}\n", perl.display(), if args.is_empty() { String::new() } else { format!(" {}", args) }).into_bytes();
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
        Mode::MakeMaker => eumm_exe_files(dir),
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

/// The `install` step: copy blib into the install base and write the .packlist.
pub fn install(dir: &Path, base: &Path, archname: &str, dist_name: &str) -> anyhow::Result<()> {
    let mut installed = vec![];
    crate::store::rollout(dir, base, archname, |f| installed.push(f.display().to_string()))?;
    let module_path = dist_name.replace('-', "/");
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
    fn plain_makefile_pl() {
        assert!(is_plain_eumm(
            "use strict;\nuse ExtUtils::MakeMaker;\nWriteMakefile(\n  NAME => 'Foo::Bar',\n  VERSION_FROM => 'lib/Foo/Bar.pm',\n  PREREQ_PM => { 'Try::Tiny' => 0 },\n);\n"
        ));
        assert!(!is_plain_eumm("use ExtUtils::MakeMaker;\nmy %p = ();\n$p{X} = 1 if $] < 5.010;\nWriteMakefile(NAME => 'X', PREREQ_PM => \\%p);\n"));
        assert!(!is_plain_eumm("use ExtUtils::MakeMaker;\nWriteMakefile(NAME => 'X', OBJECT => 'x.o');\n"));
        assert!(!is_plain_eumm("use inc::Module::Install;\nname 'X';\nWriteAll;\n"));
    }

    #[test]
    fn plain_build_pl() {
        assert!(is_plain_mbt("use 5.008001;\nuse strict;\nuse Module::Build::Tiny 0.035;\nBuild_PL();\n"));
        assert!(!is_plain_mbt("use Module::Build;\nModule::Build->new(module_name => 'X')->create_build_script;\n"));
    }
}
