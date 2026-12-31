//! Reading a Makefile into rules and variables, as GNU make reads the dialect
//! ExtUtils::MakeMaker and its users write. A construct this reader doesn't know stops it
//! with `Stop::Refuse`, and the Makefile goes to the system make.

use super::Stop;
use super::expand::{Origin, Vars, closing, has_glob, odd_glob, top_level, words};
use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

#[derive(Debug)]
pub struct Recipe {
    /// each line as written, without its tab; a continued line keeps its backslash-newlines
    pub lines: Vec<String>,
    pub file: Arc<str>,
    pub line: usize,
}

#[derive(Debug, Default, Clone)]
pub struct Rule {
    pub prereqs: Vec<String>,
    pub order_only: Vec<String>,
    pub recipe: Option<Arc<Recipe>>,
}

#[derive(Debug, Default)]
pub struct File {
    /// a `::` target: each rule stands alone. Else there's one rule, the `:` lines merged
    pub double_colon: bool,
    pub rules: Vec<Rule>,
    pub phony: bool,
    /// it's the target of a rule (not only a prerequisite)
    pub is_target: bool,
}

/// `%TARGET: %SOURCE` from a suffix rule; an empty target suffix is `.c:`'s `%: %.c`
#[derive(Debug, Clone)]
pub struct Implicit {
    pub target: String,
    pub source: String,
    /// None: one of GNU make's built-in rules, which this make doesn't have
    pub recipe: Option<Arc<Recipe>>,
}

#[derive(Default)]
pub struct Db {
    pub files: HashMap<String, File>,
    /// targets in the order they were first seen
    pub order: Vec<String>,
    pub default_goal: Option<String>,
    pub suffixes: Vec<String>,
    pub implicit: Vec<Implicit>,
    pub not_parallel: bool,
    pub silent_all: bool,
    pub silent: Vec<String>,
    pub ignore_all: bool,
    pub ignore: Vec<String>,
    pub delete_on_error: bool,
    pub export_all: bool,
    /// the Makefiles read, in order
    pub makefiles: Vec<String>,
    /// files an `-include` named that aren't there: make would make one that has a rule
    pub absent_includes: Vec<String>,
    /// what make says while reading (a target given two recipes)
    pub warnings: Vec<String>,
}

/// GNU make's default suffix list
const SUFFIXES: &str = ".out .a .ln .o .c .cc .C .cpp .p .f .F .m .r .y .l .ym .lm .s .S .mod .sym .def .h .info .dvi .tex .texinfo .texi .txinfo .w .ch .web .sh .elc .el";

/// The suffix rules GNU make has built in (`make -p`): which exist, not what they run. When
/// one of them would be the rule for a file, this make leaves the Makefile to the system make
const BUILTIN_RULES: &str = ".o .c .cc .C .cpp .p .f .F .m .r .s .S .mod .sh .c.o .cc.o .C.o .cpp.o .p.o .f.o .F.o .F.f .m.o .r.o .r.f .y.ln .y.c .l.ln .l.c .l.r .ym.m .lm.m .s.o .S.o .S.s .mod.o .def.sym .tex.dvi .texinfo.info .texinfo.dvi .texi.info .texi.dvi .txinfo.info .txinfo.dvi .w.c .w.tex .web.p .web.tex .c.ln";

const DIRECTIVES: &[&str] = &["vpath", "undefine", "private", "load", "-load"];

struct Open {
    targets: Vec<String>,
    rule: Rule,
    double: bool,
    /// `target: ;`: a recipe, though of no lines, so no suffix rule is looked for
    empty: bool,
    lines: Vec<String>,
    line: usize,
}

struct Reader<'a> {
    db: &'a mut Db,
    vars: &'a mut Vars,
    file: Arc<str>,
    open: Option<Open>,
    depth: usize,
    /// the line being read had a comment taken off
    comment_cut: bool,
}

/// One logical line: where it starts, and its physical lines
fn logical_lines(text: &str) -> Vec<(usize, Vec<&str>)> {
    let mut out: Vec<(usize, Vec<&str>)> = vec![];
    let mut cont = false;
    for (i, line) in text.split('\n').enumerate() {
        let line = line.strip_suffix('\r').unwrap_or(line);
        if cont {
            out.last_mut().unwrap().1.push(line);
        } else {
            out.push((i + 1, vec![line]));
        }
        cont = line.bytes().rev().take_while(|b| *b == b'\\').count() % 2 == 1;
    }
    if text.ends_with('\n') {
        out.pop();
    }
    out
}

/// A non-recipe line: each backslash-newline, with the white space around it, is one space,
/// and so are several in a row
fn join(parts: &[&str]) -> String {
    let mut s = String::new();
    for (i, p) in parts.iter().enumerate() {
        let p = if i > 0 { p.trim_start_matches([' ', '\t']) } else { p };
        if i + 1 < parts.len() {
            // of the 2n+1 backslashes that continue the line, make keeps n
            let slashes = p.bytes().rev().take_while(|b| *b == b'\\').count();
            let body = p[..p.len() - slashes.div_ceil(2)].trim_end_matches([' ', '\t']);
            // a line of only a backslash adds no second space
            if i > 0 && body.is_empty() && s.ends_with(' ') {
                continue;
            }
            s.push_str(body);
            s.push(' ');
        } else {
            s.push_str(p);
        }
    }
    s
}

/// Without its comment; `\#` is a `#`
fn strip_comment(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = String::with_capacity(s.len());
    let mut start = 0;
    for i in 0..b.len() {
        if b[i] == b'#' {
            let slashes = b[..i].iter().rev().take_while(|c| **c == b'\\').count();
            if slashes % 2 == 0 {
                out.push_str(&s[start..i - slashes / 2]);
                return out;
            }
            out.push_str(&s[start..i - slashes.div_ceil(2)]);
            start = i;
        }
    }
    out.push_str(&s[start..]);
    out
}

/// A `#` inside a `$(...)` that the line's comment doesn't come before: GNU make 4.3 and
/// later read it as part of the reference, older ones as the start of a comment
fn hash_in_reference(s: &str) -> bool {
    let b = s.as_bytes();
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'#' if b[..i].iter().rev().take_while(|c| **c == b'\\').count() % 2 == 0 => return false,
            b'$' if b.get(i + 1) == Some(&b'$') => i += 1,
            b'$' if matches!(b.get(i + 1), Some(b'(' | b'{')) => {
                let end = closing(&s[i + 2..], b[i + 1]).map_or(b.len(), |e| i + 2 + e);
                if s[i + 2..end].contains('#') {
                    return true;
                }
                i = end;
            }
            _ => {}
        }
        i += 1;
    }
    false
}

/// A rule's line that goes on over several lines after its `;`: the line up to the `;`,
/// and the recipe with its backslash-newlines, as make keeps them there (and only there)
fn continued_inline_recipe(parts: &[&str]) -> Option<(String, String)> {
    let raw = parts.join("\n");
    let semi = top_level(&raw, b';')?;
    if !raw[semi..].contains('\n') {
        return None;
    }
    let head: Vec<&str> = raw[..semi].split('\n').collect();
    let mut recipe = String::new();
    for (i, p) in raw[semi + 1..].split('\n').enumerate() {
        if i > 0 {
            recipe.push('\n');
        }
        recipe.push_str(if i == 0 { p.trim_start_matches([' ', '\t']) } else { p.strip_prefix('\t').unwrap_or(p) });
    }
    Some((join(&head), recipe))
}

/// The variables GNU make itself reads or runs the Makefile by: a value for one of them
/// changes what make does in ways this make doesn't follow
pub fn makes_own_variable(name: &str) -> bool {
    matches!(name, ".RECIPEPREFIX" | ".SHELLFLAGS" | ".LIBPATTERNS" | ".EXTRA_PREREQS" | ".DEFAULT_GOAL" | ".INCLUDE_DIRS" | "MAKEFLAGS" | "GNUMAKEFLAGS" | "MAKEFILES" | "MAKEOVERRIDES" | "MFLAGS" | "VPATH" | "GPATH" | "MAKELEVEL")
}

fn first_word(s: &str) -> (&str, &str) {
    let s = s.trim_start_matches([' ', '\t']);
    match s.find([' ', '\t']) {
        Some(i) => (&s[..i], s[i..].trim_start_matches([' ', '\t'])),
        None => (s, ""),
    }
}

/// `NAME op value` of a variable assignment
fn assignment(line: &str) -> Option<(&str, &str, &str)> {
    let b = line.as_bytes();
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'=' => return Some((line[..i].trim(), "=", &line[i + 1..])),
            b':' if b.get(i + 1) == Some(&b'=') => return Some((line[..i].trim(), ":=", &line[i + 2..])),
            b':' if b.get(i + 1) == Some(&b':') && b.get(i + 2) == Some(&b'=') => return Some((line[..i].trim(), ":=", &line[i + 3..])),
            b':' => return None,
            b'+' | b'?' | b'!' if b.get(i + 1) == Some(&b'=') => return Some((line[..i].trim(), &line[i..i + 2], &line[i + 2..])),
            b'$' if matches!(b.get(i + 1), Some(b'(' | b'{')) => {
                let close = if b[i + 1] == b'(' { b')' } else { b'}' };
                let mut depth = 0;
                i += 2;
                while i < b.len() {
                    if b[i] == close {
                        if depth == 0 {
                            break;
                        }
                        depth -= 1;
                    } else if b[i] == if close == b')' { b'(' } else { b'{' } {
                        depth += 1;
                    }
                    i += 1;
                }
            }
            _ => {}
        }
        i += 1;
    }
    None
}

pub fn read(db: &mut Db, vars: &mut Vars, cwd: &Path, name: &str) -> Result<(), Stop> {
    read_depth(db, vars, cwd, name, 0)
}

fn read_depth(db: &mut Db, vars: &mut Vars, cwd: &Path, name: &str, depth: usize) -> Result<(), Stop> {
    // the Makefile the run was given: make says why it can't read it, then that nothing makes it
    let bytes = std::fs::read(cwd.join(name)).map_err(|e| {
        let why = format!("{name}: {}", super::os_error(&e));
        Stop::Fatal(if depth == 0 { format!("{why}\n*** No rule to make target '{name}'.  Stop.") } else { why })
    })?;
    let text = match String::from_utf8(bytes) {
        Ok(t) => t.strip_prefix('\u{feff}').map(str::to_string).unwrap_or(t),
        // an author's name in Latin-1, in the comment MakeMaker writes its arguments in:
        // comment lines don't matter. Bytes elsewhere would have to reach a command as
        // they are
        Err(e) => {
            let bytes = e.into_bytes();
            let mut kept: Vec<u8> = Vec::with_capacity(bytes.len());
            let mut continued = false;
            for line in bytes.split_inclusive(|b| *b == b'\n') {
                let body = line.strip_suffix(b"\n").unwrap_or(line);
                if !continued && body.first() == Some(&b'#') && std::str::from_utf8(body).is_err() {
                    kept.extend_from_slice(b"#\n");
                } else {
                    kept.extend_from_slice(line);
                }
                continued = body.last() == Some(&b'\\');
            }
            String::from_utf8(kept).map_err(|_| Stop::Refuse(format!("{name}: it isn't UTF-8")))?
        }
    };
    // GNU make 4 splits words at these too, and older ones don't
    let b = text.as_bytes();
    if (0..b.len()).any(|i| matches!(b[i], 0xb | 0xc) || (b[i] == b'\r' && b.get(i + 1).is_some_and(|c| *c != b'\n'))) {
        return Err(Stop::Refuse(format!("{name}: a carriage return, form feed or vertical tab in a line")));
    }
    db.makefiles.push(name.to_string());
    let list = match vars.raw("MAKEFILE_LIST") {
        Some(l) => format!("{l} {name}"),
        None => format!(" {name}"),
    };
    vars.set("MAKEFILE_LIST", list, false, Origin::File);
    let mut r = Reader { db, vars, file: Arc::from(name), open: None, depth, comment_cut: false };
    r.text(cwd, &text).map_err(|(line, stop)| match stop {
        Stop::Refuse(why) => Stop::Refuse(format!("{name}:{line}: {why}")),
        Stop::Fatal(why) => Stop::Fatal(format!("{name}:{line}: *** {why}.  Stop.")),
    })
}

impl Reader<'_> {
    fn text(&mut self, cwd: &Path, text: &str) -> Result<(), (usize, Stop)> {
        // the conditionals being read: (this branch is live, some branch was taken, the
        // enclosing ones are live)
        let mut conds: Vec<(bool, bool, bool)> = vec![];
        let mut define: Option<(String, usize, Vec<String>, usize)> = None;
        for (n, parts) in logical_lines(text) {
            let at = |s: Stop| (n, s);
            let live = conds.last().is_none_or(|c| c.0 && c.2);
            if let Some((name, nest, body, start)) = &mut define {
                // each line of the value has its continuations joined, as outside a define;
                // a line that starts with a tab is neither `define` nor `endef`
                let joined = join(&parts);
                match first_word(&joined).0 {
                    _ if joined.starts_with('\t') => {}
                    "define" => *nest += 1,
                    "endef" if *nest > 0 => *nest -= 1,
                    "endef" => {
                        let (name, body, _start) = (name.clone(), body.join("\n"), *start);
                        define = None;
                        if live {
                            self.vars.set(&name, body, true, Origin::File);
                        }
                        continue;
                    }
                    _ => {}
                }
                body.push(joined);
                continue;
            }
            if parts[0].starts_with('\t')
                && let Some(open) = self.open.as_mut()
            {
                if live {
                    // the recipe line: its tab off, and one off each continuation line
                    let mut line = parts[0][1..].to_string();
                    for p in &parts[1..] {
                        line.push('\n');
                        line.push_str(p.strip_prefix('\t').unwrap_or(p));
                    }
                    if !line.trim().is_empty() || line.contains('\n') {
                        if open.lines.is_empty() {
                            // make names a recipe by its first line
                            open.line = n;
                        }
                        open.lines.push(line);
                    }
                }
                continue;
            }
            let joined = join(&parts);
            let line = strip_comment(&joined);
            self.comment_cut = line.len() < joined.trim_end().len();
            let (word, rest) = first_word(&line);
            if word.is_empty() {
                continue;
            }
            if live && hash_in_reference(&joined) {
                return Err(at(Stop::Refuse("a # inside a variable reference".into())));
            }
            match word {
                "ifeq" | "ifneq" | "ifdef" | "ifndef" => {
                    let truth = if live { self.condition(word, rest).map_err(at)? } else { false };
                    conds.push((truth, truth, live));
                    continue;
                }
                "else" => {
                    let Some(c) = conds.last().copied() else { return Err(at(Stop::Fatal("extraneous 'else'".into()))) };
                    let (w2, r2) = first_word(rest);
                    let truth = if c.1 || !c.2 {
                        false
                    } else if w2.is_empty() {
                        true
                    } else if matches!(w2, "ifeq" | "ifneq" | "ifdef" | "ifndef") {
                        self.condition(w2, r2).map_err(at)?
                    } else {
                        return Err(at(Stop::Fatal("extraneous text after 'else' directive".into())));
                    };
                    *conds.last_mut().unwrap() = (truth, c.1 || truth, c.2);
                    continue;
                }
                "endif" => {
                    if conds.pop().is_none() {
                        return Err(at(Stop::Fatal("extraneous 'endif'".into())));
                    }
                    continue;
                }
                _ => {}
            }
            if !live {
                continue;
            }
            if parts[0].starts_with('\t') {
                return Err(at(Stop::Refuse("a line that starts with a tab outside a rule".into())));
            }
            // a directive word followed by an assignment operator or a colon is a name
            let plain_word = !rest.starts_with(['=', ':']) && !rest.starts_with("+=") && !rest.starts_with("?=") && !rest.starts_with("!=");
            if plain_word {
                match word {
                    "define" => {
                        self.close().map_err(at)?;
                        if top_level(rest, b'=').is_some() {
                            // GNU make 3.82 and later; to older ones it's part of the name
                            return Err(at(Stop::Refuse("a define with an assignment operator".into())));
                        }
                        let name = self.vars.expand(rest, None).map_err(at)?;
                        let name = name.trim_matches([' ', '\t']).to_string();
                        if name.is_empty() {
                            return Err(at(Stop::Fatal("empty variable name".into())));
                        }
                        if name.contains([' ', '\t']) {
                            return Err(at(Stop::Refuse("a variable name with white space".into())));
                        }
                        define = Some((name, 0, vec![], n));
                        continue;
                    }
                    "endef" => return Err(at(Stop::Fatal("extraneous 'endef'".into()))),
                    "include" | "-include" | "sinclude" if !rest.is_empty() => {
                        self.close().map_err(at)?;
                        let names = self.vars.expand(rest, None).map_err(at)?;
                        for name in words(&names) {
                            if odd_glob(name) {
                                return Err(at(Stop::Refuse(format!("the wildcard {name}"))));
                            }
                            let mut found = if has_glob(name) { super::expand::glob(cwd, name) } else { vec![name.to_string()] };
                            if found.is_empty() {
                                // a pattern that matches nothing is a name, as in the shell
                                found.push(name.to_string());
                            }
                            for f in found {
                                if !cwd.join(&f).is_file() {
                                    self.db.absent_includes.push(f.clone());
                                    if word == "include" {
                                        // make would look for a rule to make it, and start over
                                        return Err(at(Stop::Refuse(format!("include of {f}, which isn't there"))));
                                    }
                                    continue;
                                }
                                if std::fs::File::open(cwd.join(&f)).is_err() {
                                    // make goes on, and looks for a rule to make it
                                    return Err(at(Stop::Refuse(format!("include of {f}, which can't be read"))));
                                }
                                if self.depth > 16 {
                                    return Err(at(Stop::Fatal("includes nested too deeply".into())));
                                }
                                read_depth(self.db, self.vars, cwd, &f, self.depth + 1).map_err(|s| (n, s))?;
                            }
                        }
                        continue;
                    }
                    "export" | "unexport" => {
                        self.close().map_err(at)?;
                        self.export(word == "export", rest).map_err(at)?;
                        continue;
                    }
                    "override" => {
                        self.close().map_err(at)?;
                        let Some((name, op, value)) = assignment(rest) else { return Err(at(Stop::Refuse("an override directive this make doesn't read".into()))) };
                        self.assign(name, op, value, Origin::Override).map_err(at)?;
                        continue;
                    }
                    w if DIRECTIVES.contains(&w) => return Err(at(Stop::Refuse(format!("the {w} directive")))),
                    w if w.starts_with('.') && matches!(&w[1..], "include" | "sinclude" | "if" | "ifdef" | "ifndef" | "else" | "elif" | "endif" | "for" | "endfor" | "undef" | "error" | "warning" | "export" | "info") => {
                        return Err(at(Stop::Refuse(format!("the BSD make directive {w}"))));
                    }
                    _ => {}
                }
            }
            if let Some((name, op, value)) = assignment(&line) {
                self.close().map_err(at)?;
                self.assign(name, op, value, Origin::File).map_err(at)?;
                continue;
            }
            self.close().map_err(at)?;
            let continued = if parts.len() > 1 && !self.comment_cut { continued_inline_recipe(&parts) } else { None };
            match continued {
                Some((head, recipe)) => self.rule(&head, n, Some(recipe)).map_err(at)?,
                None => self.rule(&line, n, None).map_err(at)?,
            }
        }
        self.close().map_err(|s| (0, s))?;
        if define.is_some() {
            return Err((0, Stop::Fatal("missing 'endef', unterminated 'define'".into())));
        }
        if !conds.is_empty() {
            return Err((0, Stop::Fatal("missing 'endif'".into())));
        }
        Ok(())
    }

    fn condition(&mut self, word: &str, rest: &str) -> Result<bool, Stop> {
        let rest = rest.trim();
        if word == "ifdef" || word == "ifndef" {
            let name = self.vars.expand(rest, None)?;
            if super::gnu_only_variable(name.trim()) {
                return Err(Stop::Refuse(format!("the variable {}", name.trim())));
            }
            let defined = self.vars.raw(name.trim()).is_some_and(|v| !v.is_empty());
            return Ok(defined == (word == "ifdef"));
        }
        let (a, b) = if let Some(inner) = rest.strip_prefix('(').and_then(|r| r.strip_suffix(')')) {
            let comma = top_level_comma(inner).ok_or_else(|| Stop::Fatal("invalid syntax in conditional".into()))?;
            (inner[..comma].trim_end(), inner[comma + 1..].trim_start())
        } else {
            let quoted = |s: &str| -> Option<(usize, usize)> {
                let q = s.chars().next().filter(|c| matches!(c, '"' | '\''))?;
                s[1..].find(q).map(|e| (1, e + 1))
            };
            let (s1, e1) = quoted(rest).ok_or_else(|| Stop::Fatal("invalid syntax in conditional".into()))?;
            let second = rest[e1 + 1..].trim_start();
            let (s2, e2) = quoted(second).ok_or_else(|| Stop::Fatal("invalid syntax in conditional".into()))?;
            (&rest[s1..e1], &second[s2..e2])
        };
        let (a, b) = (self.vars.expand(a, None)?, self.vars.expand(b, None)?);
        Ok((a == b) == (word == "ifeq"))
    }

    fn export(&mut self, on: bool, rest: &str) -> Result<(), Stop> {
        if rest.is_empty() {
            if !on {
                return Err(Stop::Refuse("unexport of every variable".into()));
            }
            self.db.export_all = true;
            return Ok(());
        }
        if !on && assignment(rest).is_some() {
            // GNU make 3.82 and later assign; to older ones it's all a name
            return Err(Stop::Refuse("unexport with an assignment".into()));
        }
        if let Some((name, op, value)) = assignment(rest) {
            let name = self.assign(name, op, value, Origin::File)?;
            if let Some(v) = self.vars.map.get_mut(&name) {
                v.export = Some(true);
            }
            return Ok(());
        }
        let names = self.vars.expand(rest, None)?;
        for name in words(&names) {
            match self.vars.map.get_mut(name) {
                Some(v) => v.export = Some(on),
                None => {
                    self.vars.set(name, String::new(), true, Origin::File);
                    self.vars.map.get_mut(name).unwrap().export = Some(on);
                }
            }
        }
        Ok(())
    }

    /// The variable's name, expanded
    fn assign(&mut self, name: &str, op: &str, value: &str, origin: Origin) -> Result<String, Stop> {
        let name = self.vars.expand(name, None)?;
        if name.is_empty() {
            return Err(Stop::Fatal("empty variable name".into()));
        }
        if name.contains([' ', '\t']) {
            return Err(Stop::Refuse("a variable name with white space".into()));
        }
        if makes_own_variable(&name) {
            return Err(Stop::Refuse(format!("a value for {name}")));
        }
        let value = value.trim_start_matches([' ', '\t']);
        // `$(MAKE)` stays this make whatever the Makefile names (MakeMaker's `MAKE = make`):
        // that's the same only for a program's name, without arguments
        if name == "MAKE" && origin == Origin::File && (op == "+=" || value.trim_end().contains([' ', '\t', '$'])) {
            return Err(Stop::Refuse("a value for MAKE that is more than a program".into()));
        }
        match op {
            "=" => self.vars.set(&name, value.to_string(), true, origin),
            ":=" => {
                let v = self.vars.expand(value, None)?;
                self.vars.set(&name, v, false, origin);
            }
            "?=" => {
                if !self.vars.map.contains_key(&name) {
                    self.vars.set(&name, value.to_string(), true, origin);
                }
            }
            "+=" => match self.vars.map.get(&name) {
                None => self.vars.set(&name, value.to_string(), true, origin),
                Some(v) if v.origin > origin => {}
                Some(v) => {
                    let (old, recursive) = (v.value.clone(), v.recursive);
                    let add = if recursive { value.to_string() } else { self.vars.expand(value, None)? };
                    let joined = if old.is_empty() { add } else { format!("{old} {add}") };
                    self.vars.set(&name, joined, recursive, origin);
                }
            },
            _ => return Err(Stop::Refuse(format!("the {op} assignment"))),
        }
        Ok(name)
    }

    /// The rule being read is complete: its recipe is known
    fn close(&mut self) -> Result<(), Stop> {
        let Some(open) = self.open.take() else { return Ok(()) };
        let mut rule = open.rule;
        if !open.lines.is_empty() || open.empty {
            rule.recipe = Some(Arc::new(Recipe { lines: open.lines, file: self.file.clone(), line: open.line }));
        }
        for target in &open.targets {
            self.record(target, rule.clone(), open.double)?;
        }
        Ok(())
    }

    fn record(&mut self, target: &str, rule: Rule, double: bool) -> Result<(), Stop> {
        match target {
            ".PHONY" => {
                for p in &rule.prereqs {
                    self.entry(p).phony = true;
                }
                return Ok(());
            }
            ".SUFFIXES" => {
                if rule.prereqs.is_empty() {
                    self.db.suffixes.clear();
                } else {
                    self.db.suffixes.extend(rule.prereqs.iter().cloned());
                }
                return Ok(());
            }
            ".NOTPARALLEL" => {
                // with prerequisites too: GNU make 4.4 runs only those targets'
                // prerequisites one at a time, older ones everything, and one at a time
                // makes the same files either way (MakeMaker's own Makefile has it)
                self.db.not_parallel = true;
                return Ok(());
            }
            ".SILENT" => {
                self.db.silent_all |= rule.prereqs.is_empty();
                self.db.silent.extend(rule.prereqs.iter().cloned());
                return Ok(());
            }
            ".IGNORE" => {
                self.db.ignore_all |= rule.prereqs.is_empty();
                self.db.ignore.extend(rule.prereqs.iter().cloned());
                return Ok(());
            }
            ".DELETE_ON_ERROR" => {
                self.db.delete_on_error = true;
                return Ok(());
            }
            ".EXPORT_ALL_VARIABLES" => {
                self.db.export_all = true;
                return Ok(());
            }
            // they only say what to keep when make is interrupted
            ".PRECIOUS" => return Ok(()),
            ".DEFAULT" | ".INTERMEDIATE" | ".SECONDARY" | ".SECONDEXPANSION" | ".ONESHELL" | ".POSIX" | ".LOW_RESOLUTION_TIME" | ".WAIT" | ".SHELLFLAGS" | ".RECIPEPREFIX" => {
                return Err(Stop::Refuse(format!("the special target {target}")));
            }
            _ => {}
        }
        for p in rule.prereqs.iter().chain(&rule.order_only) {
            self.entry(p);
        }
        if self.db.default_goal.is_none() && (!target.starts_with('.') || target.contains('/')) {
            self.db.default_goal = Some(target.to_string());
        }
        let f = self.entry(target);
        if f.is_target && f.double_colon != double {
            return Err(Stop::Fatal(format!("target file '{target}' has both : and :: entries")));
        }
        f.is_target = true;
        f.double_colon = double;
        if double || f.rules.is_empty() {
            f.rules.push(rule);
            return Ok(());
        }
        let mut warnings = vec![];
        let old = &mut f.rules[0];
        if rule.recipe.is_some() {
            // the rule with the recipe: its prerequisites go first (`$<` is its first), and
            // its recipe replaces an earlier one, as make does with a warning
            if let (Some(was), Some(now)) = (&old.recipe, &rule.recipe) {
                warnings.push(format!("{}:{}: warning: overriding recipe for target '{target}'", now.file, now.line));
                warnings.push(format!("{}:{}: warning: ignoring old recipe for target '{target}'", was.file, was.line));
            }
            let mut prereqs = rule.prereqs;
            prereqs.append(&mut old.prereqs);
            old.prereqs = prereqs;
            old.recipe = rule.recipe;
        } else {
            old.prereqs.extend(rule.prereqs);
        }
        old.order_only.extend(rule.order_only);
        self.db.warnings.extend(warnings);
        Ok(())
    }

    fn entry(&mut self, name: &str) -> &mut File {
        if !self.db.files.contains_key(name) {
            self.db.order.push(name.to_string());
        }
        self.db.files.entry(name.to_string()).or_default()
    }

    /// `inline`: the recipe after the line's `;`, when the caller has taken it off
    fn rule(&mut self, line: &str, n: usize, inline: Option<String>) -> Result<(), Stop> {
        let expanded;
        let (line, raw) = match top_level(line, b':') {
            Some(_) => (line, true),
            None => {
                expanded = self.vars.expand(line, None)?;
                if expanded.trim().is_empty() {
                    return Ok(());
                }
                (expanded.as_str(), false)
            }
        };
        let colon = if raw { top_level(line, b':') } else { line.find(':') };
        // an error to GNU make too, or something of its own this make doesn't know
        let Some(colon) = colon else { return Err(Stop::Refuse("a line that is neither a rule nor an assignment".into())) };
        let targets = if raw { self.vars.expand(&line[..colon], None)? } else { line[..colon].to_string() };
        if targets.trim_end().ends_with('&') {
            return Err(Stop::Refuse("grouped targets (&:)".into()));
        }
        let mut rest = &line[colon + 1..];
        let double = rest.starts_with(':');
        if double {
            rest = &rest[1..];
        }
        let semi = if inline.is_some() {
            None
        } else if raw {
            top_level(rest, b';')
        } else {
            rest.find(';')
        };
        if semi.is_some_and(|i| rest[..i].ends_with('\\')) || (inline.is_some() && line.ends_with('\\')) {
            return Err(Stop::Refuse("a backslash before the ; of a rule".into()));
        }
        let (deps, inline) = match semi {
            Some(i) => (&rest[..i], Some(rest[i + 1..].trim_start_matches([' ', '\t']).to_string())),
            None => (rest, inline),
        };
        if assignment(deps).is_some() {
            return Err(Stop::Refuse("a target-specific variable".into()));
        }
        if inline.is_some() && self.comment_cut {
            // the # may be the recipe's own
            return Err(Stop::Refuse("a # after a recipe on the rule's line".into()));
        }
        if top_level(deps, b':').is_some() {
            return Err(Stop::Refuse("a static pattern rule".into()));
        }
        let deps = if raw { self.vars.expand(deps, None)? } else { deps.to_string() };
        if deps.contains(':') {
            return Err(Stop::Refuse("a colon among the prerequisites".into()));
        }
        let mut rule = Rule::default();
        let mut order_only = false;
        for w in words(&deps) {
            if w == "|" {
                order_only = true;
            } else if w == ".WAIT" {
                return Err(Stop::Refuse("the .WAIT prerequisite".into()));
            } else if has_glob(w) {
                return Err(Stop::Refuse("a wildcard among the prerequisites".into()));
            } else if w.contains('%') {
                return Err(Stop::Refuse("a pattern rule".into()));
            } else if order_only {
                rule.order_only.push(clean(w));
            } else {
                rule.prereqs.push(clean(w));
            }
        }
        let targets: Vec<String> = words(&targets).map(clean).collect();
        if targets.is_empty() {
            return Err(Stop::Fatal("missing target".into()));
        }
        for t in &targets {
            if t.contains('%') {
                return Err(Stop::Refuse("a pattern rule".into()));
            }
            if has_glob(t) {
                return Err(Stop::Refuse("a wildcard in a target".into()));
            }
            if t.contains('(') {
                return Err(Stop::Refuse("an archive member target".into()));
            }
        }
        self.open = Some(Open { targets, rule, double, empty: inline.is_some(), lines: inline.filter(|s| !s.is_empty()).map(|s| vec![s]).unwrap_or_default(), line: n });
        Ok(())
    }
}

fn top_level_comma(s: &str) -> Option<usize> {
    top_level(s, b',')
}

/// A target or prerequisite name as make keeps it: without leading `./`
fn clean(w: &str) -> String {
    let mut w = w;
    while let Some(r) = w.strip_prefix("./") {
        w = r.trim_start_matches('/');
    }
    w.to_string()
}

impl Db {
    pub fn new() -> Db {
        Db { suffixes: SUFFIXES.split(' ').map(String::from).collect(), ..Default::default() }
    }

    /// The Makefiles are read: turn the suffix rules into implicit rules, in the order GNU
    /// make tries them (by source suffix, as `.SUFFIXES` lists them)
    pub fn finish(&mut self) {
        let builtin: Vec<&str> = BUILTIN_RULES.split(' ').collect();
        let recipe_of = |db: &Db, name: &str| -> Option<Option<Arc<Recipe>>> {
            match db.files.get(name) {
                // prerequisites on a suffix rule are ignored (GNU make 4.3 and later warn)
                Some(f) if f.is_target && !f.double_colon && f.rules[0].recipe.is_some() => Some(f.rules[0].recipe.clone()),
                // a suffix rule the Makefile gives no recipe isn't one; nor does it cancel
                // the built-in one
                _ => builtin.contains(&name).then_some(None),
            }
        };
        let mut implicit = vec![];
        for (i, source) in self.suffixes.iter().enumerate() {
            if self.suffixes[..i].contains(source) {
                continue;
            }
            if let Some(recipe) = recipe_of(self, source) {
                implicit.push(Implicit { target: String::new(), source: source.clone(), recipe });
            }
            for (j, target) in self.suffixes.iter().enumerate() {
                if target == source || self.suffixes[..j].contains(target) {
                    continue;
                }
                if let Some(recipe) = recipe_of(self, &format!("{source}{target}")) {
                    implicit.push(Implicit { target: target.clone(), source: source.clone(), recipe });
                }
            }
        }
        self.implicit = implicit;
    }
}

/// Refuse, before anything runs, a Makefile whose recipes or variables use a function this
/// make doesn't have
pub fn precheck(db: &Db, vars: &Vars) -> Result<(), Stop> {
    if let Some(f) = db.absent_includes.iter().find(|f| db.files.get(f.as_str()).is_some_and(|t| t.is_target)) {
        return Err(Stop::Refuse(format!("include of {f}, which a rule makes")));
    }
    const NO: &[&str] = &["foreach", "call", "eval", "file", "guile", "let", "intcmp", "warning", "info"];
    let check = |text: &str, at: &dyn Fn() -> String| -> Result<(), Stop> {
        let mut rest = text;
        while let Some(i) = rest.find('$') {
            rest = &rest[i + 1..];
            let Some(body) = rest.strip_prefix('(').or_else(|| rest.strip_prefix('{')) else { continue };
            let word = body.split([' ', '\t', ')', '}', ',', '$', ':']).next().unwrap_or("");
            if NO.contains(&word) && body[word.len()..].starts_with([' ', '\t']) {
                return Err(Stop::Refuse(format!("{}: the $({word} ...) function", at())));
            }
            if super::gnu_only_variable(word) && vars.raw(word).is_none() && body[word.len()..].starts_with([')', '}', ':']) {
                return Err(Stop::Refuse(format!("{}: GNU make's own variable $({word})", at())));
            }
        }
        Ok(())
    };
    for (name, v) in &vars.map {
        if v.origin >= Origin::File {
            check(&v.value, &|| format!("the variable {name}"))?;
        }
    }
    for f in db.files.values() {
        for r in &f.rules {
            if let Some(recipe) = &r.recipe {
                for line in &recipe.lines {
                    check(line, &|| format!("{}:{}", recipe.file, recipe.line))?;
                }
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn parse(text: &str) -> Result<(Db, Vars), Stop> {
        let dir = std::env::temp_dir().join(format!("caravan-make-read-{}-{:?}", std::process::id(), std::thread::current().id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("Makefile"), text).unwrap();
        let mut db = Db::new();
        let mut vars = Vars::new(PathBuf::from(&dir));
        let r = read(&mut db, &mut vars, &dir, "Makefile");
        db.finish();
        let _ = std::fs::remove_dir_all(&dir);
        r.map(|_| (db, vars))
    }

    #[test]
    fn variables_and_continuations() {
        let (_, v) = parse("A = one \\\n\ttwo   # comment\nB := $(A)!\nA += three\nC ?= c\nC ?= d\nD = a\\#b\n").unwrap();
        assert_eq!(v.raw("A"), Some("one two    three"));
        assert_eq!(v.raw("B"), Some("one two   !"));
        assert_eq!(v.raw("C"), Some("c"));
        assert_eq!(v.raw("D"), Some("a#b"));
    }

    #[test]
    fn rules_merge_and_double_colon() {
        let (db, _) = parse("all :: a\n\t@echo 1\nall :: b\n\t@echo 2\nx: p\nx: q\n\tcmd \\\n\tmore\nx: r\n.PHONY: all\n").unwrap();
        assert_eq!(db.default_goal.as_deref(), Some("all"));
        let all = &db.files["all"];
        assert!(all.double_colon && all.phony && all.rules.len() == 2);
        let x = &db.files["x"];
        assert_eq!(x.rules[0].prereqs, ["q", "p", "r"]);
        assert_eq!(x.rules[0].recipe.as_ref().unwrap().lines, ["cmd \\\nmore"]);
        assert!(!db.files["p"].is_target);
    }

    #[test]
    fn conditionals_and_define() {
        let (db, v) = parse("X = 1\nifeq ($(X),1)\nY = yes\nelse\nY = no\nendif\nifdef NOPE\nZ = 1\nelse ifneq \"a\" \"b\"\nZ = 2\nendif\ndefine TWO\nline1\nline2\nendef\nt:\nifeq ($(X),2)\n\tskipped\nendif\n\tkept\n").unwrap();
        assert_eq!(v.raw("Y"), Some("yes"));
        assert_eq!(v.raw("Z"), Some("2"));
        assert_eq!(v.raw("TWO"), Some("line1\nline2"));
        assert_eq!(db.files["t"].rules[0].recipe.as_ref().unwrap().lines, ["kept"]);
    }

    #[test]
    fn suffix_rules_in_gnu_order() {
        let (db, _) = parse(".SUFFIXES: .xs .c .o\n.xs.c:\n\txsubpp\n.c.o:\n\tcc\n.xs.o:\n\tboth\n").unwrap();
        let mine: Vec<(String, String)> = db.implicit.iter().filter(|i| i.recipe.is_some()).map(|i| (i.source.clone(), i.target.clone())).collect();
        // `.c` is in the default list before `.xs` was added
        assert_eq!(mine, [(".c".to_string(), ".o".to_string()), (".xs".into(), ".o".into()), (".xs".into(), ".c".into())]);
        assert!(db.implicit.iter().any(|i| i.recipe.is_none() && i.source == ".sh" && i.target.is_empty()));
    }

    #[test]
    fn backslashes_before_a_newline() {
        // 2n+1 backslashes continue the line and leave n; 2n don't, and stay
        let (_, v) = parse("A = a\\\\\\\n  b\nB = a\\\\\\\\\\\nb\nC = a\\\\\nD = he  \\\n\\\n\\\n   llo\n").unwrap();
        assert_eq!(v.raw("A"), Some("a\\ b"));
        assert_eq!(v.raw("B"), Some("a\\\\ b"));
        assert_eq!(v.raw("C"), Some("a\\\\"));
        assert_eq!(v.raw("D"), Some("he llo"));
    }

    #[test]
    fn define_lines() {
        // continuations are joined in a define too; a line with a tab doesn't end it
        let (_, v) = parse("define D\necho a \\\n   b\n\techo c \\\n\t\td\n\tendef\n  define X\n  endef\necho e\nendef\n").unwrap();
        assert_eq!(v.raw("D"), Some("echo a b\n\techo c d\n\tendef\n  define X\n  endef\necho e"));
        for text in ["define A =\nx\nendef\n", "define A :=\nx\nendef\n", "define A B\nx\nendef\n", "N =\ndefine $(N) =\nx\nendef\n"] {
            assert!(matches!(parse(text), Err(Stop::Refuse(_))), "{text}");
        }
        assert!(matches!(parse("N =\ndefine $(N)\nx\nendef\n"), Err(Stop::Fatal(_))));
    }

    #[test]
    fn recipe_on_a_continued_rule_line() {
        // after the `;` the backslash-newlines stay, as in a recipe line, less one tab
        let (db, _) = parse("a: b \\\n  c ; echo fa\\\n\t\tst \\\n  x\nd:;@echo 'q\\\nr'\ne: f \\\n g ; echo h\n").unwrap();
        let a = &db.files["a"].rules[0];
        assert_eq!(a.prereqs, ["b", "c"]);
        assert_eq!(a.recipe.as_ref().unwrap().lines, ["echo fa\\\n\tst \\\n  x"]);
        assert_eq!(db.files["d"].rules[0].recipe.as_ref().unwrap().lines, ["@echo 'q\\\nr'"]);
        let e = &db.files["e"].rules[0];
        assert_eq!((e.prereqs.join(" "), &e.recipe.as_ref().unwrap().lines), ("f g".to_string(), &vec!["echo h".to_string()]));
        assert!(matches!(parse("a: b\\; echo \\\n x\n"), Err(Stop::Refuse(_))));
        assert!(matches!(parse("a: b\\; echo\n"), Err(Stop::Refuse(_))));
    }

    #[test]
    fn suffix_rule_with_prerequisites() {
        let (db, _) = parse(".SUFFIXES:\n.SUFFIXES: .biz .baz\n.baz.biz: foo.bar ; @echo $@\n").unwrap();
        assert!(db.implicit.iter().any(|i| i.source == ".baz" && i.target == ".biz" && i.recipe.is_some()));
    }

    #[test]
    fn hash_in_a_reference() {
        assert!(hash_in_reference("FOO := $(subst a,#,b)"));
        assert!(hash_in_reference("FOO := $(subst a,\\#,b) # c"));
        assert!(hash_in_reference("FOO := ${X # c"));
        assert!(!hash_in_reference("FOO := $(X) # $(a#b)"));
        assert!(!hash_in_reference("FOO := $$(X \\# b"));
        assert!(matches!(parse("X := $(subst a,#,b)\n"), Err(Stop::Refuse(_))));
        assert!(parse("ifdef NOPE\nX := $(subst a,#,b)\nendif\nall:\n\techo $(subst a,#,b)\n").is_ok());
    }

    #[test]
    fn refusals_where_gnu_makes_differ() {
        for text in [
            "unexport A=1\n",
            "override != echo\n",
            "MAKEOVERRIDES += A=1\n",
            "MFLAGS = -k\n",
            "MAKE := $(MAKE) -s\n",
            "MAKE += -k\n",
            "a: b .WAIT c\n",
            "A = a\rb\n",
            "a:\n\techo \u{c}\n",
            "include x*/\n",
        ] {
            assert!(matches!(parse(text), Err(Stop::Refuse(_))), "{text:?}");
        }
        assert!(parse("A = b\r\n.NOTPARALLEL:\r\nexport B=1\r\nMAKE = make\r\nall:\r\n\ttrue\r").is_ok());
    }

    #[test]
    fn refusals() {
        for text in ["%.o: %.c\n\tcc\n", "a: CFLAGS = x\n", "vpath %.c src\n", "a: *.c\n", ".if defined(X)\n.endif\n", "A != echo\n", "$(eval X = 1)\n", "include nope.mk\n", ".POSIX:\n"] {
            assert!(matches!(parse(text), Err(Stop::Refuse(_))), "{text}");
        }
        assert!(matches!(parse("a: b\na:: c\n"), Err(Stop::Fatal(_))));
        assert!(matches!(parse("what is this\n"), Err(Stop::Refuse(_))));
        assert!(parse("export-key:\n\ttrue\nexport FOO = 1\n-include nope.mk\n").is_ok());
    }
}
