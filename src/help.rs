//! The main CLI's help, in one place: `caravan CMD -h` (short), `caravan CMD --help` and
//! `caravan help CMD` (long), and the man pages (`caravan generate man DIR`) all come from the
//! clap definitions here and in main.rs, libs.rs and tool.rs.
//!
//! Some commands parse their own arguments (add, remove, update, prune, diff, test-deps, exec, run,
//! perl): clap can't say what they take (caravan run's script arguments, add's `--test` that
//! names a section). Their clap commands take the arguments as they are, and the structs
//! here describe them for the help and the man pages only (`command`).
//!
//! The front-end aliases (cpanm, cpm, carton, carmel) have one short page each (`front_end_help`).

#![allow(dead_code)]

use clap::{Args, CommandFactory, Subcommand};
use std::path::Path;
use std::process::ExitCode;

/// The commands of the main CLI that clap only passes arguments to, described here
pub(crate) const OWN_PARSERS: &[&str] = &["add", "remove", "update", "prune", "diff", "test-deps", "exec", "run", "perl"];

/// The front ends: no man pages, a short help page each
pub(crate) const FRONT_ENDS: &[&str] = &["cpanm", "cpm", "carmel", "carton"];

// `-i` / `--index` and `--default-index` (taken out of the arguments before clap parses
// them: `take_indexes`)
#[derive(Args, Default)]
pub(crate) struct IndexOpts {
    /// Ask this package index before the default (repeatable)
    #[arg(short = 'i', long = "index", value_name = "URL", long_help = "Ask this package index before the default. Repeat it for more. A URL or a directory; a directory whose name starts with - goes as -i=DIR. CARAVAN_INDEX and caravan.toml's [[index]] entries add more. If the index doesn't list a module, Caravan looks it up on public CPAN services, so its name leaves the machine: to keep names private, use --default-index.")]
    index: Vec<String>,
    /// Use this package index in place of public CPAN
    #[arg(long, value_name = "URL", hide_short_help = true, long_help = "Use this package index in place of public CPAN. With it, no module or release name goes to cpanmetadb or MetaCPAN.")]
    default_index: Option<String>,
}

impl IndexOpts {
    /// The option, when clap parsed one (the pre-parser missed it)
    pub(crate) fn given(&self) -> Option<&'static str> {
        if !self.index.is_empty() {
            Some("-i")
        } else if self.default_index.is_some() {
            Some("--default-index")
        } else {
            None
        }
    }
}

impl CooldownOpts {
    /// The option, when clap parsed one (the pre-parser missed it)
    pub(crate) fn given(&self) -> Option<&'static str> {
        if self.cooldown.is_some() {
            Some("--cooldown")
        } else if self.cooldown_exempt.is_some() {
            Some("--cooldown-exempt")
        } else {
            None
        }
    }
}

// `--cooldown` and `--cooldown-exempt` (taken out before clap parses: `take_cooldown`)
#[derive(Args, Default)]
pub(crate) struct CooldownOpts {
    /// Skip releases younger than TIME, such as 12h or 3d (up to 7d)
    #[arg(long, value_name = "TIME", long_help = "Skip releases younger than TIME, such as 12h or 3d (up to 7d). 0 turns a cooldown from CARAVAN_COOLDOWN or caravan.toml off.")]
    cooldown: Option<String>,
    /// Allow newer releases of these modules or distributions
    #[arg(long, value_name = "LIST", hide_short_help = true, long_help = "Allow newer releases of these modules or distributions, comma-separated (Foo,Bar), whatever the cooldown.")]
    cooldown_exempt: Option<String>,
}

// `-q` and `-v` (`-vv`), for the commands that parse their own arguments
#[derive(Args, Default)]
pub(crate) struct OutputOpts {
    /// Show each distribution's steps; -vv also the build output
    #[arg(short, long, action = clap::ArgAction::Count)]
    verbose: u8,
    /// Print only errors
    #[arg(short, long)]
    quiet: bool,
}

// `--pure-perl` and `--no-pure-perl`
#[derive(Args, Default)]
struct PurePerlOpts {
    /// Build without compiled XS where a distribution can (kept until a plain caravan install)
    #[arg(long)]
    pure_perl: bool,
    /// Build compiled XS as usual, whatever caravan.toml or CARAVAN_PURE_PERL say
    #[arg(long, hide_short_help = true)]
    no_pure_perl: bool,
}

#[derive(Args, Default)]
struct CpanfileOpt {
    /// Use FILE instead of the project's cpanfile
    #[arg(long, value_name = "FILE")]
    cpanfile: Option<String>,
}

#[derive(Args)]
#[command(long_about = ADD_LONG, after_long_help = ADD_EXAMPLES)]
struct AddHelp {
    /// Write a test requirement
    #[arg(long)]
    test: bool,
    /// Write a develop requirement
    #[arg(long, visible_alias = "dev")]
    develop: bool,
    /// Write a build requirement
    #[arg(long, hide_short_help = true)]
    build: bool,
    /// Write a configure requirement
    #[arg(long, hide_short_help = true)]
    configure: bool,
    /// Write in this section: runtime, test, develop, build or configure
    #[arg(long, value_name = "NAME", hide_short_help = true)]
    phase: Option<String>,
    #[command(flatten)]
    pure_perl: PurePerlOpts,
    #[command(flatten)]
    cooldown: CooldownOpts,
    /// Ask this package index before the default, and save it in caravan.toml (repeatable)
    #[arg(short = 'i', long = "index", value_name = "URL")]
    index: Vec<String>,
    /// Use this package index in place of public CPAN
    #[arg(long, value_name = "URL", hide_short_help = true)]
    default_index: Option<String>,
    #[command(flatten)]
    cpanfile: CpanfileOpt,
    #[command(flatten)]
    output: OutputOpts,
    /// A module (Plack, Plack@1.0, 'Plack>=1.0,<2'), or MODULE@SOURCE
    #[arg(value_name = "MODULE", required = true)]
    modules: Vec<String>,
}

#[derive(Args)]
#[command(long_about = REMOVE_LONG, after_long_help = "Examples:\n  caravan remove Plack Try::Tiny")]
struct RemoveHelp {
    #[command(flatten)]
    pure_perl: PurePerlOpts,
    #[command(flatten)]
    cooldown: CooldownOpts,
    #[command(flatten)]
    index: IndexOpts,
    #[command(flatten)]
    cpanfile: CpanfileOpt,
    #[command(flatten)]
    output: OutputOpts,
    /// Modules to remove from the cpanfile
    #[arg(value_name = "MODULE", required = true)]
    modules: Vec<String>,
}

#[derive(Args)]
#[command(long_about = UPDATE_LONG, after_long_help = UPDATE_EXAMPLES)]
struct UpdateHelp {
    #[command(flatten)]
    pure_perl: PurePerlOpts,
    #[command(flatten)]
    cooldown: CooldownOpts,
    #[command(flatten)]
    index: IndexOpts,
    #[command(flatten)]
    cpanfile: CpanfileOpt,
    #[command(flatten)]
    output: OutputOpts,
    /// Modules to update (all of them if none)
    #[arg(value_name = "MODULE")]
    modules: Vec<String>,
}

#[derive(Args)]
#[command(long_about = PRUNE_LONG, after_long_help = PRUNE_EXAMPLES)]
struct PruneHelp {
    #[command(flatten)]
    pure_perl: PurePerlOpts,
    #[command(flatten)]
    cooldown: CooldownOpts,
    #[command(flatten)]
    index: IndexOpts,
    #[command(flatten)]
    cpanfile: CpanfileOpt,
    #[command(flatten)]
    output: OutputOpts,
}

#[derive(Args)]
#[command(long_about = DIFF_LONG, after_long_help = DIFF_EXAMPLES, override_usage = "caravan diff [OPTIONS] [REF | OLD NEW]")]
struct DiffHelp {
    /// Leave out the changelog entries
    #[arg(long)]
    no_changes: bool,
    /// Show the source changes between releases instead (only these modules' with =LIST)
    #[arg(long, value_name = "MODULE,...", num_args = 0..=1, require_equals = true)]
    code: Option<String>,
    /// Compare FILE's snapshot (FILE.snapshot)
    #[arg(long, value_name = "FILE")]
    cpanfile: Option<String>,
    #[command(flatten)]
    index: IndexOpts,
    /// A Git commit or tag (default HEAD), or two snapshot files
    #[arg(value_name = "REF")]
    refs: Vec<String>,
}

#[derive(Args)]
#[command(long_about = TEST_DEPS_LONG, after_long_help = TEST_DEPS_EXAMPLES)]
struct TestDepsHelp {
    /// Run N test suites at once (default: the CPU count)
    #[arg(short, long, value_name = "N")]
    jobs: Option<usize>,
    /// Stop a suite that prints nothing for this long (default: 1800)
    #[arg(long, value_name = "SECONDS")]
    timeout: Option<u64>,
    /// With lock-test-deps: fail on a test requirement that isn't pinned
    #[arg(long)]
    frozen: bool,
    #[command(flatten)]
    cooldown: CooldownOpts,
    #[command(flatten)]
    index: IndexOpts,
    #[command(flatten)]
    cpanfile: CpanfileOpt,
    #[command(flatten)]
    output: OutputOpts,
    /// Test only the distributions with these modules
    #[arg(value_name = "MODULE")]
    modules: Vec<String>,
}

#[derive(Args)]
#[command(long_about = EXEC_LONG, after_long_help = EXEC_EXAMPLES, override_usage = "caravan exec [OPTIONS] [--] <COMMAND> [ARGS]...")]
struct ExecHelp {
    /// Run with FILE's install instead of the project cpanfile's
    #[arg(long, value_name = "FILE")]
    cpanfile: Option<String>,
    /// The command and its arguments
    #[arg(value_name = "COMMAND")]
    command: Vec<String>,
}

#[derive(Args)]
#[command(long_about = RUN_LONG, after_long_help = RUN_EXAMPLES, override_usage = "caravan run [OPTIONS] <SCRIPT | -e CODE | COMMAND> [ARGS]...")]
struct RunHelp {
    /// Add a module, as caravan add takes it: 'Plack>=1.0', Foo@./dir, Foo@git+URL#REF (repeat for more)
    #[arg(long, value_name = "MODULE")]
    with: Vec<String>,
    /// Check for newer versions of the script's modules
    #[arg(long)]
    refresh: bool,
    /// Install only what cpanfile.snapshot pins; never write or change it
    #[arg(long)]
    frozen: bool,
    /// Give the script its own modules, even in a project (for a #! line)
    #[arg(long)]
    script: bool,
    /// Also install the modules the script's use lines name (a best guess), in the script's own environment
    #[arg(long)]
    auto: bool,
    /// Write the guess into the script's =for cpanfile list and exit, without running it (with --auto)
    #[arg(long)]
    write: bool,
    /// With --auto, print the guess without installing anything, running the script or writing to it
    #[arg(long)]
    dry_run: bool,
    /// Run with FILE (and FILE.snapshot) instead of the project's cpanfile
    #[arg(long, value_name = "FILE")]
    cpanfile: Option<String>,
    #[command(flatten)]
    output: OutputOpts,
    /// The script, perl switches or command, and their arguments
    #[arg(id = "script_args", value_name = "ARGS")]
    args: Vec<String>,
}

#[derive(Subcommand)]
enum PerlHelp {
    /// List perls from Caravan, plenv, perlbrew and PATH
    #[command(visible_alias = "ls", long_about = PERL_LIST_LONG)]
    List {
        /// Also list the versions available for download
        #[arg(short, long)]
        available: bool,
    },
    /// Download a ready-to-use perl into ~/.caravan/perls
    #[command(long_about = PERL_INSTALL_LONG, after_long_help = PERL_INSTALL_EXAMPLES)]
    Install {
        /// Download and install it again
        #[arg(short = 'f', long)]
        reinstall: bool,
        /// Accept a change to a checksum recorded on first download
        #[arg(long, long_help = "Accept a change to a checksum recorded on first download. A published checksum must still match.")]
        no_verify: bool,
        /// A version such as 5.44 or 5.42.2 (default: CARAVAN_PERL, .perl-version, else the latest)
        version: Option<String>,
    },
    /// Print the path to the requested or pinned perl
    #[command(visible_alias = "which", long_about = PERL_FIND_LONG, after_long_help = "Examples:\n  caravan perl find               The pinned perl\n  caravan perl find 5.44          The newest installed 5.44")]
    Find {
        /// A version such as 5.44 (default: CARAVAN_PERL, else .perl-version)
        version: Option<String>,
    },
    /// Write .perl-version at the project root, or here
    #[command(long_about = PERL_PIN_LONG, after_long_help = PERL_PIN_EXAMPLES)]
    Pin {
        /// A version, `system` for the perl on PATH, or a path to a perl
        #[arg(required = true)]
        version: String,
    },
    /// Remove a perl that Caravan installed
    #[command(visible_alias = "remove", long_about = "Remove a perl Caravan installed, and name the tools that ran on it. plenv's and perlbrew's perls are theirs to remove.", after_long_help = "Examples:\n  caravan perl uninstall 5.42")]
    Uninstall {
        /// The version to remove
        #[arg(required = true)]
        version: String,
    },
}

/// The main CLI's clap command with the help of every command: what `-h`, `--help`,
/// `caravan help` and the man pages show
pub(crate) fn command() -> clap::Command {
    let mut cmd = crate::Cli::command();
    // the commands keep their order when mut_subcommand moves one to the end
    let names: Vec<String> = cmd.get_subcommands().map(|s| s.get_name().to_string()).collect();
    for (i, n) in names.iter().enumerate() {
        cmd = cmd.mut_subcommand(n, |sub| sub.display_order(i));
    }
    for name in OWN_PARSERS {
        cmd = cmd.mut_subcommand(*name, |sub| {
            // the arguments as they're passed on stay, out of sight, as a hidden option: a
            // trailing positional ahead of the documented ones is an invalid command, which
            // clap's debug assertions reject
            let sub = sub.mut_arg("args", |a| a.hide(true).trailing_var_arg(false).allow_hyphen_values(false).long("caravan-passed-args")).disable_help_flag(false);
            match *name {
                "add" => AddHelp::augment_args(sub),
                "remove" => RemoveHelp::augment_args(sub),
                "update" => UpdateHelp::augment_args(sub),
                "prune" => PruneHelp::augment_args(sub),
                "diff" => DiffHelp::augment_args(sub),
                "test-deps" => TestDepsHelp::augment_args(sub),
                "exec" => ExecHelp::augment_args(sub),
                "run" => RunHelp::augment_args(sub),
                "perl" => PerlHelp::augment_subcommands(sub.long_about(PERL_LONG).after_long_help(PERL_EXAMPLES)),
                _ => sub,
            }
        });
    }
    crate::fix_usage(cmd)
}

/// The command at `path` (`["lib", "install"]`; aliases too)
fn find<'a>(cmd: &'a mut clap::Command, path: &[&str]) -> Option<&'a mut clap::Command> {
    let mut c = cmd;
    for p in path {
        c = c.find_subcommand_mut(p)?;
    }
    Some(c)
}

/// The command's help: long for `--help` and `caravan help`, short for `-h`
pub(crate) fn render(path: &[&str], long: bool) -> String {
    let mut cmd = command();
    let Some(c) = find(&mut cmd, path) else { return String::new() };
    if long { c.render_long_help().to_string() } else { c.render_help().to_string() }
}

/// Print a command's help: short for `-h`, long (`long`) for `--help`
pub(crate) fn print(path: &[&str], long: bool) -> ExitCode {
    print!("{}", render(path, long));
    ExitCode::SUCCESS
}

/// Print the help that `args` ask for: long when they say --help, else short
pub(crate) fn print_for(path: &[&str], args: &[String]) -> ExitCode {
    print(path, args.iter().take_while(|a| *a != "--").any(|a| a == "--help"))
}

/// The command's usage line, as clap's errors show it: `Usage: caravan add [OPTIONS] <MODULE>...`
pub(crate) fn usage(path: &[&str]) -> String {
    let mut cmd = command();
    find(&mut cmd, path).map(|c| c.render_usage().to_string()).unwrap_or_default()
}

/// The command's option names (`--test`, `--dev`, ...), for a mistyped one's tip
pub(crate) fn options(path: &[&str]) -> Vec<String> {
    let mut cmd = command();
    let Some(c) = find(&mut cmd, path) else { return vec![] };
    let mut names = vec![];
    for a in c.get_arguments().filter(|a| !a.is_hide_set()) {
        names.extend(a.get_long().map(|l| format!("--{l}")));
        names.extend(a.get_visible_aliases().into_iter().flatten().map(|l| format!("--{l}")));
    }
    names
}

/// A usage error for an option the command at `path` doesn't take
pub(crate) fn unexpected(arg: &str, path: &[&str]) -> crate::UsageError {
    let known = options(path);
    crate::UsageError::unexpected(arg, &known.iter().map(String::as_str).collect::<Vec<_>>(), &usage(path))
}

/// A usage error for a command at `path` given none of the arguments it needs (`what`:
/// as its usage names them, `<MODULE>...`)
pub(crate) fn missing(what: &str, path: &[&str]) -> crate::UsageError {
    crate::UsageError::missing_required(what, &usage(path))
}

/// The main CLI's commands that have a man page: (path, man page name)
pub(crate) fn pages() -> Vec<(Vec<String>, String)> {
    fn walk(cmd: &clap::Command, path: &mut Vec<String>, out: &mut Vec<(Vec<String>, String)>) {
        out.push((path.clone(), page_name(path)));
        for sub in cmd.get_subcommands().filter(|s| has_page(s)) {
            path.push(sub.get_name().to_string());
            walk(sub, path, out);
            path.pop();
        }
    }
    let mut out = vec![];
    walk(&command(), &mut vec![], &mut out);
    out
}

/// `caravan-lib-install` for `["lib", "install"]`
fn page_name(path: &[String]) -> String {
    std::iter::once(crate::NAME.to_string()).chain(path.iter().cloned()).collect::<Vec<_>>().join("-")
}

/// A command with a man page of its own: not a hidden one, a front end or `help`
fn has_page(c: &clap::Command) -> bool {
    !c.is_hide_set() && !FRONT_ENDS.contains(&c.get_name()) && c.get_name() != "help"
}

/// `caravan help [CMD ...]`: the command's man page when it's installed and stdout is a
/// terminal, as `git help` opens one; else its long help, as `caravan CMD --help` prints it
pub(crate) fn help_main(words: &[String]) -> ExitCode {
    // `caravan help env`, `caravan help toml`: the settings pages, caravan-env(7) and
    // caravan-toml(5)
    if let [w, extra, ..] = words
        && (w == "env" || w == "toml")
    {
        return crate::UsageError::unexpected(extra, &[], &format!("Usage: {} help {w}", crate::NAME)).print();
    }
    if let [w] = words
        && let Some((section, doc)) = match w.as_str() {
            "env" => Some(("7", crate::reference::env_doc())),
            "toml" => Some(("5", crate::reference::toml_doc())),
            _ => None,
        }
    {
        let page = format!("{}-{w}", crate::NAME);
        if std::io::IsTerminal::is_terminal(&std::io::stdout()) && man_installed(section, &page) && std::process::Command::new("man").args([section, &page]).status().is_ok_and(|s| s.success()) {
            return ExitCode::SUCCESS;
        }
        print!("{}", doc.text());
        return ExitCode::SUCCESS;
    }
    let mut cmd = command();
    let mut path: Vec<String> = vec![];
    let mut c = &mut cmd;
    for w in words {
        // `caravan help install bogus`: install has no commands
        if c.get_subcommands().next().is_none() {
            return crate::UsageError::unexpected(w, &[], &format!("Usage: {} help [COMMAND]...", crate::NAME)).print();
        }
        let names: Vec<String> = c.get_subcommands().filter(|s| !s.is_hide_set()).map(|s| s.get_name().to_string()).collect();
        let usage = c.render_usage().to_string();
        let Some(sub) = c.find_subcommand_mut(w) else {
            return crate::UsageError::unrecognized_subcommand(w, &names.iter().map(String::as_str).collect::<Vec<_>>(), &usage).print();
        };
        path.push(sub.get_name().to_string());
        // a front end's help is its own short page
        if FRONT_ENDS.contains(&sub.get_name()) {
            print!("{}", front_end_help(sub.get_name()));
            return ExitCode::SUCCESS;
        }
        c = sub;
    }
    let page = page_name(&path);
    // a man page of section 1 only, and the help when man can't show it
    if std::io::IsTerminal::is_terminal(&std::io::stdout())
        && man_installed("1", &page)
        && std::process::Command::new("man").args(["1", &page]).status().is_ok_and(|s| s.success())
    {
        return ExitCode::SUCCESS;
    }
    let refs: Vec<&str> = path.iter().map(String::as_str).collect();
    print(&refs, true)
}

/// `man` finds the page in `section`
fn man_installed(section: &str, page: &str) -> bool {
    std::process::Command::new("man").args(["-w", section, page]).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).status().is_ok_and(|s| s.success())
}

/// `caravan generate man DIR`: the man pages, into DIR/man1, DIR/man5 and DIR/man7.
/// `caravan generate json`: the same reference as JSON on stdout, for the website
pub(crate) fn generate_main(args: &[String]) -> ExitCode {
    match args {
        [what, dir] if what == "man" => match generate_man(Path::new(dir)) {
            Ok(files) => {
                for f in files {
                    println!("{}", f.display());
                }
                ExitCode::SUCCESS
            }
            Err(e) => {
                crate::print_error(format!("can't write the man pages into {dir}: {e}"));
                ExitCode::from(1)
            }
        },
        [what] if what == "json" => {
            println!("{}", serde_json::to_string_pretty(&reference_json()).unwrap_or_default());
            ExitCode::SUCCESS
        }
        _ => {
            eprintln!("Usage: {} generate man DIR\n       {} generate json", crate::NAME, crate::NAME);
            ExitCode::from(2)
        }
    }
}

/// The man pages' content as JSON, for the website's command reference: every command
/// with a page, the aliases' help and the settings pages
pub(crate) fn reference_json() -> serde_json::Value {
    use serde_json::json;
    let text = |s: Option<&clap::builder::StyledStr>| s.map(|s| s.to_string());
    let mut root = command();
    let mut commands = vec![];
    for (path, name) in pages() {
        let refs: Vec<&str> = path.iter().map(String::as_str).collect();
        let Some(c) = find(&mut root, &refs) else { continue };
        let (mut arguments, mut options) = (vec![], vec![]);
        for a in c.get_arguments().filter(|a| !a.is_hide_set()) {
            let help = text(a.get_long_help().or(a.get_help())).unwrap_or_default();
            let takes = a.get_action().takes_values();
            let mut extra = vec![];
            let defaults: Vec<String> = a.get_default_values().iter().map(|v| v.to_string_lossy().into_owned()).collect();
            if takes && !a.is_hide_default_value_set() && !defaults.is_empty() {
                extra.push(format!("[default: {}]", defaults.join(", ")));
            }
            let possible: Vec<String> = a.get_possible_values().iter().filter(|v| !v.is_hide_set()).map(|v| v.get_name().to_string()).collect();
            if takes && !a.is_hide_possible_values_set() && !possible.is_empty() {
                extra.push(format!("[possible values: {}]", possible.join(", ")));
            }
            let values: Vec<String> = a.get_value_names().map(|v| v.iter().map(|n| n.to_string()).collect()).unwrap_or_else(|| vec![a.get_id().to_string().to_uppercase()]);
            let value = format!("<{}>", values.join("> <"));
            if a.is_positional() {
                let many = a.get_num_args().is_some_and(|r| r.max_values() > 1);
                arguments.push(json!({"name": format!("{value}{}", if many { "..." } else { "" }), "required": a.is_required_set(), "help": help, "extra": extra}));
                continue;
            }
            let mut flags: Vec<String> = a.get_short().into_iter().chain(a.get_visible_short_aliases().into_iter().flatten()).map(|s| format!("-{s}")).collect();
            flags.extend(a.get_long().into_iter().chain(a.get_visible_aliases().into_iter().flatten()).map(|l| format!("--{l}")));
            let id = a.get_long().map(String::from).unwrap_or_else(|| a.get_id().to_string());
            options.push(json!({"flags": flags, "value": takes.then_some(value), "id": id, "help": help, "extra": extra}));
        }
        let mut subs: Vec<&clap::Command> = c.get_subcommands().filter(|s| !s.is_hide_set() && s.get_name() != "help").collect();
        subs.sort_by_key(|s| s.get_display_order());
        let subcommands: Vec<serde_json::Value> = subs.iter().map(|s| json!({"name": s.get_name(), "about": text(s.get_about()), "page": has_page(s).then(|| format!("{name}-{}", s.get_name())), "aliases": s.get_visible_aliases().collect::<Vec<_>>()})).collect();
        // as the man page splits it: an after-help that starts "Examples:" is the examples
        let after = c.get_after_long_help().map(|a| without_pointer(&a.to_string()));
        let examples = after.as_deref().and_then(|a| a.strip_prefix("Examples:\n"));
        let notes = after.as_deref().filter(|a| !a.starts_with("Examples:\n"));
        commands.push(json!({
            "page": name,
            "path": path,
            "command": std::iter::once(crate::NAME.to_string()).chain(path.iter().cloned()).collect::<Vec<_>>().join(" "),
            "about": text(c.get_about()),
            "aliases": c.get_visible_aliases().collect::<Vec<_>>(),
            "usage": c.render_usage().to_string().trim_start_matches("Usage: ").trim_end(),
            "description": text(c.get_long_about().or(c.get_about())),
            "arguments": arguments,
            "options": options,
            "subcommands": subcommands,
            "examples": examples,
            "notes": notes,
            "parent": (!path.is_empty()).then(|| page_name(&path[..path.len() - 1])),
        }));
    }
    let aliases: Vec<serde_json::Value> = FRONT_ENDS.iter().map(|t| json!({"name": t, "help": front_end_help(t)})).collect();
    let settings: Vec<serde_json::Value> = [crate::reference::env_doc(), crate::reference::toml_doc()]
        .iter()
        .map(|p| {
            let (page, about) = p.name.split_once(" - ").unwrap_or((p.name, ""));
            json!({"page": page, "section": p.section, "about": about, "intro": p.intro, "entries": p.entries})
        })
        .collect();
    json!({"version": env!("CARGO_PKG_VERSION"), "commands": commands, "aliases": aliases, "settings": settings})
}

/// Write every man page under `dir` (man1/, man5/, man7/), returning their paths
pub(crate) fn generate_man(dir: &Path) -> std::io::Result<Vec<std::path::PathBuf>> {
    let mut files = vec![];
    for sec in ["man1", "man5", "man7"] {
        std::fs::create_dir_all(dir.join(sec))?;
    }
    for (path, name) in pages() {
        let f = dir.join("man1").join(format!("{name}.1"));
        std::fs::write(&f, man_page(&path.iter().map(String::as_str).collect::<Vec<_>>()))?;
        files.push(f);
    }
    for (f, text) in [(dir.join("man5").join(format!("{}-toml.5", crate::NAME)), crate::reference::toml_page()), (dir.join("man7").join(format!("{}-env.7", crate::NAME)), crate::reference::env_page())] {
        std::fs::write(&f, text)?;
        files.push(f);
    }
    Ok(files)
}

/// The man page of the command at `path`, in roff
pub(crate) fn man_page(path: &[&str]) -> String {
    use clap_mangen::roff::{bold, roman, Roff};
    let mut root = command();
    let version = root.get_version().unwrap_or_default().to_string();
    let Some(c) = find(&mut root, path) else { return String::new() };
    // an option -h leaves out keeps its help in the man page (clap_mangen shows only a
    // long help for it)
    let c = c.clone().mut_args(|a| match (a.is_hide_short_help_set(), a.get_long_help().is_none(), a.get_help().cloned()) {
        (true, true, Some(h)) => a.long_help(h),
        _ => a,
    });
    let name = page_name(&path.iter().map(|s| s.to_string()).collect::<Vec<_>>());
    let man = clap_mangen::Man::new(c.clone()).title(name.to_uppercase()).source(format!("{} {version}", crate::NAME)).manual("Caravan manual");
    let mut out: Vec<u8> = title_line(&name.to_uppercase(), "1").into_bytes();
    let mut roff = Roff::new();
    roff.control("SH", ["NAME"]);
    roff.text([roman(format!("{name} - {}", c.get_about().map(|a| a.to_string()).unwrap_or_default()))]);
    out.extend(roff.to_roff().into_bytes());
    let _ = man.render_synopsis_section(&mut out);
    let mut roff = Roff::new();
    roff.control("SH", ["DESCRIPTION"]);
    text_to_roff(&mut roff, &c.get_long_about().or(c.get_about()).map(|a| a.to_string()).unwrap_or_default());
    out.extend(roff.to_roff().into_bytes());
    if c.get_arguments().any(|a| !a.is_hide_set()) {
        let _ = man.render_options_section(&mut out);
    }
    let mut roff = Roff::new();
    let mut subs: Vec<&clap::Command> = c.get_subcommands().filter(|s| !s.is_hide_set() && s.get_name() != "help").collect();
    subs.sort_by_key(|s| s.get_display_order());
    if !subs.is_empty() {
        roff.control("SH", ["COMMANDS"]);
        for s in &subs {
            roff.control("TP", []);
            if has_page(s) {
                roff.text([bold(format!("{name}-{}", s.get_name())), roman("(1)")]);
            } else {
                roff.text([bold(format!("{} {}", crate::NAME, s.get_name()))]);
            }
            roff.text([roman(s.get_about().map(|a| a.to_string()).unwrap_or_default())]);
        }
    }
    if let Some(after) = c.get_after_long_help() {
        let after = without_pointer(&after.to_string());
        match after.strip_prefix("Examples:\n") {
            Some(ex) => {
                roff.control("SH", ["EXAMPLES"]);
                text_to_roff(&mut roff, ex);
            }
            None => {
                roff.control("SH", ["NOTES"]);
                text_to_roff(&mut roff, &after);
            }
        }
    }
    roff.control("SH", ["SEE ALSO"]);
    let mut see: Vec<String> = vec![];
    if path.is_empty() {
        let mut top: Vec<(usize, String)> = c.get_subcommands().filter(|s| has_page(s)).map(|s| (s.get_display_order(), format!("{}-{}(1)", crate::NAME, s.get_name()))).collect();
        top.sort();
        see.extend(top.into_iter().map(|(_, n)| n));
    } else {
        let parent: Vec<String> = path[..path.len() - 1].iter().map(|s| s.to_string()).collect();
        see.push(format!("{}(1)", page_name(&parent)));
    }
    see.push(format!("{}-toml(5)", crate::NAME));
    see.push(format!("{}-env(7)", crate::NAME));
    roff.text([roman(see.join(", "))]);
    copyright_sections(&mut roff);
    out.extend(roff.to_roff().into_bytes());
    String::from_utf8_lossy(&out).into_owned()
}

/// The man pages' AUTHOR and COPYRIGHT sections, from Cargo.toml's authors and license
pub(crate) fn copyright_sections(roff: &mut clap_mangen::roff::Roff) {
    use clap_mangen::roff::roman;
    roff.control("SH", ["AUTHOR"]);
    roff.text([roman(env!("CARGO_PKG_AUTHORS").replace(':', ", "))]);
    roff.control("SH", ["COPYRIGHT"]);
    roff.text([roman(COPYRIGHT)]);
}

/// The copyright notice of the man pages and `caravan --version`'s long form
pub(crate) const COPYRIGHT: &str = "Copyright (c) 2026 Tatsuhiko Miyagawa. Licensed under either of the MIT License or the Apache License, Version 2.0, at your option.";

/// A man page's `.TH` line (after the definition of `\\*(Aq`), with an empty date (roff
/// leaves an empty argument out, which would shift the source into the date's place)
pub(crate) fn title_line(title: &str, section: &str) -> String {
    // `\*(Aq`, the apostrophe roff writes, as groff and other roffs show it
    let aq = ".ie \\n(.g .ds Aq \\(aq\n.el .ds Aq '\n";
    format!("{aq}.TH {title} {section} \"\" \"{} {}\" \"Caravan manual\"\n", crate::NAME, env!("CARGO_PKG_VERSION"))
}

/// Help text as roff: paragraphs reflow, and indented lines (examples, lists) stay as written
pub(crate) fn text_to_roff(roff: &mut clap_mangen::roff::Roff, text: &str) {
    use clap_mangen::roff::roman;
    fn flush(roff: &mut clap_mangen::roff::Roff, block: &mut Vec<String>) {
        if block.is_empty() {
            return;
        }
        roff.control("RS", ["4"]);
        roff.control("nf", []);
        for l in block.iter() {
            roff.text([roman(l.as_str())]);
        }
        roff.control("fi", []);
        roff.control("RE", []);
        block.clear();
    }
    let mut block: Vec<String> = vec![];
    for line in text.lines() {
        if let Some(l) = line.strip_prefix("  ") {
            block.push(l.to_string());
        } else if line.trim().is_empty() {
            flush(roff, &mut block);
            roff.control("PP", []);
        } else {
            flush(roff, &mut block);
            roff.text([roman(line)]);
        }
    }
    flush(roff, &mut block);
}

/// An alias's help (`caravan cpanm --help`, `caravan help carton`): what it keeps and the
/// main-CLI command each becomes. The four pages are here, in one place.
pub(crate) fn front_end_help(tool: &str) -> &'static str {
    match tool {
        "cpanm" => CPANM_HELP,
        "cpm" => CPM_HELP,
        "carton" => CARTON_HELP,
        _ => CARMEL_HELP,
    }
}

const CPANM_HELP: &str = "caravan cpanm - a cpanm alias (caravan cpanm, or caravan run as cpanm)

Usage: caravan cpanm [options] Module [...]

Runs the main CLI's command for a few common cpanm commands. The output and the
exit status are Caravan's.

  cpanm Plack                  caravan lib install -t Plack (tests run, as cpanm runs them)
  cpanm -n Plack               caravan lib install Plack
  cpanm -L DIR / -l DIR Plack  caravan lib install -L DIR / -l DIR Plack
  cpanm Plack@1.0 Plack~1.0    caravan lib install Plack@1.0 'Plack>=1.0'
  cpanm -f Plack               caravan lib install --reinstall -t -f Plack
  cpanm --reinstall Plack      caravan lib install --reinstall -t Plack
  cpanm --mirror URL           -i URL (with --mirror-only, or -M / --from URL: --default-index URL)
  cpanm (no -v or -q)          -v: each dist's steps, as cpanm shows them (this and
                               the next row go with every command above)
  cpanm -q / -v                no -q: what's up to date and the summary / -vv
  cpanm --installdeps .        caravan lib installdeps -t . (the cpanfile's requirements,
                               else MYMETA's after Makefile.PL or Build.PL; -n, -f,
                               -l DIR, -L DIR as above; --with-develop, --cpanfile FILE)
  --perl, -j, --cooldown, --cooldown-exempt, --dev, --pp, --with-feature,
  --with-all-features, --with-recommends, --with-suggests: caravan lib install's
  and caravan lib installdeps'

Targets: modules, PAUSE paths (AUTHOR/Dist-1.0.tar.gz), paths, archive URLs and git URLs
(URL.git@REF is git+URL#REF). A bare word is a module even when a file has its
name. PERL_CPANM_OPT is read, and with no targets they're read from stdin
(cpan-outdated -p | caravan cpanm). If Caravan reuses a build from
~/.caravan/builds/, it doesn't run its tests again. Any other option is refused
(exit 2) with what to use instead.";

const CPM_HELP: &str = "caravan cpm - a cpm alias (caravan cpm, or caravan run as cpm)

Usage: caravan cpm install [options] [module ...]

Runs the main CLI's command for cpm install. The output and the exit status are
Caravan's.

  cpm install Plack            caravan lib install -L local Plack
  cpm install -L DIR Plack     caravan lib install -L DIR Plack
  cpm install -g Plack         caravan lib install Plack (the perl's site library)
  cpm install                  caravan lib installdeps -L local (the cpanfile's
                               requirements, else MYMETA's after Makefile.PL or
                               Build.PL; -L DIR and -g as above)
  --cpanfile FILE              caravan lib installdeps --cpanfile FILE
  -w N / --test / --mirror URL -j N / -t / -i URL
  --with-develop               caravan lib installdeps --with-develop (without
                               modules; --with-test is accepted: the test
                               requirements are installed anyway)
  -v / --verbose               -v: each dist's steps
  --perl, --cooldown, --cooldown-exempt, --feature, --pp,
  --show-build-log-on-failure: caravan lib install's (--pp is --pure-perl,
  the last --show-logs)

Any other option is refused (exit 2) with what to use instead.
";

const CARTON_HELP: &str = "caravan carton - a Carton alias (caravan carton, or caravan run as carton)

Usage: caravan carton <command>

Runs the main CLI's command for Carton's commands. The output and the exit
status are Caravan's.

  carton install               caravan install --local
  carton install --deployment  caravan install --frozen --local
  carton exec CMD              caravan exec -- CMD
  carton list / tree           caravan list / caravan tree
  carton show MODULE           caravan info MODULE
  carton bundle                caravan package

--cpanfile FILE (install) and PERL_CARTON_CPANFILE are --cpanfile FILE. carton
update is refused: it would rewrite cpanfile.snapshot by Caravan's rules, so run
caravan update. carton check and install --cached are refused too: Caravan has
no check that installs nothing, and Caravan's --cached is offline (caravan
install --cached --local), while Carton falls back to CPAN for what
vendor/cache lacks. Other commands and options are refused (exit 2) with
what to use instead.

Carton installs every feature: to do the same, pass --all-features. To copy the
test and develop modules into local/ too, as Carton does, add --with-test
--with-develop to caravan install --local.";

const CARMEL_HELP: &str = "caravan carmel - a Carmel alias (caravan carmel, or caravan run as carmel)

Usage: caravan carmel <command>

Runs the main CLI's command for Carmel's commands. The output and the exit
status are Caravan's.

  carmel install               caravan install
  carmel exec / run CMD        caravan exec -- CMD
  carmel rollout               caravan install --frozen --local --with-test --with-develop
  carmel list / tree / diff    caravan list / caravan tree / caravan diff
  carmel show / info MODULE    caravan info MODULE
  carmel look MODULE           caravan look MODULE
  carmel package               caravan package

PERL_CARMEL_CPANFILE is --cpanfile FILE. carmel update is refused: it would
rewrite cpanfile.snapshot by Caravan's rules, so run caravan update. Other
commands and options are refused (exit 2) with what to use instead.

carmel rollout also copied the modules your dependencies need to configure and
build into local/. Caravan leaves those out.";

// The long help: what `--help`, `caravan help CMD` and the man pages say beyond the summary.
// Plain English, short sentences. The `*_EXAMPLES` texts start with "Examples:" and become
// the man page's EXAMPLES section.

pub(crate) const CARAVAN_LONG: &str = "Install CPAN modules and manage Perl projects and perl versions.

A project is a directory with a cpanfile. Caravan installs its modules at the
versions in cpanfile.snapshot, and all projects share the builds in Caravan's
build cache (~/.caravan/builds/ by default). Project commands look for a
cpanfile here or in a parent directory, up to the Git root; --cpanfile FILE
(or CARAVAN_CPANFILE) names another.

The commands that install (install, add, remove, update, prune, test-deps, run,
lib install) take -q (quiet) and -v / -vv (verbose), before or after the command
name: caravan -q install. lib look takes -v.
For existing scripts, you can symlink cpanm, cpm, carton or carmel to caravan.

Caravan writes each run's build logs to ~/.caravan/work/<run>/: build.log for
the run, and a log for each distribution it builds, such as DBD-SQLite-1.76.log.
If a build fails, the error names that distribution's log. To keep the logs
somewhere else, such as a directory CI uploads, set CARAVAN_LOG_DIR.

Run caravan help COMMAND, or man caravan-COMMAND, for each command's options, and
caravan help env or caravan help toml for the settings.";

pub(crate) const CARAVAN_EXAMPLES: &str = "Examples:
  caravan add Plack                Start a project, install Plack and record its version
  caravan init --perl 5.44         Create a cpanfile and pin perl 5.44
  caravan run app.pl               Run a script with the project's perl and modules
  caravan exec -- plackup          Run a command with the same perl and modules
  caravan install                  Install the snapshot's versions after a checkout
  caravan update Plack             Get the newest Plack the cpanfile allows
  caravan tree --invert URI        See which modules require URI
  caravan install --frozen --local
                                Deploy: put the snapshot's versions into local/
  caravan lib install Plack        Install Plack into the perl on PATH, without a project
  caravan tool install App::Ack    Put ack on your PATH, with modules of its own

  caravan add Perl::Tidy           Use Perl::Tidy in this project
  caravan lib install Perl::Tidy   `use Perl::Tidy` (and run perltidy) outside a project
  caravan tool install Perl::Tidy  Run perltidy anywhere, with modules of its own

  caravan perl install 5.44        Download a ready-to-use perl
  caravan cpanm -nL mylib Plack    Install with cpanm's options (caravan cpm: cpm's)

Coding agent? Run caravan skill, unless its skill is already loaded.";

/// caravan --help's examples without the line for coding agents, which the man page and the
/// website leave out: it's for an agent that runs caravan --help
fn without_pointer(after: &str) -> String {
    after.strip_suffix(&format!("\n\n{AGENT_POINTER}")).unwrap_or(after).to_string()
}

/// The last line of caravan -h, as of caravan --help
pub(crate) const AGENT_POINTER: &str = "Coding agent? Run caravan skill, unless its skill is already loaded.";

pub(crate) const SKILL_LONG: &str = "Print the skill file that tells coding agents how to use Caravan.

A skill is a SKILL.md file that Claude Code, Codex and other coding agents read
to learn a tool: when to use it, its rules and its common commands. caravan
skill prints Caravan's, for the version you run, with the list of its commands.

caravan skill install puts a short SKILL.md where the agents look for skills,
~/.claude/skills/caravan and ~/.agents/skills/caravan, so they can load it when
a task needs Caravan. That file tells the agent to run caravan skill for the
rest, so when you update Caravan, the agents get the new version's skill
without installing it again.";

pub(crate) const SKILL_EXAMPLES: &str = "Examples:
  caravan skill                      Print the skill
  caravan skill install              For your agents in every project
  caravan skill install --project    For this project only";

pub(crate) const SKILL_INSTALL_LONG: &str = "Point Claude Code, Codex and other coding agents at Caravan's skill.

caravan skill install writes a short SKILL.md into ~/.claude/skills/caravan for
Claude Code, and into ~/.agents/skills/caravan for Codex and the other agents
that read ~/.agents/skills. If you set CLAUDE_CONFIG_DIR, Caravan writes Claude
Code's under $CLAUDE_CONFIG_DIR/skills/caravan instead. The file tells the
agent to run caravan skill and follow what it prints, so it stays right when
you update Caravan.

If you pass --project, Caravan writes them into .claude/skills/caravan and
.agents/skills/caravan next to the project's cpanfile instead, for everyone
who works on the project. Commit them if you want your team's agents to use
them. An agent finds them when it works in that directory.

If a caravan skill is already there and caravan skill install didn't write it,
Caravan stops and changes nothing, unless you pass --force. When one of them is
a symbolic link, Caravan writes the file it points to. When you run caravan
skill install again, Caravan updates the files it wrote.";

pub(crate) const SKILL_INSTALL_EXAMPLES: &str = "Examples:
  caravan skill install
  caravan skill install --project";

pub(crate) const VERSION_LONG: &str = "Print caravan's version, the same as caravan --version (or -V): the
program's name and its version number.";

pub(crate) const INIT_LONG: &str = "Create an empty cpanfile in the current directory.

Without --perl, the project uses the perl on your PATH and no .perl-version is
written. caravan init never overwrites an existing cpanfile or .perl-version. At the Git root it
adds .caravan/ and local/ to .gitignore.

caravan add also starts a project, at a Git root or in an empty directory.
Inside another project (a cpanfile above, up to the Git root), caravan init
refuses unless --force: the new cpanfile would hide that one from Caravan
commands run here.";

pub(crate) const INIT_EXAMPLES: &str = "Examples:
  caravan init
  caravan init --perl 5.44   Also pin perl 5.44 in .perl-version, downloading it if needed";

pub(crate) const INSTALL_LONG: &str = "Install the modules in the cpanfile, at the versions in cpanfile.snapshot.

Caravan keeps the versions that still fit the cpanfile and writes the snapshot
when it needs to. Use caravan add to add a module and caravan update to get
newer versions. Builds come from Caravan's build cache when they're there.
caravan install doesn't run dependencies' tests; caravan test-deps runs their
suites. With lock-test-deps = true in caravan.toml, the snapshot also pins what
those tests need (--frozen doesn't build it).

Commit cpanfile, cpanfile.snapshot and cpanfile.snapshot.sha256 (the archives'
checksums), and .perl-version if you pin a perl. Caravan checks the archives it
downloads, and the builds it reuses, against cpanfile.snapshot.sha256. The
checksums are in a file of their own so that Carton and Carmel can still read
cpanfile.snapshot.

Before Caravan first records a public CPAN archive's checksum, it compares the
archive with the author's CHECKSUMS file on www.cpan.org, and stops if the
checksum is different. This finds damaged downloads and bad mirrors. If
www.cpan.org itself is compromised, both files could be changed. To protect
against that too, set verify-pause-signatures = true in caravan.toml. Caravan
then also verifies PAUSE's signature on CHECKSUMS (see caravan-toml(5)).

If an error names a signing key this Caravan doesn't know, it may be PAUSE's new
key, or www.cpan.org may be compromised. Update Caravan and try again. If that
doesn't help, check the CHECKSUMS file of the archive's author with gpg:

  gpg --keyserver hkps://keyserver.ubuntu.com --recv-keys 2E66557AB97C19C791AF8E20328DA867450F89EC
  curl -O https://www.cpan.org/authors/id/M/MI/MIYAGAWA/CHECKSUMS
  gpg --verify CHECKSUMS

PAUSE signed the file if gpg says \"Good signature\" and shows the primary key's
fingerprint, the long number in the first command. gpg also warns that the key
isn't certified, which is normal. You can then set
CARAVAN_VERIFY_PAUSE_SIGNATURES=0 for that install. If gpg says anything else,
don't install the archive.

One cpanfile.snapshot works on macOS and Linux. If the cpanfile has
requirements for one OS only (if ($^O eq 'linux')), run caravan install on that
OS too and commit the pins it adds. Installs and updates on other systems keep
them. When new requirements for that OS appear, run it there again.

The same goes for a module that a dependency requires only on some systems,
such as Mozilla::CA, which IO::Socket::SSL requires on macOS. Once a Mac has
pinned it, installs and updates on Linux keep the pin, even when IO::Socket::SSL
moves to a new release. Caravan can't tell such a pin from one that nothing
needs any more. To drop the stale ones, run caravan prune, then caravan install
on each other OS, and commit the snapshot.

--frozen installs the snapshot's versions, for CI and deploys. It never changes
or writes the snapshot. It fails if there's no snapshot, or if the
cpanfile needs something the snapshot doesn't have. Without
cpanfile.snapshot.sha256 it warns and doesn't check the archives; with indexes
besides the default one, it needs every archive's checksum there, and fails
instead.

--cached takes the CPAN archives only from vendor/cache, which caravan package
writes, and downloads none from CPAN. Local, URL and Git sources still come from
where the cpanfile says.

--local also copies the project's modules into local/, next to the cpanfile, so
the app runs without Caravan (perl -Ilocal/lib/perl5). It copies the runtime
requirements of the selected features and what they need at run time.
--with-test and --with-develop add the test and develop requirements. They
aren't remembered: a later caravan install copies the runtime requirements
again. Later installs keep local/ up to date.

local/ is Caravan's. When its modules change, Caravan replaces local/lib/perl5
as a whole, so files you add there by hand are lost. Files next to lib/, bin/
and man/ are kept. Once Caravan has filled local/, files you add in local/bin or
local/man are kept too. Caravan takes over a local/ that cpanm -L, Carton or
Carmel filled, but refuses one with files no
installer put there, such as your own lib/App.pm. To install modules into
another directory, use caravan lib install -L DIR. If replacing local/lib/perl5
fails, Caravan puts the old copy back.

To run plain perl with the build cache and without local/, run
perl -I.caravan -MCaravan::Setup app.pl, with the perl the project installed
with.

A cpanfile url to a local directory is built again when a file in it changes
(touch one to force it), and one to an archive file when the file changes. An
HTTPS archive is built once for each URL: give a changed archive a new URL. A
Git source is built at the commit cpanfile.snapshot records, even after its
branch moves on; caravan update MODULE takes the branch's new commit.

The snapshot covers all features. Only the ones you select go on @INC.

The snapshot is for every perl from the cpanfile's requires 'perl' up. If
perl's own copy of a dual-life module is too old for the cpanfile, Caravan pins
the module from CPAN: requires 'Carp', '1.50' with requires 'perl', '5.024'
pins Carp-1.50, as perl 5.24's Carp is 1.40. On a perl whose own copy is newer,
caravan install uses that copy and says so (Using core Carp 1.54 (perl 5.44.0)
in place of the pinned Carp-1.50). The snapshot keeps the pin.

Caravan skips the cpanfile's recommends and suggests, and names them after the
install. To install those modules, change the lines to requires. If they're
optional, put the requires lines in a feature.

--pure-perl builds every distribution without a C compiler, for a host with no
compiler or a fatpacked script. If a distribution compiles XS anyway (it has
no pure-Perl fallback), it installs as it is, with a warning that names the
compiled extension. caravan add, update,
prune, remove and run keep the choice; a plain caravan install goes back to
caravan.toml's pure-perl (or CARAVAN_PURE_PERL). Caravan builds with
PUREPERL_ONLY=1 (or --pureperl-only for Build.PL) and keeps those builds apart,
in ~/.caravan/builds/<perl>-<arch>-pp/.

If you pass --cpanfile FILE, you can keep a second set of modules in the same
directory, such as one for a background worker. Caravan writes FILE.snapshot
for it, keeps a separate install, and shares the build cache. Pass the same
--cpanfile to caravan exec and run:

  caravan install --cpanfile cpanfile.worker
  caravan exec --cpanfile cpanfile.worker -- perl worker.pl

To use one for every project command in a shell or a CI job, such as a
cpanfile for each OS, export CARAVAN_CPANFILE instead. If you pass --cpanfile,
it wins. When the cpanfile comes from the variable, Caravan says which one it
uses when it installs or changes the project. Export an absolute path, so that
commands work from a subdirectory too (see caravan-env(7)):

  export CARAVAN_CPANFILE=\"$PWD/cpanfile.worker\"
  caravan install
  caravan exec -- perl worker.pl

To give one distribution build flags, add configure_args or env to its requires
line in the cpanfile. Caravan also applies CPAN.pm distroprefs (YAML) from
vendor/prefs and from CARAVAN_DISTROPREFS. If a build fails with Caravan but
works with cpanm, run caravan install --show-logs, or
CARAVAN_DISABLE=all caravan install -j 1 -v.

A caravan.toml next to the cpanfile can set defaults for features, the cooldown
and other settings (see caravan-toml(5)). Environment variables override it (see
caravan-env(7)), and the command line overrides both.";

pub(crate) const INSTALL_EXAMPLES: &str = "Examples:
  caravan install                              After a checkout
  caravan install --frozen                     In CI: exactly the snapshot's versions
  caravan install --frozen --local             Deploy: put them into local/
  caravan install --frozen --cached --local    The same, from caravan package's archives";

pub(crate) const ADD_LONG: &str = "Add requirements to the cpanfile, install them and update cpanfile.snapshot.

By default Caravan writes a runtime requirement. Adding a module again replaces
its requirement in the same section. If the install fails, Caravan puts the
cpanfile back as it was. Project installs use only runtime, test and develop
requirements: a module listed only under build or configure stays out of the
install and the snapshot.

Here --test names the test section. caravan add doesn't run dependencies' tests:
caravan test-deps runs their suites.

With no project, caravan add starts one here when this directory is a Git root
or empty (dotfiles count; never in $HOME). It creates the cpanfile and, at a Git
root, adds local/ and .caravan/ to .gitignore. If the add fails, it removes what
it created. Elsewhere, run caravan init first.

To take a module from somewhere other than the index, write MODULE@SOURCE. The
SOURCE is a local directory or archive written as a path (./x, ../x, /x, ~/x),
dist:AUTHOR/FILE for a CPAN release by PAUSE author ID, an http(s) archive URL,
or git+URL[#REF] for a Git repository (git+https://, git+ssh://, git+file://,
git+git@host:path). The module is required, and Caravan warns when the source
doesn't seem to provide it. A local path is written relative to the cpanfile.

caravan add and caravan remove edit plain one-line requirements. For any other
line, they name it for you to change by hand.

cpanm looks at the disk to decide what an argument is. Caravan never does, so
an argument means the same in every directory, whether or not a file of that
name exists. A bare word is a module: lib
is the lib pragma even with a lib/ directory here. Foo/Bar.pm is the module
Foo::Bar, as perl names its file (Foo/Bar.pm@1.0 and Foo/Bar.pm@./fork work
too), and caravan add writes Foo::Bar. A local
source must be written as a path. If you write vendor/Foo-1.0.tar.gz, Caravan
stops and suggests ./vendor/Foo-1.0.tar.gz; for AUTHOR/Foo-1.0.tar.gz it also
suggests dist:AUTHOR/Foo-1.0.tar.gz. For lib/Foo/Bar.pm or ./Foo/Bar.pm, it
suggests Foo::Bar. A path is a file name, not a URL: %20 in it is literal.

In the cpanfile, the sources are options of requires. A file: URL is relative
to the cpanfile:

  requires 'Plack', dist => 'MIYAGAWA/Plack-1.0051.tar.gz';
  requires 'Plack', url => 'file:patches/Plack-1.0057-patched.tar.gz';
  requires 'Plack', url => 'file:../my-fork';
  requires 'Plack', url => 'https://example.org/Plack-1.0057.tar.gz';
  requires 'Plack', git => 'https://github.com/me/Plack.git', ref => 'my-branch';

Caravan records the Git commit it used in cpanfile.snapshot, so --frozen builds
that commit everywhere, and caravan update MODULE moves it to the ref's latest
commit.

-i URL also saves the index in caravan.toml as an [[index]], named after its
host.";

pub(crate) const ADD_EXAMPLES: &str = "Examples:
  caravan add Plack                       Require any version
  caravan add Try::Tiny@0.30              Require exactly 0.30
  caravan add 'Plack>=1.0,<2'             Require at least 1.0 and less than 2
                                          (quote < and > for the shell)
  caravan add --test Test::Fatal          Add a test requirement
  caravan add Foo@./patches/Foo-1.0.tar.gz    A local archive that provides Foo
  caravan add Foo@../my-foo                   A local directory
  caravan add Foo@dist:AUTHOR/Foo-1.0.tar.gz  A CPAN release by PAUSE author ID
  caravan add Foo@https://example.org/Foo-1.0.tar.gz  An archive URL
  caravan add Foo@git+https://github.com/me/foo.git#v1";

pub(crate) const REMOVE_LONG: &str = "Remove requirements from the cpanfile, reinstall the project and update cpanfile.snapshot.

Caravan removes the modules' requires, recommends and suggests lines from every
section of the cpanfile. If another dependency still needs a module, it stays
in the snapshot. If the install fails, Caravan puts the cpanfile back as it was.";

pub(crate) const UPDATE_LONG: &str = "Install the newest versions the cpanfile allows and record them in cpanfile.snapshot.

With module names, Caravan updates those modules and the dependencies that need
to change. If your perl's own copy satisfies a module, it stays with that copy;
name the module to take the CPAN release. Foo@VERSION takes that exact version, a
developer (TRIAL) release too. A Git source takes its branch's new commit. To
change a requirement, use caravan add 'Foo>=2'.

cpanfile.snapshot keeps the pins that another OS needs, such as a module that a
dependency requires only on macOS, though this machine doesn't install them.
Caravan can't tell those from pins that nothing needs any more, so a stale pin
stays until you run caravan prune.

caravan update also checks the new versions for security advisories (see caravan
audit).";

pub(crate) const UPDATE_EXAMPLES: &str = "Examples:
  caravan update               Update all dependencies
  caravan update Plack         Update Plack and the dependencies that need to change
  caravan update Plack@1.0051  Take exactly Plack 1.0051
  caravan update --cooldown 3d --cooldown-exempt Plack Plack
                               Take a new Plack, but hold its dependencies back
  caravan diff                 Review the changes since the last commit";

pub(crate) const PRUNE_LONG: &str = "Drop the pins in cpanfile.snapshot that this machine doesn't need, and install the project.

cpanfile.snapshot keeps the pins that another OS needs, such as a module that a
dependency requires only on macOS, though this machine doesn't install them.
Caravan can't tell those from pins that nothing needs any more, such as those
of a removed dependency, so caravan install and caravan update keep them both.
caravan prune drops them, stale ones and another OS's alike. Like caravan
install, it keeps the other pins at their versions if the cpanfile allows them.
With lock-test-deps, it also drops the test-only pins that this machine's tests
don't need.

It keeps what the cpanfile requires on macOS, Linux and Windows (its $^O
branches), and a pin whose module your perl has its own copy of. After it, run
caravan install on each other OS and commit cpanfile.snapshot.";

pub(crate) const PRUNE_EXAMPLES: &str = "Examples:
  caravan prune                Drop the pins this machine doesn't need
  caravan diff                 Review what it dropped";

pub(crate) const DIFF_LONG: &str = "Compare cpanfile.snapshot with the last Git commit, or two snapshots, and read what changed.

caravan diff lists the distributions that changed, the security advisories that
changed, and what's new in each updated distribution's changelog. If a new
release's uploader (its PAUSE ID) isn't the old release's, the line names both.";

pub(crate) const DIFF_EXAMPLES: &str = "Examples:
  caravan diff                          Compare with the last Git commit (HEAD)
  caravan diff v1.0                     Compare with the snapshot at a commit or tag
  caravan diff old.snapshot new.snapshot
  caravan diff --code=Plack,URI         The source changes of these modules' distributions";

pub(crate) const TEST_DEPS_LONG: &str = "Run the test suites of the project's dependencies.

caravan install doesn't run them: this command does, for the cpanfile's
requirements (the selected features') and what they depend on, including the
builds Caravan reused from its cache. Each suite runs
with the project's versions of its dependencies.

The modules only the tests need are resolved for the run, against the project's
versions, and cpanfile.snapshot isn't written. If a test requirement needs
another release of a module the project pins, that's an error.

If you set lock-test-deps = true under [install] in caravan.toml, caravan
install and caravan update pin those modules in cpanfile.snapshot, and the suites run with
that locked set. caravan test-deps then installs first when the project is out
of date, as caravan run does, and pins what's missing. --frozen doesn't write:
it builds what the snapshot pins for the tests, and fails on a test requirement
it doesn't pin. caravan install --frozen leaves the test-only modules out, so
deploys don't build them.

If you set lock-test-deps, Caravan pins one version of each module. If a test
requirement needs a newer version, Caravan raises the pin. If it conflicts with
another requirement, the install fails. The test-only modules stay off @INC for
caravan exec and caravan run, and out of local/. If only another OS's tests
need a pin, caravan install and caravan update keep it; caravan prune drops it,
and that OS's next install adds it again. When you turn the setting off, the
next caravan install drops the test-only pins.

A suite that prints nothing for 30 minutes is stopped: caravan.toml's
test-timeout sets another limit, and --timeout one for this run. Set either to 0
for no limit.";

pub(crate) const TEST_DEPS_EXAMPLES: &str = "Examples:
  caravan test-deps                    Test every dependency that has a test suite
  caravan test-deps -j 2 Plack URI     Test just these distributions
  caravan test-deps --frozen           In CI, with lock-test-deps: the pinned set";

pub(crate) const LIST_LONG: &str = "List the project's distributions by main module and version.

caravan list --outdated shows newer releases, whether caravan update can install
them, and which requirement or release date holds one back. It exits with status
1 if a newer release is available. --dev adds newer developer releases, which
don't change the exit status.";

pub(crate) const AUDIT_LONG: &str = "Check cpanfile.snapshot for known security issues.

Caravan checks the CPAN Security Group's advisories, downloading them again when
they've changed. It exits with status 1 if any issues remain. --short prints one
line for each affected distribution: how many advisories it has, by severity.
caravan audit fix installs the releases that fix them, and caravan audit ack
acknowledges the ones that don't apply. The index and cooldown options are for
caravan audit fix.

If caravan.toml has verify-pause-signatures = true, Caravan also checks the
checksums in cpanfile.snapshot.sha256 against PAUSE's signed CHECKSUMS files. It
exits with status 1 if one is wrong or isn't signed, or if the release was
deleted from CPAN. It lists the ones it can't check, for example when
www.cpan.org can't be reached. caravan audit fix and ack leave this check out.

caravan update and caravan list --outdated check advisories too, and caravan
diff reads the cached copy. Set CARAVAN_NO_AUDIT=1 to turn those checks off;
caravan audit still runs. An [[audit.ignore]] entry in caravan.toml (id, reason,
until) acknowledges one advisory (see caravan-toml(5)); caravan audit ack adds
them.";

pub(crate) const AUDIT_FIX_LONG: &str = "Install the releases that fix the snapshot's advisories, as the cpanfile allows.

caravan audit fix updates each affected distribution whose newer release fixes
an advisory, within the cpanfile's requirements and the cooldown. --force also
changes a cpanfile requirement that keeps a fix out. It leaves out the
advisories caravan.toml acknowledges, and exits with status 1 while any
advisory stays open.";

pub(crate) const AUDIT_FIX_EXAMPLES: &str = "Examples:
  caravan audit fix
  caravan audit fix --force     Also widen cpanfile requirements that block a fix";

pub(crate) const AUDIT_ACK_LONG: &str = "Acknowledge advisories in caravan.toml, so caravan audit stops reporting them.

caravan audit ack adds an [[audit.ignore]] entry to caravan.toml for each
advisory that ID names, affects the snapshot and has no entry yet, creating the
file if needed. ID is an advisory id, a CVE, or a pattern where * matches any
text, such as CPANSA-Net-Server-*. Caravan writes each advisory's own id, and
never the pattern, so advisories published later are still reported. --reason
says why the advisory doesn't apply. From the --until date on (UTC), caravan
audit reports the advisory again; it must be after today.

If ID names no advisory affecting the snapshot, or each one it names has an
entry already, caravan audit ack changes nothing and exits with status 1. It
exits with status 0 once it has written the entries.";

pub(crate) const AUDIT_ACK_EXAMPLES: &str = "Examples:
  caravan audit ack CPANSA-Foo-2024-01 --reason \"we never call Foo::parse\"
  caravan audit ack CVE-2024-1234 --reason \"not exposed\" --until 2027-06-30
  caravan audit ack 'CPANSA-Net-Server-*' --reason \"behind our own proxy\"";

pub(crate) const AUDIT_EXAMPLES: &str = "Examples:
  caravan audit
  caravan audit --short         One line for each affected distribution
  caravan audit fix             Install fixes and report what still needs attention
  caravan audit ack 'CPANSA-Net-Server-*' --reason \"not exposed\"";

pub(crate) const TREE_LONG: &str = "Show which modules the project needs and what they depend on.

The tree starts with the cpanfile's requirements and shows each distribution
once. [configure], [build] or [test] marks one needed only to configure, build
or test the one above it.";

pub(crate) const TREE_EXAMPLES: &str = "Examples:
  caravan tree Plack         What does Plack need?
  caravan tree --invert URI  Why is URI in this project?";

pub(crate) const INFO_LONG: &str = "Describe a module as the project has it: its pin, requirements and what requires it.

caravan info names the distribution that provides the module and where its pin
came from (an index, or the cpanfile's dist, url or git source), then the
release's abstract, license and links, its runtime requirements with the version
the project uses for each (the pin, core, or not pinned), what in the project
requires it, and where it's built. If the snapshot leaves a module to perl's
core, it says so.

It reads local files only: the cpanfile, cpanfile.snapshot and the builds in
~/.caravan/builds. When the copy of the index Caravan already has lists a newer
release, it shows a latest line; --outdated asks the index instead,
and says whether caravan update takes the newer release or what holds it back.
Before caravan install has built the snapshot here (a fresh checkout), it shows
what the snapshot records.

--all lists the requirements of every phase and each package the distribution
provides. --path prints only the build directory, for scripts. --json prints
one object with every field; a field that doesn't apply is null.

It installs no perl: when the project's perl isn't installed, it says so.

It exits 1 when the module isn't in the project, or is in the cpanfile but not
in cpanfile.snapshot yet (run caravan install). For a release the project
doesn't have, or any module outside a project: caravan lib info.";

pub(crate) const INFO_EXAMPLES: &str = "Examples:
  caravan info Plack                     What the project has for Plack
  caravan info --outdated Plack          Is there a newer release, and can caravan update take it?
  caravan info --all Plack::Request      Every phase's requirements and every package
  cd \"$(caravan info --path Plack)\"     Go to its build directory
  caravan info --json Plack              The same, as JSON";

pub(crate) const LIB_INFO_LONG: &str = "Describe the release of a module that caravan lib install would pick, and what's installed.

caravan lib info resolves the module as caravan lib install does (the perl, -i
and --default-index, --cooldown, --dev) and names the release, then says what
the perl's site library has of the module, or the local::lib with -l or -L. A
version (Foo@1.2) or a range ('Foo>=1.0,<2') names another release. It takes no
sources: caravan lib look unpacks one.

It never downloads an archive. When ~/.caravan/builds has a build of the
release, it reads the abstract, license, links and requirements from it, and
shows what the destination has for each requirement. Without a build it shows
what the index has: the module's version and the distribution's path.

For a release on public CPAN it asks MetaCPAN for the release date, and says
when the index's latest release is held back by the cooldown. With
--default-index, or for a module a private index lists, no name goes to a
public service. --offline reads the cached copy of the index and asks no
server: no release date, no cooldown, and only the index's latest release.

Like the rest of caravan lib, it ignores a project's cpanfile and caravan.toml,
and runs no code of the project's. In a project that sets indexes it says so
first (not under --offline): use --default-index to keep names private, or
caravan info for the project's pin.

It installs no perl: --perl takes one that's installed. It exits 1 when no
index has the module.";

pub(crate) const LIB_INFO_EXAMPLES: &str = "Examples:
  caravan lib info Moo                    The latest release, and what the perl on PATH has
  caravan lib info Moo@2.005004           That release
  caravan lib info 'Moo>=2.0,<2.005'      The newest release in a range
  caravan lib info -L extlib Moo          What the local::lib extlib has
  caravan lib info --offline --json Moo   From the cached index, as JSON";

pub(crate) const LOOK_LONG: &str = "Open a shell in the build directory of the distribution that provides a module.

caravan look finds the build cpanfile.snapshot pins for the module in
~/.caravan/builds and starts $SHELL there (%COMSPEC% on Windows), to read the
source as it was built. The directory is the build Caravan installs from, shared
by every project that uses that release: change nothing there. When the build is
missing (a fresh checkout on a new machine), run caravan install first.

To look at a release outside a project, unpacked afresh: caravan lib look.";

pub(crate) const LIB_LOOK_LONG: &str = "Unpack a module's release in a work directory and open a shell there.

caravan lib look resolves the module as caravan lib install does (the perl, -i
and --default-index, --dev), fetches the release, unpacks it in a new directory
under ~/.caravan/work/ and starts $SHELL there (%COMSPEC% on Windows). Nothing
is built or installed, and the directory stays when the shell exits.

A version (Foo@1.2, 'Foo>=1.0,<2') names the release, as do the sources Caravan
lib install takes: ./PATH, dist:AUTHOR/FILE, an http(s) URL or git+URL[#REF].
In a project, caravan look opens the build the project installs from.

To read about a release without unpacking it: caravan lib info.";

pub(crate) const LIB_LOOK_EXAMPLES: &str = "Examples:
  caravan lib look Plack                       The latest Plack release
  caravan lib look Plack@1.0050                That release
  caravan lib look --dev Moose                 Its newest release, a developer release too
  caravan lib look dist:ETHER/Moose-2.2207.tar.gz   A release by its PAUSE path";

pub(crate) const LIB_LONG: &str = "Manage CPAN modules outside a project, in a perl's site library or a local::lib.

caravan lib installs into the perl on your PATH (or --perl), or into a
local::lib directory with -l or -L. caravan.toml and a project's cpanfile don't
apply.";

pub(crate) const TOOL_LONG: &str = "Install CPAN commands on your PATH, each in an environment of its own.

Each tool has its own modules, so tools never change each other's or a
project's versions.";

pub(crate) const PACKAGE_LONG: &str = "Copy the project's CPAN archives and an index into vendor/cache, to install without CPAN access.

Run caravan install first. Ship vendor/cache with the project, then run caravan
install --frozen --cached on the target machine. Provide local, URL and Git
sources separately.";

pub(crate) const EXEC_LONG: &str = "Run a command with the project's perl and modules.

The project's perl and scripts are on PATH and its runtime, test and develop
modules on @INC, as the last caravan install left them. site_perl and the OS
vendor directories stay off @INC, unless a vendor directory holds one of perl's
core modules. The shell's PERL5LIB stays off too: to keep it, set
CARAVAN_KEEP_PERL5LIB=1. caravan exec replaces itself with the command, so
the command has its PID, gets its signals and sets the exit status. caravan exec never installs or goes online: run
Caravan install first on a fresh checkout, or use caravan run, which installs
first.

Put -- before the command to pass it options such as --help. With --cpanfile,
each cpanfile keeps its own install, and exec never uses another's.";

pub(crate) const EXEC_EXAMPLES: &str = "Examples:
  caravan exec -- plackup app.psgi
  caravan exec -- prove -lr t";

pub(crate) const RUN_LONG: &str = "Run a Perl script, a one-liner or a command, with the project's perl and modules.

In a project, caravan run installs first when the project isn't installed or has
changed since the last install (the cpanfile, the snapshot, the perl, or a build
it uses). It installs as caravan install does, with the features and the
--pure-perl choice of the last install, and says why on stderr. Concurrent runs
wait for one install.

The project's perl runs .pl and .t files, files with a Perl #! line, and
switches such as -e and -MFoo. Other commands run as with caravan exec. Put
Caravan's options before the script.

A script can list its own modules in POD, each line at the left margin:

  =for cpanfile
  Try::Tiny>=0.30
  perl>=5.036
  =cut

A blank line or the next POD command (=cut) ends the list. For several
paragraphs, use =begin cpanfile and =end cpanfile. A # comment after the modules
(after a space) is fine, and ordinary cpanfile lines work in the block too.

A POD list or --script gives the script its own set of modules, even in a
project, and --with adds to it. Caravan saves its snapshot under
~/.caravan/scripts/ and reuses those versions. Outside a project, a script with
no list starts with just the core modules.

With --auto, Caravan makes a best guess from the script's use lines and installs
the modules they name, along with the modules that -M and -m and the use
statements in -e code name (caravan run --auto -MText::Table::Tiny -e '...').
As with --script, the script gets its own environment: in a project, the
project's modules aren't in it. Only a use at the start of a line counts: an
indented one is usually optional, inside a block or an eval. Caravan leaves out modules that
perl has, modules in the script's lib directory or its use lib paths, and
modules the POD list names. When Caravan makes the environment, it lists what it
found, so check that list for misspelled names. If the guess misses a module or
adds one the script doesn't need, list the modules in =for cpanfile or add them
with --with. With --write, Caravan writes the guess into the script's
=for cpanfile list and doesn't run the script, so you can check the list first.
Then the script runs without --auto. Running --write again adds only modules
that the list doesn't name yet. With --dry-run, Caravan prints the guess and
stops: it doesn't install anything, run the script or write to it. With --write
and --dry-run, it prints the list as --write would leave it.

--with takes what caravan add takes: a module (Foo, Foo@1.0, 'Foo>=1.0,<2',
Foo/Bar.pm), or a module from a source (Foo@./dir, Foo@./Foo-1.0.tar.gz,
Foo@dist:AUTHOR/Foo-1.0.tar.gz, Foo@git+URL#REF, Foo@https://...). A relative
path is from the current directory.

In a project, --with without a POD list adds modules to the project's: the
project's versions stay as cpanfile.snapshot pins them. Nothing is written into
the cpanfile or the snapshot. An extra that would change a project version, or
install a .pm file the project has, stops the run and says so.";

pub(crate) const RUN_EXAMPLES: &str = "Examples:
  caravan run app.pl
  caravan run -MPlack -e 'print \"Plack $Plack::VERSION\\n\"'
  caravan run --with Try::Tiny script.pl
  caravan run --auto script.pl                Guess the modules from script.pl's use lines
  caravan run --auto --dry-run script.pl      Print the guess only
  caravan run --auto --write script.pl        Write the guess into script.pl
  caravan run --with Foo@../Foo -e 'use Foo'  A module from a local checkout
  #!/usr/bin/env -S caravan run --script      A script's first line";

pub(crate) const PERL_LONG: &str = "List, download and choose perl versions.

With no command, caravan perl lists the perls. Downloads are ready-to-use perls
(relocatable-perl) for macOS and glibc Linux on x86_64 and arm64. On musl
Linux, such as Alpine, install perl with the system's package manager.

With no version, install and find use CARAVAN_PERL, then the nearest
.perl-version. If the pin is a version, Caravan uses its own, plenv's or
perlbrew's perl of that version. If none of them has it, Caravan uses the perl
on PATH when its version is exactly the pin's (5.42.3, not 5.42), as a CI setup
or a Docker image provides. Project installs, caravan cpm, caravan carmel and caravan carton
use the same perl, and download a missing one; it must meet the cpanfile's
requires 'perl'. caravan exec and caravan run don't download: a pinned perl that
isn't installed is an error. caravan cpanm uses the perl on PATH unless --perl
names a path or an installed version.

CARAVAN_PERL takes a version, system (the perl on PATH), an installed perl's
name or a path. If relocatable-perl has no build of a pinned version, the error
names the nearest build to pin; or set CARAVAN_PERL=system to use the perl on
PATH.

If neither CARAVAN_PERL nor .perl-version names a perl, a project uses the perl
on PATH. If that perl doesn't meet the cpanfile's requires 'perl', Caravan
picks an installed perl that does, or downloads one unless downloads are off.
Write the version as '5.036' or 'v5.36.0', not '5.36'. If you chose the perl
with CARAVAN_PERL or .perl-version, it must meet requires 'perl' too: Caravan
fails rather than pick another.

plenv also reads .perl-version. If plenv lacks that version, plain perl through
plenv fails in the project: use caravan run or caravan exec, or install that
version in plenv too.";

pub(crate) const PERL_EXAMPLES: &str = "Examples:
  caravan perl install 5.44
  caravan perl pin 5.44
  caravan perl find
  caravan perl pin system    Use the perl on PATH";

pub(crate) const PERL_LIST_LONG: &str = "List the perls Caravan knows: its own downloads, plenv's and perlbrew's, and the perl on PATH (system).

* marks the pinned one. A perl older than 5.12 is marked too old: Caravan
refuses it. A release candidate (5.36.0-RC2) is marked too: Caravan uses it only
when a pin names it in full.

Downloads have four-part versions, such as 5.44.0.1: perl 5.44.0, build 1 of the
relocatable-perl package.";

pub(crate) const PERL_INSTALL_LONG: &str = "Download a ready-to-use perl into ~/.caravan/perls.

There's nothing to do if Caravan already has a perl of that version: for 5.44,
any 5.44 it has. caravan perl list --available lists the versions there are.

Caravan checks each download against the SHA-256 checksum on GitHub. If a
release has no published checksum, Caravan records the first download's
checksum and refuses a different file later (--no-verify accepts it).";

pub(crate) const PERL_INSTALL_EXAMPLES: &str = "Examples:
  caravan perl install 5.44       The newest 5.44, if caravan has no 5.44
  caravan perl install 5.42.2     That release
  caravan perl install            CARAVAN_PERL, else the nearest .perl-version, else the latest";

pub(crate) const PERL_FIND_LONG: &str = "Print the path to an installed perl: VERSION's, else CARAVAN_PERL's, else the one pinned in the nearest .perl-version.

It never downloads, and fails if nothing is pinned.";

pub(crate) const PERL_PIN_LONG: &str = "Write VERSION to .perl-version at the project root, or here outside a project.

Caravan downloads the perl if it isn't installed. In a project, it refuses a
perl the cpanfile's requires 'perl' rules out.";

pub(crate) const PERL_PIN_EXAMPLES: &str = "Examples:
  caravan perl pin 5.44           Pin the newest 5.44, as its full version (5.44.0)
  caravan perl pin system         Use the perl on PATH
  caravan perl pin /opt/perl/bin/perl";

pub(crate) const LIB_INSTALL_LONG: &str = "Install modules and their dependencies into a perl's site library or a local::lib.

Without -l or -L, modules go into the site library of the perl: --perl, else
CARAVAN_PERL, else the perl on your PATH (not a project's .perl-version). If the
site library isn't writable, Caravan refuses: use -l ~/perl5, or a perl of your
own (caravan perl install).

Modules already in DIR count as installed. -l also counts the perl's site
library, -L only its core modules. Both only add to DIR. Installing a module
again upgrades it to the newest release, which can affect other programs using
that perl or lib; --reinstall rebuilds it. Scripts go into the destination's bin
directory. Caravan refuses a project's local/ that caravan install --local or
carmel rollout made: the project's next install would replace what you add.

Caravan copies the builds into place, as cpm does. --use-install-command runs
each distribution's own make install or ./Build install instead, as cpanm does.

The shell's PERL5LIB, PERL_MM_OPT, PERL_MB_OPT and PERL_LOCAL_LIB_ROOT are
ignored, so an active local::lib is used only when you name it with -l.
(PUREPERL_ONLY=1 in PERL_MM_OPT, or --pureperl-only in PERL_MB_OPT, counts as
--pure-perl.)

A target is a module (Foo, Foo@1.2, 'Foo>=1.0,<2') or a source: a local
directory or archive written as a path (./x, ../x, /x, ~/x), dist:AUTHOR/FILE
for a CPAN release by PAUSE path, an http(s) archive URL, or git+URL[#REF] for a
Git repository. MODULE@SOURCE takes the module from that source, with a warning
when the source doesn't seem to provide it. A bare word is always a
module: lib is the lib pragma even with a lib/ directory here (./lib is the
directory).

--pure-perl builds without compiled XS, for a lib you copy to a host with no
compiler. If a distribution compiles XS anyway, it installs as it is, with a
warning.

--dev also takes developer releases (TRIAL, or a version with an underscore)
from MetaCPAN, for the targets and their dependencies, where one is newer than
the latest stable release. Without it a module only a developer release has
isn't found. dist:AUTHOR/FILE names one release, a developer release too.
With a --default-index other than CPAN, MetaCPAN isn't asked, so --dev does
nothing and says so.

--dry-run (-n) prints what the install would need, and installs nothing: the
distributions to build, one a line with where it comes from, each under the one
that first needs it. Modules the destination already counts as installed aren't
listed. With -v each distribution's requirements follow it, with their phases;
-t adds the test requirements. If a distribution's Makefile.PL or Build.PL
decides its requirements, Caravan configures it to read them. If it fails to
configure, it's marked, and the plan is only what its META says (a target that
fails fails the run).";

pub(crate) const LIB_INSTALL_EXAMPLES: &str = "Examples:
  caravan lib install Perl::Tidy               Use Perl::Tidy (and perltidy) from this perl
  caravan lib install -l ~/perl5 Plack         Install into the local::lib ~/perl5
  caravan lib install -L extlib Plack          Plack and all its non-core dependencies, in extlib
  caravan lib install --perl 5.44 Plack        Into a perl caravan downloaded
  caravan lib install -n -v Plack              What Plack needs, without installing it
  caravan lib install ./Foo-1.0.tar.gz ../fork  A local archive and a directory
  caravan lib install git+https://github.com/me/Foo.git#v1  A Git repository, at a tag";

pub(crate) const LIB_INSTALLDEPS_LONG: &str = "Install a checkout's dependencies into a perl's site library or a local::lib, as cpanm --installdeps . does.

Use it to work on a module from its repository: install what it needs, then run
its tests with plain perl (prove -lr t, or prove -Ilocal/lib/perl5 -lr t after
-L local). The checkout itself isn't built or installed, and Caravan writes no
snapshot and no .caravan/ in it.

If DIR (the current directory by default) has a cpanfile, or --cpanfile names
one, Caravan installs its requirements. Otherwise Caravan installs the
configure requirements from the checkout's META.json or META.yml (Module::Build
for a Build.PL when there's no META), then runs Build.PL or Makefile.PL in DIR
with that perl, and installs the requirements in the MYMETA.json it writes. If
DIR has both, Build.PL runs. Makefile.PL can choose requirements for this
machine and perl, so another machine may get others. It leaves Makefile (or
Build) and MYMETA.* in DIR, as cpanm does.

Caravan installs the build, test and runtime requirements, and the develop ones
with --with-develop. --feature and --all-features choose the checkout's optional
features. Where the modules go, and what counts as installed already, is as for
caravan lib install: see caravan lib install --help.

A Dist::Zilla checkout (dist.ini, with no Makefile.PL) has to be built first:
run dzil build, then caravan lib installdeps in the directory it builds.";

pub(crate) const LIB_INSTALLDEPS_EXAMPLES: &str = "Examples:
  caravan lib installdeps                   This checkout's dependencies, into the PATH perl's site library
  caravan lib installdeps -L local          Into ./local, with every non-core dependency
  caravan lib installdeps --with-develop    The develop requirements too
  caravan lib installdeps ../fork           Another checkout's";

pub(crate) const LIB_LIST_LONG: &str = "List the distributions installed in a perl's site library or a local::lib.

Only distributions installed there with a .packlist (the list of files an
install wrote) or a caravan install record are listed: not perl's core modules,
or what other libraries on @INC hold.";

pub(crate) const LIB_UNINSTALL_LONG: &str = "Remove distributions from a perl's site library or a local::lib.

Caravan removes the files the distribution's .packlist lists, the .packlist and
its install record. Dependencies stay: Caravan doesn't check what else uses the
distribution, or remove what it needed.";

pub(crate) const LIB_UNINSTALL_EXAMPLES: &str = "Examples:
  caravan lib uninstall --dry-run Plack   Show what would be removed
  caravan lib uninstall -l ~/perl5 Plack";

pub(crate) const TOOL_INSTALL_LONG: &str = "Install a distribution's commands on your PATH, in an environment of their own.

The tool gets its own cpanfile and snapshot in ~/.caravan/tools/<Dist>/, and a
launcher in the bin directory for each command of the module's distribution
(not its dependencies' commands). The launcher runs the tool on the perl it was
installed with, with only its own modules: not the shell's PERL5LIB, site_perl,
or a project's modules.

The perl: --perl, else CARAVAN_PERL, else the perl on your PATH (never a
project's .perl-version). The bin directory: CARAVAN_TOOL_BIN_DIR, else
$CARAVAN_HOME/bin when CARAVAN_HOME is set, else $XDG_BIN_HOME, else
~/.local/bin. Caravan never replaces a file there that it didn't write for the
same tool, unless --force.

For a module without commands, use caravan add Foo (a project), caravan run
--with Foo (a script) or caravan lib install Foo (a perl's site library or a
local::lib).";

pub(crate) const TOOL_INSTALL_EXAMPLES: &str = "Examples:
  caravan tool install App::Ack                      ack
  caravan tool install Perl::Tidy                    perltidy
  caravan tool install --perl 5.44 App::Uni          uni, on a perl caravan downloaded
  caravan tool install App::Sqitch --with DBD::Pg    sqitch, with a database driver
  caravan tool install --pure-perl Perl::Critic      perlcritic, with no compiled XS";

pub(crate) const TOOL_UPGRADE_LONG: &str = "Install the newest releases the tools allow, and switch their commands over.

Name a tool by its module (App::Ack), its distribution (ack) or one of its
commands. Caravan builds the new environment before the commands switch to it,
so a failed upgrade leaves the tool as it was. A tool stays on its perl unless
--perl names another.";

pub(crate) const TOOL_UPGRADE_EXAMPLES: &str = "Examples:
  caravan tool upgrade ack
  caravan tool upgrade --all
  caravan tool upgrade --all --perl 5.44   Move every tool to perl 5.44";

#[cfg(test)]
mod tests {
    /// The most lines `caravan CMD -h` may print, so it fits a terminal
    const SHORT_HELP_LINES: usize = 25;
    /// `caravan -h`, which lists every command too
    const TOP_HELP_LINES: usize = 38;

    #[test]
    fn every_command_has_short_help_that_fits() {
        let mut long = vec![];
        for (path, _) in super::pages().into_iter().filter(|(p, _)| !p.is_empty()) {
            let p: Vec<&str> = path.iter().map(String::as_str).collect();
            let short = super::render(&p, false);
            assert!(short.contains("Usage: caravan "), "{p:?}: {short}");
            let n = short.lines().count();
            if n > SHORT_HELP_LINES {
                long.push(format!("caravan {} -h: {n} lines", p.join(" ")));
            }
            let mut root = super::command();
            assert!(super::find(&mut root, &p).unwrap().get_long_about().is_some(), "{p:?} has no long_about: --help would print the short help");
            let full = super::render(&p, true);
            assert!(full.len() >= short.len(), "{p:?}");
        }
        // caravan -h lists the commands
        let n = super::render(&[], false).lines().count();
        if n > TOP_HELP_LINES {
            long.push(format!("caravan -h: {n} lines"));
        }
        assert!(long.is_empty(), "{long:#?}");
    }

    #[test]
    fn help_command_is_valid() {
        // clap's own checks, which release builds skip
        super::command().debug_assert();
        crate::cli_command().debug_assert();
    }

    #[test]
    fn reference_json_has_every_man_page() {
        let json = super::reference_json();
        let commands = json["commands"].as_array().unwrap();
        let pages: Vec<&str> = commands.iter().map(|c| c["page"].as_str().unwrap()).collect();
        let man: Vec<String> = super::pages().into_iter().map(|(_, n)| n).collect();
        assert_eq!(pages, man);
        let install = commands.iter().find(|c| c["page"] == "caravan-install").unwrap();
        assert_eq!(install["usage"], "caravan install [OPTIONS]");
        let frozen = install["options"].as_array().unwrap().iter().find(|o| o["id"] == "frozen").unwrap();
        assert_eq!(frozen["flags"], serde_json::json!(["--frozen"]));
        assert!(install["examples"].as_str().unwrap().contains("caravan install --frozen"));
        let index = commands.iter().find(|c| c["page"] == "caravan-lib-install").unwrap()["options"].as_array().unwrap().iter().find(|o| o["id"] == "index").unwrap().clone();
        assert_eq!((index["flags"].clone(), index["value"].clone()), (serde_json::json!(["-i", "--index"]), serde_json::json!("<URL>")));
        assert_eq!(json["aliases"].as_array().unwrap().len(), super::FRONT_ENDS.len());
        let settings: Vec<&str> = json["settings"].as_array().unwrap().iter().map(|s| s["page"].as_str().unwrap()).collect();
        assert_eq!(settings, ["caravan-env", "caravan-toml"]);
        assert!(json["settings"][0]["entries"].as_array().unwrap().iter().any(|e| e[0] == "CARAVAN_HOME"));
    }

    #[test]
    fn agents_are_pointed_at_the_skill_in_help_only() {
        // caravan -h shows AGENT_POINTER, and --help's copy must say the same
        assert!(super::CARAVAN_EXAMPLES.ends_with(&format!("\n\n{}", super::AGENT_POINTER)));
        assert!(super::render(&[], false).trim_end().ends_with(super::AGENT_POINTER));
        assert!(super::render(&[], true).trim_end().ends_with(super::AGENT_POINTER));
        assert!(!super::man_page(&[]).contains("Coding agent"));
        assert!(!super::reference_json().to_string().contains("Coding agent"));
    }

    #[test]
    fn every_command_has_a_man_page() {
        let dir = std::env::temp_dir().join(format!("caravan-man-{}", std::process::id()));
        let files = super::generate_man(&dir).unwrap();
        let names: Vec<String> = files.iter().map(|f| f.file_name().unwrap().to_string_lossy().into_owned()).collect();
        for f in &files {
            let page = std::fs::read_to_string(f).unwrap();
            assert!(page.contains(".SH AUTHOR") && page.contains(".SH COPYRIGHT") && page.contains("Tatsuhiko Miyagawa"), "{}", f.display());
        }
        let root = super::command();
        for cmd in root.get_subcommands().filter(|c| super::has_page(c)) {
            assert!(names.contains(&format!("caravan-{}.1", cmd.get_name())), "{}", cmd.get_name());
            for sub in cmd.get_subcommands().filter(|c| super::has_page(c)) {
                assert!(names.contains(&format!("caravan-{}-{}.1", cmd.get_name(), sub.get_name())), "{} {}", cmd.get_name(), sub.get_name());
            }
        }
        // the public commands, listed here and not taken from the parser, so a command
        // hidden by mistake fails
        let mut want: Vec<String> = ["caravan.1", "caravan-toml.5", "caravan-env.7"].map(String::from).to_vec();
        for c in ["add", "audit", "diff", "exec", "info", "init", "install", "list", "look", "package", "prune", "remove", "run", "skill", "test-deps", "tree", "update", "version", "lib", "perl", "tool"] {
            want.push(format!("caravan-{c}.1"));
        }
        for (c, subs) in [("audit", &["ack", "fix"][..]), ("lib", &["info", "install", "installdeps", "list", "look", "uninstall"]), ("perl", &["find", "install", "list", "pin", "uninstall"]), ("skill", &["install", "show"]), ("tool", &["install", "list", "uninstall", "upgrade"])] {
            want.extend(subs.iter().map(|s| format!("caravan-{c}-{s}.1")));
        }
        let (mut got, mut want) = (names.clone(), want);
        got.sort();
        want.sort();
        assert_eq!(got, want);
        assert!(!names.iter().any(|n| ["cpanm", "cpm", "carmel", "carton", "debug", "generate", "help"].iter().any(|f| n.contains(f))), "{names:?}");
        let add = std::fs::read_to_string(dir.join("man1/caravan-add.1")).unwrap();
        assert!(add.contains(".SH EXAMPLES") && add.contains("cooldown") && add.contains("SEE ALSO"), "{add}");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn usage_and_options_of_own_parsers() {
        assert_eq!(super::usage(&["add"]), "Usage: caravan add [OPTIONS] <MODULE>...");
        assert!(super::options(&["add"]).contains(&"--dev".to_string()));
        assert!(super::options(&["test-deps"]).contains(&"--quiet".to_string()));
        assert!(super::options(&["perl", "list"]).contains(&"--available".to_string()));
        for c in [&["package"][..], &["diff"], &["tool", "install"], &["tool", "upgrade"], &["test-deps"]] {
            assert!(super::render(c, true).contains("--index"), "{c:?}");
        }
        assert!(super::render(&["test-deps"], false).contains("--verbose"));
    }
}
