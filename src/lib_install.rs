//! Installing modules into a library: `caravan lib install` and `caravan lib look`.
//!
//! Everything is built into the artifact repository through a staging lib, then the
//! targets' runtime closure is installed into the lib (`InstallExtra::dest`).

use crate::dirs::{cache_dir, caravan_home};
use crate::errors::{exit_with, print_error};
use crate::{engine, event, indexes, libs, log, options, perl, store, trace};
use std::process::ExitCode;

/// What `caravan lib install` installs modules with
#[derive(Default)]
pub(crate) struct InstallArgs {
    /// What to install: modules (Foo::Bar, Foo@1.2, 'Foo>=1.0,<2'), PAUSE paths, URLs,
    /// tarballs or directories, typed (`crate::target`). This never changes a cpanfile:
    /// `caravan add` does
    pub(crate) targets: Vec<crate::engine::Target>,
    /// Run each distribution's tests while installing (off by default; see `caravan test-deps`)
    pub(crate) test: bool,
    /// Number of parallel build jobs (default: CPU count)
    pub(crate) jobs: Option<usize>,
    /// Reinstall even if the module is already up to date
    pub(crate) reinstall: bool,
    /// Install even if tests fail
    pub(crate) force: bool,
    /// perl to build with, a version or a path (default: $CARAVAN_PERL, .perl-version, a perl
    /// satisfying the cpanfile's `requires 'perl'`, then the perl in PATH)
    pub(crate) perl: Option<String>,
    /// Also install the targets' and dependencies' recommended modules
    pub(crate) with_recommends: bool,
    /// Also install suggested modules
    pub(crate) with_suggests: bool,
    /// Enable an optional feature of the targets (repeatable)
    pub(crate) features: Vec<String>,
    /// Enable all optional features of the targets
    pub(crate) all_features: bool,
    /// Print the failing steps' build log tails or not (None: when stderr isn't a terminal)
    pub(crate) show_logs: Option<bool>,
    /// Show each build's output
    pub(crate) verbose: bool,
    /// Print only errors
    pub(crate) quiet: bool,
    /// `caravan lib install --dry-run`: print the plan (the dists the targets need, as a tree),
    /// build and install nothing
    pub(crate) dry_run: bool,
    /// with `dry_run`: each dist's requirements in the plan
    pub(crate) list_requirements: bool,
    /// `caravan lib look`: unpack the target's release afresh in a work directory and open a
    /// shell there, as `cpanm --look` does; nothing is built or installed
    pub(crate) look: bool,
}

/// What `caravan lib install` adds to an install of modules
pub(crate) struct InstallExtra {
    /// the destination and its rules (refuse an unwritable site library, the perl outside
    /// any project, the shell's lib variables ignored)
    pub dest: libs::Dest,
    /// `caravan lib install --use-install-command`: each dist's own `make install` / `./Build
    /// install` instead of copying its build
    pub use_install_command: bool,
    /// the package indexes (`-i`, `--default-index`, CARAVAN_INDEX, CARAVAN_DEFAULT_INDEX); None:
    /// CPAN's
    pub indexes: Option<indexes::IndexSet>,
    pub dev: bool,
    /// pure-Perl builds; a build that compiled XS anyway is said in a warning
    pub pure_perl: bool,
}

pub(crate) fn install_with(a: InstallArgs, mut x: InstallExtra) -> ExitCode {
    let dest = &x.dest;
    // Like `carmel rollout`: build everything into the artifact repository through a staging lib,
    // then install only the targets' runtime closure into the lib. Configure/build-only
    // dependencies (and test modules some dists misdeclare as build requires) stay out.
    let mut rels = vec!["requires"];
    if a.with_recommends {
        rels.push("recommends");
    }
    if a.with_suggests {
        rels.push("suggests");
    }
    let home = caravan_home();
    let staging = home.join("tmp").join(format!("install-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&staging);
    let perl = match perl::Perl::find_for_lib(a.perl.as_deref()) {
        Ok(p) => p,
        Err(e) => return exit_with(1, format!("{e:#}")),
    };
    let Some(layout) = dest.layout(&perl) else {
        return exit_with(1, format!("{} doesn't say where its site library is: use -l DIR", perl.path.display()));
    };
    if let Err(code) = libs::preflight(dest, &perl, &layout, a.perl.is_some() || std::env::var("CARAVAN_PERL").is_ok_and(|v| !v.is_empty()), a.dry_run || a.look) {
        return code;
    }
    let where_ = dest.describe(&layout);
    let final_lib = dest.final_lib();
    let o = options::Options {
        final_lib: final_lib.clone(),
        self_contained: dest.contained(),
        notest: !a.test,
        force: a.force,
        force_flag: true,
        skip_installed: !(a.force || a.reinstall || a.look),
        cmd: if a.look { options::Cmd::Look } else { options::Cmd::Install },
        rebuild: a.reinstall,
        jobs: a.jobs.map(|j| j.max(1)).unwrap_or_else(|| options::Options::default().jobs),
        indexes: x.indexes.take(),
        install_types: rels.iter().map(|r| r.to_string()).collect(),
        features: a.features.iter().map(|f| (f.clone(), true)).chain(a.all_features.then(|| ("__all".to_string(), true))).collect(),
        verbose: a.verbose,
        dev_release: x.dev,
        pure_perl: x.pure_perl,
        replace_compiled: x.pure_perl,
        metadb_newest_first: true,
        // --dry-run: the engine walks the targets' requirements as cpanm --scandeps does,
        // configuring a dist only to read requirements its META leaves to its Makefile.PL
        scandeps: a.dry_run,
        scan_requirements: a.dry_run && a.list_requirements,
        ..Default::default()
    };
    let settings = o.settings.clone();
    let engine = match engine::Engine::new(o, engine::Paths { home, cache_dir: cache_dir(), perl, staging: staging.clone() }) {
        Ok(e) => e,
        Err(e) => return exit_with(1, format!("{e:#}")),
    };
    let report = engine.build_targets(a.targets);
    trace::mark(|| "engine done".into());
    let ok = report.ok();
    let failed_targets: Vec<String> = report.roots.iter().filter(|(_, o)| !o.ok()).map(|(t, _)| t.clone()).collect();
    if a.dry_run || a.look {
        // the plan is printed, or the shell has exited: nothing goes into the lib
        drop(engine);
        let _ = std::fs::remove_dir_all(&staging);
        if !a.verbose {
            log::print_failures(a.show_logs, &settings);
        }
        if !ok {
            return exit_with(1, format!("can't {} {}", if a.look { "look at" } else { "plan" }, failed_targets.join(", ")));
        }
        if !a.quiet && a.dry_run {
            eprintln!("Dry run: nothing was installed into {}", event::tilde(&where_));
        }
        return ExitCode::SUCCESS;
    }
    if ok && a.show_logs != Some(true) {
        // the targets installed: a failure on the way didn't matter, so its log tail isn't news
        let _ = log::take_failures();
    } else if !a.verbose {
        log::print_failures(a.show_logs, &settings);
    }
    // after the steps' own lines, which targets the failure stopped
    if !ok {
        // a target's URL as given, with its login and query values masked
        let failed: Vec<String> = failed_targets.iter().map(|t| log::redact_uri(t)).collect();
        print_error(format!("couldn't install {}", failed.join(", ")));
    }
    let mut loaded = vec![];
    for p in engine.artifacts() {
        match store::Artifact::load(&p) {
            Ok(a) => loaded.push(a),
            Err(e) => {
                return exit_with(1, format!("Can't read the artifact {}: {}", p.display(), e));
            }
        }
    }
    // a pure-Perl install: a build that compiled XS anyway, built now or reused, is said,
    // and installs as it is
    if x.pure_perl {
        store::warn_compiled(&loaded.iter().collect::<Vec<_>>(), engine.perl().cfg("dlext"));
    }
    // what's installed is a closure of the run's graph: the targets and what they need at
    // run time. Configure/build-only (and misdeclared test) dependencies stay out; a
    // requirement no build of the run provides is satisfied elsewhere (core, or installed)
    let graph = engine.graph(&report);
    let by_path: std::collections::HashMap<&std::path::Path, &store::Artifact> = loaded.iter().map(|a| (a.path.as_path(), a)).collect();
    let node = |i: usize| by_path[graph.nodes[i].0.as_path()];
    let mut by_pkg: std::collections::HashMap<&str, usize> = Default::default();
    for i in 0..graph.nodes.len() {
        for k in node(i).provides().keys() {
            by_pkg.entry(k.as_str()).or_insert(i);
        }
    }
    let provider = |m: &str| by_pkg.get(m).copied();
    let nodes: Vec<usize> = graph.runtime_closure(|_| true, provider);
    // the builds in an order that doesn't depend on which finished first: the first of two
    // dists that install the same file wins (Carton #293)
    let nodes = graph.walk_order(&nodes, provider);
    let closure: Vec<&store::Artifact> = nodes.iter().map(|&i| node(i)).collect();
    trace::mark(|| format!("closure: {} of {} dists ({} with edges)", closure.len(), loaded.len(), graph.edges.iter().filter(|e| !e.is_empty()).count()));
    // no man pages: a build in the artifact repository may have them
    let mut layout = layout;
    layout.man1 = None;
    layout.man3 = None;
    let lib_perl = engine.perl().clone();
    // what each dist's .packlist lists there now, for what its new install leaves behind in
    // the arch directory (`drop_left_behind`)
    let before: Vec<Vec<std::path::PathBuf>> = closure.iter().map(|a| libs::read_packlist(&store::packlist_path(a, &layout))).collect();
    let copy = Copy { engine: &engine, layout: &layout, settings: &settings };
    let results = if x.use_install_command {
        // the install base: none for a perl's site library
        let base = final_lib.clone().map(std::path::PathBuf::from);
        let order: Vec<&store::Artifact> = graph.runtime_order(&nodes, provider).into_iter().map(node).collect();
        copy.with_install_commands(&order, base.as_deref())
    } else {
        copy.all(&closure)
    };
    drop(engine);
    let _ = std::fs::remove_dir_all(&staging);
    let mut failed = 0;
    let mut installed = vec![];
    for (a, r) in results {
        match r {
            Ok(files) => {
                if let Some(i) = closure.iter().position(|c| std::ptr::eq(*c, a))
                    && let Some(old) = before.get(i)
                {
                    drop_left_behind(old, &files, &layout);
                }
                installed.push((a, files))
            }
            Err(e) => {
                print_error(format!("installing {} into {} failed: {}", a.distname(), where_, e));
                failed += 1;
            }
        }
    }
    let failed_any = failed > 0;
    trace::mark(|| "installed".into());
    let kept = loaded.len().saturating_sub(closure.len());
    // the dists that went in, not those that were to
    if !installed.is_empty() {
        event::report(&event::Event::Installed { n: installed.len(), into: &where_, kept, perl: Some(lib_perl.cfg("version")), pure_perl: x.pure_perl });
    }
    if failed_any {
        print_error(format!("{} of {} failed to install into {}", failed, if closure.len() == 1 { "1 dist".to_string() } else { format!("{} dists", closure.len()) }, where_));
    }
    libs::finish(dest, &lib_perl, &layout, &installed);
    if ok && !failed_any { ExitCode::SUCCESS } else { ExitCode::from(1) }
}

type Copied<'a> = Vec<(&'a store::Artifact, anyhow::Result<Vec<std::path::PathBuf>>)>;

/// Puts builds into a lib; each one's files, or what went wrong
struct Copy<'e> {
    engine: &'e engine::Engine,
    layout: &'e store::Layout,
    settings: &'e crate::settings::Settings,
}

impl Copy<'_> {
    fn job(&self, a: &store::Artifact, meta_only: bool) -> store::Rollout {
        store::Rollout { dir: a.path.clone(), packlist: Some(store::packlist_path(a, self.layout)), meta: Some(store::meta_dir(a, self.layout)), meta_only }
    }

    fn all<'a>(&self, arts: &[&'a store::Artifact]) -> Copied<'a> {
        let jobs: Vec<store::Rollout> = arts.iter().map(|a| self.job(a, false)).collect();
        arts.iter().copied().zip(store::rollout_all(&self.engine.perl().path, &jobs, self.layout, self.settings)).collect()
    }

    fn one(&self, a: &store::Artifact, meta_only: bool) -> anyhow::Result<Vec<std::path::PathBuf>> {
        store::rollout_all(&self.engine.perl().path, &[self.job(a, meta_only)], self.layout, self.settings).pop().unwrap_or_else(|| Ok(vec![]))
    }

    /// One at a time in `order`, dependencies first, as cpanm installs; then the install
    /// record, as cpm does after a real install. A build with no Makefile or Build (a
    /// static install) is copied.
    fn with_install_commands<'a>(&self, order: &[&'a store::Artifact], base: Option<&std::path::Path>) -> Copied<'a> {
        // each install overwrites what an earlier one wrote: the last one's copy is used
        let dirs: Vec<&std::path::Path> = order.iter().map(|a| a.path.as_path()).collect();
        let manifests: Vec<store::Manifest> = dirs.iter().map(|d| store::Manifest::load(d).unwrap_or_default()).collect();
        store::warn_clashes(&dirs, &manifests, true);
        let install = |a: &store::Artifact| {
            if !self.engine.install_command(&a.path, base).map_err(|e| anyhow::anyhow!(e))? {
                return self.one(a, false);
            }
            let files = libs::read_packlist(&store::packlist_path(a, self.layout));
            store::relink_installed(&a.path, self.layout, &files);
            self.one(a, true).map(|_| files)
        };
        order.iter().map(|&a| (a, install(a))).collect()
    }
}

/// After a dist's install into a lib: the files its earlier install there wrote in the arch
/// directory that this one didn't are removed. A compiled install's modules are there, and
/// they'd stand in front of a pure-Perl one's in lib/perl5 (and its extension with them).
fn drop_left_behind(old: &[std::path::PathBuf], new: &[std::path::PathBuf], layout: &store::Layout) {
    let new: std::collections::HashSet<&std::path::Path> = new.iter().map(|p| p.as_path()).collect();
    for f in old {
        if f.starts_with(&layout.arch) && !new.contains(f.as_path()) && f.file_name().is_some_and(|n| n != ".packlist") && f.is_file() {
            let _ = std::fs::remove_file(f);
        }
    }
}
