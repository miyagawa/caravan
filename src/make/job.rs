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
    pub silent: bool,
    pub ignore_errors: bool,
    /// what `$(MAKE)` expands to: a line that is `cd DIR && $(MAKE) ...` runs in this process
    pub make_value: String,
    /// the version of the MakeMaker that wrote the Makefile, as (major, minor)
    pub eumm: Option<(u32, u32)>,
    /// `make[N]` in messages
    pub level: u32,
    /// only checking: nothing runs (`PROBE`)
    pub probe: bool,
    pub delete_on_error: bool,
    pub precious: Vec<String>,
    /// targets whose recipe a signal ended: make removes what the recipe left of them
    pub killed: Mutex<std::collections::HashSet<String>>,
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
        self.recurse || self.text[..self.text.len() - self.text.trim_start_matches(['@', '-', '+', ' ', '\t']).len()].contains('+')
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
        // macOS takes the DYLD_ variables away from what a program of its own starts, as the
        // prefix is: a Makefile that exports one has its commands started without it
        let prefix = self.host.prefix().filter(|_| !self.env.iter().any(|(k, _)| k.to_string_lossy().starts_with("DYLD_")));
        let mut cmd = match prefix {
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
        if self.names_make(text) {
            if let Some(status) = self.sub_make(text)? {
                return Ok(status);
            }
            // a make started as a process doesn't share this one's jobs, and runs one at a
            // time: with -j, the system make and its job server do better with the whole
            // Makefile
            if self.hands_over_sub_makes() {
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
            // started by the host's prefix, a script with no `#!` line fails there, not here
            && (self.host.prefix().is_none() || !shell_script_without_line(&program))
        {
            self.count(1, text);
            return match self.spawn(&program, &words[0], &words[1..]) {
                // a script with no `#!` line is the shell's
                #[cfg(unix)]
                Err(e) if e.raw_os_error() == Some(libc::ENOEXEC) => self.shell(text).map_err(io),
                // a program that can't be started fails its line, as any other failure
                Err(e) => {
                    self.complain(&format!("{}: {}: {}\n", self.prog(), words[0], super::os_error(&e)));
                    Ok(127)
                }
                Ok(status) => Ok(status),
            };
        }
        self.shell(text).map_err(io)
    }

    /// `cd DIR && $(MAKE) ARGS`, MakeMaker's line for a subdirectory, or `$(MAKE) ARGS`: that make, run in
    /// this process. None when the line isn't that, or the Makefile there isn't one this
    /// make reads (the line then goes to the shell, and `$(MAKE)` decides again)
    fn sub_make(&self, text: &str) -> Result<Option<i32>, Stop> {
        let Some(req) = self.sub_request(text) else { return Ok(None) };
        match super::run(req) {
            super::Outcome::Done(status) => Ok(Some(status)),
            // with -j the whole Makefile goes to the system make; without, this line
            // goes to the shell, where that make hands itself over
            super::Outcome::Refused { why, started: true } if self.hands_over_sub_makes() => Err(Stop::Refuse(why)),
            super::Outcome::Refused { .. } => Ok(None),
        }
    }

    /// Whether a command line has `$(MAKE)` in it, as a word or the end of a path. A recipe
    /// may also name a make itself, whatever the Makefile's MAKE is (mm-make makes that gmake
    /// or gnumake), so a line with `make`, `gmake` or `gnumake` counts too.
    pub fn names_make(&self, text: &str) -> bool {
        let part = |c: char| c.is_ascii_alphanumeric() || "_.-".contains(c);
        [self.make_value.as_str(), "make", "gmake", "gnumake"].iter().any(|name| {
            text.match_indices(name).any(|(i, m)| !text[..i].chars().next_back().is_some_and(part) && !text[i + m.len()..].chars().next().is_some_and(|c| part(c) || c == '/'))
        })
    }

    /// Whether a `$(MAKE)` line that can't run in this process is a reason to leave the
    /// whole Makefile to the system make: with -j, when there is one
    pub fn hands_over_sub_makes(&self) -> bool {
        self.jobs > 1 && !self.dry_run && self.which(&self.env_get("CARAVAN_SYSTEM_MAKE").filter(|m| !m.is_empty()).unwrap_or_else(|| "make".into())).is_some()
    }

    /// Whether a `$(MAKE)` line would run in this process, as far as can be told before
    /// anything has run: the make it starts reads its Makefile and checks it the same way
    pub fn sub_make_would_run(&self, text: &str) -> bool {
        let Some(mut req) = self.sub_request(text) else { return false };
        // a Makefile whose recipes lead back to itself would be checked for ever
        let depth: u32 = self.env_get(super::PROBE).and_then(|d| d.parse().ok()).unwrap_or(0);
        if depth >= 8 {
            return false;
        }
        req.env.retain(|(k, _)| k != super::PROBE);
        req.env.push((super::PROBE.into(), (depth + 1).to_string().into()));
        matches!(super::run(req), super::Outcome::Done(0))
    }

    /// The make a `$(MAKE)` line starts, when it's one this process can run
    fn sub_request(&self, text: &str) -> Option<super::Request> {
        // the shell's `cd` may go by CDPATH, and another shell by rules of its own
        if self.shell != "/bin/sh" || self.env_get("CDPATH").is_some_and(|p| !p.is_empty()) {
            return None;
        }
        let (dir, rest) = match text.strip_prefix("cd ") {
            Some(rest) => rest.split_once(" && ")?,
            None => (".", text),
        };
        let args = rest.strip_prefix(self.make_value.as_str()).filter(|a| a.is_empty() || a.starts_with([' ', '\t']))?;
        // the arguments as words; a first one may be NAME=value, which isn't the shell's here
        let args = plain_words(&format!("make {args}")).map(|mut w| {
            w.remove(0);
            w
        });
        let (Some(dir), Some(args)) = (plain_words(dir).filter(|d| d.len() == 1), args) else { return None };
        // a make started there has the directory's real path as its own (`$(CURDIR)`):
        // only a plain path below this one is known to be that
        let mut cwd = self.cwd.clone();
        if dir[0] != "." {
            for part in Path::new(&dir[0]).components() {
                match part {
                    std::path::Component::Normal(p) => cwd.push(p),
                    std::path::Component::RootDir => cwd = PathBuf::from("/"),
                    std::path::Component::CurDir => {}
                    _ => return None,
                }
                if !cwd.symlink_metadata().is_ok_and(|m| m.is_dir()) {
                    return None;
                }
            }
        }
        // the shell's `cd` sets these for what it starts
        let mut env = self.env.clone();
        if dir[0] != "." {
            env.retain(|(k, _)| k != "PWD" && k != "OLDPWD");
            env.push(("OLDPWD".into(), self.cwd.clone().into()));
            env.push(("PWD".into(), cwd.clone().into()));
        }
        Some(super::Request { cwd, args, env, host: self.host.clone(), slots: (self.jobs > 1).then(|| self.slots.clone()) })
    }
}

/// Whether a file is text that doesn't start with `#!`: the shell's to run
fn shell_script_without_line(p: &Path) -> bool {
    use std::io::Read;
    let mut head = [0u8; 4];
    let n = std::fs::File::open(p).and_then(|mut f| f.read(&mut head)).unwrap_or(0);
    !head[..n].starts_with(b"#!") && head[..n].iter().all(|b| b.is_ascii_graphic() || b.is_ascii_whitespace())
}

fn is_executable(p: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        let Ok(c) = std::ffi::CString::new(p.as_os_str().as_bytes()) else { return false };
        // as the shell asks: by this user's permissions
        p.is_file() && unsafe { libc::access(c.as_ptr(), libc::X_OK) } == 0
    }
    #[cfg(not(unix))]
    {
        p.is_file()
    }
}

/// Whether an expanded recipe line is several commands: it has a newline with no backslash
/// before it, from a variable of several lines. This make runs one command a line
pub fn several_commands(text: &str) -> bool {
    let b = text.as_bytes();
    (0..b.len()).any(|i| b[i] == b'\n' && b[..i].iter().rev().take_while(|c| **c == b'\\').count() % 2 == 0)
}

/// Whether an expanded recipe line has a backslash-newline where the shell doesn't take it
/// out again: inside single quotes, in a comment, after a `<<`. GNU make gives the shell
/// the backslash-newline, and the make of macOS (a 3.81) takes it out first, so there the
/// two run different commands
pub fn continuation_kept_by_shell(text: &str) -> bool {
    {
        let cmd = text;
        if !cmd.contains("\\\n") {
            return false;
        }
        let cmd = cmd.trim_start_matches(['@', '-', '+', ' ', '\t']);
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
    }
}

/// Run a target's recipe: whether it succeeded. `Stop::Refuse` when a make this one started
/// in its own process gave up part-way
pub fn run(ctx: &Ctx, job: &Job) -> Result<bool, Stop> {
    for line in &job.lines {
        {
            let (mut silent, mut noerror, mut recurse) = (line.silent, line.noerror, line.recurse);
            let cmd = line.text.trim_start_matches(|c: char| match c {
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
            let signalled = status >= super::SIGNALLED;
            let how = if signalled { signal_name(status - super::SIGNALLED) } else { format!("Error {status}") };
            if noerror || ctx.ignore_errors {
                ctx.complain(&format!("{}: [{at}] {how} (ignored)\n", ctx.prog()));
                continue;
            }
            ctx.complain(&format!("{}: *** [{at}] {how}\n", ctx.prog()));
            if signalled {
                ctx.killed.lock().unwrap().insert(job.target.clone());
            }
            return Ok(false);
        }
    }
    Ok(true)
}

/// A signal as make names it in its message
fn signal_name(sig: i32) -> String {
    #[cfg(unix)]
    {
        // strsignal may answer from one buffer: one thread at a time
        static ONE: Mutex<()> = Mutex::new(());
        let _one = ONE.lock().unwrap();
        // SAFETY: strsignal returns a string of the C library's, or null, and nothing
        // else calls it while the lock is held
        let p = unsafe { libc::strsignal(sig) };
        if !p.is_null() {
            return unsafe { std::ffi::CStr::from_ptr(p) }.to_string_lossy().into_owned();
        }
    }
    format!("Signal {sig}")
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
        for kept in ["echo 'a\\\nb'", "echo a # b \\\n c", "cat <<E \\\n x", "echo \\' 'a\\\nb'"] {
            assert!(continuation_kept_by_shell(kept), "{kept}");
        }
        for gone in ["echo a \\\n b", "echo \"a\\\nb\" 'c'", "perl -e 'x' -- \\\n  'a' 'b' \\\n  'c'", "echo \\' \\\n '#'", "echo 'a\nb'", "echo a#b \\\n c"] {
            assert!(!continuation_kept_by_shell(gone), "{gone}");
        }
    }

    #[test]
    fn several_commands_in_a_line() {
        assert!(several_commands("a\nb"));
        assert!(!several_commands("a \\\n b"));
    }
}
