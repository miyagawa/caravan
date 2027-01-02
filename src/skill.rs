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
    let targets = targets(project)?;
    // check every file before writing any, so a refusal leaves them all as they were
    for (_, path) in &targets {
        if let Ok(have) = std::fs::read_to_string(path)
            && !have.contains(MARKER)
            && !force
        {
            anyhow::bail!("{} is a caravan skill that caravan skill install didn't write: to replace it, pass --force", shown(path));
        }
    }
    for (agents, path) in &targets {
        let have = std::fs::read_to_string(path).ok();
        if have.as_deref() == Some(want.as_str()) {
            crate::event::say(&format!("Up to date for {agents}: {}", shown(path)));
            continue;
        }
        let dir = path.parent().expect("a skill file has a directory");
        std::fs::create_dir_all(dir).map_err(|e| anyhow::anyhow!("can't create {}: {e}", shown(dir)))?;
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

    /// The `caravan ...` command lines in the skill: each line of a code block, and each
    /// inline code span, that starts with `caravan `
    fn command_lines(text: &str) -> Vec<String> {
        let mut out = vec![];
        let mut in_block = false;
        for line in text.lines() {
            if line.starts_with("```") {
                in_block = !in_block;
                continue;
            }
            if in_block {
                if line.starts_with("caravan ") {
                    out.push(line.to_string());
                }
                continue;
            }
            for (i, span) in line.split('`').enumerate() {
                if i % 2 == 1 && span.starts_with("caravan ") {
                    out.push(span.to_string());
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

    /// What's wrong with a `caravan ...` line the skill shows, if anything
    fn check(line: &str) -> Option<String> {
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
            // clap only describes these (help.rs): check their long options
            let known = crate::help::options(&[cmd]);
            let name = argv.iter().filter(|w| w.starts_with("--") && w.len() > 2).map(|w| w.split('=').next().unwrap()).find(|n| !known.iter().any(|k| k == n))?;
            return Some(format!("{line}: caravan {cmd} has no {name}"));
        }
        // a command named in a sentence may leave out what it takes
        match crate::help::command().try_get_matches_from(&argv) {
            Ok(_) => None,
            Err(e) if matches!(e.kind(), ErrorKind::MissingRequiredArgument | ErrorKind::MissingSubcommand | ErrorKind::DisplayHelpOnMissingArgumentOrSubcommand) => None,
            Err(e) if e.kind() == ErrorKind::InvalidValue && line.ends_with(" --with") => None,
            Err(e) => Some(format!("{line}: {e}")),
        }
    }

    #[test]
    fn every_command_line_in_the_skill_parses() {
        // the written text: the command list comes from the parser itself
        let lines = command_lines(SKILL);
        assert!(lines.len() > 20, "{lines:?}");
        let bad: Vec<String> = lines.iter().filter_map(|l| check(l)).collect();
        assert!(bad.is_empty(), "{bad:#?}");
    }

    #[test]
    fn the_check_finds_a_wrong_command_line() {
        for line in ["caravan instal", "caravan install --frozne", "caravan add --tset Foo", "caravan help nope", "caravan lib instal Foo"] {
            assert!(check(line).is_some(), "{line}");
        }
        for line in ["caravan info --path MODULE", "caravan add 'Moo>=2.005'", "caravan help lib install", "caravan skill install --project"] {
            assert_eq!(check(line), None, "{line}");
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
        for cmd in ["install", "add", "run", "exec", "lib install", "tool install", "perl install", "audit fix", "skill install"] {
            assert!(list.contains(&format!("`caravan {cmd}`")), "{cmd}: {list}");
        }
        for alias in crate::help::FRONT_ENDS {
            assert!(!list.contains(&format!("`caravan {alias}`")), "{alias}: {list}");
        }
        assert!(!list.contains("`caravan generate`") && !list.contains("`caravan help`"), "{list}");
    }
}
