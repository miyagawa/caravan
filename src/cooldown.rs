//! The cooldown: skip releases uploaded less than N ago, so a bad upload has time to be caught.
//!
//! Dates come from MetaCPAN, then the author directory's CHECKSUMS on www.cpan.org. Not the
//! tarball's Last-Modified: a re-copied BackPAN served 2025 for releases from 2014-2021. A
//! public release whose date can't be checked counts as too new: a fresh upload is on the
//! mirrors before MetaCPAN's API has it. A DarkPAN's isn't held back for that.

use crate::http::Http;
use crate::index::Found;
use std::path::Path;
use std::sync::OnceLock;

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

// The cooldown and its exemptions each come from the highest layer that sets it: the command
// line, the environment, then caravan.toml, as npm does. A layer's exemption list replaces the
// lower layers' lists; one set but empty clears them.

/// Each with where it says so (`path:line`). A bad cooldown is an error only when no higher layer
/// overrides it.
#[derive(Clone, Debug, Default)]
pub struct FilePolicy {
    pub secs: Option<(Result<u64, String>, String)>,
    pub exempt: Option<(Vec<String>, String)>,
}

#[derive(Debug, Clone)]
pub struct Policy {
    secs: u64,
    secs_from: String,
    exempt: Vec<String>,
    exempt_from: String,
}

static CLI_SECS: OnceLock<u64> = OnceLock::new();
static CLI_EXEMPT: std::sync::Mutex<Option<Vec<String>>> = std::sync::Mutex::new(None);

pub fn set(secs: u64) {
    let _ = CLI_SECS.set(secs);
}

/// `--cooldown-exempt ''` gives an empty list, which clears the lower layers'.
pub fn add_exempt(list: &str) -> Result<(), String> {
    let names = split(list).map_err(|e| format!("--cooldown-exempt: {e}"))?;
    CLI_EXEMPT.lock().unwrap().get_or_insert_with(Vec::new).extend(names);
    Ok(())
}

/// A name with a space inside would match nothing, so it's an error.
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

/// `CARAVAN_COOLDOWN=` (set but empty) is unset; `CARAVAN_COOLDOWN=0` turns caravan.toml's off.
pub fn current(file: Option<&FilePolicy>) -> Result<Policy, String> {
    let env_secs = env_nonempty("CARAVAN_COOLDOWN").map(|v| parse(&v));
    // set but empty is a list too: it clears caravan.toml's
    let cli_exempt = CLI_EXEMPT.lock().unwrap().clone();
    let env_exempt = match std::env::var("CARAVAN_COOLDOWN_EXEMPT") {
        Ok(v) if cli_exempt.is_none() => Some(split(&v).map_err(|e| format!("CARAVAN_COOLDOWN_EXEMPT: {e}"))?),
        _ => None,
    };
    resolve(CLI_SECS.get().copied(), cli_exempt, env_secs, env_exempt, file)
}

fn resolve(cli_secs: Option<u64>, cli_exempt: Option<Vec<String>>, env_secs: Option<Result<u64, String>>, env_exempt: Option<Vec<String>>, file: Option<&FilePolicy>) -> Result<Policy, String> {
    let (secs, secs_from) = if let Some(s) = cli_secs {
        (s, "--cooldown".to_string())
    } else if let Some(s) = env_secs {
        (s.map_err(|e| format!("CARAVAN_COOLDOWN: {e}"))?, "CARAVAN_COOLDOWN".to_string())
    } else if let Some((s, at)) = file.and_then(|f| f.secs.clone()) {
        (s.map_err(|e| format!("{at}: install.cooldown: {e}"))?, at)
    } else {
        (0, "default".to_string())
    };
    let (exempt, exempt_from) = if let Some(l) = cli_exempt {
        (l, "--cooldown-exempt".to_string())
    } else if let Some(l) = env_exempt {
        (l, "CARAVAN_COOLDOWN_EXEMPT".to_string())
    } else if let Some((l, at)) = file.and_then(|f| f.exempt.clone()) {
        (l, at)
    } else {
        (vec![], "default".to_string())
    };
    Ok(Policy { secs, secs_from, exempt, exempt_from })
}

impl Policy {
    pub fn describe(&self) -> String {
        format!(
            "setting install.cooldown = {} ({}); install.cooldown-exempt = [{}] ({})",
            if self.secs == 0 { "none".to_string() } else { human(self.secs) },
            self.secs_from,
            self.exempt.join(", "),
            self.exempt_from
        )
    }

    pub fn secs(&self) -> u64 {
        self.secs
    }

    pub fn human(&self) -> String {
        human(self.secs)
    }

    pub fn flags(&self) -> Vec<String> {
        if !self.active() {
            return vec![];
        }
        let mut out = vec!["--cooldown".to_string(), self.human()];
        if !self.exempt.is_empty() {
            out.extend(["--cooldown-exempt".to_string(), self.exempt.join(",")]);
        }
        out
    }

    pub fn active(&self) -> bool {
        self.secs > 0
    }

    /// `dist` is None when it isn't known yet, and then only the module's name can exempt it
    pub fn applies(&self, module: &str, dist: Option<&str>) -> bool {
        self.active() && !exempted(&self.exempt, module, dist)
    }

    pub fn too_new(&self, released: u64) -> bool {
        now().saturating_sub(released) < self.secs
    }
}

/// `Plack` covers Plack::Request too, by its dist. Names match exactly: no prefixes or wildcards.
fn exempted(list: &[String], module: &str, dist: Option<&str>) -> bool {
    let dist = dist.filter(|d| !d.is_empty());
    list.iter().any(|m| m == module || dist == Some(m.as_str()))
}

pub fn dist_name(pathname: &str) -> String {
    crate::dist::DistnameInfo::new(&crate::dist::expand_pause_path(pathname)).dist
}

pub fn unknown_date() -> &'static str {
    if METACPAN_DOWN.load(std::sync::atomic::Ordering::Relaxed) {
        "its upload date can't be checked (MetaCPAN can't be reached)"
    } else {
        "its upload date isn't known yet"
    }
}

static MENTIONED: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

pub fn first_mention(module: &str) -> bool {
    let mut m = MENTIONED.lock().unwrap();
    if m.iter().any(|x| x == module) {
        return false;
    }
    m.push(module.to_string());
    true
}

pub fn human(secs: u64) -> String {
    match secs {
        s if s % 86400 == 0 => format!("{}d", s / 86400),
        s if s % 3600 == 0 => format!("{}h", s / 3600),
        s if s % 60 == 0 => format!("{}m", s / 60),
        s => format!("{s}s"),
    }
}

/// CARAVAN_COOLDOWN_NOW (seconds since the epoch) stands in for the clock in tests
fn now() -> u64 {
    if let Some(t) = std::env::var("CARAVAN_COOLDOWN_NOW").ok().and_then(|v| v.parse().ok()) {
        return t;
    }
    crate::clock::now_secs()
}

pub fn parse_date(s: &str) -> Option<u64> {
    let (date, time) = s.split_once('T').unwrap_or((s, "00:00:00"));
    let mut d = date.split('-').map(|x| x.parse::<i64>().ok());
    let (y, m, day) = (d.next()??, d.next()??, d.next()??);
    let mut t = time.trim_end_matches('Z').split(':').map(|x| x.split('.').next().unwrap_or("0").parse::<i64>().ok());
    let (hh, mm, ss) = (t.next().flatten().unwrap_or(0), t.next().flatten().unwrap_or(0), t.next().flatten().unwrap_or(0));
    if !((0..=9999).contains(&y) && (1..=12).contains(&m) && (1..=31).contains(&day) && (0..24).contains(&hh) && (0..60).contains(&mm) && (0..=60).contains(&ss)) {
        return None;
    }
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146097 + doe - 719468;
    u64::try_from(days * 86400 + hh * 3600 + mm * 60 + ss).ok()
}

pub fn age(released: u64) -> String {
    let a = now().saturating_sub(released);
    match a {
        a if a >= 2 * 86400 => format!("{} days", a / 86400),
        a if a >= 2 * 3600 => format!("{} hours", a / 3600),
        a => format!("{} minutes", a / 60),
    }
}

/// With CARAVAN_TEST_WEB=DIR, `DIR/<host>/<path>` stands in for `url`, the query dropped
pub(crate) fn web(url: &str) -> String {
    match (std::env::var_os("CARAVAN_TEST_WEB").filter(|d| !d.is_empty()), url.strip_prefix("https://")) {
        (Some(dir), Some(rest)) => crate::http::file_url(&Path::new(&dir).join(rest.split('?').next().unwrap_or(rest))),
        _ => url.to_string(),
    }
}

static METACPAN_DOWN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// None for a 404, and for the rest of the run once it couldn't be reached (offline, each
/// request would wait out its retries)
fn metacpan_get(http: &Http, url: &str) -> Option<String> {
    use std::sync::atomic::Ordering;
    if METACPAN_DOWN.load(Ordering::Relaxed) {
        return None;
    }
    // mirror-only with a DarkPAN, or --cached: its release names stay off MetaCPAN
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

const METACPAN_FILES: &str = "https://cpan.metacpan.org";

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

/// Releases MetaCPAN answered without a date this run: not asked again
static UNDATED: std::sync::Mutex<Option<std::collections::HashSet<String>>> = std::sync::Mutex::new(None);

fn fetch_release(http: &Http, cache_dir: &Path, pathname: &str) -> Option<u64> {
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

/// Up to 8 requests at a time, not one search: the CDN in front of MetaCPAN caches a release's
/// answer (~20ms) but never a search's (~200ms).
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

fn store_release(cache_dir: &Path, pathname: &str, r: &serde_json::Value) -> Option<u64> {
    let t = parse_date(r["date"].as_str()?)?;
    remember(cache_dir, pathname, t);
    Some(t)
}

#[derive(Clone, Debug, PartialEq)]
pub struct DevRelease {
    /// as `caravan update Foo@VERSION` takes it: 1.0053, 2.005_002
    pub version: String,
    /// as the release names it: 1.0053-TRIAL, 2.005_002
    pub shown: String,
    pub date: Option<u64>,
}

/// By dist, the newest with maturity "developer" (TRIAL, underscore versions). None when the
/// source policy keeps MetaCPAN out or a search got no answer.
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

/// MetaCPAN's date, else, for a `public` release, its CHECKSUMS date. None when neither knows it.
pub fn release_date(http: &Http, cache_dir: &Path, pathname: &str, public: bool) -> Option<u64> {
    if let Some(t) = std::fs::read_to_string(cache_file(cache_dir, pathname)).ok().and_then(|s| s.trim().parse().ok()) {
        return Some(t);
    }
    fetch_release(http, cache_dir, pathname).or_else(|| public.then(|| checksums_date(http, cache_dir, pathname)).flatten())
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Listed {
    /// the last second of its `mtime` day (UTC)
    pub date: Option<u64>,
    pub sha256: Option<String>,
    /// its directory, A/AU/AUTHOR (`cpan_path`)
    pub dir: Option<String>,
}

type Dates = std::collections::HashMap<String, Listed>;
type DirCell = std::sync::Arc<OnceLock<Option<Dates>>>;
/// One cell a directory, so releases dated at once wait for one request rather than each making
/// its own.
static CHECKSUMS: std::sync::Mutex<Option<std::collections::HashMap<String, DirCell>>> = std::sync::Mutex::new(None);

static CPAN_DOWN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// By its author directory's CHECKSUMS: the end of its `mtime` day (UTC)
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
    let Some(t) = dates.get(file).and_then(|l| l.date) else {
        // PAUSE lists an upload the moment it's made, so one missing from the file isn't new (deleted
        // from CPAN, still on BackPAN): no date to cache, but not held back
        crate::trace::mark(|| format!("{pathname}: not in {dir}/CHECKSUMS, so not a new upload"));
        return Some(NOT_NEW);
    };
    crate::trace::mark(|| format!("{pathname}: dated by {dir}/CHECKSUMS, as MetaCPAN gave no date"));
    remember(cache_dir, pathname, t);
    Some(t)
}

/// For a release its author's CHECKSUMS doesn't list: older than any cooldown
pub const NOT_NEW: u64 = 0;

/// None when it couldn't be read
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

/// By file name. The file is a Perl hash literal, usually inside a PGP clear-signature, which is
/// skipped (`pause::verify` checks it). It's read here, never run.
pub(crate) fn parse_checksums(text: &str) -> Option<Dates> {
    let mut dates = Dates::new();
    let start = text.find("$cksum")?;
    let mut p = PerlLit { s: &text.as_bytes()[start + "$cksum".len()..], i: 0 };
    if !p.eat(b"=") {
        return None;
    }
    let Some(Lit::Hash(files)) = p.value(0) else { return None };
    for (file, v) in files {
        let Lit::Hash(fields) = v else { continue };
        let field = |name: &str| fields.iter().rev().find(|(k, _)| k == name).and_then(|(_, v)| if let Lit::Str(s) = v { Some(s.as_str()) } else { None });
        let listed = Listed { date: field("mtime").and_then(end_of_day), sha256: field("sha256").map(String::from), dir: field("cpan_path").map(String::from) };
        dates.insert(file, listed);
    }
    Some(dates)
}

fn end_of_day(date: &str) -> Option<u64> {
    let b = date.as_bytes();
    if !(b.len() == 10 && b[4] == b'-' && b[7] == b'-' && b.iter().enumerate().all(|(i, c)| i == 4 || i == 7 || c.is_ascii_digit())) {
        return None;
    }
    let (m, d): (u32, u32) = (date[5..7].parse().ok()?, date[8..10].parse().ok()?);
    ((1..=12).contains(&m) && (1..=31).contains(&d)).then(|| parse_date(date)).flatten().map(|t| t + 86399)
}

enum Lit {
    Str(String),
    Hash(Vec<(String, Lit)>),
}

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

    /// None for anything else (code, nesting deeper than CHECKSUMS has)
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

/// MetaDB's history lists every release, BackPAN's too; MetaCPAN's download_url (CPAN releases
/// only) is asked when the history can't be had.
pub fn older_release(policy: &Policy, http: &Http, cache_dir: &Path, package: &str, range: Option<&str>, below: &str) -> Option<Found> {
    older_release_where(http, cache_dir, package, range, below, &|f| release_date(http, cache_dir, f, true).is_some_and(|t| !policy.too_new(t)))
}

/// `ok` is given the pathname. The 12 newest candidates are tried.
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

/// None when the history can't be had, or lists no release at all (an empty answer isn't
/// evidence there's none)
pub fn any_release_in_range(http: &Http, package: &str, range: Option<&str>) -> Option<bool> {
    let all = history_in_range(http, package, None).filter(|all| !all.is_empty())?;
    let req = range_requirement(range);
    Some(all.iter().any(|(v, _, _)| req.accepts(v)))
}

fn range_requirement(range: Option<&str>) -> crate::requirements::Requirement {
    let req = range.filter(|r| !r.is_empty() && *r != "0").map(|r| if r.trim_start().starts_with(|c: char| c.is_ascii_digit() || c == 'v') { format!(">= {}", r.trim()) } else { r.to_string() });
    crate::requirements::Requirement::parse(req.as_deref().unwrap_or("0")).unwrap_or_default()
}

/// Newest first: (version, as written, pathname). None when the history can't be had.
fn history_in_range(http: &Http, package: &str, range: Option<&str>) -> Option<Vec<(crate::version::Version, String, String)>> {
    use crate::version::Version;
    let req = range_requirement(range);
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

#[cfg(test)]
mod tests {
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
    fn date_out_of_range() {
        for d in ["9223372036854775807-01-01", "23222222222222024-02-29T12:30:56Z", "2024-13-01", "2024-00-10", "2024-01-32", "2024-01-01T24:00:00", "2024-01-01T00:99:00"] {
            assert_eq!(parse_date(d), None, "{d}");
        }
        assert_eq!(parse_date("9999-12-31T23:59:60"), Some(253402300800));
    }

    #[test]
    fn policy_layers() {
        let v = |l: &[&str]| Some(l.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        let file = FilePolicy { secs: Some((Ok(3 * 86400), "caravan.toml:2".into())), exempt: Some((vec!["Internal".into()], "caravan.toml:3".into())) };
        let p = resolve(None, None, None, None, Some(&file)).unwrap();
        assert_eq!((p.secs, p.exempt.clone()), (3 * 86400, vec!["Internal".to_string()]));
        assert_eq!((p.secs_from.as_str(), p.exempt_from.as_str()), ("caravan.toml:2", "caravan.toml:3"));
        let p = resolve(None, v(&["Foo"]), None, None, Some(&file)).unwrap();
        assert_eq!((p.secs, p.exempt.clone()), (3 * 86400, vec!["Foo".to_string()]));
        let p = resolve(None, None, Some(Ok(86400)), None, Some(&file)).unwrap();
        assert_eq!((p.secs, p.exempt.clone()), (86400, vec!["Internal".to_string()]));
        assert_eq!((p.secs_from.as_str(), p.exempt_from.as_str()), ("CARAVAN_COOLDOWN", "caravan.toml:3"));
        let p = resolve(Some(86400), v(&["Bar"]), None, v(&["Foo"]), Some(&file)).unwrap();
        assert_eq!((p.exempt.clone(), p.exempt_from.as_str()), (vec!["Bar".to_string()], "--cooldown-exempt"));
        let p = resolve(None, None, None, v(&["Foo"]), Some(&file)).unwrap();
        assert_eq!(p.exempt, vec!["Foo".to_string()]);
        let p = resolve(None, None, None, v(&[]), Some(&file)).unwrap();
        assert!(p.exempt.is_empty());
        assert_eq!(p.exempt_from, "CARAVAN_COOLDOWN_EXEMPT");
        let p = resolve(None, v(&[]), None, v(&["Foo"]), Some(&file)).unwrap();
        assert!(p.exempt.is_empty());
        let bad = FilePolicy { secs: Some((parse("9d"), "caravan.toml:2".into())), exempt: None };
        assert_eq!(resolve(None, None, None, None, Some(&bad)).unwrap_err(), "caravan.toml:2: install.cooldown: cooldown '9d' can't be more than 7d");
        assert_eq!(resolve(None, None, Some(parse("garbage")), None, Some(&file)).unwrap_err(), "CARAVAN_COOLDOWN: bad cooldown 'garbage': use 7d, 12h, 30m or 90s");
        assert_eq!(resolve(Some(86400), None, Some(parse("garbage")), None, Some(&bad)).unwrap().secs, 86400);
        assert_eq!(resolve(None, None, Some(Ok(0)), None, Some(&bad)).unwrap().secs, 0);
        let p = resolve(None, None, None, None, None).unwrap();
        assert_eq!((p.secs, p.secs_from.as_str(), p.exempt_from.as_str()), (0, "default", "default"));
    }

    #[test]
    fn exemptions_match_module_or_dist() {
        let list = vec!["Plack".to_string(), "Plack-Middleware-Foo".to_string(), "My::Internal".to_string()];
        assert!(exempted(&list, "Plack", None));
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
        assert_eq!(d.get("Plack-1.0051.tar.gz").and_then(|l| l.date), end_of_day("2024-01-05"));
        assert_eq!(d.get("It's-0.01.tar.gz").and_then(|l| l.date), end_of_day("2001-02-03"));
        assert_eq!((d.len(), d.values().filter(|l| l.date.is_some()).count()), (5, 3), "{d:?}");
        let d = parse_checksums("$cksum = {'Foo-1.0.tar.gz'=>{'mtime'=>'2019-05-06'}};").unwrap();
        assert_eq!(d.get("Foo-1.0.tar.gz").and_then(|l| l.date), end_of_day("2019-05-06"));
        for bad in ["$cksum = do { system 'x' };", "$cksum = { 'Foo-1.0.tar.gz' => { 'mtime' => '2019-05-06'", "", "<html>404</html>"] {
            assert!(parse_checksums(bad).is_none(), "{bad}");
        }
    }
}
