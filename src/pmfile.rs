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
            provides.entry(pkg).or_insert(Provided { file: f.clone(), version: ver });
        }
    }
    provides
}

/// Packages declared in a file, each with its version (None = undef).
pub fn parse_file(path: &Path, perl: &Path) -> Vec<(String, Option<String>)> {
    let Ok(bytes) = std::fs::read(path) else { return vec![] };
    let text = String::from_utf8_lossy(&bytes);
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
        if line.starts_with("__END__") || line.starts_with("__DATA__") {
            break;
        }
        let t = line.trim_start();
        if let Some(rest) = t.strip_prefix("package") {
            if rest.starts_with(char::is_whitespace) {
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
        }
        if file_version.is_none() && is_version_line(line) {
            file_version = Some(simple_version(line).or_else(|| eval_version(path, perl)));
        }
    }
    let fv = file_version.flatten();
    pkgs.into_iter().map(|(n, v)| (n, v.or_else(|| fv.clone()))).collect()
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

/// `our $VERSION = '1.23';` / `$VERSION = "1.23";` / `$VERSION = 1.23;`
fn simple_version(line: &str) -> Option<String> {
    let i = line.find("VERSION")?;
    let after = &line[i + 7..];
    let eq = after.find('=')?;
    let mut rhs = after[eq + 1..].trim();
    rhs = rhs.strip_suffix(';').unwrap_or(rhs).trim();
    if let Some(pos) = rhs.find(';') {
        // e.g. `$VERSION = '1.0'; $VERSION = eval $VERSION;` -> needs perl
        if !rhs[pos + 1..].trim().is_empty() {
            return None;
        }
        rhs = rhs[..pos].trim();
    }
    let lit = if (rhs.starts_with('\'') && rhs.ends_with('\'')) || (rhs.starts_with('"') && rhs.ends_with('"')) {
        &rhs[1..rhs.len() - 1]
    } else {
        rhs
    };
    if !lit.is_empty() && lit.chars().all(|c| c.is_ascii_digit() || c == '.' || c == '_' || c == 'v') && lit.chars().next().map(|c| c.is_ascii_digit() || c == 'v').unwrap_or(false) {
        Some(lit.to_string())
    } else {
        None
    }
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
    if let Ok(text) = std::fs::read_to_string(dir.join("_build/build_params")) {
        if let Some(i) = text.find("'module_name' => '") {
            let rest = &text[i + "'module_name' => '".len()..];
            return rest.split('\'').next().map(String::from);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions() {
        assert_eq!(simple_version("our $VERSION = '0.32';").as_deref(), Some("0.32"));
        assert_eq!(simple_version("$VERSION = 1.10;").as_deref(), Some("1.10"));
        assert_eq!(simple_version("our $VERSION = '1.0'; $VERSION = eval $VERSION;"), None);
        assert!(is_version_line("our $VERSION = '0.32';"));
        assert!(is_version_line("$Foo::VERSION = '1';"));
        assert!(!is_version_line("# $VERSION = 1"));
        assert!(!is_version_line("if ($VERSION == 1) {"));
    }
}
