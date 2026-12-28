//! Packages and versions read from .pm files. `provides` for a dist whose META has none
//! comes from Parse::PMFile (PAUSE's indexer), run in the dist's perl. A module's
//! `$VERSION` is read as Module::Metadata reads it when it's a simple
//! `$VERSION = '1.23'` line; anything else is left to perl (`StaticVersion::Dynamic`).

use crate::meta::Meta;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;

#[derive(Clone, Debug)]
pub struct Provided {
    pub file: String,
    pub version: Option<String>,
}

pub fn list_files(dir: &Path) -> Vec<String> {
    let mut out = vec![];
    fn walk(base: &Path, d: &Path, out: &mut Vec<String>) {
        let Ok(rd) = std::fs::read_dir(d) else { return };
        for e in rd.flatten() {
            let p = e.path();
            let Ok(ft) = e.file_type() else { continue };
            if ft.is_dir() {
                let name = e.file_name();
                if name == ".git" || name == "blib" {
                    continue;
                }
                walk(base, &p, out);
            } else if let Ok(rel) = p.strip_prefix(base) {
                // with `/` on every OS: these are a dist's names for its files, as META has them
                out.push(rel.components().map(|c| c.as_os_str().to_string_lossy()).collect::<Vec<_>>().join("/"));
            }
        }
    }
    walk(dir, dir, &mut out);
    out.sort_by_key(|a| a.to_lowercase());
    out
}

/// cpanm's extract_packages: `provides` for a dist whose META has none. caravan picks the files
/// (Menlo's rules, META no_index directories and files) and Parse::PMFile reads them, in the
/// dist's perl, as cpanm does: PAUSE's rules for which packages count, their versions, and
/// no_index packages and namespaces. One perl per build, only for a META without provides.
pub fn extract_packages(dir: &Path, meta: &Meta, perl: &Path) -> BTreeMap<String, Provided> {
    let files: Vec<String> = list_files(dir)
        .into_iter()
        .filter(|f| f.ends_with(".pm") || f.ends_with(".pm.PL"))
        .filter(|f| {
            for pre in ["t/", "xt/", "inc/", "local/", "perl5/", "fatlib/", "_build/"] {
                if f.starts_with(pre) {
                    return false;
                }
            }
            if meta.no_index_dirs.iter().any(|d| f.starts_with(&format!("{}/", d.trim_end_matches('/')))) {
                return false;
            }
            !meta.no_index_files.iter().any(|x| x == f)
        })
        .collect();
    if files.is_empty() {
        return BTreeMap::new();
    }
    match parse_pmfiles(dir, meta, &files, perl) {
        Ok(p) => p,
        Err(e) => {
            if !crate::runner::interrupted() {
                eprintln!("! Couldn't read the packages of {}: {e:#}", dir.display());
            }
            BTreeMap::new()
        }
    }
}

const PMFILE_PL: &str = r#"
use strict; use warnings; use JSON::PP; use Parse::PMFile;
my $in = decode_json(do { local $/; <STDIN> });
my %provides;
local $SIG{__WARN__} = sub {};
for my $file (@{$in->{files}}) {
    my $parser = Parse::PMFile->new($in->{meta}, { UNSAFE => 1, ALLOW_DEV_VERSION => 1 });
    my $packages = eval { $parser->parse($file) } || {};
    while (my ($package, $m) = each %$packages) {
        $provides{$package} ||= { file => $m->{infile}, (defined $m->{version} && $m->{version} ne 'undef') ? (version => "$m->{version}") : () };
    }
}
print encode_json(\%provides);
"#;

fn parse_pmfiles(dir: &Path, meta: &Meta, files: &[String], perl: &Path) -> anyhow::Result<BTreeMap<String, Provided>> {
    use std::io::Write;
    let lib = crate::project::runtime_lib("pmfile", &[("Parse/PMFile.pm", include_str!("runtime/Parse/PMFile.pm"))])?;
    let input = serde_json::json!({
        "meta": { "no_index": {
            "directory": meta.no_index_dirs, "file": meta.no_index_files,
            "package": meta.no_index_packages, "namespace": meta.no_index_namespaces,
        } },
        "files": files,
    });
    let mut child = Command::new(perl)
        .arg(format!("-I{}", lib.display()))
        .arg("-e")
        .arg(PMFILE_PL)
        .current_dir(dir)
        .env_remove("PERL5OPT")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()?;
    child.stdin.take().unwrap().write_all(input.to_string().as_bytes())?;
    let out = child.wait_with_output()?;
    if !out.status.success() {
        anyhow::bail!("{}", String::from_utf8_lossy(&out.stderr).trim());
    }
    let v: serde_json::Value = serde_json::from_slice(&out.stdout)?;
    Ok(v.as_object()
        .map(|o| {
            o.iter()
                .map(|(k, p)| {
                    let file = p["file"].as_str().unwrap_or_default().to_string();
                    (k.clone(), Provided { file, version: p.get("version").and_then(|v| v.as_str()).map(String::from) })
                })
                .collect()
        })
        .unwrap_or_default())
}

/// Module::Metadata's $PKG_REGEXP / $CLASS_REGEXP: `^[\s{;]*package NAME VERSION? \s* [;{]`.
/// Returns the name and the version, if any.
fn package_decl(line: &str) -> Option<(String, Option<String>)> {
    let t = line.trim_start_matches(|c: char| c.is_whitespace() || c == '{' || c == ';');
    let rest = t.strip_prefix("package").or_else(|| t.strip_prefix("class"))?;
    if !rest.starts_with(char::is_whitespace) {
        return None;
    }
    let rest = rest.trim_start();
    let name_len = pkg_name_len(rest)?;
    let name = &rest[..name_len];
    let mut after = rest[name_len..].trim_start();
    let mut version = None;
    if after.starts_with(|c: char| c.is_ascii_digit() || c == 'v') {
        let n = after.find(|c: char| !(c.is_ascii_alphanumeric() || c == '.' || c == '_')).unwrap_or(after.len());
        version = Some(after[..n].to_string());
        after = after[n..].trim_start();
    }
    after.starts_with([';', '{']).then(|| (name.to_string(), version))
}

/// $PKG_NAME_REGEXP: `(::)? [A-Za-z_]\w* (::+ \w+)* (::)?`, the length matched
fn pkg_name_len(s: &str) -> Option<usize> {
    let b = s.as_bytes();
    let word = |i: usize| b[i..].iter().take_while(|c| c.is_ascii_alphanumeric() || **c == b'_').count();
    let mut i = if s.starts_with("::") { 2 } else { 0 };
    if !b.get(i).is_some_and(|c| c.is_ascii_alphabetic() || *c == b'_') {
        return None;
    }
    i += word(i);
    loop {
        let mut j = i;
        while b[j..].starts_with(b"::") {
            j += 2;
        }
        if j == i {
            return Some(i);
        }
        let w = word(j);
        if w == 0 {
            return Some(j); // a trailing ::
        }
        i = j + w;
    }
}

/// Module::Metadata's $VERS_REGEXP: `$VERSION`, `$Foo::VERSION`, `*VERSION` or `($VERSION)`,
/// then `=` but not `==`, `=~` or `=>`. Returns where the sigil is, the package named before
/// VERSION ("" for none), and where the value starts.
fn version_assignment(line: &str) -> Option<(usize, String, usize)> {
    let b = line.as_bytes();
    let mut from = 0;
    while let Some(off) = line[from..].find("VERSION") {
        let v = from + off;
        from = v + 7;
        if b.get(v + 7).is_some_and(|c| c.is_ascii_alphanumeric() || *c == b'_') {
            continue;
        }
        // back over `Foo::Bar::` / `Foo'` to the sigil
        let mut q = v;
        while q > 0 && (b[q - 1].is_ascii_alphanumeric() || b[q - 1] == b'_' || b[q - 1] == b':' || b[q - 1] == b'\'') {
            q -= 1;
        }
        if q == 0 || !(b[q - 1] == b'$' || b[q - 1] == b'*') {
            continue;
        }
        let qual = &line[q..v];
        if !(qual.is_empty() || qual.ends_with("::") || qual.ends_with('\'')) {
            continue; // $XS_VERSION, $MITE_VERSION
        }
        let mut rest = line[v + 7..].trim_start();
        let paren = line[..q - 1].trim_end().ends_with('(');
        if paren {
            let Some(r) = rest.strip_prefix(')') else { continue };
            rest = r.trim_start();
        }
        let Some(r) = rest.strip_prefix('=') else { continue };
        if r.is_empty() || r.starts_with(['=', '~', '>']) {
            continue;
        }
        let qual = qual.trim_end_matches("::").trim_end_matches('\'').trim_start_matches("::").replace('\'', "::");
        return Some((q - 1 - usize::from(paren), qual, line.len() - r.len()));
    }
    None
}

/// The value of `our $VERSION = '1.23';` (from where the value starts), and the RCS idiom
/// `do { my @r = (q$Revision: 2.24 $ =~ /\d+/g); sprintf "%d."."%02d" x $#r, @r }`.
/// None for anything perl should evaluate.
fn simple_version(line: &str, value_at: usize) -> Option<String> {
    if let Some(v) = rcs_version(line) {
        return Some(v);
    }
    let mut rhs = line[value_at..].trim();
    rhs = rhs.strip_suffix(';').unwrap_or(rhs).trim();
    if let Some(pos) = rhs.find(';') {
        // e.g. `$VERSION = '1.0'; $VERSION = eval $VERSION;` -> needs perl (a comment is fine)
        let rest = rhs[pos + 1..].trim();
        if !rest.is_empty() && !rest.starts_with('#') {
            return None;
        }
        rhs = rhs[..pos].trim();
    }
    let quoted = (rhs.len() >= 2 && rhs.starts_with('\'') && rhs.ends_with('\'')) || (rhs.len() >= 2 && rhs.starts_with('"') && rhs.ends_with('"'));
    let lit = if quoted { &rhs[1..rhs.len() - 1] } else { rhs };
    if !lax_version(lit) {
        return None;
    }
    if quoted || lit.starts_with('v') || lit.matches('.').count() >= 2 {
        Some(lit.to_string())
    } else {
        // an unquoted number: perl evaluates it (1.19_02 -> 1.1902, 1.10 -> 1.1); leave to
        // perl what it reads differently: octal 010, more digits than version.pm keeps (it
        // rounds to 9 decimals, caps at 2**31-1), and what prints as 3e-06
        let (int, frac) = lit.split_once('.').unwrap_or((lit, ""));
        let frac = frac.replace('_', "");
        if (int.len() > 1 && int.starts_with('0')) || int.len() > 9 || frac.len() > 9 || (int == "0" && frac.starts_with("0000")) {
            return None;
        }
        perl_number(lit)
    }
}

/// A version string version.pm reads as written: `1.23`, `1.23_01`, `v1.2.3`, `1.2.3_4`.
/// Anything else (`1.2.3.`, `1..2`, `1_000`, `1.2_3_4`, `v`, numbers past 2**31) goes to perl.
fn lax_version(s: &str) -> bool {
    let body = s.strip_prefix('v').unwrap_or(s);
    let (main, alpha) = match body.split_once('_') {
        Some((m, a)) => (m, Some(a)),
        None => (body, None),
    };
    let digits = |p: &str| !p.is_empty() && p.len() <= 9 && p.bytes().all(|c| c.is_ascii_digit());
    let parts: Vec<&str> = main.split('.').collect();
    parts.iter().all(|p| digits(p))
        && alpha.is_none_or(|a| digits(a) && (parts.len() >= 2 || s.starts_with('v')))
        && (parts.len() > 1 || !s.starts_with('v') || alpha.is_none())
}

fn rcs_version(line: &str) -> Option<String> {
    let start = line.find("$Revision:")? + "$Revision:".len();
    let rest = &line[start..];
    let end = rest.find('$')?;
    let squashed: String = line.chars().filter(|c| !c.is_whitespace()).collect();
    if !squashed.contains(r#"=~/\d+/g"#) || !squashed.contains(r#"sprintf"%d."."%02d"x$#r,@r"#) {
        return None;
    }
    let nums: Vec<u64> = rest[..end].split(|c: char| !c.is_ascii_digit()).filter(|s| !s.is_empty()).map(|s| s.parse().ok()).collect::<Option<_>>()?;
    let (first, more) = nums.split_first()?;
    Some(format!("{}.{}", first, more.iter().map(|n| format!("{n:02}")).collect::<String>()).trim_end_matches('.').to_string())
}

/// Stringify a decimal numeric literal the way perl does.
fn perl_number(lit: &str) -> Option<String> {
    let s = lit.replace('_', "");
    let (int, frac) = match s.split_once('.') {
        Some((i, f)) => (i, f.trim_end_matches('0')),
        None => (s.as_str(), ""),
    };
    let int = int.trim_start_matches('0');
    let int = if int.is_empty() { "0" } else { int };
    if frac.len() > 15 {
        return None; // beyond double precision: let perl do it
    }
    Some(if frac.is_empty() { int.to_string() } else { format!("{int}.{frac}") })
}

/// A package's $VERSION as Module::Metadata would report it, if it can be read without
/// running perl.
#[derive(Debug, PartialEq)]
pub enum StaticVersion {
    /// None: the package has no (static) version, i.e. undef
    Found(Option<String>),
    /// an expression only perl can evaluate
    Dynamic,
}

pub fn static_version(path: &Path, package: &str) -> StaticVersion {
    let Ok(bytes) = std::fs::read(path) else { return StaticVersion::Dynamic };
    static_version_in(&bytes, package)
}

/// [`static_version`], of a .pm file's bytes
pub(crate) fn static_version_in(bytes: &[u8], package: &str) -> StaticVersion {
    let text = String::from_utf8_lossy(bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes));
    let mut current = "main".to_string();
    let mut in_pod = false;
    // Module::Metadata's rules: lines split on \n only (a CRLF `__END__\r` isn't __END__),
    // POD from `=` and a letter to `=cut` and a non-letter, comments skipped
    for line in text.split('\n') {
        if let Some(cmd) = line.strip_prefix('=')
            && cmd.starts_with(|c: char| c.is_ascii_alphabetic())
        {
            in_pod = !cmd.strip_prefix("cut").is_some_and(|r| !r.starts_with(|c: char| c.is_ascii_alphabetic()));
            continue;
        }
        if in_pod || line.trim_start().starts_with('#') {
            continue;
        }
        if line == "__END__" || line == "__DATA__" {
            break;
        }
        if let Some((name, version)) = package_decl(line) {
            current = name.trim_end_matches("::").to_string();
            if current == package
                && let Some(v) = version
            {
                return if lax_version(&v) { StaticVersion::Found(Some(v)) } else { StaticVersion::Dynamic };
            }
            continue;
        }
        let Some((sigil, qual, value_at)) = version_assignment(line) else { continue };
        // whose VERSION: `$Foo::Bar::VERSION` names it, a bare `$VERSION` is the current package's
        let owner = if qual.is_empty() { current.clone() } else { qual };
        if owner != package {
            continue;
        }
        // only `our`/`my`/`local` (or nothing) before it: other code on the line is perl's
        let before = line[..sigil].trim();
        if !matches!(before, "" | "our" | "my" | "local") {
            return StaticVersion::Dynamic;
        }
        return match simple_version(line, value_at) {
            Some(v) => StaticVersion::Found(Some(v)),
            None => StaticVersion::Dynamic,
        };
    }
    StaticVersion::Found(None)
}

/// cpanm's find_module_name: NAME from the Makefile, or module_name from _build.
pub fn find_module_name(dir: &Path) -> Option<String> {
    let mk: PathBuf = dir.join("Makefile");
    if let Ok(text) = std::fs::read_to_string(&mk) {
        for line in text.lines() {
            let l = line.trim_start_matches('#').trim_start();
            if let Some(rest) = l.strip_prefix("NAME") {
                let rest = rest.trim_start();
                if let Some(v) = rest.strip_prefix("=>") {
                    let v = v.trim();
                    let v = v.strip_prefix("q[").and_then(|s| s.strip_suffix(']')).or_else(|| v.strip_prefix('\'').and_then(|s| s.strip_suffix('\''))).unwrap_or(v);
                    return Some(v.to_string());
                }
            }
        }
    }
    if let Ok(text) = std::fs::read_to_string(dir.join("_build/build_params"))
        && let Some(i) = text.find("'module_name' => '") {
            let rest = &text[i + "'module_name' => '".len()..];
            return rest.split('\'').next().map(String::from);
        }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sv(line: &str) -> Option<String> {
        version_assignment(line).and_then(|(_, _, at)| simple_version(line, at))
    }

    #[test]
    fn versions() {
        assert_eq!(sv("our $VERSION = '0.32';").as_deref(), Some("0.32"));
        assert_eq!(sv("$VERSION = 1.10;").as_deref(), Some("1.1"));
        assert_eq!(sv("our $VERSION = '1.0'; $VERSION = eval $VERSION;"), None);
        assert_eq!(sv("$VERSION = 1.19_02;").as_deref(), Some("1.1902"));
        assert!(version_assignment("$Foo::VERSION = '1';").is_some_and(|(_, q, _)| q == "Foo"));
        assert!(version_assignment("our ($VERSION) = '1';").is_some());
        assert!(version_assignment("if ($VERSION == 1) {").is_none());
        assert!(version_assignment("warn if $VERSION >= 2;").is_none());
        assert!(version_assignment("$VERSION ||= '1.0';").is_none());
        assert!(version_assignment("our $XS_VERSION = '9';").is_none());
        assert!(version_assignment("my %h = (VERSION => 1);").is_none());
        assert!(lax_version("1.23_01") && lax_version("v1.2.3") && lax_version("1.2.3_4"));
        assert!(!lax_version("1.2.3.") && !lax_version("1..2") && !lax_version("1_000") && !lax_version("1.2_3_4") && !lax_version("v") && !lax_version("12345678901"));
    }
}

#[cfg(test)]
mod static_version_tests {
    use super::*;

    fn check(src: &str, pkg: &str) -> StaticVersion {
        let dir = std::env::temp_dir().join(format!("caravan-sv-{}-{}", std::process::id(), src.len()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("M.pm");
        std::fs::write(&f, src).unwrap();
        let r = static_version(&f, pkg);
        std::fs::remove_dir_all(&dir).unwrap();
        r
    }

    #[test]
    fn versions() {
        use StaticVersion::*;
        assert_eq!(check("package Foo;\nour $VERSION = '1.10';\n1;\n", "Foo"), Found(Some("1.10".into())));
        assert_eq!(check("package Foo;\nour $VERSION = 1.10;\n", "Foo"), Found(Some("1.1".into())));
        assert_eq!(check("package Foo;\nour $VERSION = '1.0'; # comment\n", "Foo"), Found(Some("1.0".into())));
        assert_eq!(check("package Foo 0.32;\n", "Foo"), Found(Some("0.32".into())));
        assert_eq!(check("package Foo;\n$Foo::VERSION = '2';\n", "Foo"), Found(Some("2".into())));
        assert_eq!(check("package Foo;\nour $VERSION = '1.0';\n$VERSION = eval $VERSION;\n", "Foo"), Found(Some("1.0".into())));
        assert_eq!(check("package Foo;\nour $VERSION = '1.0'; $VERSION = eval $VERSION;\n", "Foo"), Dynamic);
        assert_eq!(check("package Foo;\nuse version; our $VERSION = qv('1.2.3');\n", "Foo"), Dynamic);
        assert_eq!(check("package Bar;\nour $VERSION = '9';\npackage Foo;\n1;\n", "Foo"), Found(None));
        assert_eq!(check("package Foo;\n1;\n__END__\nour $VERSION = '3';\n", "Foo"), Found(None));
        let rcs = "package Foo;\nour $VERSION = do { my @r = ( q$Revision: 2.4 $ =~ /\\d+/g ); sprintf \"%d.\" . \"%02d\" x $#r, @r };\n";
        assert_eq!(check(rcs, "Foo"), Found(Some("2.04".into())));
        // a BOM and CRLF line endings (Module::Find 0.09, Carton #265)
        assert_eq!(check("\u{feff}package Foo;\r\nour $VERSION = '0.09';\r\n1;\r\n", "Foo"), Found(Some("0.09".into())));
        // Module::Metadata's rules
        assert_eq!(check("{ package Foo;\nour $VERSION = '1.5';\n", "Foo"), Found(Some("1.5".into())));
        assert_eq!(check(";package Foo;\nour $VERSION = '1.5';\n", "Foo"), Found(Some("1.5".into())));
        assert_eq!(check("package Foo;\nwarn 1 if $VERSION >= 2;\nour $VERSION = '3';\n", "Foo"), Found(Some("3".into())));
        assert_eq!(check("package Foo;\nmy $v = $Foo::VERSION; my $x = 5;\n", "Foo"), Found(None));
        assert_eq!(check("package Foo;\nour $XS_VERSION = '9'; our $VERSION = '2';\n", "Foo"), Dynamic);
        assert_eq!(check("package Bar;\nmy $s = <<E;\npackage Foo is cool\nE\nour $VERSION = '1.5';\n", "Foo"), Found(None));
        assert_eq!(check("use feature 'class';\nclass Foo 1.23;\n", "Foo"), Found(Some("1.23".into())));
        assert_eq!(check("package Foo;\nmy %h = (\n=> 1);\nour $VERSION = '2';\n", "Foo"), Found(Some("2".into())));
        assert_eq!(check("package Foo;\r\n__END__\r\nour $VERSION = '3';\r\n", "Foo"), Found(Some("3".into())));
        assert_eq!(check("package Foo;\n=cutting\nour $VERSION = '4';\n=cut\nour $VERSION = '5';\n", "Foo"), Found(Some("5".into())));
        assert_eq!(check("package Foo;\nour $VERSION = 010;\n", "Foo"), Dynamic);
        assert_eq!(check("package Foo;\nour $VERSION = 1.1234567891;\n", "Foo"), Dynamic);
        assert_eq!(check("package Foo;\nour $VERSION = '1.2.3.';\n", "Foo"), Dynamic);
    }

    #[test]
    fn provides_pause_rules() {
        let dir = std::env::temp_dir().join(format!("caravan-provides-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("lib/Foo")).unwrap();
        std::fs::create_dir_all(dir.join("t")).unwrap();
        std::fs::write(dir.join("META.json"), r#"{"name":"Foo","version":"1"}"#).unwrap();
        // a BOM, `{ package` (DBI's drivers), Foo::_Bar (Moo::_Utils), a v-string version
        std::fs::write(dir.join("lib/Foo.pm"), "\u{feff}package Foo;\r\nour $VERSION = 'v0.1.0';\r\n{   package Foo::dr;\r\n}\r\npackage Foo::_Utils;\r\n1;\r\n").unwrap();
        std::fs::write(dir.join("lib/Foo/Bar.pm"), "package Foo::Bar;\nwarn 1 if $Other::VERSION >= 3.40;\n1;\n").unwrap();
        std::fs::write(dir.join("t/Hidden.pm"), "package Hidden;\n1;\n").unwrap();
        let meta = Meta::load(&dir.join("META.json")).unwrap();
        let got: Vec<(String, String, Option<String>)> = extract_packages(&dir, &meta, Path::new("perl")).into_iter().map(|(k, p)| (k, p.file, p.version)).collect();
        std::fs::remove_dir_all(&dir).unwrap();
        let s = |a: &str, b: &str, c: Option<&str>| (a.to_string(), b.to_string(), c.map(String::from));
        assert_eq!(
            got,
            [
                s("Foo", "lib/Foo.pm", Some("0.001000")),
                s("Foo::Bar", "lib/Foo/Bar.pm", None),
                s("Foo::_Utils", "lib/Foo.pm", Some("0.001000")),
                s("Foo::dr", "lib/Foo.pm", Some("0.001000")),
            ]
        );
    }

    #[test]
    fn no_index_package_namespace() {
        let dir = std::env::temp_dir().join(format!("caravan-noindex-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("lib")).unwrap();
        std::fs::write(dir.join("META.json"), r#"{"name":"Foo","version":"1","no_index":{"package":["Foo::Hidden"],"namespace":["Foo::Internal::"]}}"#).unwrap();
        std::fs::write(dir.join("lib/Foo.pm"), "package Foo;\npackage Foo::Hidden;\npackage Foo::Hidden::Not;\npackage Foo::Internal;\npackage Foo::Internal::X;\npackage Foo::InternalY;\n1;\n").unwrap();
        let meta = Meta::load(&dir.join("META.json")).unwrap();
        let got: Vec<String> = extract_packages(&dir, &meta, Path::new("perl")).into_keys().collect();
        std::fs::remove_dir_all(&dir).unwrap();
        // as Parse::PMFile: package matches exactly, namespace only below it
        assert_eq!(got, ["Foo", "Foo::Hidden::Not", "Foo::Internal", "Foo::InternalY"]);
    }
}
