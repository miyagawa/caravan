//! Editing a cpanfile's requirements in place (`bead add` / `bead remove`): only the
//! `requires` statements change; comments, layout and everything else are kept.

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
        return Some(Source::Url(s.to_string()));
    }
    // file:patches/x.tar.gz: a relative path, as URI::file reads it (decoded when it's added)
    // (not a module name: File::pushd)
    if s.starts_with("file:") && !s.starts_with("file::") {
        return Some(Source::Url(s.to_string()));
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
    // a range CPAN::Meta::Requirements can't read is refused here, before the cpanfile changes
    if let Some(v) = &version
        && let Err(e) = crate::requirements::Requirement::parse(v)
    {
        bail!("{module}: {e}");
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

/// `requires 'Foo', '1.0', dist => '...';`, with the keyword given (`requires`, `test_requires`, ...)
pub(crate) fn requires_stmt(keyword: &str, spec: &Spec) -> String {
    let mut l = format!("{keyword} {}", quote(&spec.module));
    if let Some(v) = &spec.version {
        l.push_str(&format!(", {}", quote(v)));
    }
    for (k, v) in &spec.opts {
        l.push_str(&format!(", {k} => {}", quote(v)));
    }
    l.push(';');
    l
}

// The cpanfile is read as Perl statements, so that an edit changes exactly one statement and
// knows which block it's in. Tokens: quoted strings (also q qq qw qr m, and a `=~ /.../`),
// comments and POD (skipped), barewords, braces, semicolons, other punctuation. Heredocs
// aren't read; a cpanfile has none.

#[derive(Debug, Clone, PartialEq)]
enum Tok {
    Word(String),
    Str(String),
    Open,
    Close,
    Semi,
    Punct(u8),
}

struct Token {
    tok: Tok,
    start: usize,
    end: usize,
}

/// Where the string whose body starts at `i` ends: its closing delimiter and just past it (the
/// end of the text if it isn't closed); brackets nest
fn string_end(b: &[u8], mut i: usize, open: u8) -> (usize, usize) {
    let close = match open {
        b'(' => b')',
        b'[' => b']',
        b'{' => b'}',
        b'<' => b'>',
        c => c,
    };
    let mut depth = 0;
    while i < b.len() {
        match b[i] {
            b'\\' => i += 1,
            c if c == close && depth == 0 => return (i, i + 1),
            c if c == close => depth -= 1,
            c if c == open && open != close => depth += 1,
            _ => {}
        }
        i += 1;
    }
    (b.len(), b.len())
}

/// A quoted string's value: `\\` and `\'` in single quotes, any `\x` as x in double ones
/// (near enough for module names and URLs)
fn unescape(s: &str, q: u8) -> String {
    let mut out = String::new();
    let mut it = s.chars().peekable();
    while let Some(c) = it.next() {
        match it.peek() {
            Some(&n) if c == '\\' && (q != b'\'' || n == '\\' || n == '\'') => {
                out.push(n);
                it.next();
            }
            _ => out.push(c),
        }
    }
    out
}

fn tokenize(text: &str) -> (Vec<Token>, Vec<(usize, usize)>) {
    let b = text.as_bytes();
    let (mut toks, mut comments) = (vec![], vec![]);
    let mut i = 0;
    let skip_ws = |mut j: usize| {
        while j < b.len() && b[j].is_ascii_whitespace() {
            j += 1;
        }
        j
    };
    while i < b.len() {
        let c = b[i];
        let start = i;
        let tok = match c {
            c if c.is_ascii_whitespace() => {
                i += 1;
                continue;
            }
            b'#' => {
                i = text[i..].find('\n').map_or(b.len(), |n| i + n);
                comments.push((start, i));
                continue;
            }
            // POD: from a line starting with =word to the =cut line
            b'=' if (i == 0 || b[i - 1] == b'\n') && b.get(i + 1).is_some_and(u8::is_ascii_alphabetic) => {
                loop {
                    let le = text[i..].find('\n').map_or(b.len(), |n| i + n);
                    let cut = text[i..le].starts_with("=cut");
                    i = (le + 1).min(b.len());
                    if cut || i >= b.len() {
                        break;
                    }
                }
                comments.push((start, i));
                continue;
            }
            b'\'' | b'"' | b'`' => {
                let (body, end) = string_end(b, i + 1, c);
                i = end;
                Tok::Str(unescape(&text[start + 1..body], c))
            }
            b'{' => {
                i += 1;
                Tok::Open
            }
            b'}' => {
                i += 1;
                Tok::Close
            }
            b';' => {
                i += 1;
                Tok::Semi
            }
            c if c.is_ascii_alphanumeric() || c == b'_' => {
                while i < b.len() && (b[i].is_ascii_alphanumeric() || matches!(b[i], b'_' | b':' | b'.')) {
                    i += 1;
                }
                let w = &text[start..i];
                if w == "__END__" || w == "__DATA__" {
                    break;
                }
                let j = skip_ws(i);
                match b.get(j) {
                    // q(...), qw/.../, m{...}: a string, unless it's `q => 1` or `q, ...`
                    Some(&d) if matches!(w, "q" | "qq" | "qw" | "qr" | "m") && !d.is_ascii_alphanumeric() && !matches!(d, b'_' | b',' | b'=' | b';' | b')') && d < 0x80 => {
                        let (body, end) = string_end(b, j + 1, d);
                        i = end;
                        Tok::Str(text[j + 1..body].to_string())
                    }
                    _ => Tok::Word(w.to_string()),
                }
            }
            // =~ /regex/
            b'~' if i > 0 && matches!(b[i - 1], b'=' | b'!') && b.get(skip_ws(i + 1)) == Some(&b'/') => {
                let j = skip_ws(i + 1);
                toks.push(Token { tok: Tok::Punct(b'~'), start, end: i + 1 });
                let (body, end) = string_end(b, j + 1, b'/');
                i = end;
                toks.push(Token { tok: Tok::Str(text[j + 1..body].to_string()), start: j, end: i });
                continue;
            }
            c if c >= 0x80 => {
                i += 1;
                while i < b.len() && (0x80..0xc0).contains(&b[i]) {
                    i += 1;
                }
                Tok::Punct(0x80)
            }
            c => {
                i += 1;
                Tok::Punct(c)
            }
        };
        toks.push(Token { tok, start, end: i });
    }
    (toks, comments)
}

/// A block a statement is in: `on 'test' => sub { ... }`, or one whose contents may not
/// apply (feature, if, unless, osname, anything else)
#[derive(Debug, Clone, PartialEq)]
enum Block {
    Phase(String),
    Cond,
}

#[derive(Debug)]
struct Stmt {
    /// from its first token to just past its `;` (or its last token, at a block's end)
    start: usize,
    end: usize,
    /// the blocks it's in, outermost first
    ctx: Vec<Block>,
    /// its first tokens, before any block
    toks: Vec<Tok>,
    /// the first block it opens: its `{` and `}`, and which kind
    body: Option<(usize, usize, Block)>,
}

/// The phase a requires-like keyword names (`test_requires` is `on 'test' => sub { requires }`)
fn requires_keyword(kw: &str) -> Option<Option<&'static str>> {
    match kw {
        "requires" => Some(None),
        "test_requires" => Some(Some("test")),
        "author_requires" => Some(Some("develop")),
        "build_requires" => Some(Some("build")),
        "configure_requires" => Some(Some("configure")),
        _ => None,
    }
}

impl Stmt {
    fn keyword(&self) -> Option<&str> {
        match self.toks.first() {
            Some(Tok::Word(w)) => Some(w),
            _ => None,
        }
    }

    /// The module of a `requires 'Foo' ...` (or `requires("Foo", ...)`) statement
    fn module(&self) -> Option<&str> {
        requires_keyword(self.keyword()?)?;
        self.first_arg()
    }

    /// The module of a `requires`, `recommends` or `suggests` statement
    fn any_module(&self) -> Option<&str> {
        match self.keyword()? {
            "recommends" | "suggests" => self.first_arg(),
            _ => self.module(),
        }
    }

    fn first_arg(&self) -> Option<&str> {
        match self.toks[1..].iter().find(|t| **t != Tok::Punct(b'(')) {
            Some(Tok::Str(s)) => Some(s),
            _ => None,
        }
    }

    /// Which phase it's a requirement of; None inside a feature, `if` or other block
    fn phase(&self) -> Option<String> {
        if self.ctx.contains(&Block::Cond) {
            return None;
        }
        if let Some(Some(p)) = self.keyword().and_then(requires_keyword) {
            return Some(p.to_string());
        }
        Some(self.ctx.iter().rev().find_map(|b| if let Block::Phase(p) = b { Some(p.clone()) } else { None }).unwrap_or_else(|| "runtime".into()))
    }

    /// The version argument of a requires statement: the one after the module, unless that's
    /// an option (`dist => ...`)
    fn version(&self) -> Option<String> {
        let i = self.toks.iter().position(|t| matches!(t, Tok::Str(_)))?;
        match &self.toks[i + 1..] {
            [Tok::Punct(b','), Tok::Str(v) | Tok::Word(v), rest @ ..] if rest.first() != Some(&Tok::Punct(b'=')) => Some(v.clone()),
            _ => None,
        }
    }

    fn ends_with_semi(&self, text: &str) -> bool {
        text[..self.end].ends_with(';')
    }
}

struct Cur {
    start: usize,
    end: usize,
    toks: Vec<Tok>,
    body: Option<(usize, Option<usize>, Block)>,
    /// its block just closed: the statement ends there unless it goes on (`else`, `,`)
    after_block: bool,
}

/// What a `{` opens, from the statement's tokens before it
fn block_kind(toks: &[Tok]) -> Block {
    if toks.first() == Some(&Tok::Word("on".into()))
        && let Some(Tok::Str(p) | Tok::Word(p)) = toks[1..].iter().find(|t| **t != Tok::Punct(b'('))
    {
        return Block::Phase(p.clone());
    }
    Block::Cond
}

/// The cpanfile's statements, nested ones included, in order of where they start
fn scan(text: &str) -> (Vec<Stmt>, Vec<(usize, usize)>) {
    let (tokens, comments) = tokenize(text);
    let mut out = vec![];
    let mut ctx: Vec<Block> = vec![];
    let mut suspended: Vec<Option<Cur>> = vec![];
    let mut cur: Option<Cur> = None;
    let finish = |c: Cur, ctx: &[Block], out: &mut Vec<Stmt>| {
        let body = c.body.map(|(o, cl, k)| (o, cl.unwrap_or(text.len()), k));
        out.push(Stmt { start: c.start, end: c.end, ctx: ctx.to_vec(), toks: c.toks, body });
    };
    for t in tokens {
        if cur.as_ref().is_some_and(|c| c.after_block)
            && !matches!(&t.tok, Tok::Semi | Tok::Punct(b',' | b'=' | b'-' | b'.'))
            && !matches!(&t.tok, Tok::Word(w) if w == "else" || w == "elsif")
        {
            finish(cur.take().unwrap(), &ctx, &mut out);
        }
        match t.tok {
            Tok::Semi => {
                if let Some(mut c) = cur.take() {
                    c.end = t.end;
                    finish(c, &ctx, &mut out);
                }
            }
            Tok::Open => {
                let c = cur.get_or_insert_with(|| Cur { start: t.start, end: t.end, toks: vec![], body: None, after_block: false });
                c.after_block = false;
                let kind = if c.body.is_none() {
                    let k = block_kind(&c.toks);
                    c.body = Some((t.start, None, k.clone()));
                    k
                } else {
                    Block::Cond
                };
                ctx.push(kind);
                suspended.push(cur.take());
            }
            Tok::Close => {
                if let Some(c) = cur.take() {
                    finish(c, &ctx, &mut out);
                }
                let Some(outer) = suspended.pop() else { continue };
                ctx.pop();
                cur = outer;
                if let Some(c) = &mut cur {
                    if let Some((_, cl @ None, _)) = &mut c.body {
                        *cl = Some(t.start);
                    }
                    c.end = t.end;
                    c.after_block = true;
                }
            }
            tok => {
                let c = cur.get_or_insert_with(|| Cur { start: t.start, end: t.end, toks: vec![], body: None, after_block: false });
                c.after_block = false;
                if c.body.is_none() && c.toks.len() < 8 {
                    c.toks.push(tok);
                }
                c.end = t.end;
            }
        }
    }
    if let Some(c) = cur {
        finish(c, &ctx, &mut out);
    }
    // blocks never closed
    while let Some(s) = suspended.pop() {
        ctx.pop();
        if let Some(mut c) = s {
            c.end = text.len();
            finish(c, &ctx, &mut out);
        }
    }
    out.sort_by_key(|s| s.start);
    (out, comments)
}

fn line_start(text: &str, i: usize) -> usize {
    text[..i].rfind('\n').map_or(0, |n| n + 1)
}

/// Where the line holding `i` ends: its `\n` (or `\r\n`), or the end of the text
fn line_end(text: &str, i: usize) -> usize {
    let e = text[i..].find('\n').map_or(text.len(), |n| i + n);
    if e > i && text.as_bytes()[e - 1] == b'\r' { e - 1 } else { e }
}

/// Past the line ending at `le` (from line_end)
fn next_line(text: &str, le: usize) -> usize {
    if text[le..].starts_with("\r\n") {
        le + 2
    } else {
        (le + 1).min(text.len())
    }
}

fn blank_or_comment(s: &str) -> bool {
    let t = s.trim();
    t.is_empty() || t.starts_with('#')
}

fn newline(text: &str) -> &'static str {
    if text.contains("\r\n") { "\r\n" } else { "\n" }
}

fn indent_at(text: &str, i: usize) -> &str {
    let ls = line_start(text, i);
    let line = &text[ls..];
    &line[..line.len() - line.trim_start_matches([' ', '\t']).len()]
}

/// `stmt` put after the statement ending at `end` (given a `;` if it has none): on a line of
/// its own when nothing but a comment follows on that line, else on the same line
fn insert_after(text: &str, s: &Stmt, stmt: &str) -> String {
    let (head, tail) = text.split_at(s.end);
    let semi = if s.ends_with_semi(text) { "" } else { ";" };
    let le = line_end(text, s.end);
    if blank_or_comment(&text[s.end..le]) {
        let (rest, after) = tail.split_at(le - s.end);
        format!("{head}{semi}{rest}{}{}{stmt}{after}", newline(text), indent_at(text, s.start))
    } else {
        format!("{head}{semi} {stmt}{tail}")
    }
}

fn terminated(mut s: String) -> String {
    if !s.is_empty() && !s.ends_with('\n') {
        s.push('\n');
    }
    s
}

/// A one-line `on 'test' => sub { requires 'Foo'; requires 'Bar' };` spread over lines, so
/// that it can be added to as any block; None if it has a comment inside.
fn expand_one_line_block(text: &str, stmts: &[Stmt], comments: &[(usize, usize)], o: &Stmt) -> Option<String> {
    let (open, close, _) = o.body.clone()?;
    if comments.iter().any(|&(s, _)| s > open && s < close) {
        return None;
    }
    let nl = newline(text);
    let le = line_end(text, close);
    let indent = indent_at(text, open);
    let comment = comments.iter().find(|&&(s, _)| s > close && s < le);
    let mut out = text[..=open].to_string();
    if let Some(&(s, e)) = comment {
        out.push(' ');
        out.push_str(text[s..e].trim_end());
    }
    for k in stmts.iter().filter(|s| s.start > open && s.end <= close && s.ctx.len() == o.ctx.len() + 1) {
        out.push_str(&format!("{nl}{indent}    {}{}", &text[k.start..k.end], if k.ends_with_semi(text) { "" } else { ";" }));
    }
    out.push_str(&format!("{nl}{indent}{}", text[close..comment.map_or(le, |c| c.0)].trim_end()));
    out.push_str(&text[le..]);
    Some(out)
}

/// Add (or update) `spec` in `phase` ("runtime", "test", "develop", ...). Only a declaration
/// that always applies counts: one in a `feature`, `if` or other block is left as it is, and
/// a new statement never goes into such a block.
pub fn add(text: &str, spec: &Spec, phase: &str) -> String {
    let text = &terminated(text.to_string());
    let (stmts, comments) = scan(text);
    // an existing declaration in that phase: rewrite that statement, with its keyword
    if let Some(s) = stmts.iter().find(|s| s.module() == Some(&spec.module) && s.phase().as_deref() == Some(phase)) {
        let kw = s.keyword().unwrap_or("requires");
        return terminated(format!("{}{}{}", &text[..s.start], requires_stmt(kw, spec), &text[s.end..]));
    }
    let new = requires_stmt("requires", spec);
    if phase == "runtime" {
        // after the last top-level requires, else after the comments the file starts with
        // (bead init's), else at the top
        if let Some(s) = stmts.iter().rfind(|s| s.ctx.is_empty() && s.keyword() == Some("requires") && s.module().is_some()) {
            return terminated(insert_after(text, s, &new));
        }
        let mut at = 0;
        while at < text.len() && text[at..].trim_start_matches([' ', '\t']).starts_with('#') {
            at = next_line(text, line_end(text, at));
        }
        return terminated(format!("{}{new}{}{}", &text[..at], newline(text), &text[at..]));
    }
    // into the top-level `on 'phase' => sub {` block, else a new one
    let opener = stmts.iter().find(|s| s.ctx.is_empty() && matches!(&s.body, Some((_, c, Block::Phase(p))) if p == phase && *c < text.len()));
    let Some(o) = opener else {
        // after a blank line
        let nl = newline(text);
        let sep = if text.is_empty() || text.ends_with(&format!("{nl}{nl}")) { "" } else { nl };
        return format!("{text}{sep}on '{phase}' => sub {{{nl}    {new}{nl}}};{nl}");
    };
    let (open, close, _) = o.body.clone().unwrap();
    let one_line = !text[open..close].contains('\n');
    if one_line && let Some(t) = expand_one_line_block(text, &stmts, &comments, o) {
        return add(&t, spec, phase);
    }
    let depth = o.ctx.len() + 1;
    match stmts.iter().rfind(|s| s.start > open && s.end <= close && s.ctx.len() == depth && s.module().is_some()) {
        Some(k) => terminated(insert_after(text, k, &new)),
        None if one_line => terminated(format!("{} {new}{}", &text[..=open], &text[open + 1..])),
        None => {
            let le = line_end(text, open);
            terminated(format!("{}{}{}    {new}{}", &text[..le], newline(text), indent_at(text, o.start), &text[le..]))
        }
    }
}

/// Where `module` is declared outside any feature or conditional block: each phase, with the
/// version requirement written there (None: any version)
pub fn declarations(text: &str, module: &str) -> Vec<(String, Option<String>)> {
    scan(text).0.iter().filter(|s| s.module() == Some(module)).filter_map(|s| Some((s.phase()?, s.version()))).collect()
}

/// Remove `module`'s requires statements, and its recommends and suggests (in any phase or
/// block). None if it isn't declared.
pub fn remove(text: &str, module: &str) -> Option<String> {
    let text = &terminated(text.to_string());
    let (stmts, _) = scan(text);
    let mut ranges: Vec<(usize, usize)> = vec![];
    for s in stmts.iter().filter(|s| s.any_module() == Some(module)) {
        let ls = line_start(text, s.start);
        let le = line_end(text, s.end);
        let alone_before = text[ls..s.start].trim().is_empty();
        let alone_after = blank_or_comment(&text[s.end..le]);
        let r = if alone_before && alone_after {
            // the whole line (lines), its comment too
            (ls, next_line(text, le))
        } else if alone_after {
            (s.start - (text[..s.start].len() - text[..s.start].trim_end_matches([' ', '\t']).len()), s.end)
        } else {
            (s.start, s.end + (text[s.end..].len() - text[s.end..].trim_start_matches([' ', '\t']).len()))
        };
        match ranges.last_mut() {
            Some(last) if r.0 <= last.1 => last.1 = last.1.max(r.1),
            _ => ranges.push(r),
        }
    }
    if ranges.is_empty() {
        return None;
    }
    let mut out = String::new();
    let mut at = 0;
    for (a, b) in ranges {
        out.push_str(&text[at..a]);
        at = b;
    }
    out.push_str(&text[at..]);
    Some(terminated(out))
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
        assert!(parse_spec("Plack@").unwrap_err().to_string().contains("no version after '=='"));
        assert!(parse_spec("Plack>=abc").unwrap_err().to_string().contains("invalid version 'abc'"));
        assert!(parse_spec("Moose>=2,<1").unwrap_err().to_string().contains("minimum 2 exceeds maximum 1"));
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
        assert_eq!(c("file:vendor/Foo-1.0.tar.gz"), Some(Source::Url("file:vendor/Foo-1.0.tar.gz".into())));
        assert_eq!(c("ETHER/Try-Tiny-0.29.tar.gz"), Some(Source::Dist("ETHER/Try-Tiny-0.29.tar.gz".into())));
        assert_eq!(c("E/ET/ETHER/Try-Tiny-0.29.tar.gz"), Some(Source::Dist("ETHER/Try-Tiny-0.29.tar.gz".into())));
        assert_eq!(c("https://example.com/Foo-1.0.tar.gz"), Some(Source::Url("https://example.com/Foo-1.0.tar.gz".into())));
        assert_eq!(c("https://github.com/me/fork.git@v1.2"), git("https://github.com/me/fork.git", Some("v1.2")));
        assert_eq!(c("https://github.com/me/fork"), git("https://github.com/me/fork", None));
        assert_eq!(c("git@github.com:me/fork.git"), git("git@github.com:me/fork.git", None));
        assert_eq!(c("https://github.com/me/fork/archive/v1.tar.gz"), Some(Source::Url("https://github.com/me/fork/archive/v1.tar.gz".into())));
        assert_eq!(c("Plack"), None);
        assert_eq!(c("File::pushd>=1.0,<2"), None);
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
    fn remove_recommends_and_suggests() {
        let cf = "requires 'Moo';\nrecommends 'Plack';\non test => sub {\n    requires 'Plack';\n    suggests 'Plack', '1.0';\n};\n";
        assert_eq!(remove(cf, "Plack").as_deref(), Some("requires 'Moo';\non test => sub {\n};\n"));
        assert_eq!(remove("requires 'A';\nsuggests('B');\n", "B").as_deref(), Some("requires 'A';\n"));
        // only conflicts: not a declaration remove takes
        assert_eq!(remove("conflicts 'B', '< 1';\n", "B"), None);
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
        assert_eq!(remove("requires 'It\\'s#here'; # c\nrequires 'B';\n", "It's#here").as_deref(), Some("requires 'B';\n"));
    }

    #[test]
    fn one_line_phase_block() {
        // PER-116: added into the block, not after it into runtime
        let cf = "requires 'Try::Tiny';\non 'develop' => sub { requires 'Moo' }; # dev\n";
        assert_eq!(add(cf, &spec("Role::Tiny"), "develop"), "requires 'Try::Tiny';\non 'develop' => sub { # dev\n    requires 'Moo';\n    requires 'Role::Tiny';\n};\n");
        // updated in place
        assert_eq!(add(cf, &spec("Moo>=2"), "develop"), "requires 'Try::Tiny';\non 'develop' => sub { requires 'Moo', '2'; }; # dev\n");
        let two = "on test => sub { requires 'A'; requires 'B', '1.0'; };\n";
        assert_eq!(add(two, &spec("C"), "test"), "on test => sub {\n    requires 'A';\n    requires 'B', '1.0';\n    requires 'C';\n};\n");
    }

    #[test]
    fn statements_on_one_line() {
        // only the statement goes, not the line
        let cf = "requires 'Good'; requires 'Tbb';\n";
        assert_eq!(remove(cf, "Tbb").as_deref(), Some("requires 'Good';\n"));
        assert_eq!(remove(cf, "Good").as_deref(), Some("requires 'Tbb';\n"));
        assert_eq!(remove("requires 'A'; requires 'B'; # c\n", "B").as_deref(), Some("requires 'A'; # c\n"));
        assert_eq!(remove("on test => sub { requires 'A'; requires 'B' };\n", "B").as_deref(), Some("on test => sub { requires 'A'; };\n"));
        // the statement is rewritten in place
        assert_eq!(add(cf, &spec("Tbb>=2"), "runtime"), "requires 'Good'; requires 'Tbb', '2';\n");
        // a new one goes after the last, on that line when something follows it there
        assert_eq!(add("requires 'A'; feature 'x' => sub { requires 'B' };\n", &spec("C"), "runtime"), "requires 'A'; requires 'C'; feature 'x' => sub { requires 'B' };\n");
    }

    #[test]
    fn conditional_blocks() {
        // a top-level requires never goes into a trailing feature, if or osname block
        let cf = "mirror 'file://vendor/cache';\nfeature 'opt' => sub {\n    requires 'AstraFoo';\n};\n";
        assert_eq!(add(cf, &spec("AstraBar"), "runtime"), "requires 'AstraBar';\nmirror 'file://vendor/cache';\nfeature 'opt' => sub {\n    requires 'AstraFoo';\n};\n");
        let cf = "requires 'Core::One';\n\nfeature 'extra', 'Extra' => sub {\n    requires 'Opt::Two';\n};\n";
        assert_eq!(add(cf, &spec("Added::Three"), "runtime"), "requires 'Core::One';\nrequires 'Added::Three';\n\nfeature 'extra', 'Extra' => sub {\n    requires 'Opt::Two';\n};\n");
        let cf = "requires 'A';\nif ($^O eq 'MSWin32') {\n    requires 'Win32::API';\n}\nosname 'darwin' => sub { requires 'Mac::X' };\n";
        let out = add(cf, &spec("B"), "runtime");
        assert_eq!(out, "requires 'A';\nrequires 'B';\nif ($^O eq 'MSWin32') {\n    requires 'Win32::API';\n}\nosname 'darwin' => sub { requires 'Mac::X' };\n");
        // a declaration only inside a feature isn't the top-level one: that's added
        let cf = "requires 'A';\nfeature 'opt' => sub {\n    requires 'Foo', '1.0';\n};\n";
        assert_eq!(add(cf, &spec("Foo>=2"), "runtime"), "requires 'A';\nrequires 'Foo', '2';\nfeature 'opt' => sub {\n    requires 'Foo', '1.0';\n};\n");
        // nor is an `on 'test'` inside a feature the test phase's block
        let cf = "feature 'opt' => sub {\n    on 'test' => sub {\n        requires 'T';\n    };\n};\n";
        assert_eq!(add(cf, &spec("T"), "test"), format!("{cf}\non 'test' => sub {{\n    requires 'T';\n}};\n"));
        // braces and semicolons in strings, comments and POD don't count
        let cf = "requires 'A', url => 'https://h/x{1}.tar.gz;v';  # }\n=pod\n\n{ requires 'Nope';\n\n=cut\nfeature 'x' => sub {\n  requires 'B' };\n";
        assert_eq!(add(cf, &spec("C"), "runtime"), "requires 'A', url => 'https://h/x{1}.tar.gz;v';  # }\nrequires 'C';\n=pod\n\n{ requires 'Nope';\n\n=cut\nfeature 'x' => sub {\n  requires 'B' };\n");
        assert_eq!(remove(cf, "Nope"), None);
        let cf = "requires 'X';\non test => sub { requires 'X', '< 2' };\nfeature f => sub { on develop => sub { requires 'X' } };\non build => sub { requires 'X', dist => 'A/X-1.tar.gz'; requires 'X', 1.5 }\n";
        let d = |p: &str, v: Option<&str>| (p.to_string(), v.map(str::to_string));
        assert_eq!(declarations(cf, "X"), vec![d("runtime", None), d("test", Some("< 2")), d("build", None), d("build", Some("1.5"))]);
    }

    #[test]
    fn keywords_and_phases() {
        // test_requires is the test phase's: updated in place, keeping its keyword
        let cf = "requires 'A';\ntest_requires 'T', '1';\n";
        assert_eq!(add(cf, &spec("T>=2"), "test"), "requires 'A';\ntest_requires 'T', '2';\n");
        assert_eq!(remove(cf, "T").as_deref(), Some("requires 'A';\n"));
        // requires('Foo') and "Foo"
        assert_eq!(add("requires('A', '1');\n", &spec("A>=2"), "runtime"), "requires 'A', '2';\n");
        // an `on` block written in other styles, and one with nothing in it yet
        assert_eq!(add("on(\"test\", sub {\n    requires 'T';\n});\n", &spec("U"), "test"), "on(\"test\", sub {\n    requires 'T';\n    requires 'U';\n});\n");
        assert_eq!(add("on 'test' => sub {\n};\n", &spec("U"), "test"), "on 'test' => sub {\n    requires 'U';\n};\n");
        assert_eq!(add("on 'test' => sub {};\n", &spec("U"), "test"), "on 'test' => sub {\n    requires 'U';\n};\n");
        // the last statement of a block may lack its ;
        assert_eq!(add("on 'test' => sub {\n    requires 'T'\n};\n", &spec("U"), "test"), "on 'test' => sub {\n    requires 'T';\n    requires 'U';\n};\n");
        // CRLF stays CRLF
        assert_eq!(add("requires 'A';\r\n", &spec("B"), "runtime"), "requires 'A';\r\nrequires 'B';\r\n");
        // no trailing newline
        assert_eq!(add("# deps", &spec("B"), "runtime"), "# deps\nrequires 'B';\n");
        // unbalanced or odd input doesn't panic
        for cf in ["on 'test' => sub {\n requires 'A';\n", "}}; requires 'A", "requires 'caf\u{e9}", "q", "requires q{A};"] {
            let _ = add(cf, &spec("B"), "test");
            let _ = add(cf, &spec("B"), "runtime");
            let _ = remove(cf, "A");
        }
        assert_eq!(remove("requires q{A};\nrequires 'B';\n", "A").as_deref(), Some("requires 'B';\n"));
    }
}
