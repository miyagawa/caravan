//! `bead cpanm` (or a `cpanm` symlink): cpanm's command line on the engine.
//!
//! [`options::Options::parse`] reads cpanm's options; the engine's events are rendered as
//! cpanm's lines ([`event::Cpanm`]), and the exit code is cpanm's: 0, or 1 when a module
//! failed or the arguments were wrong.

// stage 5b deletes this: the front ends are aliases now (src/alias.rs)
#![allow(dead_code)]

use crate::*;

const CPANM_USAGE: &str = "Usage: cpanm [options] Module [...]\n\nTry `cpanm --help` or `man cpanm` for more options.\n";

fn run_engine(opts: options::Options, home: PathBuf) -> ExitCode {
    let settings = opts.settings.clone();
    let engine = match engine::Engine::new(opts, engine::Paths { home, cache_dir: cache_dir(), perl: None }) {
        Ok(e) => e,
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::from(1);
        }
    };
    let ok = engine.run();
    // cpanm's output says where build.log is; BEAD_SHOW_LOGS=1 adds the failed steps' log
    // tails, as for the other commands (cpanminus #552). Unset, the output stays cpanm's.
    if bead_toml::env_bool("BEAD_SHOW_LOGS") == Some(true) && !ok {
        log::print_failures(Some(true), &settings);
    } else {
        let _ = log::take_failures();
    }
    if ok { ExitCode::SUCCESS } else { ExitCode::from(1) }
}

pub fn main(args: &[String]) -> ExitCode {
    let mut opts = match options::Options::parse(args) {
        Ok(o) => o,
        Err(e) => {
            eprintln!("{e}");
            eprintln!("Usage: cpanm [options] Module [...]\n\nTry `cpanm --help` for more options.");
            return ExitCode::from(1);
        }
    };
    match opts.action {
        Some(options::Action::Version) => {
            println!("cpanm ({}) version {}", NAME, env!("CARGO_PKG_VERSION"));
            return ExitCode::SUCCESS;
        }
        Some(options::Action::Help) => {
            print!("{}", help::front_end_help("cpanm"));
            return ExitCode::SUCCESS;
        }
        Some(options::Action::SelfUpgrade) => {
            eprintln!("--self-upgrade is not supported by {NAME}");
            return ExitCode::from(1);
        }
        None => {}
    }
    // `cpan-outdated -p | cpanm`: with no targets, cpanm reads them from a stdin that isn't
    // a terminal, one or more a line, `#` starting a comment (cpanminus #506)
    if opts.argv.is_empty() && !std::io::IsTerminal::is_terminal(&std::io::stdin()) {
        opts.argv = options::targets_from(std::io::stdin().lock());
        // none there (nothing is outdated): nothing to do, and no usage, as cpanm
        if opts.argv.is_empty() && !opts.installdeps {
            return ExitCode::SUCCESS;
        }
    }
    if opts.argv.is_empty() && !opts.installdeps {
        print!("{CPANM_USAGE}");
        return ExitCode::from(1);
    }
    // dev releases are found on MetaCPAN, which a mirror-only run doesn't ask (cpanminus #340)
    if opts.dev_release && opts.mirror_only && opts.cmd != options::Cmd::Uninstall {
        eprintln!("! --dev has no effect with --mirror-only or --from: development releases are looked up on MetaCPAN, which they leave out");
    }
    let home = std::env::var_os("PERL_CPANM_HOME").map(PathBuf::from).unwrap_or_else(|| home_dir().join(".cpanm"));
    opts.cpanm_log = true;
    // one configure script at a time has the terminal
    if opts.interactive {
        opts.jobs = 1;
    }
    run_engine(opts, home)
}
