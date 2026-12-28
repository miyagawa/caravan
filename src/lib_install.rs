//! Installing modules into a library: `bead lib install` and the cpm front end's `install`.
//!
//! Everything is built into the artifact repository through a staging lib, then the
//! targets' runtime closure is installed into the lib. What differs between the two (the
//! destination's rules, the wording of errors, the summary) follows `InstallExtra::lib_dest`.

use crate::*;

/// What `bead cpm install` and `bead lib install` install modules with
#[derive(Default)]
pub(crate) struct InstallArgs {
    /// What to install: modules (Foo::Bar, Foo@1.2, 'Foo>=1.0,<2'), PAUSE paths, URLs,
    /// tarballs or directories (cpm's front end fills it from a cpanfile when none is
    /// given). This never changes a cpanfile: `bead add` does
    pub(crate) targets: Vec<String>,
    /// The main CLI's targets, typed (`crate::target`): when given, `targets` is only how
    /// they were spelled
    pub(crate) typed: Vec<crate::engine::Target>,
    /// Library directory to install into (self-contained, like cpanm -L); in a project, the
    /// project's modules are copied into it
    pub(crate) local_lib: Option<String>,
    /// Install into the perl's site library, or an active local::lib's install base, like cpm -g
    pub(crate) global: bool,
    /// Run each distribution's tests while installing (off by default; see `bead test-deps`)
    pub(crate) test: bool,
    /// Number of parallel build jobs (default: CPU count)
    pub(crate) jobs: Option<usize>,
    /// Reinstall even if the module is already up to date
    pub(crate) reinstall: bool,
    /// Install even if tests fail
    pub(crate) force: bool,
    /// CPAN mirror URL (repeatable)
    pub(crate) mirror: Vec<String>,
    /// Only use the mirror(s), not cpanmetadb/MetaCPAN
    pub(crate) mirror_only: bool,
    /// Where to look modules up, in order (repeatable, like cpm): 02packages[,URL],
    /// metadb, metacpan. Default: MetaDB, MetaCPAN, then the mirrors' 02packages
    pub(crate) resolver: Vec<String>,
    /// perl to build with, a version or a path (default: $BEAD_PERL, .perl-version, a perl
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
    /// Print the failing steps' build log tails (default when stderr isn't a terminal)
    pub(crate) show_logs: bool,
    /// Don't print build log tails on failure
    pub(crate) no_show_logs: bool,
    /// Show each build's output
    pub(crate) verbose: bool,
    /// Print only errors
    pub(crate) quiet: bool,
    /// `bead lib install --dry-run`: print the plan (the dists the targets need, as a tree),
    /// build and install nothing
    pub(crate) dry_run: bool,
    /// with `dry_run`: each dist's requirements in the plan
    pub(crate) list_requirements: bool,
    /// `bead lib look`: unpack the target's release afresh in a work directory and open a
    /// shell there, as `cpanm --look` does; nothing is built or installed
    pub(crate) look: bool,
}

/// What `bead lib install` and the cpm front end add to an install of modules
#[derive(Default)]
pub(crate) struct InstallExtra {
    /// `bead lib install`'s destination and its rules (refuse an unwritable site library, the
    /// perl outside any project, the shell's lib variables ignored); None: cpm's -L / -g
    pub lib_dest: Option<libs::Dest>,
    /// `bead lib install --use-install-command`: each dist's own `make install` / `./Build
    /// install` instead of copying its build
    pub use_install_command: bool,
    /// versions to prefer (cpm: cpanfile.snapshot), falling back to the usual lookups
    pub pins: Option<index::PackagesIndex>,
    /// `bead lib install`'s package indexes (`-i`, `--default-index`, BEAD_INDEX,
    /// BEAD_DEFAULT_INDEX); None: cpm's mirrors
    pub indexes: Option<indexes::IndexSet>,
    pub cascade: bool,
    /// cpm's --reinstall: the targets are installed again from the builds there are, not
    /// built again (`InstallArgs::reinstall` rebuilds them)
    pub reinstall_from_builds: bool,
    pub dev: bool,
    pub pure_perl: bool,
    /// `bead lib install`'s pure-Perl check: with `pure_perl`, a build that compiled
    /// XS anyway is said in a warning. Off: cpm's --pp, which says nothing.
    pub pure_perl_check: bool,
    pub man_pages: bool,
    pub configure_timeout: Option<u64>,
    pub build_timeout: Option<u64>,
    pub test_timeout: Option<u64>,
    /// the cpanfile the targets came from: its per-module dist/url/mirror options apply
    pub cpanfile: Option<cpanfile::CpanFile>,
    /// `requires 'perl', ...` of that cpanfile
    pub perl_req: Option<String>,
    /// cpm's --[no-]default-resolvers: whether the usual lookups follow `--resolver`'s
    /// (None: as `Options::default_resolvers`)
    pub default_resolvers: Option<bool>,
    /// cpm's `--resolver snapshot`: the snapshot's packages, for its Lookup::Pins
    pub resolver_pins: Option<index::PackagesIndex>,
    /// `--resolver snapshot,MIRROR`: the mirror the snapshot's dists are fetched from
    pub resolver_pins_mirror: Option<String>,
    /// a cpanfile with nothing to install but its perl requirement: said once that's checked
    pub nothing_to_install: Option<String>,
    pub no_static_install: bool,
    /// cpm's --target-perl
    pub target_perl: Option<String>,
    pub keep_satisfying_targets: options::KeepSatisfying,
    /// install every artifact built or reused, not just the targets' runtime closure (cpm --final-install=all)
    pub final_install_all: bool,
    pub dev_modules: Vec<String>,
    /// a satisfied target says so in build.log only (cpm installing a project's requirements)
    pub quiet_satisfied_targets: bool,
}

pub(crate) fn install_with(a: InstallArgs, mut x: InstallExtra) -> ExitCode {
    let lib_dest = x.lib_dest.take();
    // bead lib install's fatal errors say `error: `; cpm's keep its `! `
    let lib_install = lib_dest.is_some();
    let fatal = |msg: String| if lib_install { print_error(msg) } else { eprintln!("! {msg}") };
    let Some(local_lib) = a.local_lib.clone().or_else(|| (a.global || lib_dest.is_some()).then(String::new)) else {
        eprintln!("! Outside a project (no cpanfile here or above), bead install with modules needs");
        eprintln!("! -L DIR (a lib to install into) or -g (global). To start a project: bead init");
        return ExitCode::from(2);
    };
    // Like `carmel rollout`: build everything into the artifact repository through a staging lib,
    // then install only the targets' runtime closure into the lib. Configure/build-only
    // dependencies (and test modules some dists misdeclare as build requires) stay out.
    let default_mirror = a.mirror.first().cloned().unwrap_or_else(|| "https://www.cpan.org/".to_string());
    let mut resolvers = vec![];
    for spec in &a.resolver {
        match engine::Lookup::parse(spec, &default_mirror) {
            Ok(l) => resolvers.push(l),
            // as cpm dies: the message alone, and perl's exit status
            Err(crate::resolve::picker::BadResolver { msg, status: Some(status) }) => {
                eprintln!("{msg}");
                return ExitCode::from(status);
            }
            Err(e) => {
                eprintln!("! {}", e.msg);
                return ExitCode::from(2);
            }
        }
    }
    let mut rels = vec!["requires"];
    if a.with_recommends {
        rels.push("recommends");
    }
    if a.with_suggests {
        rels.push("suggests");
    }
    let home = bead_home();
    let staging = home.join("tmp").join(format!("install-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&staging);
    // where the closure goes: bead lib's destination; for cpm, -L DIR (self-contained), or
    // the site lib / ~/perl5 for -g. Outside cpm's -L, the perl is never a project's pin.
    let mut found_perl = None;
    let find_perl = |explicit: Option<&str>| {
        perl::Perl::find_unpinned(explicit)
            .map(|mut p| {
                // BEAD_TEST_SITE_DIR stands in for the site library: the real one isn't installed
                if store::test_site_dir().is_some() {
                    let site = [p.cfg("sitelibexp").to_string(), p.cfg("sitearchexp").to_string()];
                    p.inc.retain(|d| !site.iter().any(|s| !s.is_empty() && d.starts_with(s.as_str())));
                }
                p
            })
            .map_err(|e| {
                fatal(format!("{e:#}"));
                ExitCode::from(1)
            })
    };
    // cpm -g found an active local::lib's install base
    let mut implicit_base = false;
    // (layout, the lib that counts as installed, its name, self-contained, and whether the
    // layout is made again once the engine has its perl, which knows the archname)
    let (layout, final_lib, where_, self_contained, rebase) = if let Some(dest) = &lib_dest {
        let perl = match find_perl(a.perl.as_deref()) {
            Ok(p) => p,
            Err(code) => return code,
        };
        let Some(layout) = dest.layout(&perl) else {
            print_error(format!("{} doesn't say where its site library is: use -l DIR", perl.path.display()));
            return ExitCode::from(1);
        };
        if let Err(code) = libs::preflight(dest, &perl, &layout, a.perl.is_some() || std::env::var("BEAD_PERL").is_ok_and(|v| !v.is_empty()), a.dry_run || a.look) {
            return code;
        }
        let where_ = dest.describe(&layout);
        found_perl = Some(perl);
        (layout, dest.final_lib(), where_, dest.contained(), false)
    } else if a.global {
        let perl = match find_perl(a.perl.as_deref()) {
            Ok(p) => p,
            Err(code) => return code,
        };
        // as cpm -g: into an active local::lib's install base (PERL_MM_OPT / PERL_MB_OPT),
        // else into the perl's site library. Unlike cpanm, cpm has no ~/perl5 fallback.
        let base = cpm::implicit_install_base(std::env::var("PERL_MM_OPT").ok().as_deref(), std::env::var("PERL_MB_OPT").ok().as_deref());
        let r = if let Some(base) = base {
            let base = std::path::absolute(options::expand_tilde(&base)).map(|p| p.to_string_lossy().into_owned()).unwrap_or(base);
            let l = store::Layout::base(std::path::Path::new(&base), &perl.archname);
            if !l.writable() {
                eprintln!("! Can't write to {base} (the install base PERL_MM_OPT / PERL_MB_OPT give).");
                return ExitCode::from(1);
            }
            implicit_base = true;
            (l, Some(base.clone()), base, false, false)
        } else {
            match store::Layout::site(&perl) {
                Some(l) if l.writable() => {
                    let w = l.lib.display().to_string();
                    (l, store::test_site_dir().map(|d| d.to_string_lossy().into_owned()), w, false, false)
                }
                l => {
                    let site = l.map(|l| l.lib.display().to_string()).unwrap_or_else(|| perl.cfg("installsitelib").to_string());
                    eprintln!(
                        "! Can't write to {site} (the site library of {}).\n! Install into a directory, into a local::lib (PERL_MM_OPT), or into a perl of your own:\n!   cpm install -L DIR MODULE\n!   bead perl install 5.44 && cpm install -g --perl 5.44 MODULE",
                        perl.path.display()
                    );
                    return ExitCode::from(1);
                }
            }
        };
        found_perl = Some(perl);
        r
    } else {
        let lib = std::path::absolute(&local_lib).map(|p| p.to_string_lossy().into_owned()).unwrap_or(local_lib.clone());
        (store::Layout::base(std::path::Path::new(&lib), ""), Some(lib.clone()), lib, true, true)
    };
    let o = options::Options {
        local_lib: Some(staging.to_string_lossy().into_owned()),
        final_lib: final_lib.clone(),
        store_install: true,
        self_contained,
        pod2man: false,
        notest: !a.test,
        force: a.force,
        // bead lib install takes -f too (cpm's front end prints cpm's own lines)
        force_flag: true,
        skip_installed: !(a.force || a.reinstall || a.look),
        cmd: if a.look { options::Cmd::Look } else { options::Cmd::Install },
        rebuild: a.reinstall && !x.reinstall_from_builds,
        jobs: a.jobs.map(|j| j.max(1)).unwrap_or_else(|| options::Options::default().jobs),
        mirrors: a.mirror,
        mirror_only: a.mirror_only,
        indexes: x.indexes.take(),
        resolvers,
        default_resolvers: x.default_resolvers,
        install_types: rels.iter().map(|r| r.to_string()).collect(),
        features: a.features.iter().map(|f| (f.clone(), true)).chain(a.all_features.then(|| ("__all".to_string(), true))).collect(),
        // the perl found above is the one; the engine looks only for cpm's -L
        perl: if found_perl.is_some() { None } else { a.perl },
        verbose: a.verbose,
        quiet: a.quiet,
        // bead lib install: the main CLI's output (the status line, a summary)
        ui: if lib_dest.is_some() { event::Ui::MainCli } else { event::Ui::Compat },
        argv: a.targets,
        targets: a.typed,
        dev_release: x.dev,
        pure_perl: x.pure_perl,
        replace_compiled: x.pure_perl && x.pure_perl_check,
        cascade_search: x.cascade,
        metadb_newest_first: true,
        quiet_satisfied_targets: x.quiet_satisfied_targets,
        // --dry-run: the engine walks the targets' requirements as cpanm --scandeps does,
        // configuring a dist only to read requirements its META leaves to its Makefile.PL
        scandeps: a.dry_run,
        scan_requirements: a.dry_run && a.list_requirements,
        format: if a.dry_run { "plan".into() } else { options::Options::default().format },
        ..Default::default()
    };
    let mut o = o;
    o.configure_timeout = x.configure_timeout;
    o.build_timeout = x.build_timeout;
    o.test_timeout = x.test_timeout;
    let man_pages = x.man_pages;
    if man_pages {
        o.pod2man = true;
    }
    o.keep_satisfying_targets = x.keep_satisfying_targets;
    o.dev_modules = x.dev_modules;
    let o_target = x.target_perl.clone();
    o.target_perl = x.target_perl;
    if x.no_static_install {
        o.static_install = false;
    }
    let settings = o.settings.clone();
    let engine = match engine::Engine::new(o, engine::Paths { home, cache_dir: cache_dir(), perl: found_perl }) {
        Ok(mut e) => {
            if let Some(idx) = x.pins {
                e.set_local_index("cpanfile.snapshot", idx);
            }
            if let Some(idx) = x.resolver_pins {
                e.set_pins_index(idx, x.resolver_pins_mirror.take());
            }
            if let Some(cf) = x.cpanfile {
                e.set_cpanfile_options(cf);
            }
            e
        }
        Err(e) => {
            fatal(format!("{e:#}"));
            return ExitCode::from(1);
        }
    };
    // against the perl the dists are for: --target-perl's, else this one
    if let Some(want) = &x.perl_req
        && !engine::satisfy_version(engine.requirement_perl_version(), want)
    {
        match &o_target {
            Some(t) => fatal(format!("This needs perl {want}, but the target perl is {t}")),
            None => fatal(format!("This needs perl {}, but {} is {}", want, engine.perl().path.display(), engine.perl().version)),
        }
        return ExitCode::from(1);
    }
    if let Some(note) = &x.nothing_to_install {
        eprintln!("{note}");
        return ExitCode::SUCCESS;
    }
    let report = engine.execute();
    trace::mark(|| "engine done".into());
    let ok = report.ok();
    if a.dry_run || a.look {
        // the plan is printed, or the shell has exited: nothing goes into the lib
        drop(engine);
        let _ = std::fs::remove_dir_all(&staging);
        if !a.verbose {
            log::print_failures(if a.show_logs { Some(true) } else if a.no_show_logs { Some(false) } else { None }, &settings);
        }
        if ok {
            if !a.quiet && a.dry_run {
                eprintln!("Dry run: nothing was installed into {}", event::tilde(&where_));
            }
            return ExitCode::SUCCESS;
        }
        let failed: Vec<&str> = report.roots.iter().filter(|(_, o)| !o.ok()).map(|(t, _)| t.as_str()).collect();
        fatal(format!("can't {} {}", if a.look { "look at" } else { "plan" }, failed.join(", ")));
        return ExitCode::from(1);
    }
    // cpm's output (src/event/cpm.rs): no log tails; after a failure, where build.log is
    let cpm = event::cpm::mode().is_some();
    if cpm {
        let _ = log::take_failures();
    } else if ok && !a.show_logs {
        // the targets installed: a failure on the way didn't matter, so its log tail isn't news
        let _ = log::take_failures();
    } else if !a.verbose {
        log::print_failures(if a.show_logs { Some(true) } else if a.no_show_logs { Some(false) } else { None }, &settings);
    }
    // bead lib install: after the steps' own lines, which targets the failure stopped
    if lib_install && !ok {
        let failed: Vec<&str> = report.roots.iter().filter(|(_, o)| !o.ok()).map(|(t, _)| t.as_str()).collect();
        // a target's URL as given, with its login and query values masked
        let failed: Vec<String> = failed.iter().map(|t| log::redact_uri(t)).collect();
        print_error(format!("couldn't install {}", failed.join(", ")));
    }
    let mut loaded = vec![];
    for p in engine.artifacts() {
        match store::Artifact::load(&p) {
            Ok(a) => loaded.push(a),
            Err(e) => {
                fatal(format!("Can't read the artifact {}: {}", p.display(), e));
                return ExitCode::from(1);
            }
        }
    }
    // a pure-Perl `bead lib install`: a build that compiled XS anyway, built now or reused,
    // is said, and installs as it is
    if x.pure_perl && x.pure_perl_check {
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
    let nodes: Vec<usize> = if x.final_install_all { (0..graph.nodes.len()).collect() } else { graph.runtime_closure(|_| true, provider) };
    // the builds in an order that doesn't depend on which finished first: the first of two
    // dists that install the same file wins (Carton #293)
    let nodes = graph.walk_order(&nodes, provider);
    let closure: Vec<&store::Artifact> = nodes.iter().map(|&i| node(i)).collect();
    trace::mark(|| format!("closure: {} of {} dists ({} with edges)", closure.len(), loaded.len(), graph.edges.iter().filter(|e| !e.is_empty()).count()));
    let mut layout = if rebase { store::Layout::base(std::path::Path::new(final_lib.as_deref().unwrap_or_default()), &engine.perl().archname) } else { layout };
    // man pages only when asked for, as cpm: a build in the artifact repository may have them
    // from an earlier `--man-pages` install
    if !man_pages {
        layout.man1 = None;
        layout.man3 = None;
    }
    let lib_perl = lib_dest.as_ref().map(|_| engine.perl().clone());
    let perl_path = engine.perl().path.clone();
    let job = |a: &store::Artifact, meta_only: bool| store::Rollout { dir: a.path.clone(), packlist: Some(store::packlist_path(a, &layout)), meta: Some(store::meta_dir(a, &layout)), meta_only };
    // bead lib install: what each dist's .packlist lists there now, for what its new install
    // leaves behind in the arch directory (`drop_left_behind`)
    let before: Vec<Vec<std::path::PathBuf>> = if lib_dest.is_some() { closure.iter().map(|a| libs::read_packlist(&store::packlist_path(a, &layout))).collect() } else { vec![] };
    let results: Vec<(&store::Artifact, anyhow::Result<Vec<std::path::PathBuf>>)> = if x.use_install_command {
        // one at a time, dependencies first, as cpanm installs; then the install record, as
        // cpm does after a real install. A build with no Makefile or Build (a static
        // install) is copied.
        // the install base: bead lib install's, cpm's -L DIR, or the local::lib cpm -g found;
        // none for a perl's site library
        let base = match &lib_dest {
            Some(d) => d.final_lib(),
            None => final_lib.clone().filter(|_| self_contained || !a.global || implicit_base || store::test_site_dir().is_some()),
        }
        .map(std::path::PathBuf::from);
        let order = graph.runtime_order(&nodes, provider);
        // each install overwrites what an earlier one wrote: the last one's copy is used
        let dirs: Vec<&std::path::Path> = order.iter().map(|&i| node(i).path.as_path()).collect();
        let manifests: Vec<store::Manifest> = dirs.iter().map(|d| store::Manifest::load(d).unwrap_or_default()).collect();
        store::warn_clashes(&dirs, &manifests, true);
        order
            .into_iter()
            .map(|i| {
                let a = node(i);
                let r = match engine.install_command(&a.path, base.as_deref()) {
                    Ok(true) => {
                        let files = libs::read_packlist(&store::packlist_path(a, &layout));
                        store::relink_installed(&a.path, &layout, &files);
                        store::rollout_all(&perl_path, &[job(a, true)], &layout, &settings).pop().unwrap_or_else(|| Ok(vec![])).map(|_| files)
                    }
                    Ok(false) => store::rollout_all(&perl_path, &[job(a, false)], &layout, &settings).pop().unwrap_or_else(|| Ok(vec![])),
                    Err(e) => Err(anyhow::anyhow!(e)),
                };
                (a, r)
            })
            .collect()
    } else {
        let jobs: Vec<store::Rollout> = closure.iter().map(|a| job(a, false)).collect();
        closure.iter().copied().zip(store::rollout_all(&perl_path, &jobs, &layout, &settings)).collect()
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
                if cpm {
                    event::cpm::install_failed(&a.distname());
                }
                fatal(format!("{} {} into {} failed: {}", if lib_install { "installing" } else { "Installing" }, a.distname(), where_, e));
                failed += 1;
            }
        }
    }
    let failed_any = failed > 0;
    trace::mark(|| "installed".into());
    let kept = loaded.len().saturating_sub(closure.len());
    if cpm {
        // cpm's: the install phase's lines, the failures again and the count; or that the
        // project's requirements were all there already
        if x.quiet_satisfied_targets && ok && !failed_any && closure.is_empty() && report.roots.iter().all(|(_, o)| matches!(o, engine::DepOutcome::Satisfied)) {
            eprintln!("All requirements are satisfied.");
            return ExitCode::SUCCESS;
        }
        if !installed.is_empty() {
            let dists: Vec<(String, Vec<std::path::PathBuf>)> = installed.iter().map(|(a, files)| (a.distname(), files.clone())).collect();
            event::report(false, event::Ui::Compat, &event::Event::RolledOut { into: std::path::Path::new(&where_), dists: &dists, lines: event::RolloutLines::Nothing });
        }
        event::report(false, event::Ui::Compat, &event::Event::Installed { n: installed.len(), into: &where_, kept, perl: None, pure_perl: false });
        if !ok || failed_any || event::cpm::any_failed() {
            event::cpm::after_failure(&bead_home().join("build.log"), a.show_logs);
        }
    } else {
        // the dists that went in, not those that were to
        if !installed.is_empty() {
            let version = lib_perl.as_ref().map(|p| p.cfg("version"));
            event::report(a.verbose, if lib_dest.is_some() { event::Ui::MainCli } else { event::Ui::Compat }, &event::Event::Installed { n: installed.len(), into: &where_, kept, perl: version, pure_perl: x.pure_perl && x.pure_perl_check });
        }
        if failed_any {
            fatal(format!("{} of {} failed to install into {}", failed, if closure.len() == 1 { "1 dist".to_string() } else { format!("{} dists", closure.len()) }, where_));
        }
    }
    if let (Some(dest), Some(perl)) = (&lib_dest, &lib_perl) {
        libs::finish(dest, perl, &layout, &installed);
    }
    if ok && !failed_any { ExitCode::SUCCESS } else { ExitCode::from(1) }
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
