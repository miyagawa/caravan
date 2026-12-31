//! `caravan list --outdated` and `caravan audit` (`--fix`): what the snapshot pins against what's newer, and the advisories on it.

use super::*;

impl App {
    /// The snapshot's CPAN dists with a newer release, and who keeps that release out: a
    /// requirement on one of the dist's packages (the cpanfile's, or another dist's) that its
    /// version there doesn't meet, or the cooldown
    pub(super) fn outdated_rows(&self, snapshot: &Snapshot) -> Result<Vec<Outdated>> {
        self.outdated_rows_of(snapshot, None)
    }

    /// `outdated_rows` for the dist named `only` (its Dist-1.0) alone: nothing is asked about
    /// the others, whose requirements still say what holds it back
    pub(super) fn outdated_rows_of(&self, snapshot: &Snapshot, only: Option<&str>) -> Result<Vec<Outdated>> {
        // mirror-only: the cooldown's dates only for a public CPAN mirror's releases
        let _ = self.sources();
        let lookups = self.lookups();
        // a front end's mirror; the main CLI asks each module's own index below
        if self.index_set().is_none() {
            lookups.latest_index().ok_or_else(|| anyhow!("Can't load the CPAN index\n"))?;
        }
        let cpanfile = self.requirements()?;
        // each dist's latest from the index that owns its main package, and that
        // index, whether it's public CPAN's (dated by MetaCPAN)
        let mut owners = vec![];
        for d in snapshot.dists.iter().filter(|d| !d.pathname.is_empty() && only.is_none_or(|n| d.name == n)) {
            let Some(pkg) = self.owner_package(d) else { continue };
            let Some(o) = lookups.latest_checked(&pkg).map_err(|e| anyhow!("Can't look {pkg} up: {e}\n"))? else { continue };
            let Ok(index) = lookups.index(&o.url) else { continue };
            owners.push((d, pkg, o.found, index, o.public));
        }
        // the snapshot's dists with a newer release: (dist, its main package, the latest's
        // index entry, its index, public)
        let newer: Vec<_> = owners
            .into_iter()
            .filter_map(|(d, pkg, found, index, public)| {
                let info = d.info();
                let latest = crate::dist::DistnameInfo::new(&found.distfile);
                if latest.dist != info.dist || found.distfile.ends_with(&strip_pause_prefix(&d.pathname)) {
                    return None;
                }
                if Version::parse(&latest.version).unwrap_or_else(Version::zero) <= Version::parse(&info.version).unwrap_or_else(Version::zero) {
                    return None;
                }
                Some((d, pkg, found, index, public))
            })
            .collect();
        // the cooldown's release dates, from MetaCPAN in a request or two, not one each
        let dated: Vec<String> = newer
            .iter()
            .filter(|(_, pkg, f, _, public)| *public && self.ctx.settings.cooldown().applies(pkg, Some(&crate::cooldown::dist_name(&f.distfile))))
            .map(|(_, _, f, _, _)| crate::dist::expand_pause_path(&f.distfile))
            .collect();
        crate::cooldown::prefetch_dates(&self.http, &cache_dir(), &dated);
        let mut rows = vec![];
        for (d, pkg, found, index, public) in newer {
            let info = d.info();
            let latest = crate::dist::DistnameInfo::new(&found.distfile);
            let mut blockers = vec![];
            let mut by_cpanfile = false;
            for p in d.provides.keys() {
                let v = index.lookup(p).filter(|f| f.distfile == found.distfile).and_then(|f| f.version).unwrap_or_else(|| "0".into());
                if let Some(r) = cpanfile.get(p).filter(|r| !crate::engine::satisfy_version(&v, r)) {
                    blockers.push(format!("the cpanfile's {p} {}", show_req(r)));
                    by_cpanfile = true;
                }
                for other in &snapshot.dists {
                    if let Some(r) = other.requirements.get(p).filter(|r| !crate::engine::satisfy_version(&v, r)) {
                        blockers.push(format!("{}'s {p} {}", other.name, show_req(r)));
                    }
                }
            }
            // within the cooldown: an update won't take it yet
            let mut by_cooldown = false;
            if self.ctx.settings.cooldown().applies(&pkg, Some(&latest.dist)) {
                let cool = self.ctx.settings.cooldown().human();
                match crate::cooldown::release_date(&self.http, &cache_dir(), &crate::dist::expand_pause_path(&found.distfile), public) {
                    Some(date) if self.ctx.settings.cooldown().too_new(date) => {
                        blockers.push(format!("the cooldown ({} old; cooldown {cool})", crate::cooldown::age(date)));
                        by_cooldown = true;
                    }
                    // not dated on public CPAN: too new
                    None if public => {
                        blockers.push(format!("the cooldown ({}; cooldown {cool})", crate::cooldown::unknown_date()));
                        by_cooldown = true;
                    }
                    _ => {}
                }
            }
            rows.push(Outdated { dist: info.dist, current: info.version, latest: latest.version, pkg, blockers, by_cpanfile, by_cooldown });
        }
        Ok(rows)
    }

    /// `caravan list --outdated`: the snapshot's CPAN dists with a newer release, and
    /// whether `caravan update` takes it or what keeps it out; with the advisories that affect
    /// the pinned version, and whether the newer release fixes them. Exits 1 when
    /// any is out of date, for CI.
    pub(super) fn cmd_list_outdated(&self, dev: bool) -> Result<()> {
        let snapshot = self.written_snapshot()?;
        let rows = self.outdated_rows(&snapshot)?;
        let devs = if dev { self.dev_rows(&snapshot, &rows) } else { vec![] };
        let data = if crate::audit::passive_enabled() { self.advisory_data(crate::audit::Fetch::Refresh).map_err(|e| eprintln!("! Can't check advisories: {e:#}")).ok() } else { None };
        // the dists with only a newer developer release get a line of their own, in the
        // snapshot's order with the rest
        let only_dev = |d: &DevRow| !rows.iter().any(|r| r.dist == d.dist);
        let w = rows.iter().map(|r| r.dist.len() + r.current.len() + r.latest.len() + 5).chain(devs.iter().filter(|d| only_dev(d)).map(|d| d.dist.len() + d.current.len() + d.release.shown.len() + 5)).max().unwrap_or(0);
        for d in &snapshot.dists {
            let name = d.info().dist;
            let dev = devs.iter().find(|d| d.dist == name);
            if let Some(r) = rows.iter().find(|r| r.dist == name) {
                println!("{:<w$}  {}", format!("{} {} -> {}", r.dist, r.current, r.latest), r.hint());
                if let Some(data) = &data {
                    let now = data.affecting(&r.dist, &r.current);
                    if !now.is_empty() {
                        println!("{:w$}  ! {}", "", advisories_then(data, &r.dist, &r.current, &now, &r.latest));
                    }
                }
                if let Some(dev) = dev {
                    println!("{:w$}  {}", "", dev.line(true));
                }
            } else if let Some(dev) = dev {
                println!("{:<w$}  {}", format!("{} {} -> {}", dev.dist, dev.current, dev.release.shown), dev.line(false));
            }
        }
        // affected, and no newer release to take: one line, `caravan audit` lists them
        let stuck: Vec<String> = data.as_ref().map(|d| crate::audit::affected(d, &snapshot).0).unwrap_or_default().into_iter().filter(|h| !rows.iter().any(|r| r.dist == h.dist)).map(|h| format!("{} {}", h.dist, h.version)).collect();
        if !stuck.is_empty() {
            println!("{}", no_fix_line(&stuck));
        }
        // a newer developer release alone isn't out of date: no exit 1 for a TRIAL
        if rows.is_empty() {
            println!("Every dist in cpanfile.snapshot is the latest {}release", if devs.is_empty() { "" } else { "stable " });
            return Ok(());
        }
        std::io::Write::flush(&mut std::io::stdout())?;
        std::process::exit(1);
    }

    /// `caravan list --outdated --dev`: the snapshot's CPAN dists whose newest
    /// developer release on MetaCPAN is newer than both the pinned version and the newest
    /// stable release (`rows`'s, or the pinned one). Informational: the cooldown doesn't
    /// keep one out, but one within it says so, as `rows` do.
    pub(super) fn dev_rows(&self, snapshot: &Snapshot, rows: &[Outdated]) -> Vec<DevRow> {
        self.dev_rows_of(snapshot, rows, None)
    }

    /// `dev_rows` for the dist named `only` alone
    pub(super) fn dev_rows_of(&self, snapshot: &Snapshot, rows: &[Outdated], only: Option<&str>) -> Vec<DevRow> {
        // the main CLI: not a dist pinned to an index or owned by one other than public CPAN,
        // whose releases are that index's alone
        let public = |d: &SnapshotDist| {
            let Some(set) = self.index_set() else { return true };
            let Some(pkg) = self.owner_package(d) else { return true };
            set.pin(&pkg).is_none() && self.lookups().latest_checked(&pkg).is_ok_and(|o| o.is_none_or(|o| o.public))
        };
        let dists: Vec<&SnapshotDist> = snapshot.dists.iter().filter(|d| !d.pathname.is_empty() && only.is_none_or(|n| d.name == n) && public(d)).collect();
        let names: Vec<String> = dists.iter().map(|d| d.info().dist).collect();
        if !crate::sources::allowed(crate::sources::Service::ReleaseData) {
            eprintln!("! --dev can't check for developer releases: {} (they're on MetaCPAN)", crate::sources::current().why());
            return vec![];
        }
        let Some(found) = crate::cooldown::dev_releases(&self.http, &names) else {
            eprintln!("! --dev can't check for developer releases: MetaCPAN didn't answer");
            return vec![];
        };
        let v = |s: &str| Version::parse(s).unwrap_or_else(Version::zero);
        let cooldown = self.ctx.settings.cooldown();
        let mut out = vec![];
        for d in dists {
            let info = d.info();
            let Some(release) = found.get(&info.dist) else { continue };
            let stable = rows.iter().find(|r| r.dist == info.dist).map(|r| r.latest.as_str()).unwrap_or(&info.version);
            if v(&release.version) <= v(stable) || v(&release.version) <= v(&info.version) {
                continue;
            }
            let Some(pkg) = main_package(d) else { continue };
            let held = match release.date {
                _ if !cooldown.applies(&pkg, Some(&info.dist)) => None,
                Some(date) if cooldown.too_new(date) => Some(format!("{} old", crate::cooldown::age(date))),
                Some(_) => None,
                None => Some(crate::cooldown::unknown_date().to_string()),
            }
            .map(|why| format!("{why}; cooldown {}", cooldown.human()));
            out.push(DevRow { dist: info.dist, current: info.version, release: release.clone(), pkg, cooldown: held });
        }
        out
    }

    /// After `caravan update`: the advisories it fixed, and the ones still open, each
    /// with what would take the release that fixes them (the cooldown stays)
    pub(super) fn report_advisories(&self, data: &crate::audit::Data, before: &Snapshot) {
        let Ok(Some(after)) = self.snapshot() else { return };
        let (old, _) = crate::audit::affected(data, before);
        let mut fixed = vec![];
        for h in &old {
            let new = after.dists.iter().map(crate::audit::dist_version).find(|(d, _)| *d == h.dist).map(|(_, v)| v);
            let Some(new) = new.filter(|v| *v != h.version) else { continue };
            let gone: Vec<&crate::audit::Advisory> = h.advisories.iter().copied().filter(|a| !a.affects(&new)).collect();
            if !gone.is_empty() {
                fixed.push(format!("  {} {} -> {new}: {}", h.dist, h.version, crate::audit::count(&gone)));
            }
        }
        if !fixed.is_empty() {
            println!("Advisories fixed by this update:");
            for f in &fixed {
                println!("{f}");
            }
        }
        let (open, _) = crate::audit::affected(data, &after);
        if open.is_empty() {
            return;
        }
        let rows = self.outdated_rows(&after).unwrap_or_default();
        let (lines, stuck) = still_affected(data, &open, &rows);
        if !lines.is_empty() {
            println!("Still affected (see `caravan audit`):");
            for l in &lines {
                println!("{l}");
            }
        }
        if !stuck.is_empty() {
            println!("{}", no_fix_line(&stuck));
        }
    }

    /// The advisory data with the project's caravan.toml acknowledgements: what every
    /// command that reports advisories reads
    pub(super) fn advisory_data(&self, fetch: crate::audit::Fetch) -> Result<crate::audit::Data> {
        crate::audit::load_data(&cache_dir(), fetch, self.ctx.toml())
    }

    /// The snapshot, for a command that reports on it
    fn written_snapshot(&self) -> Result<Snapshot> {
        self.snapshot()?.ok_or_else(|| anyhow!("There's no cpanfile.snapshot yet: run `caravan install` first\n"))
    }

    /// `caravan audit [--json | --short] [--offline]`: exits 1 when a dist is affected
    pub(super) fn cmd_audit(&self, json: bool, short: bool, offline: bool) -> Result<()> {
        let snapshot = self.written_snapshot()?;
        let data = self.advisory_data(if offline { crate::audit::Fetch::CachedOnly } else { crate::audit::Fetch::Refresh })?;
        let archives = self.audit_archives(offline)?;
        if crate::audit::run(&snapshot, &data, archives.as_ref(), json, short)? {
            std::io::Write::flush(&mut std::io::stdout())?;
            std::process::exit(1);
        }
        Ok(())
    }

    /// `caravan audit ack ID --reason TEXT [--until DATE] [--offline]`: an `[[audit.ignore]]`
    /// entry added to caravan.toml for an advisory affecting the snapshot. A CVE id is written
    /// as the advisory's own id, unless it names more than one advisory.
    pub(super) fn cmd_audit_ack(&self, id: &str, reason: &str, until: Option<&str>, offline: bool) -> Result<()> {
        let snapshot = &self.written_snapshot()?;
        let reason = reason.trim();
        if reason.is_empty() {
            bail!("--reason is empty: say why the advisory doesn't apply\n");
        }
        let today = crate::audit::today_utc();
        if let Some(u) = until {
            if !crate::caravan_toml::is_date(u) {
                bail!("--until must be a date such as 2027-06-30, not {u:?}\n");
            }
            if *u <= *today {
                bail!("--until {u} isn't after today ({today} UTC): the advisory would be reported again at once\n");
            }
        }
        let mut data = self.advisory_data(if offline { crate::audit::Fetch::CachedOnly } else { crate::audit::Fetch::Refresh })?;
        for m in &data.missing {
            eprintln!("! {m}: checking with the other source only");
        }
        // caravan.toml as it is now, under the project lock: another --ack may have written it
        let Some(config) = self.ctx.toml() else { bail!("caravan audit ack needs a project\n") };
        let path = config.path.clone();
        let old = match std::fs::read(&path) {
            Ok(b) => String::from_utf8(b).map_err(|_| anyhow!("{} isn't UTF-8, so it's left as it is\n", path.display()))?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(e) => bail!("{}: {e}\n", path.display()),
        };
        let now = crate::caravan_toml::parse(&path, &old).map_err(|e| anyhow!("{e}\n"))?;
        data.acks = now.audit_ignore.iter().map(|i| crate::audit::Ack { id: i.id.clone(), reason: i.reason.clone(), until: i.until.clone(), at: now.at(i.line) }).collect();
        let named = data.named_in(snapshot, id);
        if named.is_empty() {
            // a known advisory the snapshot's version isn't affected by, or a typo
            let known: std::collections::BTreeSet<&str> = data.advisories.values().flatten().filter(|a| crate::audit::id_matches(id, &a.id) || a.cves.iter().any(|c| crate::audit::id_matches(id, c))).map(|a| a.dist.as_str()).collect();
            if !known.is_empty() {
                let dists: Vec<String> = known.iter().map(|d| match snapshot.dists.iter().map(crate::audit::dist_version).find(|(n, _)| n == d) {
                    Some((_, v)) => format!("{d} {v} isn't affected"),
                    None => format!("cpanfile.snapshot has no {d}"),
                }).collect();
                bail!("{id} doesn't affect cpanfile.snapshot ({}), so there's nothing to acknowledge\n", dists.join("; "));
            }
            let maybe = if data.partial || !data.missing.is_empty() { " (an advisory feed couldn't be read, so it may be in that one)" } else { "" };
            bail!("{id} isn't a known advisory{maybe}\n");
        }
        // a CVE of a bundled library can name advisories of several dists: the ones no entry
        // names yet
        let open: Vec<_> = named.iter().filter(|(a, _, _)| !data.acks.iter().any(|k| k.names(a))).collect();
        if open.is_empty() && id.contains('*') {
            let n = named.iter().map(|(a, _, _)| a.id.as_str()).collect::<std::collections::BTreeSet<_>>().len();
            bail!("{} matching {id} {} acknowledged already in caravan.toml\n", if n == 1 { "The 1 advisory".to_string() } else { format!("All {n} advisories") }, if n == 1 { "is" } else { "are" });
        }
        if open.is_empty() {
            // the entry in effect, else the expired one
            let a = named[0].0;
            let (k, expired) = match (data.acknowledged(a), data.expired(a)) {
                (Some(k), _) => (k, String::new()),
                (None, Some(k)) => (k, format!(", and it expired on {}: change its until there", k.until.as_deref().unwrap_or_default())),
                (None, None) => unreachable!("an entry names it"),
            };
            bail!("{} is acknowledged already, at {}{expired}\n", k.id, k.at);
        }
        // each advisory's own id, never the CVE or pattern given: a CVE several advisories
        // share would also cover the ones it wasn't written for
        let written: Vec<&str> = open.iter().map(|(a, _, _)| a.id.as_str()).collect::<std::collections::BTreeSet<_>>().into_iter().collect();
        let new = crate::audit::with_acks(&old, &written, reason, until);
        crate::caravan_toml::parse(&path, &new).map_err(|e| anyhow!("caravan audit ack would leave {} broken, so it's left as it is: {e}\n", path.display()))?;
        crate::atomic::write_atomic(&path, &new, false).map_err(|e| anyhow!("{}: {e}\n", path.display()))?;
        let name = crate::paths::file_name(&path);
        let dist_of = |w: &str| open.iter().find(|(a, _, _)| a.id == w).map(|(_, d, v)| format!("{d} {v}")).unwrap_or_default();
        let again = |them: &str| until.map(|u| format!("caravan audit reports {them} again from {u} (UTC)")).unwrap_or_default();
        match written.as_slice() {
            [one] => {
                let via = if *one != id && !id.contains('*') { format!("{id}, ") } else { String::new() };
                println!("Acknowledged {one} ({via}{}) in {name}", dist_of(one));
                if until.is_some() {
                    println!("{}", again("it"));
                }
            }
            many => {
                println!("Acknowledged {} advisories in {name}:", many.len());
                for w in many {
                    println!("  {w} ({})", dist_of(w));
                }
                if until.is_some() {
                    println!("{}", again("them"));
                }
            }
        }
        let skipped = named.iter().map(|(a, _, _)| a.id.as_str()).collect::<std::collections::BTreeSet<_>>().len() - written.len();
        if skipped > 0 {
            println!("Skipped {skipped} that caravan.toml acknowledges already");
        }
        Ok(())
    }

    /// `caravan audit fix [--force]`: `caravan update` for the affected dists whose
    /// newer release fixes their advisories, as `npm audit fix` does. One the cpanfile caps
    /// below the fix is `caravan add 'Foo>=FIXED'` with --force, else a hint; one the cooldown
    /// holds back gets the --cooldown-exempt hint; one another dist caps, or with no fixed
    /// release, is reported. Exits 1 while any advisory stays open.
    pub(super) fn cmd_audit_fix(&self, force: bool) -> Result<()> {
        let snapshot = &self.written_snapshot()?;
        let data = self.advisory_data(crate::audit::Fetch::Refresh)?;
        let (hits, _) = crate::audit::affected(&data, snapshot);
        // what caravan.toml acknowledges is no reason to update
        let acked = crate::audit::acknowledged_report(&data, snapshot, true);
        if hits.is_empty() {
            println!("No dist in cpanfile.snapshot is affected by a{} advisory", if acked.is_some() { "n open" } else { " known" });
            if let Some(l) = acked {
                println!("{l}");
            }
            return Ok(());
        }
        if let Some(l) = &acked {
            println!("{l}");
        }
        let rows = self.outdated_rows(snapshot)?;
        let (mut update, mut add) = (vec![], vec![]);
        for h in &hits {
            let Some(r) = rows.iter().find(|r| r.dist == h.dist) else { continue };
            // the newest release must fix at least one of them
            let left = data.affecting(&r.dist, &r.latest).iter().filter(|a| h.advisories.iter().any(|b| b.id == a.id)).count();
            if left == h.advisories.len() {
                continue;
            }
            let by_others = r.blockers.iter().any(|b| !b.starts_with("the cpanfile's ") && !b.starts_with("the cooldown "));
            if r.blockers.is_empty() {
                update.push(r.pkg.clone());
            } else if force && r.by_cpanfile && !r.by_cooldown && !by_others {
                add.push((r.pkg.clone(), r.latest.clone()));
            }
        }
        if update.is_empty() && add.is_empty() {
            println!("No fix to take now");
        }
        // each step on a fresh App: this one has the cpanfile as it was read for the analysis,
        // and caravan add changes it
        if !add.is_empty() {
            // widening the cpanfile's range: caravan add writes it, installs and rewrites the
            // snapshot; in each phase whose requirement keeps the fix out (runtime, if none does)
            let cf = self.cpanfile()?;
            let mut by_phase: Vec<(String, Vec<crate::cpanfile_edit::Spec>)> = vec![];
            for (pkg, latest) in &add {
                // the phases whose own requirement (outside any feature) is what keeps it out
                let mut phases: Vec<String> = cf.prereqs.map.iter().filter(|((_, rel), _)| rel == "requires").filter_map(|((p, _), m)| m.get(pkg).filter(|v| !crate::engine::satisfy_version(latest, v)).map(|_| p.clone())).collect();
                if phases.is_empty() {
                    phases.push("runtime".into());
                }
                for p in phases {
                    // only the declaration's version changes: where it comes from (`mirror =>`,
                    // a pin to an index) stays as it's written
                    let mut spec = crate::cpanfile_edit::parse_spec(&format!("{pkg}>={latest}")).map_err(|e| anyhow!("{e:#}\n"))?;
                    spec.keep_source = true;
                    match by_phase.iter_mut().find(|(q, _)| *q == p) {
                        Some((_, specs)) if !specs.iter().any(|s| s.module == spec.module) => specs.push(spec),
                        Some(_) => {}
                        None => by_phase.push((p, vec![spec])),
                    }
                }
            }
            // not the command line's indexes into caravan.toml: that's `caravan add -i`'s to do
            for (phase, specs) in by_phase {
                self.again().add_specs(super::AddArgs { phase, specs }, false)?;
            }
        }
        let app = self.again();
        if !update.is_empty() {
            let now = app.snapshot()?.ok_or_else(|| anyhow!("cpanfile.snapshot went away\n"))?;
            app.update_or_install(Some(&now), &update)?;
        }
        // what it fixed, and what's still open with the command that takes each fix
        app.report_advisories(&data, snapshot);
        let open = app.snapshot().ok().flatten().map(|s| !crate::audit::affected(&data, &s).0.is_empty()).unwrap_or(true);
        if open {
            std::io::Write::flush(&mut std::io::stdout())?;
            std::process::exit(1);
        }
        Ok(())
    }
}

impl App {
    /// The package whose index a snapshot dist's releases come from: one of its packages the
    /// main CLI pins to an index (that index has the dist's releases, whichever package names
    /// it), else its main package
    pub(super) fn owner_package(&self, d: &SnapshotDist) -> Option<String> {
        let pinned = self.index_set().and_then(|set| d.provides.keys().find(|p| set.pin(p).is_some()).cloned());
        pinned.or_else(|| main_package(d))
    }
}

/// The package `caravan update` takes a snapshot dist by: the one named after the dist, or its first
fn main_package(d: &SnapshotDist) -> Option<String> {
    let main = crate::module_name::from_dist(&d.info().dist);
    if d.provides.contains_key(&main) { Some(main) } else { d.provides.keys().next().cloned() }
}

/// A snapshot dist with a newer developer release (`caravan list --outdated --dev`)
pub(super) struct DevRow {
    pub(super) dist: String,
    pub(super) current: String,
    pub(super) release: crate::cooldown::DevRelease,
    pub(super) pkg: String,
    /// within the cooldown: why ("3 days old; cooldown 7d")
    pub(super) cooldown: Option<String>,
}

impl DevRow {
    /// "developer release; `caravan update Plack@1.0053` takes it", with the release when
    /// `named` (under a newer stable release's line)
    pub(super) fn line(&self, named: bool) -> String {
        let (pkg, v) = (&self.pkg, &self.release.version);
        let what = if named { format!("developer release {}", self.release.shown) } else { "a developer release".to_string() };
        match &self.cooldown {
            None => format!("{what}; `caravan update {pkg}@{v}` takes it"),
            Some(why) => format!("{what}, within the cooldown ({why}); `caravan update --cooldown-exempt {pkg} {pkg}@{v}` takes it"),
        }
    }
}

/// A snapshot dist with a newer release (`caravan list --outdated`)
pub(super) struct Outdated {
    pub(super) dist: String,
    pub(super) current: String,
    pub(super) latest: String,
    /// the package `caravan update` takes it by
    pub(super) pkg: String,
    /// what keeps the latest release out
    pub(super) blockers: Vec<String>,
    pub(super) by_cpanfile: bool,
    pub(super) by_cooldown: bool,
}

impl Outdated {
    /// whether `caravan update` takes the latest release, or what keeps it out and how to take it
    pub(super) fn hint(&self) -> String {
        let (pkg, new) = (&self.pkg, &self.latest);
        if self.blockers.is_empty() {
            return format!("`caravan update {pkg}` takes it");
        }
        let mut takes = vec![];
        if self.by_cpanfile {
            takes.push(format!("`caravan add '{pkg}>={new}'`"));
        }
        if self.by_cooldown {
            takes.push(format!("`caravan update --cooldown-exempt {pkg} {pkg}`"));
        }
        let hint = if takes.is_empty() { String::new() } else { format!("; {} to take it", takes.join(" and ")) };
        format!("held back by {}{hint}", self.blockers.join(", "))
    }
}

/// After an update: a line for each affected dist whose newer release fixes some of its
/// advisories, or is affected too while a later fix is known, with what takes it; and how
/// many dists have no newer release, or only advisories no release fixes (`caravan audit`
/// lists those, so they don't take a line each on every update)
pub(super) fn still_affected(data: &crate::audit::Data, open: &[crate::audit::Hit], rows: &[Outdated]) -> (Vec<String>, Vec<String>) {
    let (mut lines, mut stuck) = (vec![], vec![]);
    for h in open {
        let Some(r) = rows.iter().find(|r| r.dist == h.dist).filter(|_| !h.advisories.iter().all(|a| a.unfixed())) else {
            stuck.push(format!("{} {}", h.dist, h.version));
            continue;
        };
        let left = data.affecting(&r.dist, &r.latest).iter().filter(|a| h.advisories.iter().any(|b| b.id == a.id)).count();
        let then = if left == h.advisories.len() {
            format!("{} is affected too", r.latest)
        } else {
            let what = if left == 0 { "them".to_string() } else { format!("{} of them", h.advisories.len() - left) };
            format!("{} fixes {what}: {}", r.latest, r.hint())
        };
        lines.push(format!("  {} {}: {}; {then}", h.dist, h.version, crate::audit::count(&h.advisories)));
    }
    (lines, stuck)
}

/// "! Net-Server 2.018 has advisories with no fixed release yet (see `caravan audit`)"; with
/// more dists, the first three by name and how many more
pub(super) fn no_fix_line(dists: &[String]) -> String {
    const SHOWN: usize = 3;
    if let [one] = dists {
        return format!("! {one} has advisories with no fixed release yet (see `caravan audit`)");
    }
    let names = if dists.len() <= SHOWN { dists.join(", ") } else { format!("{} and {} more", dists[..SHOWN].join(", "), dists.len() - SHOWN) };
    format!("! {} dists have advisories with no fixed release yet: {names} (see `caravan audit`)", dists.len())
}

/// "4 advisories (1 critical, 1 high, 2 unrated) affect 1.0030; 1.0056 fixes them"
pub(super) fn advisories_then(data: &crate::audit::Data, dist: &str, current: &str, now: &[&crate::audit::Advisory], latest: &str) -> String {
    let left = data.affecting(dist, latest).iter().filter(|a| now.iter().any(|b| b.id == a.id)).count();
    let then = if left == 0 {
        format!("{latest} fixes {}", if now.len() == 1 { "it" } else { "them" })
    } else if left == now.len() {
        format!("{latest} is affected too")
    } else {
        format!("{latest} fixes {} of them", now.len() - left)
    };
    format!("{} {} {current}; {then}", crate::audit::count(now), if now.len() == 1 { "affects" } else { "affect" })
}

/// caravan diff: the advisories each change fixes or brings in, by CVE (or CPANSA id
/// when there's none yet): "Plack 1.0030 -> 1.0057 fixes 4 advisories (...): CVE-...".
pub(super) fn advisory_changes(data: &crate::audit::Data, changes: &[SnapshotChange]) -> Vec<String> {
    let names = |advs: &[&crate::audit::Advisory]| {
        let mut ids: Vec<String> = vec![];
        for a in advs {
            let id = a.cves.first().cloned().unwrap_or_else(|| a.id.clone());
            if !ids.contains(&id) {
                ids.push(id);
            }
        }
        const MAX: usize = 6;
        let more = if ids.len() > MAX { format!(", ... ({} more)", ids.len() - MAX) } else { String::new() };
        format!("{}{more}", ids.into_iter().take(MAX).collect::<Vec<_>>().join(", "))
    };
    let mut out = vec![];
    for c in changes {
        let old = c.old.as_ref().map(|o| data.affecting(&c.dist, &o.version)).unwrap_or_default();
        let new = c.new.as_ref().map(|n| data.affecting(&c.dist, &n.version)).unwrap_or_default();
        let fixed: Vec<&crate::audit::Advisory> = old.iter().copied().filter(|a| !new.iter().any(|b| b.id == a.id)).collect();
        let brought: Vec<&crate::audit::Advisory> = new.iter().copied().filter(|a| !old.iter().any(|b| b.id == a.id)).collect();
        let head = match (&c.old, &c.new) {
            (Some(o), Some(n)) => format!("{} {} -> {}", c.dist, o.version, n.version),
            (None, Some(n)) => format!("{} {} (added)", c.dist, n.version),
            (Some(o), None) => format!("{} {} (removed)", c.dist, o.version),
            (None, None) => continue,
        };
        if !fixed.is_empty() {
            let verb = if c.new.is_some() { "fixes" } else { "takes away" };
            out.push(format!("{head} {verb} {}: {}", crate::audit::count(&fixed), names(&fixed)));
        }
        if !brought.is_empty() {
            let verb = if c.old.is_some() { "brings in" } else { "comes with" };
            out.push(format!("{head} {verb} {}: {}", crate::audit::count(&brought), names(&brought)));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn outdated_hints() {
        let row = |cpanfile: bool, cooldown: bool| Outdated {
            dist: "Plack".into(),
            current: "1.0030".into(),
            latest: "1.0057".into(),
            pkg: "Plack".into(),
            blockers: [cpanfile.then(|| "the cpanfile's Plack < 1.0050".to_string()), cooldown.then(|| "the cooldown (2d old; cooldown 7d)".to_string())].into_iter().flatten().collect(),
            by_cpanfile: cpanfile,
            by_cooldown: cooldown,
        };
        assert_eq!(row(false, false).hint(), "`caravan update Plack` takes it");
        assert_eq!(row(false, true).hint(), "held back by the cooldown (2d old; cooldown 7d); `caravan update --cooldown-exempt Plack Plack` to take it");
        assert_eq!(
            row(true, true).hint(),
            "held back by the cpanfile's Plack < 1.0050, the cooldown (2d old; cooldown 7d); `caravan add 'Plack>=1.0057'` and `caravan update --cooldown-exempt Plack Plack` to take it"
        );
        let adv = |id: &str, affected: &str, severity: Option<&str>| crate::audit::Advisory {
            id: id.into(),
            dist: "Plack".into(),
            cves: vec![],
            severity: severity.map(String::from),
            description: String::new(),
            reported: None,
            affected: vec![affected.into()],
            fixed: vec![],
            references: vec![],
            source: "release",
        };
        let data = crate::audit::Data {
            advisories: [("Plack".to_string(), vec![adv("A", "<1.0034", None), adv("B", "<=1.0053", Some("critical")), adv("C", ">0", Some("high"))])].into_iter().collect(),
            release_date: None,
            ..Default::default()
        };
        let now = data.affecting("Plack", "1.0030");
        assert_eq!(advisories_then(&data, "Plack", "1.0030", &now, "1.0057"), "3 advisories (1 critical, 1 high, 1 unrated) affect 1.0030; 1.0057 fixes 2 of them");
        let now = data.affecting("Plack", "1.0055");
        assert_eq!(advisories_then(&data, "Plack", "1.0055", &now, "1.0057"), "1 advisory (1 high) affects 1.0055; 1.0057 is affected too");

        // after an update: a line for a dist whose newer release fixes some, or is affected
        // too while a fix is known; one line for the rest
        let mut data = data;
        data.advisories.insert("Baz".into(), vec![adv("D", "<2.0", None)]);
        data.advisories.insert("Bar".into(), vec![adv("E", "<2.0", None)]);
        let hit = |dist: &str, version: &str| crate::audit::Hit { dist: dist.into(), version: version.into(), pathname: String::new(), advisories: data.affecting(dist, version) };
        let baz = Outdated { dist: "Baz".into(), current: "1.0".into(), latest: "1.5".into(), pkg: "Baz".into(), blockers: vec![], by_cpanfile: false, by_cooldown: false };
        let rows = [row(false, false), baz];
        let (lines, stuck) = still_affected(&data, &[hit("Plack", "1.0030"), hit("Baz", "1.0"), hit("Bar", "1.0")], &rows);
        assert_eq!(
            lines,
            ["  Plack 1.0030: 3 advisories (1 critical, 1 high, 1 unrated); 1.0057 fixes 2 of them: `caravan update Plack` takes it", "  Baz 1.0: 1 advisory (1 unrated); 1.5 is affected too"]
        );
        assert_eq!(stuck, ["Bar 1.0"], "Bar has no newer release");
        let (lines, stuck) = still_affected(&data, &[hit("Plack", "1.0055"), hit("Bar", "1.0")], &rows);
        assert!(lines.is_empty(), "C has no fixed release, Bar no newer one: {lines:?}");
        assert_eq!(stuck, ["Plack 1.0055", "Bar 1.0"]);
        let s = |v: &[&str]| v.iter().map(|d| d.to_string()).collect::<Vec<_>>();
        assert_eq!(no_fix_line(&s(&["Net-Server 2.018"])), "! Net-Server 2.018 has advisories with no fixed release yet (see `caravan audit`)");
        assert_eq!(no_fix_line(&s(&["Bar 1.0", "Foo 2.1"])), "! 2 dists have advisories with no fixed release yet: Bar 1.0, Foo 2.1 (see `caravan audit`)");
        assert_eq!(no_fix_line(&s(&["A 1", "B 1", "C 1", "D 1", "E 1"])), "! 5 dists have advisories with no fixed release yet: A 1, B 1, C 1 and 2 more (see `caravan audit`)");
    }
}
