//! `bead carmel` (or a `carmel` symlink): Carmel's command line on the project operations.
//!
//! Its commands, options, messages and exit codes are Carmel's; what they do is
//! [`App`]'s, shared with the main CLI's project commands and `bead carton`.

// stage 5b deletes this: the front ends are aliases now (src/alias.rs)
#![allow(dead_code)]

use super::*;

pub fn main(mut args: Vec<String>) -> ExitCode {
    let ctx = Ctx::default();
    if args.first().map(|a| a.as_str()) == Some("exec") {
        return match Runner::new(&ctx, Front::Carmel).and_then(|r| r.execute(&args[1..])) {
            Ok(code) => ExitCode::from(code),
            Err(e) => die(e),
        };
    }
    let run_args = split_run_args(&mut args);
    let (verbose, cmd_override) = take_options(&mut args, false, true);
    if let Some(c) = cmd_override {
        args.insert(0, c.to_string());
    }
    let cmd = if args.is_empty() { "install".to_string() } else { args.remove(0) };
    let app = App::new(verbose, ctx, Front::Carmel);
    // a recipe file that doesn't parse: stop, rather than build without its recipes. Read
    // before `audit --fix` is turned down as no command of Carmel's, too
    let builds = matches!(cmd.as_str(), "install" | "update" | "reinstall") || cmd == "audit" && args.iter().any(|a| a == "--fix");
    if builds && let Err(e) = app.check_prefs() {
        return die(e);
    }
    if cmd == "run" {
        let args = run_args.unwrap_or(args);
        return match Runner::new(&app.ctx, Front::Carmel).and_then(|r| r.run(&args)) {
            Ok(code) => ExitCode::from(code),
            // Carmel runs it outside its try: its die exits 255
            Err(e) => {
                let _ = die(e);
                ExitCode::from(255)
            }
        };
    }
    if cmd == "help" {
        // exit 1, as Carmel's pod2usage(1)
        app.cmd_help();
        return ExitCode::from(1);
    }
    match command(&app, &cmd, &args) {
        Some(Ok(())) => ExitCode::SUCCESS,
        Some(Err(e)) => die(e),
        None => unknown_command(&cmd),
    }
}

/// A command Carmel doesn't have. Carmel dies before its try: exit 255
pub(super) fn unknown_command(cmd: &str) -> ExitCode {
    eprintln!("Can't find command '{cmd}': run `carmel help` to see the list of commands.");
    ExitCode::from(255)
}

/// Carmel's run catches a command's die, warns and exits 1
fn die(e: anyhow::Error) -> ExitCode {
    let msg = e.to_string();
    if msg.ends_with('\n') {
        eprint!("{msg}");
    } else {
        eprintln!("{msg}");
    }
    ExitCode::from(1)
}
