//! Editing a cpanfile's requirements in place (`bead add` / `bead remove`): only the
//! `requires` lines change; comments, layout and everything else are kept.

use anyhow::{bail, Result};

/// A requirement from the command line: `Foo`, `Foo@1.2` (exactly), `Foo>=1.0,<2` (a range,
/// CPAN::Meta's operators straight after the name, as uv and pip write them).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Spec {
    pub module: String,
    pub version: Option<String>,
    /// where it comes from, if not CPAN's index: `url`, `dist`, `git`, `ref` (PER-82)
    pub opts: Vec<(String, String)>,
}

/// A `bead add` argument that names where a dist comes from rather than a module
#[derive(Debug, Clone, PartialEq)]
pub enum Source {
    /// a local archive or directory (as given), or an http(s) URL of an archive
    Url(String),
    /// a PAUSE path, AUTHOR/Foo-1.0.tar.gz
    Dist(String),
    Git { url: String, git_ref: Option<String> },
}

const ARCHIVE: [&str; 5] = [".tar.gz", ".tgz", ".tar.bz2", ".tbz", ".zip"];

fn is_archive(s: &str) -> bool {
    let l = s.to_ascii_lowercase();
    ARCHIVE.iter().any(|e| l.ends_with(e))
}

/// `Foo=SOURCE`: the module named before a source (not `Foo==1.0` or `Foo>=1.0`)
pub fn split_named(s: &str) -> Option<(&str, &str)> {
    let i = s.find('=')?;
    let (m, rest) = (&s[..i], &s[i + 1..]);
    (valid_module(m) && !rest.starts_with('=') && classify(rest).is_some()).then_some((m, rest))
}

/// What a `bead add` argument is, when it isn't a module name: a git repo (`URL@REF`), an
/// archive URL, a PAUSE path, or a local path (anything starting with `.`, `/` or `~`, or
/// that exists). `exists` is asked about paths.
pub fn classify_with(s: &str, exists: impl Fn(&str) -> bool) -> Option<Source> {
    let lower = s.to_ascii_lowercase();
    let urlish = ["http://", "https://", "git://", "ssh://", "file://"].iter().any(|p| lower.starts_with(p)) || lower.starts_with("git@");
    if urlish {
        // a repo: .git, or a forge's repo page; `URL.git@REF` names the ref
        if let Some(i) = s.find(".git@") {
            return Some(Source::Git { url: s[..i + 4].to_string(), git_ref: Some(s[i + 5..].to_string()) });
        }
        let forge = ["github.com/", "gitlab.com/", "bitbucket.org/", "codeberg.org/"].iter().any(|h| lower.contains(h));
        if lower.ends_with(".git") || lower.starts_with("git") || lower.starts_with("ssh://") || (forge && !is_archive(s)) {
            return Some(Source::Git { url: s.to_string(), git_ref: None });
        }
        if lower.starts_with("file://") {
            return Some(Source::Url(s.trim_start_matches("file://").to_string()));
        }
        return Some(Source::Url(s.to_string()));
    }
    // file:patches/x.tar.gz: a relative path, as URI::file reads it
    if let Some(rest) = s.strip_prefix("file:").filter(|r| !r.starts_with("//")) {
        return Some(Source::Url(rest.to_string()));
    }
    if s.starts_with(['.', '/', '~']) || exists(s) {
        return Some(Source::Url(s.to_string()));
    }
    // AUTHOR/Foo-1.0.tar.gz, or A/AU/AUTHOR/...: PAUSE ids are capitals, digits and -
    let parts: Vec<&str> = s.split('/').collect();
    let id = |p: &str| !p.is_empty() && p.chars().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '-');
    if parts.len() >= 2 && is_archive(s) && id(parts[0]) {
        let short = match parts.as_slice() {
            [a, b, c, rest @ ..] if a.len() == 1 && b.len() == 2 && id(c) && !rest.is_empty() => format!("{c}/{}", rest.join("/")),
            _ => s.to_string(),
        };
        return Some(Source::Dist(short));
    }
    None
}

pub fn classify(s: &str) -> Option<Source> {
    classify_with(s, |p| std::path::Path::new(p).exists())
}

pub fn parse_spec(s: &str) -> Result<Spec> {
    let s = s.trim();
    if let Some((m, v)) = s.split_once('~')
        && valid_module(m)
    {
        let r = v.trim().replace(' ', "");
        let r = if r.starts_with(['<', '>', '=', '!']) { r } else { format!(">={r}") };
        bail!("write the range right after the name: '{m}{r}' (cpanm's {m}~RANGE is for bead cpanm)");
    }
    let (module, version) = if let Some(i) = s.find(['<', '>', '=', '!']) {
        (s[..i].trim_end(), Some(normalize_range(&s[i..])?))
    } else if let Some((m, v)) = s.split_once('@') {
        (m, Some(format!("== {}", v.trim())))
    } else {
        (s, None)
    };
    if !valid_module(module) {
        bail!("not a module name: {module}");
    }
    Ok(Spec { module: module.to_string(), version: version.filter(|v| !v.is_empty() && v != "0"), opts: vec![] })
}

pub fn valid_module(m: &str) -> bool {
    !m.is_empty() && m.split("::").all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')) && !m.starts_with(|c: char| c.is_ascii_digit())
}

/// `>=1.0,<2` -> `>= 1.0, < 2`, CPAN::Meta's spelling
fn normalize_range(r: &str) -> Result<String> {
    let mut parts = vec![];
    for p in r.split(',').map(str::trim) {
        let i = p.find(|c: char| !matches!(c, '<' | '>' | '=' | '!')).unwrap_or(p.len());
        let (op, v) = (&p[..i], p[i..].trim());
        if !matches!(op, ">=" | "<=" | ">" | "<" | "==" | "!=") || v.is_empty() {
            bail!("not a version range: {r} (use >=, <=, >, <, == or !=, joined by commas)");
        }
        parts.push(format!("{op} {v}"));
    }
    // a lone minimum is written the usual cpanfile way: requires 'Foo', '1.0';
    if let [p] = parts.as_slice()
        && let Some(v) = p.strip_prefix(">= ")
    {
        return Ok(v.to_string());
    }
    Ok(parts.join(", "))
}

fn quote(s: &str) -> String {
    format!("'{}'", s.replace('\\', "\\\\").replace('\'', "\\'"))
}

fn requires_line(indent: &str, spec: &Spec) -> String {
    let mut l = format!("{indent}requires {}", quote(&spec.module));
    if let Some(v) = &spec.version {
        l.push_str(&format!(", {}", quote(v)));
    }
    for (k, v) in &spec.opts {
        l.push_str(&format!(", {k} => {}", quote(v)));
    }
    l.push(';');
    l
}

/// A line without its comment: up to the first `#` outside a quoted string, so that
/// `url => 'https://host/x.tar.gz#v1';` still ends its statement (PER-116)
fn code_part(line: &str) -> &str {
    let mut quote = None;
    let mut escaped = false;
    for (i, c) in line.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        match quote {
            Some(q) if c == '\\' => escaped = q == '"' || line[i + 1..].starts_with(['\\', '\'']),
            Some(q) if c == q => quote = None,
            Some(_) => {}
            None if c == '\'' || c == '"' => quote = Some(c),
            None if c == '#' => return &line[..i],
            None => {}
        }
    }
    line
}

/// `s` split at each `sep` outside a quoted string
fn split_code(s: &str, sep: char) -> Vec<&str> {
    let mut out = vec![];
    let (mut start, mut quote, mut escaped) = (0, None, false);
    for (i, c) in s.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        match quote {
            Some(_) if c == '\\' => escaped = true,
            Some(q) if c == q => quote = None,
            Some(_) => {}
            None if c == '\'' || c == '"' => quote = Some(c),
            None if c == sep => {
                out.push(&s[start..i]);
                start = i + c.len_utf8();
            }
            None => {}
        }
    }
    out.push(&s[start..]);
    out
}

/// A one-line `on 'test' => sub { requires 'Foo'; requires 'Bar' };` spread over lines, so
/// that it can be edited as any block; None if line `i` isn't one.
fn expand_one_line_block(lines: &[&str], i: usize) -> Option<Vec<String>> {
    let line = lines[i];
    let code = code_part(line);
    let open = code.find('{')?;
    let close = code.rfind('}')?;
    if close < open || code.matches('{').count() != code.matches('}').count() {
        return None;
    }
    let indent: String = line.chars().take_while(|c| c.is_whitespace()).collect();
    let comment = line[code.len()..].trim();
    let head = code[..=open].trim_end();
    let mut out = vec![if comment.is_empty() { head.to_string() } else { format!("{head} {comment}") }];
    for st in split_code(&code[open + 1..close], ';').into_iter().map(str::trim).filter(|s| !s.is_empty()) {
        out.push(format!("{indent}    {st};"));
    }
    out.push(format!("{indent}{}", code[close..].trim()));
    Some(out)
}

/// The last line of the statement starting at `i`: requires 'Foo',\n  dist => '...';
fn stmt_end(lines: &[&str], i: usize) -> usize {
    let mut j = i;
    while j + 1 < lines.len() && !code_part(lines[j]).trim_end().ends_with(';') {
        j += 1;
    }
    j
}

/// The module a `requires 'Foo' ...;` line declares, if the line is one.
fn requires_module(line: &str) -> Option<String> {
    let rest = line.trim_start().strip_prefix("requires")?;
    if !rest.starts_with([' ', '\t', '(']) {
        return None;
    }
    let rest = rest.trim_start().trim_start_matches('(').trim_start();
    let q = rest.chars().next().filter(|c| *c == '\'' || *c == '"')?;
    let end = rest[1..].find(q)?;
    Some(rest[1..1 + end].to_string())
}

/// Which `on 'phase' => sub {` block each line is in ("runtime" outside any), by brace depth.
fn phases(lines: &[&str]) -> Vec<String> {
    let mut out = vec![];
    let mut stack: Vec<(String, i32)> = vec![];
    let mut depth = 0i32;
    for l in lines {
        let code = code_part(l);
        out.push(stack.last().map(|(p, _)| p.clone()).unwrap_or_else(|| "runtime".into()));
        let t = code.trim_start();
        if let Some(rest) = t.strip_prefix("on ").or_else(|| t.strip_prefix("on(")) {
            let p = rest.trim_start().trim_start_matches(['\'', '"']);
            let name: String = p.chars().take_while(|c| c.is_ascii_alphanumeric()).collect();
            if code.contains('{') {
                stack.push((name, depth));
            }
        }
        depth += code.matches('{').count() as i32 - code.matches('}').count() as i32;
        while stack.last().is_some_and(|(_, d)| depth <= *d) {
            stack.pop();
        }
    }
    out
}

/// Add (or update) `spec` in `phase` ("runtime", "test", "develop", ...).
pub fn add(text: &str, spec: &Spec, phase: &str) -> String {
    let lines: Vec<&str> = text.lines().collect();
    if phase != "runtime"
        && let Some(i) = (0..lines.len()).find(|&i| opens_phase(lines[i], phase))
        && let Some(expanded) = expand_one_line_block(&lines, i)
    {
        let mut out: Vec<String> = lines.iter().map(|l| l.to_string()).collect();
        out.splice(i..=i, expanded);
        return add(&finish(out), spec, phase);
    }
    let ph = phases(&lines);
    let mut out: Vec<String> = lines.iter().map(|l| l.to_string()).collect();
    // an existing declaration in that phase: rewrite it, keeping its indentation
    if let Some(i) = (0..lines.len()).find(|&i| ph[i] == phase && requires_module(lines[i]).as_deref() == Some(&spec.module)) {
        let indent: String = lines[i].chars().take_while(|c| c.is_whitespace()).collect();
        out.splice(i..=stmt_end(&lines, i), [requires_line(&indent, spec)]);
        return finish(out);
    }
    if phase == "runtime" {
        // after the last top-level requires, else after the comments the file starts with
        // (bead init's), else at the top
        let lead = lines.iter().take_while(|l| l.trim_start().starts_with('#')).count();
        let at = (0..lines.len()).rev().find(|&i| ph[i] == "runtime" && requires_module(lines[i]).is_some()).map(|i| stmt_end(&lines, i) + 1).unwrap_or(lead);
        out.insert(at, requires_line("", spec));
        return finish(out);
    }
    // into an existing `on 'phase' => sub {` block, else a new one
    let opener = (0..lines.len()).find(|&i| opens_phase(lines[i], phase));
    match opener {
        Some(i) => {
            let last = (i + 1..lines.len()).take_while(|&j| ph[j] == phase).last().unwrap_or(i);
            let at = (i + 1..=last).rev().find(|&j| requires_module(lines[j]).is_some()).map(|j| stmt_end(&lines, j) + 1).unwrap_or(i + 1);
            out.insert(at, requires_line("    ", spec));
        }
        None => {
            if out.last().is_some_and(|l| !l.trim().is_empty()) {
                out.push(String::new());
            }
            out.push(format!("on '{phase}' => sub {{"));
            out.push(requires_line("    ", spec));
            out.push("};".into());
        }
    }
    finish(out)
}

/// Whether `line` opens an `on 'phase' => sub {` block
fn opens_phase(line: &str, phase: &str) -> bool {
    let t = code_part(line).trim_start();
    let Some(rest) = t.strip_prefix("on ").or_else(|| t.strip_prefix("on(")) else { return false };
    // 'test', "test" or a bare test, as phases() reads it
    let name: String = rest.trim_start().trim_start_matches(['(', '\'', '"']).chars().take_while(|c| c.is_ascii_alphanumeric()).collect();
    name == phase && t.contains('{')
}

/// Remove `module`'s requires lines (in any phase). None if it isn't declared.
pub fn remove(text: &str, module: &str) -> Option<String> {
    let lines: Vec<&str> = text.lines().collect();
    let mut keep = vec![];
    let mut i = 0;
    while i < lines.len() {
        if requires_module(lines[i]).as_deref() == Some(module) {
            i = stmt_end(&lines, i) + 1;
            continue;
        }
        keep.push(lines[i].to_string());
        i += 1;
    }
    (keep.len() != lines.len()).then(|| finish(keep))
}

fn finish(lines: Vec<String>) -> String {
    let mut s = lines.join("\n");
    s.push('\n');
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec(s: &str) -> Spec {
        parse_spec(s).unwrap()
    }

    #[test]
    fn specs() {
        assert_eq!(spec("Plack"), Spec { module: "Plack".into(), version: None, opts: vec![] });
        assert_eq!(spec("Plack@1.0047").version.as_deref(), Some("== 1.0047"));
        assert_eq!(spec("Plack>=1.0,<2").version.as_deref(), Some(">= 1.0, < 2"));
        assert_eq!(spec("Plack >= 1.0, < 2").version.as_deref(), Some(">= 1.0, < 2"));
        assert_eq!(spec("Plack==1.0047").version.as_deref(), Some("== 1.0047"));
        assert!(parse_spec("Plack~>= 1.0").unwrap_err().to_string().contains("'Plack>=1.0'"));
        assert!(parse_spec("Plack~>1.0").is_err());
        assert!(parse_spec("Plack=>1.0").is_err());
        assert_eq!(spec("Plack>=1.0").version.as_deref(), Some("1.0"));
        assert!(parse_spec("Foo-Bar").is_err());
        assert!(parse_spec("1Foo").is_err());
    }

    #[test]
    fn add_runtime() {
        assert_eq!(add("", &spec("Plack"), "runtime"), "requires 'Plack';\n");
        let cf = "# deps\nrequires 'Moo';\n\non 'test' => sub {\n    requires 'Test::More';\n};\n";
        assert_eq!(add(cf, &spec("Plack"), "runtime"), "# deps\nrequires 'Moo';\nrequires 'Plack';\n\non 'test' => sub {\n    requires 'Test::More';\n};\n");
        assert_eq!(add(cf, &spec("Moo@2.0"), "runtime"), "# deps\nrequires 'Moo', '== 2.0';\n\non 'test' => sub {\n    requires 'Test::More';\n};\n");
    }

    #[test]
    fn add_phase() {
        let cf = "requires 'Moo';\n\non 'test' => sub {\n    requires 'Test::More';\n};\n";
        assert_eq!(add(cf, &spec("Test::Deep"), "test"), "requires 'Moo';\n\non 'test' => sub {\n    requires 'Test::More';\n    requires 'Test::Deep';\n};\n");
        assert_eq!(add(cf, &spec("Test::More>=0.98"), "test"), "requires 'Moo';\n\non 'test' => sub {\n    requires 'Test::More', '0.98';\n};\n");
        assert_eq!(add("requires 'Moo';\n", &spec("Perl::Tidy"), "develop"), "requires 'Moo';\n\non 'develop' => sub {\n    requires 'Perl::Tidy';\n};\n");
        // a test requirement with the same name doesn't count as the runtime one
        assert_eq!(add(cf, &spec("Test::More"), "runtime"), "requires 'Moo';\nrequires 'Test::More';\n\non 'test' => sub {\n    requires 'Test::More';\n};\n");
    }

    #[test]
    fn sources() {
        let c = |s: &str| classify_with(s, |p| p == "vendor/Foo-1.0.tar.gz");
        let git = |u: &str, r: Option<&str>| Some(Source::Git { url: u.into(), git_ref: r.map(Into::into) });
        assert_eq!(c("./patches/PerlIO-eol-0.19.tar.gz"), Some(Source::Url("./patches/PerlIO-eol-0.19.tar.gz".into())));
        assert_eq!(c("vendor/Foo-1.0.tar.gz"), Some(Source::Url("vendor/Foo-1.0.tar.gz".into())));
        assert_eq!(c("file:vendor/Foo-1.0.tar.gz"), Some(Source::Url("vendor/Foo-1.0.tar.gz".into())));
        assert_eq!(c("ETHER/Try-Tiny-0.29.tar.gz"), Some(Source::Dist("ETHER/Try-Tiny-0.29.tar.gz".into())));
        assert_eq!(c("E/ET/ETHER/Try-Tiny-0.29.tar.gz"), Some(Source::Dist("ETHER/Try-Tiny-0.29.tar.gz".into())));
        assert_eq!(c("https://example.com/Foo-1.0.tar.gz"), Some(Source::Url("https://example.com/Foo-1.0.tar.gz".into())));
        assert_eq!(c("https://github.com/me/fork.git@v1.2"), git("https://github.com/me/fork.git", Some("v1.2")));
        assert_eq!(c("https://github.com/me/fork"), git("https://github.com/me/fork", None));
        assert_eq!(c("git@github.com:me/fork.git"), git("git@github.com:me/fork.git", None));
        assert_eq!(c("https://github.com/me/fork/archive/v1.tar.gz"), Some(Source::Url("https://github.com/me/fork/archive/v1.tar.gz".into())));
        assert_eq!(c("Plack"), None);
        assert_eq!(c("Plack@1.0"), None);
        assert_eq!(c("Plack>=1.0"), None);
        assert_eq!(split_named("Foo::Bar=./x.tar.gz"), Some(("Foo::Bar", "./x.tar.gz")));
        assert_eq!(split_named("Foo==1.0"), None);
        assert_eq!(split_named("Foo>=1.0"), None);
    }

    #[test]
    fn options_and_continuations() {
        let s = Spec { module: "Try::Tiny".into(), version: None, opts: vec![("dist".into(), "ETHER/Try-Tiny-0.29.tar.gz".into())] };
        assert_eq!(add("requires 'Moo';\n", &s, "runtime"), "requires 'Moo';\nrequires 'Try::Tiny', dist => 'ETHER/Try-Tiny-0.29.tar.gz';\n");
        // a two-line statement is replaced (and removed) whole, and new lines go after it
        let cf = "requires 'Try::Tiny', '== 0.28',\n  dist => 'ETHER/Try-Tiny-0.28.tar.gz';\nrequires 'Moo';\n";
        assert_eq!(add(cf, &s, "runtime"), "requires 'Try::Tiny', dist => 'ETHER/Try-Tiny-0.29.tar.gz';\nrequires 'Moo';\n");
        assert_eq!(remove(cf, "Try::Tiny").as_deref(), Some("requires 'Moo';\n"));
        let cf2 = "requires 'Moo',\n  '2.0';\n";
        assert_eq!(add(cf2, &spec("Plack"), "runtime"), "requires 'Moo',\n  '2.0';\nrequires 'Plack';\n");
        assert_eq!(add("# deps go here\n", &spec("Plack"), "runtime"), "# deps go here\nrequires 'Plack';\n");
    }

    #[test]
    fn remove_module() {
        let cf = "requires 'Moo';\nrequires \"Plack\", '1.0';\n";
        assert_eq!(remove(cf, "Plack").as_deref(), Some("requires 'Moo';\n"));
        assert_eq!(remove(cf, "Nope"), None);
    }

    #[test]
    fn hash_inside_quotes() {
        // PER-116: `#` in a quoted option isn't a comment; removing Foo kept eating lines
        let cf = "requires 'Foo', url => 'https://example.com/Foo-1.0.tar.gz#v1';\nrequires 'Bar', configure_args => \"CFLAGS=-D#X\";\nrequires 'Baz'; # a comment\n";
        assert_eq!(remove(cf, "Foo").as_deref(), Some("requires 'Bar', configure_args => \"CFLAGS=-D#X\";\nrequires 'Baz'; # a comment\n"));
        assert_eq!(remove(cf, "Bar").as_deref(), Some("requires 'Foo', url => 'https://example.com/Foo-1.0.tar.gz#v1';\nrequires 'Baz'; # a comment\n"));
        assert_eq!(code_part("requires 'It\\'s#here'; # c"), "requires 'It\\'s#here'; ");
    }

    #[test]
    fn one_line_phase_block() {
        // PER-116: added into the block, not after it into runtime
        let cf = "requires 'Try::Tiny';\non 'develop' => sub { requires 'Moo' }; # dev\n";
        assert_eq!(add(cf, &spec("Role::Tiny"), "develop"), "requires 'Try::Tiny';\non 'develop' => sub { # dev\n    requires 'Moo';\n    requires 'Role::Tiny';\n};\n");
        assert_eq!(add(cf, &spec("Moo>=2"), "develop"), "requires 'Try::Tiny';\non 'develop' => sub { # dev\n    requires 'Moo', '2';\n};\n");
        let two = "on test => sub { requires 'A'; requires 'B', '1.0'; };\n";
        assert_eq!(add(two, &spec("C"), "test"), "on test => sub {\n    requires 'A';\n    requires 'B', '1.0';\n    requires 'C';\n};\n");
    }
}
