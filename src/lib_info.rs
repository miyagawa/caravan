//! `caravan lib info TARGET`: the release `caravan lib install TARGET` would pick, and what the
//! perl's site library or the local::lib has of it.
//!
//! The release comes from the indexes as `lib install` asks them. Its abstract, license and
//! requirements come from a build of it in the artifact repository, when there is one: no
//! archive is downloaded. Public CPAN's releases get their date from MetaCPAN; `--offline`
//! reads the cached index and asks nothing.

use crate::index::Found;
use crate::info::{Core, Dist, Have, Info, Installed, Kind, Latest, Source};
use crate::libs::Dest;
use crate::perl::Perl;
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
    match look_up(&a, module, version) {
        Ok(info) => {
            info.print(a.json, a.all);
            ExitCode::SUCCESS
        }
        Err(e) => crate::errors::exit_with(1, e),
    }
}

fn look_up(a: &Args, module: String, version: Option<String>) -> Result<Info, String> {
    let perl = Perl::find_for_lib(a.perl.as_deref()).map_err(|e| format!("{e:#}"))?;
    let Some(layout) = a.dest.layout(&perl) else {
        return Err(format!("{} doesn't say where its site library is: use -l DIR", perl.path.display()));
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
    let mut picker = Picker::from_options(&opts, crate::dirs::cache_dir());
    if a.offline {
        picker.services.mode = crate::sources::Mode::Offline;
    }
    crate::sources::restrict(&picker.services);
    let http = crate::http::Http::with_retries(opts.settings.retries());
    let mut lookup = Lookup { args: a, module, version, set, settings: opts.settings.clone(), picker, http, public: false };
    if a.offline {
        lookup.check_copies()?;
    }
    let owner = lookup.picker.latest_checked(&lookup.module)?;
    // public CPAN's: MetaCPAN dates it and knows its developer releases. Not a module an
    // index other than public CPAN owns or is pinned to: its name stays there
    let private = owner.as_ref().is_some_and(|o| o.pinned || !o.public) || lookup.set.as_ref().is_some_and(|s| s.pin(&lookup.module).is_some());
    lookup.public = !private && !replaces_cpan && crate::sources::allowed(crate::sources::Service::ReleaseData);

    let found = lookup.pick(owner.as_ref())?;
    let di = crate::dist::DistnameInfo::new(&crate::dist::expand_pause_path(&found.distfile));
    let mut info = Info { kind: Kind::Lib, module: lookup.module.clone(), ..Default::default() };
    info.version = found.version.clone().filter(|v| !v.is_empty() && v != "undef");
    let main = crate::module_name::from_dist(&di.dist);
    info.dist = Some(Dist { name: di.dist.clone(), version: di.version.clone(), main_module: Some(main), pathname: Some(found.distfile.clone()) });
    let index = match &owner {
        Some(o) if private => o.url.clone(),
        _ => lookup.set.as_ref().map(|s| s.default_url().to_string()).or_else(|| lookup.picker.mirrors.first().cloned()).unwrap_or_else(|| crate::indexes::CPAN.to_string()),
    };
    info.source = Source { kind: "index", index: Some(crate::log::redact_uri(&index)), index_shown: Some(lookup.shown(&index)), public: Some(crate::indexes::public_cpan(&index)), pathname: Some(found.distfile.clone()), ..Default::default() };
    if lookup.public && !a.offline {
        info.release_date = lookup.release_date(&found.distfile).map(crate::clock::ymd);
    }
    info.latest = owner.as_ref().map(|o| lookup.latest(o, &found));

    let there = Destination::new(&a.dest, &perl, &layout)?;
    let at = there.describe(&lookup.module, &mut info);

    // the release's metadata, from a build of it for this perl
    let builds = crate::dirs::caravan_home().join("builds").join(format!("{}-{}", perl.cfg("version"), perl.archname));
    let repo = crate::store::Repository::load(&builds, &opts.settings);
    let build = repo.by_distname(&di.distvname).find(|b| crate::resolve::same_pause_path(b.pathname(), &found.distfile) && b.build_key().is_none());
    match build {
        Some(b) => {
            crate::info::from_build(b, b.provides(), &mut info, &mut |m| there.find(m).map(|i| Have { version: i.version, dist: None, core: i.from_perl_lib }));
            if !b.package().is_empty() {
                info.dist.as_mut().unwrap().main_module = Some(b.package().to_string());
            }
        }
        None => {
            info.no_metadata = Some(format!("none of {} in {}: the abstract, license and requirements come from a build", di.distvname, crate::event::tilde(&crate::dirs::caravan_home().join("builds").display().to_string())));
        }
    }
    let new = info.version.clone().unwrap_or(di.version);
    info.notes.push(lookup.what_install_does(at.as_ref(), &new));
    Ok(info)
}

fn parsed(v: Option<&str>) -> Version {
    Version::parse(v.filter(|s| !s.is_empty() && *s != "undef").unwrap_or("0")).unwrap_or_else(Version::zero)
}

fn fits(f: &Found, v: &str) -> bool {
    crate::requirements::Requirement::parse(v).is_ok_and(|r| r.accepts_str(f.version.as_deref().filter(|x| *x != "undef").unwrap_or("0")))
}

/// The module looked up, and where
struct Lookup<'a> {
    args: &'a Args,
    module: String,
    version: Option<String>,
    set: Option<crate::indexes::IndexSet>,
    settings: crate::settings::Settings,
    picker: Picker,
    http: crate::http::Http,
    /// whether MetaCPAN may be asked about the module
    public: bool,
}

impl Lookup<'_> {
    fn cooldown(&self) -> &crate::cooldown::Policy {
        self.settings.cooldown()
    }

    fn release_date(&self, distfile: &str) -> Option<u64> {
        crate::cooldown::release_date(&self.http, &crate::dirs::cache_dir(), &crate::dist::expand_pause_path(distfile), true)
    }

    fn shown(&self, url: &str) -> String {
        match &self.set {
            Some(s) => s.shown(url),
            None if crate::indexes::public_cpan(url) => "CPAN".to_string(),
            None => crate::log::redact_uri(url.trim_end_matches('/')),
        }
    }

    /// The indexes a lookup asked, for "isn't on ..." messages
    fn index_names(&self) -> String {
        let urls: Vec<String> = match &self.set {
            Some(s) => s.urls(),
            None => self.picker.mirrors.first().cloned().into_iter().collect(),
        };
        let mut names: Vec<String> = vec![];
        for n in urls.iter().map(|u| self.shown(u)) {
            if !names.contains(&n) {
                names.push(n);
            }
        }
        names.join(", ")
    }

    /// Another caravan lib command with this one's perl, destination, indexes and cooldown, so
    /// it picks the same release and asks the same servers; None when an index URL carries
    /// credentials, which aren't printed
    fn command(&self, sub: &str, more: &[&str]) -> Option<String> {
        let mut words: Vec<String> = vec!["caravan".into(), "lib".into(), sub.into()];
        match &self.args.dest {
            Dest::Site => {}
            Dest::Local(d) => words.extend(["-l".to_string(), d.display().to_string()]),
            Dest::Contained(d) => words.extend(["-L".to_string(), d.display().to_string()]),
        }
        if let Some(p) = &self.args.perl {
            words.extend(["--perl".to_string(), p.clone()]);
        }
        if let Some(s) = &self.set {
            // a default index that was set, whether or not it's a mirror of public CPAN
            let default = Some(s.default_url().to_string()).filter(|u| u.trim_end_matches('/') != crate::indexes::CPAN.trim_end_matches('/'));
            let listed: Vec<String> = s.searched().map(|i| i.url.clone()).filter(|u| Some(u) != default.as_ref()).collect();
            if listed.iter().chain(default.iter()).any(|u| crate::log::redact_uri(u) != *u) {
                return None;
            }
            words.extend(listed.into_iter().flat_map(|u| ["-i".to_string(), u]));
            words.extend(default.into_iter().flat_map(|u| ["--default-index".to_string(), u]));
        }
        if !self.args.offline {
            words.extend(self.cooldown().flags());
        }
        words.extend(more.iter().map(|m| m.to_string()));
        words.push(self.args.target.clone());
        Some(words.iter().map(|w| crate::runner::shell_quote(w)).collect::<Vec<_>>().join(" "))
    }

    /// --offline: every index has a cached copy, as one without can't say what it lists
    fn check_copies(&self) -> Result<(), String> {
        let urls: Vec<String> = match &self.set {
            Some(s) => s.urls(),
            None => self.picker.mirrors.clone(),
        };
        for url in urls {
            if self.picker.index(url.trim_end_matches('/')).is_err() {
                let how = self.command("info", &[]).map_or_else(|| "run it once without --offline".to_string(), |c| format!("run `{c}` once to fetch it"));
                return Err(format!("No copy of the index {} is cached yet: {how}", self.shown(&url)));
            }
        }
        Ok(())
    }

    /// --dev: MetaCPAN's newest release in the range, developer releases included, when
    /// it's newer than `than` and the cooldown lets it through
    fn dev_release(&self, than: Option<&Found>) -> Option<Found> {
        if !(self.args.dev && self.public && !self.args.offline) {
            return None;
        }
        let range = self.version.as_deref().filter(|v| !v.is_empty() && *v != "0");
        let d = crate::index::search_metacpan(&self.http, &self.module, range, true).ok().flatten()?;
        if than.is_some_and(|t| parsed(d.version.as_deref()) <= parsed(t.version.as_deref())) {
            return None;
        }
        // the cooldown holds a developer release back as it does any other
        let exact = self.version.as_deref().is_some_and(|r| r.trim_start().starts_with("=="));
        let cooled = !exact && self.cooldown().applies(&self.module, Some(&crate::cooldown::dist_name(&d.distfile))) && !self.release_date(&d.distfile).is_some_and(|t| !self.cooldown().too_new(t));
        (!cooled).then_some(d)
    }

    /// The release an install would pick
    fn pick(&self, owner: Option<&crate::resolve::picker::Owned>) -> Result<Found, String> {
        let asked = self.version.as_deref().map(|v| format!(" {}", crate::resolve::show_req(v))).unwrap_or_default();
        let module = &self.module;
        let found: Found = if self.args.offline {
            match (owner, self.version.as_deref()) {
                (Some(o), Some(v)) if !fits(&o.found, v) => {
                    return Err(format!("The cached index has {module} {}, which isn't{asked}: older releases are looked up on CPAN's services, which --offline doesn't ask", o.found.version.as_deref().unwrap_or("with no version")));
                }
                (Some(o), _) => o.found.clone(),
                (None, _) => return Err(format!("{module} isn't in the cached index ({})", self.index_names())),
            }
        } else {
            let mut said = vec![];
            let picked = self.picker.newest(&self.module, self.version.as_deref(), &mut |m| said.push(m.to_string()));
            // no stable release fits: a developer release may
            let picked = match picked {
                Err(Unfit::NotFound | Unfit::Cooldown) => self.dev_release(None).ok_or(picked.unwrap_err()),
                p => p,
            };
            match picked {
                Ok(f) => f,
                Err(Unfit::NotFound) => return Err(format!("{module}{asked} isn't on {}", self.index_names())),
                Err(Unfit::Cooldown) => return Err(format!("{}\nNo release of {module}{asked} is outside the cooldown ({}); --cooldown 0 turns it off", said.join("\n"), self.cooldown().human())),
                Err(Unfit::Unreachable(e)) => return Err(e),
            }
        };
        Ok(self.dev_release(Some(&found)).unwrap_or(found))
    }

    /// The index's latest, and what held it back from being `found`
    fn latest(&self, o: &crate::resolve::picker::Owned, found: &Found) -> Latest {
        let latest = crate::dist::DistnameInfo::new(&crate::dist::expand_pause_path(&o.found.distfile));
        // the index's latest is newer than the pick and fits what was asked: the cooldown
        // is what passed it over
        let passed = !self.args.offline && self.public && parsed(o.found.version.as_deref()) > parsed(found.version.as_deref()) && self.version.as_deref().is_none_or(|r| fits(&o.found, r));
        let held = if passed && self.cooldown().applies(&self.module, Some(&latest.dist)) {
            let cool = self.cooldown().human();
            match self.release_date(&o.found.distfile) {
                Some(date) if self.cooldown().too_new(date) => Some(format!("the cooldown ({} old; cooldown {cool})", crate::cooldown::age(date))),
                Some(_) => None,
                None => Some(format!("the cooldown ({}; cooldown {cool})", crate::cooldown::unknown_date())),
            }
        } else {
            None
        };
        Latest { version: latest.version, pathname: o.found.distfile.clone(), held_back_by: held }
    }

    /// What an install would do with `new`, over the copy `at` the destination
    fn what_install_does(&self, at: Option<&crate::perl::Installed>, new: &str) -> String {
        let dev: &[&str] = if self.args.dev { &["--dev"] } else { &[] };
        let cmd = self.command("install", dev).unwrap_or_else(|| "caravan lib install with these options".to_string());
        match at.map(|i| (i.version.clone(), i.from_perl_lib)) {
            None => format!("{cmd} installs {new}"),
            Some((Some(old), _)) if parsed(Some(&old)) == parsed(Some(new)) => format!("{old} is installed: {cmd} has nothing to do"),
            Some((Some(old), _)) if parsed(Some(&old)) > parsed(Some(new)) => format!("{old} is installed, newer than this release"),
            Some((old, core)) => format!("{cmd} {} {} to {new}", if core { "upgrades core's" } else { "upgrades" }, old.unwrap_or_else(|| "the installed copy".into())),
        }
    }
}

/// What the destination has: the perl's @INC, DIR first with -l; DIR and core with -L
struct Destination<'a> {
    dest: &'a Dest,
    layout: &'a crate::store::Layout,
    perl_version: String,
    checker: crate::perl::ModuleChecker,
    core_dirs: Vec<String>,
    dest_dirs: [String; 2],
    inc: Vec<String>,
}

impl<'a> Destination<'a> {
    fn new(dest: &'a Dest, perl: &Perl, layout: &'a crate::store::Layout) -> Result<Destination<'a>, String> {
        let core_dirs: Vec<String> = [perl.cfg("archlibexp"), perl.cfg("privlibexp")].iter().filter(|d| !d.is_empty()).map(|d| d.to_string()).collect();
        let dest_dirs = [layout.arch.to_string_lossy().into_owned(), layout.lib.to_string_lossy().into_owned()];
        let inc: Vec<String> = match dest {
            Dest::Site if crate::store::test_site_dir().is_none() => perl.inc.clone(),
            Dest::Site | Dest::Local(_) => dest_dirs.iter().chain(&perl.inc).cloned().collect(),
            Dest::Contained(_) => dest_dirs.iter().chain(&core_dirs).cloned().collect(),
        };
        let checker = crate::perl::ModuleChecker::spawn(perl).map_err(|e| format!("{e:#}"))?;
        Ok(Destination { dest, layout, perl_version: perl.cfg("version").to_string(), checker, core_dirs, dest_dirs, inc })
    }

    fn find(&self, module: &str) -> Option<crate::perl::Installed> {
        self.checker.find(module, &self.inc, &self.core_dirs).ok().flatten()
    }

    /// Put what it has of `module` into `info`; the copy that's used
    fn describe(&self, module: &str, info: &mut Info) -> Option<crate::perl::Installed> {
        let perl_version = &self.perl_version;
        (info.have_where, info.installed_where) = match self.dest {
            Dest::Site => (format!("perl {perl_version}"), format!("perl {perl_version}'s site library")),
            Dest::Local(d) | Dest::Contained(d) => {
                let dir = crate::event::tilde(&d.display().to_string());
                (dir.clone(), dir)
            }
        };
        let i = self.find(module)?;
        if i.from_perl_lib {
            info.core = Some(Core { perl: perl_version.clone(), version: i.version.clone(), used: true, file: Some(i.file.clone()) });
            return Some(i);
        }
        let in_dest = self.dest_dirs.iter().any(|d| Path::new(&i.file).starts_with(d));
        let site = matches!(self.dest, Dest::Site);
        let record = crate::libs::record_of(self.layout, module).filter(|_| in_dest || site);
        let root = match (self.dest, in_dest) {
            (Dest::Local(d) | Dest::Contained(d), true) => d.display().to_string(),
            _ => self.inc.iter().find(|d| !d.is_empty() && Path::new(&i.file).starts_with(d.as_str())).cloned().unwrap_or_default(),
        };
        info.installed = Some(Installed { place: if in_dest && !site { "local_lib" } else { "site" }, root, version: i.version.clone(), file: i.file.clone(), record: record.as_ref().map(|(k, _)| *k), dist: record.and_then(|(_, d)| d) });
        // the perl's own copy, behind the installed one
        if let Some(c) = self.checker.find(module, &self.core_dirs, &self.core_dirs).ok().flatten() {
            info.core = Some(Core { perl: perl_version.clone(), version: c.version, used: false, file: Some(c.file) });
        }
        Some(i)
    }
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
