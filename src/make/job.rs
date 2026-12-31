//! Running a target's recipe: each line is echoed and run as make runs it. A line that's
//! one plain command starts that command without a shell between; a line that's one of
//! MakeMaker's helper commands is done in this process (`builtin`); every other line goes
//! to the shell as written.

use super::{Host, Stop, builtin};
use std::collections::HashMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

pub struct Ctx {
    pub cwd: PathBuf,
    pub env: Vec<(OsString, OsString)>,
    /// the PATH in `env`
    pub path: String,
    pub shell: String,
    pub host: Arc<dyn Host>,
    pub dry_run: bool,
    /// the Makefile itself is being brought up to date: MakeMaker's rule for that has moved
    /// it away by the time it runs `$(MAKE)`, and no other make can take over
    pub remaking: std::sync::atomic::AtomicBool,
    pub silent: bool,
    pub ignore_errors: bool,
    /// what `$(MAKE)` expands to: a line that is `cd DIR && $(MAKE) ...` runs in this process
    pub make_value: String,
    /// the version of the MakeMaker that wrote the Makefile, as (major, minor)
    pub eumm: Option<(u32, u32)>,
    /// `make[N]` in messages
    pub level: u32,
    pub delete_on_error: bool,
    /// free job slots shared with the makes this one starts in its own process
    pub slots: Arc<super::Slots>,
    pub jobs: usize,
    /// programs found on `path`
    pub which: Mutex<HashMap<String, Option<PathBuf>>>,
    /// how many commands were done in this process, started without a shell, and given to it
    pub list_started: bool,
    pub stats: [std::sync::atomic::AtomicUsize; 3],
}

pub struct Line {
    pub text: String,
    pub silent: bool,
    pub noerror: bool,
    pub recurse: bool,
}

impl Line {
    /// Whether make counts the line as run under -n: it's a `$(MAKE)` line, or one of the
    /// lines it expanded to has a `+`
    pub fn runs_with_n(&self) -> bool {
        self.recurse || commands(&self.text).iter().any(|c| c[..c.len() - c.trim_start_matches(['@', '-', '+', ' ', '\t']).len()].contains('+'))
    }
}

pub struct Job {
    pub target: String,
    pub lines: Vec<Line>,
    pub file: Arc<str>,
    pub line: usize,
}

/// The words of a command line that the shell would only split and unquote; None when it
/// has anything else for the shell to do (a variable, a pipe, a redirection, a glob, ...)
pub fn plain_words(cmd: &str) -> Option<Vec<String>> {
    let mut words = vec![];
    let mut cur = String::new();
    let mut in_word = false;
    let mut chars = cmd.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            ' ' | '\t' | '\n' => {
                if in_word {
                    words.push(std::mem::take(&mut cur));
                    in_word = false;
                }
            }
            '\'' => {
                in_word = true;
                loop {
                    match chars.next()? {
                        '\'' => break,
                        c => cur.push(c),
                    }
                }
            }
            '"' => {
                in_word = true;
                loop {
                    match chars.next()? {
                        '"' => break,
                        '$' | '`' | '\\' => return None,
                        c => cur.push(c),
                    }
                }
            }
            '\\' => match chars.next()? {
                // a continued line
                '\n' => {}
                c => {
                    in_word = true;
                    cur.push(c);
                }
            },
            '#' | ';' | '*' | '?' | '[' | ']' | '&' | '|' | '<' | '>' | '(' | ')' | '{' | '}' | '$' | '`' | '^' | '~' | '!' => return None,
            '=' if words.is_empty() => return None,
            c => {
                in_word = true;
                cur.push(c);
            }
        }
    }
    if in_word {
        words.push(cur);
    }
    Some(words)
}

/// Names the shell runs itself: a line that starts with one is the shell's, where its
/// builtin may differ from the program of that name (`echo`)
const SHELL_WORDS: &[&str] = &[
    ".", ":", "[", "[[", "alias", "bg", "bind", "break", "builtin", "caller", "case", "cd", "command", "compgen", "complete", "continue", "declare", "dirs", "disown", "do", "done", "echo", "elif", "else", "enable", "esac", "eval", "exec", "exit", "export", "false", "fc", "fg", "fi", "for", "function", "getopts", "hash", "help", "history", "if", "in", "jobs", "kill", "let", "local", "logout", "popd", "printf", "pushd", "pwd", "read", "readonly", "return", "select", "set", "shift", "shopt", "source", "suspend", "test", "then", "time", "times", "trap", "true", "type", "typeset", "ulimit", "umask", "unalias", "unset", "until", "wait", "while",
];

/// The command names GNU make gives to the shell even on a line it could run itself
const GNU_SHELL_WORDS: &[&str] = &[".", ":", "alias", "bg", "break", "case", "cd", "command", "continue", "eval", "exec", "exit", "export", "fc", "fg", "for", "getopts", "hash", "if", "jobs", "kill", "let", "local", "login", "logout", "read", "readonly", "return", "set", "shift", "source", "switch", "test", "times", "trap", "type", "typeset", "ulimit", "umask", "unalias", "unset", "wait", "while"];

/// Whether GNU make runs this line without a shell: it has none of the characters make
/// takes as the shell's (a double quote is one), and its command isn't a shell builtin
/// make knows. Such a line runs the program on PATH (`echo` is /bin/echo, not the shell's)
fn gnu_runs_directly(cmd: &str, words: &[String]) -> bool {
    !cmd.contains(['#', ';', '"', '*', '?', '[', ']', '&', '|', '<', '>', '(', ')', '{', '}', '$', '`', '^', '~', '!']) && !GNU_SHELL_WORDS.contains(&words[0].as_str())
}

impl Ctx {
    pub fn say(&self, s: &str) {
        self.host.write(false, s.as_bytes());
    }

    pub fn complain(&self, s: &str) {
        self.host.write(true, s.as_bytes());
    }

    pub fn prog(&self) -> String {
        if self.level > 0 { format!("caravan make[{}]", self.level) } else { "caravan make".to_string() }
    }

    pub fn env_get(&self, key: &str) -> Option<String> {
        self.env.iter().rev().find(|(k, _)| k == key).map(|(_, v)| v.to_string_lossy().into_owned())
    }

    pub fn which(&self, name: &str) -> Option<PathBuf> {
        if name.contains('/') {
            let p = self.cwd.join(name);
            return is_executable(&p).then_some(p);
        }
        if let Some(found) = self.which.lock().unwrap().get(name) {
            return found.clone();
        }
        let found = self.path.split(':').map(|d| if d.is_empty() { self.cwd.join(name) } else { self.cwd.join(d).join(name) }).find(|p| is_executable(p));
        self.which.lock().unwrap().insert(name.to_string(), found.clone());
        found
    }

    /// Count a command: done here (0), started without a shell (1), given to the shell
    /// (2). CARAVAN_MAKE_STATS=2 lists the ones that were started.
    fn count(&self, i: usize, what: &str) {
        self.stats[i].fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        if i > 0 && self.list_started {
            let line: String = what.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(150).collect();
            self.complain(&format!("{}: {}: {line}\n", self.prog(), if i == 1 { "exec" } else { "sh" }));
        }
    }

    /// Start a command and wait for it: its exit status, a death by signal as the shell
    /// reports it (128 + the signal)
    pub fn spawn(&self, program: &Path, arg0: &str, args: &[String]) -> std::io::Result<i32> {
        let mut cmd = match self.host.prefix() {
            Some(prefix) => {
                let mut c = std::process::Command::new(prefix[0]);
                c.args(&prefix[1..]).arg(program);
                c
            }
            None => {
                let mut c = std::process::Command::new(program);
                #[cfg(unix)]
                std::os::unix::process::CommandExt::arg0(&mut c, arg0);
                c
            }
        };
        let _ = arg0;
        cmd.args(args).current_dir(&self.cwd).env_clear().envs(self.env.iter().map(|(k, v)| (k, v)));
        self.host.wait(&mut cmd)
    }

    fn shell(&self, script: &str) -> std::io::Result<i32> {
        self.count(2, script);
        let shell = PathBuf::from(&self.shell);
        self.spawn(&shell, &self.shell, &["-c".to_string(), script.to_string()])
    }

    /// One command line: its exit status
    fn command(&self, text: &str) -> Result<i32, Stop> {
        let io = |e: std::io::Error| Stop::Fatal(format!("{}: {}", self.shell, super::os_error(&e)));
        // an exported shell function may stand in for any command: the shell's to decide
        let plain = if self.shell == "/bin/sh" && !self.env.iter().any(|(k, _)| k.to_string_lossy().starts_with("BASH_FUNC_")) { plain_words(text) } else { None };
        if text.contains(self.make_value.as_str()) {
            if let Some(status) = self.sub_make(text)? {
                return Ok(status);
            }
            // a make started as a process doesn't share this one's jobs, and runs one at a
            // time: with -j, the system make and its job server do better with the whole
            // Makefile
            if self.jobs > 1 && !self.dry_run && !self.remaking.load(std::sync::atomic::Ordering::SeqCst) && self.which(&self.env_get("CARAVAN_SYSTEM_MAKE").filter(|m| !m.is_empty()).unwrap_or_else(|| "make".into())).is_some() {
                return Err(Stop::Refuse("a $(MAKE) line that this make can't run in its own process, with -j".into()));
            }
        }
        let Some(words) = plain.filter(|w| !w.is_empty()) else {
            return self.shell(text).map_err(io);
        };
        if let Some(status) = builtin::run(self, &words) {
            self.count(0, text);
            return Ok(status);
        }
        // without a shell where make itself starts the program, or where the shell would
        // only start it
        if (gnu_runs_directly(text, &words) || !SHELL_WORDS.contains(&words[0].as_str()))
            && let Some(program) = self.which(&words[0])
        {
            self.count(1, text);
            return self.spawn(&program, &words[0], &words[1..]).map_err(io);
        }
        self.shell(text).map_err(io)
    }

    /// `cd DIR && $(MAKE) ARGS`, MakeMaker's line for a subdirectory, or `$(MAKE) ARGS`: that make, run in
    /// this process. None when the line isn't that, or the Makefile there isn't one this
    /// make reads (the line then goes to the shell, and `$(MAKE)` decides again)
    fn sub_make(&self, text: &str) -> Result<Option<i32>, Stop> {
        let (dir, rest) = match text.strip_prefix("cd ") {
            Some(rest) => match rest.split_once(" && ") {
                Some(parts) => parts,
                None => return Ok(None),
            },
            None => (".", text),
        };
        let Some(args) = rest.strip_prefix(self.make_value.as_str()).filter(|a| a.is_empty() || a.starts_with([' ', '\t'])) else { return Ok(None) };
        // the arguments as words; a first one may be NAME=value, which isn't the shell's here
        let args = plain_words(&format!("make {args}")).map(|mut w| {
            w.remove(0);
            w
        });
        let (Some(dir), Some(args)) = (plain_words(dir).filter(|d| d.len() == 1), args) else { return Ok(None) };
        // a make started there has the directory's real path as its own (`$(CURDIR)`):
        // only a plain path below this one is known to be that
        let mut cwd = self.cwd.clone();
        if dir[0] != "." {
            for part in Path::new(&dir[0]).components() {
                match part {
                    std::path::Component::Normal(p) => cwd.push(p),
                    std::path::Component::RootDir => cwd = PathBuf::from("/"),
                    std::path::Component::CurDir => {}
                    _ => return Ok(None),
                }
                if !cwd.symlink_metadata().is_ok_and(|m| m.is_dir()) {
                    return Ok(None);
                }
            }
        }
        let req = super::Request { cwd, args, env: self.env.clone(), host: self.host.clone(), slots: (self.jobs > 1).then(|| self.slots.clone()) };
        match super::run(req) {
            super::Outcome::Done(status) => Ok(Some(status)),
            super::Outcome::Refused { started: false, .. } => Ok(None),
            super::Outcome::Refused { why, .. } => Err(Stop::Refuse(why)),
        }
    }
}

fn is_executable(p: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        p.metadata().is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
    }
    #[cfg(not(unix))]
    {
        p.is_file()
    }
}

/// An expanded recipe line as the commands it holds: one for each line that doesn't end in
/// a backslash, with its own `@`, `-` and `+`
fn commands(text: &str) -> Vec<&str> {
    let mut out = vec![];
    let mut start = 0;
    let b = text.as_bytes();
    for i in 0..b.len() {
        if b[i] == b'\n' && b[..i].iter().rev().take_while(|c| **c == b'\\').count() % 2 == 0 {
            out.push(&text[start..i]);
            start = i + 1;
        }
    }
    out.push(&text[start..]);
    out
}

/// Whether an expanded recipe line has a backslash-newline where the shell doesn't take it
/// out again: inside single quotes, in a comment, after a `<<`. GNU make gives the shell
/// the backslash-newline, and the make of macOS (a 3.81) takes it out first, so there the
/// two run different commands
pub fn continuation_kept_by_shell(text: &str) -> bool {
    commands(text).iter().any(|cmd| {
        if !cmd.contains("\\\n") {
            return false;
        }
        let b = cmd.as_bytes();
        let (mut i, mut quote) = (0, 0u8);
        while i < b.len() {
            let c = b[i];
            match quote {
                b'\'' if c == b'\\' && b.get(i + 1) == Some(&b'\n') => return true,
                b'\'' if c == b'\'' => quote = 0,
                b'\'' => {}
                b'"' if c == b'\\' => i += 1,
                b'"' if c == b'"' => quote = 0,
                b'"' => {}
                _ => match c {
                    b'\\' => i += 1,
                    b'\'' | b'"' => quote = c,
                    b'#' if i == 0 || matches!(b[i - 1], b' ' | b'\t' | b'\n' | b';' | b'&' | b'|' | b'(') => return cmd[i..].contains("\\\n"),
                    b'<' if b.get(i + 1) == Some(&b'<') => return cmd[i..].contains("\\\n"),
                    _ => {}
                },
            }
            i += 1;
        }
        false
    })
}

/// Run a target's recipe: whether it succeeded. `Stop::Refuse` when a make this one started
/// in its own process gave up part-way
pub fn run(ctx: &Ctx, job: &Job) -> Result<bool, Stop> {
    for line in &job.lines {
        // a `+` goes on to the lines after it that the same line expanded to, as in GNU make
        let mut line_recurse = line.recurse;
        for cmd in commands(&line.text) {
            let (mut silent, mut noerror, mut recurse) = (line.silent, line.noerror, line_recurse);
            let cmd = cmd.trim_start_matches(|c: char| match c {
                '@' => {
                    silent = true;
                    true
                }
                '-' => {
                    noerror = true;
                    true
                }
                '+' => {
                    recurse = true;
                    true
                }
                ' ' | '\t' => true,
                _ => false,
            });
            line_recurse = recurse;
            if cmd.is_empty() {
                continue;
            }
            if ctx.host.cancelled() {
                return Ok(false);
            }
            let run_it = !ctx.dry_run || recurse;
            if ctx.dry_run || !(silent || ctx.silent) {
                ctx.say(&format!("{cmd}\n"));
            }
            if !run_it {
                continue;
            }
            let status = ctx.command(cmd)?;
            if status == 0 {
                continue;
            }
            let at = format!("{}:{}: {}", job.file, job.line, job.target);
            if noerror || ctx.ignore_errors {
                ctx.complain(&format!("{}: [{at}] Error {status} (ignored)\n", ctx.prog()));
                continue;
            }
            ctx.complain(&format!("{}: *** [{at}] Error {status}\n", ctx.prog()));
            return Ok(false);
        }
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_command_lines() {
        let w = |s: &str| plain_words(s);
        assert_eq!(w("touch pm_to_blib").unwrap(), ["touch", "pm_to_blib"]);
        assert_eq!(w(r#""/usr/bin/perl" "-Iinc" -e 'a b' -- x"#).unwrap(), ["/usr/bin/perl", "-Iinc", "-e", "a b", "--", "x"]);
        assert_eq!(w(r#"perl -e 'pm_to_blib({@ARGV}, '\''blib/lib/auto'\'', q[], '\''755'\'')' -- \
	  a b"#)
        .unwrap(), ["perl", "-e", "pm_to_blib({@ARGV}, 'blib/lib/auto', q[], '755')", "--", "a", "b"]);
        assert_eq!(w("chmod 755 a\\ b").unwrap(), ["chmod", "755", "a b"]);
        for shell in ["a | b", "a > b", "echo $HOME", "a && b", "FOO=1 cmd", "ls *.c", "echo \"$x\"", "a; b", "echo `x`", "cmd 'unterminated", "x ~/y", "echo \"a\\nb\""] {
            assert!(w(shell).is_none(), "{shell}");
        }
        assert_eq!(w("cmd a=b").unwrap(), ["cmd", "a=b"]);
    }

    #[test]
    fn continuations_the_shell_keeps() {
        for kept in ["echo 'a\\\nb'", "echo a # b \\\n c", "cat <<E \\\n x", "true\necho 'a\\\nb'", "echo \\' 'a\\\nb'"] {
            assert!(continuation_kept_by_shell(kept), "{kept}");
        }
        for gone in ["echo a \\\n b", "echo \"a\\\nb\" 'c'", "perl -e 'x' -- \\\n  'a' 'b' \\\n  'c'", "echo \\' \\\n '#'", "echo 'a\nb'", "echo a#b \\\n c"] {
            assert!(!continuation_kept_by_shell(gone), "{gone}");
        }
    }

    #[test]
    fn a_plus_goes_on_within_a_line() {
        let line = |text: &str, recurse| Line { text: text.into(), silent: false, noerror: false, recurse };
        assert!(line("echo a", true).runs_with_n());
        assert!(line("echo a\n@+echo b", false).runs_with_n());
        assert!(line("+", false).runs_with_n());
        assert!(!line("echo a+b\n-@echo +", false).runs_with_n());
    }

    #[test]
    fn one_line_many_commands() {
        assert_eq!(commands("a \\\n b\nc"), ["a \\\n b", "c"]);
    }
}
