//! Make variables and their expansion: `$(NAME)`, `${NAME}`, `$X`, `$$`, substitution
//! references (`$(VAR:a=b)`), the automatic variables and the text functions.

use super::Stop;
use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// Where a variable's value came from; a later definition only replaces one of the same or a
/// lower origin (a Makefile's `CC = cc` doesn't replace `make CC=clang`)
#[derive(Clone, Copy, PartialEq, Eq, Debug, PartialOrd)]
pub enum Origin {
    Default,
    Env,
    File,
    CmdLine,
    Override,
}

#[derive(Clone, Debug)]
pub struct Var {
    pub value: String,
    /// expanded when it's used (`=`), not when it was set (`:=`)
    pub recursive: bool,
    pub origin: Origin,
    /// `export` / `unexport` said so; None leaves it to the origin
    pub export: Option<bool>,
}

/// The automatic variables of the rule whose recipe is being expanded
#[derive(Default, Debug)]
pub struct Auto {
    pub target: String,
    /// `$<`
    pub first: String,
    /// `$^`: the prerequisites, each once
    pub all: String,
    /// `$+`: the prerequisites as listed
    pub plus: String,
    /// `$?`: the prerequisites newer than the target
    pub newer: String,
    /// `$*`
    pub stem: String,
    /// `$|`
    pub order_only: String,
}

impl Auto {
    fn get(&self, name: &str) -> Option<String> {
        let mut c = name.chars();
        let base = match c.next()? {
            '@' => &self.target,
            '<' => &self.first,
            '^' => &self.all,
            '+' => &self.plus,
            '?' => &self.newer,
            '*' => &self.stem,
            '|' => &self.order_only,
            '%' => return (name.len() == 1).then(String::new),
            _ => return None,
        };
        match (c.next(), c.next()) {
            (None, _) => Some(base.clone()),
            (Some('D'), None) => Some(map_words(base, |w| dir_of(w).trim_end_matches('/').to_string()).replace("\u{0}", ".")),
            (Some('F'), None) => Some(map_words(base, |w| notdir(w).to_string())),
            _ => None,
        }
    }
}

pub struct Vars {
    pub map: HashMap<String, Var>,
    /// the directory make runs in: `$(wildcard)` and `$(CURDIR)` go by it, as
    /// the process's own working directory isn't make's
    pub cwd: PathBuf,
    expanding: RefCell<Vec<String>>,
}

pub fn words(s: &str) -> impl Iterator<Item = &str> {
    s.split([' ', '\t', '\n']).filter(|w| !w.is_empty())
}

fn map_words(s: &str, f: impl Fn(&str) -> String) -> String {
    words(s).map(f).collect::<Vec<_>>().join(" ")
}

/// `$(dir)`: up to and including the last slash, `./` when there's none
fn dir_of(w: &str) -> &str {
    match w.rfind('/') {
        Some(i) => &w[..=i],
        // `$(@D)` of a plain name is `.`: marked here, as `./` without its slash would be too
        None => "\u{0}/",
    }
}

fn notdir(w: &str) -> &str {
    w.rfind('/').map_or(w, |i| &w[i + 1..])
}

fn suffix_at(w: &str) -> Option<usize> {
    let base = w.rfind('/').map_or(0, |i| i + 1);
    w[base..].rfind('.').map(|i| base + i)
}

/// `$(patsubst)` on one word: None when the pattern doesn't match
pub fn pat_match<'a>(word: &'a str, pattern: &str) -> Option<&'a str> {
    match pattern.split_once('%') {
        Some((pre, post)) => (word.len() >= pre.len() + post.len()).then(|| word.strip_prefix(pre)?.strip_suffix(post)).flatten(),
        None => (word == pattern).then_some(""),
    }
}

pub fn pat_subst(word: &str, pattern: &str, replacement: &str) -> String {
    match pat_match(word, pattern) {
        Some(stem) if pattern.contains('%') => match replacement.split_once('%') {
            Some((a, b)) => format!("{a}{stem}{b}"),
            None => replacement.to_string(),
        },
        Some(_) => replacement.to_string(),
        None => word.to_string(),
    }
}

/// A shell-style pattern (`*`, `?`, `[...]`) against a name
pub fn glob_match(pat: &[u8], name: &[u8]) -> bool {
    match pat.first() {
        None => name.is_empty(),
        Some(b'*') => (0..=name.len()).any(|i| glob_match(&pat[1..], &name[i..])),
        Some(b'?') => !name.is_empty() && glob_match(&pat[1..], &name[1..]),
        Some(b'[') => {
            let Some(&c) = name.first() else { return false };
            let mut i = 1;
            let negate = matches!(pat.get(i), Some(b'!' | b'^'));
            if negate {
                i += 1;
            }
            let mut found = false;
            let start = i;
            while i < pat.len() && (pat[i] != b']' || i == start) {
                if pat.get(i + 1) == Some(&b'-') && pat.get(i + 2).is_some_and(|e| *e != b']') {
                    found |= pat[i] <= c && c <= pat[i + 2];
                    i += 3;
                } else {
                    found |= pat[i] == c;
                    i += 1;
                }
            }
            if i >= pat.len() {
                // no closing bracket: a literal `[`
                return c == b'[' && glob_match(&pat[1..], &name[1..]);
            }
            found != negate && glob_match(&pat[i + 1..], &name[1..])
        }
        Some(b'\\') if pat.len() > 1 => name.first() == Some(&pat[1]) && glob_match(&pat[2..], &name[1..]),
        Some(&c) => name.first() == Some(&c) && glob_match(&pat[1..], &name[1..]),
    }
}

pub fn has_glob(s: &str) -> bool {
    s.contains(['*', '?', '['])
}

/// A pattern the C library's `glob` and this one read differently: a `/` at its end (only
/// directories, or every name with the directories marked, by the library) or two in a row
pub fn odd_glob(s: &str) -> bool {
    has_glob(s) && (s.ends_with('/') || s.contains("//"))
}

/// The existing paths a pattern names, sorted, relative to `cwd` as the pattern is
pub fn glob(cwd: &Path, pattern: &str) -> Vec<String> {
    if !has_glob(pattern) {
        return if cwd.join(pattern).symlink_metadata().is_ok() { vec![pattern.to_string()] } else { vec![] };
    }
    let absolute = pattern.starts_with('/');
    let mut found: Vec<String> = vec![if absolute { "/".to_string() } else { String::new() }];
    let parts: Vec<&str> = pattern.split('/').filter(|p| !p.is_empty()).collect();
    for (n, part) in parts.iter().enumerate() {
        let last = n + 1 == parts.len();
        let mut next = vec![];
        for base in &found {
            let dir = if base.is_empty() { cwd.to_path_buf() } else { cwd.join(base) };
            if !has_glob(part) {
                let p = format!("{base}{part}");
                if cwd.join(&p).symlink_metadata().is_ok() {
                    next.push(if last { p } else { format!("{p}/") });
                }
                continue;
            }
            let Ok(rd) = std::fs::read_dir(&dir) else { continue };
            let mut names: Vec<String> = rd.flatten().filter_map(|e| e.file_name().into_string().ok()).collect();
            names.sort();
            for name in names {
                if (name.starts_with('.') && !part.starts_with('.')) || !glob_match(part.as_bytes(), name.as_bytes()) {
                    continue;
                }
                let p = format!("{base}{name}");
                if last {
                    next.push(p);
                } else if cwd.join(&p).is_dir() {
                    next.push(format!("{p}/"));
                }
            }
        }
        found = next;
    }
    found.sort();
    found
}

/// The index of the bracket closing the reference opened just before `s` (by `open`)
pub fn closing(s: &str, open: u8) -> Option<usize> {
    let close = if open == b'(' { b')' } else { b'}' };
    let mut depth = 0usize;
    for (i, b) in s.bytes().enumerate() {
        if b == open {
            depth += 1;
        } else if b == close {
            if depth == 0 {
                return Some(i);
            }
            depth -= 1;
        }
    }
    None
}

/// A function's arguments: split at the commas outside any reference, at most `max` of them
fn split_args(s: &str, max: usize) -> Vec<&str> {
    let mut out = vec![];
    let (mut depth, mut start) = (0i32, 0usize);
    let b = s.as_bytes();
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'$' if matches!(b.get(i + 1), Some(b'(' | b'{')) => {
                // a nested reference: to its own closing bracket
                if let Some(end) = closing(&s[i + 2..], b[i + 1]) {
                    i += end + 2;
                }
            }
            b'(' | b'{' => depth += 1,
            b')' | b'}' => depth -= 1,
            b',' if depth <= 0 && out.len() + 1 < max => {
                out.push(&s[start..i]);
                start = i + 1;
            }
            _ => {}
        }
        i += 1;
    }
    out.push(&s[start..]);
    out
}

/// (name, least arguments, most arguments; 0 for any number)
const FUNCTIONS: &[(&str, usize, usize)] = &[
    ("subst", 3, 3),
    ("patsubst", 3, 3),
    ("strip", 1, 1),
    ("findstring", 2, 2),
    ("filter", 2, 2),
    ("filter-out", 2, 2),
    ("sort", 1, 1),
    ("word", 2, 2),
    ("wordlist", 3, 3),
    ("words", 1, 1),
    ("firstword", 1, 1),
    ("lastword", 1, 1),
    ("dir", 1, 1),
    ("notdir", 1, 1),
    ("suffix", 1, 1),
    ("basename", 1, 1),
    ("addsuffix", 2, 2),
    ("addprefix", 2, 2),
    ("join", 2, 2),
    ("wildcard", 1, 1),
    ("realpath", 1, 1),
    ("abspath", 1, 1),
    ("if", 2, 3),
    ("or", 1, 0),
    ("and", 1, 0),
    ("foreach", 3, 3),
    ("call", 1, 0),
    ("value", 1, 1),
    ("origin", 1, 1),
    ("flavor", 1, 1),
    ("shell", 1, 1),
    ("error", 1, 1),
    ("warning", 1, 1),
    ("info", 1, 1),
    ("eval", 1, 1),
    ("file", 1, 2),
    ("guile", 1, 1),
    ("let", 3, 3),
    ("intcmp", 2, 5),
];

impl Vars {
    pub fn new(cwd: PathBuf) -> Vars {
        Vars { map: HashMap::new(), cwd, expanding: RefCell::new(vec![]) }
    }

    /// Set a variable, unless one of a higher origin is there
    pub fn set(&mut self, name: &str, value: String, recursive: bool, origin: Origin) {
        match self.map.get_mut(name) {
            Some(v) if v.origin > origin => {}
            Some(v) => {
                v.value = value;
                v.recursive = recursive;
                v.origin = origin;
            }
            None => {
                self.map.insert(name.to_string(), Var { value, recursive, origin, export: None });
            }
        }
    }

    pub fn raw(&self, name: &str) -> Option<&str> {
        self.map.get(name).map(|v| v.value.as_str())
    }

    pub fn value(&self, name: &str, auto: Option<&Auto>) -> Result<String, Stop> {
        if let Some(v) = auto.and_then(|a| a.get(name)) {
            return Ok(v);
        }
        match self.map.get(name) {
            Some(v) if v.recursive => {
                if !v.value.contains('$') {
                    return Ok(v.value.clone());
                }
                if self.expanding.borrow().iter().any(|n| n == name) {
                    return Err(Stop::Fatal(format!("Recursive variable '{name}' references itself (eventually)")));
                }
                self.expanding.borrow_mut().push(name.to_string());
                let r = self.expand(&v.value, auto);
                self.expanding.borrow_mut().pop();
                r
            }
            Some(v) => Ok(v.value.clone()),
            None if super::gnu_only_variable(name) => Err(Stop::Refuse(format!("GNU make's own variable $({name})"))),
            None => Ok(String::new()),
        }
    }

    pub fn expand(&self, s: &str, auto: Option<&Auto>) -> Result<String, Stop> {
        let Some(mut at) = s.find('$') else { return Ok(s.to_string()) };
        let mut out = String::with_capacity(s.len() + 32);
        let mut rest = s;
        loop {
            out.push_str(&rest[..at]);
            let after = &rest[at + 1..];
            let mut chars = after.chars();
            match chars.next() {
                None => {
                    out.push('$');
                    return Ok(out);
                }
                Some('$') => {
                    out.push('$');
                    rest = &after[1..];
                }
                Some(open @ ('(' | '{')) => {
                    let body = &after[1..];
                    let Some(end) = closing(body, open as u8) else {
                        return Err(Stop::Fatal("unterminated variable reference".into()));
                    };
                    out.push_str(&self.reference(&body[..end], auto)?);
                    rest = &body[end + 1..];
                }
                Some(c) => {
                    out.push_str(&self.value(&after[..c.len_utf8()], auto)?);
                    rest = &after[c.len_utf8()..];
                }
            }
            match rest.find('$') {
                Some(i) => at = i,
                None => {
                    out.push_str(rest);
                    return Ok(out);
                }
            }
        }
    }

    /// What's between the brackets of `$(...)`
    fn reference(&self, body: &str, auto: Option<&Auto>) -> Result<String, Stop> {
        // a function: its name, then white space
        if let Some(sp) = body.find([' ', '\t'])
            && let Some(&(name, min, max)) = FUNCTIONS.iter().find(|(n, ..)| *n == &body[..sp])
        {
            let args = split_args(body[sp..].trim_start_matches([' ', '\t']), if max == 0 { usize::MAX } else { max });
            if args.len() < min {
                return Err(Stop::Fatal(format!("insufficient number of arguments ({}) to function '{name}'", args.len())));
            }
            return self.function(name, &args, auto);
        }
        // `$(VAR:a=b)`
        if let Some(colon) = top_level(body, b':')
            && let Some(eq) = body[colon..].find('=')
        {
            let name = self.expand(&body[..colon], auto)?;
            let from = self.expand(&body[colon + 1..colon + eq], auto)?;
            let to = self.expand(&body[colon + eq + 1..], auto)?;
            let value = self.value(&name, auto)?;
            if from.contains("\\%") || to.contains("\\%") {
                return Err(Stop::Refuse("a \\% in a substitution reference".into()));
            }
            if value.contains('\n') {
                return Err(Stop::Refuse("a newline in the value of a substitution reference".into()));
            }
            let (from, to) = if from.contains('%') { (from, to) } else { (format!("%{from}"), format!("%{to}")) };
            return Ok(map_words(&value, |w| pat_subst(w, &from, &to)));
        }
        if body.contains('$') {
            let name = self.expand(body, auto)?;
            return self.value(&name, auto);
        }
        self.value(body, auto)
    }

    fn function(&self, name: &str, raw: &[&str], auto: Option<&Auto>) -> Result<String, Stop> {
        // the ones that expand their arguments as they go
        match name {
            "if" => {
                let cond = self.expand(raw[0].trim_matches([' ', '\t']), auto)?;
                return match (cond.is_empty(), raw.get(2)) {
                    (false, _) => self.expand(raw[1], auto),
                    (true, Some(e)) => self.expand(e, auto),
                    (true, None) => Ok(String::new()),
                };
            }
            "or" | "and" => {
                let mut last = String::new();
                for a in raw {
                    last = self.expand(a.trim_matches([' ', '\t']), auto)?;
                    if last.is_empty() != (name == "or") {
                        return Ok(if name == "or" { last } else { String::new() });
                    }
                }
                return Ok(if name == "or" { String::new() } else { last });
            }
            "foreach" | "call" | "eval" | "file" | "guile" | "let" | "intcmp" => {
                // they set variables while expanding, which this reader's variables don't do
                return Err(Stop::Refuse(format!("the $({name} ...) function")));
            }
            _ => {}
        }
        let a: Vec<String> = raw.iter().map(|x| self.expand(x, auto)).collect::<Result<_, _>>()?;
        // GNU make 3.81 splits words at spaces and tabs only (but for `strip`), later ones at a
        // newline too
        if !matches!(name, "strip" | "subst" | "findstring" | "error" | "shell" | "warning" | "info" | "origin" | "flavor" | "value") && a.iter().any(|x| x.contains('\n')) {
            return Err(Stop::Refuse(format!("a newline in an argument of $({name} ...)")));
        }
        // `\%` is a plain percent sign to make
        if matches!(name, "filter" | "filter-out" | "patsubst") && a[..a.len() - 1].iter().any(|x| x.contains("\\%")) {
            return Err(Stop::Refuse(format!("a \\% in a pattern of $({name} ...)")));
        }
        Ok(match name {
            "subst" => {
                if a[0].is_empty() {
                    format!("{}{}", a[2], a[1])
                } else {
                    a[2].replace(&a[0], &a[1])
                }
            }
            "patsubst" => map_words(&a[2], |w| pat_subst(w, &a[0], &a[1])),
            "strip" => words(&a[0]).collect::<Vec<_>>().join(" "),
            "findstring" => {
                if a[1].contains(&a[0]) {
                    a[0].clone()
                } else {
                    String::new()
                }
            }
            "filter" | "filter-out" => {
                let pats: Vec<&str> = words(&a[0]).collect();
                words(&a[1]).filter(|w| pats.iter().any(|p| pat_match(w, p).is_some()) == (name == "filter")).collect::<Vec<_>>().join(" ")
            }
            "sort" => {
                let mut w: Vec<&str> = words(&a[0]).collect();
                w.sort();
                w.dedup();
                w.join(" ")
            }
            "word" => {
                let n: usize = a[0].trim().parse().ok().filter(|n| *n > 0).ok_or_else(|| Stop::Fatal("first argument to 'word' function must be greater than 0".into()))?;
                words(&a[1]).nth(n - 1).unwrap_or("").to_string()
            }
            "wordlist" => {
                let s: usize = a[0].trim().parse().ok().filter(|n| *n > 0).ok_or_else(|| Stop::Fatal("invalid first argument to 'wordlist' function".into()))?;
                let e: usize = a[1].trim().parse().map_err(|_| Stop::Fatal("non-numeric second argument to 'wordlist' function".into()))?;
                words(&a[2]).skip(s - 1).take((e + 1).saturating_sub(s)).collect::<Vec<_>>().join(" ")
            }
            "words" => words(&a[0]).count().to_string(),
            "firstword" => words(&a[0]).next().unwrap_or("").to_string(),
            "lastword" => words(&a[0]).last().unwrap_or("").to_string(),
            "dir" => map_words(&a[0], |w| dir_of(w).replace('\u{0}', ".")),
            "notdir" => map_words(&a[0], |w| notdir(w).to_string()),
            "suffix" => words(&a[0]).filter_map(|w| suffix_at(w).map(|i| &w[i..])).collect::<Vec<_>>().join(" "),
            "basename" => map_words(&a[0], |w| suffix_at(w).map_or(w, |i| &w[..i]).to_string()),
            "addsuffix" => map_words(&a[1], |w| format!("{w}{}", a[0])),
            "addprefix" => map_words(&a[1], |w| format!("{}{w}", a[0])),
            "join" => {
                let (x, y): (Vec<&str>, Vec<&str>) = (words(&a[0]).collect(), words(&a[1]).collect());
                (0..x.len().max(y.len())).map(|i| format!("{}{}", x.get(i).unwrap_or(&""), y.get(i).unwrap_or(&""))).collect::<Vec<_>>().join(" ")
            }
            "wildcard" => {
                if let Some(p) = words(&a[0]).find(|p| odd_glob(p)) {
                    return Err(Stop::Refuse(format!("the wildcard {p}")));
                }
                words(&a[0]).flat_map(|p| glob(&self.cwd, p)).collect::<Vec<_>>().join(" ")
            }
            "abspath" => map_words(&a[0], |w| abspath(&self.cwd, w)),
            "realpath" => words(&a[0]).filter_map(|w| std::fs::canonicalize(self.cwd.join(w)).ok().map(|p| p.to_string_lossy().into_owned())).collect::<Vec<_>>().join(" "),
            "origin" | "flavor" | "value" if super::gnu_only_variable(&a[0]) => return Err(Stop::Refuse(format!("the variable {}", a[0]))),
            "value" => self.raw(&a[0]).unwrap_or("").to_string(),
            "origin" => match self.map.get(a[0].as_str()).map(|v| v.origin) {
                None => "undefined",
                Some(Origin::Default) => "default",
                Some(Origin::Env) => "environment",
                Some(Origin::File) => "file",
                Some(Origin::CmdLine) => "command line",
                Some(Origin::Override) => "override",
            }
            .to_string(),
            "flavor" => match self.map.get(a[0].as_str()) {
                None => "undefined",
                Some(v) if v.recursive => "recursive",
                Some(_) => "simple",
            }
            .to_string(),
            // a command that the step's timeout and log wouldn't cover
            "shell" => return Err(Stop::Refuse("the $(shell ...) function".into())),
            "error" => return Err(Stop::Fatal(a[0].clone())),
            // what they print goes to make's own output, which this function doesn't have
            "warning" | "info" => return Err(Stop::Refuse(format!("the $({name} ...) function"))),
            _ => return Err(Stop::Refuse(format!("the $({name} ...) function"))),
        })
    }
}

/// The first `c` outside any nested reference
pub fn top_level(s: &str, c: u8) -> Option<usize> {
    let b = s.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'$' && matches!(b.get(i + 1), Some(b'(' | b'{')) {
            i += 2 + closing(&s[i + 2..], b[i + 1])?;
        } else if b[i] == c {
            return Some(i);
        }
        i += 1;
    }
    None
}

fn abspath(cwd: &Path, w: &str) -> String {
    let full = if w.starts_with('/') { PathBuf::from(w) } else { cwd.join(w) };
    let mut parts: Vec<&std::ffi::OsStr> = vec![];
    for c in full.components() {
        match c {
            std::path::Component::Normal(p) => parts.push(p),
            std::path::Component::ParentDir => {
                parts.pop();
            }
            _ => {}
        }
    }
    format!("/{}", parts.iter().map(|p| p.to_string_lossy()).collect::<Vec<_>>().join("/"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vars(defs: &[(&str, &str)]) -> Vars {
        let mut v = Vars::new(PathBuf::from("."));
        for (k, val) in defs {
            v.set(k, val.to_string(), true, Origin::File);
        }
        v
    }

    #[test]
    fn references() {
        let v = vars(&[("A", "a $(B)"), ("B", "b"), ("X", "y"), ("OBJ", "foo.c bar.c baz.h"), ("N", "A")]);
        let e = |s: &str| v.expand(s, None).unwrap();
        assert_eq!(e("$(A) ${B} $X $$ $(NONE)x"), "a b b y $ x");
        assert_eq!(e("$(OBJ:.c=.o)"), "foo.o bar.o baz.h");
        assert_eq!(e("$(OBJ:%.c=x/%.o)"), "x/foo.o x/bar.o baz.h");
        assert_eq!(e("$($(N))"), "a b");
        assert_eq!(e("cost: 5$"), "cost: 5$");
    }

    #[test]
    fn functions() {
        let v = vars(&[("L", "c.c  a.o b.c a.o"), ("E", "")]);
        let e = |s: &str| v.expand(s, None).unwrap();
        assert_eq!(e("$(sort $(L))"), "a.o b.c c.c");
        assert_eq!(e("$(filter %.c,$(L))|$(filter-out %.c,$(L))"), "c.c b.c|a.o a.o");
        assert_eq!(e("$(patsubst %.c,%.o,$(L))"), "c.o a.o b.o a.o");
        assert_eq!(e("$(subst a,A,banana)"), "bAnAnA");
        assert_eq!(e("$(strip  a   b )|$(words $(L))|$(word 2,$(L))|$(firstword $(L))|$(lastword $(L))"), "a b|4|a.o|c.c|a.o");
        assert_eq!(e("$(dir src/a.c b.c)|$(notdir src/a.c b.c)|$(suffix a.c b d/e.f.g)|$(basename a.c d.x/e)"), "src/ ./|a.c b.c|.c .g|a d.x/e");
        assert_eq!(e("$(addsuffix .o,a b)|$(addprefix x/,a b)|$(join a b,1 2 3)"), "a.o b.o|x/a x/b|a1 b2 3");
        assert_eq!(e("$(if $(E),yes,no)|$(if x,yes)|$(or $(E),b)|$(and a,$(E))|$(and a,b)"), "no|yes|b||b");
        assert_eq!(e("$(findstring an,banana)|$(wordlist 2,3,a b c d)"), "an|b c");
        assert_eq!(e("$(origin L)|$(origin NOPE)|$(flavor L)|$(value L)"), "file|undefined|recursive|c.c  a.o b.c a.o");
        assert!(matches!(v.expand("$(eval X=1)", None), Err(Stop::Refuse(_))));
        assert!(matches!(v.expand("$(error stop here)", None), Err(Stop::Fatal(m)) if m == "stop here"));
    }

    #[test]
    fn refused_arguments() {
        let v = vars(&[("NL", "a\nb"), ("P", "foo\\%bar")]);
        for text in ["$(words $(NL))", "$(filter a,$(NL))", "$(NL:a=b)", "$(filter $(P),foo%bar)", "$(filter-out foo\\%bar,x)", "$(patsubst a,\\%,x)", "$(X:\\%=a)", "$(wildcard src*/)", "$(wildcard a//b*)"] {
            assert!(matches!(v.expand(text, None), Err(Stop::Refuse(_))), "{text}");
        }
        assert_eq!(v.expand("$(strip $(NL))|$(subst a,c,$(NL))|$(filter %,a\\b)|$(wildcard nope//x)", None).unwrap(), "a b|c\nb|a\\b|");
    }

    #[test]
    fn automatic() {
        let v = vars(&[]);
        let a = Auto { target: "blib/lib/Foo.pm".into(), first: "lib/Foo.pm".into(), all: "lib/Foo.pm Makefile".into(), stem: "Foo".into(), ..Default::default() };
        assert_eq!(v.expand("$@ $< $^ $* $(@D) $(@F) $(<D)", Some(&a)).unwrap(), "blib/lib/Foo.pm lib/Foo.pm lib/Foo.pm Makefile Foo blib/lib Foo.pm lib");
        let a = Auto { target: "pm_to_blib".into(), ..Default::default() };
        assert_eq!(v.expand("$(@D)", Some(&a)).unwrap(), ".");
    }

    #[test]
    fn self_reference_is_an_error() {
        let v = vars(&[("A", "$(B)"), ("B", "$(A)")]);
        assert!(matches!(v.expand("$(A)", None), Err(Stop::Fatal(_))));
    }

    #[test]
    fn globs() {
        assert!(glob_match(b"*.c", b"foo.c"));
        assert!(!glob_match(b"*.c", b"foo.h"));
        assert!(glob_match(b"f?o[a-c].[!x]", b"foob.c"));
        assert!(!glob_match(b"f?o[a-c].[!x]", b"foob.x"));
    }
}
