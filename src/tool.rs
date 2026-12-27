//! `bead tool` (PER-140): a CPAN distribution's commands on PATH, each tool in an environment
//! of its own, as `uv tool install` does. A tool is a hidden project in
//! `$BEAD_HOME/tools/<Dist>/` (cpanfile, cpanfile.snapshot, .bead/env.json and Bead/Setup.pm,
//! and tool.json: what was asked for, the perl it's bound to, the launchers it owns), built
//! from the artifact repository like a script's environment (script.rs). Each executable of
//! the root distribution (not its dependencies') gets a POSIX sh launcher in the bin
//! directory that runs the recorded perl with `-I<tool>/.bead -MBead::Setup`: no PERL5LIB
//! from the shell, and an inherited Bead::Isolate (`bead exec`) taken off.

use crate::perl::Perl;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

/// The first comment line of every launcher: a file without it is never replaced or removed
/// (unless --force)
const MARKER: &str = "# bead-tool: ";

const INSTALL_HELP: &str = "The tool gets its own cpanfile and snapshot in ~/.bead/tools/<Dist>/, built from the
artifact repository, and a launcher in the bin directory for each command of the module's
distribution (not its dependencies' commands). The launcher runs the tool on the perl it was
installed with, with only its own modules: not the shell's PERL5LIB, site_perl, or a
`bead exec` project's modules.

  bead tool install App::Ack                      ack
  bead tool install Perl::Tidy                    perltidy
  bead tool install --perl 5.44 Dist::Zilla       dzil, on a perl bead downloaded
  bead tool install App::Sqitch --with DBD::Pg    sqitch, with a database driver
  bead tool install --pure-perl App::cpm          cpm, with no compiled XS

The perl: --perl, else $BEAD_PERL, else the perl on your PATH (never a project's
.perl-version). The bin directory: $BEAD_TOOL_BIN_DIR, else $BEAD_HOME/bin when BEAD_HOME
is set, else $XDG_BIN_HOME, else ~/.local/bin. bead never replaces a file there that it
didn't write for the same tool, unless --force.

For a module without commands: bead add Foo (a project), bead run --with Foo (a script),
or bead lib install Foo (a perl's site library or a local::lib).";

#[derive(clap::Subcommand)]
pub(crate) enum ToolCommand {
    /// Install a distribution's commands on your PATH, in an environment of their own
    #[command(help_template = crate::COMMAND_HELP, after_help = INSTALL_HELP)]
    Install {
        /// The module whose distribution has the commands: App::Ack, Perl::Tidy, 'App::Ack>=3.7'
        #[arg(value_name = "MODULE")]
        module: String,
        /// Also install this module into the tool's environment (repeat for more), as in --with 'DBD::Pg>=3'
        #[arg(long = "with", value_name = "SPEC")]
        with: Vec<String>,
        /// perl to run the tool with: a version (downloaded if needed) or a path
        #[arg(long, value_name = "VERSION|PATH")]
        perl: Option<String>,
        /// Replace commands in the bin directory that bead didn't install for this tool, and reinstall it
        #[arg(long)]
        force: bool,
        /// Build pure-Perl, without compiled XS where a dist can (tool upgrade keeps it)
        #[arg(long)]
        pure_perl: bool,
    },
    /// List the installed tools, their commands and perls
    #[command(visible_alias = "ls", help_template = crate::COMMAND_HELP, after_help = "A tool whose perl is gone is flagged: bead tool upgrade --perl VERSION TOOL rebinds it.")]
    List,
    /// Install the newest releases the tools allow, and switch their commands over
    #[command(help_template = crate::COMMAND_HELP, after_help = "A tool is named by its module (App::Ack), its distribution (ack) or one of its commands.
The new environment is built before the commands switch to it; a failed upgrade leaves the
tool as it was. A tool stays on its perl unless --perl names another.

  bead tool upgrade --all
  bead tool upgrade --all --perl 5.44   Move every tool to perl 5.44")]
    Upgrade {
        /// Upgrade every installed tool
        #[arg(long, conflicts_with = "tools")]
        all: bool,
        /// Rebind the tools to this perl: a version (downloaded if needed) or a path
        #[arg(long, value_name = "VERSION|PATH")]
        perl: Option<String>,
        /// Replace commands in the bin directory that bead didn't install for this tool
        #[arg(long)]
        force: bool,
        /// Tools to upgrade: a module, a distribution or a command name
        #[arg(value_name = "TOOL", required_unless_present = "all")]
        tools: Vec<String>,
    },
    /// Remove tools and their commands
    #[command(help_template = crate::COMMAND_HELP, after_help = "Removes the tool's environment and the launchers bead wrote for it. Builds stay in the
artifact repository for other projects and tools.")]
    Uninstall {
        /// Remove every installed tool
        #[arg(long, conflicts_with = "tools")]
        all: bool,
        /// Also remove files named like the tool's commands that bead didn't write for it
        #[arg(long)]
        force: bool,
        /// Tools to remove: a module, a distribution or a command name
        #[arg(value_name = "TOOL", required_unless_present = "all")]
        tools: Vec<String>,
    },
}

pub(crate) fn main(cmd: ToolCommand) -> ExitCode {
    // a tool's environment is its own: not a cpanfile named by the shell
    // SAFETY: bead tool calls this first, while bead has a single thread.
    unsafe { std::env::remove_var("PERL_CARMEL_CPANFILE") };
    crate::project_state::ignore_named();
    match cmd {
        ToolCommand::Install { module, with, perl, force, pure_perl } => install(&module, &with, perl.as_deref(), force, pure_perl),
        ToolCommand::List => list(),
        ToolCommand::Upgrade { all, perl, force, tools } => upgrade(all, perl.as_deref(), force, &tools),
        ToolCommand::Uninstall { all, force, tools } => uninstall(all, force, &tools),
    }
}

pub(crate) fn tools_dir() -> PathBuf {
    crate::bead_home().join("tools")
}

/// Where launchers go: $BEAD_TOOL_BIN_DIR, $BEAD_HOME/bin when BEAD_HOME is set (tests and
/// custom homes stay self-contained), $XDG_BIN_HOME, else ~/.local/bin
pub(crate) fn bin_dir() -> PathBuf {
    let var = |k: &str| std::env::var_os(k).filter(|v| !v.is_empty()).map(PathBuf::from);
    if let Some(d) = var("BEAD_TOOL_BIN_DIR") {
        return PathBuf::from(crate::options::expand_tilde(&d.to_string_lossy()));
    }
    if let Some(h) = var("BEAD_HOME") {
        return h.join("bin");
    }
    if let Some(d) = var("XDG_BIN_HOME") {
        return d;
    }
    PathBuf::from(std::env::var("HOME").unwrap_or_else(|_| ".".into())).join(".local/bin")
}

/// An installed tool: its directory and tool.json
struct Tool {
    dir: PathBuf,
    j: Value,
}

impl Tool {
    fn s(&self, k: &str) -> &str {
        self.j[k].as_str().unwrap_or("")
    }
    fn dist(&self) -> &str {
        self.s("dist")
    }
    fn module(&self) -> &str {
        self.s("module")
    }
    fn version(&self) -> &str {
        self.s("dist_version")
    }
    fn spec(&self) -> &str {
        self.s("spec")
    }
    fn with(&self) -> Vec<String> {
        strs(&self.j["with"])
    }
    /// installed with pure-Perl builds
    fn pure_perl(&self) -> bool {
        self.j["pure_perl"].as_bool().unwrap_or(false)
    }
    fn executables(&self) -> Vec<String> {
        strs(&self.j["executables"])
    }
    fn perl_path(&self) -> PathBuf {
        PathBuf::from(self.j["perl"]["path"].as_str().unwrap_or(""))
    }
    fn bin_dir(&self) -> PathBuf {
        self.j["bin_dir"].as_str().map(PathBuf::from).unwrap_or_else(bin_dir)
    }
    /// `name` is this tool's module, distribution (App-Ack or App::Ack) or one of its commands
    fn named(&self, name: &str) -> bool {
        let dist = name.replace("::", "-");
        name == self.module() || dist.eq_ignore_ascii_case(self.dist()) || self.executables().iter().any(|e| e == name)
    }
}

fn strs(v: &Value) -> Vec<String> {
    v.as_array().into_iter().flatten().filter_map(|x| x.as_str().map(String::from)).collect()
}

fn installed_in(dir: &Path) -> Vec<Tool> {
    let Ok(rd) = std::fs::read_dir(dir) else { return vec![] };
    let mut v: Vec<Tool> = rd
        .flatten()
        .filter(|e| !e.file_name().to_string_lossy().starts_with('.'))
        .filter_map(|e| {
            let j = serde_json::from_str(&std::fs::read_to_string(e.path().join("tool.json")).ok()?).ok()?;
            Some(Tool { dir: e.path(), j })
        })
        .collect();
    v.sort_by_key(|a| a.dist().to_lowercase());
    v
}

fn installed() -> Vec<Tool> {
    installed_in(&tools_dir())
}

fn find(name: &str) -> Option<Tool> {
    installed().into_iter().find(|t| t.named(name))
}

/// The tools bound to a perl under `prefix` (a perl's installation directory), for `bead perl
/// uninstall` to warn about
pub(crate) fn using_perl(prefix: &Path) -> Vec<String> {
    using_perl_in(&tools_dir(), prefix)
}

fn using_perl_in(dir: &Path, prefix: &Path) -> Vec<String> {
    installed_in(dir).into_iter().filter(|t| t.perl_path().starts_with(prefix)).map(|t| t.dist().to_string()).collect()
}

/// `App-Ack` (a distribution name) as a module name; anything else as it is
fn normalize(spec: &str) -> String {
    let cut = spec.find(['<', '>', '=', '!', '~', '@', ' ', ',']).unwrap_or(spec.len());
    let name = &spec[..cut];
    if !name.contains("::") && name.contains('-') && name.starts_with(|c: char| c.is_ascii_uppercase()) {
        return format!("{}{}", name.replace('-', "::"), &spec[cut..]);
    }
    spec.to_string()
}

fn module_of(spec: &str) -> &str {
    let cut = spec.find(['<', '>', '=', '!', '~', '@', ' ', ',']).unwrap_or(spec.len());
    &spec[..cut]
}

/// For a bare lowercase name (`ack`) that isn't a module on CPAN: what to say instead.
/// None when it is one, or CPAN Meta DB can't be asked.
fn lowercase_hint(name: &str) -> Option<String> {
    let bare = name.starts_with(|c: char| c.is_ascii_lowercase()) && name.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-');
    if !bare {
        return None;
    }
    // with indexes of its own (-i, --default-index, BEAD_INDEX), the name may be a private
    // one: it's not sent to cpanmetadb, nor refused for not being on CPAN (PER-239)
    if crate::indexes::outside_project().is_custom() {
        return None;
    }
    let http = crate::http::Http::new();
    let known = |m: &str| crate::index::search_cpanmetadb(&http, "https://cpanmetadb.plackperl.org/v1.0/", m, None, false).map(|f| f.is_some());
    if known(name).unwrap_or(true) {
        return None;
    }
    let mut c = name.chars();
    let guess = format!("App::{}{}", c.next().map(|c| c.to_ascii_uppercase()).unwrap_or_default(), c.as_str());
    Some(if known(&guess).unwrap_or(false) {
        format!("error: there's no module {name} on CPAN. For the {name} command: bead tool install {guess}")
    } else {
        format!("error: there's no module {name} on CPAN. bead tool install takes the module whose distribution has the command: App::Ack for ack, Perl::Tidy for perltidy")
    })
}

fn sq(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

/// Who wrote the file at `path`: Some(Some(dist)) a bead tool launcher, Some(None) someone
/// else, None no file
fn owner(path: &Path) -> Option<Option<String>> {
    let meta = std::fs::symlink_metadata(path).ok()?;
    if !meta.is_file() {
        return Some(None);
    }
    let mut head = [0u8; 512];
    let n = std::fs::File::open(path).and_then(|mut f| std::io::Read::read(&mut f, &mut head)).unwrap_or(0);
    let text = String::from_utf8_lossy(&head[..n]);
    Some(text.lines().take(3).find_map(|l| l.strip_prefix(MARKER)).map(|d| d.trim().to_string()))
}

/// The launcher for `exe` (`script`, in the artifact repository) of `dist`
fn launcher(dist: &str, version: &str, exe: &str, perl: &Path, setup_dir: &Path, script: &Path) -> String {
    let perl_s = perl.to_string_lossy();
    let first = std::fs::read(script).ok().map(|b| String::from_utf8_lossy(&b[..b.len().min(256)]).lines().next().unwrap_or("").to_string()).unwrap_or_default();
    let gone = format!("{exe}: its perl {perl_s} is gone: run `bead tool upgrade --perl VERSION {dist}`");
    let mut text = format!(
        "#!/bin/sh\n\
{MARKER}{dist}\n\
# {exe} from {dist} {version}, written by `bead tool install`; `bead tool uninstall {dist}` removes it.\n\
# It runs on its own perl and modules: not the shell's PERL5LIB, nor a `bead exec` project's.\n\
[ -x {p} ] || {{ echo {gone} >&2; exit 127; }}\n\
unset PERL5LIB BEAD_HIDE_INC\n\
case ${{PERL5OPT-}} in *-MBead::Isolate*) PERL5OPT=${{PERL5OPT##*-MBead::Isolate}} ;; esac\n",
        p = sq(&perl_s),
        gone = sq(&gone),
    );
    if first.starts_with("#!") && !first.contains("perl") {
        // not a perl script (a shell wrapper, say): run it as it is, with the tool's perl first in PATH
        let bin = perl.parent().map(|d| d.to_string_lossy().into_owned()).unwrap_or_default();
        text.push_str(&format!("PATH={}:$PATH exec {} \"$@\"\n", sq(&bin), sq(&script.to_string_lossy())));
        return text;
    }
    // perl takes #! switches from the script itself, except -T/-t: those must be on its command line
    let taint = first
        .split_whitespace()
        .skip_while(|w| !w.contains("perl"))
        .skip(1)
        .filter(|w| w.starts_with('-') && !w.starts_with("--"))
        .find_map(|w| if w.contains('T') { Some("-T ") } else if w.contains('t') { Some("-t ") } else { None })
        .unwrap_or("");
    text.push_str(&format!(
        "exec {} {taint}-I{} -MBead::Setup {} \"$@\"\n",
        sq(&perl_s),
        sq(&setup_dir.to_string_lossy()),
        sq(&script.to_string_lossy())
    ));
    text
}

/// A tool's environment, built in a staging directory
struct Built {
    staging: PathBuf,
    /// its builds are pure-Perl ones (as its env.json says)
    pure_perl: bool,
    dist: String,
    version: String,
    module: String,
    executables: BTreeMap<String, PathBuf>,
}

/// Remove a staging directory (only ever `.new-<pid>` under the tools directory)
fn discard(staging: &Path) {
    if staging.file_name().is_some_and(|n| n.to_string_lossy().starts_with(".new-")) {
        let _ = std::fs::remove_dir_all(staging);
    }
}

/// Build `spec` with `with` for `perl` in `$BEAD_HOME/tools/.new-<pid>`. Err: the exit code,
/// with what went wrong printed.
/// `upgrading`: no header and no install summary, as `commit` says what came of it.
/// `pure_perl`: --pure-perl, or the tool's record (None: the shell's PUREPERL_ONLY=1 decides).
fn build(spec: &str, with: &[String], perl: &Perl, upgrading: bool, pure_perl: Option<bool>) -> Result<Built, ExitCode> {
    let fail = |msg: String, code: u8| {
        crate::print_error(msg);
        ExitCode::from(code)
    };
    let mut cpanfile = format!("# bead tool's environment for {spec} (PER-140)\n");
    for s in std::iter::once(spec).chain(with.iter().map(String::as_str)) {
        cpanfile.push_str(&crate::script::with_line(s).map_err(|e| fail(format!("error: {}", e.replace("--with ", "")), 2))?);
    }
    let staging = tools_dir().join(format!(".new-{}", std::process::id()));
    discard(&staging);
    std::fs::create_dir_all(&staging).map_err(|e| fail(format!("! {}: {e}", staging.display()), 1))?;
    let res = (|| {
        crate::script::write_cpanfile(&staging, &cpanfile).map_err(|e| fail(format!("! {e}"), 1))?;
        // the tool's perl, for this install and as a record: the environment's own pin
        let perl_path = perl.path.to_string_lossy().into_owned();
        std::fs::write(staging.join(".perl-version"), format!("{perl_path}\n")).map_err(|e| fail(format!("! {}: {e}", staging.display()), 1))?;
        // SAFETY: no other bead thread runs between installs; the pin outranks .perl-version
        unsafe { std::env::set_var("BEAD_PERL", &perl_path) };
        if upgrading {
            // built afresh, every dist's a "+" line, though nothing may have changed
            crate::event::hide_summary();
        } else {
            eprintln!("Installing {spec} as a tool, for perl {} ({perl_path})", perl.cfg("version"));
            // said once it's a tool: commit releases it
            crate::event::hold_summary();
        }
        let mut ctx = crate::context::Ctx::env_at(&staging);
        ctx.opts.pure_perl = pure_perl;
        let code = crate::script::install_quietly(ctx, vec!["install".into()]);
        if code != ExitCode::SUCCESS {
            return Err(code);
        }
        let module = module_of(spec).to_string();
        let snap = crate::snapshot::Snapshot::load(&staging.join("cpanfile.snapshot")).map_err(|e| fail(format!("! {}: {e}", staging.join("cpanfile.snapshot").display()), 1))?;
        let Some(sd) = snap.find_module(&module) else {
            return Err(fail(format!("error: {module} comes with perl itself, not in a CPAN distribution bead can install as a tool"), 2));
        };
        let crate::dist::DistnameInfo { dist, version, .. } = sd.info();
        let env: Value = std::fs::read_to_string(staging.join(".bead/env.json")).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(Value::Null);
        // the root distribution's artifact: its blib/lib or blib/script is on the environment's @INC or PATH
        let artifact = strs(&env["inc"])
            .iter()
            .chain(strs(&env["path"]).iter())
            .filter_map(|p| Path::new(p).parent()?.parent().map(Path::to_path_buf))
            .find(|a| a.file_name().is_some_and(|n| n.to_string_lossy() == sd.name))
            .and_then(|a| crate::store::Artifact::load(&a).ok());
        let executables: BTreeMap<String, PathBuf> =
            artifact.map(|a| a.executables().into_iter().filter(|(n, p)| !n.contains('/') && !n.starts_with('.') && p.is_file()).collect()).unwrap_or_default();
        if executables.is_empty() {
            let m = &module;
            return Err(fail(
                format!(
                    "error: {dist} has no commands to install as a tool. To use {m} as a module:\n\n  bead add {m}           in a project\n  bead run --with {m}    in a script or a one-liner\n  bead lib install {m}   in a perl's site library or a local::lib"
                ),
                2,
            ));
        }
        Ok(Built { staging: staging.clone(), pure_perl: env["pure_perl"].as_bool().unwrap_or(false), dist, version, module, executables })
    })();
    if res.is_err() {
        discard(&staging);
        crate::event::release_summary(false);
    }
    res
}

/// Put a built tool in place of `old` (if any) and write its launchers into `bin`.
#[allow(clippy::too_many_arguments)]
fn commit(b: Built, spec: &str, with: &[String], perl: &Perl, old: Option<&Tool>, bin: &Path, force: bool, upgrading: bool) -> ExitCode {
    let tools = tools_dir();
    let final_dir = tools.join(&b.dist);
    // what's already in the bin directory under the tool's command names
    let mut conflicts = vec![];
    let mut taken_from: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for exe in b.executables.keys() {
        match owner(&bin.join(exe)) {
            None => {}
            Some(Some(d)) if d == b.dist => {}
            Some(Some(d)) => {
                conflicts.push(format!("{} belongs to the tool {d}", bin.join(exe).display()));
                taken_from.entry(d).or_default().push(exe.clone());
            }
            Some(None) => conflicts.push(format!("{} is already there, and bead didn't write it", bin.join(exe).display())),
        }
    }
    if !conflicts.is_empty() && !force {
        crate::event::release_summary(false);
        let list: String = conflicts.iter().map(|c| format!("\n  {c}")).collect();
        crate::print_error(format!("{} isn't installed: remove these, or use --force to replace them:{list}", b.dist));
        discard(&b.staging);
        return ExitCode::from(2);
    }
    let record = json!({
        "version": 1,
        "dist": b.dist,
        "module": b.module,
        "spec": spec,
        "with": with,
        "dist_version": b.version,
        "perl": {"path": perl.path.to_string_lossy(), "version": perl.cfg("version"), "archname": perl.archname},
        "executables": b.executables.keys().collect::<Vec<_>>(),
        "bin_dir": bin.to_string_lossy(),
        "pure_perl": b.pure_perl,
    });
    // tool.json's "version" is the format's; the release is dist_version
    let res = (|| -> std::io::Result<()> {
        std::fs::write(b.staging.join("tool.json"), serde_json::to_string_pretty(&record).unwrap_or_default() + "\n")?;
        let old_dir = tools.join(format!(".old-{}", std::process::id()));
        let had = final_dir.exists();
        if had {
            std::fs::rename(&final_dir, &old_dir)?;
        }
        if let Err(e) = std::fs::rename(&b.staging, &final_dir) {
            // put the old tool back
            if had {
                let _ = std::fs::rename(&old_dir, &final_dir);
            }
            return Err(e);
        }
        if had {
            std::fs::remove_dir_all(&old_dir)?;
        }
        // a module that moved to another distribution leaves the old tool's directory
        if let Some(o) = old
            && o.dir != final_dir
            && o.dir.starts_with(&tools)
        {
            std::fs::remove_dir_all(&o.dir)?;
        }
        // env.json's base is where it was built
        let env = final_dir.join(".bead/env.json");
        if let Ok(mut j) = std::fs::read_to_string(&env).map(|t| serde_json::from_str::<Value>(&t).unwrap_or(Value::Null))
            && j.is_object()
        {
            j["base"] = json!(final_dir.to_string_lossy());
            std::fs::write(&env, j.to_string())?;
        }
        std::fs::create_dir_all(bin)?;
        let setup = final_dir.join(".bead");
        for (exe, script) in &b.executables {
            let target = bin.join(exe);
            let tmp = bin.join(format!(".{exe}.bead-tool.{}", std::process::id()));
            std::fs::write(&tmp, launcher(&b.dist, &b.version, exe, &perl.path, &setup, script))?;
            std::fs::set_permissions(&tmp, std::os::unix::fs::PermissionsExt::from_mode(0o755))?;
            std::fs::rename(&tmp, &target)?;
        }
        Ok(())
    })();
    // what the build installed, said once the tool is in place; nothing when it isn't
    crate::event::release_summary(res.is_ok());
    if let Err(e) = res {
        crate::print_error(format!("installing {} into {}: {e}", b.dist, final_dir.display()));
        discard(&b.staging);
        return ExitCode::from(1);
    }
    // commands the old release had and this one doesn't
    if let Some(o) = old {
        let old_bin = o.bin_dir();
        for exe in o.executables() {
            if !b.executables.contains_key(&exe) || old_bin != bin {
                let f = old_bin.join(&exe);
                if owner(&f) == Some(Some(o.dist().to_string())) {
                    let _ = std::fs::remove_file(&f);
                }
            }
        }
    }
    // --force took commands from other tools: they no longer own them
    for (d, exes) in &taken_from {
        let f = tools.join(d).join("tool.json");
        if let Ok(mut j) = std::fs::read_to_string(&f).map(|t| serde_json::from_str::<Value>(&t).unwrap_or(Value::Null))
            && j.is_object()
        {
            let left: Vec<String> = strs(&j["executables"]).into_iter().filter(|e| !exes.contains(e)).collect();
            j["executables"] = json!(left);
            let _ = std::fs::write(&f, serde_json::to_string_pretty(&j).unwrap_or_default() + "\n");
        }
    }
    let names: Vec<&str> = b.executables.keys().map(String::as_str).collect();
    let (dist, v, exes) = (&b.dist, &b.version, names.join(", "));
    match old {
        Some(o) if o.perl_path() != perl.path => eprintln!("Rebuilt {dist} {v} for perl {} ({}): {exes}", perl.cfg("version"), perl.path.display()),
        Some(o) if o.version() != v => eprintln!("Upgraded {dist} {} -> {v}: {exes}", o.version()),
        Some(_) if upgrading => eprintln!("{dist} {v} is up to date: {exes}"),
        Some(_) => eprintln!("Reinstalled {dist} {v}: {exes}"),
        None => eprintln!("Installed {dist} {v}: {exes}"),
    }
    let on_path = std::env::var_os("PATH").is_some_and(|p| std::env::split_paths(&p).any(|d| d == bin));
    if !on_path {
        eprintln!("! {} isn't on your PATH: add it to run {}", bin.display(), names.join(", "));
    }
    ExitCode::SUCCESS
}

/// One `bead tool` change at a time
fn lock() -> Result<crate::atomic::FileLock, ExitCode> {
    let dir = tools_dir();
    std::fs::create_dir_all(&dir).and_then(|_| crate::atomic::FileLock::take(&dir.join(".lock"))).map_err(|e| {
        crate::print_error(format!("{}: {e}", dir.display()));
        ExitCode::from(1)
    })
}

fn install(spec: &str, with: &[String], perl: Option<&str>, force: bool, pure_perl: bool) -> ExitCode {
    let spec = normalize(spec);
    if let Err(e) = crate::script::with_line(&spec) {
        crate::print_error(e.replace("--with ", ""));
        return ExitCode::from(2);
    }
    let module = module_of(&spec).to_string();
    // --pure-perl, else the shell's PUREPERL_ONLY=1 / --pureperl-only
    let pp = pure_perl || crate::context::shell_pure_perl().is_some();
    let perl = match Perl::find_unpinned(perl) {
        Ok(p) => p,
        Err(e) => {
            crate::print_error(format!("{e:#}"));
            return ExitCode::from(1);
        }
    };
    if let Some(old) = installed().into_iter().find(|t| t.named(&module))
        && !force
        && old.spec() == spec
        && old.with() == with
        && old.perl_path() == perl.path
        && old.pure_perl() == pp
    {
        eprintln!("{} {} is already installed: {}", old.dist(), old.version(), old.executables().join(", "));
        eprintln!("  bead tool upgrade {}    get a newer release", old.dist());
        return ExitCode::SUCCESS;
    }
    if let Some(hint) = lowercase_hint(&module) {
        eprintln!("{hint}");
        return ExitCode::from(2);
    }
    let _lock = match lock() {
        Ok(l) => l,
        Err(c) => return c,
    };
    let b = match build(&spec, with, &perl, false, pure_perl.then_some(true)) {
        Ok(b) => b,
        Err(c) => return c,
    };
    // reinstalling with another spec, --with or perl replaces the tool
    let old = find(&b.dist);
    let bin = bin_dir();
    commit(b, &spec, with, &perl, old.as_ref(), &bin, force, false)
}

fn list() -> ExitCode {
    let tools = installed();
    if tools.is_empty() {
        eprintln!("No tools installed (bead tool install App::Ack, say).");
        return ExitCode::SUCCESS;
    }
    for t in &tools {
        let perl = t.perl_path();
        let pv = t.j["perl"]["version"].as_str().unwrap_or("?");
        println!("{} {} (perl {pv}, {})", t.dist(), t.version(), perl.display());
        if !t.with().is_empty() {
            println!("  with {}", t.with().join(", "));
        }
        let bin = t.bin_dir();
        for exe in t.executables() {
            let note = match owner(&bin.join(&exe)) {
                Some(Some(d)) if d == t.dist() => String::new(),
                None => " (its launcher is missing: bead tool install --force to restore it)".into(),
                _ => " (replaced by another file)".into(),
            };
            println!("  - {exe}{note}");
        }
        if !perl.is_file() {
            println!("  ! its perl is gone: bead tool upgrade --perl VERSION {}", t.dist());
        }
    }
    ExitCode::SUCCESS
}

fn upgrade(all: bool, perl: Option<&str>, force: bool, names: &[String]) -> ExitCode {
    let tools: Vec<Tool> = if all {
        installed()
    } else {
        let mut v = vec![];
        for n in names {
            match find(n) {
                Some(t) => v.push(t),
                None => {
                    eprintln!("error: no tool named {n} (bead tool list shows them)");
                    return ExitCode::from(2);
                }
            }
        }
        v
    };
    if tools.is_empty() {
        eprintln!("No tools installed.");
        return ExitCode::SUCCESS;
    }
    if tools.len() > 1 {
        // one environment per bead process: each tool in its own
        let exe = std::env::current_exe().unwrap_or_else(|_| PathBuf::from(crate::NAME));
        let mut worst = ExitCode::SUCCESS;
        for t in &tools {
            let mut c = std::process::Command::new(&exe);
            c.args(["tool", "upgrade"]);
            if let Some(p) = perl {
                c.args(["--perl", p]);
            }
            if force {
                c.arg("--force");
            }
            // the command line's indexes hold for each (PER-239)
            c.args(crate::indexes::cli_args());
            c.arg(t.dist());
            match c.status() {
                Ok(s) if s.success() => {}
                _ => worst = ExitCode::from(1),
            }
        }
        return worst;
    }
    let t = &tools[0];
    let p = match perl {
        Some(p) => Perl::find_unpinned(Some(p)),
        None if !t.perl_path().is_file() => {
            crate::print_error(format!("{}'s perl {} is gone: bead tool upgrade --perl VERSION {}", t.dist(), t.perl_path().display(), t.dist()));
            return ExitCode::from(1);
        }
        None => Perl::detect_cached(&t.perl_path()).and_then(Perl::check_minimum),
    };
    let p = match p {
        Ok(p) => p,
        Err(e) => {
            crate::print_error(format!("{e:#}"));
            return ExitCode::from(1);
        }
    };
    let _lock = match lock() {
        Ok(l) => l,
        Err(c) => return c,
    };
    let (spec, with) = (t.spec().to_string(), t.with());
    // as it was installed: pure-Perl or not
    let b = match build(&spec, &with, &p, true, Some(t.pure_perl())) {
        Ok(b) => b,
        Err(c) => {
            eprintln!("! {} is unchanged", t.dist());
            return c;
        }
    };
    commit(b, &spec, &with, &p, Some(t), &t.bin_dir(), force, true)
}

fn uninstall(all: bool, force: bool, names: &[String]) -> ExitCode {
    let _lock = match lock() {
        Ok(l) => l,
        Err(c) => return c,
    };
    let mut code = ExitCode::SUCCESS;
    let tools: Vec<Tool> = if all {
        installed()
    } else {
        let mut v: Vec<Tool> = vec![];
        for n in names {
            match find(n) {
                Some(t) if v.iter().any(|x| x.dir == t.dir) => {}
                Some(t) => v.push(t),
                None => {
                    eprintln!("error: no tool named {n} (bead tool list shows them)");
                    code = ExitCode::from(2);
                }
            }
        }
        v
    };
    for t in &tools {
        let bin = t.bin_dir();
        let mut removed = vec![];
        for exe in t.executables() {
            let f = bin.join(&exe);
            match owner(&f) {
                None => {}
                Some(Some(d)) if d == t.dist() => {
                    if std::fs::remove_file(&f).is_ok() {
                        removed.push(exe);
                    }
                }
                Some(_) if force => {
                    if std::fs::remove_file(&f).is_ok() {
                        removed.push(exe);
                    }
                }
                Some(_) => eprintln!("! left {}: bead didn't write it for {} (--force removes it)", f.display(), t.dist()),
            }
        }
        if t.dir.starts_with(tools_dir())
            && let Err(e) = std::fs::remove_dir_all(&t.dir)
        {
            crate::print_error(format!("{}: {e}", t.dir.display()));
            code = ExitCode::from(1);
            continue;
        }
        if removed.is_empty() {
            eprintln!("Removed {}", t.dist());
        } else {
            eprintln!("Removed {}: {}", t.dist(), removed.join(", "));
        }
    }
    code
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names() {
        assert_eq!(normalize("App-Ack"), "App::Ack");
        assert_eq!(normalize("App-Ack>=3"), "App::Ack>=3");
        assert_eq!(normalize("App::Ack"), "App::Ack");
        assert_eq!(normalize("ack"), "ack");
        assert_eq!(module_of("Perl::Tidy>=2020"), "Perl::Tidy");
        let t = Tool { dir: PathBuf::from("/x/ack"), j: json!({"dist": "ack", "module": "App::Ack", "executables": ["ack"]}) };
        assert!(t.named("App::Ack") && t.named("ack") && t.named("Ack"));
        assert!(!t.named("App::Ack::Filter") && !t.named("ac"));
        let t = Tool { dir: PathBuf::from("/x/Perl-Tidy"), j: json!({"dist": "Perl-Tidy", "module": "Perl::Tidy", "executables": ["perltidy"]}) };
        assert!(t.named("Perl::Tidy") && t.named("Perl-Tidy") && t.named("perltidy"));
    }

    #[test]
    fn launchers() {
        let dir = std::env::temp_dir().join(format!("bead-tool-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let script = dir.join("x");
        std::fs::write(&script, "#!/usr/bin/perl -wT\nprint 1;\n").unwrap();
        let text = launcher("X-Y", "1.0", "x", Path::new("/p/it's/perl"), Path::new("/t/X-Y/.bead"), &script);
        assert!(text.starts_with("#!/bin/sh\n# bead-tool: X-Y\n"));
        assert!(text.contains("exec '/p/it'\\''s/perl' -T -I'/t/X-Y/.bead' -MBead::Setup"), "{text}");
        assert!(text.contains("unset PERL5LIB"));
        let f = dir.join("launcher");
        std::fs::write(&f, &text).unwrap();
        assert_eq!(owner(&f), Some(Some("X-Y".into())));
        std::fs::write(&f, "#!/bin/sh\necho hi\n").unwrap();
        assert_eq!(owner(&f), Some(None));
        assert_eq!(owner(&dir.join("none")), None);
        std::fs::write(&script, "#!/bin/sh\necho hi\n").unwrap();
        let text = launcher("X-Y", "1.0", "x", Path::new("/p/bin/perl"), Path::new("/t/X-Y/.bead"), &script);
        assert!(text.contains("PATH='/p/bin':$PATH exec '"), "{text}");
        // tools bound to a perl
        let tools = dir.join("tools");
        std::fs::create_dir_all(tools.join("A")).unwrap();
        std::fs::write(tools.join("A/tool.json"), json!({"dist": "A", "perl": {"path": "/h/perls/5.44.0/bin/perl"}}).to_string()).unwrap();
        assert_eq!(using_perl_in(&tools, Path::new("/h/perls/5.44.0")), vec!["A".to_string()]);
        assert!(using_perl_in(&tools, Path::new("/h/perls/5.42.0")).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
