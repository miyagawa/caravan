//! Editing a cpanfile's requirements in place (`bead add` / `bead remove`): perl says which
//! lines declare what, only those lines change, and the edit is evaluated before it's
//! written. Comments, layout and everything else are kept.

use anyhow::{bail, Result};

/// A requirement from the command line: `Foo`, `Foo@1.2` (exactly), `Foo>=1.0,<2` (a range,
/// CPAN::Meta's operators straight after the name, as uv and pip write them).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Spec {
    pub module: String,
    pub version: Option<String>,
    /// where it comes from, if not CPAN's index: `url`, `dist`, `git`, `ref`
    pub opts: Vec<(String, String)>,
    /// replacing a declaration: only its version changes, the rest of it is kept as written
    /// (`bead audit --fix --force` widening a range keeps `mirror => ...`)
    pub keep_source: bool,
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

const ARCHIVE: [&str; 6] = [".tar.gz", ".tgz", ".tar.bz2", ".tbz", ".tar", ".zip"];

pub(crate) fn is_archive(s: &str) -> bool {
    let l = s.to_ascii_lowercase();
    ARCHIVE.iter().any(|e| l.ends_with(e))
}

/// `Foo=SOURCE`: the module named before a source (not `Foo==1.0` or `Foo>=1.0`)
pub fn split_named(s: &str) -> Option<(&str, &str)> {
    let i = s.find('=')?;
    let (m, rest) = (&s[..i], &s[i + 1..]);
    (crate::module_name::is_package(m) && !rest.starts_with('=') && classify(rest).is_some()).then_some((m, rest))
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
    // a module name is a module, even with a directory of that name here (./Foo is the path)
    if crate::module_name::is_package(s) {
        return None;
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
        && crate::module_name::is_package(m)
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
    if !crate::module_name::is_package(module) {
        bail!("not a module name: {module}");
    }
    // a range CPAN::Meta::Requirements can't read is refused here, before the cpanfile changes
    if let Some(v) = &version
        && let Err(e) = crate::requirements::check_versions(v).and_then(|()| crate::requirements::Requirement::parse(v).map(|_| ()))
    {
        bail!("{module}: {e}");
    }
    Ok(Spec { module: module.to_string(), version: version.filter(|v| !v.is_empty() && v != "0"), opts: vec![], keep_source: false })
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

// The cpanfile is Perl, and only perl reads it: the shim (`cpanfile::declaration_lines`) says
// on which line each declaration is, and an edit changes only such a line, and only when the
// line is one plain literal statement (`requires 'Foo', '1.0', dist => '...'; # comment`).
// Anything else (a variable, a loop, a statement modifier, two statements, a statement over
// several lines) is refused, naming the line, for the user to change by hand.

/// The keywords that declare a module
const DECLARE: &[&str] = &["requires", "recommends", "suggests", "conflicts", "test_requires", "build_requires", "configure_requires", "author_requires"];

/// A literal on a plain line: a quoted string, a number (version), or a bareword (an option's key)
#[derive(Debug, Clone, PartialEq)]
enum Lit {
    Str(String),
    Num(String),
    Word(String),
}

/// One plain statement on a line: `KEYWORD(ARGS);` or `KEYWORD ARGS;`, then nothing but a comment
#[derive(Debug)]
struct Plain<'a> {
    indent: &'a str,
    keyword: &'a str,
    /// the arguments, each with its byte range in the line
    args: Vec<(Lit, (usize, usize))>,
    /// the separator before each argument after the first: `,` (false) or `=>` (true)
    fat: Vec<bool>,
    /// what follows the `;` (spaces, a comment)
    tail: &'a str,
}

fn skip_ws(b: &[u8], mut i: usize) -> usize {
    while i < b.len() && matches!(b[i], b' ' | b'\t') {
        i += 1;
    }
    i
}

/// A literal starting at `i`, and where it ends
fn literal(line: &str, i: usize) -> Option<(Lit, usize)> {
    let b = line.as_bytes();
    match *b.get(i)? {
        b'\'' => {
            let mut v = String::new();
            let mut j = i + 1;
            loop {
                match *b.get(j)? {
                    b'\\' if matches!(b.get(j + 1), Some(b'\\' | b'\'')) => {
                        v.push(b[j + 1] as char);
                        j += 2;
                    }
                    b'\'' => return Some((Lit::Str(v), j + 1)),
                    _ => {
                        let c = line[j..].chars().next()?;
                        v.push(c);
                        j += c.len_utf8();
                    }
                }
            }
        }
        b'"' => {
            let end = i + 1 + line[i + 1..].find('"')?;
            let v = &line[i + 1..end];
            // interpolation and escapes aren't plain
            (!v.contains(['$', '@', '\\'])).then(|| (Lit::Str(v.to_string()), end + 1))
        }
        c if c.is_ascii_digit() || (c == b'v' && b.get(i + 1).is_some_and(u8::is_ascii_digit)) => {
            let mut j = i + 1;
            while j < b.len() && (b[j].is_ascii_alphanumeric() || matches!(b[j], b'.' | b'_')) {
                j += 1;
            }
            Some((Lit::Num(line[i..j].to_string()), j))
        }
        c if c.is_ascii_alphabetic() || c == b'_' => {
            let mut j = i + 1;
            while j < b.len() && (b[j].is_ascii_alphanumeric() || b[j] == b'_') {
                j += 1;
            }
            Some((Lit::Word(line[i..j].to_string()), j))
        }
        _ => None,
    }
}

/// The line (without its line ending) as one plain statement, if it is one
fn plain(line: &str) -> Option<Plain<'_>> {
    let b = line.as_bytes();
    let start = skip_ws(b, 0);
    let mut i = start;
    while i < b.len() && (b[i].is_ascii_lowercase() || b[i] == b'_') {
        i += 1;
    }
    let keyword = &line[start..i];
    if keyword.is_empty() {
        return None;
    }
    i = skip_ws(b, i);
    let paren = b.get(i) == Some(&b'(');
    if paren {
        i = skip_ws(b, i + 1);
    }
    let (mut args, mut fat) = (vec![], vec![]);
    loop {
        let (lit, end) = literal(line, i)?;
        args.push((lit, (i, end)));
        i = skip_ws(b, end);
        if b.get(i) == Some(&b',') {
            fat.push(false);
            i = skip_ws(b, i + 1);
        } else if line[i..].starts_with("=>") {
            fat.push(true);
            i = skip_ws(b, i + 2);
        } else {
            break;
        }
    }
    if paren {
        if b.get(i) != Some(&b')') {
            return None;
        }
        i = skip_ws(b, i + 1);
    }
    if b.get(i) != Some(&b';') {
        return None;
    }
    let tail = &line[i + 1..];
    let t = tail.trim();
    (t.is_empty() || t.starts_with('#')).then_some(Plain { indent: &line[..start], keyword, args, fat, tail })
}

impl Plain<'_> {
    /// The declaration on `line` with `version` in place of its own (none: without one), its
    /// module and options as they're written
    fn with_version(&self, line: &str, version: Option<&str>) -> String {
        let src = |k: usize| &line[self.args[k].1.0..self.args[k].1.1];
        let has_version = self.args.len() > 1 && matches!(self.args[1].0, Lit::Str(_) | Lit::Num(_)) && self.fat.get(1) != Some(&true);
        let first_opt = if has_version { 2 } else { 1 };
        let mut l = format!("{} {}", self.keyword, src(0));
        if let Some(v) = version {
            l.push_str(&format!(", {}", quote(v)));
        }
        if first_opt < self.args.len() {
            l.push_str(&format!(", {}", &line[self.args[first_opt].1.0..self.args[self.args.len() - 1].1.1]));
        }
        l.push(';');
        l
    }

    /// A declaration's module: a quoted name, then an optional version, then `key => value`
    /// options; barewords only as keys
    fn module(&self) -> Option<&str> {
        if !DECLARE.contains(&self.keyword) {
            return None;
        }
        let Lit::Str(m) = &self.args[0].0 else { return None };
        let mut k = 1;
        // the version: followed by nothing or a `,`
        if k < self.args.len() && matches!(self.args[k].0, Lit::Str(_) | Lit::Num(_)) && self.fat.get(k) != Some(&true) {
            k += 1;
        }
        while k < self.args.len() {
            let key = matches!(self.args[k].0, Lit::Word(_) | Lit::Str(_)) && self.fat.get(k) == Some(&true);
            let value = self.args.get(k + 1).is_some_and(|a| matches!(a.0, Lit::Str(_) | Lit::Num(_)));
            if !key || !value || (k + 2 < self.args.len() && self.fat.get(k + 1) == Some(&true)) {
                return None;
            }
            k += 2;
        }
        Some(m)
    }
}

fn blank_or_comment(s: &str) -> bool {
    let t = s.trim();
    t.is_empty() || t.starts_with('#')
}

/// `on 'P' => sub {` alone on its line (a comment may follow)
fn opens_phase(line: &str, phase: &str) -> bool {
    let rest = line.trim_start();
    let Some(rest) = rest.strip_prefix("on") else { return false };
    let rest = rest.trim_start();
    let rest = rest.strip_prefix('(').unwrap_or(rest).trim_start();
    let quoted = [format!("'{phase}'"), format!("\"{phase}\""), phase.to_string()];
    let Some(rest) = quoted.iter().find_map(|q| rest.strip_prefix(q.as_str())) else { return false };
    let rest = rest.trim_start();
    let Some(rest) = rest.strip_prefix("=>").or_else(|| rest.strip_prefix(',')) else { return false };
    let Some(rest) = rest.trim_start().strip_prefix("sub") else { return false };
    let Some(rest) = rest.trim_start().strip_prefix('{') else { return false };
    let t = rest.trim();
    t.is_empty() || t.starts_with('#')
}

/// A declaration, as the shim saw perl make it
#[derive(Debug, Clone, PartialEq)]
struct Decl {
    file: String,
    line: usize,
    phase: String,
    rel: String,
    module: String,
    /// the feature it's in ("" for an unknown phase's throwaway one)
    feature: Option<String>,
    in_on: bool,
}

/// A top-level `on` call: the line its statement ends on
#[derive(Debug, Clone, PartialEq)]
struct On {
    file: String,
    line: usize,
    phase: String,
}

/// The shim's `--lines` output: this OS's declarations and `on`s, and every OS's declarations
#[derive(Debug, Default)]
pub(crate) struct Lines {
    current: Vec<Decl>,
    ons: Vec<On>,
    all: Vec<Decl>,
}

impl Lines {
    pub(crate) fn from_json(v: &serde_json::Value) -> Lines {
        let s = |x: &serde_json::Value, k: &str| x[k].as_str().unwrap_or("").to_string();
        let decls = |o: &serde_json::Value| -> Vec<Decl> {
            o["decls"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|d| Decl {
                    file: s(d, "file"),
                    line: d["line"].as_u64().unwrap_or(0) as usize,
                    phase: s(d, "phase"),
                    rel: s(d, "rel"),
                    module: s(d, "module"),
                    feature: d["feature"].as_str().map(String::from),
                    in_on: d["in_on"].as_u64() == Some(1),
                })
                .collect()
        };
        let current = v["current"].as_str().unwrap_or("");
        let by_os = &v["by_os"];
        let mut l = Lines { current: decls(&by_os[current]), ..Lines::default() };
        l.ons = by_os[current]["ons"].as_array().into_iter().flatten().map(|o| On { file: s(o, "file"), line: o["line"].as_u64().unwrap_or(0) as usize, phase: s(o, "phase") }).collect();
        for os in by_os.as_object().into_iter().flatten().map(|(_, o)| o) {
            for d in decls(os) {
                if !l.all.contains(&d) {
                    l.all.push(d);
                }
            }
        }
        l
    }
}

/// What happens to a line of the cpanfile
#[derive(Default)]
struct Plan {
    replace: Option<String>,
    delete: bool,
    after: Vec<String>,
}

/// `bead add`'s and `bead remove`'s edit of the cpanfile at `path` (its text: `text`, "" when
/// there's none yet), read with `perl`: each `(phase, spec)` added (or the phase's
/// declaration of it replaced), each module in `removes` removed (its requires, recommends
/// and suggests, in every phase, feature and OS branch). Err names the line it won't change.
pub fn edit(path: &std::path::Path, text: &str, perl: &std::path::Path, adds: &[(String, Spec)], removes: &[String]) -> Result<String, String> {
    let lines = if path.is_file() {
        Lines::from_json(&crate::cpanfile::declaration_lines(path, perl).map_err(|e| format!("{e:#}"))?)
    } else {
        Lines::default()
    };
    edit_with(&path.display().to_string(), text, &lines, adds, removes)
}

pub(crate) fn edit_with(file: &str, text: &str, decls: &Lines, adds: &[(String, Spec)], removes: &[String]) -> Result<String, String> {
    let nl = if text.contains("\r\n") { "\r\n" } else { "\n" };
    // each line and its own ending, which it keeps: one that ends the file without one gets
    // the file's, and a CR that isn't a CRLF's is part of its line
    let (body, ends): (Vec<&str>, Vec<&str>) = text
        .split_inclusive('\n')
        .map(|raw| match raw.strip_suffix('\n') {
            Some(l) => l.strip_suffix('\r').map_or((l, "\n"), |l| (l, "\r\n")),
            None => (raw, nl),
        })
        .unzip();
    let n = body.len();
    let refuse = |d: &Decl, why: &str| format!("{}:{}: bead can't edit {} there, {why}; change it by hand", d.file, d.line, d.module);
    // the line of the plain statement declaring d's module. perl gives the first statement
    // of an `if` block the `if`'s line, so after a line that opens a block, it's the next
    // line that isn't blank or a comment
    let line_of = |d: &Decl| -> Result<usize, String> {
        if d.file != file {
            return Err(refuse(d, &format!("outside {file}")));
        }
        let declares = |l: usize| plain(body[l - 1]).is_some_and(|p| p.module() == Some(d.module.as_str()));
        if d.line >= 1 && d.line <= n {
            if declares(d.line) {
                return Ok(d.line);
            }
            if body[d.line - 1].trim_end().ends_with('{')
                && let Some(next) = (d.line + 1..=n).find(|&l| !blank_or_comment(body[l - 1]))
                && declares(next)
            {
                return Ok(next);
            }
        }
        Err(refuse(d, "as the line isn't one plain statement such as requires 'Foo', '1.0'"))
    };
    let editable = |d: &Decl| -> Result<(usize, Plain<'_>), String> {
        let l = line_of(d)?;
        Ok((l, plain(body[l - 1]).expect("a plain line")))
    };
    let mut plans: std::collections::BTreeMap<usize, Plan> = Default::default();
    let mut top: Vec<String> = vec![];
    let mut blocks: Vec<(String, Vec<String>)> = vec![];
    for (phase, spec) in adds {
        let mine = |d: &&Decl| d.phase == *phase && d.rel == "requires" && d.feature.is_none();
        // the phase's declaration in effect (the last one perl made): rewritten
        if let Some(d) = decls.current.iter().filter(mine).rfind(|d| d.module == spec.module) {
            let (l, p) = editable(d)?;
            let stmt = if spec.keep_source { p.with_version(body[l - 1], spec.version.as_deref()) } else { requires_stmt(p.keyword, spec) };
            plans.entry(l).or_default().replace = Some(format!("{}{stmt}{}", p.indent, p.tail));
            continue;
        }
        let stmt = requires_stmt("requires", spec);
        // a new one after the phase's last plain declaration: a top-level one for runtime
        // (not indented, so not inside an `if`), else one in its top-level `on` block
        let anchor = |lo: usize, hi: usize, in_on: bool, indent: Option<&str>| {
            decls
                .current
                .iter()
                .filter(mine)
                .filter(|d| d.in_on == in_on && d.file == file)
                .filter_map(|d| editable(d).ok().filter(|(l, p)| *l > lo && *l < hi && indent.is_none_or(|i| p.indent == i)).map(|(l, p)| (l, p.indent.to_string())))
                .max_by_key(|(l, _)| *l)
        };
        if phase == "runtime" {
            match anchor(0, usize::MAX, false, Some("")) {
                Some((l, _)) => plans.entry(l).or_default().after.push(stmt),
                None => top.push(stmt),
            }
            continue;
        }
        // the block: from its `on 'P' => sub {` line to the `};` the shim says it ends on
        let block = decls.ons.iter().find(|o| o.phase == *phase && o.file == file && o.line >= 1 && o.line <= n).and_then(|o| {
            let end = body[o.line - 1];
            let indent = &end[..end.len() - end.trim_start().len()];
            if !end.trim_start().starts_with('}') {
                return None;
            }
            let open = (1..o.line).rev().find(|&k| {
                let l = body[k - 1];
                !l.trim().is_empty() && l.len() - l.trim_start().len() <= indent.len()
            })?;
            opens_phase(body[open - 1], phase).then_some((open, o.line, indent.to_string()))
        });
        match block {
            Some((open, close, indent)) => match anchor(open, close, true, None) {
                Some((l, _)) => plans.entry(l).or_default().after.push(stmt),
                None => plans.entry(open).or_default().after.push(format!("{indent}    {stmt}")),
            },
            None => match blocks.iter_mut().find(|(p, _)| p == phase) {
                Some((_, v)) => v.push(stmt),
                None => blocks.push((phase.clone(), vec![stmt])),
            },
        }
    }
    for m in removes {
        let ds: Vec<&Decl> = decls.all.iter().filter(|d| d.module == *m && matches!(d.rel.as_str(), "requires" | "recommends" | "suggests")).collect();
        if ds.is_empty() {
            return Err(format!("{m} isn't in {file}"));
        }
        for d in ds {
            let (l, _) = editable(d)?;
            plans.entry(l).or_default().delete = true;
        }
    }
    // an insert after a line keeps that line's indentation
    for (l, p) in plans.iter_mut() {
        let indent = plain(body[l - 1]).map(|p| p.indent.to_string());
        for a in p.after.iter_mut() {
            if let Some(i) = &indent
                && !a.starts_with([' ', '\t'])
            {
                *a = format!("{i}{a}");
            }
        }
    }
    // new runtime ones go after the comments the file starts with (bead init's)
    let at = body.iter().position(|l| !l.trim_start_matches([' ', '\t']).starts_with('#')).unwrap_or(n);
    let mut out = String::new();
    let push = |out: &mut String, l: &str| {
        out.push_str(l);
        out.push_str(nl);
    };
    for (i, l) in body.iter().enumerate() {
        if i == at {
            top.iter().for_each(|t| push(&mut out, t));
        }
        let plan = plans.get(&(i + 1));
        match plan {
            Some(p) if p.delete => {}
            Some(Plan { replace: Some(r), .. }) => {
                out.push_str(r);
                out.push_str(ends[i]);
            }
            _ => {
                out.push_str(l);
                out.push_str(ends[i]);
            }
        }
        plan.into_iter().flat_map(|p| &p.after).for_each(|a| push(&mut out, a));
    }
    if at == n {
        top.iter().for_each(|t| push(&mut out, t));
    }
    for (phase, stmts) in blocks {
        if !out.is_empty() && !out.ends_with(&format!("{nl}{nl}")) {
            out.push_str(nl);
        }
        push(&mut out, &format!("on '{phase}' => sub {{"));
        stmts.iter().for_each(|s| push(&mut out, &format!("    {s}")));
        push(&mut out, "};");
    }
    Ok(out)
}

/// The cpanfile with its relative local paths made absolute against `dir`: `url => '...'`
/// values, and `file:` mirrors (`mirror 'file:darkpan'`, `mirror => '...'`), as the
/// cpanfile's own directory would read them. For a script's inline block, which is evaluated
/// elsewhere. Only plain lines (see `plain`) are read.
pub fn absolute_paths(text: &str, dir: &std::path::Path) -> String {
    let mut out = String::new();
    for raw in text.split_inclusive('\n') {
        let line = raw.trim_end_matches('\n').trim_end_matches('\r');
        let Some(p) = plain(line) else {
            out.push_str(raw);
            continue;
        };
        // the string values to read: a mirror statement's, or url/mirror options'
        let mut spans = vec![];
        for (k, (lit, span)) in p.args.iter().enumerate() {
            let Lit::Str(v) = lit else { continue };
            let key = k.checked_sub(1).filter(|&j| p.fat[j]).map(|j| &p.args[j].0);
            let url = key == Some(&Lit::Word("url".into())) || key == Some(&Lit::Str("url".into()));
            let mirror = key == Some(&Lit::Word("mirror".into())) || key == Some(&Lit::Str("mirror".into())) || (p.keyword == "mirror" && key.is_none());
            if (url || (mirror && crate::http::file_url_path(v).is_some()))
                && let Ok(abs) = crate::cpanfile::local_url(v, dir)
                && abs != *v
            {
                spans.push((*span, abs));
            }
        }
        let mut l = line.to_string();
        for ((a, b), v) in spans.into_iter().rev() {
            l.replace_range(a..b, &quote(&v));
        }
        out.push_str(&l);
        out.push_str(&raw[line.len()..]);
    }
    out
}

/// One requirement change `bead add` or `bead remove` means to make
#[derive(Debug, Clone)]
pub enum Change {
    /// `spec` is `phase`'s requirement (it replaces what was there)
    Add { phase: String, spec: Spec },
    /// the module's requires, recommends and suggests go, in every phase and feature
    Remove(String),
}

impl Change {
    fn module(&self) -> &str {
        match self {
            Change::Add { spec, .. } => &spec.module,
            Change::Remove(m) => m,
        }
    }
}

/// The edit's check (the token scanner above can't read every Perl a cpanfile may hold): the
/// old and the new text evaluated with `perl`, as the cpanfile is, and Ok only when the
/// requirements changed exactly as `changes` say, and nothing else did. Err says which
/// modules came out otherwise; `name` is the cpanfile's, for messages.
pub fn verify(old: &str, new: &str, perl: &std::path::Path, name: &str, changes: &[Change]) -> Result<(), String> {
    use crate::meta::Prereqs;
    use std::collections::BTreeSet;
    static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    // both evaluated as one file, so relative urls read the same
    let dir = std::env::temp_dir().join(format!("bead-edit-{}-{}", std::process::id(), N.fetch_add(1, std::sync::atomic::Ordering::Relaxed)));
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let f = dir.join("cpanfile");
    let eval = |text: &str| -> Result<crate::cpanfile::CpanFile, String> {
        // the same path twice, maybe within one mtime tick at one size: not load's kept copy
        let r = std::fs::write(&f, text).map_err(|e| e.to_string()).and_then(|()| {
            crate::cpanfile::CpanFile::forget(&f);
            crate::cpanfile::CpanFile::load(&f, Some(perl)).map_err(|e| format!("{e:#}"))
        });
        r.map_err(|e| e.replace(&f.display().to_string(), name))
    };
    let (before, after) = (eval(old), eval(new));
    crate::cpanfile::CpanFile::forget(&f);
    let _ = std::fs::remove_dir_all(&dir);
    let (before, after) = (before?, after?);
    // what the edit means the prereqs to become
    let kept = |p: &Prereqs| -> BTreeSet<(String, String, String, String)> {
        p.map.iter().flat_map(|((ph, rel), m)| m.iter().map(move |(m, v)| (ph.clone(), rel.clone(), m.clone(), v.clone()))).collect()
    };
    let mut want = before.prereqs.clone();
    let mut want_features: Vec<Prereqs> = before.features.iter().map(|f| f.prereqs.clone()).collect();
    for c in changes {
        match c {
            Change::Add { phase, spec } => {
                if let Some(m) = want.map.get_mut(&(phase.clone(), "requires".into())) {
                    m.remove(&spec.module);
                }
                want.try_add(phase, "requires", &spec.module, spec.version.as_deref().unwrap_or("0")).map_err(|e| format!("{}: {e}", spec.module))?;
            }
            Change::Remove(module) => {
                for p in std::iter::once(&mut want).chain(want_features.iter_mut()) {
                    for ((_, rel), m) in p.map.iter_mut() {
                        if matches!(rel.as_str(), "requires" | "recommends" | "suggests") {
                            m.remove(module);
                        }
                    }
                }
            }
        }
    }
    // the modules whose requirements (or options) came out otherwise
    let mut off: BTreeSet<String> = BTreeSet::new();
    let mut differ = |a: &Prereqs, b: &Prereqs| {
        off.extend(kept(a).symmetric_difference(&kept(b)).map(|(_, _, m, _)| m.clone()));
    };
    differ(&want, &after.prereqs);
    let names = |cf: &crate::cpanfile::CpanFile| cf.features.iter().map(|f| f.name.clone()).collect::<Vec<_>>();
    let features_same = names(&before) == names(&after);
    if features_same {
        for (w, f) in want_features.iter().zip(&after.features) {
            differ(w, &f.prereqs);
        }
    }
    let touched: BTreeSet<&str> = changes.iter().map(Change::module).collect();
    for m in before.options.keys().chain(after.options.keys()) {
        if !touched.contains(m.as_str()) && before.options.get(m) != after.options.get(m) {
            off.insert(m.clone());
        }
    }
    if off.is_empty() && features_same && before.mirrors == after.mirrors {
        return Ok(());
    }
    let what = if off.is_empty() { "its features or mirrors".to_string() } else { off.into_iter().collect::<Vec<_>>().join(", ") };
    Err(format!("{name} declares {what} in a way bead can't edit (a loop, a variable or a condition)"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec(s: &str) -> Spec {
        parse_spec(s).unwrap()
    }

    #[test]
    fn specs() {
        assert_eq!(spec("Plack"), Spec { module: "Plack".into(), version: None, opts: vec![], keep_source: false });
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

    /// The edit of `text` as a cpanfile, read by the PATH perl
    fn ed(text: &str, adds: &[(&str, &str)], removes: &[&str]) -> Result<String, String> {
        static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!("bead-ed-{}-{}", std::process::id(), N.fetch_add(1, std::sync::atomic::Ordering::Relaxed)));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("cpanfile");
        if !text.is_empty() {
            std::fs::write(&f, text).unwrap();
        }
        let perl = crate::perl::which("perl").unwrap();
        let adds: Vec<(String, Spec)> = adds.iter().map(|(p, s)| (p.to_string(), spec(s))).collect();
        let removes: Vec<String> = removes.iter().map(|s| s.to_string()).collect();
        let r = edit(&f, text, &perl, &adds, &removes);
        let _ = std::fs::remove_dir_all(&dir);
        r.map_err(|e| e.replace(&f.display().to_string(), "cpanfile"))
    }
    fn add(text: &str, s: &str, phase: &str) -> String {
        ed(text, &[(phase, s)], &[]).unwrap()
    }
    fn remove(text: &str, m: &str) -> Result<String, String> {
        ed(text, &[], &[m])
    }

    /// `bead audit --fix --force`: the version alone changes; where the module comes from
    /// stays as written (a variable, which perl reads, isn't a plain statement to edit)
    #[test]
    fn keep_source() {
        let keep = |text: &str, s: &str| {
            let mut sp = spec(s);
            sp.keep_source = true;
            static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
            let dir = std::env::temp_dir().join(format!("bead-keep-{}-{}", std::process::id(), N.fetch_add(1, std::sync::atomic::Ordering::Relaxed)));
            std::fs::create_dir_all(&dir).unwrap();
            let f = dir.join("cpanfile");
            std::fs::write(&f, text).unwrap();
            let r = edit(&f, text, &crate::perl::which("perl").unwrap(), &[("runtime".into(), sp)], &[]);
            let _ = std::fs::remove_dir_all(&dir);
            r
        };
        assert_eq!(keep("requires 'Foo', '< 2', mirror => 'https://pan.example/';  # pinned\n", "Foo>=2").unwrap(), "requires 'Foo', '2', mirror => 'https://pan.example/';  # pinned\n");
        assert_eq!(keep("requires \"Foo\" => mirror => 'pan';\n", "Foo>=2").unwrap(), "requires \"Foo\", '2', mirror => 'pan';\n");
        assert!(keep("requires 'Foo', '< 2', mirror => $ENV{PAN};\n", "Foo>=2").is_err());
    }

    #[test]
    fn add_runtime() {
        assert_eq!(add("", "Plack", "runtime"), "requires 'Plack';\n");
        let cf = "# deps\nrequires 'Moo';\n\non 'test' => sub {\n    requires 'Test::More';\n};\n";
        assert_eq!(add(cf, "Plack", "runtime"), "# deps\nrequires 'Moo';\nrequires 'Plack';\n\non 'test' => sub {\n    requires 'Test::More';\n};\n");
        assert_eq!(add(cf, "Moo@2.0", "runtime"), "# deps\nrequires 'Moo', '== 2.0';\n\non 'test' => sub {\n    requires 'Test::More';\n};\n");
        assert_eq!(add("# deps go here\n", "Plack", "runtime"), "# deps go here\nrequires 'Plack';\n");
        // two at once
        assert_eq!(ed("requires 'A';\n", &[("runtime", "B"), ("runtime", "A@2")], &[]).unwrap(), "requires 'A', '== 2';\nrequires 'B';\n");
    }

    #[test]
    fn add_phase() {
        let cf = "requires 'Moo';\n\non 'test' => sub {\n    requires 'Test::More';\n};\n";
        assert_eq!(add(cf, "Test::Deep", "test"), "requires 'Moo';\n\non 'test' => sub {\n    requires 'Test::More';\n    requires 'Test::Deep';\n};\n");
        assert_eq!(add(cf, "Test::More>=0.98", "test"), "requires 'Moo';\n\non 'test' => sub {\n    requires 'Test::More', '0.98';\n};\n");
        assert_eq!(add("requires 'Moo';\n", "Perl::Tidy", "develop"), "requires 'Moo';\n\non 'develop' => sub {\n    requires 'Perl::Tidy';\n};\n");
        // a test requirement with the same name doesn't count as the runtime one
        assert_eq!(add(cf, "Test::More", "runtime"), "requires 'Moo';\nrequires 'Test::More';\n\non 'test' => sub {\n    requires 'Test::More';\n};\n");
        // an `on` block written in other styles, and one with nothing in it yet
        assert_eq!(add("on(\"test\", sub {\n    requires 'T';\n});\n", "U", "test"), "on(\"test\", sub {\n    requires 'T';\n    requires 'U';\n});\n");
        assert_eq!(add("on 'test' => sub {\n};\n", "U", "test"), "on 'test' => sub {\n    requires 'U';\n};\n");
        // a one-line block isn't added to: a block of its own follows
        assert_eq!(add("on 'test' => sub { requires 'T' };\n", "U", "test"), "on 'test' => sub { requires 'T' };\n\non 'test' => sub {\n    requires 'U';\n};\n");
        // test_requires is the test phase's: updated in place, keeping its keyword
        let cf = "requires 'A';\ntest_requires 'T', '1';\n";
        assert_eq!(add(cf, "T>=2", "test"), "requires 'A';\ntest_requires 'T', '2';\n");
        assert_eq!(remove(cf, "T").unwrap(), "requires 'A';\n");
    }

    #[test]
    fn plain_lines() {
        // options, parens, double quotes, a comment, CRLF
        assert_eq!(add("requires('A', '1');\n", "A>=2", "runtime"), "requires 'A', '2';\n");
        assert_eq!(add("requires \"A\", 1.0, dist => 'X/A-1.tar.gz'; # pinned\n", "A>=2", "runtime"), "requires 'A', '2'; # pinned\n");
        assert_eq!(add("requires 'A';\r\n", "B", "runtime"), "requires 'A';\r\nrequires 'B';\r\n");
        assert_eq!(add("# deps", "B", "runtime"), "# deps\nrequires 'B';\n");
        // each line keeps its own ending: mixed ones, and CRs that aren't a CRLF's
        assert_eq!(add("requires 'A';\n# x\r\nrequires 'C';\n", "B", "runtime"), "requires 'A';\n# x\r\nrequires 'C';\nrequires 'B';\r\n");
        assert_eq!(add("# a\r\r\n# b\rc\n", "B", "runtime"), "# a\r\r\n# b\rc\nrequires 'B';\r\n");
        assert_eq!(add("requires 'A';\r\n# x\n", "A>=2", "runtime"), "requires 'A', '2';\r\n# x\n");
        // `#` and `;` inside quotes
        let cf = "requires 'Foo', url => 'https://example.com/Foo-1.0.tar.gz#v1';\nrequires 'Bar', configure_args => \"CFLAGS=-D#X;\";\nrequires 'Baz'; # a comment\n";
        assert_eq!(remove(cf, "Foo").unwrap(), "requires 'Bar', configure_args => \"CFLAGS=-D#X;\";\nrequires 'Baz'; # a comment\n");
        assert_eq!(remove(cf, "Bar").unwrap(), "requires 'Foo', url => 'https://example.com/Foo-1.0.tar.gz#v1';\nrequires 'Baz'; # a comment\n");
        assert_eq!(remove("requires 'It\\'s#here'; # c\nrequires 'B';\n", "It's#here").unwrap(), "requires 'B';\n");
        for (line, ok) in [
            ("requires 'A';", true),
            ("  requires 'A', '1.0', dist => 'X', mirror => \"http://m\"; # c", true),
            ("requires 'A' => '1.0';", true),
            ("requires 'A', v1.2.3;", true),
            ("requires 'A'", false),
            ("requires 'A'; requires 'B';", false),
            ("requires 'A' if $^O eq 'MSWin32';", false),
            ("requires $_ for qw(A B);", false),
            ("requires A => '1.0';", false),
            ("requires \"$x\";", false),
            ("requires 'A', env => { X => 1 };", false),
            ("requires 'A',", false),
            ("requires q{A};", false),
            ("feature 'x' => sub { requires 'A' };", false),
        ] {
            assert_eq!(plain(line).and_then(|p| p.module().map(String::from)).is_some(), ok, "{line}");
        }
    }

    #[test]
    fn removes() {
        let cf = "requires 'Moo';\nrecommends 'Plack';\non test => sub {\n    requires 'Plack';\n    suggests 'Plack', '1.0';\n};\nfeature 'f' => sub {\n    requires 'Plack';\n};\n";
        assert_eq!(remove(cf, "Plack").unwrap(), "requires 'Moo';\non test => sub {\n};\nfeature 'f' => sub {\n};\n");
        assert_eq!(remove("requires 'A';\nsuggests('B');\n", "B").unwrap(), "requires 'A';\n");
        // only conflicts: not a declaration remove takes
        assert_eq!(remove("conflicts 'B', '< 1';\n", "B").unwrap_err(), "B isn't in cpanfile");
        assert_eq!(remove("requires 'A';\n", "Nope").unwrap_err(), "Nope isn't in cpanfile");
        // every OS's branch
        let cf = "requires 'A';\nif ($^O eq 'MSWin32') {\n    requires 'Win32::API';\n}\nosname 'darwin', sub {\n    requires 'Win32::API';\n};\n";
        assert_eq!(remove(cf, "Win32::API").unwrap(), "requires 'A';\nif ($^O eq 'MSWin32') {\n}\nosname 'darwin', sub {\n};\n");
    }

    #[test]
    fn conditional_blocks() {
        // a top-level requires never goes into a trailing feature or if block
        let cf = "mirror 'file://vendor/cache';\nfeature 'opt' => sub {\n    requires 'AstraFoo';\n};\n";
        assert_eq!(add(cf, "AstraBar", "runtime"), "requires 'AstraBar';\nmirror 'file://vendor/cache';\nfeature 'opt' => sub {\n    requires 'AstraFoo';\n};\n");
        let cf = "requires 'A';\nif ($^O ne 'MSWin32') {\n    requires 'Unix::X';\n}\n";
        assert_eq!(add(cf, "B", "runtime"), "requires 'A';\nrequires 'B';\nif ($^O ne 'MSWin32') {\n    requires 'Unix::X';\n}\n");
        // a declaration only inside a feature isn't the top-level one: that's added
        let cf = "requires 'A';\nfeature 'opt' => sub {\n    requires 'Foo', '1.0';\n};\n";
        assert_eq!(add(cf, "Foo>=2", "runtime"), "requires 'A';\nrequires 'Foo', '2';\nfeature 'opt' => sub {\n    requires 'Foo', '1.0';\n};\n");
        // nor is an `on 'test'` inside a feature the test phase's block
        let cf = "feature 'opt' => sub {\n    on 'test' => sub {\n        requires 'T';\n    };\n};\n";
        assert_eq!(add(cf, "T", "test"), format!("{cf}\non 'test' => sub {{\n    requires 'T';\n}};\n"));
        // POD isn't code
        let cf = "requires 'A';\n=pod\n\nrequires 'Nope';\n\n=cut\n";
        assert_eq!(remove(cf, "Nope").unwrap_err(), "Nope isn't in cpanfile");
    }

    /// What isn't one plain statement is refused, naming its line
    #[test]
    fn refused() {
        let e = add_err("requires 'A';\nrequires 'X', '0.014' if $^O ne 'MSWin32';\n", "X>=0.016");
        assert!(e.starts_with("cpanfile:2: bead can't edit X there") && e.ends_with("change it by hand"), "{e}");
        assert!(add_err("requires $_ for qw(X Y);\n", "X@2").starts_with("cpanfile:1: "));
        assert!(add_err("requires 'A'; requires 'X';\n", "X@2").starts_with("cpanfile:1: "), "two statements on a line");
        assert!(add_err("requires 'X',\n  '1.0';\n", "X@2").starts_with("cpanfile:1: "), "a statement over two lines");
        assert!(add_err("requires X => '1.0';\n", "X@2").starts_with("cpanfile:1: "), "a bareword module");
        assert!(remove("requires 'A'; requires 'X';\n", "X").unwrap_err().starts_with("cpanfile:1: "));
        assert!(remove("requires $_ for qw(X);\n", "X").unwrap_err().starts_with("cpanfile:1: "));
    }
    fn add_err(text: &str, s: &str) -> String {
        ed(text, &[("runtime", s)], &[]).unwrap_err()
    }

    #[test]
    fn add_arguments() {
        let e = parse_spec("Try::Tiny@0.30@2").unwrap_err().to_string();
        assert!(e.contains("invalid version '0.30@2'"), "{e}");
        assert_eq!(classify_with("Importer", |_| true), None, "a module name, even with a directory of that name");
        assert_eq!(classify_with("./Importer", |_| true), Some(Source::Url("./Importer".into())));
        assert_eq!(classify_with("vendor-dir", |_| true), Some(Source::Url("vendor-dir".into())));
    }

    #[test]
    fn absolute_paths_in_a_block() {
        let dir = std::path::Path::new("/s/dir");
        let cf = "requires 'Try::Tiny', url => 'file:Try-Tiny-0.32.tar.gz';\nrequires 'A', url => \"vendor/A-1.tar.gz\", mirror => 'file:pan';\nmirror 'file:darkpan', 'https://cpan.org';\nrequires 'B', url => 'https://x/B-1.tar.gz';\nrequires 'C', url => \"$dir/C.tar.gz\";\nrequires 'D', url => 'file:///abs/D-1.tar.gz';\n";
        assert_eq!(
            absolute_paths(cf, dir),
            "requires 'Try::Tiny', url => 'file:///s/dir/Try-Tiny-0.32.tar.gz';\nrequires 'A', url => 'file:///s/dir/vendor/A-1.tar.gz', mirror => 'file:///s/dir/pan';\nmirror 'file:///s/dir/darkpan', 'https://cpan.org';\nrequires 'B', url => 'https://x/B-1.tar.gz';\nrequires 'C', url => \"$dir/C.tar.gz\";\nrequires 'D', url => 'file:///abs/D-1.tar.gz';\n"
        );
    }

    /// The edit evaluated against what it was meant to do
    #[test]
    fn verified_edits() {
        let perl = crate::perl::which("perl").unwrap();
        let add_x = |v: &str| [Change::Add { phase: "runtime".into(), spec: spec(&format!("X{v}")) }];
        let ok = |old: &str, new: &str, c: &[Change]| verify(old, new, &perl, "cpanfile", c);
        assert!(ok("requires 'A';\n", "requires 'A';\nrequires 'X', '1.0';\n", &add_x(">=1.0")).is_ok());
        assert!(ok("requires 'X', '0.5';\n", "requires 'X', '== 2';\n", &add_x("@2")).is_ok());
        // the same size: read again, not load's copy of the old text
        assert!(ok("requires 'X', '1';\n", "requires 'X', '2';\n", &add_x(">=2")).is_ok());
        // a later declaration the scanner can't read still wins
        let looped = "requires $_ for qw(X);\n";
        let e = ok(looped, &format!("requires 'X', '2';\n{looped}"), &add_x(">=2")).unwrap_err();
        assert!(e.contains("declares X in a way bead can't edit"), "{e}");
        // an edit that changes another module
        assert!(ok("requires 'A';\n", "requires 'X';\n", &add_x("")).unwrap_err().contains("declares A"));
        // remove: every phase and feature
        let rm = [Change::Remove("X".into())];
        assert!(ok("requires 'X';\nfeature 'f' => sub { recommends 'X' };\n", "feature 'f' => sub { };\n", &rm).is_ok());
        assert!(ok(looped, looped, &rm).is_err());
        assert!(ok("requires 'A';\n", "requires 'A';\n", &rm).is_ok(), "not declared: nothing to change");
        let url = "requires 'A', url => 'file:a.tar.gz';\n";
        assert!(ok(&format!("{url}requires 'X';\n"), url, &rm).is_ok(), "relative urls read alike");
        // the old cpanfile's error names it
        let e = ok("requires 'A' 'B';\n", "", &rm).unwrap_err();
        assert!(e.contains("at cpanfile line 1"), "{e}");
    }
}
