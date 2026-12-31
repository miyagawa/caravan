//! How the main CLI says what went wrong: its `error: ` lines, and usage errors in clap's form.

use std::process::ExitCode;

/// The nearest within two edits (a swap of two neighbours is one), none when two are as near
pub(crate) fn did_you_mean<'a>(word: &str, candidates: &[&'a str]) -> Option<&'a str> {
    // optimal string alignment distance
    fn distance(a: &[char], b: &[char]) -> usize {
        let mut d = vec![vec![0usize; b.len() + 1]; a.len() + 1];
        for (i, row) in d.iter_mut().enumerate() {
            row[0] = i;
        }
        for (j, c) in d[0].iter_mut().enumerate() {
            *c = j;
        }
        for i in 1..=a.len() {
            for j in 1..=b.len() {
                let cost = usize::from(a[i - 1] != b[j - 1]);
                d[i][j] = (d[i - 1][j] + 1).min(d[i][j - 1] + 1).min(d[i - 1][j - 1] + cost);
                if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                    d[i][j] = d[i][j].min(d[i - 2][j - 2] + 1);
                }
            }
        }
        d[a.len()][b.len()]
    }
    let w: Vec<char> = word.chars().collect();
    let mut scored: Vec<(usize, &str)> = candidates.iter().filter(|c| **c != word).map(|c| (distance(&w, &c.chars().collect::<Vec<_>>()), *c)).filter(|(d, c)| *d <= 2 && *d < c.chars().count()).collect();
    scored.sort();
    match scored.as_slice() {
        [(d, c), rest @ ..] if rest.first().is_none_or(|(d2, _)| d2 > d) => Some(c),
        _ => None,
    }
}

#[derive(Debug)]
pub(crate) struct UsageError(pub(crate) String);

impl std::fmt::Display for UsageError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for UsageError {}

impl UsageError {
    pub(crate) fn unexpected(arg: &str, known: &[&str], usage: &str) -> UsageError {
        let name = arg.split('=').next().unwrap_or(arg);
        let tip = did_you_mean(name, known).map(|g| format!("  tip: a similar argument exists: '{g}'\n\n")).unwrap_or_default();
        let usage = usage.lines().next().unwrap_or(usage);
        UsageError(format!("error: unexpected argument '{arg}' found\n\n{tip}{usage}\n\nFor more information, try '--help'.\n"))
    }

    pub(crate) fn missing_value(opt: &str) -> UsageError {
        UsageError(format!("error: a value is required for '{opt}' but none was supplied\n\nFor more information, try '--help'.\n"))
    }

    pub(crate) fn invalid_value(value: &str, opt: &str, why: &str) -> UsageError {
        UsageError(format!("error: invalid value '{value}' for '{opt}': {why}\n\nFor more information, try '--help'.\n"))
    }

    pub(crate) fn missing_required(what: &str, usage: &str) -> UsageError {
        let usage = usage.lines().next().unwrap_or(usage);
        UsageError(format!("error: the following required arguments were not provided:\n  {what}\n\n{usage}\n\nFor more information, try '--help'.\n"))
    }

    pub(crate) fn unrecognized_subcommand(word: &str, commands: &[&str], usage: &str) -> UsageError {
        let tip = did_you_mean(word, commands).map(|g| format!("  tip: a similar subcommand exists: '{g}'\n\n")).unwrap_or_default();
        let usage = usage.lines().next().unwrap_or(usage);
        UsageError(format!("error: unrecognized subcommand '{word}'\n\n{tip}{usage}\n\nFor more information, try '--help'.\n"))
    }

    pub(crate) fn message(msg: &str) -> UsageError {
        UsageError(format!("error: {msg}\n"))
    }

    pub(crate) fn print(&self) -> ExitCode {
        eprint!("{}", self.0);
        ExitCode::from(2)
    }
}

/// One `error: ` before the first line, replacing a prefix the message has; the other lines
/// lose their `! `
pub(crate) fn error_text(msg: &str) -> String {
    // a usage line is printed as it is
    if msg.starts_with("Usage: ") {
        return if msg.ends_with('\n') { msg.to_string() } else { format!("{msg}\n") };
    }
    let mut out = String::new();
    for (i, line) in msg.split('\n').enumerate() {
        if i == 0 {
            let mut l = line;
            while let Some(r) = l.strip_prefix("error: ").or_else(|| l.strip_prefix("! ")) {
                l = r;
            }
            out.push_str("error: ");
            out.push_str(&error_style(l));
        } else if let Some(l) = line.strip_prefix("error: ") {
            out.push_str("\nerror: ");
            out.push_str(&error_style(l));
        } else {
            out.push('\n');
            out.push_str(line.strip_prefix("! ").unwrap_or(line));
        }
    }
    if !out.ends_with('\n') {
        out.push('\n');
    }
    out
}

/// Lower case after `error: `, as clap and cargo write theirs. Many messages keep the front
/// ends' wording, so only caravan's own openings are lower-cased: a module may be named `Run`
/// or `No`.
/// A trailing full stop stays: it could belong to a path or perl's own message.
fn error_style(line: &str) -> String {
    const OPENINGS: &[&str] = &[
        "Can't ", "Couldn't ", "There's ", "Cannot fetch ", "Could not parse ", "The cpanfile ", "The update for ", "No advisory data ", "No upgraded dist ", "No test suite ", "No cached copy ",
        "Installed version for ", "Requested version for ", "Found conflicting requirement ", "Failed to unpack ", "This needs perl ", "Installing the ",
    ];
    if OPENINGS.iter().any(|o| line.starts_with(o)) {
        let mut c = line.chars();
        return c.next().map(|f| f.to_lowercase().chain(c).collect()).unwrap_or_default();
    }
    line.to_string()
}

pub(crate) fn print_error(msg: impl std::fmt::Display) {
    eprint!("{}", error_text(&msg.to_string()));
}

pub(crate) fn exit_with(status: u8, msg: impl std::fmt::Display) -> ExitCode {
    print_error(msg);
    ExitCode::from(status)
}

#[cfg(test)]
mod tests {
    #[test]
    fn error_text_one_prefix() {
        use super::error_text;
        assert_eq!(error_text("no cpanfile"), "error: no cpanfile\n");
        assert_eq!(error_text("error: no cpanfile\n"), "error: no cpanfile\n");
        assert_eq!(error_text("error: error: doubled"), "error: doubled\n");
        assert_eq!(error_text("! a warning's prefix"), "error: a warning's prefix\n");
        assert_eq!(error_text("! Can't write to x.\n! Install elsewhere:\n!   caravan lib install -l ~/perl5 M"), "error: can't write to x.\nInstall elsewhere:\n  caravan lib install -l ~/perl5 M\n");
        assert_eq!(error_text("needs a project.\n\n  caravan init\n"), "error: needs a project.\n\n  caravan init\n");
        assert_eq!(error_text("Can't find a module named 'Foo' in the cpanfile dependencies\n"), "error: can't find a module named 'Foo' in the cpanfile dependencies\n");
        assert_eq!(error_text("The cpanfile has no feature 'x'"), "error: the cpanfile has no feature 'x'\n");
        assert_eq!(error_text("Run is given more than once: give one requirement for it"), "error: Run is given more than once: give one requirement for it\n");
        assert_eq!(error_text("No isn't on CPAN"), "error: No isn't on CPAN\n");
        assert_eq!(error_text("No::Such isn't on CPAN"), "error: No::Such isn't on CPAN\n");
        assert_eq!(error_text("cpanfile: syntax error at cpanfile line 3."), "error: cpanfile: syntax error at cpanfile line 3.\n");
        assert_eq!(error_text("error: A failed\nerror: Can't B\n"), "error: A failed\nerror: can't B\n");
        assert_eq!(error_text("error: A failed\nerror: B failed\n"), "error: A failed\nerror: B failed\n");
        assert_eq!(error_text("Usage: caravan remove MODULE...\n"), "Usage: caravan remove MODULE...\n");
    }

    #[test]
    fn did_you_mean_picks_the_one_nearest() {
        use super::did_you_mean;
        let opts = ["--test", "--develop", "--dev", "--build", "--configure", "--phase"];
        assert_eq!(did_you_mean("--tset", &opts), Some("--test"));
        assert_eq!(did_you_mean("--devlop", &opts), Some("--develop"));
        assert_eq!(did_you_mean("--phse", &opts), Some("--phase"));
        assert_eq!(did_you_mean("--frobnicate", &opts), None);
        let cmds = ["list", "ls", "install", "find", "which", "pin", "uninstall", "remove", "help"];
        assert_eq!(did_you_mean("lsit", &cmds), Some("list"));
        assert_eq!(did_you_mean("instal", &cmds), Some("install"));
        assert_eq!(did_you_mean("pni", &cmds), Some("pin"));
        assert_eq!(did_you_mean("ab", &["ax", "ay"]), None);
        assert_eq!(did_you_mean("x", &["ls"]), None);
    }
}
