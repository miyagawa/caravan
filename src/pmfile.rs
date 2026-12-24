//! Package and version extraction from .pm files, like Parse::PMFile (PAUSE's indexer),
//! for `provides` when META has none. Simple `$VERSION = '1.23'` lines are read
//! directly; anything else is evaluated by perl through ExtUtils::MakeMaker's
//! parse_version (core).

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
                out.push(rel.to_string_lossy().into_owned());
            }
        }
    }
    walk(dir, dir, &mut out);
    out.sort_by_key(|a| a.to_lowercase());
    out
}

pub fn extract_packages(dir: &Path, meta: &Meta, perl: &Path) -> BTreeMap<String, Provided> {
    let mut provides = BTreeMap::new();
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
    for f in files {
        for (pkg, ver) in parse_file(&dir.join(&f), perl) {
            if no_index_package(meta, &pkg) {
                continue;
            }
            provides.entry(pkg).or_insert(Provided { file: f.clone(), version: ver });
        }
    }
    provides
}

/// META no_index `package` / `namespace` hides a package, as Parse::PMFile's _filter_ppps
/// does: `package Foo` skips Foo itself, `namespace Foo` skips Foo::* but not Foo.
fn no_index_package(meta: &Meta, pkg: &str) -> bool {
    meta.no_index_packages.iter().any(|p| pkg == p.trim_end_matches("::"))
        || meta.no_index_namespaces.iter().any(|n| pkg.strip_prefix(n.trim_end_matches("::")).is_some_and(|r| r.starts_with("::")))
}

/// Packages declared in a file, each with its version (None = undef).
pub fn parse_file(path: &Path, perl: &Path) -> Vec<(String, Option<String>)> {
    let Ok(bytes) = std::fs::read(path) else { return vec![] };
    // a UTF-8 BOM would hide a `package` on the first line (Module::Find 0.09, Carton #265);
    // lines() already drops CRLF's \r
    let text = String::from_utf8_lossy(bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(&bytes));
    let mut pkgs: Vec<(String, Option<String>)> = vec![];
    let mut in_pod = false;
    let mut file_version: Option<Option<String>> = None;
    for line in text.lines() {
        if line.starts_with('=') {
            in_pod = !line.starts_with("=cut");
            continue;
        }
        if in_pod {
            continue;
        }
        // PL files may well have code (the template) after __DATA__
        if (line.starts_with("__END__") || line.starts_with("__DATA__")) && !path.to_string_lossy().ends_with(".PL") {
            break;
        }
        let t = line.trim_start();
        if let Some(rest) = t.strip_prefix("package")
            && rest.starts_with(char::is_whitespace) {
                let rest = rest.trim_start();
                let name: String = rest.chars().take_while(|c| c.is_alphanumeric() || *c == '_' || *c == ':' || *c == '\'').collect();
                if !name.is_empty() && is_indexable(&name) {
                    let after = rest[name.len()..].trim_start();
                    let ver = if after.starts_with(|c: char| c.is_ascii_digit() || c == 'v') {
                        Some(after.chars().take_while(|c| !c.is_whitespace() && *c != ';' && *c != '{').collect::<String>())
                    } else {
                        None
                    };
                    let name = name.replace('\'', "::");
                    if !pkgs.iter().any(|(n, _)| n == &name) {
                        pkgs.push((name, ver));
                    }
                }
                continue;
            }
        if file_version.is_none() && is_version_line(line) {
            file_version = Some(simple_version(line).or_else(|| eval_version(path, perl)));
        }
    }
    let fv = file_version.flatten();
    pkgs.into_iter().map(|(n, v)| (n, v.or_else(|| fv.clone()).map(|v| normalize_version(&v)))).collect()
}

fn is_indexable(name: &str) -> bool {
    !(name == "main" || name == "DB" || name.starts_with('_') || name.contains("::_") || name.ends_with("::"))
}

/// Parse::PMFile / MM->parse_version's pattern: ([\$*])(([\w\:\']*)\bVERSION)\b.*\=
fn is_version_line(line: &str) -> bool {
    let t = line.trim_start();
    if t.starts_with('#') {
        return false;
    }
    let Some(i) = line.find("VERSION") else { return false };
    let before = &line[..i];
    let sigil_ok = before.rfind(['$', '*']).map(|s| before[s + 1..].chars().all(|c| c.is_alphanumeric() || c == '_' || c == ':' || c == '\'')).unwrap_or(false);
    let after = &line[i + 7..];
    let word_end = !after.starts_with(|c: char| c.is_alphanumeric() || c == '_');
    sigil_ok && word_end && after.contains('=') && !after.trim_start().starts_with("==")
}

/// `our $VERSION = '1.23';` / `$VERSION = "1.23";` / `$VERSION = 1.23;`, and the RCS idiom
/// `do { my @r = (q$Revision: 2.24 $ =~ /\d+/g); sprintf "%d."."%02d" x $#r, @r }`.
fn simple_version(line: &str) -> Option<String> {
    if let Some(v) = rcs_version(line) {
        return Some(v);
    }
    let i = line.find("VERSION")?;
    let after = &line[i + 7..];
    let eq = after.find('=')?;
    let mut rhs = after[eq + 1..].trim();
    rhs = rhs.strip_suffix(';').unwrap_or(rhs).trim();
    if let Some(pos) = rhs.find(';') {
        // e.g. `$VERSION = '1.0'; $VERSION = eval $VERSION;` -> needs perl (a comment is fine)
        let rest = rhs[pos + 1..].trim();
        if !rest.is_empty() && !rest.starts_with('#') {
            return None;
        }
        rhs = rhs[..pos].trim();
    }
    let quoted = (rhs.starts_with('\'') && rhs.ends_with('\'')) || (rhs.starts_with('"') && rhs.ends_with('"'));
    let lit = if quoted { &rhs[1..rhs.len() - 1] } else { rhs };
    let looks_like_version = !lit.is_empty()
        && lit.chars().all(|c| c.is_ascii_digit() || c == '.' || c == '_' || c == 'v')
        && lit.chars().next().map(|c| c.is_ascii_digit() || c == 'v').unwrap_or(false);
    if !looks_like_version {
        return None;
    }
    if quoted || lit.starts_with('v') || lit.matches('.').count() >= 2 {
        Some(lit.to_string())
    } else {
        // an unquoted number: perl evaluates it (1.19_02 -> 1.1902, 1.10 -> 1.1)
        perl_number(lit)
    }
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

/// Parse::PMFile::_normalize_version: dev versions stay, dotted versions are numified.
pub fn normalize_version(v: &str) -> String {
    let v = v.trim();
    if v.contains('_') || v == "undef" {
        return v.to_string();
    }
    let dotted = v.starts_with('v') || v.matches('.').count() >= 2;
    if !dotted {
        return v.to_string();
    }
    let parts: Vec<u64> = v.trim_start_matches('v').split('.').map(|p| p.parse().unwrap_or(0)).collect();
    let mut out = format!("{}", parts.first().copied().unwrap_or(0));
    if parts.len() > 1 {
        out.push('.');
        for p in &parts[1..] {
            out.push_str(&format!("{p:03}"));
        }
    } else {
        out.push_str(".000");
    }
    out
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
    let text = String::from_utf8_lossy(bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(&bytes));
    let mut current = "main".to_string();
    let mut in_pod = false;
    for line in text.lines() {
        if line.starts_with('=') {
            in_pod = !line.starts_with("=cut");
            continue;
        }
        if in_pod {
            continue;
        }
        if line.starts_with("__END__") || line.starts_with("__DATA__") {
            break;
        }
        let t = line.trim_start();
        if let Some(rest) = t.strip_prefix("package")
            && rest.starts_with(char::is_whitespace)
        {
            let rest = rest.trim_start();
            let name: String = rest.chars().take_while(|c| c.is_alphanumeric() || *c == '_' || *c == ':' || *c == '\'').collect();
            if name.is_empty() {
                continue;
            }
            current = name.replace('\'', "::");
            let after = rest[name.len()..].trim_start();
            if current == package && after.starts_with(|c: char| c.is_ascii_digit() || c == 'v') {
                let v: String = after.chars().take_while(|c| !c.is_whitespace() && *c != ';' && *c != '{').collect();
                return StaticVersion::Found(Some(v));
            }
            continue;
        }
        if !is_version_line(line) {
            continue;
        }
        // whose VERSION: `$Foo::Bar::VERSION` names it, a bare `$VERSION` is the current package's
        let i = line.find("VERSION").unwrap_or(0);
        let before = &line[..i];
        let qual = before.rfind(['$', '*']).map(|s| before[s + 1..].trim_end_matches("::").replace('\'', "::")).unwrap_or_default();
        let owner = if qual.is_empty() { current.clone() } else { qual };
        if owner != package {
            continue;
        }
        return match simple_version(line) {
            Some(v) => StaticVersion::Found(Some(v)),
            None => StaticVersion::Dynamic,
        };
    }
    StaticVersion::Found(None)
}

fn eval_version(path: &Path, perl: &Path) -> Option<String> {
    let out = Command::new(perl)
        .arg("-MExtUtils::MakeMaker")
        .arg("-e")
        .arg("my $v = MM->parse_version(shift); print defined $v ? $v : 'undef'")
        .arg(path)
        .output()
        .ok()?;
    let v = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if v.is_empty() || v == "undef" {
        None
    } else {
        Some(v)
    }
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

    #[test]
    fn versions() {
        assert_eq!(simple_version("our $VERSION = '0.32';").as_deref(), Some("0.32"));
        assert_eq!(simple_version("$VERSION = 1.10;").as_deref(), Some("1.1"));
        assert_eq!(simple_version("our $VERSION = '1.0'; $VERSION = eval $VERSION;"), None);
        assert_eq!(simple_version("$VERSION = 1.19_02;").as_deref(), Some("1.1902"));
        assert_eq!(normalize_version("v0.0.1"), "0.000001");
        assert_eq!(normalize_version("v0.1.0"), "0.001000");
        assert_eq!(normalize_version("0.10"), "0.10");
        assert!(is_version_line("our $VERSION = '0.32';"));
        assert!(is_version_line("$Foo::VERSION = '1';"));
        assert!(!is_version_line("# $VERSION = 1"));
        assert!(!is_version_line("if ($VERSION == 1) {"));
    }
}

#[cfg(test)]
mod static_version_tests {
    use super::*;

    fn check(src: &str, pkg: &str) -> StaticVersion {
        let dir = std::env::temp_dir().join(format!("bead-sv-{}-{}", std::process::id(), src.len()));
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
    }

    #[test]
    fn bom_package() {
        let dir = std::env::temp_dir().join(format!("bead-bom-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("Find.pm");
        std::fs::write(&f, "\u{feff}package Module::Find;\r\n\r\nour $VERSION = '0.09';\r\n1;\r\n").unwrap();
        let pkgs = parse_file(&f, Path::new("perl"));
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(pkgs, vec![("Module::Find".to_string(), Some("0.09".to_string()))]);
    }

    #[test]
    fn no_index_package_namespace() {
        let dir = std::env::temp_dir().join(format!("bead-noindex-{}", std::process::id()));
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
