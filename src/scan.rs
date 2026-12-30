//! `caravan run --auto`: a best guess at the modules a script needs, from its `use` lines.
//! Only a `use` at the start of a line counts: an indented one is usually inside a block or an
//! eval, so optional (a Windows-only module, a module for one option). `require`, POD and
//! anything after `__END__` or `__DATA__` don't count. A script whose guess is wrong lists its
//! modules in a `=for cpanfile` block, or takes `--with`.

use std::path::{Path, PathBuf};

/// A module a `use` line names, with the version it asks for (`use Foo 1.2`)
#[derive(Debug, PartialEq)]
pub struct Used {
    pub module: String,
    pub version: Option<String>,
}

/// The `use` lines' modules and the `use lib` paths, as written. A lowercase name counts when it
/// has `::` (`common::sense`, `namespace::autoclean`); without it, it's a core pragma, or a
/// word in text that isn't code ("use the --help option"). A module used twice asks for the
/// higher of its versions.
pub fn scan_text(text: &str) -> (Vec<Used>, Vec<String>) {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut used: Vec<Used> = vec![];
    let mut libs = vec![];
    let mut pod = false;
    for line in text.lines() {
        if line.starts_with('=') && line[1..].starts_with(|c: char| c.is_ascii_alphabetic()) {
            pod = !line.starts_with("=cut");
            continue;
        }
        if pod {
            continue;
        }
        if line.starts_with("__END__") || line.starts_with("__DATA__") {
            break;
        }
        let Some(rest) = line.strip_prefix("use").filter(|r| r.starts_with([' ', '\t'])) else { continue };
        let rest = rest.trim_start();
        if let Some(args) = rest.strip_prefix("lib").filter(|a| a.starts_with([' ', '\t', '(', '\'', '"', '$'])) {
            libs.extend(lib_paths(args));
            continue;
        }
        let name: String = rest.chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == ':').collect();
        // `use v5.36;` and `use 5.010;` ask for a perl version
        let perl_version = name.starts_with('v') && name[1..].starts_with(|c: char| c.is_ascii_digit());
        let named = name.starts_with(|c: char| c.is_ascii_uppercase()) || (name.starts_with(|c: char| c.is_ascii_lowercase()) && name.contains("::"));
        if !named || perl_version || name.ends_with(':') {
            continue;
        }
        // `use Foo 1.2;`, `use Foo v1.2.3 qw(x);`: a number right after the name
        let after = rest[name.len()..].trim_start();
        let v: String = after.chars().take_while(|c| c.is_ascii_digit() || *c == '.' || *c == '_' || *c == 'v').collect();
        let ends = |r: &str| r.is_empty() || r.starts_with([' ', '\t', ';', '(', '\r']);
        let version = Some(v).filter(|v| v.trim_start_matches('v').starts_with(|c: char| c.is_ascii_digit()) && ends(&after[v.len()..]));
        match used.iter_mut().find(|u| u.module == name) {
            Some(u) => {
                if let Some(v) = version
                    && u.version.as_deref().is_none_or(|old| higher(&v, old))
                {
                    u.version = Some(v);
                }
            }
            None => used.push(Used { module: name, version }),
        }
    }
    (used, libs)
}

/// Whether version `a` is higher than `b`
fn higher(a: &str, b: &str) -> bool {
    match (crate::version::Version::parse(a), crate::version::Version::parse(b)) {
        (Some(x), Some(y)) => x > y,
        _ => false,
    }
}

/// The paths a `use lib` line gives: its qw() words, or its items, each quoted strings and
/// variables joined by `.` (`"$FindBin::Bin/lib"`, `$FindBin::Bin . '/lib'`, `$Bin`)
fn lib_paths(args: &str) -> Vec<String> {
    let args = args.split(';').next().unwrap_or("").trim();
    let args = args.strip_prefix('(').map(|a| a.trim_end().trim_end_matches(')').trim()).unwrap_or(args);
    if let Some(open) = args.strip_prefix("qw").map(str::trim_start) {
        let close = match open.chars().next() {
            Some('(') => ')',
            Some('[') => ']',
            Some('{') => '}',
            Some('<') => '>',
            Some(c) => c,
            None => return vec![],
        };
        return open[1..].find(close).map(|end| open[1..1 + end].split_whitespace().map(String::from).collect()).unwrap_or_default();
    }
    let mut v = vec![];
    let mut item = String::new();
    let mut i = 0;
    while i < args.len() {
        let c = args[i..].chars().next().unwrap();
        match c {
            '\'' | '"' => match args[i + 1..].find(c) {
                Some(end) => {
                    item.push_str(&args[i + 1..i + 1 + end]);
                    i += end + 2;
                }
                None => break,
            },
            '$' => {
                let var: String = args[i..].chars().take_while(|c| !c.is_whitespace() && !matches!(c, ',' | '.' | ')')).collect();
                item.push_str(&var);
                i += var.len();
            }
            ',' => {
                if !item.is_empty() {
                    v.push(std::mem::take(&mut item));
                }
                i += 1;
            }
            _ => i += c.len_utf8(),
        }
    }
    if !item.is_empty() {
        v.push(item);
    }
    v
}

/// The script's lib directories: `lib` next to it, and its `use lib` paths. FindBin's `$Bin`
/// is the script's directory; any other variable leaves the path out. A relative path is from
/// the current directory, as perl reads it.
fn lib_dirs(dir: &Path, libs: &[String]) -> Vec<PathBuf> {
    let mut v = vec![dir.join("lib")];
    for l in libs {
        let mut p = l.clone();
        for bin in ["${FindBin::RealBin}", "${FindBin::Bin}", "$FindBin::RealBin", "$FindBin::Bin", "${RealBin}", "${Bin}", "$RealBin", "$Bin"] {
            if let Some(rest) = p.strip_prefix(bin) {
                p = format!("{}{rest}", dir.display());
                break;
            }
        }
        if p.contains('$') {
            continue;
        }
        let p = PathBuf::from(p);
        if p.is_absolute() {
            v.push(p);
        } else if let Ok(cwd) = std::env::current_dir() {
            v.push(cwd.join(&p));
        }
    }
    v
}

/// The perl the script runs with, as its environment's install picks it: `CARAVAN_PERL` (a
/// path, or a version Caravan, plenv or perlbrew has), else the PATH perl. No cpanfile is read.
pub fn perl() -> Option<PathBuf> {
    let path_perl = || crate::perl::which("perl").map(|p| crate::perl::resolve_plenv_shim(&p).unwrap_or(p));
    match std::env::var("CARAVAN_PERL").ok().filter(|v| !v.is_empty()) {
        Some(v) if v == "system" => path_perl(),
        Some(v) if v.contains(['/', '\\']) => Some(v.into()),
        Some(v) => crate::perls::find_pinned(&v),
        None => path_perl(),
    }
}

/// The modules `script` uses that `perl`'s core and the script's lib directories don't have,
/// as compact specs (`Foo`, `Foo>=1.2`). A module that asks for a newer version than core's
/// stays: the install takes it from CPAN.
pub fn scan(script: &Path, perl: &Path) -> Result<Vec<String>, String> {
    let text = std::fs::read(script).map_err(|e| format!("{}: {e}", script.display()))?;
    let (used, libs) = scan_text(&String::from_utf8_lossy(&text));
    // the directory as given, as FindBin's $Bin has it (and no \\?\ form on Windows)
    let dir = std::path::absolute(script).ok().and_then(|p| p.parent().map(Path::to_path_buf)).unwrap_or_else(|| PathBuf::from("."));
    let dirs = lib_dirs(&dir, &libs);
    let p = crate::perl::Perl::detect_cached(perl).map_err(|e| format!("{}: {e:#}", perl.display()))?;
    let core = crate::perl::CoreList::load(&p);
    // core, and in perl's own lib: a distribution's minimal perl package can leave a module out
    let own: Vec<PathBuf> = ["privlibexp", "archlibexp"].iter().filter_map(|k| p.config.get(*k)).filter(|d| !d.is_empty()).map(PathBuf::from).collect();
    let file = |m: &str| format!("{}.pm", m.replace("::", "/"));
    let in_core = |m: &str, want: Option<&str>| {
        let crate::perl::CoreCount::Version(have) = core.count(m) else { return false };
        let new_enough = want.is_none_or(|w| have.as_deref().is_some_and(|h| !higher(w, h)));
        new_enough && (own.is_empty() || own.iter().any(|d| d.join(file(m)).is_file()))
    };
    Ok(used
        .into_iter()
        .filter(|u| !dirs.iter().any(|d| d.join(file(&u.module)).is_file()))
        .filter(|u| !in_core(&u.module, u.version.as_deref()))
        .map(|u| match u.version {
            Some(v) => format!("{}>={v}", u.module),
            None => u.module,
        })
        .collect())
}

/// The modules a block (as cpanfile text) names, in any of its declarations (several on a
/// line, `requires('Foo')`), so the scan adds only the others
pub fn block_modules(block: &str) -> Vec<String> {
    let re = regex::Regex::new(r#"\b(?:requires|recommends|suggests|conflicts|test_requires|build_requires|configure_requires|author_requires)\s*\(?\s*['"]([^'"]+)['"]"#).unwrap();
    re.captures_iter(block).map(|c| c[1].to_string()).collect()
}

/// The scan's specs for the modules that neither a block nor `--with` (`with`: their names) names
pub fn added(found: Vec<String>, block: Option<&str>, with: &[String]) -> Vec<String> {
    let mut listed = block.map(block_modules).unwrap_or_default();
    listed.extend(with.iter().cloned());
    found.into_iter().filter(|s| !listed.iter().any(|m| s == m || s.starts_with(&format!("{m}>=")))).collect()
}

/// `specs` as cpanfile lines, for the environment's cpanfile
pub fn cpanfile_lines(specs: &[String]) -> Result<String, String> {
    let mut s = String::from("# caravan run --auto\n");
    for spec in specs {
        let sp = crate::cpanfile_edit::parse_spec(spec).map_err(|e| format!("{e:#}"))?;
        s.push_str(&crate::cpanfile_edit::requires_stmt("requires", &sp));
        s.push('\n');
    }
    Ok(s)
}

/// `text` with `specs` in its cpanfile block, the one `inline_block` reads (the first): added to
/// the end of a `=for cpanfile` paragraph, or before the blank line ahead of `=end cpanfile`. With
/// no block, a new one goes after its `#!` line and the comments that follow it. The script's own
/// line endings (LF or CRLF) and a UTF-8 BOM at its start are kept.
pub fn write_block(text: &str, specs: &[String]) -> String {
    if let Some(rest) = text.strip_prefix('\u{feff}') {
        return format!("\u{feff}{}", write_block(rest, specs));
    }
    let nl = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let lines: Vec<&str> = text.split_inclusive('\n').collect();
    let add: String = specs.iter().map(|s| format!("{s}{nl}")).collect();
    let line = |l: &str| l.trim_end_matches(['\r', '\n']).to_string();
    let first = lines.iter().position(|l| {
        let l = line(l);
        l.trim_end() == "=begin cpanfile" || l == "=for cpanfile" || l.starts_with("=for cpanfile ")
    });
    if let Some(i) = first {
        if line(lines[i]).starts_with("=begin") {
            if let Some(j) = lines[i..].iter().position(|l| line(l).trim_end() == "=end cpanfile").map(|j| i + j) {
                // POD needs a blank line before =end: the new lines go before it
                let k = if j > i + 1 && line(lines[j - 1]).trim().is_empty() { j - 1 } else { j };
                let add = if k == j { format!("{add}{nl}") } else { add };
                return [lines[..k].concat(), add, lines[k..].concat()].concat();
            }
        } else {
            // the paragraph ends at a blank line or the next POD command
            let mut j = i + 1;
            while j < lines.len() && !line(lines[j]).trim().is_empty() && !lines[j].starts_with('=') {
                j += 1;
            }
            let mut before = lines[..j].concat();
            if !before.ends_with('\n') {
                before.push_str(nl);
            }
            return [before, add, lines[j..].concat()].concat();
        }
    }
    let mut j = 0;
    if lines.first().is_some_and(|l| l.starts_with("#!")) {
        j = 1;
    }
    while j < lines.len() && lines[j].starts_with('#') {
        j += 1;
    }
    let mut before = lines[..j].concat();
    if !before.is_empty() && !before.ends_with('\n') {
        before.push_str(nl);
    }
    [before, format!("=for cpanfile{nl}{add}=cut{nl}{nl}"), lines[j..].concat()].concat()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(text: &str) -> Vec<String> {
        scan_text(text)
            .0
            .into_iter()
            .map(|u| match u.version {
                Some(v) => format!("{}>={v}", u.module),
                None => u.module,
            })
            .collect()
    }

    #[test]
    fn use_lines_at_the_start_of_a_line() {
        let s = "use Foo;\nuse Bar 1.2 qw(x);\nuse Baz v1.2.3;\nuse Qux 2;\nuse Foo::Bar ();\nuse Foo;\n";
        assert_eq!(names(s), vec!["Foo", "Bar>=1.2", "Baz>=v1.2.3", "Qux>=2", "Foo::Bar"]);
        assert_eq!(names("use Foo $VERSION;\nuse Bar '1.0';\nuse JSON::PP 4\n  ;\n"), vec!["Foo", "Bar", "JSON::PP>=4"]);
        assert_eq!(names("use List::Util qw(sum);\nuse List::Util 1.63 qw(uniq);\nuse List::Util 1.5;\n"), vec!["List::Util>=1.63"], "the higher version");
        assert_eq!(names("\u{feff}use Foo;\nuse strict;\nuse common::sense;\nuse v5.36;\nuse 5.010;\n"), vec!["Foo", "common::sense"], "a BOM, pragmas, perl versions");
        assert_eq!(names("use the --help option\nuse namespace::autoclean;\n"), vec!["namespace::autoclean"]);
    }

    #[test]
    fn indented_require_pod_and_data_left_out() {
        let s = "if ($^O eq 'MSWin32') {\n    use Win32::File;\n}\nrequire Foo;\neval { require Bar };\n=head1 SYNOPSIS\n\nuse Pod::Example;\n\n=cut\nuse After::Pod;\n__END__\nuse Data::Section;\n";
        assert_eq!(names(s), vec!["After::Pod"]);
    }

    #[test]
    fn use_lib_paths() {
        assert_eq!(scan_text("use lib 'lib', \"$FindBin::Bin/../lib\";\n").1, vec!["lib", "$FindBin::Bin/../lib"]);
        assert_eq!(scan_text("use lib qw(lib local/lib/perl5);\n").1, vec!["lib", "local/lib/perl5"]);
        assert_eq!(scan_text("use lib $FindBin::Bin;\nuse lib $FindBin::Bin . '/lib', \"x\";\nuse lib ('a', \"b\");\n").1, vec!["$FindBin::Bin", "$FindBin::Bin/lib", "x", "a", "b"]);
        let cwd = std::env::current_dir().unwrap();
        let (dir, abs) = (cwd.join("s"), cwd.join("abs"));
        let d = lib_dirs(&dir, &["$FindBin::Bin/../lib".into(), "$x/lib".into(), abs.to_string_lossy().into_owned(), "rel".into()]);
        assert_eq!(d, [dir.join("lib"), PathBuf::from(format!("{}/../lib", dir.display())), abs, cwd.join("rel")]);
    }

    #[test]
    fn writes_a_new_block() {
        let s = "#!/usr/bin/env perl\n# a tool\nuse strict;\nuse Foo;\n";
        assert_eq!(write_block(s, &["Foo".into()]), "#!/usr/bin/env perl\n# a tool\n=for cpanfile\nFoo\n=cut\n\nuse strict;\nuse Foo;\n");
        assert!(crate::script::inline_block(&write_block(s, &["Foo".into()])).unwrap().contains("requires 'Foo';"));
    }

    #[test]
    fn adds_to_a_for_block() {
        let s = "=for cpanfile\nBar\n=cut\n\nuse Foo;\n";
        assert_eq!(write_block(s, &["Foo>=1.2".into()]), "=for cpanfile\nBar\nFoo>=1.2\n=cut\n\nuse Foo;\n");
        let s = "=for cpanfile Bar\n\n=cut\n";
        assert_eq!(write_block(s, &["Foo".into()]), "=for cpanfile Bar\nFoo\n\n=cut\n");
    }

    #[test]
    fn adds_to_a_begin_block() {
        let s = "=begin cpanfile\n\nrequires 'Bar';\n\n=end cpanfile\n\n=cut\n";
        assert_eq!(write_block(s, &["Foo".into()]), "=begin cpanfile\n\nrequires 'Bar';\nFoo\n\n=end cpanfile\n\n=cut\n");
        let s = "=begin cpanfile\nrequires 'Bar';\n=end cpanfile\n";
        assert_eq!(write_block(s, &["Foo".into()]), "=begin cpanfile\nrequires 'Bar';\nFoo\n\n=end cpanfile\n");
    }

    #[test]
    fn the_first_block_as_inline_block_reads_it() {
        let s = "=for cpanfile\nBar\n=cut\n\n=begin cpanfile\n\nrequires 'X';\n\n=end cpanfile\n";
        assert!(write_block(s, &["Foo".into()]).starts_with("=for cpanfile\nBar\nFoo\n=cut\n"));
    }

    #[test]
    fn bom_kept_first() {
        assert_eq!(write_block("\u{feff}use Foo;\n", &["Foo".into()]), "\u{feff}=for cpanfile\nFoo\n=cut\n\nuse Foo;\n");
    }

    #[test]
    fn crlf_kept() {
        assert_eq!(write_block("#!perl\r\nuse Foo;\r\n", &["Foo".into()]), "#!perl\r\n=for cpanfile\r\nFoo\r\n=cut\r\n\r\nuse Foo;\r\n");
    }

    #[test]
    fn block_modules_from_cpanfile_lines() {
        assert_eq!(block_modules("requires 'Foo', '1';\nrequires \"Bar\";\nrequires('Baz'); requires 'Two';\non test => sub { requires 'X' };\n"), vec!["Foo", "Bar", "Baz", "Two", "X"]);
        let found = vec!["Foo".into(), "Baz>=1.2".into(), "Qux>=2".into(), "W".into()];
        assert_eq!(added(found, Some("requires 'Foo';\nrequires 'Qux';\n"), &["W".into()]), vec!["Baz>=1.2"]);
    }
}
