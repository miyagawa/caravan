//! The Picker: one ordered list of sources that answers "what serves this requirement on a
//! module" (docs/RESOLVER.md, step 4). A source answers with a build in the artifact
//! repository when it has one, else with a release to build. The project's walk
//! (`Resolver`) asks for a build (`Picker::build`); what none of the sources has built is
//! missing, and the engine's task for it asks the same list for a release
//! (`Picker::release`), from its own thread: the lookups run in parallel, as the builds do.
//! The policies that pass a release over for an older one are here too: the cooldown and
//! the perl ceiling. cpanm's `--cascade-search` is a mode of the list (`Picker::cascade`).

use super::{accepts_all, artifact_perl_too_new, same_pause_path, Query, Resolver};
use crate::cpanfile::CpanFile;
use crate::dist::Dist;
use crate::engine::{perl_too_new, satisfy_version};
use crate::event::{Event, Via};
use crate::http::Http;
use crate::index::{self, Found, PackagesIndex};
use crate::log::{redact_uri, Job, Logger};
use crate::options::Options;
use crate::requirements::Requirement;
use crate::sources::Service;
use crate::store::Artifact;
use crate::sync::Semaphore;
use crate::version::Version;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

/// An index or a lookup service that knows which release has a module (cpm's resolvers)
#[derive(Clone, Debug, PartialEq)]
pub enum Lookup {
    /// an index of pinned versions (a snapshot, `--mirror-index`); strict: stop if it's not there
    Pins { name: String, strict: bool },
    /// a project mirror that wins when it has a satisfying version (Carton's cpanfile mirror)
    Preferred(String),
    /// one of the main CLI's package indexes: when its 02packages lists the module,
    /// it owns it, at every version (uv's first-index, cpanminus #703): a version it hasn't
    /// got fails, naming it, and no later index or CPAN is asked. One that can't be read
    /// fails the lookup too; only one that's read and lacks the module lets the next answer.
    Owner(String),
    /// CPAN MetaDB (version ranges; a plain lookup is answered from the first mirror's index)
    MetaDB,
    /// cpm's `--resolver metadb[,URI,MIRROR]`: the CPAN MetaDB at `uri`, and the one
    /// mirror its answers are fetched from
    MetaDBAt { uri: String, mirror: String },
    /// MetaCPAN (dev releases, version ranges)
    MetaCPAN,
    /// a mirror's 02packages
    Index(String),
    /// a local 02packages file, and the mirror its paths are fetched from
    IndexFile(PathBuf, String),
    /// cpm's `Fixed,Module@version,...`: these modules at exactly these versions
    Fixed(Vec<(String, String)>),
}

impl Lookup {
    /// cpm's `--resolver` syntax: `02packages[,URL]`, `02packages,FILE[,MIRROR]`,
    /// `metadb[,MIRROR]`, `metadb,URI,MIRROR`, `metacpan`.
    pub fn parse(spec: &str, default_mirror: &str) -> Result<Lookup, BadResolver> {
        let mut parts = spec.splitn(3, ',');
        // cpm matches its own resolvers' names without regard to case
        let kind = parts.next().unwrap_or_default().to_ascii_lowercase();
        let (arg, mirror) = (parts.next(), parts.next());
        match kind.as_str() {
            "02packages" | "02package" => {
                let arg = arg.unwrap_or(default_mirror);
                let file = crate::http::file_url_path(arg).and_then(Result::ok).unwrap_or_else(|| PathBuf::from(arg));
                if file.is_file() {
                    return Ok(Lookup::IndexFile(file, mirror.unwrap_or(default_mirror).trim_end_matches('/').to_string()));
                }
                // a mirror directory given as a plain path
                if Path::new(arg).is_dir() {
                    let abs = std::path::absolute(arg).unwrap_or_else(|_| PathBuf::from(arg));
                    return Ok(Lookup::Index(crate::http::file_url(&abs).trim_end_matches('/').to_string()));
                }
                Ok(Lookup::Index(arg.trim_end_matches('/').to_string()))
            }
            "fixed" => {
                let pins: Option<Vec<(String, String)>> = spec.split(',').skip(1).map(|p| p.split_once('@').map(|(m, v)| (m.to_string(), v.to_string()))).collect();
                match pins {
                    Some(p) if !p.is_empty() => Ok(Lookup::Fixed(p)),
                    _ => Err(BadResolver::usage(format!("{spec}: use Fixed,Module@version[,...]"))),
                }
            }
            // cpm's arguments, as Perl's split gives them (no trailing empty ones): none is
            // the default MetaDB and --mirror; one is the mirror; two or more, URI then
            // mirror. A URI that's false to Perl ("", "0") is the default one.
            "metadb" => {
                let mut args: Vec<&str> = spec.split(',').skip(1).collect();
                while args.last().is_some_and(|a| a.is_empty()) {
                    args.pop();
                }
                let (uri, mirror) = match args[..] {
                    [] => ("", default_mirror),
                    [mirror] => ("", mirror),
                    [uri, mirror, ..] => (uri, mirror),
                };
                let uri = if uri.is_empty() || uri == "0" { DEFAULT_CPANMETADB } else { uri };
                Ok(Lookup::MetaDBAt { uri: uri.to_string(), mirror: normalize_mirror(mirror)? })
            }
            // cpm's snapshot resolver: the index bead cpm hands over (Picker::set_pins_index)
            "snapshot" => Ok(Lookup::Pins { name: "cpanfile.snapshot".into(), strict: false }),
            "metacpan" => Ok(Lookup::MetaCPAN),
            other => Err(BadResolver::usage(format!("unknown resolver '{other}': use 02packages[,URL], metadb or metacpan"))),
        }
    }
}

/// cpm's MetaDB resolver's default `uri`
const DEFAULT_CPANMETADB: &str = "https://cpanmetadb.plackperl.org/v1.0/";

/// A `--resolver` that can't be used
#[derive(Debug, PartialEq)]
pub struct BadResolver {
    pub msg: String,
    /// where cpm dies with the message alone: the exit status perl gives it (the errno of
    /// the call that failed, 255 without one)
    pub status: Option<u8>,
}

impl BadResolver {
    fn usage(msg: String) -> BadResolver {
        BadResolver { msg, status: None }
    }
}

/// cpm's `normalize_mirror`: an http(s) url as given; anything else a directory (with or
/// without `file://`), which must exist, as its absolute `file://` url
fn normalize_mirror(mirror: &str) -> Result<String, BadResolver> {
    let mirror = mirror.trim_end_matches('/');
    if mirror.starts_with("http://") || mirror.starts_with("https://") {
        return Ok(mirror.to_string());
    }
    let dir = format!("{}/", mirror.strip_prefix("file://").unwrap_or(mirror));
    // perl's `-d`, whose errno is the status `die` exits with
    let errno = match std::fs::metadata(&dir) {
        Ok(m) if m.is_dir() => None,
        Ok(_) => Some(0),
        Err(e) => Some(e.raw_os_error().unwrap_or(0)),
    };
    if let Some(errno) = errno {
        let status = u8::try_from(errno).ok().filter(|s| *s != 0).unwrap_or(255);
        return Err(BadResolver { msg: format!("{dir}: No such directory."), status: Some(status) });
    }
    let abs = std::path::absolute(&dir).unwrap_or_else(|_| PathBuf::from(&dir));
    let url = crate::http::file_url(&abs);
    // the root directory's url is all slashes after the scheme
    Ok(if abs.parent().is_none() { url } else { url.trim_end_matches('/').to_string() })
}

/// Where a module's build or release comes from. The Picker asks them in order
/// (`Picker::sources`), and the first that applies decides.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Source {
    /// what the other half of the run picked for the module: for the walk, a build the
    /// engine made or reused (it looked at the mirrors, the release dates and the perl each
    /// release needs); for a task, the build the walk picked, while it fits what's wanted
    Picked,
    /// a module whose dev releases count (`--dev`'s modules, the cpanfile's `dev`):
    /// MetaCPAN's newest, which knows them. A release only.
    Dev,
    /// the snapshot pins the module: that dist's build, or its release when it isn't built
    Snapshot,
    /// the cpanfile's `dist`, `url` or `git` for the module (or for a dist that provides
    /// it): a build made from there, or that release, archive or repository
    CpanfilePin,
    /// the release is the engine's to pick, whatever is built: under a cooldown, by release
    /// date; a module in `Resolver::deferred`. No build.
    Deferred,
    /// the artifact repository: the newest build that fits, at the index's latest version
    /// when there's a "latest" floor (Carmel #65), and not one too new for the perl ceiling.
    /// A build only.
    Artifacts,
    /// what's asked for says where it is: a git repository, a URL, a directory or an
    /// archive, a PAUSE path. A release only.
    Target,
    /// an index or a lookup service. A release only, which the cooldown may pass over.
    Index(Lookup),
}

/// Where a requirement says its module comes from (the cpanfile's or cpm.yml's `dist`, `url`,
/// `git` for it)
#[derive(Clone, Copy, Default)]
pub(crate) struct Origin<'q> {
    pub dist: Option<&'q str>,
    pub mirror: Option<&'q str>,
    pub url: Option<&'q str>,
    pub git: Option<&'q str>,
    pub git_ref: Option<&'q str>,
}

impl Origin<'_> {
    fn elsewhere(&self) -> bool {
        self.dist.is_some() || self.url.is_some() || self.git.is_some()
    }
}

/// One question for a release: the module (or a path, URL, repository or PAUSE path), every
/// requirement on it merged, and where its requirer says it comes from
pub(crate) struct Ask<'q> {
    pub module: &'q str,
    pub version: Option<&'q str>,
    pub origin: Option<Origin<'q>>,
}

/// A source's answer for a task
pub(crate) enum Pick {
    /// a release to fetch and build, or a build to use (`Dist::prebuilt`)
    Dist(Box<Dist>),
    /// a repository to clone, the ref to check out, and the commit it's known to name
    /// (`Picker::git_rev`): that commit is checked out
    Git { url: String, rev: Option<String>, commit: Option<String> },
}

/// No source has a release for it. `unreachable`: the network errors, when not one source
/// could be asked (an unreachable mirror isn't "not on CPAN")
#[derive(Default)]
pub(crate) struct Miss {
    pub unreachable: Vec<String>,
}

/// Which sources answered one lookup, and the errors of those that couldn't be reached. A
/// source the run may not ask (`crate::sources`) isn't asked, so it's neither.
#[derive(Default)]
struct Tally {
    answered: bool,
    errors: Vec<String>,
    /// an index that must answer and couldn't be read (`Lookup::Owner`): the lookup fails
    /// for it, whatever else answered
    broken: Vec<String>,
    /// a public CPAN index in the main CLI's list owns the module, and its latest didn't
    /// fit: CPAN's history answers, and no later index of the list is asked
    public_owner: bool,
}

impl Tally {
    fn failed(&mut self, e: &str) {
        self.errors.push(redact_uri(e.trim()));
    }

    fn miss(self) -> Miss {
        Miss { unreachable: if !self.broken.is_empty() { self.broken } else if self.answered { vec![] } else { self.errors } }
    }
}

/// What the perl ceiling makes of a release: go on with it, an older release in its
/// place, or none (no release in the range runs on the ceiling)
pub(crate) enum PerlPick {
    Fits,
    Older(Box<Dist>),
    Refused,
}

/// A mirror's 02packages, loaded at most once and shared between jobs (or why it couldn't be).
type IndexCell = Arc<OnceLock<Result<Arc<PackagesIndex>, String>>>;

/// The indexes loaded so far, by mirror: the Pickers of one front end share them
/// (`Picker::share_indexes`), so a mirror's index is fetched and parsed once a process
pub(crate) type Indexes = Arc<Mutex<HashMap<String, IndexCell>>>;

/// Why `Picker::newest` has no release for a module
#[derive(Debug, PartialEq)]
pub(crate) enum Unfit {
    /// no index or service has one within what's asked
    NotFound,
    /// every one that fits is within the cooldown (said to the caller)
    Cooldown,
    /// none that fits is known to run on the perl ceiling
    Perl,
    /// an index that owns modules couldn't be read: why
    Unreachable(String),
}

/// The index whose 02packages lists a module first, and its entry for it (`Picker::latest_checked`)
#[derive(Clone)]
pub(crate) struct Owned {
    pub found: Found,
    /// the index's base URL
    pub url: String,
    /// it's public CPAN's: MetaCPAN dates it, cpanmetadb has its history
    pub public: bool,
    /// the module is pinned to it (the main CLI's `mirror =>`, `[sources]`)
    pub pinned: bool,
}

/// What the cooldown makes of a release (`Picker::cooled`)
enum Cooled {
    /// take it: old enough, exempt, or asked for exactly
    Keep,
    /// take it: no date is known, and it isn't public CPAN's
    Undated,
    /// passed over: its date if known, and the newest older release that fits, if any
    Passed(Option<u64>, Option<Found>),
}

pub(crate) struct Picker {
    /// cpanm's `--cascade-search`: an index's answer that doesn't satisfy the requirement is
    /// passed over for the next source's, and the pins' index (`--mirror-index`, a snapshot)
    /// isn't the last word. Without it the first index that knows the module decides.
    pub(crate) cascade: bool,
    /// installs into the artifact repository: one version of a module for every requirer
    global: bool,
    rebuild: bool,
    dev_release: bool,
    metacpan: bool,
    mirror_first: bool,
    metadb_newest_first: bool,
    dev_modules: Vec<String>,
    cpanmetadb: String,
    resolvers: Vec<Lookup>,
    default_resolvers: Option<bool>,
    /// the pins' index, as the log names it (`--mirror-index`'s file, "cpanfile.snapshot")
    pins_name: Mutex<Option<String>>,
    /// the mirror a `snapshot,MIRROR` resolver's dists come from
    pins_mirror: Mutex<Option<String>>,
    /// `Options::strict_pins_no_dev`
    strict_pins_no_dev: bool,
    /// `latest_checked`'s answers, by module: each is asked once a run
    owners: Mutex<HashMap<String, Result<Option<Owned>, String>>>,
    pub(crate) mirrors: Vec<String>,
    /// the main CLI's package indexes: its lookups, pins and archive URLs. None: a
    /// front end's mirrors and modes
    pub(crate) plan: Option<crate::indexes::IndexSet>,
    /// public CPAN's index, whose 02packages is the data cpanmetadb serves: a plain lookup is
    /// answered from it (`search_cpanmetadb`)
    cpan_index: Option<String>,
    /// which services lookups may ask (`crate::sources`)
    pub(crate) services: crate::sources::Sources,
    /// made when the first request is (its TLS setup isn't free, and a walk makes none)
    http: OnceLock<Http>,
    cache_dir: PathBuf,
    /// requests at once: lookups and the engine's downloads share it
    pub(crate) gate: Arc<Semaphore>,
    /// build.log, for what's no one job's to say (an index that didn't load)
    logger: OnceLock<Arc<Logger>>,
    sources: OnceLock<Vec<Source>>,
    indexes: Indexes,
    /// the mirrors whose index didn't load, as noted in build.log
    noted: Mutex<HashSet<String>>,
    pins_index: OnceLock<Option<PackagesIndex>>,
    /// the project cpanfile's per-module options (dist, url, git, mirror, dev)
    pub(crate) cpanfile: OnceLock<CpanFile>,
    /// the cpanfile's `requires 'perl'`, or the perl in use (then the flag is set): a
    /// release from CPAN that needs a newer perl is passed over for the newest older one
    /// that fits, before it's built
    ceiling: OnceLock<(Version, bool)>,
    /// module -> the snapshot's release for it, where the walk found that dist isn't built
    snapshot_pins: Mutex<HashMap<String, Found>>,
    /// module -> the build the walk picked for it, and the module's version there
    picks: Mutex<HashMap<String, (PathBuf, String)>>,
    /// modules no release of which, within what's asked of them, runs on the perl ceiling:
    /// module => (the range, the lowest perl a release in it needs)
    perl_refused: Mutex<BTreeMap<String, (String, String)>>,
    /// the list core is counted by (`perl::core_count`): `--target-perl`'s perl, a
    /// project's `requires 'perl'` floor (the list `App::core` gives the walk), or for any
    /// other self-contained lib this perl's own. Unset where what's installed in perl's
    /// lib counts as it is (cpanm into this perl's @INC).
    core: OnceLock<crate::perl::CoreList>,
    /// the run's cooldown (`Options::settings`)
    settings: crate::settings::Settings,
    /// `git_key(url, ref)` -> the commit a cpanfile git source is built from: the
    /// project's (the snapshot's, or what the ref names now), shared with its App, and what
    /// a clone found when none was known
    git_revs: GitRevs,
}

/// A cpanfile git source's commit, by `git_key`
pub(crate) type GitRevs = Arc<Mutex<HashMap<String, String>>>;

/// The key of a git source in `GitRevs`: its repository and ref
pub(crate) fn git_key(url: &str, git_ref: Option<&str>) -> String {
    format!("{url}#{}", git_ref.unwrap_or(""))
}

impl Picker {
    /// The Picker of a run with these options: its mirrors, lookup services and modes.
    /// `opts.mirrors` empty means CPAN.
    pub(crate) fn from_options(opts: &Options, cache_dir: PathBuf) -> Picker {
        let plan = opts.indexes.clone();
        let mut mirrors: Vec<String> = match &plan {
            Some(p) => p.download_mirrors(),
            None => opts.mirrors.iter().map(|m| crate::options::mirror_url(m)).collect(),
        };
        if mirrors.is_empty() {
            mirrors.push(crate::indexes::CPAN.to_string());
        }
        // what the run may contact
        let services = match &plan {
            Some(p) => crate::sources::Sources::for_indexes(p),
            None if opts.offline => crate::sources::Sources::new(crate::sources::Mode::Offline, mirrors.first().map(String::as_str)),
            None => crate::sources::Sources::for_mirrors(if opts.mirror_only { crate::sources::Mode::MirrorOnly } else { crate::sources::Mode::Normal }, &mirrors.iter().map(String::as_str).collect::<Vec<_>>()),
        };
        let cpan_index = match &plan {
            Some(p) => (!p.replaces_cpan()).then(|| p.default_url().to_string()),
            // a front end's or the unconfigured main CLI's: CPAN's own three hosts
            None => mirrors.first().filter(|m| is_cpan_mirror(m)).cloned(),
        };
        Picker {
            cascade: opts.cascade_search,
            global: opts.artifact_repo.is_some(),
            rebuild: opts.rebuild,
            dev_release: opts.dev_release,
            metacpan: opts.metacpan,
            mirror_first: opts.mirror_first,
            metadb_newest_first: opts.metadb_newest_first,
            dev_modules: opts.dev_modules.clone(),
            cpanmetadb: opts.cpanmetadb.clone(),
            resolvers: opts.resolvers.clone(),
            default_resolvers: opts.default_resolvers,
            pins_name: Mutex::new(opts.mirror_index.clone()),
            pins_mirror: Mutex::new(None),
            owners: Default::default(),
            strict_pins_no_dev: opts.strict_pins_no_dev,
            mirrors,
            plan,
            cpan_index,
            services,
            http: OnceLock::new(),
            cache_dir,
            gate: Arc::new(Semaphore::new(16)),
            logger: OnceLock::new(),
            sources: OnceLock::new(),
            indexes: Indexes::default(),
            noted: Mutex::new(HashSet::new()),
            pins_index: OnceLock::new(),
            cpanfile: OnceLock::new(),
            ceiling: OnceLock::new(),
            snapshot_pins: Mutex::new(HashMap::new()),
            picks: Mutex::new(HashMap::new()),
            perl_refused: Mutex::new(BTreeMap::new()),
            core: OnceLock::new(),
            settings: opts.settings.clone(),
            git_revs: Default::default(),
        }
    }

    /// A Picker for a walk that only reads the artifact repository (tree, list, exec): the
    /// sources that answer with a build, and no release is ever asked for
    pub(crate) fn builds() -> &'static Picker {
        static BUILDS: OnceLock<Picker> = OnceLock::new();
        BUILDS.get_or_init(|| Picker::from_options(&Options::default(), PathBuf::new()))
    }

    /// The run's cooldown and its exemptions
    fn cooldown_policy(&self) -> &crate::cooldown::Policy {
        self.settings.cooldown()
    }

    /// The run's cooldown, when it applies to `module` (from `dist`, when known)
    fn cooldown_for(&self, module: &str, dist: Option<&str>) -> Option<&crate::cooldown::Policy> {
        let c = self.cooldown_policy();
        c.applies(module, dist).then_some(c)
    }

    // ---- what a run sets before it asks ---------------------------------------------

    /// Use the indexes `shared` has loaded, and load into it
    pub(crate) fn share_indexes(&mut self, shared: &Indexes) {
        self.indexes = shared.clone();
    }

    /// The commits of the cpanfile's git sources: `shared`'s, and what a clone finds goes there
    pub(crate) fn share_git_revs(&mut self, shared: &GitRevs) {
        self.git_revs = shared.clone();
    }

    /// The commit a git source is built from, when it's known
    pub(crate) fn git_rev(&self, url: &str, git_ref: Option<&str>) -> Option<String> {
        self.git_revs.lock().unwrap().get(&git_key(url, git_ref)).cloned()
    }

    /// A clone found the commit a git source's ref names
    pub(crate) fn learn_git_rev(&self, url: &str, git_ref: Option<&str>, rev: &str) {
        self.git_revs.lock().unwrap().entry(git_key(url, git_ref)).or_insert_with(|| rev.to_string());
    }

    /// build.log: where an index that didn't load is noted
    pub(crate) fn set_logger(&self, log: Arc<Logger>) {
        let _ = self.logger.set(log);
    }

    /// An in-memory index of pins searched first, as `--mirror-index` would be (a
    /// snapshot's); `name` is what the log calls it. Before the first lookup.
    pub(crate) fn set_local_index(&self, name: &str, index: PackagesIndex) {
        *self.pins_name.lock().unwrap() = Some(name.to_string());
        let _ = self.pins_index.set(Some(index));
    }

    /// The index a `snapshot` resolver (`Lookup::Pins` where it's listed) reads, without the
    /// pins-first lookup `set_local_index` adds; `mirror`: where its dists are fetched from
    /// (`snapshot,MIRROR`), else the run's mirrors
    pub(crate) fn set_pins_index(&self, index: PackagesIndex, mirror: Option<String>) {
        let _ = self.pins_index.set(Some(index));
        *self.pins_mirror.lock().unwrap() = mirror.map(|m| m.trim_end_matches('/').to_string());
    }

    /// Pass over releases that need a newer perl than `v` (the cpanfile's `requires 'perl'`,
    /// or with `running`, the perl in use) for the newest older release that fits
    pub(crate) fn set_perl_ceiling(&self, v: Version, running: bool) {
        let _ = self.ceiling.set((v, running));
    }

    /// Count core by `list` (see `core`). The first list set stays: `--target-perl`'s
    /// before a project's floor.
    pub(crate) fn set_core(&self, list: crate::perl::CoreList) {
        let _ = self.core.set(list);
    }

    /// The list core is counted by, where one was set
    pub(crate) fn core(&self) -> Option<&crate::perl::CoreList> {
        self.core.get()
    }

    /// The list core is counted by: the one set, else `own`, this perl's (a self-contained
    /// lib's)
    pub(crate) fn core_or(&self, own: impl FnOnce() -> crate::perl::CoreList) -> &crate::perl::CoreList {
        self.core.get_or_init(own)
    }

    pub(crate) fn ceiling(&self) -> Option<&Version> {
        self.ceiling.get().map(|(v, _)| v)
    }

    /// The walk's pick for each module: a task uses that build as it is, while it fits
    /// what's wanted of the module (`Source::Picked`)
    pub(crate) fn seed(&self, picks: HashMap<String, (PathBuf, String)>) {
        *self.picks.lock().unwrap() = picks;
    }

    /// The snapshot's release for each module the walk found pinned and not built: what a
    /// task builds for it (`Source::Snapshot`)
    pub(crate) fn pin_releases(&self, pins: impl IntoIterator<Item = (String, Found)>) {
        self.snapshot_pins.lock().unwrap().extend(pins);
    }

    pub(crate) fn perl_refused(&self) -> BTreeMap<String, (String, String)> {
        self.perl_refused.lock().unwrap().clone()
    }

    fn http(&self) -> &Http {
        self.http.get_or_init(|| Http::with_retries(self.settings.retries()))
    }

    fn note(&self, msg: &str) {
        if let Some(l) = self.logger.get() {
            l.chat(msg);
        }
    }

    // ---- the list -------------------------------------------------------------------

    /// The sources, in the order they're asked: the picks and pins, the artifact repository,
    /// then where releases are looked up: `--resolver`'s, then (unless cpm's
    /// `--no-default-resolvers`) cpanm's: the pins' index, a preferred project mirror,
    /// MetaDB/MetaCPAN, then each mirror's 02packages
    pub(crate) fn sources(&self) -> &[Source] {
        self.sources.get_or_init(|| {
            // the main CLI: a snapshot's pin, the cpanfile's source and an index pin before a
            // developer release
            let mut v = match self.plan {
                Some(_) => vec![Source::Picked, Source::Snapshot, Source::CpanfilePin, Source::Deferred, Source::Target, Source::Dev, Source::Artifacts],
                None => vec![Source::Picked, Source::Dev, Source::Snapshot, Source::CpanfilePin, Source::Deferred, Source::Artifacts, Source::Target],
            };
            v.extend(self.lookups().into_iter().map(Source::Index));
            v
        })
    }

    fn lookups(&self) -> Vec<Lookup> {
        let mut v = vec![];
        if let Some(name) = self.pins_name.lock().unwrap().clone() {
            v.push(Lookup::Pins { name, strict: !self.cascade });
        }
        // the main CLI: its indexes in order, each owning what it lists, then the
        // default: public CPAN's lookups, or the index that replaces it
        if let Some(plan) = &self.plan {
            v.extend(plan.searched().map(|i| Lookup::Owner(i.url.clone())));
            if plan.replaces_cpan() {
                v.push(Lookup::Owner(plan.default_url().to_string()));
                return v;
            }
            if self.services.allows(Service::MetaDB) {
                if self.dev_release || self.metacpan {
                    v.extend([Lookup::MetaCPAN, Lookup::MetaDB]);
                } else {
                    v.extend([Lookup::MetaDB, Lookup::MetaCPAN]);
                }
            }
            v.push(Lookup::Index(plan.default_url().to_string()));
            return v;
        }
        if !self.resolvers.is_empty() {
            v.extend(self.resolvers.iter().cloned());
            // Fixed pins some modules; everything else is looked up as usual
            if self.default_resolvers.is_none() && !self.resolvers.iter().all(|r| matches!(r, Lookup::Fixed(_))) {
                return v;
            }
        }
        if self.default_resolvers == Some(false) {
            return v;
        }
        if self.mirror_first
            && let Some(m) = self.mirrors.first()
        {
            v.push(Lookup::Preferred(m.clone()));
        }
        // mirror-only: the mirrors' indexes, not cpanmetadb or MetaCPAN (crate::sources)
        if self.services.allows(Service::MetaDB) {
            if self.dev_release || self.metacpan {
                v.extend([Lookup::MetaCPAN, Lookup::MetaDB]);
            } else {
                v.extend([Lookup::MetaDB, Lookup::MetaCPAN]);
            }
        }
        v.extend(self.mirrors.iter().map(|m| Lookup::Index(m.clone())));
        v
    }

    // ---- a build, for the walk ------------------------------------------------------

    /// The build that serves `q` in the walk `r`: the first source that applies decides,
    /// with a build or with none. None: it's missing, and a task asks for a release.
    pub(crate) fn build<'a>(&self, r: &Resolver<'a>, q: &Query<'_, 'a>) -> Option<&'a Artifact> {
        for src in self.sources() {
            match src {
                Source::Dev | Source::Target => {}
                // only releases from here on
                Source::Index(_) => break,
                src => {
                    if let Some(found) = self.build_from(src, r, q) {
                        return found;
                    }
                }
            }
        }
        None
    }

    /// Ask one source for a build of `q.module`: None when it doesn't apply (the next one is
    /// asked), Some(None) when it applies and has none (the module is missing)
    fn build_from<'a>(&self, src: &Source, r: &Resolver<'a>, q: &Query<'_, 'a>) -> Option<Option<&'a Artifact>> {
        let (module, want, root) = (q.module, q.want, q.root);
        let ok = |a: &Artifact| r.usable(a, q.pin);
        let repo = r.repo;
        match src {
            Source::Picked => {
                let picked = r.picked?;
                // --frozen: only the snapshot's dist, when the engine built from a source
                // that isn't a release (a directory that moved on to another version)
                let pinned = |a: &Artifact| !r.frozen || q.dist.is_none_or(|d| d.name == a.distname());
                repo.find_match(module, |a| picked.contains(&a.path) && ok(a) && pinned(a) && accepts_all(root, a.provides())).map(Some)
            }
            Source::Snapshot => {
                let d = q.dist?;
                // the snapshot's own release: another author's dist of the same name and
                // version is another archive
                let ok = |a: &Artifact| ok(a) && (d.pathname.is_empty() || same_pause_path(a.pathname(), &d.pathname));
                let found = repo.find_dist_where(module, &d.name, ok).or_else(|| repo.find_dist(&d.name).filter(|a| ok(a)));
                // not built: its release is this source's answer to the task that builds it
                if found.is_none() && !d.pathname.is_empty() && q.pin.is_none() {
                    let version = d.provides.get(module).cloned().flatten().filter(|v| !v.is_empty()).unwrap_or_else(|| "undef".into());
                    r.unbuilt_pins.borrow_mut().insert(module.to_string(), Found { package: module.to_string(), version: Some(version), distfile: d.pathname.clone(), download_uri: None });
                }
                Some(found)
            }
            Source::CpanfilePin => {
                q.pin?;
                Some(repo.find_match(module, ok))
            }
            // a cooldown: the engine picks each version the snapshot doesn't pin, by date;
            // what's in the artifact repository may be too new. Not for a module the cooldown
            // exempts: its fresh build is the answer (refused, `bead update --cooldown-exempt
            // Foo Foo` would end in "didn't install")
            Source::Deferred => {
                if r.deferred.contains(module) {
                    return Some(None);
                }
                // an exemption may name the dist: the snapshot's, else a build's in the
                // artifact repository, says which it is
                let dist = || q.dist.map(|d| d.pathname.as_str()).filter(|p| !p.is_empty()).or_else(|| repo.find_match(module, ok).map(Artifact::pathname)).map(crate::cooldown::dist_name);
                (self.cooldown_policy().applies(module, None) && self.cooldown_policy().applies(module, dist().as_deref())).then_some(None)
            }
            Source::Artifacts => {
                // CPAN's latest, unless a requirement rules its release out: on the module, or
                // on another package of the dist (URI != 5.40 rules out URI::Escape's 5.40 too,
                // and the newest build that fits is URI-5.39 for both)
                // the main CLI: an index that would own it can't be read: missing, and the
                // task's lookup says why. Pinned to an index without it, or owned by
                // one other than public CPAN whose release doesn't fit: missing too, so no
                // build from elsewhere (another project's CPAN release) stands in for it
                // A build of an owned or pinned module must be of the release its index lists,
                // by its PAUSE path (CORP/Foo-1.2, not OTHER/Foo-1.2, nor a cached Foo-1.4 that
                // index doesn't have), in any walk. A release the snapshot locks is the
                // Snapshot source's, before this one
                let mut owner_path = None;
                // the latest: whichever index has it; else only a pin or an index ahead of
                // public CPAN could own it, and public CPAN's isn't asked for that
                let owner = if r.latest { self.plan.is_some().then(|| self.latest_checked(module)) } else { self.private_owner(module) };
                if let Some(owner) = owner {
                    match owner {
                        Err(_) => return Some(None),
                        Ok(None) if self.pin(module).is_some() => return Some(None),
                        Ok(Some(o)) if r.latest && (o.pinned || !o.public) && !o.found.version.as_deref().filter(|v| *v != "undef").is_none_or(|v| root.accepts_module(module, v)) => return Some(None),
                        Ok(Some(o)) if o.pinned || !o.public => owner_path = Some(o.found.distfile),
                        _ => {}
                    }
                }
                let from_owner = |a: &Artifact| owner_path.as_deref().is_none_or(|p| same_pause_path(a.pathname(), p));
                let owner = match r.latest.then(|| self.owner_index(module)).transpose() {
                    Ok(i) => i.flatten(),
                    Err(_) => return Some(None),
                };
                let latest = owner.and_then(|i| {
                    let f = i.lookup(module)?;
                    let fits = |m: &str| i.lookup(m).filter(|g| g.distfile == f.distfile).and_then(|g| g.version).filter(|v| v != "undef").is_none_or(|v| root.accepts_module(m, &v));
                    f.version.clone().filter(|v| v != "undef" && root.accepts_module(module, v) && root.map.keys().all(|m| m == module || fits(m)))
                });
                let floor = latest.as_deref().and_then(Version::parse);
                let pick = |floor: Option<&Version>, fits: &dyn Fn(&Artifact) -> bool| {
                    repo.find_match(module, |a| ok(a) && from_owner(a) && accepts_all(root, a.provides()) && floor.is_none_or(|f| &a.version_for(module) == f) && fits(a))
                };
                // not a release that needs a newer perl than the cpanfile's: a task
                // would pass it over
                let ceiling = self.ceiling().filter(|_| !want.trim_start().starts_with("=="));
                Some(match ceiling {
                    None => pick(floor.as_ref(), &|_| true),
                    Some(c) => {
                        let fits = |a: &Artifact| artifact_perl_too_new(a, c).is_none();
                        pick(floor.as_ref(), &fits).or_else(|| {
                            // the latest needs a newer perl: the newest release that fits
                            let newest = pick(floor.as_ref(), &|_| true)?;
                            // an index other than CPAN owns it: no public release stands in
                            if self.privately_owned(module) {
                                return None;
                            }
                            let dist = crate::cooldown::dist_name(newest.pathname());
                            let older = crate::cooldown::older_release_for_perl(self.cooldown_for(module, Some(&dist)), self.http(), &crate::cache_dir(), module, Some(want), latest.as_deref()?, c)?;
                            pick(Some(&Version::parse(older.version.as_deref()?)?), &fits)
                        })
                    }
                })
            }
            Source::Dev | Source::Target | Source::Index(_) => None,
        }
    }

    // ---- a release, for a task ------------------------------------------------------

    /// The release to build for `q` (or the walk's build of it), from the first source that
    /// has one; what's said along the way goes to `job`. Callable from any thread.
    pub(crate) fn release(&self, job: &mut Job, q: &Ask) -> Result<Pick, Miss> {
        let (module, version) = (q.module, q.version);
        let mut tally = Tally::default();
        // a top-level target (carmel install and cpm pass module names) takes the cpanfile's
        // options for it, as a dependency does
        let origin = q.origin.or_else(|| {
            let o = self.cpanfile.get()?.options_for(module)?;
            Some(Origin { dist: o.dist.as_deref(), mirror: o.mirror.as_deref(), url: o.url.as_deref(), git: o.git.as_deref(), git_ref: o.git_ref.as_deref() })
        });
        let dist = |d: Option<Dist>, tally: Tally| d.map(|d| Pick::Dist(Box::new(d))).ok_or_else(|| tally.miss());
        for src in self.sources() {
            match src {
                Source::Picked => {
                    if let Some(d) = self.picked(module, version) {
                        return dist(Some(d), tally);
                    }
                }
                Source::Dev => {
                    let asked = !self.dev_release
                        && self.services.allows(Service::MetaCPAN)
                        && (self.dev_modules.iter().any(|m| m == module) || self.cpanfile.get().and_then(|cf| cf.options_for(module)).is_some_and(|o| o.dev));
                    // the main CLI: none with a strict snapshot (--frozen: the snapshot
                    // has the last word), not over the snapshot's release (the pins' lookup,
                    // which comes later, has it), and only for a module public CPAN would answer
                    // for, not one pinned to an index or owned by another
                    let strict = self.pins_name.lock().unwrap().is_some() && !self.cascade;
                    if asked
                        && !(strict && self.strict_pins_no_dev)
                        && (self.plan.is_none()
                            || (!strict
                                && !self.snapshot_has(module, version)
                                && self.pin(module).is_none()
                                && self.private_owner(module).is_none_or(|o| o.is_ok_and(|o| o.is_none_or(|o| o.public)))))
                        && let Some(d) = self.search_metacpan(job, &mut tally, module, version, true)
                    {
                        return dist(Some(d), tally);
                    }
                }
                // the release the walk found pinned and unbuilt: the snapshot's dist, as the
                // lookup in its pins finds it. Not once a requirement rules it out
                // (Test::Fatal 0.016 needs Try::Tiny 0.07, the snapshot pins 0.06): the pin
                // is dropped and the module looked up as any other, as Carmel's cascading
                // search does
                Source::Snapshot => {
                    if origin.is_some_and(|o| o.elsewhere()) {
                        continue;
                    }
                    if let Some(found) = self.snapshot_pins.lock().unwrap().get(module).cloned().filter(|f| satisfy_version(f.version.as_deref().unwrap_or(""), version.unwrap_or("0"))) {
                        job.emit(&Event::Resolving { module, via: Via::Pins("cpanfile.snapshot") });
                        // from the module's own `mirror`, if the cpanfile gives it one (the
                        // main CLI's pins: `cpan_module_from`)
                        let mut d = self.cpan_module_from(&found, origin.and_then(|o| o.mirror).filter(|_| self.plan.is_none() && self.services.mode != crate::sources::Mode::Offline).map(|m| m.trim_end_matches('/')));
                        d.pinned = true;
                        return dist(Some(d), tally);
                    }
                }
                Source::CpanfilePin => {
                    let Some(o) = origin else { continue };
                    if let Some(git) = o.git {
                        return Ok(Pick::Git { url: git.to_string(), rev: o.git_ref.map(str::to_string), commit: self.git_rev(git, o.git_ref) });
                    }
                    if let Some(url) = o.url {
                        let d = if let Some(i) = url.find("authors/id/") {
                            cpan_dist(job, &format!("{module}'s url"), url_path(&url[i + "authors/id/".len()..]), Some(url.to_string()), &self.mirrors)
                        } else if let Some(d) = crate::http::file_url_path(url).and_then(Result::ok).filter(|p| p.is_dir()).and_then(|p| local_source(&p)) {
                            // a directory; an archive file is fetched by its url, as written
                            Some(d)
                        } else {
                            let mut d = Dist::empty(crate::dist::Source::Cpan);
                            d.uris = vec![url.to_string()];
                            Some(d)
                        };
                        return dist(
                            d.map(|mut d| {
                                d.asked = Some(crate::engine::local_url(url));
                                d
                            }),
                            tally,
                        );
                    }
                    if let Some(path) = o.dist {
                        // the main CLI's index pin ([sources]): the archive from that index alone
                        let pin = self.pin(module).map(|i| i.url.clone());
                        // --cached: vendor/cache alone, whatever the cpanfile's mirror
                        let mirrors = match (o.mirror.filter(|_| self.services.mode != crate::sources::Mode::Offline), &pin) {
                            (Some(m), _) => vec![m.trim_end_matches('/').to_string()],
                            (None, Some(u)) => vec![u.clone()],
                            (None, None) => self.mirrors.clone(),
                        };
                        let d = cpan_dist(job, &format!("{module}'s dist"), path, None, &mirrors).map(|mut d| {
                            d.exclusive = pin.is_some();
                            d
                        });
                        return dist(d, tally);
                    }
                    // `mirror` alone: that mirror's index first, then the usual lookups
                    // (cpanminus #607); for the main CLI, a pin (below)
                    if let Some(m) = o.mirror.filter(|_| self.services.mode != crate::sources::Mode::Offline && self.plan.is_none())
                        && let Searched::Found(d, public) = self.search(job, &mut tally, &Lookup::Preferred(m.trim_end_matches('/').to_string()), module, version)
                    {
                        return dist(self.cooldown(job, module, version, *d, public), tally);
                    }
                }
                // the main CLI: a module pinned to an index (the cpanfile's `mirror =>`,
                // bead.toml's [sources]) comes from that index alone
                Source::Deferred if !origin.is_some_and(|o| o.elsewhere()) && let Some(pin) = self.pin(module) => {
                    // the snapshot's release first (--frozen's lookup in its pins): the index
                    // only says where its archive comes from, not which release it is
                    let pins = self.pins_name.lock().unwrap().clone();
                    if let Some(name) = pins {
                        match self.search(job, &mut tally, &Lookup::Pins { name, strict: !self.cascade }, module, version) {
                            Searched::Found(d, public) => return dist(self.cooldown(job, module, version, *d, public), tally),
                            Searched::Stop => return Err(tally.miss()),
                            Searched::Next => {}
                        }
                    }
                    let url = pin.url.clone();
                    return match self.search(job, &mut tally, &Lookup::Owner(url), module, version) {
                        Searched::Found(d, public) => dist(self.cooldown(job, module, version, *d, public), tally),
                        Searched::Stop => Err(tally.miss()),
                        Searched::Next => {
                            job.fail(&format!("{module} isn't on the index {}, which {} pins it to: no other index is asked", pin.shown(), pin_source(&pin.from)), true);
                            Err(tally.miss())
                        }
                    };
                }
                Source::Deferred | Source::Artifacts => {}
                Source::Target => match self.target(job, module) {
                    Some(Ok(pick)) => return Ok(pick),
                    Some(Err(())) => return Err(tally.miss()),
                    None => {}
                },
                Source::Index(lookup) => {
                    if matches!(lookup, Lookup::Pins { .. } | Lookup::IndexFile(..)) {
                        tally.answered = true;
                    }
                    match self.search(job, &mut tally, lookup, module, version) {
                        Searched::Found(d, public) => return dist(self.cooldown(job, module, version, *d, public), tally),
                        Searched::Stop => return Err(tally.miss()),
                        Searched::Next => {}
                    }
                }
            }
        }
        Err(tally.miss())
    }

    /// Whether the snapshot's pins (`set_local_index`) have a release of `module` that fits
    fn snapshot_has(&self, module: &str, version: Option<&str>) -> bool {
        self.pins_name.lock().unwrap().is_some()
            && self.pins_index.get().and_then(Option::as_ref).and_then(|i| i.lookup(module)).is_some_and(|f| satisfy_version(f.version.as_deref().unwrap_or(""), version.unwrap_or("0")))
    }

    /// `Source::Picked` for a task: the walk's pick for `module`, when it has one that fits
    /// `version`: its build in the artifact repository, as a dist with nothing to look up,
    /// fetch or build
    fn picked(&self, module: &str, version: Option<&str>) -> Option<Dist> {
        if self.rebuild || !self.global {
            return None;
        }
        let (dir, v) = self.picks.lock().unwrap().get(module).cloned()?;
        if !satisfy_version(&v, version.unwrap_or("0")) || !dir.join("blib/meta/install.json").is_file() {
            return None;
        }
        let a = Artifact::load(&dir).ok()?;
        // downloaded as any release is, should the lock turn the build down (a pin: its
        // index alone)
        let mut d = match a.pathname() {
            "" => Dist::empty(crate::dist::Source::Cpan),
            p => {
                crate::dist::check_pause_path(p).ok()?;
                match self.dist_mirror(p) {
                    // a cpanfile `dist` with its own `mirror`: that archive's mirror, as the
                    // dist was fetched from (it's no index, so no pin says so)
                    Some(m) => Dist::cpan(p, None, &[m]).ok()?,
                    None => self.cpan_module_from(&Found { package: module.to_string(), version: Some(v.clone()), distfile: p.to_string(), download_uri: None }, None),
                }
            }
        };
        if d.distvname.is_empty() {
            d.distvname = a.distname();
            (d.dist, d.version) = crate::dist::distname_info(&d.distvname);
        }
        d.module_version = Some(v);
        d.pinned = true;
        d.prebuilt = Some(dir);
        Some(d)
    }

    /// `Source::Target`: what's asked for names where it is. None: it's a module's name.
    /// Err: it names a release that can't be one (said to `job`).
    fn target(&self, job: &mut Job, module: &str) -> Option<Result<Pick, ()>> {
        let dist = |d: Option<Dist>| Some(d.map(|d| Pick::Dist(Box::new(d))).ok_or(()));
        // git
        if let Some((url, rev)) = git_target(module) {
            return Some(Ok(Pick::Git { url: url.to_string(), rev: rev.map(str::to_string), commit: None }));
        }
        // URL
        if module.starts_with("http://") || module.starts_with("https://") || module.starts_with("ftp://") || module.starts_with("file:") {
            if let Some(i) = module.find("authors/id/") {
                return dist(cpan_dist(job, module, url_path(&module[i + "authors/id/".len()..]), Some(module.to_string()), &self.mirrors));
            }
            let mut d = Dist::empty(crate::dist::Source::Cpan);
            d.uris = vec![module.to_string()];
            return dist(Some(d));
        }
        // a directory or a file named as a path (`./Foo`, `/x/Foo`, `sub/Foo-1.0.tar.gz`),
        // or a bare archive name (`Foo-1.0.tar.gz`). A bare word is a module even when a
        // file or a directory has its name: `strict` with a ./strict file, or `Digest` with
        // a `digest` command on a case-insensitive disk, is the module (cpanminus #641,
        // cpm #217, #252)
        let p = Path::new(module);
        if (module.starts_with('.') || module.contains('/') || (crate::cpanfile_edit::is_archive(module) && p.is_file()))
            && let Some(d) = local_source(p)
        {
            return dist(Some(d));
        }
        if let Some(rest) = module.strip_prefix("cpan:///distfile/") {
            return dist(cpan_dist(job, module, rest, None, &self.mirrors));
        }
        // PAUSEID/foo or P/PA/PAUSEID/foo
        if let Some(path) = pause_path(module) {
            return dist(cpan_dist(job, module, &path, None, &self.mirrors));
        }
        None
    }

    /// What `module` resolves to from an index that's loaded, as `release` would find it,
    /// with no request and nothing said; None when the lookup would go elsewhere (MetaCPAN,
    /// cpanmetadb's history, git, ...). For fetching ahead of the tasks.
    pub(crate) fn peek(&self, module: &str, version: &str) -> Option<Dist> {
        let fits = |f: &Found| satisfy_version(f.version.as_deref().unwrap_or(""), version);
        // a pinned module: its index alone, once the snapshot's pins don't have it
        let pinned = self.pin(module).map(|i| i.url.clone());
        for src in self.sources() {
            if let (Some(url), Source::Index(l)) = (&pinned, src)
                && !matches!(l, Lookup::Pins { .. })
            {
                // a broken line: the task's lookup says so; nothing is fetched ahead
                let f = self.index(url).ok()?.lookup_checked(module).ok()??;
                return fits(&f).then(|| self.cpan_module_from(&f, Some(url)));
            }
            let Source::Index(lookup) = src else { continue };
            match lookup {
                Lookup::Pins { strict, .. } => match self.pins_index.get()?.as_ref()?.lookup(module) {
                    Some(f) => {
                        let mut d = self.cpan_module_from(&f, None);
                        d.pinned = true;
                        return fits(&f).then_some(d);
                    }
                    None if *strict => return None,
                    None => {}
                },
                // the packages index cpanmetadb's answer comes from (search_cpanmetadb)
                Lookup::MetaDB if !self.dev_release => {
                    let mirror = self.cpan_index.as_deref()?;
                    let f = self.index(mirror).ok()?.lookup(module)?;
                    return fits(&f).then(|| self.cpan_module_from_service(&f, self.public_from()));
                }
                // the first index that lists it decides
                Lookup::Owner(url) => {
                    let Some(f) = self.index(url).ok()?.lookup_checked(module).ok()? else { continue };
                    return fits(&f).then(|| self.cpan_module_from(&f, Some(url)));
                }
                Lookup::Index(mirror) => {
                    let f = self.index(mirror).ok()?.lookup(module)?;
                    return fits(&f).then(|| self.cpan_module_from(&f, Some(mirror)));
                }
                _ => return None,
            }
        }
        None
    }

    /// Ask one index or service for `module`, and whether what it found is on public CPAN
    /// (MetaDB, MetaCPAN, a public mirror's index), not a DarkPAN
    fn search(&self, job: &mut Job, tally: &mut Tally, lookup: &Lookup, module: &str, version: Option<&str>) -> Searched {
        let vs = version.unwrap_or("");
        let found = |d: Dist, public: bool| Searched::Found(Box::new(d), public);
        match lookup {
            Lookup::Pins { name, strict } => {
                job.emit(&Event::Resolving { module, via: Via::Pins(&redact_uri(name)) });
                job.chat(&redact_uri(&format!("Searching {module} on mirror index {name} ...\n")));
                let index = self.pins_index.get_or_init(|| PackagesIndex::load_file(Path::new(name)).ok());
                let f = index.as_ref().and_then(|i| i.lookup(module));
                let mirror = self.pins_mirror.lock().unwrap().clone();
                let fits = self.fitting(job, f.clone(), version, None);
                // from the mirror `snapshot,MIRROR` names, when it names one
                let fits = match (&mirror, &f) {
                    (Some(m), Some(f)) => fits.map(|_| self.cpan_module_from(f, Some(m))),
                    _ => fits,
                };
                if let Some(mut d) = fits {
                    d.pinned = true;
                    return found(d, false);
                }
                if *strict {
                    job.fail(&redact_uri(&format!("Finding {module} ({vs}) on mirror index {name} failed.")), false);
                    return Searched::Stop;
                }
            }
            Lookup::Preferred(mirror) => {
                job.emit(&Event::Resolving { module, via: Via::Mirror(&redact_uri(mirror)) });
                job.chat(&redact_uri(&format!("Searching {module} on mirror {mirror} ...\n")));
                if let Some(f) = self.index_asked(tally, mirror).and_then(|i| i.lookup(module))
                    && satisfy_version(f.version.as_deref().unwrap_or(""), version.unwrap_or("0"))
                {
                    return found(self.cpan_module_from(&f, Some(mirror)), crate::indexes::public_cpan(mirror));
                }
            }
            Lookup::Owner(url) => {
                if tally.public_owner {
                    return Searched::Next;
                }
                let name = self.plan.as_ref().map_or_else(|| crate::log::redact_uri(url), |p| p.shown(url));
                job.emit(&Event::Resolving { module, via: Via::Mirror(&crate::log::redact_uri(url)) });
                job.chat(&format!("Searching {module} on the index {name} ...\n"));
                let index = match self.index(url) {
                    Ok(i) => i,
                    Err(e) => {
                        tally.failed(&e);
                        tally.broken.push(format!("the index {name} can't be read: {}", crate::log::redact_uri(e.trim())));
                        job.fail(&format!("Can't read the index {name}, so {module} can't be looked up: {}", crate::log::redact_uri(e.trim())), true);
                        return Searched::Stop;
                    }
                };
                tally.answered = true;
                // a broken line for it: it's listed, so no later index answers
                let listed = match index.lookup_checked(module) {
                    Ok(f) => f,
                    Err(e) => {
                        tally.broken.push(e.clone());
                        job.fail(&format!("Can't look {module} up on the index {name}: {e}"), true);
                        return Searched::Stop;
                    }
                };
                if let Some(f) = listed {
                    let v = f.version.clone().unwrap_or_default();
                    if satisfy_version(&v, version.unwrap_or("0")) {
                        return found(self.cpan_module_from(&f, Some(url)), crate::indexes::public_cpan(url));
                    }
                    // public CPAN owns it, and public CPAN is the default: its older releases
                    // are CPAN's too, from cpanmetadb and MetaCPAN after the list
                    if crate::indexes::public_cpan(url) && self.plan.as_ref().is_some_and(|p| !p.replaces_cpan() && p.pin(module).is_none()) {
                        tally.public_owner = true;
                        return Searched::Next;
                    }
                    job.fail(&format!("{module} {v} on the index {name} doesn't satisfy {vs}: that index lists {module}, so no later index or CPAN is asked for it"), true);
                    return Searched::Stop;
                }
            }
            Lookup::MetaDB => {
                if let Some(d) = self.search_cpanmetadb(job, tally, module, version) {
                    return found(d, true);
                }
            }
            Lookup::MetaDBAt { uri, mirror } => {
                if let Some(d) = self.search_cpanmetadb_at(job, tally, uri, mirror, module, version) {
                    return found(d, crate::indexes::public_cpan(mirror));
                }
            }
            Lookup::MetaCPAN => {
                if let Some(d) = self.search_metacpan(job, tally, module, version, self.dev_release) {
                    return found(d, true);
                }
            }
            Lookup::Index(mirror) => {
                job.emit(&Event::Resolving { module, via: Via::Mirror(&redact_uri(mirror)) });
                job.chat(&redact_uri(&format!("Searching {module} on mirror {mirror} ...\n")));
                let f = self.index_asked(tally, mirror).and_then(|i| i.lookup(module));
                if let Some(f) = &f
                    && self.fitting(job, Some(f.clone()), version, None).is_some()
                {
                    return found(self.cpan_module_from(f, Some(mirror)), crate::indexes::public_cpan(mirror));
                }
                job.fail(&redact_uri(&format!("Finding {module} ({vs}) on mirror {mirror} failed.")), false);
            }
            Lookup::Fixed(pins) => {
                if let Some((_, v)) = pins.iter().find(|(m, _)| m == module)
                    && let Some(d) = self.search_metacpan(job, tally, module, Some(&format!("== {v}")), self.dev_release)
                {
                    return found(d, true);
                }
            }
            Lookup::IndexFile(file, mirror) => {
                job.emit(&Event::Resolving { module, via: Via::File(file) });
                job.chat(&format!("Searching {module} in {} ...\n", file.display()));
                let f = self.file_index(file).and_then(|i| i.lookup(module));
                if let Some(f) = &f
                    && self.fitting(job, Some(f.clone()), version, None).is_some()
                {
                    return found(self.cpan_module_from(f, Some(mirror)), crate::indexes::public_cpan(mirror));
                }
                job.fail(&format!("Finding {module} ({vs}) in {} failed.", file.display()), false);
            }
        }
        Searched::Next
    }

    /// An index's answer as a release. In cascade mode, only when it satisfies `want`: one
    /// that doesn't is passed over, for the next source's.
    fn fitting(&self, job: &mut Job, found: Option<Found>, want: Option<&str>, from: Option<&str>) -> Option<Dist> {
        let found = found?;
        if self.cascade {
            let v = found.version.clone().unwrap_or_default();
            if !satisfy_version(&v, want.unwrap_or("0")) {
                job.chat(&format!("Found {} {} which doesn't satisfy {}.\n", found.package, v, want.unwrap_or("")));
                return None;
            }
        }
        // `from`: a lookup service's default (`public_from`)
        Some(if from.is_some() { self.cpan_module_from_service(&found, from) } else { self.cpan_module_from(&found, None) })
    }

    /// Where a lookup service's answer (cpanmetadb, MetaCPAN) is: public CPAN, the main
    /// CLI's default; a front end's, its mirrors
    fn public_from(&self) -> Option<&str> {
        self.plan.as_ref().map(|p| p.default_url())
    }

    /// The index the main CLI pins `module` to, outside `--cached`
    fn pin(&self, module: &str) -> Option<&crate::indexes::Index> {
        self.plan.as_ref().filter(|_| self.services.mode != crate::sources::Mode::Offline)?.pin(module)
    }

    /// A dist found in `mirror`'s index downloads from that mirror first, then from the
    /// configured mirrors. The host a lookup service named for it (BackPAN, MetaCPAN's CDN)
    /// comes last, so a DarkPAN's copy of the release wins (cpanminus #703); under
    /// mirror-only or offline it isn't used.
    pub(crate) fn cpan_module_from(&self, found: &Found, mirror: Option<&str>) -> Dist {
        self.cpan_module_as(found, mirror, false, false)
    }

    /// `cpan_module_from` for a lookup service's answer (cpanmetadb, MetaCPAN: `mirror` is
    /// the default they answer for): the default's archive chain and the host they name, even
    /// when an index in the list has the default's URL
    fn cpan_module_from_service(&self, found: &Found, mirror: Option<&str>) -> Dist {
        self.cpan_module_as(found, mirror, true, false)
    }

    /// A dist that downloads from `mirror` and nowhere else: what cpm's metadb resolver
    /// answers with (one uri, built from its own mirror)
    fn cpan_module_only(&self, found: &Found, mirror: &str) -> Dist {
        self.cpan_module_as(found, Some(mirror), false, true)
    }

    fn cpan_module_as(&self, found: &Found, mirror: Option<&str>, service: bool, only: bool) -> Dist {
        let (mut mirrors, public, exclusive) = match &self.plan {
            _ if only => (mirror.map(str::to_string).into_iter().collect(), false, true),
            // the main CLI: a pinned module's archive from its index alone; one found
            // on a private index from that index; public CPAN's from its archive chain; one
            // whose index isn't known (a snapshot's pin) from the indexes in order
            // pinned: that index alone, even on a public host (no archive chain, no CDN)
            Some(_) if let Some(pin) = self.pin(&found.package) => (vec![pin.url.clone()], false, true),
            // found on an index in the list, public CPAN mirror or not: that index alone
            Some(plan) if !service && let Some(m) = mirror.filter(|m| plan.listed(m)) => (plan.archive_urls(Some(m)), false, true),
            // a lookup service's answer (cpanmetadb, MetaCPAN) is the default's: its chain and
            // the host the service names, even when a listed index has the default's URL
            Some(plan) if service => (plan.default_archive_urls(), !plan.replaces_cpan(), false),
            Some(plan) => (plan.archive_urls(mirror), mirror.is_none_or(crate::indexes::public_cpan), false),
            None => (mirror.map(str::to_string).into_iter().chain(self.mirrors.iter().filter(|x| Some(x.as_str()) != mirror).cloned()).collect::<Vec<_>>(), true, false),
        };
        if let Some(u) = &found.download_uri
            && self.services.mode == crate::sources::Mode::Normal
            && public
        {
            let base = u[..u.find("/authors/id/").unwrap_or(u.len())].to_string();
            if !mirrors.iter().any(|m| m.trim_end_matches('/') == base) {
                mirrors.push(base);
            }
        }
        // a Found's path was checked where it was made (index.rs, cooldown.rs); one that
        // wasn't is a dist with nothing to download
        let mut d = Dist::cpan(&found.distfile, None, &mirrors).unwrap_or_else(|e| {
            if let Some(l) = self.logger.get() {
                l.log(&format!("-> {}: {e}\n", found.package));
            }
            Dist::empty(crate::dist::Source::Cpan)
        });
        d.module = Some(found.package.clone());
        if let Some(v) = &found.version
            && v != "undef"
        {
            d.module_version = Some(v.clone());
        }
        d.exclusive = exclusive;
        d
    }

    fn file_index(&self, file: &Path) -> Option<Arc<PackagesIndex>> {
        let cell = {
            let mut m = self.indexes.lock().unwrap();
            m.entry(format!("file:{}", file.display())).or_insert_with(|| Arc::new(OnceLock::new())).clone()
        };
        cell.get_or_init(|| match PackagesIndex::load_file(file) {
            Ok(i) => Ok(Arc::new(i)),
            Err(e) => {
                self.note(&format!("! {e}\n"));
                Err(e.to_string())
            }
        })
        .clone()
        .ok()
    }

    /// `mirror`'s index, as loaded
    #[cfg(test)]
    pub(crate) fn set_index(&self, mirror: &str, index: PackagesIndex) {
        self.indexes.lock().unwrap().insert(mirror.to_string(), Arc::new(OnceLock::from(Ok(Arc::new(index)))));
    }

    /// `index` for a lookup: the mirror answered it, or couldn't be reached
    fn index_asked(&self, tally: &mut Tally, mirror: &str) -> Option<Arc<PackagesIndex>> {
        match self.index(mirror) {
            Ok(i) => {
                tally.answered = true;
                Some(i)
            }
            Err(e) => {
                tally.failed(&e);
                None
            }
        }
    }

    /// A mirror's 02packages, checked against the mirror as `Settings::index_max_age` says
    /// (`index::mirror_index`) and parsed once, or why it couldn't be
    pub(crate) fn index(&self, mirror: &str) -> Result<Arc<PackagesIndex>, String> {
        let cell = {
            let mut m = self.indexes.lock().unwrap();
            m.entry(mirror.to_string()).or_insert_with(|| Arc::new(OnceLock::new())).clone()
        };
        let r = cell
            .get_or_init(|| {
                let _g = self.gate.acquire();
                let i = index::mirror_index(self.http(), &self.cache_dir, mirror, self.settings.index_max_age(), self.services.mode == crate::sources::Mode::Offline).map_err(|e| crate::log::redact_uri(&e.to_string()))?;
                // the main CLI's: one with no valid line is no index
                if self.plan.is_some() && !i.has_release() {
                    return Err(crate::log::redact_uri(&format!("{mirror}'s 02packages has no packages with a valid PAUSE path")));
                }
                Ok(Arc::new(i))
            })
            .clone();
        // in this run's build.log, whichever Picker sharing the indexes asked first
        if let Err(e) = &r
            && self.logger.get().is_some()
            && self.noted.lock().unwrap().insert(mirror.to_string())
        {
            self.note(&format!("! {e}\n"));
        }
        r
    }

    /// A lookup service's answer: what it found, if anything; a network error is logged and
    /// noted for the lookup's error, not taken for "not there"
    fn asked(&self, tally: &mut Tally, r: anyhow::Result<Option<Found>>) -> Option<Found> {
        match r {
            Ok(f) => {
                tally.answered = true;
                f
            }
            Err(e) => {
                let e = redact_uri(&e.to_string());
                self.note(&format!("! {e}\n"));
                tally.failed(&e);
                None
            }
        }
    }

    fn search_cpanmetadb(&self, job: &mut Job, tally: &mut Tally, module: &str, version: Option<&str>) -> Option<Dist> {
        let vs = version.unwrap_or("");
        let ranged = with_version_range(version);
        // Fast path: a plain lookup is answered from the mirror's cached 02packages
        // index, which is the data cpanmetadb serves, when the mirror is CPAN's own (a
        // DarkPAN's index isn't what cpanmetadb has, and cpanm asks cpanmetadb first). A range
        // the latest release satisfies too: cpanmetadb's history gives the same highest match
        // unless versions went backwards on CPAN; only a range the latest misses
        // (`!= latest`, `< latest`) needs the history.
        if !self.dev_release
            && let Some(mirror) = &self.cpan_index
            && let Ok(idx) = self.index(mirror)
        {
            job.emit(&Event::Resolving { module, via: Via::MetaDB });
            job.chat(&format!("Searching {module} ({vs}) on packages index ...\n"));
            if let Some(found) = idx.lookup(module)
                && (!ranged || satisfy_version(found.version.as_deref().unwrap_or(""), vs))
            {
                return self.fitting(job, Some(found), version, self.public_from());
            }
        }
        job.emit(&Event::Resolving { module, via: Via::MetaDB });
        job.chat(&format!("Searching {module} ({vs}) on cpanmetadb ...\n"));
        let found = {
            let _g = self.gate.acquire();
            let r = index::search_cpanmetadb(self.http(), &self.cpanmetadb, module, if ranged { version } else { None }, self.metadb_newest_first);
            self.asked(tally, r)
        };
        if let Some(d) = self.fitting(job, found, version, self.public_from()) {
            return Some(d);
        }
        job.fail(&format!("Finding {module} on cpanmetadb failed."), false);
        None
    }

    /// cpm's `--resolver metadb[,URI,MIRROR]`: the MetaDB at `uri` is asked, and what it
    /// names is fetched from `mirror` alone, an older release too (cpm builds every uri
    /// from the resolver's mirror). A failure says what cpm's resolver says.
    fn search_cpanmetadb_at(&self, job: &mut Job, tally: &mut Tally, uri: &str, mirror: &str, module: &str, version: Option<&str>) -> Option<Dist> {
        let vs = version.unwrap_or("");
        let ranged = with_version_range(version);
        let base = format!("{}/", uri.trim_end_matches('/'));
        job.emit(&Event::Resolving { module, via: Via::MetaDB });
        // the default MetaDB serves CPAN's 02packages: the shortcut `search_cpanmetadb` takes
        if base == DEFAULT_CPANMETADB
            && !self.dev_release
            && is_cpan_mirror(mirror)
            && let Ok(idx) = self.index(mirror)
        {
            job.chat(&format!("Searching {module} ({vs}) on packages index ...\n"));
            if let Some(found) = idx.lookup(module)
                && (!ranged || satisfy_version(found.version.as_deref().unwrap_or(""), vs))
            {
                return self.fitting(job, Some(found.clone()), version, None).map(|_| self.cpan_module_only(&found, mirror));
            }
        }
        job.chat(&redact_uri(&format!("Searching {module} ({vs}) on cpanmetadb {base} ...\n")));
        let answer = {
            let _g = self.gate.acquire();
            match index::ask_cpanmetadb(self.http(), &base, module, if ranged { version } else { None }, self.metadb_newest_first) {
                Ok(a) => {
                    tally.answered = true;
                    a
                }
                Err(e) => {
                    let e = redact_uri(&e.to_string());
                    self.note(&format!("! {e}\n"));
                    tally.failed(&e);
                    job.fail(&format!("MetaDB, {e}"), false);
                    return None;
                }
            }
        };
        let why = match answer {
            index::MetaDbAnswer::Found(mut f) => {
                f.download_uri = None;
                let v = f.version.clone().unwrap_or_default();
                if satisfy_version(&v, version.unwrap_or("0")) {
                    return Some(self.cpan_module_only(&f, mirror));
                }
                format!("found version {v}, but it does not satisfy {vs}, {base}package/{module}")
            }
            index::MetaDbAnswer::Missing(url) => format!("404 Not Found, {url}"),
            index::MetaDbAnswer::Unsatisfied(versions, url) => format!("found versions {}, but they do not satisfy {vs}, {url}", versions.join(",")),
        };
        job.fail(&redact_uri(&format!("MetaDB, {why}")), false);
        None
    }

    fn search_metacpan(&self, job: &mut Job, tally: &mut Tally, module: &str, version: Option<&str>, dev: bool) -> Option<Dist> {
        let vs = version.unwrap_or("");
        job.emit(&Event::Resolving { module, via: Via::MetaCPAN });
        job.chat(&format!("Searching {module} ({vs}) on metacpan ...\n"));
        let found = {
            let _g = self.gate.acquire();
            let r = index::search_metacpan(self.http(), module, version.filter(|v| !v.is_empty() && *v != "0"), dev);
            self.asked(tally, r)
        };
        if let Some(d) = self.fitting(job, found, version, self.public_from()) {
            return Some(d);
        }
        job.fail(&format!("Finding {module} ({vs}) on metacpan failed."), false);
        None
    }

    // ---- the newest release, for the front end -------------------------------------

    /// A mirror's index, for a question of the front end's (what's latest). When it's the
    /// project's mirror that can't be reached and lookups go on to CPAN, that's said, once:
    /// the install is slower for it (mirror-only's error names the mirror).
    pub(crate) fn mirror_index(&self, mirror: &str) -> Result<Arc<PackagesIndex>, String> {
        static SAID: Mutex<Option<HashSet<String>>> = Mutex::new(None);
        let mirror = mirror.trim_end_matches('/');
        let r = self.index(mirror);
        if let Err(e) = &r
            && self.plan.is_none()
            && self.mirrors.len() > 1
            && self.mirrors.last().is_some_and(|last| last != mirror)
            && !crate::event::errors_only()
            && SAID.lock().unwrap().get_or_insert_default().insert(mirror.to_string())
        {
            // e names the index's url
            crate::event::warn(&format!("! Can't fetch the mirror's index: {e}\n! Looking modules up on CPAN instead; downloads still try the mirror first"));
        }
        r
    }

    /// The main CLI with package indexes: the `mirror` of a cpanfile `dist` that names the
    /// archive at `pathname`, outside `--cached` (the archive lookup's `archive_mirrors`)
    fn dist_mirror(&self, pathname: &str) -> Option<String> {
        if self.plan.is_none() || self.services.mode == crate::sources::Mode::Offline {
            return None;
        }
        let cf = self.cpanfile.get()?;
        cf.options.values().find(|o| o.mirror.is_some() && o.dist.as_deref().is_some_and(|d| super::same_pause_path(d, pathname))).and_then(|o| o.mirror.as_deref()).map(|m| m.trim_end_matches('/').to_string())
    }

    /// The mirror a cpanfile `mirror` option gives the module without a `dist`, `url` or
    /// `git`: its index is asked first (cpanminus #607)
    fn module_mirror(&self, module: &str) -> Option<&str> {
        if self.plan.is_some() {
            return self.pin(module).map(|i| i.url.as_str());
        }
        let o = self.cpanfile.get()?.options_for(module)?;
        if o.dist.is_some() || o.url.is_some() || o.git.is_some() || self.services.mode == crate::sources::Mode::Offline {
            return None;
        }
        o.mirror.as_deref()
    }

    /// The index that says what "latest" is (the Artifacts source's floor, `bead list
    /// --outdated`):
    /// the first mirror's, which is the project's when it has one, else CPAN's
    pub(crate) fn latest_index(&self) -> Option<Arc<PackagesIndex>> {
        self.mirror_index(self.mirrors.first()?).ok()
    }

    /// The latest release with `module`, from the first of the mirrors' indexes (the
    /// `Lookup::Index` sources) that has it, and whether that's public CPAN, whose releases
    /// MetaCPAN dates. Mirror-only lists the project's mirror alone.
    pub(crate) fn latest(&self, module: &str) -> Option<(Found, bool)> {
        self.latest_checked(module).ok().flatten().map(|o| (o.found, o.public))
    }

    /// `bead add`'s check before it edits the cpanfile: whether any source a task's lookup
    /// asks has a release of `module` within `version` (None: any): the indexes (`latest`),
    /// then the lookup services in the list (cpanmetadb, MetaCPAN), which know releases a
    /// stale 02packages lacks and the older ones. Never stricter than the install: a source
    /// that can't be read answers yes (the install says why). A module pinned to an index is
    /// asked of that index alone, as the install asks it.
    pub(crate) fn has_release(&self, module: &str, version: Option<&str>) -> bool {
        match self.latest_checked(module) {
            Ok(Some(_)) | Err(_) => return true,
            Ok(None) if self.pin(module).is_some() => return false,
            Ok(None) => {}
        }
        let ranged = with_version_range(version);
        for src in self.sources() {
            let r = {
                let _g = self.gate.acquire();
                match src {
                    Source::Index(Lookup::MetaDB) => index::search_cpanmetadb(self.http(), &self.cpanmetadb, module, if ranged { version } else { None }, self.metadb_newest_first),
                    Source::Index(Lookup::MetaDBAt { uri, .. }) => index::search_cpanmetadb(self.http(), uri, module, if ranged { version } else { None }, self.metadb_newest_first),
                    Source::Index(Lookup::MetaCPAN) => index::search_metacpan(self.http(), module, version.filter(|v| !v.is_empty() && *v != "0"), self.dev_release),
                    _ => continue,
                }
            };
            match r {
                Ok(Some(_)) | Err(_) => return true,
                Ok(None) => {}
            }
        }
        false
    }

    /// `latest`, with the index it's from; an error when an index that would own the module
    /// (the main CLI's, or the one it's pinned to) can't be read, as no later one may answer
    /// for it. A front end's mirror that can't be read is passed over.
    pub(crate) fn latest_checked(&self, module: &str) -> Result<Option<Owned>, String> {
        if let Some(r) = self.owners.lock().unwrap().get(module) {
            return r.clone();
        }
        let r = self.latest_checked_uncached(module);
        self.owners.lock().unwrap().insert(module.to_string(), r.clone());
        r
    }

    fn latest_checked_uncached(&self, module: &str) -> Result<Option<Owned>, String> {
        let owned = |found: Found, url: &str, pinned: bool| Owned { found, url: url.to_string(), public: crate::indexes::public_cpan(url), pinned };
        let name = |url: &str| self.plan.as_ref().map_or_else(|| crate::log::redact_uri(url), |p| p.shown(url));
        if let Some(pin) = self.pin(module) {
            let i = self.index(&pin.url).map_err(|e| format!("the index {} can't be read: {}", name(&pin.url), crate::log::redact_uri(&e)))?;
            return Ok(i.lookup_checked(module)?.map(|f| owned(f, &pin.url, true)));
        }
        for src in self.sources() {
            match src {
                // the main CLI's public default: one that can't be read is an error, not a
                // module nobody has (no "every dist is the latest")
                Source::Index(Lookup::Index(mirror)) if self.plan.is_some() => {
                    let i = self.mirror_index(mirror).map_err(|e| format!("the index {} can't be read: {}", name(mirror), crate::log::redact_uri(&e)))?;
                    if let Some(f) = i.lookup_checked(module)? {
                        return Ok(Some(owned(f, mirror, false)));
                    }
                }
                Source::Index(Lookup::Index(mirror)) => {
                    if let Some(f) = self.mirror_index(mirror).ok().and_then(|i| i.lookup(module)) {
                        return Ok(Some(owned(f, mirror, false)));
                    }
                }
                Source::Index(Lookup::Owner(url)) => {
                    let i = self.index(url).map_err(|e| format!("the index {} can't be read: {}", name(url), crate::log::redact_uri(&e)))?;
                    if let Some(f) = i.lookup_checked(module)? {
                        return Ok(Some(owned(f, url, false)));
                    }
                }
                _ => {}
            }
        }
        Ok(None)
    }

    /// The main CLI: `latest_checked`, when an index other than the public default could own
    /// `module` (a pin, an index in the list, a default that replaces public CPAN), without
    /// reading the public default's 02packages to find that none does. None: none could.
    fn private_owner(&self, module: &str) -> Option<Result<Option<Owned>, String>> {
        let plan = self.plan.as_ref()?;
        if self.pin(module).is_some() || plan.replaces_cpan() {
            return Some(self.latest_checked(module));
        }
        let name = |url: &str| plan.shown(url);
        for src in self.sources() {
            if let Source::Index(Lookup::Owner(url)) = src {
                let i = match self.index(url) {
                    Ok(i) => i,
                    Err(e) => return Some(Err(format!("the index {} can't be read: {}", name(url), crate::log::redact_uri(&e)))),
                };
                match i.lookup_checked(module) {
                    Ok(Some(f)) => return Some(Ok(Some(Owned { found: f, url: url.clone(), public: crate::indexes::public_cpan(url), pinned: false }))),
                    Ok(None) => {}
                    Err(e) => return Some(Err(e)),
                }
            }
        }
        plan.searched().next().is_some().then_some(Ok(None))
    }

    /// The 02packages of the index that owns `module` (`latest_checked`), for the "latest"
    /// floor: the pinned index's, the first listing it, else the default's. A front end's:
    /// the module's own mirror's when it lists it, else the first mirror's.
    fn owner_index(&self, module: &str) -> Result<Option<Arc<PackagesIndex>>, String> {
        let Some(plan) = &self.plan else {
            return Ok(self.module_mirror(module).and_then(|m| self.index(m.trim_end_matches('/')).ok()).filter(|i| i.lookup(module).is_some()).or_else(|| self.latest_index()));
        };
        let url = match self.latest_checked(module)? {
            Some(o) => o.url,
            // pinned to an index without it: no other index is its "latest"
            None if self.pin(module).is_some() => return Ok(None),
            None => plan.default_url().to_string(),
        };
        Ok(self.index(&url).ok())
    }

    /// Whether the main CLI takes `module` from an index that isn't public CPAN, or from the
    /// one it's pinned to, whatever its host: no release from elsewhere stands in for it (an
    /// older one for the cooldown or the perl ceiling)
    fn privately_owned(&self, module: &str) -> bool {
        self.plan.is_some() && (self.pin(module).is_some() || self.private_owner(module).is_some_and(|o| o.is_ok_and(|o| o.is_some_and(|o| !o.public))))
    }

    /// The newest release with `module` that fits `version`, asked of the index sources with
    /// no requirer and nothing built: the floor `bead update` raises a module to. The
    /// mirrors' latest when it fits, which is what the history would give; else the
    /// lookup services in the list (cpanmetadb, MetaCPAN: none under mirror-only),
    /// which know the older releases. Then the policies a task's lookup goes by: the
    /// cooldown (`cooled`) and the perl ceiling, here by MetaCPAN's word on each release,
    /// as nothing is fetched. What's passed over is said through `say`.
    pub(crate) fn newest(&self, module: &str, version: Option<&str>, say: &mut dyn FnMut(&str)) -> Result<Found, Unfit> {
        let exact = version.is_some_and(|v| v.trim_start().starts_with("=="));
        let fits = |f: &Found, v: &str| Requirement::parse(v).is_ok_and(|r| r.accepts_str(f.version.as_deref().filter(|x| *x != "undef").unwrap_or("0")));
        let latest = self.latest_checked(module).map_err(Unfit::Unreachable)?;
        let (found, public) = match (latest, version) {
            (Some(o), Some(v)) if fits(&o.found, v) => (o.found, o.public),
            // the main CLI: an index other than public CPAN owns it at every version, and has
            // no history to look an older release up in
            (Some(o), Some(_)) if self.plan.is_some() && (o.pinned || !o.public) => return Err(Unfit::NotFound),
            // pinned to an index without it: nothing else is asked
            (None, _) if self.pin(module).is_some() => return Err(Unfit::NotFound),
            (_, Some(v)) => (self.sources().iter().find_map(|src| self.history(src, module, v)).ok_or(Unfit::NotFound)?, true),
            (latest, None) => latest.map(|o| (o.found, o.public)).ok_or(Unfit::NotFound)?,
        };
        let path = crate::dist::expand_pause_path(&found.distfile);
        let dist = crate::cooldown::dist_name(&found.distfile);
        let below = found.version.clone().unwrap_or_default();
        let found = match self.cooled(module, version, &dist, &path, &below, public) {
            Cooled::Keep | Cooled::Undated => found,
            Cooled::Passed(date, older) => {
                let cool = self.cooldown_policy().human();
                match date {
                    // what's used shows in the changes; a newer pin stays (no downgrade)
                    Some(date) => {
                        let tail = if older.is_some() { "" } else { ": no older release fits" };
                        say(&format!("Skipping {module} {below}, released {} ago (cooldown {cool}){tail}", crate::cooldown::age(date)));
                    }
                    None if crate::cooldown::first_mention(module) => {
                        let tail = if older.is_some() { "" } else { ": no older release with a known date fits" };
                        say(&format!("Skipping {module} {below}: {} (cooldown {cool}){tail}", crate::cooldown::unknown_date()));
                    }
                    None => {}
                }
                older.ok_or(Unfit::Cooldown)?
            }
        };
        // the newest release that runs on the perl ceiling (a task passes the newer
        // ones over too, but only within what it's asked for)
        let Some(ceiling) = self.ceiling().filter(|_| !exact) else { return Ok(found) };
        let path = crate::dist::expand_pause_path(&found.distfile);
        if !crate::cooldown::release_perl(self.http(), &self.cache_dir, &path).is_some_and(|p| !p.is_empty() && perl_too_new(&p, ceiling)) {
            return Ok(found);
        }
        let below = found.version.clone().unwrap_or_default();
        // an index other than CPAN owns it, or it's pinned: no public release stands in
        if self.plan.is_some() && (self.pin(module).is_some() || self.privately_owned(module)) {
            return Err(Unfit::Perl);
        }
        crate::trace::mark(|| format!("{} needs a newer perl than {}: looking for an older {module}", found.distfile, ceiling.canonical()));
        crate::cooldown::older_release_for_perl(self.cooldown_for(module, Some(&crate::cooldown::dist_name(&found.distfile))), self.http(), &self.cache_dir, module, version, &below, ceiling).ok_or(Unfit::Perl)
    }

    /// A lookup service's release of `module` within the range `version`, for `newest`;
    /// None from a source that isn't one, or hasn't any (or can't be reached)
    fn history(&self, src: &Source, module: &str, version: &str) -> Option<Found> {
        let _g = self.gate.acquire();
        match src {
            Source::Index(Lookup::MetaDB) => index::search_cpanmetadb(self.http(), &self.cpanmetadb, module, Some(version), self.metadb_newest_first).ok().flatten(),
            Source::Index(Lookup::MetaDBAt { uri, .. }) => index::search_cpanmetadb(self.http(), uri, module, Some(version), self.metadb_newest_first).ok().flatten(),
            Source::Index(Lookup::MetaCPAN) => index::search_metacpan(self.http(), module, Some(version), false).ok().flatten(),
            _ => None,
        }
    }

    // ---- policies: a release passed over for an older one ---------------------------

    /// --cooldown / BEAD_COOLDOWN: a release uploaded less than that ago is skipped
    /// for the newest older one that fits. An exact version (`== 1.0`) is taken as asked. A
    /// release found on public CPAN (`public`) whose date isn't known counts as too new;
    /// a DarkPAN's, which MetaCPAN never dates, is used.
    fn cooldown(&self, job: &mut Job, module: &str, version: Option<&str>, dist: Dist, public: bool) -> Option<Dist> {
        // a snapshot pin is the lock's choice: an empty artifact repository installs it as a
        // full one does
        if dist.pinned {
            return Some(dist);
        }
        let Some(pathname) = dist.pathname.clone() else { return Some(dist) };
        let below = dist.module_version.clone().unwrap_or_else(|| dist.version.clone());
        let (date, older) = match self.cooled(module, version, &dist.dist, &pathname, &below, public) {
            Cooled::Keep => return Some(dist),
            Cooled::Undated => {
                job.chat(&format!("Couldn't find when {pathname} was released (not from public CPAN); using it\n"));
                return Some(dist);
            }
            Cooled::Passed(date, older) => (date, older.map(|f| self.cpan_module_from(&f, None))),
        };
        let cool = self.cooldown_policy().human();
        let newest = if dist.version.is_empty() { dist.distvname.clone() } else { format!("{} {}", dist.dist, dist.version) };
        let range = version.filter(|v| !v.is_empty()).unwrap_or("0");
        match (date, older) {
            (Some(date), Some(older)) => {
                job.diag(&format!("Skipping {newest} for {module}, released {} ago (cooldown {cool}): using {}\n", crate::cooldown::age(date), older.distvname), true);
                Some(older)
            }
            (Some(date), None) => {
                job.fail(&format!("{newest} for {module} was released {} ago, within the cooldown ({cool}), and no older release fits {range}", crate::cooldown::age(date)), true);
                None
            }
            (None, Some(older)) => {
                if crate::cooldown::first_mention(module) {
                    job.detail(&format!("Skipping {} for {module}: {} (cooldown {cool}); using {}\n", dist.distvname, crate::cooldown::unknown_date(), older.distvname));
                }
                Some(older)
            }
            (None, None) => {
                job.fail(&format!("{} for {module}: {}, so the cooldown ({cool}) holds it back, and no older release with a known date fits {range}", dist.distvname, crate::cooldown::unknown_date()), true);
                None
            }
        }
    }

    /// The cooldown's decision on the release at `pathname` (of the dist `dist`) found for
    /// `module`: both callers' (`cooldown` for a task, `newest` for the front end), each
    /// with its own words. `below`: the module's version there, which an older release is
    /// below.
    fn cooled(&self, module: &str, version: Option<&str>, dist: &str, pathname: &str, below: &str, public: bool) -> Cooled {
        if !self.cooldown_policy().applies(module, Some(dist)) || version.is_some_and(|v| v.trim_start().starts_with("==")) {
            return Cooled::Keep;
        }
        let date = crate::cooldown::release_date(self.http(), &self.cache_dir, pathname, public);
        match date {
            Some(date) if !self.cooldown_policy().too_new(date) => Cooled::Keep,
            None if !public => Cooled::Undated,
            // the main CLI: an older release of a private index's module isn't public CPAN's
            // to give
            _ if self.plan.is_some() && (!public || self.pin(module).is_some()) => Cooled::Passed(date, None),
            _ => Cooled::Passed(date, crate::cooldown::older_release(self.cooldown_policy(), self.http(), &self.cache_dir, module, version, below)),
        }
    }

    /// Whether the perl ceiling can pass `dist` over for an older release: a
    /// release found on CPAN for the module, not one the snapshot pins, the cpanfile takes
    /// from a dist, url or git, or a requirement asks for exactly (`== 3.24`)
    pub(crate) fn ceiling_applies(&self, q: &Ask, dist: &Dist) -> bool {
        self.ceiling.get().is_some()
            && dist.source == crate::dist::Source::Cpan
            && !dist.pinned
            && dist.dir.is_none()
            && dist.pathname.is_some()
            && !q.version.is_some_and(|v| v.trim_start().starts_with("=="))
            && !q.origin.is_some_and(|o| o.elsewhere())
            && !self.cpanfile.get().and_then(|cf| cf.options_for(q.module)).is_some_and(|o| o.dist.is_some() || o.url.is_some() || o.git.is_some())
            && !self.privately_owned(q.module)
    }

    /// When `want` (`dist`'s requirement on perl) asks for a newer perl than the
    /// ceiling, the newest older release of `module` that fits `version` and, by MetaCPAN,
    /// the ceiling (and the cooldown, when there is one). Refused, unbuilt, when MetaCPAN says
    /// no release within `version` runs on the ceiling. Fits to go on with `dist`: it fits,
    /// or nothing older is known to fit (offline, say), and the lock's check after the build
    /// says why.
    pub(crate) fn older_for_perl(&self, job: &mut Job, module: &str, version: Option<&str>, dist: &Dist, want: Option<String>) -> PerlPick {
        let Some((ceiling, running)) = self.ceiling.get() else { return PerlPick::Fits };
        let Some(want) = want.filter(|w| perl_too_new(w, ceiling)) else { return PerlPick::Fits };
        // the ceiling's version, in messages: the perl in use as 5.34.1 (not its `$]`,
        // 5.034001); `requires 'perl'` as the cpanfile writes it
        let shown = if *running { crate::perl::dotted(&ceiling.canonical()) } else { ceiling.canonical() };
        let name = if *running { "the perl in use" } else { "the cpanfile's requires 'perl'" };
        let below = dist.module_version.clone().unwrap_or_else(|| dist.version.clone());
        let found = crate::cooldown::older_release_for_perl(self.cooldown_for(module, Some(&dist.dist)), self.http(), &self.cache_dir, module, version, &below, ceiling);
        let Some(found) = found else {
            // every release the range allows needs a newer perl: building one only fails the lock
            if let Some(lowest) = crate::cooldown::lowest_perl_in_range(self.http(), &self.cache_dir, module, version).filter(|p| perl_too_new(p, ceiling)) {
                let range = version.unwrap_or("0").to_string();
                let asked = if range.trim_start().starts_with(|c: char| c.is_ascii_digit() || c == 'v') { format!(">= {}", range.trim()) } else { range.clone() };
                job.fail(&format!("No release of {module} matching {asked} runs on perl {shown}, {name}: the oldest needs perl {lowest}"), true);
                self.perl_refused.lock().unwrap().insert(module.to_string(), (range, lowest));
                return PerlPick::Refused;
            }
            job.chat(&format!("{} needs perl {want}, newer than {name} ({shown}), and no older {module} is known to fit: using it\n", dist.distvname));
            return PerlPick::Fits;
        };
        let older = self.cpan_module_from(&found, None);
        let allows = if *running { format!("the perl in use is {shown}") } else { format!("the cpanfile's requires 'perl' allows {shown}") };
        job.diag(&format!("Skipping {} for {module}: it needs perl {want}, and {allows}; using {}\n", dist.distvname, older.distvname), true);
        job.emit(&Event::Resolved { module, dist: &older.distvname, pathname: older.pathname.as_deref(), uri: None });
        PerlPick::Older(Box::new(older))
    }
}

/// What one index made of a lookup
enum Searched {
    /// a release, and whether it's public CPAN's
    Found(Box<Dist>, bool),
    /// it hasn't it, or not one that fits: the next source is asked
    Next,
    /// it hasn't it, and it's the last word (a strict pins' index)
    Stop,
}

/// What pins a module to an index, as a message says it: the cpanfile's `mirror =>`, or
/// bead.toml's `[sources]` entry (`path:line`)
fn pin_source(from: &str) -> String {
    if from == "cpanfile" { "the cpanfile's `mirror =>`".to_string() } else { format!("[sources] at {from}") }
}

/// `Dist::cpan`, or the job fails with what's wrong with `path` (`what` gave it)
fn cpan_dist(job: &mut Job, what: &str, path: &str, url: Option<String>, mirrors: &[String]) -> Option<Dist> {
    let from_url = url.is_some();
    match Dist::cpan(path, url, mirrors) {
        Ok(mut d) => {
            d.from_url = from_url;
            Some(d)
        }
        Err(e) => {
            job.fail(&format!("{what}: {e}"), true);
            None
        }
    }
}

/// The dist in a directory, or in an archive file; None when `p` is neither
fn local_source(p: &Path) -> Option<Dist> {
    let mut d = Dist::empty(crate::dist::Source::Local);
    let abs = std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    if p.is_dir() {
        // what's in it now, before the build adds its own files
        crate::store::dir_fingerprint(&abs);
        d.dir = Some(abs);
    } else if p.is_file() {
        d.uris = vec![crate::http::file_url(&abs)];
    } else {
        return None;
    }
    Some(d)
}

/// `git://host/x.git`, `https://host/x.git@REF`, `git@host:x.git`, `ssh://...`: the URL and the ref
fn git_target(s: &str) -> Option<(&str, Option<&str>)> {
    let is_url = ["git://", "http://", "https://", "ssh://", "file://"].iter().any(|p| s.starts_with(p));
    if !is_url && !s.starts_with("git@") {
        return None;
    }
    if let Some(i) = s.rfind(".git@") {
        return Some((&s[..i + 4], Some(&s[i + 5..]).filter(|r| !r.is_empty())));
    }
    (s.ends_with(".git") || s.starts_with("git://") || s.starts_with("git@")).then_some((s, None))
}

fn pause_path(s: &str) -> Option<String> {
    // ^(?:[A-Z]/[A-Z]{2}/)?([A-Z]{2}[\-A-Z0-9]*/.*)$
    let rest = {
        let b = s.as_bytes();
        if b.len() > 5 && b[0].is_ascii_uppercase() && b[1] == b'/' && b[2].is_ascii_uppercase() && b[3].is_ascii_uppercase() && b[4] == b'/' {
            &s[5..]
        } else {
            s
        }
    };
    let (id, tail) = rest.split_once('/')?;
    if id.len() >= 2 && id.as_bytes()[0].is_ascii_uppercase() && id.as_bytes()[1].is_ascii_uppercase() && id.chars().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '-') && !tail.is_empty() {
        Some(format!("{id}/{tail}"))
    } else {
        None
    }
}

fn with_version_range(v: Option<&str>) -> bool {
    v.map(|v| v.contains('<') || v.contains("!=") || v.contains("==")).unwrap_or(false)
}


/// A url's path part without its query or fragment: the file it names (a `?token=` is
/// no part of the release's PAUSE path, file name or snapshot entry)
fn url_path(s: &str) -> &str {
    s.split(['?', '#']).next().unwrap_or(s)
}

/// CPAN itself (www.cpan.org, cpan.org, cpan.metacpan.org), whose 02packages is what cpanmetadb serves;
/// any other mirror may be a DarkPAN. The mirrors' shortcut; the main CLI's indexes go by
/// the broader `indexes::public_cpan`
fn is_cpan_mirror(url: &str) -> bool {
    let host = url.split("://").nth(1).unwrap_or(url).split('/').next().unwrap_or("").to_ascii_lowercase();
    matches!(host.as_str(), "www.cpan.org" | "cpan.org" | "cpan.metacpan.org")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// cpm's `_generate_resolver` for metadb: no argument is the default MetaDB and
    /// --mirror, one is the mirror, two are the URI and the mirror
    #[test]
    fn metadb_resolver_arguments() {
        let at = |uri: &str, mirror: &str| Ok(Lookup::MetaDBAt { uri: uri.into(), mirror: mirror.into() });
        let parse = |spec: &str| Lookup::parse(spec, "https://cpan.metacpan.org/");
        assert_eq!(parse("metadb"), at(DEFAULT_CPANMETADB, "https://cpan.metacpan.org"), "--mirror, normalized");
        assert_eq!(parse("MetaDB,"), at(DEFAULT_CPANMETADB, "https://cpan.metacpan.org"), "Perl's split drops trailing empty fields");
        assert_eq!(parse("metadb,0,http://mirror.example"), at(DEFAULT_CPANMETADB, "http://mirror.example"), "a URI of 0 is false to Perl");
        assert_eq!(parse("metadb,http://mirror.example/"), at(DEFAULT_CPANMETADB, "http://mirror.example"));
        assert_eq!(parse("metadb,http://db.example/v1.0,http://mirror.example"), at("http://db.example/v1.0", "http://mirror.example"));
        assert_eq!(parse("metadb,,http://mirror.example"), at(DEFAULT_CPANMETADB, "http://mirror.example"), "an empty URI is the default");
        assert_eq!(parse("metadb,http://db.example/,http://mirror.example,more"), at("http://db.example/", "http://mirror.example"));
        // a mirror that isn't http(s) is a directory, which must exist (as cpm on Unix
        // names it and says it's missing)
        if !cfg!(unix) {
            return;
        }
        let dir = std::env::temp_dir().join(format!("bead-metadb-mirror-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let real = dir.canonicalize().unwrap();
        let url = crate::http::file_url(&real);
        assert_eq!(parse(&format!("metadb,{}", real.display())), at(DEFAULT_CPANMETADB, &url));
        assert_eq!(parse(&format!("metadb,http://db.example/,file://{}/", real.display())), at("http://db.example/", &url));
        assert_eq!(parse("metadb,/no/such/dir"), Err(BadResolver { msg: "/no/such/dir/: No such directory.".into(), status: Some(2) /* ENOENT */ }));
        let file = real.join("file");
        std::fs::write(&file, "").unwrap();
        assert_eq!(parse(&format!("metadb,{}", file.display())), Err(BadResolver { msg: format!("{}/: No such directory.", file.display()), status: Some(20) /* ENOTDIR */ }));
        std::fs::remove_file(&file).unwrap();
        // --mirror as a directory, relative too: the resolver's mirror is its absolute url
        assert_eq!(Lookup::parse("metadb", &real.display().to_string()), at(DEFAULT_CPANMETADB, &url));
        let cwd = crate::http::file_url(&std::env::current_dir().unwrap());
        assert_eq!(Lookup::parse("metadb", "."), at(DEFAULT_CPANMETADB, &cwd));
        assert_eq!(Lookup::parse("metadb", "file://./"), at(DEFAULT_CPANMETADB, &cwd));
        std::fs::remove_dir(&dir).unwrap();
    }

    /// without indexes, only CPAN's own hosts' 02packages stands in for cpanmetadb, the
    /// lookahead's too: BackPAN's (or any other mirror's) isn't asked first
    #[test]
    fn the_mirrors_shortcut_is_cpans_three_hosts() {
        assert!(is_cpan_mirror("https://www.cpan.org/"));
        assert!(is_cpan_mirror("http://cpan.metacpan.org"));
        assert!(!is_cpan_mirror("https://backpan.perl.org"));
        assert!(!is_cpan_mirror("https://cpan.cpantesters.org"));
        assert!(!is_cpan_mirror("https://darkpan.example.com/"));
        assert!(!is_cpan_mirror("file:///srv/minicpan"));
        let p = picker(|o| o.mirrors = vec!["https://backpan.perl.org".into()]);
        assert_eq!(p.cpan_index, None);
        let p = picker(|o| o.mirrors = vec!["https://cpan.metacpan.org".into()]);
        assert_eq!(p.cpan_index.as_deref(), Some("https://cpan.metacpan.org"));
    }

    fn picker(set: impl FnOnce(&mut Options)) -> Picker {
        let mut o = Options::default();
        set(&mut o);
        Picker::from_options(&o, PathBuf::new())
    }

    /// The main CLI: a module pinned to an index on a public host downloads from that host
    /// alone: no archive chain, no lookup service's host, no CDN fallback
    #[test]
    fn a_pin_to_a_public_host_is_that_host_alone() {
        let found = Found { package: "Foo".into(), version: Some("0.28".into()), distfile: "A/AU/AUTHOR/Foo-0.28.tar.gz".into(), download_uri: Some("https://backpan.perl.org/authors/id/A/AU/AUTHOR/Foo-0.28.tar.gz".into()) };
        let p = picker(|o| {
            let mut set = crate::indexes::IndexSet::default();
            set.pins.insert("Foo".into(), crate::indexes::Index::new("https://cpan.metacpan.org", "cpanfile"));
            o.indexes = Some(set);
        });
        let d = p.cpan_module_from(&found, None);
        assert_eq!(d.uris, ["https://cpan.metacpan.org/authors/id/A/AU/AUTHOR/Foo-0.28.tar.gz"]);
        assert!(d.exclusive, "the engine adds no www.cpan.org fallback");
        let d = p.cpan_module_from(&Found { package: "Bar".into(), ..found.clone() }, None);
        assert!(!d.exclusive && d.uris.len() > 1, "an unpinned module: the chain");
        // a public CPAN mirror in the list serves its own archives: only the default has the chain
        let p = picker(|o| {
            let mut set = crate::indexes::IndexSet::default();
            set.list.push(crate::indexes::Index::new("https://cpan.metacpan.org", "--index"));
            o.indexes = Some(set);
        });
        let d = p.cpan_module_from(&Found { package: "Bar".into(), ..found.clone() }, Some("https://cpan.metacpan.org"));
        assert_eq!(d.uris, ["https://cpan.metacpan.org/authors/id/A/AU/AUTHOR/Foo-0.28.tar.gz"]);
        assert!(d.exclusive);
    }

    /// a lookup service's answer (MetaCPAN's history) keeps the default's chain and the
    /// BackPAN URL it names, even with the default's host in the list
    #[test]
    fn a_history_answer_keeps_its_backpan_url_beside_a_listed_default_host() {
        let found = Found { package: "Bar".into(), version: Some("0.28".into()), distfile: "A/AU/AUTHOR/Foo-0.28.tar.gz".into(), download_uri: Some("https://backpan.perl.org/authors/id/A/AU/AUTHOR/Foo-0.28.tar.gz".into()) };
        let p = picker(|o| {
            let mut set = crate::indexes::IndexSet::default();
            set.list.push(crate::indexes::Index::new("https://www.cpan.org", "--index"));
            o.indexes = Some(set);
        });
        let d = p.cpan_module_from_service(&found, Some("https://www.cpan.org"));
        assert!(!d.exclusive);
        assert!(d.uris.iter().any(|u| u.starts_with("https://backpan.perl.org/")), "{:?}", d.uris);
        assert!(d.uris.iter().any(|u| u.starts_with("https://cpan.metacpan.org/")), "{:?}", d.uris);
        // the same answer from the listed index itself: that index alone
        let d = p.cpan_module_from(&found, Some("https://www.cpan.org"));
        assert!(d.exclusive);
        assert_eq!(d.uris, ["https://www.cpan.org/authors/id/A/AU/AUTHOR/Foo-0.28.tar.gz"]);
    }

    /// The configured mirrors come before the host a lookup service names (cpanminus #703),
    /// which mirror-only never uses
    #[test]
    fn download_uri_after_the_mirrors() {
        let dark = "https://darkpan.example";
        let found = Found { package: "Foo".into(), version: Some("0.28".into()), distfile: "A/AU/AUTHOR/Foo-0.28.tar.gz".into(), download_uri: Some("https://backpan.perl.org/authors/id/A/AU/AUTHOR/Foo-0.28.tar.gz".into()) };
        let uris = |p: &Picker, m: Option<&str>| p.cpan_module_from(&found, m).uris;
        let p = picker(|o| o.mirrors = vec![dark.into(), "https://www.cpan.org".into()]);
        assert_eq!(
            uris(&p, None),
            ["https://darkpan.example/authors/id/A/AU/AUTHOR/Foo-0.28.tar.gz", "https://www.cpan.org/authors/id/A/AU/AUTHOR/Foo-0.28.tar.gz", "https://backpan.perl.org/authors/id/A/AU/AUTHOR/Foo-0.28.tar.gz"]
        );
        assert_eq!(uris(&p, Some("https://www.cpan.org"))[..2], ["https://www.cpan.org/authors/id/A/AU/AUTHOR/Foo-0.28.tar.gz", "https://darkpan.example/authors/id/A/AU/AUTHOR/Foo-0.28.tar.gz"]);
        let p = picker(|o| {
            o.mirror_only = true;
            o.mirrors = vec![dark.into()];
        });
        assert_eq!(uris(&p, None), ["https://darkpan.example/authors/id/A/AU/AUTHOR/Foo-0.28.tar.gz"]);
    }

    /// One list: the picks and pins, the artifact repository, then where releases are
    /// looked up, cpanm's order by default
    #[test]
    fn source_order() {
        let p = picker(|_| {});
        let head = [Source::Picked, Source::Dev, Source::Snapshot, Source::CpanfilePin, Source::Deferred, Source::Artifacts, Source::Target];
        assert_eq!(p.sources()[..head.len()], head);
        let cpan = "https://www.cpan.org".to_string();
        assert_eq!(p.sources()[head.len()..], [Source::Index(Lookup::MetaDB), Source::Index(Lookup::MetaCPAN), Source::Index(Lookup::Index(cpan.clone()))]);
        // --dev and --metacpan ask MetaCPAN first; a preferred project mirror before either
        let p = picker(|o| {
            o.metacpan = true;
            o.mirror_first = true;
            o.mirrors = vec!["https://darkpan.example/".into(), cpan.clone()];
        });
        let dark = "https://darkpan.example".to_string();
        assert_eq!(
            p.sources()[head.len()..],
            [Lookup::Preferred(dark.clone()), Lookup::MetaCPAN, Lookup::MetaDB, Lookup::Index(dark.clone()), Lookup::Index(cpan.clone())].map(Source::Index)
        );
        // mirror-only: the mirrors' indexes alone
        let p = picker(|o| {
            o.mirror_only = true;
            o.mirrors = vec![dark.clone()];
        });
        assert_eq!(p.sources()[head.len()..], [Source::Index(Lookup::Index(dark))]);
        // --resolver replaces the lookups, except Fixed, which only pins some modules
        let p = picker(|o| o.resolvers = vec![Lookup::MetaCPAN]);
        assert_eq!(p.sources()[head.len()..], [Source::Index(Lookup::MetaCPAN)]);
        let fixed = Lookup::Fixed(vec![("Foo".into(), "1.0".into())]);
        let p = picker(|o| o.resolvers = vec![fixed.clone()]);
        assert_eq!(p.sources()[head.len()..], [fixed, Lookup::MetaDB, Lookup::MetaCPAN, Lookup::Index(cpan)].map(Source::Index));
    }

    /// cpanm's --cascade-search is a mode of the list: the pins' index isn't the last word,
    /// and an index's answer that doesn't satisfy the requirement is passed over
    #[test]
    fn cascade_mode() {
        let pins = |p: &Picker| p.sources().iter().find_map(|s| if let Source::Index(Lookup::Pins { strict, .. }) = s { Some(*strict) } else { None });
        assert_eq!(pins(&picker(|_| {})), None);
        assert_eq!(pins(&picker(|o| o.mirror_index = Some("index.txt".into()))), Some(true));
        let cascade = picker(|o| {
            o.mirror_index = Some("index.txt".into());
            o.cascade_search = true;
        });
        assert_eq!(pins(&cascade), Some(false));
        let log = Arc::new(Logger::new(&std::env::temp_dir().join(format!("bead-picker-test-{}.log", std::process::id())), true, false, crate::event::Ui::Compat).unwrap());
        let found = || Some(Found { package: "Foo".into(), version: Some("1.0".into()), distfile: "A/AU/AUTHOR/Foo-1.0.tar.gz".into(), download_uri: None });
        let mut job = Job::new(&log);
        assert!(cascade.fitting(&mut job, found(), Some("2.0"), None).is_none());
        assert_eq!(cascade.fitting(&mut job, found(), Some("0.5"), None).unwrap().distvname, "Foo-1.0");
        // without it the index's answer stands, and the task says it doesn't satisfy
        assert_eq!(picker(|_| {}).fitting(&mut job, found(), Some("2.0"), None).unwrap().distvname, "Foo-1.0");
        let _ = std::fs::remove_file(&log.path);
    }

    /// A snapshot's index set after the Picker is made (`bead cpm`, a project's engine) is
    /// searched first; a release the walk found pinned and unbuilt is a task's answer while
    /// it fits what's wanted
    #[test]
    fn pins_first() {
        let p = picker(|_| {});
        p.set_local_index("cpanfile.snapshot", PackagesIndex::from_entries([("Foo".to_string(), "1.0".to_string(), "A/AU/AUTHOR/Foo-1.0.tar.gz".to_string())]));
        assert!(matches!(p.sources().iter().find(|s| matches!(s, Source::Index(_))), Some(Source::Index(Lookup::Pins { name, strict: true })) if name == "cpanfile.snapshot"));
        assert_eq!(p.peek("Foo", "0").map(|d| (d.distvname, d.pinned)), Some(("Foo-1.0".to_string(), true)));
        assert!(p.peek("Foo", "2.0").is_none());
        assert!(p.peek("Bar", "0").is_none(), "strict: not asked elsewhere");

        let p = picker(|_| {});
        p.pin_releases([("Foo".to_string(), Found { package: "Foo".into(), version: Some("1.0".into()), distfile: "A/AU/AUTHOR/Foo-1.0.tar.gz".into(), download_uri: None })]);
        let log = Arc::new(Logger::new(&std::env::temp_dir().join(format!("bead-picker-test-pins-{}.log", std::process::id())), true, false, crate::event::Ui::Compat).unwrap());
        let mut job = Job::new(&log);
        let got = p.release(&mut job, &Ask { module: "Foo", version: Some("0.5"), origin: None });
        assert!(matches!(got, Ok(Pick::Dist(d)) if d.distvname == "Foo-1.0" && d.pinned));
        let _ = std::fs::remove_file(&log.path);
    }

    /// The front end's question, what's the newest release that fits, goes to the same
    /// sources: the mirrors' indexes in order, and under mirror-only nothing else
    #[test]
    fn newest_from_the_index_sources() {
        let entry = |v: &str| PackagesIndex::from_entries([("Foo".to_string(), v.to_string(), format!("A/AU/AUTHOR/Foo-{v}.tar.gz"))]);
        let (dark, cpan) = ("https://darkpan.example", "https://cpan.example");
        let p = picker(|o| o.mirrors = vec![dark.into(), cpan.into()]);
        p.set_index(dark, PackagesIndex::from_entries([("Bar".to_string(), "0.1".to_string(), "A/AU/AUTHOR/Bar-0.1.tar.gz".to_string())]));
        p.set_index(cpan, entry("2.0"));
        let mut said = vec![];
        let mut say = |m: &str| said.push(m.to_string());
        // the first mirror that has it; the latest when it fits the range
        assert_eq!(p.latest("Bar").map(|(f, _)| f.distfile).as_deref(), Some("A/AU/AUTHOR/Bar-0.1.tar.gz"));
        assert_eq!(p.newest("Foo", None, &mut say).unwrap().version.as_deref(), Some("2.0"));
        assert_eq!(p.newest("Foo", Some(">= 1.0, < 3"), &mut say).unwrap().version.as_deref(), Some("2.0"));
        assert!(p.latest_index().unwrap().lookup("Foo").is_none(), "the floor is the project mirror's index");
        // mirror-only: the mirror's index, and no service is asked for a range it misses
        let p = picker(|o| {
            o.mirror_only = true;
            o.mirrors = vec![dark.into()];
        });
        p.set_index(dark, entry("1.0"));
        assert_eq!(p.newest("Foo", Some("< 2"), &mut say).unwrap().version.as_deref(), Some("1.0"));
        assert_eq!(p.newest("Foo", Some("< 1"), &mut say).err(), Some(Unfit::NotFound));
        assert_eq!(p.newest("Baz", None, &mut say).err(), Some(Unfit::NotFound));
        assert!(said.is_empty());
    }

    #[test]
    fn targets() {
        assert_eq!(git_target("git://x/y.git@abc"), Some(("git://x/y.git", Some("abc"))));
        assert_eq!(git_target("https://github.com/a/b.git"), Some(("https://github.com/a/b.git", None)));
        assert_eq!(git_target("git@github.com:a/b.git@v1"), Some(("git@github.com:a/b.git", Some("v1"))));
        assert_eq!(git_target("https://cpan.org/x.tar.gz"), None);
        assert_eq!(git_target("Plack"), None);
        assert_eq!(pause_path("MIYAGAWA/Plack-1.0.tar.gz").as_deref(), Some("MIYAGAWA/Plack-1.0.tar.gz"));
        assert_eq!(pause_path("M/MI/MIYAGAWA/Plack-1.0.tar.gz").as_deref(), Some("MIYAGAWA/Plack-1.0.tar.gz"));
        assert_eq!(pause_path("Plack"), None);
        assert_eq!(pause_path("JV/Getopt-Long-2.39.tar.gz").as_deref(), Some("JV/Getopt-Long-2.39.tar.gz"));
    }
}
