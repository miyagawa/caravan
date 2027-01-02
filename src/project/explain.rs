//! Why a resolve failed, for a project command's error: where a module was looked for, the
//! build that failed, what `--frozen` doesn't pin, and the releases that need a newer perl.

use super::*;

/// What's wrong with `releases`, each of which needs a newer perl than `min`, the
/// cpanfile's requires 'perl' (`develop`: its `on develop` one), and the cpanfile line that
/// skips each (for one the cpanfile takes from a source, a change to that source)
pub(super) fn perl_too_new_error(min: &Version, releases: &[TooNew], develop: bool) -> String {
    let lines: String = releases
        .iter()
        .map(|t| match t.pinned || t.version.is_empty() {
            false => format!("  {} needs perl {}; to skip it: requires '{}', '< {}';\n", t.name, t.want, t.module, t.version),
            true => format!("  {} needs perl {}; change the cpanfile's source for {} (its dist, url, git ref or path)\n", t.name, t.want, t.module),
        })
        .collect();
    let (which, raise) = if develop { ("on develop requires 'perl'", "raise the on develop requires 'perl'") } else { ("requires 'perl'", "raise requires 'perl'") };
    format!("the cpanfile's {which} allows perl {}, and\n{lines}Change the cpanfile so (an older release may need a newer perl too), or {raise}.\n", min.canonical())
}

impl App {
    /// Why `module` couldn't be looked up, when it's the network: the engine reached no
    /// source for it, or an index to say what's latest didn't download. Not a source the
    /// run may not ask (mirror-only, --cached): that's not asked at all.
    pub(super) fn lookup_failure(&self, module: &str) -> Option<Vec<String>> {
        if let Some(e) = self.failures.borrow().unreachable.get(module) {
            return Some(e.clone());
        }
        let lookups = self.lookups();
        let errors: Vec<String> = match self.index_set() {
            // the indexes that would own it, not the archive hosts
            Some(_) => lookups.latest_checked(module).err().into_iter().collect(),
            None => lookups.mirrors.iter().filter_map(|m| lookups.mirror_index(m).err()).collect(),
        };
        (!errors.is_empty()).then_some(errors)
    }

    /// The main CLI: where `module` was looked for, for "isn't there" messages: the
    /// index it's pinned to, the default that replaces public CPAN, or CPAN after the indexes
    pub(super) fn looked_in(&self, module: &str) -> String {
        let Some(set) = self.index_set() else { return "CPAN".to_string() };
        if let Some(pin) = set.pin(module).filter(|_| !self.ctx.cached) {
            return format!("the index {} ({module} is pinned to it, so no other index is asked)", pin.shown());
        }
        let mut names: Vec<String> = set.searched().map(|i| i.shown()).collect();
        if set.replaces_cpan() {
            let default = set.default.as_ref().map(|d| d.shown()).unwrap_or_default();
            return match names.len() {
                0 => format!("the index {default}, which replaces public CPAN"),
                _ => format!("the indexes {}, or {default}, which replaces public CPAN", names.join(", ")),
            };
        }
        match names.len() {
            0 => "CPAN".to_string(),
            _ => {
                names.push("CPAN".to_string());
                format!("the indexes {}", names.join(", "))
            }
        }
    }

    /// The main CLI: the index other than public CPAN that lists `module`, which owns it at
    /// every version, as a message names it
    pub(super) fn owning_index(&self, module: &str) -> Option<String> {
        let set = self.index_set()?;
        let o = self.lookups().latest_checked(module).ok()??;
        // the default that replaces public CPAN is asked last: nothing comes after it
        let last = set.replaces_cpan() && o.url == set.default_url();
        (o.pinned || (!o.public && !last)).then(|| set.shown(&o.url))
    }

    /// The main CLI: why `module` (wanted as `req`) has no artifact after a build
    pub(super) fn explain_missing(&self, module: &str, req: &str, mirror: Option<&str>) -> String {
        // a git URL or an archive where the module name goes (Carton #99): built or not,
        // nothing provides that name
        if let Some(hint) = crate::module_name::source_as_name_hint(module) {
            return format!("error: {hint}");
        }
        // its archive or repository didn't download: that's why, not its build
        if let Some(why) = self.failures.borrow().fetch_failed.get(module) {
            let src = self.cpanfile().ok().and_then(|cf| cf.options.get(module).and_then(|o| o.url.clone().or_else(|| o.git.clone()).or_else(|| o.dist.clone())));
            let from = src.map(|s| format!(" (from {})", crate::log::redact_uri(&s))).unwrap_or_default();
            // it arrived, but cpanfile.snapshot.sha256 doesn't let it in
            if let Some(why) = why.strip_prefix(crate::engine::REFUSED) {
                return format!("error: {module}{from} wasn't installed: {why}\n");
            }
            let why = if why.is_empty() { String::new() } else { format!(": {why}") };
            return format!("error: {module}{from} couldn't be fetched{why}\n");
        }
        // the cpanfile names where it comes from (dist, url, git): CPAN's index isn't the
        // question, its build is
        if let Some(src) = self.cpanfile().ok().and_then(|cf| cf.options.get(module).and_then(|o| o.url.clone().or_else(|| o.git.clone()).or_else(|| o.dist.clone()))) {
            let base = src.trim_end_matches('/').rsplit('/').next().unwrap_or(&src).to_string();
            let name = [".tar.gz", ".tgz", ".tar.bz2", ".zip", ".git"].iter().find_map(|x| base.strip_suffix(x)).unwrap_or(&base).to_string();
            if let Some(deps) = self.failures.borrow().bailed.get(&name) {
                let deps: Vec<&str> = deps.iter().map(|d| d.strip_suffix(" failed").unwrap_or(d)).collect();
                if let Some(e) = self.explain_frozen_unpinned(&name, &deps) {
                    return e;
                }
                return format!("error: {name} (for {module}) wasn't built: what it needs failed ({})\n", deps.join(", "));
            }
            let src = crate::log::redact_uri(&src);
            return match self.build_failure.borrow().as_ref() {
                Some(f) => format!("error: {module} (from {src}) failed to build\n  build log: {}\n", f.log(&[&name]).display()),
                // what's there now isn't the dist the snapshot pins (a directory that moved
                // on to another version)
                None if self.frozen.get() => format!("error: {module} (from {src}) isn't the build cpanfile.snapshot pins, so it can't be installed with --frozen. Run `caravan install` without --frozen to update the snapshot, and commit it\n"),
                None => format!("error: {module} (from {src}) didn't install\n"),
            };
        }
        // its release needs a newer perl: the list of those says so (`perl_too_new_error`)
        if self.failures.borrow().perl_too_new.values().any(|t| t.module == module) {
            return String::new();
        }
        let req = Requirement::parse(req).unwrap_or_default();
        // the main CLI's --frozen: the snapshot says which release it is; no index is asked
        // to explain it, and its latest release and the cooldown don't matter
        if self.frozen.get() {
            // the module's version in the pinned release, for the `< V` that skips it
            let Some((name, version)) = self.snapshot().ok().flatten().and_then(|s| s.find_module(module).map(|d| (d.name.clone(), d.provides.get(module).cloned().flatten().unwrap_or_else(|| d.info().version)))) else {
                return format!("error: {module} isn't in cpanfile.snapshot, and --frozen installs only what it pins\n");
            };
            if let Some(deps) = self.failures.borrow().bailed.get(&name) {
                let deps: Vec<&str> = deps.iter().map(|d| d.strip_suffix(" failed").unwrap_or(d)).collect();
                if let Some(e) = self.explain_frozen_unpinned(&name, &deps) {
                    return e;
                }
                if let Some(e) = self.explain_perl_too_new(&name, module, &version) {
                    return e;
                }
                return format!("error: {name} (for {module}) wasn't built: what it needs failed ({})\n", deps.join(", "));
            }
            return match self.build_failure.borrow().as_ref() {
                Some(f) => format!("error: {name} (for {module}) failed to build\n  build log: {}\n", f.log(&[&name]).display()),
                None => format!("error: {name} (for {module}) didn't install\n"),
            };
        }
        // --cached and mirror-only: the mirror is the only source the Picker lists;
        // explaining must not go elsewhere
        let latest = self.lookups().latest(module);
        let sources = self.sources();
        match latest {
            None if self.ctx.cached => format!("error: {module} isn't in vendor/cache (caravan install --cached)\n"),
            // a mirror that couldn't be reached isn't "not on CPAN"
            None if let Some(errors) = self.lookup_failure(module) => {
                let list: String = errors.iter().map(|e| format!("  {e}\n")).collect();
                // the main CLI: an index that can't be read fails the lookup
                let why = if self.index_set().is_some() { "an index it may be on can't be read" } else { "no source could be reached" };
                format!("error: {module} couldn't be looked up: {why}\n{list}")
            }
            None if self.index_set().is_some() => format!("error: {module} isn't on {}\n", self.looked_in(module)),
            None if sources.mode != crate::sources::Mode::Normal => format!("error: {module} isn't on the project's mirror, and {}: CPAN wasn't asked\n", sources.why()),
            None => format!("error: {module} isn't on CPAN{}\n", if mirror.is_some() { " or the project's mirror" } else { "" }),
            Some((f, public)) => {
                let v = f.version.clone().filter(|v| v != "undef").unwrap_or_else(|| "0".into());
                if req.accepts_str(&v) || req.is_any() {
                    let path = crate::dist::expand_pause_path(&f.distfile);
                    let name = crate::dist::DistnameInfo::new(&path).distvname;
                    // too new, or not dated though on public CPAN
                    let held = |date: Option<u64>| date.map_or(public, |d| self.ctx.settings.cooldown().too_new(d));
                    if self.ctx.settings.cooldown().applies(module, Some(&crate::cooldown::dist_name(&f.distfile)))
                        && held(crate::cooldown::release_date(&self.http, &cache_dir(), &path, public))
                        && crate::cooldown::older_release(self.ctx.settings.cooldown(), &self.http, &cache_dir(), module, Some(&req.as_string()), &v).is_none()
                    {
                        return format!(
                            "error: no release of {module} satisfies {} and is older than the cooldown ({}); the latest, {v}, is too new\n",
                            show_req(&req.as_string()),
                            self.ctx.settings.cooldown().human()
                        );
                    }
                    // it wasn't built because what it needs failed: that's above, not its own build
                    if let Some(deps) = self.failures.borrow().bailed.get(&name) {
                        let deps: Vec<&str> = deps.iter().map(|d| d.strip_suffix(" failed").unwrap_or(d)).collect();
                        if let Some(e) = self.explain_frozen_unpinned(&name, &deps) {
                            return e;
                        }
                        if let Some(e) = self.explain_perl_too_new(&name, module, &v) {
                            return e;
                        }
                        return format!("error: {name} (for {module}) wasn't built: what it needs failed ({})\n", deps.join(", "));
                    }
                    match self.build_failure.borrow().as_ref() {
                        Some(f) => format!("error: {name} (for {module}) failed to build\n  build log: {}\n", f.log(&[&name]).display()),
                        None => format!("error: {name} (for {module}) didn't install\n"),
                    }
                } else if self.ctx.cached {
                    // vendor/cache has only what `caravan package` copied: not CPAN's latest
                    format!(
                        "error: vendor/cache has {module} {v}, which doesn't satisfy {} (run `caravan package` where the project installs, to add the release it needs)\n",
                        show_req(&req.as_string())
                    )
                } else {
                    let msg = if let Some(name) = self.owning_index(module) {
                        format!("error: no release of {module} on the index {name} satisfies {} (it has {v}): that index lists {module}, so no later index or CPAN is asked for it\n", show_req(&req.as_string()))
                    } else {
                        format!("error: no release of {module} satisfies {} (the latest is {v})\n", show_req(&req.as_string()))
                    };
                    // a later perl's core has one: the cpanfile's requires 'perl' is what rules it out
                    match (self.min_perl(), req.minimum.as_ref()) {
                        (Some(min), Some(want)) => match crate::perl::first_core_satisfying(self.perl(), module, &want.canonical(), &min.canonical()) {
                            Some((from, core_v)) => {
                                let decimal = from.strip_suffix("000").unwrap_or(&from);
                                format!("{msg}  core {module} {core_v}, in perl {} and later, satisfies it: raise the cpanfile's requires 'perl' to '{decimal}'\n", crate::perl::dotted(&from))
                            }
                            None => msg,
                        },
                        _ => msg,
                    }
                }
            }
        }
    }

    /// The modules of `deps` that --frozen couldn't install because cpanfile.snapshot doesn't
    /// pin them (Carton #252): a dist asked for them only when it was configured (a dynamic
    /// prerequisite), so the snapshot made without that never got them
    pub(super) fn frozen_unpinned(&self, deps: &[&str]) -> Vec<String> {
        if !self.frozen.get() {
            return vec![];
        }
        let Ok(Some(snapshot)) = self.snapshot() else { return vec![] };
        // a perl too old for it isn't a module to pin: `explain_perl_too_new` says so
        deps.iter().filter(|d| **d != "perl" && snapshot.find_module(d).is_none() && !self.core().contains_key(**d)).map(|d| d.to_string()).collect()
    }

    /// The main CLI's error for `dist`, which stopped because --frozen couldn't install
    /// what it asked for when it was configured
    pub(super) fn explain_frozen_unpinned(&self, dist: &str, deps: &[&str]) -> Option<String> {
        let unpinned = self.frozen_unpinned(deps);
        let (is, they, it) = if unpinned.len() > 1 { ("aren't", "they", "them") } else if unpinned.is_empty() { return None } else { ("isn't", "it", "it") };
        Some(format!(
            "error: {} (required by {dist}) {is} in cpanfile.snapshot, so {they} can't be installed with --frozen: {dist} asks for {it} when it's configured here, and didn't where the snapshot was made. Run `caravan install` without --frozen to add {it}, and commit the snapshot\n",
            unpinned.join(", ")
        ))
    }

    /// The main CLI, with no `requires 'perl'` in the cpanfile (none to check releases by):
    /// `dist` (`module`'s release, at `version`) wasn't built because it needs a newer perl
    /// than the one in use. Says so, with the line that keeps an older release.
    pub(super) fn explain_perl_too_new(&self, dist: &str, module: &str, version: &str) -> Option<String> {
        if self.min_perl().is_some() {
            return None;
        }
        let want = self.failures.borrow().perl_needed.get(dist)?.clone();
        let running = Version::parse(&self.perl().version)?;
        Some(format!("error: {dist} (for {module}) needs perl {want}, and the perl in use is {}. To skip it, add requires '{module}', '< {version}' to the cpanfile (an older release may need a newer perl too)\n", crate::perl::dotted(&running.canonical())))
    }

    /// The main CLI: the releases whose META needs a newer perl than the cpanfile's
    /// requires 'perl' (`Failures::perl_too_new`), all of them, and what to do
    /// the builds the walk took that need one too (`walk_too_new`)
    pub(super) fn explain_perl_too_new_releases(&self) -> Option<String> {
        // the second stage of a two-stage install checks against the develop floor
        let develop = self.develop.stage.get();
        let min = if develop { self.develop_floor()? } else { self.min_perl()? };
        let mut found = self.walk_too_new.borrow().clone();
        found.extend(self.failures.borrow().perl_too_new.clone());
        if found.is_empty() {
            return None;
        }
        let found: Vec<TooNew> = found.into_values().collect();
        Some(format!("error: {}{}", perl_too_new_error(&min, &found, develop), self.develop_floor_hint(&found)))
    }

    /// Whether the cpanfile takes `module` from a dist, url or git repository: a `< V`
    /// can't skip a release of it
    pub(super) fn source_pinned(&self, module: &str) -> bool {
        self.cpanfile().ok().and_then(|cf| cf.options.get(module).map(|o| o.dist.is_some() || o.url.is_some() || o.git.is_some())).unwrap_or(false)
    }

    /// `a`, a build that needs perl `want`, for the error that lists such releases
    pub(super) fn artifact_too_new(&self, a: &Artifact, want: String) -> TooNew {
        let module = a.package().replace('-', "::");
        let pinned = a.git().is_some() || a.pathname().is_empty() || self.source_pinned(&module);
        TooNew { name: a.distname(), version: a.version_str().to_string(), module, want, pinned }
    }

    /// `d`, a dist in a snapshot, when it needs a newer perl than `min` (by the
    /// requirement on perl its build had)
    pub(super) fn snapshot_dist_too_new(&self, d: &SnapshotDist, min: &Version) -> Option<TooNew> {
        let want = d.requirements.get("perl").filter(|w| crate::engine::perl_too_new(w, min))?.clone();
        let (dist, v) = split_distvname(&d.name);
        let main = dist.replace('-', "::");
        let module = if d.provides.contains_key(&main) { main } else { d.provides.keys().next().cloned().unwrap_or(main) };
        let version = d.provides.get(&module).cloned().flatten().filter(|v| v != "undef").or(v).unwrap_or_default();
        let pinned = d.git.is_some() || d.pathname.is_empty() || self.source_pinned(&module);
        Some(TooNew { name: d.name.clone(), module, version, want, pinned })
    }

    /// The main CLI: why each module whose archive or repository didn't download, other than
    /// `missing`'s (whose errors say it), couldn't be fetched: the engine's fetch warning
    /// leaves the reason to these errors
    pub(super) fn unexplained_fetch_failures(&self, missing: &Requirements) -> Vec<String> {
        let failed: Vec<String> = self.failures.borrow().fetch_failed.keys().filter(|m| !missing.map.contains_key(*m)).cloned().collect();
        failed.iter().map(|m| self.explain_missing(m, "0", None)).collect()
    }
}
