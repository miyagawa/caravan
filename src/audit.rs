//! `caravan audit`: cpanfile.snapshot's dists against the CPAN Security Group's advisories.
//! The live feed has new CVEs first; only the release file has fixed_versions and the advisories
//! against C libraries a dist bundles.
//! A dist is affected as CPAN::Audit decides, but the snapshot's version itself is checked, not the
//! releases the data lists, so an open range still catches a release newer than the data.

use crate::version::{is_lax, Version};
use anyhow::{anyhow, Result};
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};

const RELEASE_URL: &str = "https://github.com/briandfoy/cpan-security-advisory/releases/latest/download/cpan-security-advisory.json";
const LIVE_URL: &str = "https://cpanmetadb.plackperl.org/cpansa/cpansa.json";

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Fetch {
    Refresh,
    /// no network; a feed not cached yet is left out without a warning (Data::missing names it)
    CachedOnly,
}

/// The checks commands other than `caravan audit` make on the side
pub fn passive_enabled() -> bool {
    std::env::var_os("CARAVAN_NO_AUDIT").is_none_or(|v| v.is_empty() || v == "0")
}

#[derive(Clone, Debug)]
pub struct Advisory {
    /// the CPANSA id, or the CVE id while there's none yet
    pub id: String,
    pub dist: String,
    pub cves: Vec<String>,
    pub severity: Option<String>,
    pub description: String,
    pub reported: Option<String>,
    pub affected: Vec<String>,
    pub fixed: Vec<String>,
    pub references: Vec<String>,
    pub source: &'static str,
}

impl Advisory {
    /// 0 for critical up to 3 for low; 4 for none or one Caravan doesn't know
    fn rank(&self) -> usize {
        severity_rank(self.severity.as_deref())
    }

    fn severity_label(&self) -> String {
        if self.rank() < 4 { self.severity.as_deref().unwrap_or_default().to_ascii_lowercase() } else { "unrated".into() }
    }

    pub fn affects(&self, version: &str) -> bool {
        includes(&self.affected, version) && !includes(&self.fixed, version)
    }

    /// As far as the advisory says: its affected range is open above and no fixed range is given
    pub fn unfixed(&self) -> bool {
        self.affects("999999999")
    }

    fn summary(&self) -> String {
        let line = self.description.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("");
        if line.chars().count() <= 110 {
            return line.to_string();
        }
        let cut: String = line.chars().take(110).collect();
        format!("{}...", cut.rsplit_once(' ').map_or(cut.as_str(), |(a, _)| a).trim_end_matches([',', ';', ':']))
    }

    fn to_json(&self) -> Value {
        json!({
            "id": self.id, "cves": self.cves, "severity": self.severity, "reported": self.reported,
            "description": self.description, "affected_versions": self.affected,
            "fixed_versions": self.fixed, "references": self.references, "source": self.source,
        })
    }
}

fn strs(v: &Value) -> Vec<String> {
    match v {
        Value::Array(a) => a.iter().filter_map(|x| x.as_str().map(String::from)).collect(),
        Value::String(s) => vec![s.clone()],
        _ => vec![],
    }
}

fn opt(v: &Value) -> Option<String> {
    v.as_str().filter(|s| !s.is_empty()).map(String::from)
}

/// The release file: {"dists": {DIST: {"advisories": [...]}}}
pub fn from_release(v: &Value) -> Vec<Advisory> {
    let mut out = vec![];
    for (dist, d) in v["dists"].as_object().into_iter().flatten() {
        for a in d["advisories"].as_array().into_iter().flatten() {
            let Some(id) = opt(&a["id"]) else { continue };
            out.push(Advisory {
                id,
                dist: dist.clone(),
                cves: strs(&a["cves"]),
                severity: opt(&a["severity"]),
                description: a["description"].as_str().unwrap_or_default().to_string(),
                reported: opt(&a["reported"]),
                affected: strs(&a["affected_versions"]),
                fixed: strs(&a["fixed_versions"]),
                references: strs(&a["references"]),
                source: "release",
            });
        }
    }
    out
}

/// The live feed: {DIST: [...]}
pub fn from_live(v: &Value) -> Vec<Advisory> {
    let mut out = vec![];
    for (dist, list) in v.as_object().into_iter().flatten() {
        for a in list.as_array().into_iter().flatten() {
            let Some(id) = opt(&a["cpansa_id"]).or_else(|| opt(&a["cve_id"])) else { continue };
            let mut cves = strs(&a["cves"]);
            if let Some(c) = opt(&a["cve_id"]).filter(|c| !cves.contains(c)) {
                cves.push(c);
            }
            out.push(Advisory {
                id,
                dist: dist.clone(),
                cves,
                severity: opt(&a["severity"]),
                description: a["description"].as_str().or(a["title"].as_str()).unwrap_or_default().to_string(),
                reported: opt(&a["reported"]),
                affected: strs(&a["affected_versions"]),
                fixed: vec![],
                references: strs(&a["references"]),
                source: "live",
            });
        }
    }
    out
}

/// The live feed wins. It has no fixed versions: a live advisory takes the release file's when both
/// give the same affected versions.
pub fn merge(release: Vec<Advisory>, live: Vec<Advisory>) -> Vec<Advisory> {
    let ids: HashSet<String> = live.iter().map(|a| a.id.clone()).collect();
    let cves: HashSet<(String, String)> = live.iter().flat_map(|a| a.cves.iter().map(|c| (a.dist.clone(), c.clone()))).collect();
    let mut out = live;
    // the release file's CVEs for the same id stay: caravan.toml may name the advisory by one
    for a in out.iter_mut() {
        for c in release.iter().filter(|r| r.id == a.id).flat_map(|r| &r.cves) {
            if !a.cves.contains(c) {
                a.cves.push(c.clone());
            }
        }
    }
    for a in out.iter_mut().filter(|a| a.fixed.is_empty()) {
        let same = |r: &&Advisory| r.id == a.id || r.dist == a.dist && r.cves.iter().any(|c| a.cves.contains(c));
        if let Some(r) = release.iter().filter(same).find(|r| r.affected == a.affected) {
            a.fixed = r.fixed.clone();
        }
    }
    out.extend(release.into_iter().filter(|a| !ids.contains(&a.id) && !a.cves.iter().any(|c| cves.contains(&(a.dist.clone(), c.clone())))));
    out
}

/// As version->parse: a dotted version may end in a bare `_` (`v0.1.5_`, which old PDF-API2
/// releases have), which is_lax refuses
fn parse(s: &str) -> Option<Version> {
    let s = s.trim_start();
    let end = s.find(|c: char| c.is_whitespace() || matches!(c, ';' | '{' | '}')).unwrap_or(s.len());
    let (core, tail) = s.split_at(end);
    if !(tail.trim().is_empty() || tail.starts_with([';', '{', '}'])) {
        return None;
    }
    let dotted_bare_alpha = |c: &str| {
        c.strip_suffix('_').is_some_and(|c| !c.contains('_') && (c.starts_with('v') && c.contains('.') || c.matches('.').count() >= 2) && is_lax(c))
    };
    if !core.is_empty() && (is_lax(core) || dotted_bare_alpha(core)) { Version::parse(core) } else { None }
}

/// CPAN::Audit::Version::in_range, with `=` for `==` as well
pub fn in_range(version: &str, range: &str) -> bool {
    let Some(v) = parse(version) else { return false };
    // split /\s*,\s*/: trailing empty fields go, a leading or middle one stays (and matches nothing)
    let parts: Vec<&str> = range.split(',').collect();
    let last = parts.len() - 1;
    let mut ands: Vec<&str> = parts
        .iter()
        .enumerate()
        .map(|(i, p)| {
            let p = if i > 0 { p.trim_start() } else { p };
            if i < last { p.trim_end() } else { p }
        })
        .collect();
    while ands.last().is_some_and(|s| s.is_empty()) {
        ands.pop();
    }
    for and in &ands {
        // ^(<=|<|>=|>|==|!=)?\s*([^\s]+)$
        let (op, rest) = ["<=", "<", ">=", ">", "==", "!=", "="]
            .iter()
            .find_map(|op| and.strip_prefix(op).map(|r| (*op, r)))
            .unwrap_or((">=", and));
        let rest = rest.trim_start();
        if rest.is_empty() || rest.chars().any(char::is_whitespace) {
            return false;
        }
        let Some(rv) = parse(rest) else { return false };
        let ok = match op {
            "<" => v < rv,
            "<=" => v <= rv,
            ">" => v > rv,
            ">=" => v >= rv,
            "!=" => v != rv,
            _ => v == rv,
        };
        if !ok {
            return false;
        }
    }
    true
}

/// CPAN::Audit::Query::_includes: any of the ranges includes the version
pub fn includes(ranges: &[String], version: &str) -> bool {
    ranges.iter().any(|r| in_range(version, r))
}

fn load(http: &crate::http::Http, url: &str, file: &Path, fetch: Fetch, what: &str) -> Result<Value> {
    // kept for when a download comes back empty or cut short: a bad file in its place would leave
    // every later run without the feed
    let cached = || crate::paths::read_json(file);
    let before = if fetch == Fetch::Refresh { cached() } else { None };
    if fetch == Fetch::Refresh {
        match http.mirror(url, file) {
            Ok(true) => {}
            Ok(false) => eprintln!("! {url}: not found"),
            Err(e) => eprintln!("! Can't fetch {what} ({url}): {e:#}"),
        }
    }
    let text = std::fs::read_to_string(file).map_err(|_| Missing(format!("No {what} yet{}", if fetch == Fetch::CachedOnly { " (run `caravan audit` once without --offline to fetch it)" } else { "" })))?;
    match serde_json::from_str(&text) {
        Ok(v) => Ok(v),
        Err(e) => {
            // the server's validators are for the bad download: the next run fetches it whole
            crate::http::forget_validators(file);
            match before {
                Some(v) => {
                    eprintln!("! {url}: the download isn't JSON ({e}); using the copy fetched before");
                    let _ = crate::atomic::write_atomic(file, v.to_string(), false);
                    Ok(v)
                }
                None => {
                    let _ = std::fs::remove_file(file);
                    Err(anyhow!("{}: {e}", file.display()))
                }
            }
        }
    }
}

#[derive(Debug)]
struct Missing(String);

impl std::fmt::Display for Missing {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Missing {}

#[derive(Clone, Debug)]
pub struct Ack {
    pub id: String,
    pub reason: String,
    /// "YYYY-MM-DD" (UTC): reported again from this date on
    pub until: Option<String>,
    pub at: String,
}

impl Ack {
    /// By CVE too, so an entry written as one still matches once the advisory has a CPANSA id
    pub fn names(&self, a: &Advisory) -> bool {
        self.id == a.id || a.cves.contains(&self.id)
    }
}

#[derive(Default)]
pub struct Data {
    pub advisories: BTreeMap<String, Vec<Advisory>>,
    pub release_date: Option<String>,
    pub live_newest: Option<String>,
    pub missing: Vec<String>,
    /// a feed couldn't be read: stale acknowledgements aren't warned about
    pub partial: bool,
    pub acks: Vec<Ack>,
    /// "YYYY-MM-DD", UTC: what `until` is compared with
    pub today: String,
}

pub fn today_utc() -> String {
    crate::clock::ymd(crate::clock::now_secs())
}

pub fn load_data(cache: &Path, fetch: Fetch, toml: Option<&crate::caravan_toml::Config>) -> Result<Data> {
    let mut data = load_feeds(cache, fetch)?;
    data.acks = toml.map(|c| c.audit_ignore.iter().map(|i| Ack { id: i.id.clone(), reason: i.reason.clone(), until: i.until.clone(), at: c.at(i.line) }).collect()).unwrap_or_default();
    data.today = today_utc();
    Ok(data)
}

fn load_feeds(cache: &Path, fetch: Fetch) -> Result<Data> {
    // --cached is offline. Mirror-only fetches the feeds: they send no package names
    let fetch = if crate::sources::allowed(crate::sources::Service::Cpansa) { fetch } else { Fetch::CachedOnly };
    let http = crate::http::Http::new();
    let dir = cache.join("audit");
    let rel_url = std::env::var("CARAVAN_AUDIT_RELEASE_URL").unwrap_or_else(|_| RELEASE_URL.into());
    let live_url = std::env::var("CARAVAN_AUDIT_FEED_URL").unwrap_or_else(|_| LIVE_URL.into());
    let (rel, live) = std::thread::scope(|s| {
        let rel = s.spawn(|| load(&http, &rel_url, &dir.join("cpan-security-advisory.json"), fetch, "advisory release file"));
        let live = load(&http, &live_url, &dir.join("cpansa-feed.json"), fetch, "live advisory feed");
        (rel.join().unwrap_or_else(|_| Err(anyhow!("fetching the advisory release file failed"))), live)
    });
    if rel.is_err() && live.is_err() {
        if fetch == Fetch::CachedOnly {
            return Err(anyhow!("No advisory data cached yet: run `caravan audit` once without --offline\n"));
        }
        return Err(anyhow!("Can't get the advisory data\n"));
    }
    let mut missing = vec![];
    for e in [rel.as_ref().err(), live.as_ref().err()].into_iter().flatten() {
        if let Some(m) = e.downcast_ref::<Missing>().filter(|_| fetch == Fetch::CachedOnly) {
            missing.push(m.0.clone());
            continue;
        }
        eprintln!("! {e:#}: checking with the other source only");
    }
    let partial = rel.is_err() || live.is_err();
    let release_date = rel.as_ref().ok().and_then(|v| opt(&v["meta"]["date"]));
    let release = rel.as_ref().map(from_release).unwrap_or_default();
    let live = live.as_ref().map(from_live).unwrap_or_default();
    let live_newest = live.iter().filter_map(|a| a.reported.clone()).max();
    let mut advisories: BTreeMap<String, Vec<Advisory>> = BTreeMap::new();
    for a in merge(release, live) {
        advisories.entry(a.dist.clone()).or_default().push(a);
    }
    Ok(Data { advisories, release_date, live_newest, missing, partial, ..Data::default() })
}

fn dists(n: usize) -> String {
    if n == 1 { "1 dist in cpanfile.snapshot".into() } else { format!("{n} dists in cpanfile.snapshot") }
}

fn severity_rank(s: Option<&str>) -> usize {
    match s.map(|s| s.to_ascii_lowercase()).as_deref() {
        Some("critical") => 0,
        Some("high") => 1,
        Some("medium" | "moderate") => 2,
        Some("low" | "minor") => 3,
        _ => 4,
    }
}

pub struct Hit<'a> {
    pub dist: String,
    pub version: String,
    pub pathname: String,
    /// most severe first
    pub advisories: Vec<&'a Advisory>,
}

impl Data {
    pub fn affecting(&self, dist: &str, version: &str) -> Vec<&Advisory> {
        let mut found = self.affecting_all(dist, version);
        found.retain(|a| self.acknowledged(a).is_none());
        found
    }

    fn affecting_all(&self, dist: &str, version: &str) -> Vec<&Advisory> {
        let mut found: Vec<&Advisory> = self.advisories.get(dist).into_iter().flatten().filter(|a| a.affects(version)).collect();
        found.sort_by(|a, b| severity_rank(a.severity.as_deref()).cmp(&severity_rank(b.severity.as_deref())).then(b.reported.cmp(&a.reported)).then(a.id.cmp(&b.id)));
        found
    }

    /// Of several in effect, the one that lasts longest (no `until` first)
    pub fn acknowledged(&self, a: &Advisory) -> Option<&Ack> {
        self.acks.iter().filter(|k| k.names(a) && k.until.as_ref().is_none_or(|u| self.today < *u)).max_by_key(|k| (k.until.is_none(), k.until.clone()))
    }

    /// None while another entry for it is in effect
    pub fn expired(&self, a: &Advisory) -> Option<&Ack> {
        if self.acknowledged(a).is_some() {
            return None;
        }
        self.acks.iter().filter(|k| k.names(a) && k.until.as_ref().is_some_and(|u| self.today >= *u)).max_by(|x, y| x.until.cmp(&y.until))
    }

    /// `id` is an advisory id or a CVE, where `*` is any text
    pub fn named_in<'a>(&'a self, snapshot: &crate::snapshot::Snapshot, id: &str) -> Vec<(&'a Advisory, String, String)> {
        let mut out = vec![];
        for d in &snapshot.dists {
            let (dist, version) = dist_version(d);
            if dist.is_empty() {
                continue;
            }
            for a in self.affecting_all(&dist, &version) {
                if id_matches(id, &a.id) || a.cves.iter().any(|c| id_matches(id, c)) {
                    out.push((a, dist.clone(), version.clone()));
                }
            }
        }
        out
    }
}

pub struct Acked<'a> {
    pub dist: String,
    pub version: String,
    pub pathname: String,
    pub advisory: &'a Advisory,
    pub ack: &'a Ack,
}

/// The second list is empty when a feed couldn't be read: the id may be in it
pub fn acknowledged<'a>(data: &'a Data, snapshot: &crate::snapshot::Snapshot) -> (Vec<Acked<'a>>, Vec<&'a Ack>) {
    let mut acked = vec![];
    let mut seen: HashSet<&str> = HashSet::new();
    for d in &snapshot.dists {
        let (dist, version) = dist_version(d);
        if dist.is_empty() || data.acks.is_empty() {
            continue;
        }
        for a in data.affecting_all(&dist, &version) {
            for k in data.acks.iter().filter(|k| k.names(a)) {
                seen.insert(k.id.as_str());
            }
            if let Some(ack) = data.acknowledged(a) {
                acked.push(Acked { dist: dist.clone(), version: version.clone(), pathname: d.pathname.clone(), advisory: a, ack });
            }
        }
    }
    let stale = if data.partial { vec![] } else { data.acks.iter().filter(|k| !seen.contains(k.id.as_str())).collect() };
    (acked, stale)
}

pub fn acknowledged_report(data: &Data, snapshot: &crate::snapshot::Snapshot, ids: bool) -> Option<String> {
    let (acked, stale) = acknowledged(data, snapshot);
    for k in stale {
        eprintln!("! {}: audit.ignore {} matches no advisory affecting cpanfile.snapshot; the entry can go", k.at, k.id);
    }
    if acked.is_empty() {
        return None;
    }
    let n = acked.len();
    let line = format!("{n} advisor{} acknowledged in caravan.toml", if n == 1 { "y" } else { "ies" });
    if !ids {
        return Some(line);
    }
    let ids: Vec<String> = acked.iter().map(|a| format!("{} ({} {})", a.advisory.id, a.dist, a.version)).collect();
    Some(format!("{line}: {}", ids.join(", ")))
}

pub fn id_matches(pattern: &str, id: &str) -> bool {
    let mut parts = pattern.split('*');
    let first = parts.next().unwrap_or_default();
    let Some(mut rest) = id.strip_prefix(first) else { return false };
    let parts: Vec<&str> = parts.collect();
    let Some((last, middle)) = parts.split_last() else { return rest.is_empty() };
    for p in middle {
        match rest.find(p) {
            Some(i) => rest = &rest[i + p.len()..],
            None => return false,
        }
    }
    rest.len() >= last.len() && rest.ends_with(last)
}

pub fn with_acks(old: &str, ids: &[&str], reason: &str, until: Option<&str>) -> String {
    let s = crate::indexes::toml_string;
    let mut text = old.to_string();
    for id in ids {
        text.push_str(if text.is_empty() || text.ends_with("\n\n") { "" } else if text.ends_with('\n') { "\n" } else { "\n\n" });
        text.push_str(&format!("[[audit.ignore]]\nid = {}\nreason = {}\n", s(id), s(reason)));
        if let Some(u) = until {
            text.push_str(&format!("until = {}\n", s(u)));
        }
    }
    text
}

pub fn dist_version(d: &crate::snapshot::SnapshotDist) -> (String, String) {
    let info = d.info();
    (info.dist, info.version)
}

pub fn affected<'a>(data: &'a Data, snapshot: &crate::snapshot::Snapshot) -> (Vec<Hit<'a>>, usize) {
    let mut hits = vec![];
    let mut checked = 0;
    for d in &snapshot.dists {
        let (dist, version) = dist_version(d);
        if dist.is_empty() {
            continue;
        }
        checked += 1;
        let advisories = data.affecting(&dist, &version);
        if !advisories.is_empty() {
            hits.push(Hit { dist, version, pathname: d.pathname.clone(), advisories });
        }
    }
    (hits, checked)
}

/// "12 advisories (2 critical, 4 high, 6 medium)", most severe first
pub fn count(advisories: &[&Advisory]) -> String {
    count_with(advisories, &|_, t| t.to_string())
}

fn count_with(advisories: &[&Advisory], paint: &dyn Fn(usize, &str) -> String) -> String {
    let n = advisories.len();
    let mut by: BTreeMap<usize, (String, usize)> = BTreeMap::new();
    for a in advisories {
        let e = by.entry(a.rank()).or_insert_with(|| (a.severity_label(), 0));
        e.1 += 1;
    }
    let parts: Vec<String> = by.iter().map(|(r, (s, k))| paint(*r, &format!("{k} {s}"))).collect();
    format!("{n} advisor{} ({})", if n == 1 { "y" } else { "ies" }, parts.join(", "))
}

struct Paint(bool);

impl Paint {
    fn sgr(&self, code: &str, t: &str) -> String {
        if self.0 { format!("\x1b[{code}m{t}\x1b[0m") } else { t.to_string() }
    }

    fn severity(&self, rank: usize, t: &str) -> String {
        match rank {
            0 => self.sgr("1;31", t),
            1 => self.sgr("31", t),
            2 => self.sgr("33", t),
            _ => t.to_string(),
        }
    }

    fn bold(&self, t: &str) -> String {
        self.sgr("1", t)
    }

    fn dim(&self, t: &str) -> String {
        self.sgr("2", t)
    }
}

/// Ok(true) when a dist is affected
pub fn run(snapshot: &crate::snapshot::Snapshot, data: &Data, archives: Option<&Archives>, json_out: bool, short: bool) -> Result<bool> {
    let forged = archives.is_some_and(|a| !a.failed.is_empty());
    for m in &data.missing {
        eprintln!("! {m}: checking with the other source only");
    }
    let (hits, checked) = affected(data, snapshot);
    let hits: Vec<(String, String, String, Vec<&Advisory>)> = hits.into_iter().map(|h| (h.dist, h.version, h.pathname, h.advisories)).collect();
    let sources = json!({"release_file": data.release_date, "live_feed_newest": data.live_newest});
    if json_out {
        let adv_json = |a: &Advisory| {
            let mut v = a.to_json();
            if let Some(k) = data.expired(a) {
                v["acknowledgement_expired"] = json!(k.until);
            }
            v
        };
        let dists: Vec<Value> = hits.iter().map(|(dist, ver, path, adv)| json!({"dist": dist, "version": ver, "pathname": path, "advisories": adv.iter().map(|a| adv_json(a)).collect::<Vec<_>>()})).collect();
        let (acked, stale) = acknowledged(data, snapshot);
        for k in stale {
            eprintln!("! {}: audit.ignore {} matches no advisory affecting cpanfile.snapshot; the entry can go", k.at, k.id);
        }
        let acked: Vec<Value> = acked.iter().map(|a| json!({"id": a.advisory.id, "dist": a.dist, "version": a.version, "pathname": a.pathname, "reason": a.ack.reason, "until": a.ack.until})).collect();
        let mut out = json!({"checked": checked, "affected": dists, "acknowledged": acked, "sources": sources});
        if let Some(a) = archives {
            out["archives"] = a.to_json();
        }
        println!("{}", serde_json::to_string_pretty(&out)?);
        return Ok(!hits.is_empty() || forged);
    }
    let paint = Paint(crate::event::color_ok(std::io::IsTerminal::is_terminal(&std::io::stdout())));
    let mut hits = hits;
    for h in &mut hits {
        h.3.sort_by(|a, b| a.rank().cmp(&b.rank()).then_with(|| b.reported.cmp(&a.reported)).then_with(|| a.id.cmp(&b.id)));
    }
    hits.sort_by(|a, b| a.3.first().map(|x| x.rank()).cmp(&b.3.first().map(|x| x.rank())).then_with(|| a.0.cmp(&b.0)));
    let n: usize = hits.iter().map(|h| h.3.len()).sum();
    let acked = acknowledged_report(data, snapshot, !short);
    if hits.is_empty() {
        println!("No {} advisories for the {}", if acked.is_some() { "open" } else { "known" }, dists(checked));
    } else {
        println!("{n} advisor{} for {} of the {}{}", if n == 1 { "y" } else { "ies" }, hits.len(), dists(checked), if short { ":" } else { "" });
    }
    if let Some(l) = acked {
        println!("{l}");
    }
    let heading = |dist: &str, ver: &str, adv: &[&Advisory]| format!("{}: {}", paint.bold(&format!("{dist} {ver}")), count_with(adv, &|r, t| paint.severity(r, t)));
    for (i, (dist, ver, _, adv)) in hits.iter().enumerate() {
        if !short || i == 0 {
            println!();
        }
        if short {
            println!("- {}", heading(dist, ver, adv));
            continue;
        }
        println!("{}", heading(dist, ver, adv));
        for a in adv {
            let cves = if a.cves.is_empty() { String::new() } else { format!(" ({})", a.cves.join(", ")) };
            let badge = paint.severity(a.rank(), &format!("[{}]", a.severity_label()));
            println!("- {badge} {}{cves}{}", a.id, a.reported.as_ref().map(|r| format!(", reported {r}")).unwrap_or_default());
            println!("  {}", a.summary());
            let fixed = if a.fixed.is_empty() { String::new() } else { format!("; fixed: {}", a.fixed.join(" or ")) };
            println!("  affected: {}{fixed}", a.affected.join(" or "));
            // no reference URL: an advisory's first one is often a source file, and its IDs
            // find it; --json has them all
            if let Some(k) = data.expired(a) {
                println!("  its acknowledgement in caravan.toml expired on {}", k.until.as_deref().unwrap_or_default());
            }
        }
    }
    let mut src = vec![];
    if let Some(d) = &data.release_date {
        src.push(format!("release file of {d}"));
    }
    if let Some(d) = &data.live_newest {
        src.push(format!("live feed to {d}"));
    }
    if !src.is_empty() {
        if !hits.is_empty() {
            println!();
        }
        println!("{}", paint.dim(&format!("(CPAN Security Group advisories: {})", src.join(", "))));
    }
    if let Some(a) = archives {
        a.print();
    }
    Ok(!hits.is_empty() || forged)
}

#[derive(Default)]
pub struct Archives {
    pub signed: usize,
    pub unchecked: Vec<(String, String)>,
    /// another hash than PAUSE's, or no signature that says it's right
    pub failed: Vec<(String, String)>,
}

impl Archives {
    fn to_json(&self) -> Value {
        let why = |l: &[(String, String)]| l.iter().map(|(p, w)| json!({"pathname": p, "reason": w})).collect::<Vec<_>>();
        json!({"signed": self.signed, "unchecked": why(&self.unchecked), "failed": why(&self.failed)})
    }

    fn print(&self) {
        const SHOWN: usize = 10;
        let archives = |n: usize| if n == 1 { "1 archive".to_string() } else { format!("{n} archives") };
        let total = self.signed + self.unchecked.len() + self.failed.len();
        if total == 0 {
            return;
        }
        println!("{} of the {} in cpanfile.snapshot.sha256 {} PAUSE's signed CHECKSUMS", self.signed, archives(total), if self.signed == 1 { "matches" } else { "match" });
        if !self.unchecked.is_empty() {
            println!("{} not checked:", archives(self.unchecked.len()));
            self.unchecked.iter().take(SHOWN).for_each(|(p, w)| println!("  {p}: {w}"));
            if self.unchecked.len() > SHOWN {
                println!("  and {} more (--json lists them)", self.unchecked.len() - SHOWN);
            }
        }
        if !self.failed.is_empty() {
            println!("{} FAILED the check:", archives(self.failed.len()));
            self.failed.iter().for_each(|(p, w)| println!("  {p}: {w}"));
            print!("{}", self.failed.iter().map(|(_, w)| crate::pause::key_note(w)).find(|n| !n.is_empty()).unwrap_or_default());
        }
    }
}

/// tests/audit-diff compares these with CPAN::Audit's
pub fn debug_match(file: &PathBuf) -> Result<()> {
    let v: Value = serde_json::from_str(&std::fs::read_to_string(file)?)?;
    let mut by_dist: BTreeMap<String, Vec<Advisory>> = BTreeMap::new();
    for a in from_release(&v) {
        by_dist.entry(a.dist.clone()).or_default().push(a);
    }
    for (dist, advs) in &by_dist {
        for x in v["dists"][dist]["versions"].as_array().into_iter().flatten() {
            // a few are JSON numbers, or null (which affects nothing, as undef in CPAN::Audit)
            let ver = match &x["version"] {
                Value::String(s) => s.clone(),
                Value::Number(n) => n.to_string(),
                _ => {
                    println!("{dist}\t\t");
                    continue;
                }
            };
            let ver = ver.as_str();
            let mut ids: Vec<&str> = advs.iter().filter(|a| a.affects(ver)).map(|a| a.id.as_str()).collect();
            ids.sort();
            println!("{dist}\t{ver}\t{}", ids.join(","));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ranges_as_cpan_audit_reads_them() {
        assert!(in_range("1.0030", "<1.0034"));
        assert!(!in_range("1.0034", "<1.0034"));
        assert!(in_range("1.5", ">=1.0,<2"));
        assert!(in_range("1.5", ">= 1.0 , < 2"));
        assert!(!in_range("2.0", ">=1.0,<2"));
        assert!(in_range("1.0", "1.0"), "a bare version is >=");
        assert!(in_range("2.0", "1.0"));
        assert!(in_range("0.9.13", "==0.9.13"));
        assert!(!in_range("0.9.13", "==0.9.13,==0.9.13.2"), "commas are AND");
        assert!(in_range("5.16.1", "=5.16.1"), "the live feed's =");
        assert!(in_range("v0.5.2", "<=v0.5.2"));
        assert!(!in_range("1.0", "<1 .0"), "whitespace inside a version: no match");
        assert!(!in_range("1.0", "~1.0"));
        assert!(!in_range("junk", "<2"));
        assert!(in_range("v0.1.5_", "<v0.2"), "a dotted version's bare _, as version->parse takes it");
        assert!(!in_range("1.2_", "<2"), "but not a decimal one's");
        assert!(!in_range("1.0-TRIAL", "<2"));
        assert!(in_range("1.0", "<2;"));
        assert!(in_range("1.0", ">0,"), "a trailing comma is dropped");
        assert!(!in_range("1.0", ",>0"), "a leading empty field matches nothing");
        let a = Advisory {
            id: "X".into(),
            dist: "Foo".into(),
            cves: vec![],
            severity: None,
            description: String::new(),
            reported: None,
            affected: vec!["<1.5".into(), ">=2.0,<2.3".into()],
            fixed: vec![">=1.2,<1.5".into()],
            references: vec![],
            source: "release",
        };
        assert!(a.affects("1.1") && !a.affects("1.3") && a.affects("2.1") && !a.affects("2.3"));
    }

    #[test]
    fn live_feed_wins_and_fills_in() {
        let adv = |id: &str, cve: &str, src: &'static str| Advisory {
            id: id.into(),
            dist: "Foo".into(),
            cves: if cve.is_empty() { vec![] } else { vec![cve.into()] },
            severity: None,
            description: String::new(),
            reported: None,
            affected: vec![],
            fixed: vec![],
            references: vec![],
            source: src,
        };
        let release = vec![adv("CPANSA-Foo-1", "CVE-1", "release"), adv("CPANSA-Foo-2-lib", "CVE-2", "release"), adv("CPANSA-Foo-3", "", "release")];
        let live = vec![adv("CPANSA-Foo-1", "CVE-1", "live"), adv("CPANSA-Foo-2", "CVE-2", "live"), adv("CVE-4", "CVE-4", "live")];
        let m: Vec<(String, &str)> = merge(release, live).into_iter().map(|a| (a.id, a.source)).collect();
        assert_eq!(m, vec![("CPANSA-Foo-1".into(), "live"), ("CPANSA-Foo-2".into(), "live"), ("CVE-4".into(), "live"), ("CPANSA-Foo-3".into(), "release")]);
    }

    #[test]
    fn live_advisory_takes_the_release_files_fixed_versions() {
        let adv = |id: &str, affected: &str, fixed: &[&str], src: &'static str| Advisory {
            id: id.into(),
            dist: "Foo".into(),
            cves: vec![format!("CVE-{id}")],
            severity: None,
            description: String::new(),
            reported: None,
            affected: vec![affected.into()],
            fixed: fixed.iter().map(|s| s.to_string()).collect(),
            references: vec![],
            source: src,
        };
        let release = vec![adv("1", "<1.5", &[">=1.5"], "release"), adv("2", "<2.0", &[">=2.0"], "release")];
        // 2's affected range changed since the release file: its fixed versions may not hold
        let live = vec![adv("1", "<1.5", &[], "live"), adv("2", "<2.1", &[], "live")];
        let m = merge(release, live);
        assert_eq!(m[0].fixed, vec![">=1.5".to_string()]);
        assert!(m[1].fixed.is_empty());
        assert!(m[1].affects("2.0"));
    }

    #[test]
    fn severity_labels_and_counts() {
        let adv = |sev: Option<&str>| Advisory {
            id: "X".into(),
            dist: "Foo".into(),
            cves: vec![],
            severity: sev.map(String::from),
            description: String::new(),
            reported: None,
            affected: vec!["<2".into()],
            fixed: vec![],
            references: vec![],
            source: "release",
        };
        let (a, b, c) = (adv(Some("High")), adv(Some("critical")), adv(None));
        assert_eq!((a.severity_label(), c.severity_label(), adv(Some("unknown")).severity_label()), ("high".into(), "unrated".into(), "unrated".into()));
        assert_eq!(count(&[&a, &c, &b]), "3 advisories (1 critical, 1 high, 1 unrated)");
        let p = Paint(true);
        assert_eq!(count_with(&[&b, &c], &|r, t| p.severity(r, t)), "2 advisories (\x1b[1;31m1 critical\x1b[0m, 1 unrated)");
    }

    #[test]
    fn acknowledgements() {
        let adv = |id: &str| Advisory {
            id: id.into(),
            dist: "Foo".into(),
            cves: vec![],
            severity: None,
            description: String::new(),
            reported: None,
            affected: vec!["<2".into()],
            fixed: vec![],
            references: vec![],
            source: "release",
        };
        let ack = |id: &str, until: Option<&str>| Ack { id: id.into(), reason: "r".into(), until: until.map(String::from), at: "caravan.toml:1".into() };
        let data = Data {
            advisories: [("Foo".to_string(), vec![adv("A"), adv("B"), adv("C")])].into_iter().collect(),
            acks: vec![ack("A", None), ack("B", Some("2027-06-30")), ack("C", Some("2027-06-29"))],
            today: "2027-06-29".into(),
            ..Data::default()
        };
        let ids: Vec<&str> = data.affecting("Foo", "1.0").iter().map(|a| a.id.as_str()).collect();
        assert_eq!(ids, ["C"]);
        let by = |id: &str| data.advisories["Foo"].iter().find(|a| a.id == id).unwrap();
        assert!(data.acknowledged(by("B")).is_some() && data.acknowledged(by("C")).is_none());
        assert_eq!(data.expired(by("C")).and_then(|k| k.until.as_deref()), Some("2027-06-29"));
        assert!(data.expired(by("A")).is_none() && data.expired(by("B")).is_none());
        let t = today_utc();
        assert!(t.len() == 10 && t.as_str() > "2026-01-01", "{t}");
    }

    #[test]
    fn acknowledged_by_cve() {
        let adv = |id: &str, cves: &[&str]| Advisory {
            id: id.into(),
            dist: "Foo".into(),
            cves: cves.iter().map(|c| c.to_string()).collect(),
            severity: None,
            description: String::new(),
            reported: None,
            affected: vec!["<2".into()],
            fixed: vec![],
            references: vec![],
            source: "release",
        };
        let ack = |id: &str, until: Option<&str>| Ack { id: id.into(), reason: "r".into(), until: until.map(String::from), at: "caravan.toml:1".into() };
        let data = Data {
            advisories: [("Foo".to_string(), vec![adv("CPANSA-Foo-1", &["CVE-2026-1"]), adv("CPANSA-Foo-2", &["CVE-2026-2"])])].into_iter().collect(),
            acks: vec![ack("CVE-2026-1", None), ack("CVE-2026-2", Some("2026-01-01")), ack("CPANSA-Foo-2", None)],
            today: "2027-06-29".into(),
            ..Data::default()
        };
        assert!(data.affecting("Foo", "1.0").is_empty());
        let foo2 = &data.advisories["Foo"][1];
        assert_eq!(data.acknowledged(foo2).map(|k| k.id.as_str()), Some("CPANSA-Foo-2"));
        assert!(data.expired(foo2).is_none());
    }

    #[test]
    fn merge_keeps_release_cves() {
        let adv = |id: &str, cves: &[&str], source: &'static str| Advisory {
            id: id.into(),
            dist: "Foo".into(),
            cves: cves.iter().map(|c| c.to_string()).collect(),
            severity: None,
            description: String::new(),
            reported: None,
            affected: vec!["<2".into()],
            fixed: vec![],
            references: vec![],
            source,
        };
        let m = merge(vec![adv("CPANSA-Foo-1", &["CVE-2026-1", "CVE-2026-2"], "release")], vec![adv("CPANSA-Foo-1", &["CVE-2026-2"], "live")]);
        assert_eq!(m.len(), 1);
        assert_eq!((m[0].source, m[0].cves.clone()), ("live", vec!["CVE-2026-2".to_string(), "CVE-2026-1".to_string()]));
    }

    #[test]
    fn id_patterns() {
        assert!(id_matches("CPANSA-Net-Server-*", "CPANSA-Net-Server-2026-124290"));
        assert!(!id_matches("CPANSA-Net-Server-*", "CPANSA-Net-Server2-2026-1") && !id_matches("CPANSA-Net-*", "CVE-2026-1"));
        assert!(id_matches("CVE-2026-1242*", "CVE-2026-124290") && id_matches("*-124290", "CVE-2026-124290"));
        assert!(id_matches("C*-2026-*0", "CVE-2026-124290") && !id_matches("C*-2026-*1", "CVE-2026-124290"));
        assert!(id_matches("CVE-1", "CVE-1") && !id_matches("CVE-1", "CVE-12") && !id_matches("A*A", "A"));
        assert_eq!(with_acks("", &["A", "B"], "r", None), "[[audit.ignore]]\nid = \"A\"\nreason = \"r\"\n\n[[audit.ignore]]\nid = \"B\"\nreason = \"r\"\n");
    }

    #[test]
    fn ack_entry_text() {
        let e = "[[audit.ignore]]\nid = \"CPANSA-Foo-1\"\nreason = \"say \\\"no\\\"\"\n";
        assert_eq!(with_acks("", &["CPANSA-Foo-1"], "say \"no\"", None), e);
        assert_eq!(with_acks("[perl]\ndownload = false", &["CPANSA-Foo-1"], "say \"no\"", None), format!("[perl]\ndownload = false\n\n{e}"));
        assert_eq!(with_acks("# c\n", &["CPANSA-Foo-1"], "say \"no\"", None), format!("# c\n\n{e}"));
        assert_eq!(with_acks("# c\n\n", &["X"], "r", Some("2027-06-30")), "# c\n\n[[audit.ignore]]\nid = \"X\"\nreason = \"r\"\nuntil = \"2027-06-30\"\n");
    }
}
