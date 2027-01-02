//! `caravan skill`: the skill file that tells a coding agent (Claude Code, Codex and others) how
//! to use Caravan. The text is `skill.md`, built into the binary, with the command list filled in
//! from the clap definitions, so it matches this version. `caravan skill install` writes a short
//! pointer where the agents look for skills, which runs `caravan skill` to load the rest.

use std::path::{Path, PathBuf};
use std::process::ExitCode;

const SKILL: &str = include_str!("skill.md");

/// The line that marks a pointer `caravan skill install` wrote: a file without it is never
/// replaced (unless --force)
const MARKER: &str = "<!-- Written by caravan skill install. Run it again to update this file. -->";

#[derive(clap::Subcommand)]
pub(crate) enum SkillCommand {
    /// Print the skill file, as caravan skill does
    #[command(long_about = "Print the skill file for coding agents, as caravan skill does.")]
    Show,
    /// Point Claude Code, Codex and other agents at the skill
    #[command(long_about = crate::help::SKILL_INSTALL_LONG, after_long_help = crate::help::SKILL_INSTALL_EXAMPLES)]
    Install {
        /// Install into the project, not your home directory
        #[arg(long)]
        project: bool,
        /// Replace a caravan skill that caravan didn't write
        #[arg(long)]
        force: bool,
    },
}

pub(crate) fn main(cmd: Option<SkillCommand>) -> ExitCode {
    crate::project_state::ignore_named();
    match cmd {
        None | Some(SkillCommand::Show) => {
            print!("{}", text());
            ExitCode::SUCCESS
        }
        Some(SkillCommand::Install { project, force }) => match install(project, force) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                crate::print_error(format!("{e:#}"));
                ExitCode::from(1)
            }
        },
    }
}

/// The skill file, with this version and the command list
pub(crate) fn text() -> String {
    SKILL.replace("{version}", env!("CARGO_PKG_VERSION")).replace("{commands}", &commands())
}

/// `- caravan CMD: summary` for each command of the main CLI, and each subcommand under it
fn commands() -> String {
    fn walk(cmd: &clap::Command, prefix: &str, depth: usize, out: &mut Vec<String>) {
        // in the order the help lists them
        let mut subs: Vec<&clap::Command> = cmd.get_subcommands().collect();
        subs.sort_by_key(|s| s.get_display_order());
        for sub in subs {
            let name = sub.get_name();
            if sub.is_hide_set() || name == "help" || crate::help::FRONT_ENDS.contains(&name) {
                continue;
            }
            let path = format!("{prefix} {name}");
            let about = sub.get_about().map(|a| a.to_string()).unwrap_or_default();
            out.push(format!("{}- `{path}`: {about}", "  ".repeat(depth)));
            walk(sub, &path, depth + 1, out);
        }
    }
    let mut out = vec![];
    walk(&crate::help::command(), crate::NAME, 0, &mut out);
    out.join("\n")
}

/// The skill's `description` line, which the pointer repeats so agents pick it for the same tasks
fn description() -> &'static str {
    SKILL.lines().find_map(|l| l.strip_prefix("description: ")).expect("skill.md has a description")
}

/// The file `caravan skill install` writes
fn pointer() -> String {
    format!(
        "---
name: caravan
description: {}
---

{MARKER}

# Caravan

The installed `caravan` prints this skill, so it always matches its version. Before anything
else, run this and follow what it says:

```sh
caravan skill
```

If `caravan` isn't on PATH, ask the user to install it: https://caravan.cpanmin.us/start
",
        description()
    )
}

/// Where the pointers go: (the agents that read it, the file)
fn targets(project: bool) -> anyhow::Result<Vec<(&'static str, PathBuf)>> {
    let (claude, agents) = if project {
        let Some(root) = crate::find_project() else {
            anyhow::bail!("no cpanfile here or in a parent directory (up to the Git root): caravan skill install --project needs a project")
        };
        (root.join(".claude"), root.join(".agents"))
    } else {
        let home = crate::platform::home().filter(|h| !h.is_empty()).map(PathBuf::from);
        let Some(home) = home else { anyhow::bail!("can't find your home directory: set HOME") };
        let claude = std::env::var_os("CLAUDE_CONFIG_DIR").filter(|d| !d.is_empty()).map(PathBuf::from).unwrap_or_else(|| home.join(".claude"));
        (claude, home.join(".agents"))
    };
    let file = |dir: PathBuf| dir.join("skills").join("caravan").join("SKILL.md");
    Ok(vec![("Claude Code", file(claude)), ("Codex and other agents", file(agents))])
}

fn install(project: bool, force: bool) -> anyhow::Result<()> {
    let want = pointer();
    // read and check every file, and make their directories, before writing any, so a
    // refusal or an unwritable place leaves them all as they were
    let mut plan = vec![];
    for (agents, path) in targets(project)? {
        let have = match std::fs::read(&path) {
            Ok(b) => Some(b),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(e) => anyhow::bail!("can't read {}: {e}", shown(&path)),
        };
        if let Some(b) = &have
            && !String::from_utf8_lossy(b).lines().any(|l| l == MARKER)
            && !force
        {
            anyhow::bail!("{} is a caravan skill that caravan skill install didn't write: to replace it, pass --force", shown(&path));
        }
        plan.push((agents, path, have));
    }
    for (_, path, _) in &plan {
        let dir = path.parent().expect("a skill file has a directory");
        std::fs::create_dir_all(dir).map_err(|e| anyhow::anyhow!("can't create {}: {e}", shown(dir)))?;
    }
    for (agents, path, have) in &plan {
        if have.as_deref() == Some(want.as_bytes()) {
            crate::event::say(&format!("Up to date for {agents}: {}", shown(path)));
            continue;
        }
        crate::atomic::write_atomic(path, &want, false).map_err(|e| anyhow::anyhow!("can't write {}: {e}", shown(path)))?;
        let verb = if have.is_some() { "Updated" } else { "Installed" };
        crate::event::say(&format!("{verb} the skill for {agents}: {}", shown(path)));
    }
    Ok(())
}

fn shown(p: &Path) -> String {
    crate::event::tilde(&p.to_string_lossy())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The `caravan ...` command lines in the skill: each line of a code block (`true`: it
    /// must be complete), and each inline code span (a sentence may leave out what a
    /// command takes), that starts with `caravan `
    fn command_lines(text: &str) -> Vec<(String, bool)> {
        let mut out = vec![];
        let mut in_block = false;
        for line in text.lines() {
            if line.starts_with("```") {
                in_block = !in_block;
                continue;
            }
            if in_block {
                if line.starts_with("caravan ") {
                    out.push((line.to_string(), true));
                }
                continue;
            }
            for (i, span) in line.split('`').enumerate() {
                if i % 2 == 1 && span.starts_with("caravan ") {
                    out.push((span.to_string(), false));
                }
            }
        }
        out
    }

    /// Split a command line as a shell would, for the simple quoting the skill uses
    fn words(line: &str) -> Vec<String> {
        let mut out = vec![];
        let mut cur = String::new();
        let mut quote = None;
        let mut started = false;
        for c in line.chars() {
            match (quote, c) {
                (None, '\'' | '"') => {
                    quote = Some(c);
                    started = true;
                }
                (Some(q), c) if c == q => quote = None,
                (None, ' ') => {
                    if started {
                        out.push(std::mem::take(&mut cur));
                        started = false;
                    }
                }
                (_, c) => {
                    cur.push(c);
                    started = true;
                }
            }
        }
        if started {
            out.push(cur);
        }
        out
    }

    /// What's wrong with a `caravan ...` line the skill shows, if anything. `complete`: the
    /// line is an example to run as it is, so it must have what the command takes.
    fn check(line: &str, complete: bool) -> Option<String> {
        use clap::error::ErrorKind;
        let argv = words(line);
        let cmd = argv.get(1).map(String::as_str).unwrap_or_default();
        if cmd == "help" {
            // caravan help COMMAND, env or toml (help_main)
            let topic = argv[2..].join(" ");
            let pages: Vec<String> = crate::help::pages().into_iter().map(|(p, _)| p.join(" ")).collect();
            return (!(["COMMAND", "env", "toml"].contains(&topic.as_str()) || pages.contains(&topic))).then(|| format!("{line}: no such help page"));
        }
        if crate::help::OWN_PARSERS.contains(&cmd) {
            // clap only describes these (help.rs): check the subcommand, if the command has
            // them (perl), and the long options
            let mut root = crate::help::command();
            let top = root.find_subcommand_mut(cmd).expect("an own parser is a command");
            let mut path = vec![cmd.to_string()];
            let subs: Vec<String> = top.get_subcommands().map(|s| s.get_name().to_string()).collect();
            if !subs.is_empty() {
                match argv.get(2) {
                    Some(s) if subs.contains(s) => path.push(s.clone()),
                    Some(s) => return Some(format!("{line}: caravan {cmd} has no {s}")),
                    None if complete => return Some(format!("{line}: caravan {cmd} needs a subcommand")),
                    None => {}
                }
            }
            let rest = &argv[1 + path.len()..];
            let described = path[1..].iter().fold(top, |c, s| c.find_subcommand_mut(s).expect("listed above"));
            let needs = described.get_arguments().any(|a| a.is_positional() && a.is_required_set() && !a.is_hide_set());
            if complete && needs && rest.iter().all(|w| w.starts_with('-')) {
                return Some(format!("{line}: an example of caravan {} needs its arguments", path.join(" ")));
            }
            let p: Vec<&str> = path.iter().map(String::as_str).collect();
            let known = crate::help::options(&p);
            let name = rest.iter().filter(|w| w.starts_with("--") && w.len() > 2).map(|w| w.split('=').next().unwrap()).find(|n| !known.iter().any(|k| k == n))?;
            return Some(format!("{line}: caravan {} has no {name}", path.join(" ")));
        }
        match crate::help::command().try_get_matches_from(&argv) {
            Ok(_) => None,
            Err(e) if !complete && matches!(e.kind(), ErrorKind::MissingRequiredArgument | ErrorKind::MissingSubcommand | ErrorKind::DisplayHelpOnMissingArgumentOrSubcommand) => None,
            Err(e) if !complete && e.kind() == ErrorKind::InvalidValue && line.ends_with(" --with") => None,
            Err(e) => Some(format!("{line}: {e}")),
        }
    }

    #[test]
    fn every_command_line_in_the_skill_parses() {
        // the written text: the command list comes from the parser itself
        let lines = command_lines(SKILL);
        assert!(lines.len() > 20, "{lines:?}");
        let bad: Vec<String> = lines.iter().filter_map(|(l, complete)| check(l, *complete)).collect();
        assert!(bad.is_empty(), "{bad:#?}");
    }

    #[test]
    fn the_check_finds_a_wrong_command_line() {
        for line in ["caravan instal", "caravan install --frozne", "caravan add --tset Foo", "caravan help nope", "caravan lib instal Foo", "caravan perl instlal 5.44", "caravan run --nope x.pl"] {
            assert!(check(line, false).is_some(), "{line}");
        }
        // an example to run needs what the command takes
        for line in ["caravan info --json", "caravan add --test", "caravan perl", "caravan lib install"] {
            assert!(check(line, true).is_some(), "{line}");
            assert_eq!(check(line, false), None, "{line}: fine in a sentence");
        }
        for line in ["caravan info --path MODULE", "caravan add 'Moo>=2.005'", "caravan help lib install", "caravan skill install --project", "caravan perl list", "caravan update"] {
            assert_eq!(check(line, true), None, "{line}");
        }
    }

    #[test]
    fn the_settings_the_skill_names_are_documented() {
        let text = text();
        for word in text.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_')) {
            if word.starts_with("CARAVAN_") && word.len() > "CARAVAN_".len() {
                assert!(crate::reference::SETTINGS.iter().any(|s| s.env == Some(word) && s.kind == crate::reference::Kind::User), "{word}");
            }
        }
    }

    #[test]
    fn frontmatter_is_what_agents_read() {
        for doc in [text(), pointer()] {
            let mut lines = doc.lines();
            assert_eq!(lines.next(), Some("---"));
            assert_eq!(lines.next(), Some("name: caravan"));
            let desc = lines.next().unwrap().strip_prefix("description: ").unwrap();
            assert!(!desc.is_empty() && desc.len() <= 1024, "{desc}");
            assert!(!desc.contains(": "), "a colon and space would need quoting in YAML: {desc}");
            assert_eq!(lines.next(), Some("---"));
        }
        assert!(!text().contains('{'), "a placeholder is left: {}", text());
        assert!(pointer().contains(MARKER));
    }

    #[test]
    fn commands_list_every_command_but_the_aliases() {
        let list = commands();
        let listed: Vec<&str> = list.lines().map(|l| l.trim_start().strip_prefix("- `").and_then(|l| l.split_once("`: ")).map(|(c, about)| {
            assert!(!about.is_empty(), "{l}");
            c
        }).unwrap_or_else(|| panic!("{l}"))).collect();
        // every command with a man page, which are the public ones (help.rs tests those)
        let mut want: Vec<String> = crate::help::pages().into_iter().filter(|(p, _)| !p.is_empty()).map(|(p, _)| format!("caravan {}", p.join(" "))).collect();
        let mut got: Vec<String> = listed.iter().map(|s| s.to_string()).collect();
        want.sort();
        got.sort();
        assert_eq!(got, want);
    }
}
