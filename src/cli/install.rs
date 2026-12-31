//! `caravan install`: its options as the project's install, and the ones it refuses.

use super::args::ProjectInstallArgs;
use super::no_install_tests;
use crate::errors::exit_with;
use crate::event::Verbosity;
use crate::locate::enter_project;
use crate::project::{self, ProjectCommand};
use crate::sources;
use std::process::ExitCode;

/// `caravan install`: the project, Carmel-style (artifacts + snapshot), copied into local/ only with --local
pub(super) fn install_main(a: ProjectInstallArgs) -> Result<ExitCode, ExitCode> {
    refuse(&a)?;
    let mut ctx = enter_project("install", true)?;
    // the command line, else caravan.toml (`[install] features`), else the default
    let features = if a.all_features {
        project::FeatureChoice::All
    } else if a.no_features {
        project::FeatureChoice::Explicit(vec![])
    } else if !a.features.is_empty() {
        project::FeatureChoice::Explicit(a.features.clone())
    } else {
        project::FeatureChoice::Default
    };
    ctx.opts = project::ProjectOpts {
        jobs: a.jobs,
        show_logs: switch(a.show_logs, a.no_show_logs),
        features,
        with_test: a.with_test,
        with_develop: a.with_develop,
        pure_perl: switch(a.pure_perl, a.no_pure_perl),
        choose_pure_perl: true,
    };
    if a.cached {
        if !std::path::Path::new("vendor/cache/modules/02packages.details.txt.gz").exists() {
            return Err(exit_with(2, "caravan install --cached needs vendor/cache; run `caravan package` where the project installs"));
        }
        ctx.cached = true;
        sources::restrict(&sources::Sources::new(sources::Mode::Offline, None));
    }
    ctx.rollout_local = a.local;
    Ok(project::run_at(ctx, Verbosity::from_flags(a.quiet, a.verbose), Ok(ProjectCommand::Install { frozen: a.frozen })))
}

/// A pair of options, `--x` and `--no-x`: which was given
pub(crate) fn switch(on: bool, off: bool) -> Option<bool> {
    if on { Some(true) } else { off.then_some(false) }
}

/// What `caravan install` doesn't take, with the command that does it
fn refuse(a: &ProjectInstallArgs) -> Result<(), ExitCode> {
    if !a.targets.is_empty() || a.global {
        // modules or -g (caravan install -L DIR Foo / -g Foo): refused, naming the commands that
        // install modules (caravan add, caravan lib install, caravan tool install)
        let names = if a.targets.is_empty() { "Foo".to_string() } else { a.targets.join(" ") };
        eprintln!("error: caravan install installs the project and takes no modules\n");
        let lines = [
            (format!("caravan add {names}"), "add to this project's cpanfile and install".to_string()),
            match &a.local_lib {
                Some(dir) => (format!("caravan lib install -l {dir} {names}"), format!("install into the local::lib {dir}")),
                None => (format!("caravan lib install {names}"), "install into the perl's site library, outside any project".to_string()),
            },
            (format!("caravan tool install {}", a.targets.first().map(String::as_str).unwrap_or("Foo")), "put its commands on your PATH, in an environment of their own".to_string()),
        ];
        let w = lines.iter().map(|(c, _)| c.len()).max().unwrap_or(0);
        for (c, what) in &lines {
            eprintln!("  {c:<w$}  {what}");
        }
        return Err(ExitCode::from(2));
    }
    // project installs don't run dependencies' tests
    if a.test || a.no_test {
        return Err(exit_with(2, no_install_tests("install")));
    }
    if a.force {
        return Err(exit_with(2, "-f only meant installing despite failed tests, which caravan install doesn't run"));
    }
    // a project's copy only goes into its local/
    if let Some(dir) = &a.local_lib {
        eprintln!("error: caravan install doesn't take -L {dir}: a project's modules are copied only into its local/\n");
        eprintln!("  caravan install --local              copy this project's modules into local/");
        eprintln!("  caravan lib install -L {dir} MODULE  install modules into {dir}, outside the project");
        return Err(ExitCode::from(2));
    }
    Ok(())
}
