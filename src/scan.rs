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

/// The `use` lines' modules and the `use lib` paths, as written. A line counts when what follows
/// the name reads as perl (`;`, a version, an import list), so a line of text in a string ("use
/// the ssh command") doesn't. Core pragmas (`strict`) come out later, with the other core
/// modules. A module used twice asks for the higher of its versions.
pub fn scan_text(text: &str) -> (Vec<Used>, Vec<String>) {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut used: Vec<Used> = vec![];
    let mut libs = vec![];
    let mut pod = false;
    // the heredocs a line opens, whose bodies follow it: (terminator, `<<~` indented)
    let mut heredocs: std::collections::VecDeque<(String, bool)> = Default::default();
    for line in text.lines() {
        if let Some((tag, indented)) = heredocs.front() {
            let end = if *indented { line.trim_start() } else { line };
            if end.trim_end_matches('\r') == tag {
                heredocs.pop_front();
            }
            continue;
        }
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
        heredocs.extend(heredoc_tags(line));
        let Some(rest) = line.strip_prefix("use").filter(|r| r.starts_with([' ', '\t'])) else { continue };
        let rest = rest.trim_start();
        if let Some(args) = rest.strip_prefix("lib").filter(|a| a.starts_with([' ', '\t', '(', '\'', '"', '$'])) {
            libs.extend(lib_paths(args));
            continue;
        }
        let name: String = rest.chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == ':').collect();
        // `use v5.36;` and `use 5.010;` ask for a perl version
        let perl_version = name.starts_with('v') && name[1..].starts_with(|c: char| c.is_ascii_digit());
        let named = name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_');
        if !named || perl_version || name.ends_with(':') {
            continue;
        }
        // `use Foo 1.2;`, `use Foo v1.2.3 qw(x);`: a number right after the name
        let after = rest[name.len()..].trim_start();
        let v: String = after.chars().take_while(|c| c.is_ascii_digit() || *c == '.' || *c == '_' || *c == 'v').collect();
        let ends = |r: &str| r.is_empty() || r.starts_with([' ', '\t', ';', '(', '\r']);
        let version = Some(v).filter(|v| v.trim_start_matches('v').starts_with(|c: char| c.is_ascii_digit()) && ends(&after[v.len()..]));
        let list = version.as_ref().map_or(after, |v| after[v.len()..].trim_start());
        if !(rest[name.len()..].is_empty() || rest[name.len()..].starts_with([' ', '\t', ';', '(', '\r'])) || !perl_args(list) {
            continue;
        }
        merge(&mut used, Used { module: name, version });
    }
    (used, libs)
}

/// Whether the text after `use NAME [VERSION]` reads as perl: nothing (the list goes on the next
/// line), `;`, a comment, an import list (`qw(...)`, `q{...}`, quotes, `(`, a variable), or a
/// bareword or `-flag` before `=>`, `,` or `;` (`use constant DEBUG => 0`, `use Mojo::Base -strict;`).
/// Two words in a row, as in text, don't.
fn perl_args(r: &str) -> bool {
    let r = r.trim_end();
    if r.is_empty() || r.starts_with([';', '#', '(', '\'', '"', '$', '@', '%', '\\', '{', '[', '+']) {
        return true;
    }
    // `use Mojo::Base -strict;`: a flag is a bareword too
    let r = r.strip_prefix('-').unwrap_or(r);
    let word: String = r.chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == ':').collect();
    if word.is_empty() {
        return false;
    }
    let next = r[word.len()..].trim_start();
    if matches!(word.as_str(), "qw" | "q" | "qq") && next.starts_with(|c: char| !c.is_ascii_alphanumeric() && c != '_' && c != ',' && c != ';' && c != '=') {
        return true;
    }
    if matches!(word.as_str(), "sub" | "map" | "grep" | "do") && next.starts_with('{') {
        return true;
    }
    // a word at the end of the line is text ("use the following"), not an argument
    !word.ends_with(':') && (next.starts_with("=>") || next.starts_with("->") || next.starts_with([',', ';', '(']))
}

/// The modules `-e` code's `use` statements name (`-E 'use Path::Tiny; say path(".")'`), and its
/// `use lib` paths: each statement, split at `;` and new lines outside quotes and comments, as
/// a script's line
pub fn code_modules(code: &str) -> (Vec<Used>, Vec<String>) {
    let (mut used, mut libs) = (vec![], vec![]);
    for stmt in statements(code) {
        let (u, l) = scan_text(&format!("{};\n", stmt.trim_start()));
        for u in u {
            merge(&mut used, u);
        }
        libs.extend(l);
    }
    (used, libs)
}

/// `code` split into statements at `;` and new lines, but not in a quoted string; a comment
/// runs to the end of its line
fn statements(code: &str) -> Vec<String> {
    let (mut out, mut cur) = (vec![], String::new());
    let (mut quote, mut escaped, mut comment) = (None, false, false);
    for c in code.chars() {
        if comment {
            if c == '\n' {
                comment = false;
                out.push(std::mem::take(&mut cur));
            }
            continue;
        }
        if let Some(q) = quote {
            cur.push(c);
            if std::mem::take(&mut escaped) {
                continue;
            }
            if c == '\\' {
                escaped = true;
            } else if c == q {
                quote = None;
            }
            continue;
        }
        match c {
            '\'' | '"' => {
                quote = Some(c);
                cur.push(c);
            }
            '#' => comment = true,
            ';' | '\n' => out.push(std::mem::take(&mut cur)),
            _ => cur.push(c),
        }
    }
    out.push(cur);
    out
}

/// The heredocs a line opens (`<<EOF`, `<<"EOF"`, `<<'EOF'`, `<<~EOF`), in order. A `<<` before
/// a space or a number is a shift. A `<<` in a string or a comment counts too: that's rare.
fn heredoc_tags(line: &str) -> Vec<(String, bool)> {
    let mut tags = vec![];
    let mut rest = line;
    while let Some(i) = rest.find("<<") {
        let mut r = &rest[i + 2..];
        let indented = r.starts_with('~');
        if indented {
            r = &r[1..];
        }
        let tag = match r.chars().next() {
            Some(q @ ('"' | '\'')) => r[1..].find(q).map(|end| (r[1..1 + end].to_string(), 2 + end)),
            Some(c) if c.is_ascii_alphabetic() || c == '_' => {
                let t: String = r.chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '_').collect();
                let n = t.len();
                Some((t, n))
            }
            _ => None,
        };
        match tag {
            Some((t, n)) => {
                tags.push((t, indented));
                rest = &r[n..];
            }
            None => rest = r,
        }
    }
    tags
}

/// `u` added to `used`: a module already there keeps the higher of the two versions
fn merge(used: &mut Vec<Used>, u: Used) {
    match used.iter_mut().find(|x| x.module == u.module) {
        Some(x) => {
            if let Some(v) = u.version
                && x.version.as_deref().is_none_or(|old| higher(&v, old))
            {
                x.version = Some(v);
            }
        }
        None => used.push(u),
    }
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

/// What `caravan run`'s perl arguments say: the script (None with `-e`, `-E` or no file), the
/// modules `-M` and `-m` load, and the `-I` directories
#[derive(Debug, Default, PartialEq)]
pub struct CommandLine {
    pub script: Option<String>,
    pub modules: Vec<Used>,
    pub inc: Vec<String>,
    /// the code `-e` and `-E` give
    pub code: Vec<String>,
}

/// Read perl's switches as perl does: bundled (`-wMFoo`), `-e CODE`, `-I DIR` or `-IDIR`, `-MFoo`,
/// `-MFoo=a,b`, `-M'Foo 1.2'`; `-M-Foo` (no Foo) loads nothing. The script is the first
/// argument after them. A target that isn't a switch (a script, a command) is the script.
pub fn command_line(rest: &[String]) -> CommandLine {
    let mut c = CommandLine::default();
    let mut code = false;
    let mut i = 0;
    while i < rest.len() {
        let a = &rest[i];
        if a == "--" {
            c.script = rest.get(i + 1).cloned();
            break;
        }
        // `-`: the program comes from stdin
        if a == "-" {
            break;
        }
        if !a.starts_with('-') {
            c.script = Some(a.clone());
            break;
        }
        let chars: Vec<char> = a[1..].chars().collect();
        let mut j = 0;
        while j < chars.len() {
            let ch = chars[j];
            let value: String = chars[j + 1..].iter().collect();
            match ch {
                'e' | 'E' | 'I' => {
                    let v = if value.is_empty() {
                        i += 1;
                        rest.get(i).cloned().unwrap_or_default()
                    } else {
                        value
                    };
                    if ch == 'I' {
                        c.inc.push(v);
                    } else {
                        code = true;
                        c.code.push(v);
                    }
                    break;
                }
                'M' | 'm' => {
                    let v = value.trim_start();
                    if !v.starts_with('-') {
                        let name: String = v.chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == ':').collect();
                        let after = v[name.len()..].trim_start();
                        let ver: String = after.chars().take_while(|c| c.is_ascii_digit() || *c == '.' || *c == '_' || *c == 'v').collect();
                        let version = Some(ver).filter(|v| v.trim_start_matches('v').starts_with(|c: char| c.is_ascii_digit()) && after[v.len()..].chars().next().is_none_or(char::is_whitespace));
                        // -Mv5.36 asks for a perl version
                        let perl_version = name.starts_with('v') && name[1..].starts_with(|c: char| c.is_ascii_digit());
                        if name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_') && !name.ends_with(':') && !perl_version {
                            merge(&mut c.modules, Used { module: name, version });
                        }
                    }
                    break;
                }
                // -l and -0 take digits (-l0, -0777), and switches can follow them (-lne)
                'l' | '0' => {
                    j += 1;
                    let hex = ch == '0' && chars.get(j) == Some(&'x');
                    if hex {
                        j += 1;
                    }
                    while j < chars.len() && (chars[j].is_ascii_digit() || (hex && chars[j].is_ascii_hexdigit())) {
                        j += 1;
                    }
                }
                // -d and -dt take the rest only with a `:` (-d:NYTProf); -de 1 is -d -e 1
                'd' => {
                    j += 1;
                    if chars.get(j) == Some(&'t') {
                        j += 1;
                    }
                    if chars.get(j) == Some(&':') {
                        break;
                    }
                }
                // -C takes digits or the letters IOEioSDAL (-CSDA), then more switches (-CSe)
                'C' => {
                    j += 1;
                    if chars.get(j).is_some_and(char::is_ascii_digit) {
                        while chars.get(j).is_some_and(char::is_ascii_digit) {
                            j += 1;
                        }
                    } else {
                        while chars.get(j).is_some_and(|c| "IOEioSDAL".contains(*c)) {
                            j += 1;
                        }
                    }
                }
                // a value of their own, the rest of the argument
                'i' | 'D' | 'x' | 'V' | 'F' => break,
                _ => j += 1,
            }
        }
        i += 1;
    }
    if code {
        c.script = None;
    }
    c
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

/// The modules `script` uses, and the command line's `-M` modules (`extra`), that `perl`'s
/// core, the script's lib directories and the `-I` directories (`inc`) don't have, as compact
/// specs (`Foo`, `Foo>=1.2`). A module that asks for a newer version than core's stays: the
/// install takes it from CPAN.
pub fn scan(script: Option<&Path>, extra: Vec<Used>, inc: &[String], perl: &Path) -> Result<Vec<String>, String> {
    let mut used = vec![];
    for u in extra {
        merge(&mut used, u);
    }
    let mut dirs: Vec<PathBuf> = inc.iter().filter_map(|d| std::path::absolute(d).ok()).collect();
    if let Some(script) = script {
        let text = std::fs::read(script).map_err(|e| format!("{}: {e}", script.display()))?;
        let (from_script, libs) = scan_text(&String::from_utf8_lossy(&text));
        for u in from_script {
            merge(&mut used, u);
        }
        // the directory as given, as FindBin's $Bin has it (and no \\?\ form on Windows)
        let dir = std::path::absolute(script).ok().and_then(|p| p.parent().map(Path::to_path_buf)).unwrap_or_else(|| PathBuf::from("."));
        dirs.extend(lib_dirs(&dir, &libs));
    }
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

/// The modules a block (as cpanfile text) requires (several on a line, `requires('Foo')`), so
/// the scan adds only the others. `recommends`, `suggests` and `conflicts` don't install a
/// module, and a comment (`# requires 'Foo';`) isn't a declaration, so they leave it to the scan.
pub fn block_modules(block: &str) -> Vec<String> {
    let re = regex::Regex::new(r#"\b(?:requires|test_requires|build_requires|configure_requires)\s*\(?\s*['"]([^'"]+)['"]"#).unwrap();
    // comments out, lines kept: a declaration can span lines (`requires(\n 'Foo',\n)`)
    let code: String = block.lines().map(|l| format!("{}\n", code_part(l))).collect();
    re.captures_iter(&code).map(|c| c[1].to_string()).collect()
}

/// A cpanfile line up to its comment: a `#` outside quotes
fn code_part(line: &str) -> &str {
    let mut quote = None;
    let mut escaped = false;
    for (i, c) in line.char_indices() {
        if std::mem::take(&mut escaped) {
            continue;
        }
        match (quote, c) {
            (Some(_), '\\') => escaped = true,
            (None, '#') => return &line[..i],
            (None, '\'' | '"') => quote = Some(c),
            (Some(q), _) if c == q => quote = None,
            _ => {}
        }
    }
    line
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
        assert_eq!(names("\u{feff}use Foo;\nuse strict;\nuse common::sense;\nuse v5.36;\nuse 5.010;\n"), vec!["Foo", "strict", "common::sense"], "a BOM, perl versions");
        assert_eq!(names("use aliased 'Foo::Bar';\nuse autovivification;\nuse constant DEBUG => 0;\nuse Mojo::Base -strict, -signatures;\nuse parent -norequire, 'X';\nuse Exporter\n  qw(import);\nuse POSIX qw/floor/;\nuse Getopt::Long ();\n"),
            vec!["aliased", "autovivification", "constant", "Mojo::Base", "parent", "Exporter", "POSIX", "Getopt::Long"], "lowercase CPAN names, import lists");
        assert_eq!(names("use the --help option\nuse the ssh command like with the remote host use.\nuse pgBadger as follow to exclude\nuse Foo to do this\nuse namespace::autoclean;\n"), vec!["namespace::autoclean"], "text in a string");
        assert_eq!(names("use the following:\nuse the following\nuse Try::Tiny q{try}, qq{catch};\nuse Foo bar;\n"), vec!["Try::Tiny", "Foo"], "q and qq lists, a bareword before ;");
        assert_eq!(names("use local::lib File::Spec->catdir($Bin, 'local');\nuse Filter::Simple sub { 1 };\nuse Foo path('x');\n"), vec!["local::lib", "Filter::Simple", "Foo"], "calls and blocks");
    }

    #[test]
    fn heredocs_left_out() {
        let s = "print <<'HELP', <<~EOT;\nuse the 'json' format\nHELP\nuse it; otherwise\n  EOT\nuse Foo;\nmy $x = 1 << 2;\nuse Bar;\nprint <<\"X\" . 1;\nuse this, or that\nX\nuse Baz;\n";
        assert_eq!(names(s), vec!["Foo", "Bar", "Baz"]);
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
    fn perl_switches() {
        let v = |a: &[&str]| command_line(&a.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        let mods = |c: &CommandLine| c.modules.iter().map(|u| u.module.clone()).collect::<Vec<_>>();
        let c = v(&["-MText::Table::Tiny", "-e", "print 1"]);
        assert_eq!((c.script.clone(), mods(&c)), (None, vec!["Text::Table::Tiny".to_string()]));
        let c = v(&["-wMFoo=a,b", "-mBar", "-M-Baz", "-Ilib", "-I", "vendor", "app.pl", "-MNot::Ours"]);
        assert_eq!((c.script.clone(), mods(&c), c.inc.clone()), (Some("app.pl".into()), vec!["Foo".to_string(), "Bar".into()], vec!["lib".to_string(), "vendor".into()]));
        assert_eq!(v(&["-MFoo 1.2", "x.pl"]).modules, vec![Used { module: "Foo".into(), version: Some("1.2".into()) }]);
        assert_eq!(v(&["app.pl", "-e"]).script, Some("app.pl".into()), "after the script, the script's arguments");
        assert_eq!(v(&["-le", "print 1"]).script, None);
        assert_eq!(v(&["-l0MFoo", "x.pl"]).modules.len(), 1, "-l's digits, then -M");
        assert_eq!(v(&["-lane", "print"]).script, None);
        assert_eq!(v(&["-i.bak", "-p", "--", "-x.pl"]).script, Some("-x.pl".into()));
        assert_eq!(mods(&v(&["-Mv5.36", "-MFoo", "-e", "1"])), vec!["Foo"], "-Mv5.36 is a perl version");
        assert_eq!(v(&["-MFoo", "-de", "1"]).script, None, "-de is -d -e");
        assert_eq!(mods(&v(&["-dMFoo", "x.pl"])), vec!["Foo"]);
        assert_eq!(v(&["-d:NYTProf", "x.pl"]).script, Some("x.pl".into()));
        assert_eq!(v(&["-MFoo", "-CSe", "1"]).script, None, "-CS, then -e");
        assert_eq!(mods(&v(&["-CSDAMFoo", "x.pl"])), vec!["Foo"]);
        assert_eq!(v(&["-MFoo", "-", "arg"]).script, None, "- is stdin");
        assert_eq!(v(&["-MFoo", "-M Foo 1.2", "-e", "1"]).modules, vec![Used { module: "Foo".into(), version: Some("1.2".into()) }], "a module twice");
        assert_eq!(v(&["-MJSON::XS 4.0 qw(x)", "-e", "1"]).modules[0].version.as_deref(), Some("4.0"), "a version before imports");
        assert_eq!(v(&["-le", "print 1", "-E", "say 2"]).code, vec!["print 1", "say 2"], "-e and -E code");
        let names = |code: &str| code_modules(code).0.into_iter().map(|u| u.module).collect::<Vec<_>>();
        assert_eq!(names("use Path::Tiny; use JSON::PP 4 qw(decode_json);say path('.')"), vec!["Path::Tiny", "JSON::PP"]);
        assert_eq!(names("print 'use the force'; my $x = 1;\n  use Foo::Bar;\n"), vec!["Foo::Bar"], "a statement, indented or not; text in a string doesn't start one");
        assert_eq!(names("say \"use strict; use Path::Tiny;\"; say 'x; use Foo;'; # ; use Bar;\nuse Baz;"), vec!["Baz"], "a ; in a string or a comment");
        assert_eq!(code_modules("use lib 'local'; use MyApp;").1, vec!["local"]);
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
        assert_eq!(block_modules("# requires 'Old';\nrequires 'A'; # requires 'B';\nsuggests 'S';\nrecommends 'R';\nconflicts 'C';\nrequires 'H', '== 1'; # '#'\n"), vec!["A", "H"], "comments and declarations that don't install");
        assert_eq!(block_modules("requires(\n    'Try::Tiny',\n    '== 0.30',\n);\nrequires 'E', 'a\\'#'; requires 'F';\n"), vec!["Try::Tiny", "E", "F"], "across lines, an escaped quote");
        let found = vec!["Foo".into(), "Baz>=1.2".into(), "Qux>=2".into(), "W".into()];
        assert_eq!(added(found, Some("requires 'Foo';\nrequires 'Qux';\n"), &["W".into()]), vec!["Baz>=1.2"]);
    }
}
