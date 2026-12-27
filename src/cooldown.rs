//! The cooldown (PER-91): when bead picks a new version from CPAN, it skips releases
//! uploaded less than N ago and takes the newest older one that fits, so a compromised or
//! broken upload has time to be caught first. Set with `--cooldown 7d`, BEAD_COOLDOWN or
//! a project's bead.toml (see `resolve` for how they combine).
//! It never touches what the snapshot pins, or explicit pins (`== 1.0`, dist, url, git).
//! Release dates come from MetaCPAN, cached (they never change). Not the tarball's
//! Last-Modified: a re-copied BackPAN served 2025 for releases from 2014-2021.
//! When MetaCPAN gives a public CPAN release no date (it never indexed it, its name reads
//! differently there, or it can't be reached), the author directory's CHECKSUMS on
//! www.cpan.org is asked next (PER-238): PAUSE writes each file's upload day (UTC) there,
//! taken as that day's last second so a release never looks older than it is. PAUSE lists
//! an upload there the moment it's made, so a release missing from a file bead could read
//! isn't new (deleted from CPAN, on BackPAN only, which serves no CHECKSUMS): not held back.
//! A public CPAN release whose date can't be checked at all counts as too new (PER-202): a fresh
//! upload is on the mirrors and in 02packages before MetaCPAN's API has it, and that's the
//! upload a cooldown is for. A DarkPAN's releases aren't on MetaCPAN or CPAN, so the
//! cooldown doesn't hold them back for that, and their authors' CHECKSUMS aren't asked for.
//! The same answer says which perl a release requires, which the perl ceiling (PER-35)
//! reads to pass over releases that need a newer perl than the cpanfile's `requires 'perl'`;
//! `older_release_where` serves both.

use crate::http::Http;
use crate::index::Found;
use std::path::Path;
use std::sync::OnceLock;

/// The longest cooldown: a week catches a bad upload; much longer only holds fixes back
pub const MAX: u64 = 7 * 86400;

/// `7d`, `12h`, `30m`, `90s`; a bare number is days
pub fn parse(s: &str) -> Result<u64, String> {
    let s = s.trim();
    let (n, unit) = match s.find(|c: char| !c.is_ascii_digit()) {
        Some(i) => (&s[..i], &s[i..]),
        None => (s, "d"),
    };
    let n: u64 = n.parse().map_err(|_| format!("bad cooldown '{s}': use 7d, 12h, 30m or 90s"))?;
    let mult = match unit {
        "d" => 86400,
        "h" => 3600,
        "m" => 60,
        "s" => 1,
        _ => return Err(format!("bad cooldown '{s}': use 7d, 12h, 30m or 90s")),
    };
    let secs = n.saturating_mul(mult);
    if secs > MAX {
        return Err(format!("cooldown '{s}' can't be more than 7d"));
    }
    Ok(secs)
}

// The cooldown and its exemptions are two settings, each taken from the highest of three
// layers that sets it: the command line (--cooldown, --cooldown-exempt), the environment
// (BEAD_COOLDOWN, BEAD_COOLDOWN_EXEMPT), then the project's bead.toml (`[install]
// cooldown`, `cooldown-exempt`), as npm takes flags over npm_config_* over a project's
// .npmrc. A layer's exemption list replaces the lower layers' lists, never adds to them;
// one set but empty (`BEAD_COOLDOWN_EXEMPT=`, `--cooldown-exempt ''`) clears them.

/// bead.toml's layer: the cooldown and the exemptions it sets, each with where it says so
/// (`path:line`). The cooldown is kept as parsed, or why it doesn't parse: a bad value is an
/// error only when no higher layer overrides it.
#[derive(Clone, Debug, Default)]
pub struct FilePolicy {
    pub secs: Option<(Result<u64, String>, String)>,
    pub exempt: Option<(Vec<String>, String)>,
}

/// The cooldown and its exemptions in effect for an install, each from the highest layer
/// that sets it, with where it came from. Each install's `Settings` (settings.rs) has one:
/// a main CLI project's takes its bead.toml as the lowest layer, everything else the
/// command line and the environment alone.
#[derive(Debug, Clone)]
pub struct Policy {
    secs: u64,
    secs_from: String,
    exempt: Vec<String>,
    exempt_from: String,
}

static CLI_SECS: OnceLock<u64> = OnceLock::new();
static CLI_EXEMPT: std::sync::Mutex<Option<Vec<String>>> = std::sync::Mutex::new(None);

/// `--cooldown` for this run (before anything resolves)
pub fn set(secs: u64) {
    let _ = CLI_SECS.set(secs);
}

/// `--cooldown-exempt Foo,Bar` (repeatable): modules the cooldown doesn't apply to, for an
/// urgent fix. `--cooldown-exempt ''` gives an empty list, which clears the lower layers'.
pub fn add_exempt(list: &str) -> Result<(), String> {
    let names = split(list).map_err(|e| format!("--cooldown-exempt: {e}"))?;
    CLI_EXEMPT.lock().unwrap().get_or_insert_with(Vec::new).extend(names);
    Ok(())
}

/// `Foo,Bar`: the names, trimmed; empty ones (`Foo,,Bar`, `''`) are dropped. A name with a
/// space inside would match nothing, so it's an error.
fn split(list: &str) -> Result<Vec<String>, String> {
    list.split(',')
        .map(str::trim)
        .filter(|m| !m.is_empty())
        .map(|m| if m.contains(char::is_whitespace) { Err(format!("'{m}' isn't a module or dist name: separate names with commas (Foo,Bar)")) } else { Ok(m.to_string()) })
        .collect()
}

fn env_nonempty(var: &str) -> Option<String> {
    std::env::var(var).ok().filter(|v| !v.is_empty())
}

/// The policy from the command line and the environment, over bead.toml's layer `file` (a
/// main CLI project's); an error when the cooldown in effect doesn't parse (a lower layer's
/// bad value doesn't matter once a higher one sets it). `BEAD_COOLDOWN=` (set but empty) is
/// unset, as if not there; `BEAD_COOLDOWN=0` turns bead.toml's cooldown off.
pub fn current(file: Option<&FilePolicy>) -> Result<Policy, String> {
    let env_secs = env_nonempty("BEAD_COOLDOWN").map(|v| parse(&v));
    // set but empty is a list too: it clears bead.toml's
    let cli_exempt = CLI_EXEMPT.lock().unwrap().clone();
    // looked at only when --cooldown-exempt doesn't override it
    let env_exempt = match std::env::var("BEAD_COOLDOWN_EXEMPT") {
        Ok(v) if cli_exempt.is_none() => Some(split(&v).map_err(|e| format!("BEAD_COOLDOWN_EXEMPT: {e}"))?),
        _ => None,
    };
    resolve(CLI_SECS.get().copied(), cli_exempt, env_secs, env_exempt, file)
}

/// The cooldown and the exemptions, each from the highest layer that sets it; an error when
/// the cooldown taken doesn't parse
fn resolve(cli_secs: Option<u64>, cli_exempt: Option<Vec<String>>, env_secs: Option<Result<u64, String>>, env_exempt: Option<Vec<String>>, file: Option<&FilePolicy>) -> Result<Policy, String> {
    let (secs, secs_from) = if let Some(s) = cli_secs {
        (s, "--cooldown".to_string())
    } else if let Some(s) = env_secs {
        (s.map_err(|e| format!("BEAD_COOLDOWN: {e}"))?, "BEAD_COOLDOWN".to_string())
    } else if let Some((s, at)) = file.and_then(|f| f.secs.clone()) {
        (s.map_err(|e| format!("{at}: install.cooldown: {e}"))?, at)
    } else {
        (0, "default".to_string())
    };
    let (exempt, exempt_from) = if let Some(l) = cli_exempt {
        (l, "--cooldown-exempt".to_string())
    } else if let Some(l) = env_exempt {
        (l, "BEAD_COOLDOWN_EXEMPT".to_string())
    } else if let Some((l, at)) = file.and_then(|f| f.exempt.clone()) {
        (l, at)
    } else {
        (vec![], "default".to_string())
    };
    Ok(Policy { secs, secs_from, exempt, exempt_from })
}

impl Policy {
    /// The cooldown and its exemptions, and where each came from, as BEAD_TRACE says them
    pub fn describe(&self) -> String {
        format!(
            "setting install.cooldown = {} ({}); install.cooldown-exempt = [{}] ({})",
            if self.secs == 0 { "none".to_string() } else { human(self.secs) },
            self.secs_from,
            self.exempt.join(", "),
            self.exempt_from
        )
    }

    /// The cooldown in seconds: --cooldown, else BEAD_COOLDOWN, else bead.toml's, else 0 (none)
    pub fn secs(&self) -> u64 {
        self.secs
    }

    /// The cooldown as messages give it: "7d"
    pub fn human(&self) -> String {
        human(self.secs)
    }

    pub fn active(&self) -> bool {
        self.secs > 0
    }

    /// Whether the cooldown applies to `module`, from the release of `dist` (its dist name,
    /// such as `Plack`; None when it isn't known yet, and then only the module's name can
    /// exempt it): exempt by --cooldown-exempt, else BEAD_COOLDOWN_EXEMPT, else bead.toml's
    /// `cooldown-exempt`
    pub fn applies(&self, module: &str, dist: Option<&str>) -> bool {
        self.active() && !exempted(&self.exempt, module, dist)
    }

    /// Released less than the cooldown ago
    pub fn too_new(&self, released: u64) -> bool {
        now().saturating_sub(released) < self.secs
    }
}

/// Whether an exemption list covers `module`: an entry is the module's name, or the name of
/// the dist whose release provides it (`dist`, when known), so `Plack` covers Plack::Request
/// too. Names match exactly: no prefixes or wildcards.
fn exempted(list: &[String], module: &str, dist: Option<&str>) -> bool {
    let dist = dist.filter(|d| !d.is_empty());
    list.iter().any(|m| m == module || dist == Some(m.as_str()))
}

/// The dist name of a release, by its PAUSE path (`M/MI/MIYAGAWA/Plack-1.0.tar.gz` is
/// `Plack`), for `Policy::applies`
pub fn dist_name(pathname: &str) -> String {
    crate::dist::DistnameInfo::new(&crate::dist::expand_pause_path(pathname)).dist
}

/// Why a release with no known date is held back, for messages
pub fn unknown_date() -> &'static str {
    if METACPAN_DOWN.load(std::sync::atomic::Ordering::Relaxed) {
        "its upload date can't be checked (MetaCPAN can't be reached)"
    } else {
        "its upload date isn't known yet"
    }
}

/// Whether to say that `module`'s release was held back for an unknown date: once a run
static MENTIONED: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

pub fn first_mention(module: &str) -> bool {
    let mut m = MENTIONED.lock().unwrap();
    if m.iter().any(|x| x == module) {
        return false;
    }
    m.push(module.to_string());
    true
}

/// "7d" back from seconds, for messages
pub fn human(secs: u64) -> String {
    match secs {
        s if s % 86400 == 0 => format!("{}d", s / 86400),
        s if s % 3600 == 0 => format!("{}h", s / 3600),
        s if s % 60 == 0 => format!("{}m", s / 60),
        s => format!("{s}s"),
    }
}

/// BEAD_COOLDOWN_NOW (seconds since the epoch) stands in for the clock, for tests that
/// need a release to be new
fn now() -> u64 {
    if let Some(t) = std::env::var("BEAD_COOLDOWN_NOW").ok().and_then(|v| v.parse().ok()) {
        return t;
    }
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// "2024-08-16T22:25:06" (UTC) -> seconds since the epoch
pub fn parse_date(s: &str) -> Option<u64> {
    let (date, time) = s.split_once('T').unwrap_or((s, "00:00:00"));
    let mut d = date.split('-').map(|x| x.parse::<i64>().ok());
    let (y, m, day) = (d.next()??, d.next()??, d.next()??);
    let mut t = time.trim_end_matches('Z').split(':').map(|x| x.split('.').next().unwrap_or("0").parse::<i64>().ok());
    let (hh, mm, ss) = (t.next().flatten().unwrap_or(0), t.next().flatten().unwrap_or(0), t.next().flatten().unwrap_or(0));
    // days from civil (Howard Hinnant)
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146097 + doe - 719468;
    u64::try_from(days * 86400 + hh * 3600 + mm * 60 + ss).ok()
}

/// How a release's age reads: "3 days", "5 hours"
pub fn age(released: u64) -> String {
    let a = now().saturating_sub(released);
    match a {
        a if a >= 2 * 86400 => format!("{} days", a / 86400),
        a if a >= 2 * 3600 => format!("{} hours", a / 3600),
        a => format!("{} minutes", a / 60),
    }
}

/// `url` (MetaCPAN, cpanmetadb, cpan.metacpan.org), or with BEAD_TEST_WEB=DIR the file
/// standing in for it in the tests: `DIR/<host>/<path>`, the query dropped
pub(crate) fn web(url: &str) -> String {
    match (std::env::var_os("BEAD_TEST_WEB").filter(|d| !d.is_empty()), url.strip_prefix("https://")) {
        (Some(dir), Some(rest)) => crate::http::file_url(&Path::new(&dir).join(rest.split('?').next().unwrap_or(rest))),
        _ => url.to_string(),
    }
}

static METACPAN_DOWN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// A GET from MetaCPAN; None for a 404, and for the rest of the run once it couldn't be
/// reached (offline, each request would wait out its retries)
fn metacpan_get(http: &Http, url: &str) -> Option<String> {
    use std::sync::atomic::Ordering;
    if METACPAN_DOWN.load(Ordering::Relaxed) {
        return None;
    }
    // mirror-only with a DarkPAN, or --cached: its release names stay off MetaCPAN (PER-155)
    if !crate::sources::allowed(crate::sources::Service::ReleaseData) {
        return None;
    }
    match http.get_string(&web(url)) {
        Ok(t) => t,
        Err(e) => {
            crate::trace::mark(|| format!("MetaCPAN can't be reached, not asking it again: {e}"));
            METACPAN_DOWN.store(true, Ordering::Relaxed);
            None
        }
    }
}

/// One MetaCPAN download_url answer: the newest release on CPAN providing `package` within
/// `range`, with its date
fn download_url(http: &Http, package: &str, range: Option<&str>) -> Option<(Found, u64)> {
    let q = range.map(|r| format!("?version={}", crate::http::uri_escape(r))).unwrap_or_default();
    let text = metacpan_get(http, &format!("https://fastapi.metacpan.org/v1/download_url/{package}{q}"))?;
    let v: serde_json::Value = serde_json::from_str(&text).ok()?;
    let dl = v["download_url"].as_str()?;
    let idx = dl.find("/authors/id/")?;
    let distfile = dl[idx + "/authors/id/".len()..].to_string();
    if !crate::index::pause_path_ok("MetaCPAN", package, &distfile) {
        return None;
    }
    let date = parse_date(v["date"].as_str()?)?;
    let version = v.get("version").map(|x| x.as_str().map(String::from).unwrap_or_else(|| x.to_string()));
    Some((Found { package: package.to_string(), version, download_uri: Some(web(&format!("https://cpan.metacpan.org/authors/id/{distfile}"))), distfile }, date))
}

/// Older releases are downloaded from here: it serves BackPAN's files too
const METACPAN_FILES: &str = "https://cpan.metacpan.org";

/// The date cache. A date from MetaCPAN never changes. (Not "release-dates": that one
/// held tarballs' Last-Modified, which a re-copied BackPAN puts years after the upload.)
fn cache_file(cache_dir: &Path, pathname: &str) -> std::path::PathBuf {
    cache_dir.join("release-dates-metacpan").join(pathname.replace('/', "%"))
}

fn remember(cache_dir: &Path, pathname: &str, t: u64) {
    let file = cache_file(cache_dir, pathname);
    if let Some(p) = file.parent() {
        let _ = std::fs::create_dir_all(p);
    }
    let _ = crate::atomic::write_atomic(&file, t.to_string(), false);
}

/// The perl cache (PER-35): a release's `requires 'perl'`, "" for none. It never changes
/// either; filled by the same MetaCPAN answer as the date.
fn perl_cache_file(cache_dir: &Path, pathname: &str) -> std::path::PathBuf {
    cache_dir.join("release-perl-metacpan").join(pathname.replace('/', "%"))
}

/// Releases MetaCPAN answered without a date this run (a DarkPAN's): not asked again
static UNDATED: std::sync::Mutex<Option<std::collections::HashSet<String>>> = std::sync::Mutex::new(None);

/// MetaCPAN's release API for `pathname`, with its date and its perl requirement cached.
/// None for a release MetaCPAN doesn't know (a DarkPAN's), or when it can't be reached.
fn fetch_release(http: &Http, cache_dir: &Path, pathname: &str) -> Option<(u64, String)> {
    if UNDATED.lock().unwrap().as_ref().is_some_and(|u| u.contains(pathname)) {
        return None;
    }
    let parts: Vec<&str> = pathname.split('/').collect();
    let author = parts.get(2)?;
    let release = crate::dist::DistnameInfo::new(pathname).distvname;
    let got = metacpan_get(http, &format!("https://fastapi.metacpan.org/v1/release/{author}/{release}"))
        .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok())
        .and_then(|v| store_release(cache_dir, pathname, if v["release"].is_object() { &v["release"] } else { &v }));
    if got.is_none() && !METACPAN_DOWN.load(std::sync::atomic::Ordering::Relaxed) && crate::sources::allowed(crate::sources::Service::ReleaseData) {
        UNDATED.lock().unwrap().get_or_insert_with(Default::default).insert(pathname.to_string());
    }
    got
}

/// What `release_date` answers, for many releases (A/AU/AUTHOR/Dist-1.0.tar.gz) at once:
/// each asked of MetaCPAN's release API, up to 8 at a time (PER-171), rather than one after
/// another. Not `prefetch`'s one search: the CDN in front of MetaCPAN caches a release's
/// answer (~20ms once anyone asked) but never a search's (~200ms, every time). MetaCPAN is
/// asked only where the source policy allows release data (`metacpan_get`).
pub fn prefetch_dates(http: &Http, cache_dir: &Path, pathnames: &[String]) {
    let want: Vec<&String> = pathnames.iter().filter(|p| !cache_file(cache_dir, p).exists()).collect();
    if want.is_empty() || !crate::sources::allowed(crate::sources::Service::ReleaseData) {
        return;
    }
    let groups: Vec<&[&String]> = want.chunks(want.len().div_ceil(8)).collect();
    crate::sync::par_for(&groups, |group| {
        for p in *group {
            fetch_release(http, cache_dir, p);
        }
    });
}

/// Cache a MetaCPAN release's date and perl requirement
fn store_release(cache_dir: &Path, pathname: &str, r: &serde_json::Value) -> Option<(u64, String)> {
    let t = parse_date(r["date"].as_str()?)?;
    remember(cache_dir, pathname, t);
    let perl = dependency_perl(&r["dependency"]);
    let file = perl_cache_file(cache_dir, pathname);
    if let Some(p) = file.parent() {
        let _ = std::fs::create_dir_all(p);
    }
    let _ = crate::atomic::write_atomic(&file, &perl, false);
    Some((t, perl))
}

/// Ask MetaCPAN once, for many releases (A/AU/AUTHOR/Dist-1.0.tar.gz), for what
/// `release_perl` and `release_date` answer, so that checking a whole tree is a request or
/// two rather than one per release, those at once (PER-171). What it doesn't answer is
/// asked one by one later. MetaCPAN is asked only where the source policy allows release
/// data (`metacpan_get`).
pub fn prefetch(http: &Http, cache_dir: &Path, pathnames: &[String]) {
    let want: Vec<(&str, String, &String)> = pathnames
        .iter()
        .filter(|p| !perl_cache_file(cache_dir, p).exists())
        .filter_map(|p| Some((*p.split('/').collect::<Vec<_>>().get(2)?, crate::dist::DistnameInfo::new(p).distvname, p)))
        .filter(|(_, name, _)| !name.is_empty())
        .collect();
    let chunks: Vec<&[(&str, String, &String)]> = want.chunks(50).collect();
    crate::sync::par_for(&chunks, |chunk| {
        let names: Vec<&str> = chunk.iter().map(|(_, n, _)| n.as_str()).collect();
        let q = serde_json::json!({
            "size": chunk.len() * 2,
            "query": {"terms": {"name": names}},
            "_source": ["name", "author", "date", "dependency.module", "dependency.version", "dependency.phase", "dependency.relationship"],
        });
        let url = format!("https://fastapi.metacpan.org/v1/release/_search?source={}", crate::http::uri_escape(&q.to_string()));
        let Some(v) = metacpan_get(http, &url).and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok()) else { return };
        for hit in v["hits"]["hits"].as_array().into_iter().flatten() {
            let r = &hit["_source"];
            if let Some((_, _, p)) = chunk.iter().find(|(a, n, _)| r["author"] == *a && r["name"] == n.as_str()) {
                store_release(cache_dir, p, r);
            }
        }
    });
}

/// Module names on CPAN close to `name` (a typo in `bead add`): one MetaCPAN search, fuzzy on
/// the latest releases' indexed modules, then the closest few by edit distance (at most 2, or
/// a different case). Empty when MetaCPAN can't be asked or has none.
pub fn similar_modules(http: &Http, name: &str) -> Vec<String> {
    let q = serde_json::json!({
        "size": 20,
        "query": {"bool": {
            "must": [{"nested": {"path": "module", "query": {"fuzzy": {"module.name": {"value": name, "fuzziness": 2}}}}}],
            "filter": [{"term": {"status": "latest"}}],
        }},
        "_source": ["module.name"],
    });
    let url = format!("https://fastapi.metacpan.org/v1/file/_search?source={}", crate::http::uri_escape(&q.to_string()));
    let Some(v) = metacpan_get(http, &url).and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok()) else { return vec![] };
    let mut found: Vec<(usize, String)> = vec![];
    for hit in v["hits"]["hits"].as_array().into_iter().flatten() {
        for m in hit["_source"]["module"].as_array().into_iter().flatten() {
            let Some(m) = m["name"].as_str() else { continue };
            let d = edit_distance(&m.to_lowercase(), &name.to_lowercase());
            if m != name && d <= 2 && !found.iter().any(|(_, f)| f == m) {
                found.push((d, m.to_string()));
            }
        }
    }
    found.sort();
    found.into_iter().take(3).map(|(_, m)| m).collect()
}

/// Levenshtein distance, by chars
fn edit_distance(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.chars().enumerate() {
        let mut prev = row[0];
        row[0] = i + 1;
        for (j, cb) in b.iter().enumerate() {
            let cur = row[j + 1];
            row[j + 1] = (prev + usize::from(ca != *cb)).min(row[j] + 1).min(cur + 1);
            prev = cur;
        }
    }
    row[b.len()]
}

/// A dist's newest developer release on MetaCPAN (`bead list --outdated --dev`)
#[derive(Clone, Debug, PartialEq)]
pub struct DevRelease {
    /// its version, as `bead update Foo@VERSION` takes it: 1.0053, 2.005_002
    pub version: String,
    /// its version as the release names it: 1.0053-TRIAL, 2.005_002
    pub shown: String,
    pub date: Option<u64>,
}

/// The newest developer release (maturity "developer": TRIAL, underscore versions) of each
/// of `dists` (Plack, Try-Tiny) on MetaCPAN, by version: one search per 50 dists, those at
/// once, as `prefetch` does. None when the source policy keeps MetaCPAN out or a search
/// got no answer.
pub fn dev_releases(http: &Http, dists: &[String]) -> Option<std::collections::HashMap<String, DevRelease>> {
    if !crate::sources::allowed(crate::sources::Service::ReleaseData) {
        return None;
    }
    let found = std::sync::Mutex::new(std::collections::HashMap::<String, DevRelease>::new());
    let failed = std::sync::atomic::AtomicBool::new(false);
    let chunks: Vec<&[String]> = dists.chunks(50).collect();
    crate::sync::par_for(&chunks, |chunk| {
        let q = serde_json::json!({
            "size": chunk.len(),
            "query": {"bool": {"must": [{"terms": {"distribution": chunk}}, {"term": {"maturity": "developer"}}]}},
            "collapse": {"field": "distribution"},
            "sort": [{"version_numified": "desc"}, {"date": "desc"}],
            "_source": ["distribution", "name", "version", "date"],
        });
        let url = format!("https://fastapi.metacpan.org/v1/release/_search?source={}", crate::http::uri_escape(&q.to_string()));
        let Some(v) = metacpan_get(http, &url).and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok()) else {
            failed.store(true, std::sync::atomic::Ordering::Relaxed);
            return;
        };
        let mut found = found.lock().unwrap();
        for hit in v["hits"]["hits"].as_array().into_iter().flatten() {
            let r = &hit["_source"];
            let (Some(dist), Some(name)) = (r["distribution"].as_str(), r["name"].as_str()) else { continue };
            if !chunk.iter().any(|d| d == dist) {
                continue;
            }
            let version = r["version"].as_str().map(String::from).unwrap_or_else(|| r["version"].to_string());
            let shown = name.strip_prefix(dist).and_then(|s| s.strip_prefix('-')).unwrap_or(&version).to_string();
            let dev = DevRelease { version, shown, date: r["date"].as_str().and_then(parse_date) };
            let v = |d: &DevRelease| crate::version::Version::parse(&d.version).unwrap_or_else(crate::version::Version::zero);
            if found.get(dist).is_none_or(|old| v(&dev) > v(old)) {
                found.insert(dist.to_string(), dev);
            }
        }
    });
    if failed.into_inner() {
        return None;
    }
    Some(found.into_inner().unwrap())
}

/// The perl a release's `dependency` list (MetaCPAN) requires to configure, build or run:
/// the highest of them, "" for none
fn dependency_perl(deps: &serde_json::Value) -> String {
    use crate::version::Version;
    deps.as_array()
        .into_iter()
        .flatten()
        .filter(|d| d["module"] == "perl" && d["relationship"] == "requires" && matches!(d["phase"].as_str(), Some("configure" | "build" | "runtime")))
        .filter_map(|d| d["version"].as_str().map(String::from))
        .max_by_key(|v| Version::parse(&crate::store::decimal_perl_version(v)).unwrap_or_else(Version::zero))
        .unwrap_or_default()
}

/// When `pathname` (A/AU/AUTHOR/Dist-1.0.tar.gz) was released: MetaCPAN's release API,
/// else, for a release found on public CPAN (`public`), its author directory's CHECKSUMS
/// (`checksums_date`); cached. None when neither knows it, and for a DarkPAN's release
/// MetaCPAN doesn't know.
pub fn release_date(http: &Http, cache_dir: &Path, pathname: &str, public: bool) -> Option<u64> {
    if let Some(t) = std::fs::read_to_string(cache_file(cache_dir, pathname)).ok().and_then(|s| s.trim().parse().ok()) {
        return Some(t);
    }
    fetch_release(http, cache_dir, pathname).map(|(t, _)| t).or_else(|| public.then(|| checksums_date(http, cache_dir, pathname)).flatten())
}

/// Each author directory's CHECKSUMS asked for this run (A/AU/AUTHOR, or a subdirectory of
/// it): its files' upload dates, empty when it couldn't be had. One cell a directory, so
/// releases dated at once (the Picker's workers) wait for one request rather than each
/// making its own.
type Dates = std::collections::HashMap<String, u64>;
/// a directory's CHECKSUMS, read once: None when it couldn't be
type DirCell = std::sync::Arc<OnceLock<Option<Dates>>>;
static CHECKSUMS: std::sync::Mutex<Option<std::collections::HashMap<String, DirCell>>> = std::sync::Mutex::new(None);

/// www.cpan.org couldn't be reached: not asked again this run
static CPAN_DOWN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// When `pathname` was uploaded, by its author directory's CHECKSUMS on www.cpan.org: the
/// end of its `mtime` day (UTC), cached with MetaCPAN's dates. Only where the source policy
/// allows release data (not --cached, not mirror-only with a DarkPAN), as for MetaCPAN.
/// None when the file isn't listed there (deleted from CPAN, or not uploaded yet).
fn checksums_date(http: &Http, cache_dir: &Path, pathname: &str) -> Option<u64> {
    if !crate::sources::allowed(crate::sources::Service::ReleaseData) {
        return None;
    }
    let (dir, file) = pathname.rsplit_once('/')?;
    if dir.split('/').count() < 3 || dir.split('/').any(|c| c.is_empty() || c == "." || c == "..") {
        return None;
    }
    let cell = CHECKSUMS.lock().unwrap().get_or_insert_with(Default::default).entry(dir.to_string()).or_default().clone();
    let dates = cell.get_or_init(|| fetch_checksums(http, dir)).as_ref()?;
    let Some(&t) = dates.get(file) else {
        // PAUSE lists an upload the moment it's made, so one missing from the file isn't new
        // (deleted from CPAN, still on BackPAN): no date to cache, but not held back
        crate::trace::mark(|| format!("{pathname}: not in {dir}/CHECKSUMS, so not a new upload"));
        return Some(NOT_NEW);
    };
    crate::trace::mark(|| format!("{pathname}: dated by {dir}/CHECKSUMS, as MetaCPAN gave no date"));
    remember(cache_dir, pathname, t);
    Some(t)
}

/// What `release_date` answers for a release its author's CHECKSUMS doesn't list: the epoch,
/// older than any cooldown
pub const NOT_NEW: u64 = 0;

/// The upload dates in `dir`'s CHECKSUMS on www.cpan.org. None when it couldn't be read: not
/// there (a CPAN author directory always has one), not a CHECKSUMS file, or www.cpan.org
/// can't be reached (then for the rest of the run)
fn fetch_checksums(http: &Http, dir: &str) -> Option<Dates> {
    use std::sync::atomic::Ordering;
    if CPAN_DOWN.load(Ordering::Relaxed) {
        return None;
    }
    match http.get_string(&web(&format!("https://www.cpan.org/authors/id/{dir}/CHECKSUMS"))) {
        Ok(Some(text)) => parse_checksums(&text),
        Ok(None) => None,
        Err(e) => {
            crate::trace::mark(|| format!("www.cpan.org can't be reached, not asking it for CHECKSUMS again: {e}"));
            CPAN_DOWN.store(true, Ordering::Relaxed);
            None
        }
    }
}

/// A CHECKSUMS file's upload dates: file name -> the last second of its `mtime` day (UTC).
/// The file is a Perl hash literal (`$cksum = { 'Foo-1.0.tar.gz' => { 'mtime' =>
/// '2019-05-06', ... }, ... };`), usually inside a PGP clear-signature, which is skipped:
/// it's read here, never run. None for anything unreadable: then nothing is known.
fn parse_checksums(text: &str) -> Option<Dates> {
    let mut dates = Dates::new();
    let start = text.find("$cksum")?;
    let mut p = PerlLit { s: &text.as_bytes()[start + "$cksum".len()..], i: 0 };
    if !p.eat(b"=") {
        return None;
    }
    let Some(Lit::Hash(files)) = p.value(0) else { return None };
    for (file, v) in files {
        let Lit::Hash(fields) = v else { continue };
        if let Some(t) = fields.iter().find(|(k, _)| k == "mtime").and_then(|(_, v)| if let Lit::Str(d) = v { end_of_day(d) } else { None }) {
            dates.insert(file, t);
        }
    }
    Some(dates)
}

/// `2019-05-06` -> the last second of that day, UTC
fn end_of_day(date: &str) -> Option<u64> {
    let b = date.as_bytes();
    if !(b.len() == 10 && b[4] == b'-' && b[7] == b'-' && b.iter().enumerate().all(|(i, c)| i == 4 || i == 7 || c.is_ascii_digit())) {
        return None;
    }
    let (m, d): (u32, u32) = (date[5..7].parse().ok()?, date[8..10].parse().ok()?);
    ((1..=12).contains(&m) && (1..=31).contains(&d)).then(|| parse_date(date)).flatten().map(|t| t + 86399)
}

/// A value in a Perl literal: a string (quoted, or a bare number or word) or a hash
enum Lit {
    Str(String),
    Hash(Vec<(String, Lit)>),
}

/// A reader for the small Perl literal CHECKSUMS is: hashes, `=>` and `,`, quoted strings
struct PerlLit<'a> {
    s: &'a [u8],
    i: usize,
}

impl PerlLit<'_> {
    fn skip_ws(&mut self) {
        while self.i < self.s.len() && self.s[self.i].is_ascii_whitespace() {
            self.i += 1;
        }
    }

    fn eat(&mut self, tok: &[u8]) -> bool {
        self.skip_ws();
        if self.s[self.i..].starts_with(tok) {
            self.i += tok.len();
            true
        } else {
            false
        }
    }

    /// A value; None for anything else (code, nesting deeper than CHECKSUMS has)
    fn value(&mut self, depth: usize) -> Option<Lit> {
        self.skip_ws();
        match *self.s.get(self.i)? {
            b'{' if depth < 4 => {
                self.i += 1;
                let mut pairs = vec![];
                loop {
                    if self.eat(b"}") {
                        return Some(Lit::Hash(pairs));
                    }
                    let Lit::Str(k) = self.value(depth + 1)? else { return None };
                    if !self.eat(b"=>") {
                        return None;
                    }
                    pairs.push((k, self.value(depth + 1)?));
                    if self.eat(b"}") {
                        return Some(Lit::Hash(pairs));
                    }
                    if !self.eat(b",") {
                        return None;
                    }
                }
            }
            q @ (b'\'' | b'"') => {
                self.i += 1;
                let mut out = vec![];
                while let Some(&c) = self.s.get(self.i) {
                    self.i += 1;
                    match c {
                        b'\\' if self.s.get(self.i).is_some_and(|&n| n == q || n == b'\\') => {
                            out.push(self.s[self.i]);
                            self.i += 1;
                        }
                        c if c == q => return Some(Lit::Str(String::from_utf8_lossy(&out).into_owned())),
                        c => out.push(c),
                    }
                }
                None
            }
            c if c.is_ascii_alphanumeric() || c == b'_' || c == b'.' || c == b'-' => {
                let from = self.i;
                while self.s.get(self.i).is_some_and(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'.' | b'-')) {
                    self.i += 1;
                }
                Some(Lit::Str(String::from_utf8_lossy(&self.s[from..self.i]).into_owned()))
            }
            _ => None,
        }
    }
}

/// The perl `pathname` requires (configure, build or runtime), "" for none: MetaCPAN's
/// release API, cached. None when MetaCPAN doesn't know the release or can't be reached.
pub fn release_perl(http: &Http, cache_dir: &Path, pathname: &str) -> Option<String> {
    if let Some(p) = cached_release_perl(cache_dir, pathname) {
        return Some(p);
    }
    fetch_release(http, cache_dir, pathname).map(|(_, p)| p)
}

/// `release_perl` from the cache only, never the network
pub fn cached_release_perl(cache_dir: &Path, pathname: &str) -> Option<String> {
    std::fs::read_to_string(perl_cache_file(cache_dir, pathname)).ok().map(|s| s.trim().to_string())
}

/// The newest release of `package` that fits `range`, is below `below` (the too-new
/// version) and is older than the cooldown. MetaDB's history lists every release, BackPAN's
/// too, each dated by MetaCPAN; MetaCPAN's download_url (CPAN releases only) when the
/// history can't be had.
pub fn older_release(policy: &Policy, http: &Http, cache_dir: &Path, package: &str, range: Option<&str>, below: &str) -> Option<Found> {
    older_release_where(http, cache_dir, package, range, below, &|f| release_date(http, cache_dir, f, true).is_some_and(|t| !policy.too_new(t)))
}

/// The newest release of `package` that fits `range`, is below `below` and that `ok` takes
/// (given its pathname): the cooldown's date, the perl a release needs (PER-35). The 12
/// newest candidates are tried.
pub fn older_release_where(http: &Http, cache_dir: &Path, package: &str, range: Option<&str>, below: &str, ok: &dyn Fn(&str) -> bool) -> Option<Found> {
    let below_v = crate::version::Version::parse(below).unwrap_or_else(crate::version::Version::zero);
    if let Some(cands) = history_in_range(http, package, range) {
        for (_, v, f) in cands.into_iter().filter(|(v, _, _)| *v < below_v).take(12) {
            if ok(&f) {
                let download_uri = Some(web(&format!("{METACPAN_FILES}/authors/id/{f}")));
                return Some(Found { package: package.to_string(), version: Some(v), distfile: f, download_uri });
            }
        }
        return None;
    }
    let mut below = below.to_string();
    for _ in 0..8 {
        let r = match range.filter(|r| !r.is_empty() && *r != "0") {
            // a bare version is a minimum
            Some(r) if r.trim_start().starts_with(|c: char| c.is_ascii_digit() || c == 'v') => format!(">= {}, < {below}", r.trim()),
            Some(r) => format!("{r}, < {below}"),
            None => format!("< {below}"),
        };
        let (found, date) = download_url(http, package, Some(&r))?;
        remember(cache_dir, &found.distfile, date);
        if ok(&found.distfile) {
            return Some(found);
        }
        below = found.version.clone()?;
    }
    None
}

/// The newest release of `package` that fits `range`, is below `below` (a release that
/// needs a newer perl than `min`), runs on `min` by MetaCPAN, and is older than `cooldown`
/// (Some when it applies to `package`, `Policy::applies`) (PER-35); None when none is known to
pub fn older_release_for_perl(cooldown: Option<&Policy>, http: &Http, cache_dir: &Path, package: &str, range: Option<&str>, below: &str, min: &crate::version::Version) -> Option<Found> {
    let ok = |f: &str| {
        release_perl(http, cache_dir, f).is_some_and(|p| p.is_empty() || !crate::engine::perl_too_new(&p, min))
            && cooldown.is_none_or(|c| release_date(http, cache_dir, f, true).is_some_and(|t| !c.too_new(t)))
    };
    older_release_where(http, cache_dir, package, range, below, &ok)
}

/// Every release of `package` that fits `range` (a bare version is a minimum), newest first,
/// from MetaDB's history: (version, as written, pathname). None when the history can't be had.
fn history_in_range(http: &Http, package: &str, range: Option<&str>) -> Option<Vec<(crate::version::Version, String, String)>> {
    use crate::version::Version;
    let req = range.filter(|r| !r.is_empty() && *r != "0").map(|r| if r.trim_start().starts_with(|c: char| c.is_ascii_digit() || c == 'v') { format!(">= {}", r.trim()) } else { r.to_string() });
    let req = crate::requirements::Requirement::parse(req.as_deref().unwrap_or("0")).unwrap_or_default();
    if !crate::sources::allowed(crate::sources::Service::ReleaseData) {
        return None;
    }
    let text = http.get_string(&web(&format!("https://cpanmetadb.plackperl.org/v1.0/history/{package}"))).ok()??;
    let mut cands: Vec<(Version, String, String)> = text
        .lines()
        .filter_map(|l| {
            let mut it = l.split_whitespace();
            let (p, v, f) = (it.next()?, it.next()?, it.next()?);
            (p == package && crate::index::pause_path_ok("CPAN MetaDB", package, f)).then(|| (Version::parse(v).unwrap_or_else(Version::zero), v.to_string(), f.to_string()))
        })
        .filter(|(v, _, _)| req.accepts(v))
        .collect();
    cands.sort_by(|a, b| b.0.cmp(&a.0));
    cands.dedup_by(|a, b| a.0 == b.0);
    Some(cands)
}

/// The lowest perl any release of `package` within `range` requires, by MetaCPAN (one
/// batched query for them all): "" when one requires none. None when it can't be told: no
/// history, a release MetaCPAN doesn't know, or MetaCPAN can't be reached (PER-35)
pub fn lowest_perl_in_range(http: &Http, cache_dir: &Path, package: &str, range: Option<&str>) -> Option<String> {
    use crate::version::Version;
    let cands = history_in_range(http, package, range).filter(|c| !c.is_empty())?;
    let paths: Vec<String> = cands.iter().map(|(_, _, f)| f.clone()).collect();
    prefetch(http, cache_dir, &paths);
    let mut lowest: Option<(Version, String)> = None;
    for f in &paths {
        let p = release_perl(http, cache_dir, f)?;
        if p.is_empty() {
            return Some(p);
        }
        let v = crate::requirements::Requirement::parse(&crate::store::decimal_perl_version(&p)).ok()?.minimum?;
        if lowest.as_ref().is_none_or(|(l, _)| v < *l) {
            lowest = Some((v, p));
        }
    }
    lowest.map(|(_, p)| p)
}

#[cfg(test)]
mod tests {

    #[test]
    fn edit_distance_counts_edits() {
        assert_eq!(edit_distance("plak::requst", "plack::request"), 2);
        assert_eq!(edit_distance("abc", "abc"), 0);
        assert_eq!(edit_distance("", "ab"), 2);
        assert_eq!(edit_distance("kitten", "sitting"), 3);
    }

    use super::*;

    #[test]
    fn durations_and_dates() {
        assert_eq!(parse("7d"), Ok(7 * 86400));
        assert_eq!(parse("7"), Ok(7 * 86400));
        assert_eq!(parse("12h"), Ok(12 * 3600));
        assert!(parse("7w").is_err());
        assert_eq!(parse("168h"), Ok(MAX));
        assert!(parse("8d").is_err());
        assert!(parse("99999999999999d").is_err());
        assert_eq!(human(7 * 86400), "7d");
        assert_eq!(parse_date("1970-01-01T00:00:00"), Some(0));
        assert_eq!(parse_date("2024-08-16T22:25:06"), Some(1723847106));
        assert_eq!(parse_date("2000-03-01T00:00:00Z"), Some(951868800));
    }

    #[test]
    fn policy_layers() {
        let v = |l: &[&str]| Some(l.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        let file = FilePolicy { secs: Some((Ok(3 * 86400), "bead.toml:2".into())), exempt: Some((vec!["Internal".into()], "bead.toml:3".into())) };
        // bead.toml alone
        let p = resolve(None, None, None, None, Some(&file)).unwrap();
        assert_eq!((p.secs, p.exempt.clone()), (3 * 86400, vec!["Internal".to_string()]));
        assert_eq!((p.secs_from.as_str(), p.exempt_from.as_str()), ("bead.toml:2", "bead.toml:3"));
        // bead.toml's cooldown, the command line's exemptions
        let p = resolve(None, v(&["Foo"]), None, None, Some(&file)).unwrap();
        assert_eq!((p.secs, p.exempt.clone()), (3 * 86400, vec!["Foo".to_string()]));
        // independent keys: the environment's cooldown, bead.toml's exemptions
        let p = resolve(None, None, Some(Ok(86400)), None, Some(&file)).unwrap();
        assert_eq!((p.secs, p.exempt.clone()), (86400, vec!["Internal".to_string()]));
        assert_eq!((p.secs_from.as_str(), p.exempt_from.as_str()), ("BEAD_COOLDOWN", "bead.toml:3"));
        // a higher layer's list replaces a lower one's, never merges
        let p = resolve(Some(86400), v(&["Bar"]), None, v(&["Foo"]), Some(&file)).unwrap();
        assert_eq!((p.exempt.clone(), p.exempt_from.as_str()), (vec!["Bar".to_string()], "--cooldown-exempt"));
        let p = resolve(None, None, None, v(&["Foo"]), Some(&file)).unwrap();
        assert_eq!(p.exempt, vec!["Foo".to_string()]);
        // an empty list clears the lower layers'
        let p = resolve(None, None, None, v(&[]), Some(&file)).unwrap();
        assert!(p.exempt.is_empty());
        assert_eq!(p.exempt_from, "BEAD_COOLDOWN_EXEMPT");
        let p = resolve(None, v(&[]), None, v(&["Foo"]), Some(&file)).unwrap();
        assert!(p.exempt.is_empty());
        // only the cooldown in effect is checked: a bad lower layer under a good higher one is fine
        let bad = FilePolicy { secs: Some((parse("9d"), "bead.toml:2".into())), exempt: None };
        assert_eq!(resolve(None, None, None, None, Some(&bad)).unwrap_err(), "bead.toml:2: install.cooldown: cooldown '9d' can't be more than 7d");
        assert_eq!(resolve(None, None, Some(parse("garbage")), None, Some(&file)).unwrap_err(), "BEAD_COOLDOWN: bad cooldown 'garbage': use 7d, 12h, 30m or 90s");
        assert_eq!(resolve(Some(86400), None, Some(parse("garbage")), None, Some(&bad)).unwrap().secs, 86400);
        assert_eq!(resolve(None, None, Some(Ok(0)), None, Some(&bad)).unwrap().secs, 0);
        // nothing set
        let p = resolve(None, None, None, None, None).unwrap();
        assert_eq!((p.secs, p.secs_from.as_str(), p.exempt_from.as_str()), (0, "default", "default"));
    }

    #[test]
    fn exemptions_match_module_or_dist() {
        let list = vec!["Plack".to_string(), "Plack-Middleware-Foo".to_string(), "My::Internal".to_string()];
        assert!(exempted(&list, "Plack", None));
        // Plack::Request is in the Plack dist
        assert!(exempted(&list, "Plack::Request", Some("Plack")));
        assert!(!exempted(&list, "Plack::Request", None));
        assert!(exempted(&list, "Plack::Middleware::Foo", Some("Plack-Middleware-Foo")));
        assert!(exempted(&list, "My::Internal", Some("My-Internal")));
        // exact names: no prefixes, no case folding, no :: and - swapping
        assert!(!exempted(&list, "Plack::Middleware::Bar", Some("Plack-Middleware-Bar")));
        assert!(!exempted(&list, "Plack::Middleware::Foo", None));
        assert!(!exempted(&list, "plack", Some("plack")));
        assert!(!exempted(&list, "Foo", Some("")));
        assert_eq!(dist_name("M/MI/MIYAGAWA/Plack-1.0051.tar.gz"), "Plack");
        assert_eq!(dist_name("MIYAGAWA/Plack-Middleware-Foo-0.01.tar.gz"), "Plack-Middleware-Foo");
    }

    #[test]
    fn exemption_lists_split() {
        assert_eq!(split("Foo, Bar,,").unwrap(), vec!["Foo", "Bar"]);
        assert_eq!(split("").unwrap(), Vec::<String>::new());
        assert_eq!(split(" , ").unwrap(), Vec::<String>::new());
        assert_eq!(split("Foo Bar").unwrap_err(), "'Foo Bar' isn't a module or dist name: separate names with commas (Foo,Bar)");
    }

    #[test]
    fn checksums_dates() {
        // the end of the upload day, UTC: never older than the release is
        assert_eq!(end_of_day("2024-01-05"), Some(parse_date("2024-01-05T23:59:59").unwrap()));
        assert!(end_of_day("2024-01-05").unwrap() >= parse_date("2024-01-05T23:11:02").unwrap());
        for bad in ["2024-1-05", "2024-13-01", "2024-01-00", "20240105", "2024-01-05T00:00:00", "", "２０２４-01-05"] {
            assert_eq!(end_of_day(bad), None, "{bad}");
        }
        let text = r#"0&&<<''; # this PGP-signed message is also valid perl
-----BEGIN PGP SIGNED MESSAGE-----
Hash: SHA512

# CHECKSUMS file written on Thu Dec 24 23:53:53 2026 GMT by CPAN::Checksums (v2.14)
$cksum = {
  'Plack-1.0051.meta' => {
    'cpan_path' => 'M/MI/MIYAGAWA',
    'mtime' => '2024-01-05',
    'size' => 9754
  },
  'Plack-1.0051.tar.gz' => {
    'cpan_path' => 'M/MI/MIYAGAWA',
    'md5' => '0b3e573458b37ad69069fc8cb307b6b8',
    'mtime' => '2024-01-05',
    'size' => 1234,
  },
  'It\'s-0.01.tar.gz' => { 'mtime' => '2001-02-03' },
  "No-Date-1.0.tar.gz" => { size => 12 },
  'Bad-Date-1.0.tar.gz' => { 'mtime' => 'soon' },
};
__END__
-----BEGIN PGP SIGNATURE-----

iQIzBAEBCgAdFiEERYTXieaC+fU7OS8YN9B5QSzJAy4FAmstsJEACgkQN9B5QSzJ
-----END PGP SIGNATURE-----
"#;
        let d = parse_checksums(text).unwrap();
        assert_eq!(d.get("Plack-1.0051.tar.gz"), end_of_day("2024-01-05").as_ref());
        assert_eq!(d.get("It's-0.01.tar.gz"), end_of_day("2001-02-03").as_ref());
        assert_eq!(d.len(), 3, "{d:?}");
        // unsigned, on one line
        let d = parse_checksums("$cksum = {'Foo-1.0.tar.gz'=>{'mtime'=>'2019-05-06'}};").unwrap();
        assert_eq!(d.get("Foo-1.0.tar.gz"), end_of_day("2019-05-06").as_ref());
        // not a hash literal: code, cut short, nothing
        for bad in ["$cksum = do { system 'x' };", "$cksum = { 'Foo-1.0.tar.gz' => { 'mtime' => '2019-05-06'", "", "<html>404</html>"] {
            assert!(parse_checksums(bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn perl_from_dependencies() {
        let deps = serde_json::json!([
            {"module": "perl", "phase": "runtime", "relationship": "requires", "version": "5.008001"},
            {"module": "perl", "phase": "configure", "relationship": "requires", "version": "5.010001"},
            {"module": "perl", "phase": "test", "relationship": "requires", "version": "5.036"},
            {"module": "perl", "phase": "runtime", "relationship": "recommends", "version": "5.020"},
            {"module": "Carp", "phase": "runtime", "relationship": "requires", "version": "0"}
        ]);
        assert_eq!(dependency_perl(&deps), "5.010001");
        assert_eq!(dependency_perl(&serde_json::json!([])), "");
        assert_eq!(dependency_perl(&serde_json::Value::Null), "");
    }
}
