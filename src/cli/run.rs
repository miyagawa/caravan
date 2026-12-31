//! `caravan run`: a script's own environment, or the project's.

use crate::errors::exit_with;
use crate::locate::{enter_project, find_project};
use crate::project::{self, ProjectCommand};
use crate::{perls, project_state, scan, script};
use std::path::Path;
use std::process::ExitCode;

pub(super) fn run_main(args: Vec<String>) -> Result<ExitCode, ExitCode> {
    let mut r = script::parse(args).map_err(|e| exit_with(2, e))?;
    script::set_run_verbosity(&r);
    // the script's own environment, as uv run gives a script with inline metadata
    // with --auto, the script can come after perl's switches (-MFoo script.pl)
    let target = if r.auto { scan::command_line(&r.rest).script } else { r.rest.first().cloned() };
    let block = target.filter(|t| Path::new(t).is_file()).and_then(|t| std::fs::read(t).ok()).and_then(|b| script::inline_block(&String::from_utf8_lossy(&b)));
    // --cpanfile names the project's environment: a script's own isn't it (--with adds
    // to the project's)
    if project_state::named().is_some() && r.script {
        return Err(exit_with(2, "caravan run --cpanfile runs with a project's cpanfile; --script makes a script's own environment"));
    }
    let block = block.filter(|_| project_state::named().is_none());
    // `caravan run ./tool` for a `#!/usr/bin/env -S caravan run --script` tool: as its #! runs it
    if project_state::named().is_none() && r.rest.first().and_then(|t| script::caravan_shebang(Path::new(t))) == Some(true) {
        r.script = true;
    }
    if r.write && !r.auto {
        return Err(exit_with(2, "caravan run --write writes what --auto finds: caravan run --auto --write SCRIPT"));
    }
    if r.dry_run && !r.auto {
        return Err(exit_with(2, "caravan run --dry-run prints what --auto finds: caravan run --auto --dry-run SCRIPT"));
    }
    if r.auto && project_state::named().is_some() {
        return Err(exit_with(2, "caravan run --auto gives a script its own environment; --cpanfile runs with a project's"));
    }
    if r.auto && r.frozen {
        return Err(exit_with(2, "caravan run --frozen is for a project's cpanfile.snapshot, not a script's own modules"));
    }
    // --write edits the script's block and stops: it doesn't run the script
    if r.write && !r.dry_run {
        return Ok(script::write(&r, block.as_deref()));
    }
    if r.write {
        script::write_target(&r).map_err(|e| exit_with(2, e))?;
    }
    let (block, auto) = if r.auto {
        let (block, auto) = script::auto(&r, block).map_err(|e| exit_with(2, e))?;
        (block, Some(auto))
    } else {
        (block, None)
    };
    // --dry-run shows the guess on stdout (no script runs), and installs, runs and
    // writes nothing
    if let Some(a) = auto.as_ref().filter(|_| r.dry_run) {
        println!("{}", a.message(r.write));
        // --write --dry-run: the block as --write would leave it
        if r.write && !a.added.is_empty() {
            print!("{}", script::write_preview(&a.script, &a.added).map_err(|e| exit_with(1, e))?);
        }
        return Ok(ExitCode::SUCCESS);
    }
    if auto.is_some() || script::wanted(&r, block.as_deref(), find_project().is_some()) {
        if r.frozen {
            return Err(exit_with(2, "caravan run --frozen is for a project's cpanfile.snapshot, not a script's own modules"));
        }
        project_state::ignore_named();
        return Ok(script::run(r, block, auto));
    }
    let mut ctx = enter_project("run", false)?;
    // a pinned perl that isn't installed fails before the install, as exec does
    perls::check_pin(Some(&ctx)).map_err(|e| exit_with(1, e))?;
    // the project installed first when it's out of date; exec never installs
    project_state::prepare_run(&ctx, r.frozen)?;
    ctx.prepared = true;
    // --with: the extras on top of the project's modules, in an environment of their own
    if !r.with.is_empty() {
        return Ok(script::run_layered(&ctx, r));
    }
    let perl = r.rest.first().map(|t| script::perl_for(t, false)).unwrap_or_default();
    Ok(project::run(ctx, ProjectCommand::Exec { argv: perl.into_iter().chain(r.rest).collect() }))
}
