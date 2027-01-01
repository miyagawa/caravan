//! Experimental (CARAVAN_ENABLE=static-guess): install a pure-Perl dist without running its
//! Makefile.PL/Build.PL or make when they could only copy files.
//!
//! Two kinds of dist qualify:
//! - a Build.PL that only calls Module::Build::Tiny's Build_PL, with no x_dynamic_prereqs:
//!   built as for x_static_install: 1 (MBT does exactly that);
//! - a Makefile.PL that is exactly Dist::Zilla's [MakeMaker] template, with dynamic_config
//!   0: blib is built from ExtUtils::MakeMaker's own rules (init_dirscan, init_PM, libscan,
//!   installbin and fixin, ExtUtils::Install's pm_to_blib), and MYMETA.json as MakeMaker's
//!   `mymeta` writes it.
//!
//! Anything else (XS or C, *.PL generators, AutoLoader, subdirectory Makefile.PLs, keys
//! beyond the template's, symlinks) runs the dist's own build tool.

use crate::meta::Meta;
use serde_json::Value;
use std::path::{Path, PathBuf};

/// Whether PERL_MM_OPT and PERL_MB_OPT only say where to install (local::lib's, or
/// caravan's own INSTALL_BASE), which blib doesn't depend on
pub fn install_opts_only(mm: Option<&str>, mb: Option<&str>) -> bool {
    let mm_ok = mm.unwrap_or("").split_whitespace().all(|w| {
        [
            "INSTALL_BASE=",
            "INSTALLDIRS=",
            "INSTALLMAN1DIR=",
            "INSTALLMAN3DIR=",
            "PERL=",
        ]
        .iter()
        .any(|p| w.starts_with(p))
            || w == "PUREPERL_ONLY=1"
    });
    let mut words = mb.unwrap_or("").split_whitespace();
    let mut mb_ok = true;
    while let Some(w) = words.next() {
        match w {
            "--install_base" | "--installdirs" => {
                words.next();
            }
            "--pureperl-only" => {}
            "--config" => {
                if !words
                    .next()
                    .is_some_and(|c| c.starts_with("install") && c.contains("man"))
                {
                    mb_ok = false;
                }
            }
            _ => mb_ok = false,
        }
    }
    mm_ok && mb_ok
}

/// The oldest ExtUtils::MakeMaker the MakeMaker guess follows. 7.10 (perl 5.24) still
/// installs a top-level README.pod and leaves custom resource keys as they are; 7.44 (perl
/// 5.32) is the oldest checked to agree.
const MIN_EUMM: &str = "7.44";

/// The $VERSION of the first ExtUtils/MakeMaker.pm in `dirs` (@INC order)
pub fn eumm_version(dirs: &[PathBuf]) -> Option<String> {
    for d in dirs {
        let Ok(text) = std::fs::read_to_string(d.join("ExtUtils/MakeMaker.pm")) else { continue };
        for line in text.lines() {
            // our $VERSION = '7.70';
            if let Some(rest) = line.trim_start().strip_prefix("our $VERSION") {
                let v: String = rest.chars().skip_while(|c| *c != '\'' && *c != '"').skip(1).take_while(|c| *c != '\'' && *c != '"').collect();
                return Some(v.replace('_', ""));
            }
        }
        return None;
    }
    None
}

/// Whether the installed MakeMaker, which would run this Makefile.PL, is one the guess
/// follows (7.44 or newer)
pub fn eumm_ok(installed: Option<&str>) -> bool {
    use crate::version::Version;
    let min = Version::parse(MIN_EUMM).unwrap();
    installed.and_then(Version::parse).is_some_and(|have| have >= min)
}

#[derive(Debug, Clone)]
pub enum Guess {
    /// a plain Module::Build::Tiny Build.PL
    Mbt,
    /// Dist::Zilla's [MakeMaker] Makefile.PL
    MakeMaker(MmPlan),
}

#[derive(Debug, Clone, Default)]
pub struct MmPlan {
    /// NAME, the main module ([MakeMaker]'s main_module can make it differ from the dist name)
    pub name: String,
    /// (source, blib target), both relative to the dist
    pub pm: Vec<(PathBuf, PathBuf)>,
    /// EXE_FILES, relative to the dist
    pub exe: Vec<PathBuf>,
    /// `test => { TESTS => ... }`, if given
    pub tests: Option<String>,
    args: Vec<(String, Lit)>,
}

/// A Perl literal from the Makefile.PL: a string or number, an array or a hash
#[derive(Debug, Clone, PartialEq)]
enum Lit {
    Str(String),
    List(Vec<Lit>),
    Hash(Vec<(String, Lit)>),
}

impl Lit {
    fn str(&self) -> Option<&str> {
        if let Lit::Str(s) = self {
            Some(s)
        } else {
            None
        }
    }
    fn hash(&self) -> Option<&[(String, Lit)]> {
        if let Lit::Hash(h) = self {
            Some(h)
        } else {
            None
        }
    }
}

fn get<'a>(h: &'a [(String, Lit)], k: &str) -> Option<&'a Lit> {
    // a later key wins, as in a Perl hash
    h.iter().rev().find(|(kk, _)| kk == k).map(|(_, v)| v)
}

/// Should this dist be installed by the guess? Err is why not.
pub fn guess(dir: &Path, meta: &Meta) -> Result<Guess, String> {
    let raw: Value = std::fs::read_to_string(dir.join("META.json"))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .ok_or("no META.json")?;
    if meta.x_static_install == Some(0) {
        return Err("x_static_install: 0".into());
    }
    if !dir.join("lib").is_dir() {
        return Err("no lib/".into());
    }
    if let Some(why) = dynamic_files(dir) {
        return Err(why);
    }
    let build_pl = dir.join("Build.PL");
    if build_pl.exists() {
        // caravan runs Build.PL when there is one
        let text = std::fs::read_to_string(&build_pl).map_err(|_| "Build.PL can't be read")?;
        if !is_plain_mbt(&text) {
            return Err("Build.PL is not a plain Module::Build::Tiny one".into());
        }
        if raw.get("x_dynamic_prereqs").is_some() {
            return Err("x_dynamic_prereqs".into());
        }
        return Ok(Guess::Mbt);
    }
    if meta.dynamic_config != Some(false) {
        return Err("dynamic_config is not 0".into());
    }
    let text = std::fs::read_to_string(dir.join("Makefile.PL")).map_err(|_| "no Makefile.PL")?;
    let args = dzil_makemaker_args(&text)
        .ok_or("Makefile.PL is not Dist::Zilla's [MakeMaker] template")?;
    mm_plan(dir, args).map(Guess::MakeMaker)
}

/// For `caravan debug static DIR`
pub fn explain(dir: &Path) -> String {
    let Some((_, meta)) = Meta::load_first(dir, &["META.json", "META.yml"]) else {
        return "no META.json or META.yml".into();
    };
    match guess(dir, &meta) {
        Ok(Guess::Mbt) => "guess: Module::Build::Tiny".into(),
        Ok(Guess::MakeMaker(p)) => format!(
            "guess: MakeMaker ({} files, {} scripts)",
            p.pm.len(),
            p.exe.len()
        ),
        Err(e) => format!("no guess: {e}"),
    }
}

const SKIP_DIRS: &[&str] = &["RCS", "CVS", "SCCS", ".svn", "_darcs"];

/// XS/C sources, *.PL generators, AutoLoader modules or symlinks, anywhere but the test,
/// example and bundled-module directories
fn dynamic_files(dir: &Path) -> Option<String> {
    fn walk(d: &Path, top: &Path) -> Option<String> {
        let Ok(rd) = std::fs::read_dir(d) else {
            return Some(format!("{} can't be read", d.display()));
        };
        for e in rd {
            let Ok(e) = e else {
                return Some(format!("{} can't be read", d.display()));
            };
            let p = e.path();
            let name = e.file_name().to_string_lossy().into_owned();
            let Ok(ft) = e.file_type() else {
                return Some(format!("{} can't be read", p.display()));
            };
            if ft.is_symlink() {
                return Some(format!(
                    "symlink {}",
                    p.strip_prefix(top).unwrap_or(&p).display()
                ));
            }
            if ft.is_dir() {
                // MakeMaker's init_dirscan runs a Makefile.PL in any top-level directory but t
                if d == top && name != "t" && p.join("Makefile.PL").exists() {
                    return Some(format!("{name}/Makefile.PL"));
                }
                if d == top
                    && matches!(
                        name.as_str(),
                        "t" | "xt"
                            | "inc"
                            | "blib"
                            | "local"
                            | ".git"
                            | "eg"
                            | "examples"
                            | "author"
                    )
                {
                    continue;
                }
                if let Some(w) = walk(&p, top) {
                    return Some(w);
                }
                continue;
            }
            let lower = name.to_ascii_lowercase();
            if [
                ".xs", ".c", ".h", ".cc", ".cpp", ".cxx", ".y", ".swg", ".i", ".inl", ".o", ".ccs",
            ]
            .iter()
            .any(|x| lower.ends_with(x))
            {
                return Some(format!("C/XS file {name}"));
            }
            if name.ends_with(".PL") && !(d == top && (name == "Makefile.PL" || name == "Build.PL"))
            {
                return Some(format!("generator {name}"));
            }
            if d == top && (name == "typemap" || name == "MANIFEST.SKIP.PL") {
                return Some(name);
            }
            if lower.ends_with(".pm")
                && std::fs::read(&p).is_ok_and(|b| b.windows(10).any(|w| w == b"AutoLoader"))
            {
                return Some(format!("AutoLoader in {name}"));
            }
        }
        None
    }
    walk(dir, dir)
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
            && (l == "use Module::Build::Tiny"
                || l.strip_prefix("use Module::Build::Tiny ").is_some_and(|v| {
                    v.chars().all(|c| {
                        c.is_ascii_digit() || c == '.' || c == '_' || c == '\'' || c == '"'
                    })
                })
                || l == "use strict"
                || l == "use warnings"
                || l.strip_prefix("use 5").is_some_and(|v| {
                    v.chars()
                        .all(|c| c.is_ascii_digit() || c == '.' || c == '_')
                })
                || l.strip_prefix("use v5").is_some_and(|v| {
                    v.chars()
                        .all(|c| c.is_ascii_digit() || c == '.' || c == '_')
                }))
            || l == "Build_PL()"
            || l == "Build_PL"
    }) && lines.iter().any(|l| l.starts_with("Build_PL"))
}

/// Keys Dist::Zilla's [MakeMaker] writes into %WriteMakefileArgs. Any other key (PM, XS,
/// INC, PL_FILES, PM_FILTER, ...) asks MakeMaker for more than copying files.
const DZIL_ARGS: &[&str] = &[
    "ABSTRACT",
    "AUTHOR",
    "BUILD_REQUIRES",
    "CONFIGURE_REQUIRES",
    "DISTNAME",
    "EXE_FILES",
    "LICENSE",
    "MIN_PERL_VERSION",
    "NAME",
    "PREREQ_PM",
    "TEST_REQUIRES",
    "VERSION",
    "test",
];

/// What follows the two hashes in Dist::Zilla's [MakeMaker] Makefile.PL, line by line
/// (code_lines' form, with the versions unquoted)
const DZIL_TAIL: &str = "unless ( eval { ExtUtils::MakeMaker->VERSION(6.63_03) } ) {
delete $WriteMakefileArgs{TEST_REQUIRES};
delete $WriteMakefileArgs{BUILD_REQUIRES};
$WriteMakefileArgs{PREREQ_PM} = \\%FallbackPrereqs;
}
delete $WriteMakefileArgs{CONFIGURE_REQUIRES}
unless eval { ExtUtils::MakeMaker->VERSION(6.52) };
WriteMakefile(%WriteMakefileArgs);
";

/// %WriteMakefileArgs, if this is exactly the Makefile.PL Dist::Zilla's [MakeMaker] plugin
/// writes: `use strict;`, `use warnings;`, an optional `use 5.x;`, `use ExtUtils::MakeMaker
/// x;`, the two hashes as literal data (with only the keys it writes) and its fixed tail
fn dzil_makemaker_args(text: &str) -> Option<Vec<(String, Lit)>> {
    let code = code_lines(text).join("\n") + "\n";
    let mut r = code.strip_prefix("use strict;\nuse warnings;\n")?;
    let version_line = |r: &str, prefix: &str| -> Option<usize> {
        let line = &r[..r.find('\n')?];
        let v = line.strip_prefix(prefix)?.strip_suffix(';')?.trim();
        v.chars()
            .all(|c| c.is_ascii_digit() || matches!(c, '.' | '_' | 'v' | '\'' | '"'))
            .then_some(line.len() + 1)
    };
    if let Some(n) = version_line(r, "use 5").or_else(|| version_line(r, "use v5")) {
        r = &r[n..];
    }
    let n = version_line(r, "use ExtUtils::MakeMaker")?;
    r = &r[n..];
    let rest = r.strip_prefix("my %WriteMakefileArgs = ")?;
    let (args, rest) = parse_list(rest)?;
    let Lit::Hash(args) = args else { return None };
    if !args.iter().all(|(k, _)| DZIL_ARGS.contains(&k.as_str())) {
        return None;
    }
    let rest = rest.strip_prefix(";\nmy %FallbackPrereqs = ")?;
    let (_, rest) = parse_list(rest)?;
    let tail = rest
        .strip_prefix(";\n")?
        .replace("VERSION('6.63_03')", "VERSION(6.63_03)")
        .replace("VERSION('6.52')", "VERSION(6.52)");
    (tail == DZIL_TAIL).then_some(args)
}

/// A `( k => v, ... )` of literal data only: quoted strings (a `"..."` interpolating
/// nothing), numbers, and nested `{ }` / `[ ]`. Returns it as a hash and the text after `)`.
fn parse_list(text: &str) -> Option<(Lit, &str)> {
    let b = text.as_bytes();
    let mut i = 0;
    let v = parse_value(b, &mut i, b'(')?;
    Some((v, &text[i..]))
}

fn skip_ws(b: &[u8], i: &mut usize) {
    while *i < b.len() && b[*i].is_ascii_whitespace() {
        *i += 1;
    }
}

/// The character a `"..."` escape that starts with a letter or digit stands for, with *i
/// at its backslash and moved past it: the ones Data::Dumper's Useqq writes (octal of up to
/// three digits, `\x{...}`, and `\n \r \t \f \b \a \e`). Any other is None.
fn qq_escape(b: &[u8], i: &mut usize) -> Option<char> {
    let e = *b.get(*i + 1)?;
    let (code, len) = match e {
        b'0'..=b'7' => {
            let n = b[*i + 1..].iter().take(3).take_while(|d| (b'0'..=b'7').contains(d)).count();
            let digits = std::str::from_utf8(&b[*i + 1..*i + 1 + n]).ok()?;
            (u32::from_str_radix(digits, 8).ok()?, 1 + n)
        }
        b'x' => {
            if b.get(*i + 2) != Some(&b'{') {
                return None;
            }
            let end = b[*i + 3..].iter().position(|&d| d == b'}')?;
            let hex = std::str::from_utf8(&b[*i + 3..*i + 3 + end]).ok()?;
            if hex.is_empty() || !hex.bytes().all(|d| d.is_ascii_hexdigit()) {
                return None;
            }
            (u32::from_str_radix(hex, 16).ok()?, 3 + end + 1)
        }
        b'n' => (0x0a, 2),
        b'r' => (0x0d, 2),
        b't' => (0x09, 2),
        b'f' => (0x0c, 2),
        b'b' => (0x08, 2),
        b'a' => (0x07, 2),
        b'e' => (0x1b, 2),
        _ => return None,
    };
    *i += len;
    char::from_u32(code)
}

/// The value at b[*i]; `paren` is the opening bracket a list may have here
fn parse_value(b: &[u8], i: &mut usize, paren: u8) -> Option<Lit> {
    skip_ws(b, i);
    let c = *b.get(*i)?;
    match c {
        b'(' | b'{' | b'[' if c == paren || c != b'(' => {
            let close = match c {
                b'(' => b')',
                b'{' => b'}',
                _ => b']',
            };
            *i += 1;
            let mut items = vec![];
            loop {
                skip_ws(b, i);
                if *b.get(*i)? == close {
                    *i += 1;
                    break;
                }
                items.push(parse_value(b, i, 0)?);
                skip_ws(b, i);
                match *b.get(*i)? {
                    b',' => *i += 1,
                    b'=' if b.get(*i + 1) == Some(&b'>') => {
                        *i += 2;
                        // a fat comma marks the item before as a key
                        if !matches!(items.last(), Some(Lit::Str(_))) {
                            return None;
                        }
                        items.push(Lit::Str("\0=>".into()));
                    }
                    d if d == close => {}
                    _ => return None,
                }
            }
            if c == b'[' {
                return Some(Lit::List(
                    items
                        .into_iter()
                        .filter(|x| *x != Lit::Str("\0=>".into()))
                        .collect(),
                ));
            }
            // a hash: key => value pairs
            let mut h = vec![];
            let mut it = items.into_iter();
            while let Some(k) = it.next() {
                let Lit::Str(k) = k else { return None };
                if it.next()? != Lit::Str("\0=>".into()) {
                    return None;
                }
                h.push((k, it.next()?));
            }
            Some(Lit::Hash(h))
        }
        b'\'' | b'"' => {
            let mut s = Vec::new();
            *i += 1;
            loop {
                let d = *b.get(*i)?;
                if d == b'\\' {
                    let e = *b.get(*i + 1)?;
                    if c == b'"' && e.is_ascii_alphanumeric() {
                        // Data::Dumper's Useqq escapes, as Dist::Zilla writes a non-ASCII
                        // AUTHOR or ABSTRACT: \351, \x{5d9}, \n and the like
                        let ch = qq_escape(b, i)?;
                        s.extend_from_slice(ch.encode_utf8(&mut [0; 4]).as_bytes());
                        continue;
                    }
                    // in '...' only \\ and \' are escapes
                    if c == b'\'' && e != b'\\' && e != b'\'' {
                        s.push(b'\\');
                    }
                    s.push(e);
                    *i += 2;
                } else if d == c {
                    *i += 1;
                    break;
                } else if c == b'"' && (d == b'$' || d == b'@') {
                    return None; // interpolation
                } else {
                    s.push(d);
                    *i += 1;
                }
            }
            Some(Lit::Str(String::from_utf8(s).ok()?))
        }
        b'0'..=b'9' | b'.' => {
            let st = *i;
            while *i < b.len() && (b[*i].is_ascii_digit() || matches!(b[*i], b'.' | b'_')) {
                *i += 1;
            }
            // a bare number as Perl reads it: 6.63_03 is 6.6303
            Some(Lit::Str(
                std::str::from_utf8(&b[st..*i]).ok()?.replace('_', ""),
            ))
        }
        _ => None,
    }
}

/// libscan: '' for a path under RCS/CVS/SCCS/.svn/_darcs (and a top-level README.pod)
fn libscan_skips(path: &str) -> bool {
    path.split('/').any(|p| SKIP_DIRS.contains(&p))
}

/// What MakeMaker would build into blib from these %WriteMakefileArgs
fn mm_plan(dir: &Path, args: Vec<(String, Lit)>) -> Result<MmPlan, String> {
    let name = get(&args, "NAME")
        .and_then(Lit::str)
        .ok_or("no literal NAME")?
        .to_string();
    if name.is_empty()
        || !name
            .split("::")
            .all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'))
    {
        return Err(format!("NAME {name}"));
    }
    let distname = get(&args, "DISTNAME")
        .and_then(Lit::str)
        .map(String::from)
        .unwrap_or_else(|| name.replace("::", "-"));
    let version = get(&args, "VERSION").and_then(Lit::str).unwrap_or("");
    let parts: Vec<&str> = name.split("::").collect();
    let baseext = *parts.last().unwrap();
    // init_PM would also copy BASEEXT/, which dynamic_files doesn't check if it's one of
    // the directories it skips (Foo::T is t/ on a case-insensitive file system)
    if ["t", "xt", "inc", "blib", "local", ".git", "eg", "examples", "author"].iter().any(|d| baseext.eq_ignore_ascii_case(d)) {
        return Err(format!("NAME ends in {baseext}"));
    }
    let inst_libdir = parts[..parts.len() - 1]
        .iter()
        .fold(PathBuf::from("blib/lib"), |p, s| p.join(s));
    let mut pm: Vec<(PathBuf, PathBuf)> = vec![];

    // init_dirscan: the top level
    let distvname = format!("{distname}-{version}");
    let mut top: Vec<_> = std::fs::read_dir(dir)
        .map_err(|e| e.to_string())?
        .flatten()
        .collect();
    top.sort_by_key(|e| e.file_name());
    for e in top {
        let n = e.file_name().to_string_lossy().into_owned();
        if n.contains('#')
            || matches!(n.as_str(), "Makefile.PL" | "Build.PL" | "test.pl" | "t")
            || n == distvname
        {
            continue;
        }
        if SKIP_DIRS.contains(&n.as_str()) || n.eq_ignore_ascii_case("README.pod") {
            continue;
        }
        let p = e.path();
        if p.is_dir() {
            // a distdir left by `make dist` (DISTNAME-v?[\d.]+) or any other directory: a
            // subdirectory with a Makefile.PL is refused in dynamic_files
            continue;
        }
        if n.ends_with(".pm") || n.ends_with(".pl") || n.ends_with(".pod") {
            pm.push((PathBuf::from(&n), inst_libdir.join(&n)));
        }
    }

    // init_PM: lib/ and BASEEXT/ (once each), as File::Find walks them. A path that starts
    // with lib/ goes into INST_LIB less that, any other into INST_LIBDIR
    let mut pmdirs = vec!["lib"];
    if baseext != "lib" {
        pmdirs.push(baseext);
    }
    for pmdir in pmdirs {
        let root = dir.join(pmdir);
        if !root.is_dir() {
            continue;
        }
        let mut files = vec![];
        find(&root, &mut files);
        for f in files {
            let rel = f.strip_prefix(dir).unwrap();
            let fname = rel.file_name().unwrap().to_string_lossy();
            if fname.contains('#')
                || fname.ends_with('~')
                || fname.ends_with(",v")
                || fname.ends_with(".swp")
            {
                continue;
            }
            let path = rel.to_string_lossy();
            // s{^(\W*)(lib)\W}{$1}i: no leading non-word characters in a relative path here
            let to = match path.get(..4) {
                Some(p)
                    if p[..3].eq_ignore_ascii_case("lib")
                        && !p.as_bytes()[3].is_ascii_alphanumeric()
                        && p.as_bytes()[3] != b'_' =>
                {
                    PathBuf::from("blib/lib").join(&path[4..])
                }
                _ => inst_libdir.join(&*path),
            };
            if libscan_skips(&to.to_string_lossy()) {
                continue;
            }
            pm.push((rel.to_path_buf(), to));
        }
    }
    // a later source for the same target replaces the earlier one in the PM hash, and
    // pm_to_blib copies them in sorted order: two sources for one target is a guess too far
    let mut targets: Vec<&PathBuf> = pm.iter().map(|(_, t)| t).collect();
    targets.sort();
    if targets.windows(2).any(|w| w[0] == w[1]) {
        return Err("two files for one blib path".into());
    }

    let mut exe = vec![];
    match get(&args, "EXE_FILES") {
        None => {}
        Some(Lit::List(l)) => {
            for x in l {
                let s = x.str().ok_or("EXE_FILES isn't a list of names")?;
                if !s.is_ascii() || !dir.join(s).is_file() || s.contains("..") || s.starts_with('/') {
                    return Err(format!("EXE_FILES {s} isn't a file"));
                }
                exe.push(PathBuf::from(s));
            }
        }
        Some(_) => return Err("EXE_FILES isn't a list".into()),
    }
    let mut names: Vec<_> = exe
        .iter()
        .map(|p| p.file_name().unwrap().to_owned())
        .collect();
    names.sort();
    if names.windows(2).any(|w| w[0] == w[1]) {
        return Err("EXE_FILES with the same name twice".into());
    }
    if let Some(p) = exe.iter().find(|p| libscan_skips(&p.to_string_lossy())) {
        return Err(format!("EXE_FILES {} is in a directory MakeMaker skips", p.display()));
    }

    let tests = match get(&args, "test") {
        None => None,
        Some(t) => Some(
            t.hash()
                .and_then(|h| get(h, "TESTS"))
                .and_then(Lit::str)
                .ok_or("test isn't { TESTS => ... }")?
                .to_string(),
        ),
    };
    if let Some(t) = &tests {
        // split_whitespace would also split on a non-ASCII space, which MakeMaker doesn't
        if !t.is_ascii() {
            return Err("TESTS isn't ASCII".into());
        }
        if let Some(g) = t.split_whitespace().find(|g| !glob_supported(g)) {
            return Err(format!("TESTS pattern {g}"));
        }
    }
    // MakeMaker's test target also runs a top-level test.pl
    if dir.join("test.pl").exists() {
        return Err("test.pl".into());
    }
    if let Some(v) = get(&args, "MIN_PERL_VERSION")
        && numify(v.str().unwrap_or("")).is_none()
    {
        return Err("MIN_PERL_VERSION isn't a decimal version".into());
    }
    for k in [
        "PREREQ_PM",
        "BUILD_REQUIRES",
        "TEST_REQUIRES",
        "CONFIGURE_REQUIRES",
    ] {
        if let Some(v) = get(&args, k)
            && !v
                .hash()
                .is_some_and(|h| h.iter().all(|(_, v)| v.str().is_some()))
        {
            return Err(format!("{k} isn't a hash of versions"));
        }
    }
    Ok(MmPlan {
        name: name.to_string(),
        pm,
        exe,
        tests,
        args,
    })
}

/// File::Find's files under `dir`, pruning libscan's directories
fn find(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    let mut ents: Vec<_> = rd.flatten().collect();
    ents.sort_by_key(|e| e.file_name());
    for e in ents {
        let p = e.path();
        if p.is_dir() {
            if !SKIP_DIRS.contains(&e.file_name().to_string_lossy().as_ref()) {
                find(&p, out);
            }
        } else if p.is_file() {
            out.push(p);
        }
    }
}

/// MakeMaker's MIN_PERL_VERSION: version->new($v)->numify, for a decimal version
fn numify(v: &str) -> Option<String> {
    let (int, frac) = v.split_once('.').unwrap_or((v, ""));
    if int.is_empty()
        || !int.chars().all(|c| c.is_ascii_digit())
        || !frac.chars().all(|c| c.is_ascii_digit())
    {
        return None;
    }
    let mut frac = frac.to_string();
    while frac.is_empty() || frac.len() % 3 != 0 {
        frac.push('0');
    }
    Some(format!("{}.{frac}", int.parse::<u64>().ok()?))
}

/// The perl's Config the scripts' #! lines come from
pub struct Fixin<'a> {
    pub startperl: &'a str,
    pub sharpbang: &'a str,
    pub perlpath: &'a str,
}

impl Fixin<'_> {
    /// MakeMaker's fixin for a file whose #! names perl; None when it doesn't (the real
    /// fixin then looks the command up on PATH); Some(None) for no #! line (left alone)
    fn replace(&self, data: &[u8]) -> Option<Option<Vec<u8>>> {
        let nl = data.iter().position(|&b| b == b'\n');
        let first = &data[..nl.unwrap_or(data.len())];
        let Ok(line) = std::str::from_utf8(first) else {
            return None;
        };
        let Some(line) = line.trim_start().strip_prefix("#!") else {
            return Some(None);
        };
        let line = line.trim_start();
        // split ' ', $line, 2
        let (cmd, arg) = match line.find(|c: char| c.is_ascii_whitespace()) {
            Some(i) => (
                &line[..i],
                Some(line[i..].trim_start_matches(|c: char| c.is_ascii_whitespace())),
            ),
            None => (line, None),
        };
        let base = cmd.rsplit('/').next().unwrap_or(cmd);
        let rest = base.strip_prefix("perl")?;
        if rest.starts_with(|c: char| c.is_ascii_lowercase()) {
            return None;
        }
        if std::env::var_os("PERL_MM_SHEBANG").is_some() {
            return None;
        }
        let interp = match self.startperl.strip_prefix("#!") {
            Some(s) if self.startperl.contains("/perl") => s,
            _ => self.perlpath,
        };
        if !self.sharpbang.trim_start().starts_with("#!") {
            return None;
        }
        let mut out = format!("{}{interp}", self.sharpbang).into_bytes();
        if let Some(a) = arg {
            out.push(b' ');
            out.extend_from_slice(a.as_bytes());
        }
        out.push(b'\n');
        if let Some(nl) = nl {
            out.extend_from_slice(&data[nl + 1..]);
        }
        Some(Some(out))
    }
}

/// Build blib as `make` would from Dist::Zilla's [MakeMaker] Makefile: pm_to_blib for the
/// modules, then each EXE_FILES script copied, fixed in and made 0755. `real_fixin` runs
/// MakeMaker's own fixin on the scripts whose #! line isn't perl's.
pub fn build_mm(
    dir: &Path,
    plan: &MmPlan,
    fixin: &Fixin,
    real_fixin: &mut dyn FnMut(&[PathBuf]) -> std::io::Result<()>,
) -> std::io::Result<()> {
    for d in ["blib/lib", "blib/arch", "blib/script", "blib/bin"] {
        std::fs::create_dir_all(dir.join(d))?;
    }
    for (from, to) in &plan.pm {
        let (from, to) = (dir.join(from), dir.join(to));
        if let Some(p) = to.parent() {
            std::fs::create_dir_all(p)?;
        }
        let _ = std::fs::remove_file(&to);
        std::fs::copy(&from, &to)?;
        // ExtUtils::Install's pm_to_blib: the source's times, then read-only (x kept)
        let md = std::fs::metadata(&from)?;
        let ft = filetime_of(&md);
        set_times(&to, ft)?;
        let x = if crate::platform::mode(&md) & 0o111 != 0 {
            0o111
        } else {
            0
        };
        crate::platform::set_mode(&to, 0o444 | x)?;
    }
    let mut others = vec![];
    for s in &plan.exe {
        let to = dir.join("blib/script").join(s.file_name().unwrap());
        let _ = std::fs::remove_file(&to);
        let data = std::fs::read(dir.join(s))?;
        match fixin.replace(&data) {
            Some(Some(new)) => std::fs::write(&to, new)?,
            Some(None) => {
                std::fs::write(&to, &data)?;
            }
            None => {
                std::fs::write(&to, &data)?;
                others.push(to.clone());
            }
        }
    }
    if !others.is_empty() {
        real_fixin(&others)?;
    }
    for s in &plan.exe {
        let to = dir.join("blib/script").join(s.file_name().unwrap());
        crate::platform::set_mode(&to, 0o755)?;
    }
    Ok(())
}

fn filetime_of(md: &std::fs::Metadata) -> (std::time::SystemTime, std::time::SystemTime) {
    (
        md.accessed().unwrap_or(std::time::UNIX_EPOCH),
        md.modified().unwrap_or(std::time::UNIX_EPOCH),
    )
}

fn set_times(
    p: &Path,
    (a, m): (std::time::SystemTime, std::time::SystemTime),
) -> std::io::Result<()> {
    let f = std::fs::File::options()
        .write(true)
        .open(p)
        .or_else(|_| std::fs::File::open(p))?;
    // perl's utime takes whole seconds
    let secs = |t: std::time::SystemTime| {
        std::time::UNIX_EPOCH
            + std::time::Duration::from_secs(
                t.duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_secs())
                    .unwrap_or(0),
            )
    };
    f.set_times(
        std::fs::FileTimes::new()
            .set_accessed(secs(a))
            .set_modified(secs(m)),
    )
}

/// MYMETA.json as MakeMaker's `mymeta` makes it from META.json and %WriteMakefileArgs
pub fn write_mymeta_mm(dir: &Path, plan: &MmPlan) -> bool {
    let Some(mut m) = std::fs::read_to_string(dir.join("META.json"))
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
    else {
        return false;
    };
    let hash = |k: &str| -> Option<Value> {
        get(&plan.args, k).and_then(Lit::hash).map(|h| {
            Value::Object(
                h.iter()
                    .map(|(k, v)| (k.clone(), Value::String(v.str().unwrap_or("").to_string())))
                    .collect(),
            )
        })
    };
    let eumm = serde_json::json!({ "ExtUtils::MakeMaker": "0" });
    let mut runtime = hash("PREREQ_PM");
    if let Some(v) = get(&plan.args, "MIN_PERL_VERSION")
        .and_then(Lit::str)
        .and_then(numify)
    {
        let r = runtime.get_or_insert_with(|| {
            m.pointer("/prereqs/runtime/requires")
                .cloned()
                .unwrap_or_else(|| serde_json::json!({}))
        });
        if let Some(o) = r.as_object_mut() {
            o.insert("perl".into(), Value::String(v));
        }
    }
    let Some(prereqs) = m
        .as_object_mut()
        .map(|o| o.entry("prereqs").or_insert_with(|| serde_json::json!({})))
    else {
        return false;
    };
    let mut set = |phase: &str, v: Value| {
        if let Some(p) = prereqs.as_object_mut() {
            let ph = p.entry(phase).or_insert_with(|| serde_json::json!({}));
            if let Some(o) = ph.as_object_mut() {
                o.insert("requires".into(), v);
            }
        }
    };
    set(
        "configure",
        hash("CONFIGURE_REQUIRES").unwrap_or_else(|| eumm.clone()),
    );
    set(
        "build",
        hash("BUILD_REQUIRES").unwrap_or_else(|| eumm.clone()),
    );
    if let Some(t) = hash("TEST_REQUIRES") {
        set("test", t);
    }
    if let Some(r) = runtime {
        set("runtime", r);
    }
    camelcase_resources(&mut m);
    m["dynamic_config"] = Value::from(0);
    normalize(&mut m);
    serde_json::to_string_pretty(&m)
        .ok()
        .is_some_and(|j| std::fs::write(dir.join("MYMETA.json"), j + "\n").is_ok())
}

/// What CPAN::Meta's conversion to a v2 struct does to META.json, in the parts that come up:
/// a dotted version in the prereqs becomes a normal one ("1.1.0" -> "v1.1.0", "v1.2" ->
/// "v1.2.0"), and a repository's missing type comes from its URL (git, svn)
fn normalize(m: &mut Value) {
    if let Some(p) = m.get_mut("prereqs").and_then(Value::as_object_mut) {
        for phase in p.values_mut().filter_map(Value::as_object_mut) {
            for rel in phase.values_mut().filter_map(Value::as_object_mut) {
                for v in rel.values_mut() {
                    if let Some(n) = v.as_str().and_then(dotted_normal) {
                        *v = Value::String(n);
                    }
                }
            }
        }
    }
    if let Some(r) = m
        .pointer_mut("/resources/repository")
        .and_then(Value::as_object_mut)
        && !r.contains_key("type")
        && let Some(url) = r.get("url").and_then(Value::as_str)
    {
        for t in ["git", "svn"] {
            if url.starts_with(t) {
                r.insert("type".into(), Value::String(t.into()));
                break;
            }
        }
    }
}

/// MakeMaker's _fix_metadata_before_conversion: a custom resource key that META 1.4 wouldn't
/// take (custom_1: letters and _ only, at least one capital) loses its other characters,
/// then gets a capital first letter if it still needs one; if neither helps, it goes
fn camelcase_resources(m: &mut Value) {
    let custom_1 = |k: &str| {
        !k.is_empty()
            && k.chars().all(|c| c.is_ascii_alphabetic() || c == '_')
            && k.chars().any(|c| c.is_ascii_uppercase())
    };
    let Some(r) = m.get_mut("resources").and_then(Value::as_object_mut) else {
        return;
    };
    let bad: Vec<String> = r
        .keys()
        .filter(|k| {
            !matches!(
                k.as_str(),
                "license" | "homepage" | "bugtracker" | "repository"
            ) && !custom_1(k)
        })
        .cloned()
        .collect();
    for k in bad {
        let v = r.remove(&k).unwrap();
        let mut n: String = k
            .chars()
            .filter(|c| c.is_ascii_alphabetic() || *c == '_')
            .collect();
        if !custom_1(&n) {
            let mut c = n.chars();
            n = c
                .next()
                .map(|f| f.to_ascii_uppercase().to_string() + c.as_str())
                .unwrap_or_default();
        }
        if custom_1(&n) {
            r.insert(n, v);
        }
    }
}

/// version->parse($v)->normal for a dotted version ("v1.2", "1.2.3"); None for a decimal
fn dotted_normal(v: &str) -> Option<String> {
    let (lead_v, body) = match v.strip_prefix('v') {
        Some(b) => (true, b),
        None => (false, v),
    };
    let parts: Vec<&str> = body.split('.').collect();
    if !(lead_v || parts.len() >= 3)
        || parts
            .iter()
            .any(|p| p.is_empty() || !p.chars().all(|c| c.is_ascii_digit()))
    {
        return None;
    }
    let mut nums: Vec<u64> = parts
        .iter()
        .map(|p| p.parse().ok())
        .collect::<Option<_>>()?;
    while nums.len() < 3 {
        nums.push(0);
    }
    Some(format!(
        "v{}",
        nums.iter()
            .map(u64::to_string)
            .collect::<Vec<_>>()
            .join(".")
    ))
}

/// MYMETA.json as Module::Build::Tiny's Build_PL makes it: META with dynamic_config 0
pub fn write_mymeta_mbt(dir: &Path) -> bool {
    let Some(mut m) = std::fs::read_to_string(dir.join("META.json"))
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
    else {
        return false;
    };
    m["dynamic_config"] = Value::from(0);
    normalize(&mut m);
    serde_json::to_string_pretty(&m)
        .ok()
        .is_some_and(|j| std::fs::write(dir.join("MYMETA.json"), j + "\n").is_ok())
}

/// After the static build of a Module::Build::Tiny dist: the modes its pm_to_blib and
/// make_executable leave (0444, x kept, for modules; 0555 for scripts)
pub fn mbt_modes(dir: &Path, dist_name: &str) -> std::io::Result<()> {
    // pm_to_blib keeps the source's times, as std::fs::copy doesn't on Linux
    for (src, dest) in [("lib", dir.join("blib/lib")), ("share", dir.join("blib/lib/auto/share/dist").join(dist_name)), ("module-share", dir.join("blib/lib/auto/share/module"))] {
        let src = dir.join(src);
        let mut files = vec![];
        find(&src, &mut files);
        for f in files {
            let to = dest.join(f.strip_prefix(&src).unwrap());
            if to.is_file() {
                set_times(&to, filetime_of(&std::fs::metadata(&f)?))?;
            }
        }
    }
    let mut files = vec![];
    find(&dir.join("blib/lib"), &mut files);
    for f in files {
        let m = crate::platform::mode(&std::fs::metadata(&f)?);
        crate::platform::set_mode(&f, 0o444 | if m & 0o111 != 0 { 0o111 } else { 0 })?;
    }
    let mut scripts = vec![];
    find(&dir.join("blib/script"), &mut scripts);
    for f in scripts {
        crate::platform::set_mode(&f, 0o555)?;
    }
    Ok(())
}

/// Whether `glob` expands `pattern` as perl's glob would: wildcards only as `*` in the last part
fn glob_supported(pattern: &str) -> bool {
    let (d, f) = pattern.rsplit_once('/').unwrap_or(("", pattern));
    !(d.contains(['*', '?', '[', '{', '~']) || f.contains(['?', '[', '{', '~']) || f.matches('*').count() > 1)
}

/// The test files a MakeMaker `TESTS` glob such as `t/*.t` or `t/sub/*.t` names (only
/// `*` in the last part)
pub fn glob(dir: &Path, pattern: &str) -> Vec<String> {
    let (d, f) = pattern.rsplit_once('/').unwrap_or(("", pattern));
    if !glob_supported(pattern) {
        return vec![];
    }
    let (pre, post) = f.split_once('*').unwrap_or((f, ""));
    let mut out = vec![];
    if let Ok(rd) = std::fs::read_dir(dir.join(d)) {
        for e in rd.flatten() {
            let n = e.file_name().to_string_lossy().into_owned();
            let hit = if f.contains('*') {
                n.len() >= pre.len() + post.len()
                    && n.starts_with(pre)
                    && n.ends_with(post)
                    && !n.starts_with('.')
            } else {
                n == f
            };
            if hit && e.path().is_file() {
                out.push(if d.is_empty() { n } else { format!("{d}/{n}") });
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const DZIL: &str = r#"# This file was automatically generated by Dist::Zilla::Plugin::MakeMaker v6.037
use strict;
use warnings;

use 5.012;

use ExtUtils::MakeMaker 6.78;

my %WriteMakefileArgs = (
  "ABSTRACT" => "parse \@foo",
  "DISTNAME" => "Data-OptList",
  "EXE_FILES" => [
    "bin/foo"
  ],
  "MIN_PERL_VERSION" => "5.012",
  "NAME" => "Data::OptList",
  "PREREQ_PM" => {
    "List::Util" => 0,
    "Sub::Install" => "0.921"
  },
  "VERSION" => "0.115",
  "test" => {
    "TESTS" => "t/*.t"
  }
);


my %FallbackPrereqs = (
  "List::Util" => 0
);


unless ( eval { ExtUtils::MakeMaker->VERSION('6.63_03') } ) {
  delete $WriteMakefileArgs{TEST_REQUIRES};
  delete $WriteMakefileArgs{BUILD_REQUIRES};
  $WriteMakefileArgs{PREREQ_PM} = \%FallbackPrereqs;
}

delete $WriteMakefileArgs{CONFIGURE_REQUIRES}
  unless eval { ExtUtils::MakeMaker->VERSION(6.52) };

WriteMakefile(%WriteMakefileArgs);
"#;

    #[test]
    fn dzil_template() {
        let a = dzil_makemaker_args(DZIL).unwrap();
        assert_eq!(get(&a, "NAME"), Some(&Lit::Str("Data::OptList".into())));
        assert_eq!(get(&a, "ABSTRACT"), Some(&Lit::Str("parse @foo".into())));
        assert_eq!(
            get(&a, "EXE_FILES"),
            Some(&Lit::List(vec![Lit::Str("bin/foo".into())]))
        );
        assert!(
            dzil_makemaker_args(&DZIL.replace("\"VERSION\"", "\"PM_FILTER\" => 'x', \"VERSION\""))
                .is_none()
        );
        assert!(
            dzil_makemaker_args(&DZIL.replace("WriteMakefile(%", "print 1;\nWriteMakefile(%"))
                .is_none()
        );
        assert!(dzil_makemaker_args(&DZIL.replace("\"5.012\"", "\"$v\"")).is_none());
    }

    #[test]
    fn dumper_escapes() {
        let abstract_of = |lit: &str| {
            dzil_makemaker_args(&DZIL.replace("\"parse \\@foo\"", lit))
                .and_then(|a| get(&a, "ABSTRACT").and_then(Lit::str).map(String::from))
        };
        assert_eq!(abstract_of(r#""Ingy d\x{f6}t Net""#).as_deref(), Some("Ingy d\u{f6}t Net"));
        assert_eq!(abstract_of(r#""L\351on""#).as_deref(), Some("L\u{e9}on"));
        assert_eq!(abstract_of(r#""\x{5d9}\x{5d5}""#).as_deref(), Some("\u{5d9}\u{5d5}"));
        assert_eq!(abstract_of(r#""a\tb\0c\101""#).as_deref(), Some("a\tb\0cA"));
        assert_eq!(abstract_of(r#""caf\303\251""#).as_deref(), Some("caf\u{c3}\u{a9}"));
        for bad in [r#""\xe9""#, r#""\x{}""#, r#""\x{zz}""#, r#""\x{d800}""#, r#""\N{U+e9}""#, r#""\u00e9""#] {
            assert_eq!(abstract_of(bad), None, "{bad}");
        }
    }

    #[test]
    fn numify_as_version_pm() {
        for (a, b) in [
            ("5.006", "5.006"),
            ("5.01", "5.010"),
            ("5.008001", "5.008001"),
            ("5", "5.000"),
            ("5.0080001", "5.008000100"),
        ] {
            assert_eq!(numify(a).as_deref(), Some(b), "{a}");
        }
        assert_eq!(numify("v5.10"), None);
        assert_eq!(dotted_normal("1.1.0").as_deref(), Some("v1.1.0"));
        assert_eq!(dotted_normal("v1.2").as_deref(), Some("v1.2.0"));
        assert_eq!(dotted_normal("v1.02.3").as_deref(), Some("v1.2.3"));
        assert_eq!(dotted_normal("1.2"), None);
        assert_eq!(dotted_normal("1.2_3"), None);
        assert!(eumm_ok(Some("7.70")));
        assert!(eumm_ok(Some("7.44")));
        assert!(!eumm_ok(Some("7.1002")));
        assert!(!eumm_ok(None));
    }

    #[test]
    fn fixin_perl_lines() {
        let f = Fixin {
            startperl: "#!/P/bin/perl5.42",
            sharpbang: "#!",
            perlpath: "/P/bin/perl5.42",
        };
        let r = |s: &str| {
            f.replace(s.as_bytes())
                .map(|o| o.map(|v| String::from_utf8(v).unwrap()))
        };
        assert_eq!(
            r("#!/usr/bin/perl -w\nx\n"),
            Some(Some("#!/P/bin/perl5.42 -w\nx\n".into()))
        );
        assert_eq!(r("#!perl\nx"), Some(Some("#!/P/bin/perl5.42\nx".into())));
        assert_eq!(
            r("#! /usr/local/bin/perl5.36 -T  \nx"),
            Some(Some("#!/P/bin/perl5.42 -T  \nx".into()))
        );
        assert_eq!(r("no shebang\n"), Some(None));
        assert_eq!(r("#!/usr/bin/env perl\n"), None);
        assert_eq!(r("#!/bin/sh\n"), None);
        assert_eq!(r("#!/usr/bin/perlbrew\n"), None);
    }

    #[test]
    fn plain_mbt() {
        assert!(is_plain_mbt(
            "use 5.008;\nuse Module::Build::Tiny 0.034;\nBuild_PL();\n"
        ));
        assert!(!is_plain_mbt(
            "use Module::Build::Tiny;\nmy $x = 1;\nBuild_PL();\n"
        ));
    }
}

