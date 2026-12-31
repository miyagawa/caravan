//! `caravan lib info TARGET`: the release `caravan lib install TARGET` would pick, and what the
//! perl's site library or the local::lib has of it.
//!
//! The release comes from the indexes as `lib install` asks them. Its abstract, license and
//! requirements come from a build of it in the artifact repository, when there is one: no
//! archive is downloaded. Public CPAN's releases get their date from MetaCPAN; `--offline`
//! reads the cached index and asks nothing.

use crate::index::Found;
use crate::info::{Core, Dist, Have, Info, Installed, Kind, Latest, Provided, Source};
use crate::libs::Dest;
use crate::resolve::picker::{Picker, Unfit};
use crate::version::Version;
use std::path::Path;
use std::process::ExitCode;

pub(crate) struct Args {
    pub target: String,
    pub perl: Option<String>,
    pub dest: Dest,
    pub dev: bool,
    pub offline: bool,
    pub all: bool,
    pub json: bool,
}

/// The module and the version asked for; Err: what `caravan lib info` takes instead
fn target(arg: &str) -> Result<(String, Option<String>), String> {
    use crate::target::Target;
    const TAKES: &str = "caravan lib info takes a module and a version; caravan lib look SOURCE unpacks a source";
    match crate::target::parse_lib(arg) {
        Ok(Target::Module { name, version }) => Ok((name, version)),
        Ok(_) => Err(format!("{arg} is a source. {TAKES}")),
        // Foo@>=2: a range goes without the @
        Err(e) if e.contains("isn't a version or a source") => match arg.split_once('@') {
            Some((m, rest)) if rest.starts_with(['>', '<', '=', '!']) => Err(format!("{arg}: a range goes right after the module: '{m}{rest}'")),
            _ => Err(format!("{arg}: what follows @ isn't a version. {TAKES}")),
        },
        Err(e) => Err(e),
    }
}

/// Inside a project whose caravan.toml or cpanfile sets indexes: say they don't apply here, so
/// a private module's name isn't sent to public CPAN unnoticed. The cpanfile is read as
/// text for its `mirror` lines, never run: `caravan lib` runs no code of the project's.
fn project_indexes_note(module: &str) {
    let Some(root) = crate::locate::find_project() else { return };
    let toml = crate::caravan_toml::load(&root).ok().flatten();
    let mirror_line = |l: &str| l.trim_start().strip_prefix("mirror").is_some_and(|rest| rest.starts_with([' ', '\t', '(', '\'', '"']));
    let in_cpanfile = std::fs::read_to_string(root.join("cpanfile")).is_ok_and(|text| text.lines().any(mirror_line));
    if in_cpanfile || crate::indexes::project_sets(toml.as_ref()) {
        eprintln!("note: this project's indexes don't apply to caravan lib: {module} is looked up on public CPAN. --default-index URL keeps names off public services; caravan info {module} shows the project's pin.");
    }
}

pub(crate) fn run(a: Args) -> ExitCode {
    let (module, version) = match target(&a.target) {
        Ok(t) => t,
        Err(e) => return crate::info::usage_error(&["lib", "info"], &e).print(),
    };
    let fail = |e: String| {
        crate::errors::print_error(e);
        ExitCode::from(1)
    };
    let mut perl = match crate::perl::Perl::find_unpinned(a.perl.as_deref()) {
        Ok(p) => p,
        Err(e) => return fail(format!("{e:#}")),
    };
    // CARAVAN_TEST_SITE_DIR stands in for the site library: the real one doesn't count
    if crate::store::test_site_dir().is_some() {
        let site = [perl.cfg("sitelibexp").to_string(), perl.cfg("sitearchexp").to_string()];
        perl.inc.retain(|d| !site.iter().any(|s| !s.is_empty() && d.starts_with(s.as_str())));
    }
    let Some(layout) = a.dest.layout(&perl) else {
        return fail(format!("{} doesn't say where its site library is: use -l DIR", perl.path.display()));
    };
    let set = Some(crate::indexes::outside_project()).filter(|s| s.is_custom());
    let replaces_cpan = set.as_ref().is_some_and(|s| s.replaces_cpan());
    if !replaces_cpan && !a.offline {
        project_indexes_note(&module);
    }
    if a.dev && replaces_cpan && !a.offline {
        eprintln!("! --dev has no effect with --default-index: developer releases are looked up on MetaCPAN, which the default index replaces");
    }
    let opts = crate::options::Options { indexes: set.clone(), dev_release: a.dev && !a.offline, metadb_newest_first: true, offline: a.offline, ..Default::default() };
    let cooldown = || opts.settings.cooldown();
    let mut picker = Picker::from_options(&opts, crate::dirs::cache_dir());
    if a.offline {
        picker.services.mode = crate::sources::Mode::Offline;
    }
    crate::sources::restrict(&picker.services);
    let http = crate::http::Http::with_retries(opts.settings.retries());
    let shown = |url: &str| match &set {
        Some(s) => s.shown(url),
        None if crate::indexes::public_cpan(url) => "CPAN".to_string(),
        None => crate::log::redact_uri(url.trim_end_matches('/')),
    };
    // another caravan lib command with this one's perl, destination, indexes and cooldown, so
    // it picks the same release and asks the same servers; None when an index URL carries
    // credentials, which aren't printed
    let command = |sub: &str, more: &[&str]| -> Option<String> {
        let mut words: Vec<String> = vec!["caravan".into(), "lib".into(), sub.into()];
        match &a.dest {
            Dest::Site => {}
            Dest::Local(d) => words.extend(["-l".to_string(), d.display().to_string()]),
            Dest::Contained(d) => words.extend(["-L".to_string(), d.display().to_string()]),
        }
        if let Some(p) = &a.perl {
            words.extend(["--perl".to_string(), p.clone()]);
        }
        if let Some(s) = &set {
            // a default index that was set, whether or not it's a mirror of public CPAN
            let default = Some(s.default_url().to_string()).filter(|u| u.trim_end_matches('/') != crate::indexes::CPAN.trim_end_matches('/'));
            let listed: Vec<String> = s.searched().map(|i| i.url.clone()).filter(|u| Some(u) != default.as_ref()).collect();
            if listed.iter().chain(default.iter()).any(|u| crate::log::redact_uri(u) != *u) {
                return None;
            }
            words.extend(listed.into_iter().flat_map(|u| ["-i".to_string(), u]));
            words.extend(default.into_iter().flat_map(|u| ["--default-index".to_string(), u]));
        }
        if !a.offline {
            words.extend(cooldown().flags());
        }
        words.extend(more.iter().map(|m| m.to_string()));
        words.push(a.target.clone());
        Some(words.iter().map(|w| crate::runner::shell_quote(w)).collect::<Vec<_>>().join(" "))
    };
    if a.offline {
        // the copies caravan has, or nothing: an index with no copy can't say what it lists
        let urls: Vec<String> = match &set {
            Some(s) => s.searched().map(|i| i.url.clone()).chain([s.default_url().to_string()]).collect(),
            None => picker.mirrors.clone(),
        };
        for url in urls {
            if picker.index(url.trim_end_matches('/')).is_err() {
                let how = command("info", &[]).map_or_else(|| "run it once without --offline".to_string(), |c| format!("run `{c}` once to fetch it"));
                return fail(format!("No copy of the index {} is cached yet: {how}", shown(&url)));
            }
        }
    }
    let owner = match picker.latest_checked(&module) {
        Ok(o) => o,
        Err(e) => return fail(e),
    };
    // public CPAN's: MetaCPAN dates it and knows its developer releases. Not a module an
    // index other than public CPAN owns or is pinned to: its name stays there
    let private = owner.as_ref().is_some_and(|o| o.pinned || !o.public) || set.as_ref().is_some_and(|s| s.pin(&module).is_some());
    let public = !private && !replaces_cpan && crate::sources::allowed(crate::sources::Service::ReleaseData);
    let v = |s: Option<&str>| Version::parse(s.filter(|s| !s.is_empty() && *s != "undef").unwrap_or("0")).unwrap_or_else(Version::zero);
    // --dev: MetaCPAN's newest release in the range, developer releases included, when
    // it's newer than `than` and the cooldown lets it through
    let dev_release = |than: Option<&Found>| -> Option<Found> {
        if !(a.dev && public && !a.offline) {
            return None;
        }
        let range = version.as_deref().filter(|v| !v.is_empty() && *v != "0");
        let d = crate::index::search_metacpan(&http, &module, range, true).ok().flatten()?;
        if than.is_some_and(|t| v(d.version.as_deref()) <= v(t.version.as_deref())) {
            return None;
        }
        // the cooldown holds a developer release back as it does any other
        let exact = version.as_deref().is_some_and(|r| r.trim_start().starts_with("=="));
        let cooled = !exact && cooldown().applies(&module, Some(&crate::cooldown::dist_name(&d.distfile))) && !crate::cooldown::release_date(&http, &crate::dirs::cache_dir(), &crate::dist::expand_pause_path(&d.distfile), true).is_some_and(|t| !cooldown().too_new(t));
        (!cooled).then_some(d)
    };
    let fits = |f: &Found, v: &str| crate::requirements::Requirement::parse(v).is_ok_and(|r| r.accepts_str(f.version.as_deref().filter(|x| *x != "undef").unwrap_or("0")));
    let asked = version.as_deref().map(|v| format!(" {}", crate::resolve::show_req(v))).unwrap_or_default();
    let found: Found = if a.offline {
        match (&owner, version.as_deref()) {
            (Some(o), Some(v)) if !fits(&o.found, v) => {
                return fail(format!("The cached index has {module} {}, which isn't{asked}: older releases are looked up on CPAN's services, which --offline doesn't ask", o.found.version.as_deref().unwrap_or("with no version")));
            }
            (Some(o), _) => o.found.clone(),
            (None, _) => return fail(format!("{module} isn't in the cached index ({})", index_names(&set, &picker, &shown))),
        }
    } else {
        let mut said = vec![];
        let picked = picker.newest(&module, version.as_deref(), &mut |m| said.push(m.to_string()));
        // no stable release fits: a developer release may
        let picked = match picked {
            Err(Unfit::NotFound | Unfit::Cooldown) => dev_release(None).ok_or(picked.unwrap_err()),
            p => p,
        };
        match picked {
            Ok(f) => f,
            Err(Unfit::NotFound) => return fail(format!("{module}{asked} isn't on {}", index_names(&set, &picker, &shown))),
            Err(Unfit::Cooldown) => return fail(format!("{}\nNo release of {module}{asked} is outside the cooldown ({}); --cooldown 0 turns it off", said.join("\n"), cooldown().human())),
            Err(Unfit::Unreachable(e)) => return fail(e),
        }
    };
    let found = dev_release(Some(&found)).unwrap_or(found);
    let di = crate::dist::DistnameInfo::new(&crate::dist::expand_pause_path(&found.distfile));
    let mut info = Info { kind: Kind::Lib, module: module.clone(), ..Default::default() };
    info.version = found.version.clone().filter(|v| !v.is_empty() && v != "undef");
    let main = di.dist.replace('-', "::");
    info.dist = Some(Dist { name: di.dist.clone(), version: di.version.clone(), main_module: Some(main), pathname: Some(found.distfile.clone()) });
    let index = match &owner {
        Some(o) if private => o.url.clone(),
        _ => set.as_ref().map(|s| s.default_url().to_string()).or_else(|| picker.mirrors.first().cloned()).unwrap_or_else(|| crate::indexes::CPAN.to_string()),
    };
    info.source = Source { kind: "index", index: Some(crate::log::redact_uri(&index)), index_shown: Some(shown(&index)), public: Some(crate::indexes::public_cpan(&index)), pathname: Some(found.distfile.clone()), ..Default::default() };
    if public && !a.offline {
        info.release_date = crate::cooldown::release_date(&http, &crate::dirs::cache_dir(), &crate::dist::expand_pause_path(&found.distfile), true).map(crate::info::ymd);
    }
    if let Some(o) = &owner {
        let latest = crate::dist::DistnameInfo::new(&crate::dist::expand_pause_path(&o.found.distfile));
        // the index's latest is newer than the pick and fits what was asked: the cooldown
        // is what passed it over
        let passed = !a.offline && public && v(o.found.version.as_deref()) > v(found.version.as_deref()) && version.as_deref().is_none_or(|r| fits(&o.found, r));
        let held = if passed && cooldown().applies(&module, Some(&latest.dist)) {
            let cool = cooldown().human();
            match crate::cooldown::release_date(&http, &crate::dirs::cache_dir(), &crate::dist::expand_pause_path(&o.found.distfile), true) {
                Some(date) if cooldown().too_new(date) => Some(format!("the cooldown ({} old; cooldown {cool})", crate::cooldown::age(date))),
                Some(_) => None,
                None => Some(format!("the cooldown ({}; cooldown {cool})", crate::cooldown::unknown_date())),
            }
        } else {
            None
        };
        info.latest = Some(Latest { version: latest.version, pathname: o.found.distfile.clone(), held_back_by: held });
    }

    // what the destination has: the perl's @INC, DIR first with -l; DIR and core with -L
    let core_dirs: Vec<String> = [perl.cfg("archlibexp"), perl.cfg("privlibexp")].iter().filter(|d| !d.is_empty()).map(|d| d.to_string()).collect();
    let dest_dirs = [layout.arch.to_string_lossy().into_owned(), layout.lib.to_string_lossy().into_owned()];
    let inc: Vec<String> = match &a.dest {
        Dest::Site if crate::store::test_site_dir().is_some() => dest_dirs.iter().cloned().chain(perl.inc.iter().cloned()).collect(),
        Dest::Site => perl.inc.clone(),
        Dest::Local(_) => dest_dirs.iter().cloned().chain(perl.inc.iter().cloned()).collect(),
        Dest::Contained(_) => dest_dirs.iter().cloned().chain(core_dirs.iter().cloned()).collect(),
    };
    let checker = match crate::perl::ModuleChecker::spawn(&perl) {
        Ok(c) => c,
        Err(e) => return fail(format!("{e:#}")),
    };
    let look = |m: &str| checker.find(m, &inc, &core_dirs).ok().flatten();
    let perl_version = perl.cfg("version").to_string();
    let where_ = match &a.dest {
        Dest::Site => format!("perl {perl_version}'s site library"),
        Dest::Local(d) | Dest::Contained(d) => crate::event::tilde(&d.display().to_string()),
    };
    info.have_where = match &a.dest {
        Dest::Site => format!("perl {perl_version}"),
        Dest::Local(d) | Dest::Contained(d) => crate::event::tilde(&d.display().to_string()),
    };
    info.installed_where = where_;
    let at = look(&module);
    if let Some(i) = &at {
        if i.from_perl_lib {
            info.core = Some(Core { perl: perl_version.clone(), version: i.version.clone(), used: true, file: Some(i.file.clone()) });
        } else {
            let in_dest = dest_dirs.iter().any(|d| Path::new(&i.file).starts_with(d));
            let record = crate::libs::record_of(&layout, &module).filter(|_| in_dest || matches!(a.dest, Dest::Site));
            let root = match (&a.dest, in_dest) {
                (Dest::Local(d) | Dest::Contained(d), true) => d.display().to_string(),
                _ => inc.iter().find(|d| !d.is_empty() && Path::new(&i.file).starts_with(d.as_str())).cloned().unwrap_or_default(),
            };
            info.installed = Some(Installed { place: if in_dest && !matches!(a.dest, Dest::Site) { "local_lib" } else { "site" }, root, version: i.version.clone(), file: i.file.clone(), record: record.as_ref().map(|(k, _)| *k), dist: record.and_then(|(_, d)| d) });
            // the perl's own copy, behind the installed one
            if let Some(c) = checker.find(&module, &core_dirs, &core_dirs).ok().flatten() {
                info.core = Some(Core { perl: perl_version.clone(), version: c.version, used: false, file: Some(c.file) });
            }
        }
    }

    // the release's metadata, from a build of it for this perl
    let builds = crate::dirs::caravan_home().join("builds").join(format!("{}-{}", perl.cfg("version"), perl.archname));
    let repo = crate::store::Repository::load(&builds, &opts.settings);
    let build = repo.by_distname(&di.distvname).find(|b| crate::resolve::same_pause_path(b.pathname(), &found.distfile) && b.build_key().is_none());
    match build {
        Some(b) => {
            crate::info::describe(&b.path, &mut info);
            if let Some(meta) = b.meta() {
                crate::info::requirements(meta, &mut info, &mut |m| look(m).map(|i| Have { version: i.version, dist: None, core: i.from_perl_lib }));
            }
            let meta = b.meta();
            let manifest = b.manifest();
            let file = |pkg: &str| {
                let rel = format!("{}.pm", pkg.replace("::", "/"));
                meta.and_then(|m| m.provides.get(pkg)).map(|(f, _)| f.clone()).filter(|f| !f.is_empty()).or_else(|| ["lib", "arch"].iter().any(|d| manifest.files(d).contains(&rel)).then(|| format!("lib/{rel}")))
            };
            info.provides = b.provides().iter().map(|(p, v)| Provided { module: p.clone(), version: v.clone().filter(|v| !v.is_empty()), file: file(p) }).collect();
            if !b.package().is_empty() {
                info.dist.as_mut().unwrap().main_module = Some(b.package().to_string());
            }
            info.build = Some(b.path.clone());
        }
        None => {
            info.no_metadata = Some(format!("none of {} in {}: the abstract, license and requirements come from a build", di.distvname, crate::event::tilde(&crate::dirs::caravan_home().join("builds").display().to_string())));
        }
    }
    // what an install would do
    let dev: &[&str] = if a.dev { &["--dev"] } else { &[] };
    let cmd = command("install", dev).unwrap_or_else(|| "caravan lib install with these options".to_string());
    let new = info.version.clone().unwrap_or_else(|| di.version.clone());
    info.notes.push(match at.as_ref().map(|i| (i.version.clone(), i.from_perl_lib)) {
        None => format!("{cmd} installs {new}"),
        Some((Some(old), _)) if v(Some(&old)) == v(Some(&new)) => format!("{old} is installed: {cmd} has nothing to do"),
        Some((Some(old), _)) if v(Some(&old)) > v(Some(&new)) => format!("{old} is installed, newer than this release"),
        Some((old, core)) => format!("{cmd} {} {} to {new}", if core { "upgrades core's" } else { "upgrades" }, old.unwrap_or_else(|| "the installed copy".into())),
    });
    info.print(a.json, a.all);
    ExitCode::SUCCESS
}

/// The indexes a lookup asked, for "isn't on ..." messages
fn index_names(set: &Option<crate::indexes::IndexSet>, picker: &Picker, shown: &dyn Fn(&str) -> String) -> String {
    let urls: Vec<String> = match set {
        Some(s) => s.searched().map(|i| i.url.clone()).chain([s.default_url().to_string()]).collect(),
        None => picker.mirrors.first().cloned().into_iter().collect(),
    };
    let mut names: Vec<String> = vec![];
    for n in urls.iter().map(|u| shown(u)) {
        if !names.contains(&n) {
            names.push(n);
        }
    }
    names.join(", ")
}

#[cfg(test)]
mod tests {
    #[test]
    fn targets() {
        let t = super::target;
        assert_eq!(t("Moo").unwrap(), ("Moo".to_string(), None));
        assert_eq!(t("Moo/Role.pm").unwrap(), ("Moo::Role".to_string(), None));
        assert_eq!(t("Moo@2.005004").unwrap(), ("Moo".to_string(), Some("== 2.005004".to_string())));
        assert_eq!(t("Moo>=2.0,<3").unwrap().0, "Moo");
        for source in ["dist:HAARG/Moo-2.005005.tar.gz", "https://example.com/Moo-2.005005.tar.gz", "git+https://github.com/moose/Moo.git", "Moo@dist:HAARG/Moo-2.005005.tar.gz"] {
            assert!(t(source).unwrap_err().contains("caravan lib info takes a module and a version; caravan lib look SOURCE unpacks a source"), "{source}");
        }
        assert_eq!(t("Moo@>=2").unwrap_err(), "Moo@>=2: a range goes right after the module: 'Moo>=2'");
    }
}
