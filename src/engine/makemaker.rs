//! Two things caravan does for a Makefile ExtUtils::MakeMaker wrote, so `make` starts fewer
//! processes. A MakeMaker `make` runs about 35 tiny ones per dist besides the real work:
//! `true` for each `$(NOECHO) $(NOOP)` recipe, and mkdir, chmod and touch for each of the
//! eight `DIR/.exists :: Makefile.PL` rules. With a machine's worth of makes running they
//! cost more than the work itself.
//!
//!   - `mm-dirs`: caravan makes the blib directories and their `.exists` files as those rules
//!     do (mkdir -p, chmod PERM_DIR, touch), so make finds them up to date;
//!   - `mm-noop`: `NOOP=` on make's command line, so a `$(NOECHO) $(NOOP)` recipe is empty
//!     and make runs nothing for it.
//!
//! Both read the Makefile as text and apply only when it says exactly what MakeMaker
//! writes: anything this reader doesn't know (a directive, a variable set twice, a rule for
//! `.exists` of another shape, `$(NOOP)` inside a larger command) leaves the Makefile to
//! make as it is. The result is the same blib tree, file for file and mode for mode.

use std::collections::{HashMap, HashSet};
use std::path::{Component, Path};

/// A Makefile's logical lines (a line ending in a backslash goes on in the next) and its
/// plain `NAME = value` variables
struct Makefile<'a> {
    lines: Vec<&'a str>,
    /// a name's value when it's set once, with `=`; None when it's set any other way
    vars: HashMap<&'a str, Option<&'a str>>,
}

/// What a logical line is
#[derive(PartialEq)]
enum Line<'a> {
    Blank,
    Comment,
    Recipe,
    /// name, operator (`=`, `:=`, `?=`, `+=`, `!=`), value
    Assign(&'a str, &'a str, &'a str),
    /// the targets, before the first colon
    Rule(&'a str),
}

fn is_name(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

/// None for a line this reader doesn't know: a directive (`include`, `ifeq`, `define`,
/// `export`, ...), a target-specific variable, a computed variable name
fn classify(line: &str) -> Option<Line<'_>> {
    if line.starts_with('\t') {
        return Some(Line::Recipe);
    }
    let t = line.trim();
    if t.is_empty() {
        return Some(Line::Blank);
    }
    if t.starts_with('#') {
        return Some(Line::Comment);
    }
    let colon = line.find(':');
    if let Some(eq) = line.find('=') {
        let lhs = &line[..eq];
        let op_at = lhs.trim_end_matches([':', '?', '+', '!']).len();
        let name = lhs[..op_at].trim();
        if is_name(name) {
            return Some(Line::Assign(name, &line[op_at..=eq], &line[eq + 1..]));
        }
        if colon.is_none_or(|c| c > eq) {
            return None;
        }
    }
    let colon = colon?;
    // a rule: no `=` after the colon either (a target-specific variable), and its first
    // word isn't a directive
    if line[colon..].contains('=') {
        return None;
    }
    Some(Line::Rule(&line[..colon]))
}

impl<'a> Makefile<'a> {
    fn parse(text: &'a str) -> Option<Self> {
        let mut lines = vec![];
        let mut rest = text;
        while !rest.is_empty() {
            // the end of the logical line: the first newline not after an odd run of backslashes
            let mut end = 0;
            loop {
                let nl = rest[end..].find('\n').map(|i| end + i);
                let stop = nl.unwrap_or(rest.len());
                let slashes = rest[..stop].bytes().rev().take_while(|b| *b == b'\\').count();
                end = stop;
                if nl.is_none() || slashes % 2 == 0 {
                    break;
                }
                end += 1;
            }
            lines.push(&rest[..end]);
            rest = rest[end..].strip_prefix('\n').unwrap_or("");
        }
        let mut vars: HashMap<&str, Option<&str>> = HashMap::new();
        for line in &lines {
            match classify(line)? {
                Line::Assign(name, op, value) => {
                    // make drops the white space before a value and keeps what follows it
                    let plain = (op == "=").then(|| value.trim_start_matches([' ', '\t']));
                    vars.entry(name).and_modify(|v| *v = None).or_insert(plain);
                }
                Line::Rule(targets) => {
                    // a directive make reads as one (`include x:y`), whatever follows
                    let first = targets.split_whitespace().next().unwrap_or("");
                    if matches!(first.trim_start_matches(['-', '.']), "include" | "sinclude" | "ifeq" | "ifneq" | "ifdef" | "ifndef" | "else" | "endif" | "define" | "endef" | "override" | "export" | "unexport" | "vpath" | "undefine" | "private" | "if" | "for" | "endfor" | "undef" | "error" | "warning" | "info")
                    {
                        return None;
                    }
                }
                Line::Blank | Line::Comment | Line::Recipe => {}
            }
        }
        // a line that's neither (a bare word, a directive without a colon) was refused by
        // classify: every non-recipe line is a comment, an assignment or a rule
        Some(Makefile { lines, vars })
    }

    fn var(&self, name: &str) -> Option<&'a str> {
        self.vars.get(name).copied().flatten()
    }

    fn is(&self, name: &str, want: &str) -> bool {
        self.var(name) == Some(want)
    }

    /// `s` with its `$(NAME)` references replaced, when every one is a variable set once
    /// with `=`; None for any other `$`
    fn expand(&self, s: &str, depth: usize) -> Option<String> {
        let mut out = String::new();
        let mut rest = s;
        while let Some(i) = rest.find('$') {
            out.push_str(&rest[..i]);
            let after = rest[i + 1..].strip_prefix('(')?;
            let end = after.find(')')?;
            let name = &after[..end];
            if depth == 0 || !is_name(name) {
                return None;
            }
            out.push_str(&self.expand(self.var(name)?, depth - 1)?);
            rest = &after[end + 1..];
        }
        out.push_str(rest);
        Some(out)
    }
}

/// A relative path of plain components, as its parts; None for any other
fn plain_rel(path: &str) -> Option<Vec<&str>> {
    let ok = !path.is_empty()
        && path.bytes().all(|b| b.is_ascii_alphanumeric() || b"/_-.".contains(&b))
        && Path::new(path).components().all(|c| matches!(c, Component::Normal(_)));
    ok.then(|| path.split('/').filter(|p| !p.is_empty()).collect())
}

/// The directories `mm-dirs` makes, relative to the dist, and their mode (PERM_DIR): those
/// of the Makefile's `DIR$(DFSEP).exists :: Makefile.PL` rules. None unless every mention
/// of `.exists` in the Makefile is one of those rules, exactly as MakeMaker writes it, or a
/// prerequisite of another rule; and no rule's target is one of the directories or a
/// directory above one (its recipe would run or not by whether caravan made it).
pub(super) fn blib_dirs(makefile: &str) -> Option<(u32, Vec<String>)> {
    let mf = Makefile::parse(makefile)?;
    if !(mf.is("CHMOD", "chmod") && mf.is("TOUCH", "touch") && mf.is("DFSEP", "$(DIRFILESEP)") && mf.is("DIRFILESEP", "/") && mf.is("NOECHO", "@")) {
        return None;
    }
    let perm = mf.var("PERM_DIR")?;
    let mode = u32::from_str_radix(perm, 8).ok().filter(|m| perm.len() <= 4 && *m <= 0o7777)?;
    let lines = &mf.lines;
    let mut dirs: Vec<String> = vec![];
    let mut own: HashSet<usize> = HashSet::new();
    for (i, line) in lines.iter().enumerate() {
        let Some(d) = line.strip_suffix("$(DFSEP).exists :: Makefile.PL") else { continue };
        let at = |n: usize| lines.get(i + n).copied();
        if at(1) != Some(format!("\t$(NOECHO) $(MKPATH) {d}").as_str())
            || at(2) != Some(format!("\t$(NOECHO) $(CHMOD) $(PERM_DIR) {d}").as_str())
            || at(3) != Some(format!("\t$(NOECHO) $(TOUCH) {d}$(DFSEP).exists").as_str())
            || at(4).is_some_and(|l| l.starts_with('\t'))
        {
            return None;
        }
        let rel = mf.expand(d, 8)?;
        plain_rel(&rel)?;
        if dirs.contains(&rel) {
            return None;
        }
        dirs.push(rel);
        own.extend([i, i + 3]);
    }
    if dirs.is_empty() {
        return None;
    }
    let made: Vec<Vec<&str>> = dirs.iter().filter_map(|d| plain_rel(d)).collect();
    for (i, line) in lines.iter().enumerate() {
        let kind = classify(line)?;
        if own.contains(&i) || kind == Line::Comment {
            continue;
        }
        let Line::Rule(targets) = kind else {
            // a recipe or a variable that names an .exists file: not MakeMaker's
            if line.contains(".exists") {
                return None;
            }
            continue;
        };
        if targets.contains(".exists") {
            return None;
        }
        for target in targets.split_whitespace() {
            let target = mf.expand(target, 8)?;
            let parts: Vec<&str> = target.split('/').filter(|p| !p.is_empty() && *p != ".").collect();
            if !parts.is_empty() && made.iter().any(|d| d.starts_with(&parts)) {
                return None;
            }
        }
    }
    Some((mode, dirs))
}

/// Make `dirs` under `dir` as MakeMaker's rules do: `mkdir -p`, `chmod MODE`, then
/// `touch DIR/.exists`. One that has its `.exists`, or that can't be made, is left to make.
pub(super) fn make_blib_dirs(dir: &Path, mode: u32, dirs: &[String]) {
    // the rules run when .exists is older than Makefile.PL: without one, leave it all to
    // make. And where chmod sets no mode (Windows, whose MakeMaker writes other rules anyway)
    if !cfg!(unix) || !dir.join("Makefile.PL").is_file() {
        return;
    }
    for rel in dirs {
        let target = dir.join(rel);
        let exists = target.join(".exists");
        if exists.symlink_metadata().is_ok() {
            continue;
        }
        if std::fs::create_dir_all(&target).is_ok() && crate::platform::set_mode(&target, mode).is_ok() {
            let _ = std::fs::OpenOptions::new().append(true).create(true).open(&exists);
        }
    }
}

/// Whether `NOOP=` on make's command line only empties recipe lines: `NOOP` is `$(TRUE)`,
/// `true`, and every other mention of it is a recipe line of its own, `$(NOECHO) $(NOOP)`,
/// or a variable set to just that (PREOP, POSTOP, TO_UNIX) that in turn is only ever a
/// recipe line of its own. A Makefile that uses it any other way (`cmd || $(NOOP)`) keeps
/// its `true`.
pub(super) fn noop_is_own_line(makefile: &str) -> bool {
    const OWN: &str = "$(NOECHO) $(NOOP)";
    let Some(mf) = Makefile::parse(makefile) else { return false };
    if !(mf.is("NOOP", "$(TRUE)") && mf.is("TRUE", "true")) {
        return false;
    }
    let mut aliases: Vec<&str> = vec![];
    for line in mf.lines.iter().filter(|l| l.contains("NOOP")) {
        match classify(line) {
            Some(Line::Comment) => {}
            Some(Line::Recipe) if line.strip_prefix('\t') == Some(OWN) => {}
            Some(Line::Assign("NOOP", ..)) => {}
            Some(Line::Assign(name, ..)) if mf.is(name, OWN) => aliases.push(name),
            _ => return false,
        }
    }
    aliases.iter().all(|name| {
        let own = format!("\t$({name})");
        mf.lines.iter().filter(|l| l.contains(name)).all(|line| match classify(line) {
            Some(Line::Comment) => true,
            Some(Line::Assign(n, ..)) => n == *name,
            _ => *line == own,
        })
    })
}

/// Whether `NOOP=` is safe for what `dir`'s make may run besides its own Makefile: a macro
/// on make's command line reaches every sub-make. Each other makefile in the tree (a
/// subdirectory's, a bundled library's, an include) must be MakeMaker's with the same plain
/// NOOP, or not mention NOOP at all.
pub(super) fn sub_makefiles_keep_noop(dir: &Path) -> bool {
    fn walk(dir: &Path, top: bool, left: &mut usize) -> bool {
        let Ok(entries) = std::fs::read_dir(dir) else { return false };
        for e in entries.flatten() {
            if *left == 0 {
                return false;
            }
            *left -= 1;
            let Ok(ft) = e.file_type() else { return false };
            let path = e.path();
            if ft.is_dir() {
                if !walk(&path, false, left) {
                    return false;
                }
                continue;
            }
            let name = e.file_name().to_string_lossy().to_ascii_lowercase();
            let makefile = name.starts_with("makefile") || name.starts_with("gnumakefile") || name.starts_with("bsdmakefile") || name.ends_with(".mk") || name.ends_with(".mak");
            if !makefile || name == "makefile.pl" || (top && name == "makefile") {
                continue;
            }
            // unreadable, or not text: can't tell
            let Ok(text) = std::fs::read_to_string(&path) else { return false };
            if text.contains("NOOP") && !(is_makemaker(&text) && noop_is_own_line(&text)) {
                return false;
            }
        }
        true
    }
    walk(dir, true, &mut 20_000)
}

/// Whether a Makefile's text is one ExtUtils::MakeMaker wrote (its header says so)
pub(super) fn is_makemaker(text: &str) -> bool {
    let mut end = text.len().min(512);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text[..end].contains("generated automatically by MakeMaker")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The parts of a MakeMaker 7.70 Makefile these readers look at
    const MM: &str = "# This Makefile is for the Foo extension to perl.\n#\n# It was generated automatically by MakeMaker version\n# 7.70 (Revision: 77000) from the contents of\n# Makefile.PL. Don't edit this file, edit Makefile.PL instead.\n\nDIRFILESEP = /\nDFSEP = $(DIRFILESEP)\nNAME = Foo\nFULLEXT = Foo\nINST_ARCHLIB = blib/arch\nINST_LIB = blib/lib\nINST_MAN1DIR = blib/man1\nPERM_DIR = 755\nFIRST_MAKEFILE = Makefile\nINST_LIBDIR      = $(INST_LIB)\nINST_AUTODIR     = $(INST_LIB)/auto/$(FULLEXT)\nINST_ARCHAUTODIR = $(INST_ARCHLIB)/auto/$(FULLEXT)\nINST_STATIC      = \nTO_INST_PM = lib/Foo.pm \\\n\tlib/Foo/Bar.pm\n\nCHMOD = chmod\nNOOP = $(TRUE)\nNOECHO = @\nTOUCH = touch\nMKPATH = $(ABSPERLRUN) -MExtUtils::Command -e 'mkpath' --\nTRUE = true\n\nPREOP = $(NOECHO) $(NOOP)\nPOSTOP = $(NOECHO) $(NOOP)\nTO_UNIX = $(NOECHO) $(NOOP)\n\n.PHONY: all config blibdirs\n\nall :: pure_all manifypods\n\t$(NOECHO) $(NOOP)\n\nconfig :: $(FIRST_MAKEFILE) blibdirs\n\t$(NOECHO) $(NOOP)\n\nblibdirs : $(INST_LIBDIR)$(DFSEP).exists $(INST_ARCHLIB)$(DFSEP).exists $(INST_AUTODIR)$(DFSEP).exists $(INST_ARCHAUTODIR)$(DFSEP).exists $(INST_MAN1DIR)$(DFSEP).exists\n\t$(NOECHO) $(NOOP)\n\n$(INST_LIBDIR)$(DFSEP).exists :: Makefile.PL\n\t$(NOECHO) $(MKPATH) $(INST_LIBDIR)\n\t$(NOECHO) $(CHMOD) $(PERM_DIR) $(INST_LIBDIR)\n\t$(NOECHO) $(TOUCH) $(INST_LIBDIR)$(DFSEP).exists\n\n$(INST_ARCHLIB)$(DFSEP).exists :: Makefile.PL\n\t$(NOECHO) $(MKPATH) $(INST_ARCHLIB)\n\t$(NOECHO) $(CHMOD) $(PERM_DIR) $(INST_ARCHLIB)\n\t$(NOECHO) $(TOUCH) $(INST_ARCHLIB)$(DFSEP).exists\n\n$(INST_AUTODIR)$(DFSEP).exists :: Makefile.PL\n\t$(NOECHO) $(MKPATH) $(INST_AUTODIR)\n\t$(NOECHO) $(CHMOD) $(PERM_DIR) $(INST_AUTODIR)\n\t$(NOECHO) $(TOUCH) $(INST_AUTODIR)$(DFSEP).exists\n\n$(INST_ARCHAUTODIR)$(DFSEP).exists :: Makefile.PL\n\t$(NOECHO) $(MKPATH) $(INST_ARCHAUTODIR)\n\t$(NOECHO) $(CHMOD) $(PERM_DIR) $(INST_ARCHAUTODIR)\n\t$(NOECHO) $(TOUCH) $(INST_ARCHAUTODIR)$(DFSEP).exists\n\n$(INST_MAN1DIR)$(DFSEP).exists :: Makefile.PL\n\t$(NOECHO) $(MKPATH) $(INST_MAN1DIR)\n\t$(NOECHO) $(CHMOD) $(PERM_DIR) $(INST_MAN1DIR)\n\t$(NOECHO) $(TOUCH) $(INST_MAN1DIR)$(DFSEP).exists\n\npm_to_blib : $(FIRST_MAKEFILE) $(TO_INST_PM)\n\t$(NOECHO) $(TOUCH) pm_to_blib\n\ndistdir :\n\t$(PREOP)\n\t$(TO_UNIX)\n\t$(POSTOP)\n";

    fn scratch(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("caravan-makemaker-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn dirs(text: &str) -> Option<Vec<String>> {
        blib_dirs(text).map(|(_, d)| d)
    }

    #[test]
    fn makemakers_own_makefile_gets_both() {
        assert!(is_makemaker(MM));
        let (mode, dirs) = blib_dirs(MM).unwrap();
        assert_eq!(mode, 0o755);
        assert_eq!(dirs, ["blib/lib", "blib/arch", "blib/lib/auto/Foo", "blib/arch/auto/Foo", "blib/man1"]);
        assert!(noop_is_own_line(MM));
        // PERM_DIR is the Makefile's
        assert_eq!(blib_dirs(&MM.replace("PERM_DIR = 755", "PERM_DIR = 700")).unwrap().0, 0o700);
    }

    #[test]
    fn a_blib_rule_that_differs_keeps_make() {
        let touch = "\t$(NOECHO) $(TOUCH) $(INST_LIBDIR)$(DFSEP).exists\n";
        let header = "$(INST_LIBDIR)$(DFSEP).exists :: Makefile.PL\n";
        let cases: Vec<(&str, String)> = vec![
            ("an extra recipe line", MM.replace(touch, &format!("{touch}\t$(NOECHO) echo made\n"))),
            ("a recipe line less", MM.replace("\t$(NOECHO) $(CHMOD) $(PERM_DIR) $(INST_LIBDIR)\n", "")),
            ("another mode", MM.replace("$(CHMOD) $(PERM_DIR) $(INST_LIBDIR)", "$(CHMOD) 700 $(INST_LIBDIR)")),
            ("another prerequisite", MM.replace(header, "$(INST_LIBDIR)$(DFSEP).exists :: Makefile.PL extra\n")),
            ("a single colon", MM.replace(header, "$(INST_LIBDIR)$(DFSEP).exists : Makefile.PL\n")),
            ("a recipe that goes on", MM.replace(touch, "\t$(NOECHO) $(TOUCH) $(INST_LIBDIR)$(DFSEP).exists \\\n\t\t&& echo made\n")),
            ("a second rule for the file", format!("{MM}\nblib/lib/.exists :: extra\n\techo more\n")),
            ("a second rule, spelled as the first", format!("{MM}\n$(INST_LIBDIR)$(DFSEP).exists :: extra\n\techo more\n")),
            ("a custom .exists rule", format!("{MM}\nblib/extra/.exists :\n\tmkdir -p blib/extra && touch $@\n")),
            ("a recipe that reads .exists", format!("{MM}\nextra :\n\ttest -f blib/lib/.exists && echo there\n")),
            ("a variable naming .exists", format!("{MM}\nMARK = blib/lib/.exists\n")),
            ("a rule for a blib directory", format!("{MM}\nblib/lib :\n\tmkdir -p blib/lib && cp x blib/lib\n")),
            ("a rule for a directory above", format!("{MM}\nblib :\n\tmkdir blib\n")),
            ("a rule for a directory above, by variable", format!("{MM}\n$(INST_ARCHLIB)/auto :\n\tmkdir -p $@\n")),
            ("a target that doesn't expand", format!("{MM}\n$(shell echo blib) :\n\tmkdir blib\n")),
            ("CHMOD that isn't chmod", MM.replace("CHMOD = chmod", "CHMOD = $(PERLRUN) -MExtUtils::Command -e chmod --")),
            ("TOUCH that isn't touch", MM.replace("TOUCH = touch", "TOUCH = $(PERLRUN) -MExtUtils::Command -e touch --")),
            ("a directory set twice", format!("{MM}\nINST_LIB = elsewhere\n")),
            ("a directory set with :=", MM.replace("INST_LIB = blib/lib", "INST_LIB := blib/lib")),
            ("a directory appended to", format!("{MM}\nINST_LIB += x\n")),
            ("a directory outside the dist", MM.replace("INST_LIB = blib/lib", "INST_LIB = ../blib/lib")),
            ("an absolute directory", MM.replace("INST_LIB = blib/lib", "INST_LIB = /tmp/blib/lib")),
            ("a directory with a space", MM.replace("INST_LIB = blib/lib", "INST_LIB = blib/my lib")),
            ("a directory from a function", MM.replace("INST_LIB = blib/lib", "INST_LIB = $(shell echo blib/lib)")),
            ("a mode that isn't octal", MM.replace("PERM_DIR = 755", "PERM_DIR = u+rwx")),
            ("an include", format!("{MM}\ninclude extra.mk\n")),
            ("an optional include", format!("{MM}\n-include extra.mk\n")),
            ("a conditional", format!("{MM}\nifdef EXTRA\nINST_MAN1DIR = x\nendif\n")),
            ("a target-specific variable", format!("{MM}\nblibdirs : INST_LIB = x\n")),
            ("an override", format!("{MM}\noverride INST_LIB = x\n")),
            ("another separator", MM.replace("DIRFILESEP = /", "DIRFILESEP = \\")),
        ];
        for (what, text) in cases {
            assert_ne!(text, MM, "{what}: the case changes the Makefile");
            assert_eq!(dirs(&text), None, "{what}");
        }
    }

    #[test]
    fn rules_that_depend_on_exists_keep_the_shortcut() {
        let text = format!("{MM}\nextra.stamp : $(INST_LIBDIR)$(DFSEP).exists blib/arch/.exists\n\t$(NOECHO) $(TOUCH) extra.stamp\n\nblib/lib/Foo/extra.txt : extra.stamp\n\tcp extra.txt $@\n");
        assert_eq!(dirs(&text).map(|d| d.len()), Some(5));
    }

    #[test]
    fn a_noop_inside_a_command_keeps_true() {
        let cases: Vec<(&str, String)> = vec![
            ("after ||", format!("{MM}\nextra :\n\ttest -f x || $(NOOP)\n")),
            ("in an if", format!("{MM}\nextra :\n\tif test -f x; then $(NOOP); else exit 1; fi\n")),
            ("with braces", format!("{MM}\nextra :\n\t${{NOOP}}\n")),
            ("without NOECHO", format!("{MM}\nextra :\n\t$(NOOP)\n")),
            ("with an argument", format!("{MM}\nextra :\n\t$(NOECHO) $(NOOP) x\n")),
            ("on a line that goes on", format!("{MM}\nextra :\n\t$(NOECHO) $(NOOP) \\\n\t\t&& echo x\n")),
            ("as a prerequisite", format!("{MM}\nextra : $(NOOP)\n")),
            ("in another variable's command", format!("{MM}\nEXTRA = test -f x || $(NOOP)\n")),
            ("an alias inside a command", format!("{MM}\nextra :\n\t$(PREOP) && echo x\n")),
            ("an alias of an alias", format!("{MM}\nEXTRA = $(PREOP)\n")),
            ("NOOP that isn't $(TRUE)", MM.replace("NOOP = $(TRUE)", "NOOP = $(PERLRUN) -e 1")),
            ("TRUE that isn't true", MM.replace("TRUE = true", "TRUE = /bin/sh -c true")),
            ("NOOP set twice", format!("{MM}\nNOOP = echo\n")),
            ("no NOOP", MM.replace("NOOP = $(TRUE)\n", "")),
            ("an include", format!("{MM}\ninclude extra.mk\n")),
            ("a conditional", format!("{MM}\nifdef EXTRA\nTRUE = x\nendif\n")),
        ];
        for (what, text) in cases {
            assert_ne!(text, MM, "{what}: the case changes the Makefile");
            assert!(!noop_is_own_line(&text), "{what}");
        }
        // a comment may say anything
        assert!(noop_is_own_line(&format!("{MM}\n# $(NOOP) || $(PREOP)\n")));
    }

    #[test]
    fn logical_lines_and_assignments() {
        let mf = Makefile::parse("A = 1 \\\n\tB = 2\nC   =\tx y \nD := 3\nE = 4\nE = 5\nt : p\n\tcmd = x\n").unwrap();
        assert_eq!(mf.lines.len(), 7);
        assert_eq!(mf.var("A"), Some("1 \\\n\tB = 2"));
        assert_eq!(mf.var("B"), None);
        assert_eq!(mf.var("C"), Some("x y "));
        assert_eq!(mf.var("D"), None);
        assert_eq!(mf.var("E"), None);
        assert_eq!(mf.expand("$(C)/$(E)", 8), None);
        assert_eq!(mf.expand("a/$(C)", 8).as_deref(), Some("a/x y "));
        assert_eq!(mf.expand("${C}", 8), None);
        assert_eq!(mf.expand("$@", 8), None);
        assert!(Makefile::parse("bare word\n").is_none());
    }

    #[test]
    fn sub_makefiles() {
        let t = scratch("sub");
        let d = t.as_path();
        std::fs::create_dir_all(d.join("sub/deep")).unwrap();
        std::fs::write(d.join("Makefile"), MM).unwrap();
        std::fs::write(d.join("Makefile.PL"), "# NOOP").unwrap();
        std::fs::write(d.join("README"), "NOOP").unwrap();
        assert!(sub_makefiles_keep_noop(d));
        std::fs::write(d.join("sub/Makefile"), MM).unwrap();
        assert!(sub_makefiles_keep_noop(d), "a MakeMaker sub-Makefile with a plain NOOP");
        std::fs::write(d.join("sub/deep/rules.mk"), "all:\n\tcc x.c\n").unwrap();
        assert!(sub_makefiles_keep_noop(d), "a makefile that doesn't mention NOOP");
        std::fs::write(d.join("sub/deep/GNUmakefile"), "NOOP = echo\nall:\n\t$(NOOP) hi\n").unwrap();
        assert!(!sub_makefiles_keep_noop(d), "another makefile with its own NOOP");
        std::fs::remove_file(d.join("sub/deep/GNUmakefile")).unwrap();
        std::fs::write(d.join("sub/Makefile"), format!("{MM}\nextra :\n\ttest -f x || $(NOOP)\n")).unwrap();
        assert!(!sub_makefiles_keep_noop(d), "a MakeMaker sub-Makefile that uses NOOP in a command");
        std::fs::write(d.join("sub/Makefile"), MM).unwrap();
        std::fs::write(d.join("sub/Makefile.in"), "all:\n\t@NOOP@\n").unwrap();
        assert!(!sub_makefiles_keep_noop(d), "a makefile template with NOOP");
        std::fs::remove_dir_all(d).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn makes_the_directories_as_the_rules_do() {
        use std::os::unix::fs::PermissionsExt;
        let t = scratch("dirs");
        let d = t.as_path();
        let (mode, dirs) = blib_dirs(&MM.replace("PERM_DIR = 755", "PERM_DIR = 750")).unwrap();
        // no Makefile.PL: the rules' prerequisite is missing, so it's make's to say
        make_blib_dirs(d, mode, &dirs);
        assert!(!d.join("blib").exists());
        std::fs::write(d.join("Makefile.PL"), "").unwrap();
        // one that's there already keeps its .exists and its mode
        std::fs::create_dir_all(d.join("blib/man1")).unwrap();
        std::fs::set_permissions(d.join("blib/man1"), std::fs::Permissions::from_mode(0o700)).unwrap();
        std::fs::write(d.join("blib/man1/.exists"), "kept").unwrap();
        make_blib_dirs(d, mode, &dirs);
        let perm = |p: &str| std::fs::metadata(d.join(p)).unwrap().permissions().mode() & 0o7777;
        for dir in ["blib/lib", "blib/arch", "blib/lib/auto/Foo", "blib/arch/auto/Foo"] {
            assert_eq!(perm(dir), 0o750, "{dir}");
            assert_eq!(std::fs::read(d.join(dir).join(".exists")).unwrap(), b"", "{dir}");
        }
        assert_eq!(perm("blib/man1"), 0o700);
        assert_eq!(std::fs::read(d.join("blib/man1/.exists")).unwrap(), b"kept");
        std::fs::remove_dir_all(d).unwrap();
    }
}
