//! caravan: a fast CPAN installer and project manager ("uv for Perl").
//!
//!   caravan <subcommand> ...      the main CLI
//!   caravan cpanm / cpm / carton / carmel ...   aliases (also by argv[0]): `alias.rs` turns
//!                                            them into main-CLI command lines

// built as a library by fuzz/: `main` and what only it reaches aren't used there
#![cfg_attr(fuzzing, allow(dead_code))]

mod alias;
mod atomic;
mod audit;
mod caravan_toml;
mod cli;
mod clock;
mod context;
mod cooldown;
mod cpanfile;
mod cpanfile_edit;
mod dirs;
mod dist;
mod distroprefs;
mod engine;
mod errors;
mod event;
#[cfg(fuzzing)]
pub mod fuzz;
mod hash;
mod help;
mod http;
mod index;
mod indexes;
mod info;
mod lib_info;
mod lib_install;
mod libs;
mod locate;
mod log;
mod make;
mod meta;
mod module_name;
mod netrc;
mod options;
mod paths;
mod pause;
mod pause_keys;
mod perl;
mod perls;
mod platform;
mod pmfile;
mod project;
mod project_state;
mod reference;
mod requirements;
mod resolve;
mod runner;
mod scan;
mod script;
mod settings;
mod snapshot;
mod sources;
mod static_install;
mod store;
mod sync;
mod target;
#[cfg(test)]
mod testutil;
mod tool;
mod trace;
mod unpack;
mod version;

use std::process::ExitCode;

/// The program name, in one place so a rename is cheap (the Cargo package/binary name).
#[cfg(not(fuzzing))]
pub const NAME: &str = env!("CARGO_BIN_NAME");
/// The fuzz crate builds this file as a library, which has no binary name
#[cfg(fuzzing)]
pub const NAME: &str = "caravan";

fn main() -> ExitCode {
    platform::init();
    // not a command of caravan's: the way the tests run a Makefile with the make that
    // Caravan's build steps use, by make's own command line
    let mut args = std::env::args_os().skip(1);
    if args.next().is_some_and(|a| a == "make") {
        if std::env::var_os("CARAVAN_MAKE_TESTING").is_none() {
            return errors::exit_with(2, "caravan make is for testing the make that Caravan's build steps use, and runs only with CARAVAN_MAKE_TESTING=1");
        }
        return ExitCode::from(make::main(args.map(|a| a.to_string_lossy().into_owned()).collect()) as u8);
    }
    dirs::absolute_home_vars();
    trace::start();
    let code = platform::with_main_stack(cli::real_main);
    trace::report();
    code
}
