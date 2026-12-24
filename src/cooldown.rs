//! The cooldown (PER-91): when bead picks a new version from CPAN, it skips releases
//! uploaded less than N ago and takes the newest older one that fits, so a compromised or
//! broken upload has time to be caught first. Set with `--cooldown 7d` or BEAD_COOLDOWN.
//! It never touches what the snapshot pins, or explicit pins (`== 1.0`, dist, url, git).
//! A release's date is its tarball's Last-Modified on the mirror or BackPAN (CPAN mirrors
//! keep PAUSE's upload time), MetaCPAN's when there's none; cached, since it never changes.

use crate::http::Http;
use crate::index::Found;
use std::path::Path;
use std::sync::OnceLock;

static SET: OnceLock<u64> = OnceLock::new();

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
    Ok(n * mult)
}

/// `--cooldown` for this run (before anything resolves)
pub fn set(secs: u64) {
    let _ = SET.set(secs);
}

/// The cooldown in seconds: --cooldown, else BEAD_COOLDOWN, else 0 (none)
pub fn secs() -> u64 {
    *SET.get_or_init(|| match std::env::var("BEAD_COOLDOWN") {
        Ok(v) if !v.is_empty() => parse(&v).unwrap_or_else(|e| {
            eprintln!("! BEAD_COOLDOWN: {e}");
            std::process::exit(2)
        }),
        _ => 0,
    })
}

pub fn active() -> bool {
    secs() > 0
}

static EXEMPT: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

/// `--cooldown-exempt Foo,Bar` (repeatable): modules the cooldown doesn't apply to, for an
/// urgent fix
pub fn add_exempt(list: &str) {
    EXEMPT.lock().unwrap().extend(list.split(',').map(str::trim).filter(|m| !m.is_empty()).map(String::from));
}

/// Exempt by --cooldown-exempt or BEAD_COOLDOWN_EXEMPT (comma-separated)
pub fn exempt(module: &str) -> bool {
    EXEMPT.lock().unwrap().iter().any(|m| m == module) || std::env::var("BEAD_COOLDOWN_EXEMPT").is_ok_and(|v| v.split(',').any(|m| m.trim() == module))
}

/// Whether the cooldown applies to `module`
pub fn applies(module: &str) -> bool {
    active() && !exempt(module)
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

fn now() -> u64 {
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

/// Released less than the cooldown ago
pub fn too_new(released: u64) -> bool {
    now().saturating_sub(released) < secs()
}

/// One MetaCPAN download_url answer: the newest release on CPAN providing `package` within
/// `range`, with its date
fn download_url(http: &Http, package: &str, range: Option<&str>) -> Option<(Found, u64)> {
    let q = range.map(|r| format!("?version={}", crate::http::uri_escape(r))).unwrap_or_default();
    let text = http.get_string(&format!("https://fastapi.metacpan.org/v1/download_url/{package}{q}")).ok()??;
    let v: serde_json::Value = serde_json::from_str(&text).ok()?;
    let dl = v["download_url"].as_str()?;
    let idx = dl.find("/authors/id/")?;
    let distfile = dl[idx + "/authors/id/".len()..].to_string();
    let date = parse_date(v["date"].as_str()?)?;
    let version = v.get("version").map(|x| x.as_str().map(String::from).unwrap_or_else(|| x.to_string()));
    Some((Found { package: package.to_string(), version, download_uri: Some(format!("https://cpan.metacpan.org/authors/id/{distfile}")), distfile }, date))
}

/// The default mirrors a release's date is read from, after the run's own
pub const BACKPAN: &str = "https://backpan.perl.org";
const METACPAN_FILES: &str = "https://cpan.metacpan.org";

fn cache_file(cache_dir: &Path, pathname: &str) -> std::path::PathBuf {
    cache_dir.join("release-dates").join(pathname.replace('/', "%"))
}

fn remember(cache_dir: &Path, pathname: &str, t: u64) {
    let file = cache_file(cache_dir, pathname);
    if let Some(p) = file.parent() {
        let _ = std::fs::create_dir_all(p);
    }
    let _ = std::fs::write(&file, t.to_string());
}

/// `pathname`'s date and where it can be downloaded: the base it was found on (None: BackPAN)
fn dated(http: &Http, cache_dir: &Path, mirrors: &[String], pathname: &str) -> Option<(u64, Option<String>)> {
    for m in mirrors {
        let base = m.trim_end_matches('/');
        if let Ok(Some(t)) = http.last_modified(&format!("{base}/authors/id/{pathname}")) {
            remember(cache_dir, pathname, t);
            return Some((t, Some(base.to_string())));
        }
    }
    if let Ok(Some(t)) = http.last_modified(&format!("{BACKPAN}/authors/id/{pathname}")) {
        remember(cache_dir, pathname, t);
        return Some((t, None));
    }
    // cpan.metacpan.org serves BackPAN's files too, from another CDN (a single file can
    // 404 on one edge); then MetaCPAN's release API for the date alone
    if let Ok(Some(t)) = http.last_modified(&format!("{METACPAN_FILES}/authors/id/{pathname}")) {
        remember(cache_dir, pathname, t);
        return Some((t, Some(METACPAN_FILES.to_string())));
    }
    metacpan_date(http, cache_dir, pathname).map(|t| (t, None))
}

fn metacpan_date(http: &Http, cache_dir: &Path, pathname: &str) -> Option<u64> {
    let parts: Vec<&str> = pathname.split('/').collect();
    let author = parts.get(2)?;
    let release = crate::dist::DistnameInfo::new(pathname).distvname;
    let text = http.get_string(&format!("https://fastapi.metacpan.org/v1/release/{author}/{release}")).ok()??;
    let v: serde_json::Value = serde_json::from_str(&text).ok()?;
    let t = parse_date(v["date"].as_str().or_else(|| v["release"]["date"].as_str())?)?;
    remember(cache_dir, pathname, t);
    Some(t)
}

/// When `pathname` (A/AU/AUTHOR/Dist-1.0.tar.gz) was uploaded: the cache, else the
/// Last-Modified of the tarball on a mirror, BackPAN or cpan.metacpan.org (CPAN mirrors keep
/// PAUSE's upload time; a DarkPAN works too), else MetaCPAN's release API
pub fn release_date(http: &Http, cache_dir: &Path, mirrors: &[String], pathname: &str) -> Option<u64> {
    if let Some(t) = std::fs::read_to_string(cache_file(cache_dir, pathname)).ok().and_then(|s| s.trim().parse().ok()) {
        return Some(t);
    }
    dated(http, cache_dir, mirrors, pathname).map(|(t, _)| t)
}

/// The newest release of `package` that fits `range`, is below `below` (the too-new
/// version) and is older than the cooldown. MetaDB's history lists every release, BackPAN's
/// too; each candidate's date is its tarball's Last-Modified. MetaCPAN's download_url (CPAN
/// releases only) when the history can't be had.
pub fn older_release(http: &Http, cache_dir: &Path, mirrors: &[String], package: &str, range: Option<&str>, below: &str) -> Option<Found> {
    use crate::version::Version;
    let req = range.filter(|r| !r.is_empty() && *r != "0").map(|r| if r.trim_start().starts_with(|c: char| c.is_ascii_digit() || c == 'v') { format!(">= {}", r.trim()) } else { r.to_string() });
    let req = crate::requirements::Requirement::parse(req.as_deref().unwrap_or("0")).unwrap_or_default();
    let below_v = Version::parse(below).unwrap_or_else(Version::zero);
    if let Ok(Some(text)) = http.get_string(&format!("https://cpanmetadb.plackperl.org/v1.0/history/{package}")) {
        let mut cands: Vec<(Version, String, String)> = text
            .lines()
            .filter_map(|l| {
                let mut it = l.split_whitespace();
                let (p, v, f) = (it.next()?, it.next()?, it.next()?);
                (p == package).then(|| (Version::parse(v).unwrap_or_else(Version::zero), v.to_string(), f.to_string()))
            })
            .filter(|(v, _, _)| *v < below_v && req.accepts(v))
            .collect();
        cands.sort_by(|a, b| b.0.cmp(&a.0));
        cands.dedup_by(|a, b| a.0 == b.0);
        for (_, v, f) in cands.into_iter().take(12) {
            let cached = std::fs::read_to_string(cache_file(cache_dir, &f)).ok().and_then(|s| s.trim().parse::<u64>().ok());
            let (date, on) = match cached {
                // where it's served from isn't cached: look again only when it's old enough
                Some(t) if too_new(t) => continue,
                _ => match dated(http, cache_dir, mirrors, &f) {
                    Some(x) => x,
                    None => continue,
                },
            };
            if too_new(date) {
                continue;
            }
            let download_uri = match on {
                Some(base) if mirrors.first().is_some_and(|m| m.trim_end_matches('/') == base) => None,
                Some(base) => Some(format!("{base}/authors/id/{f}")),
                None => Some(format!("{BACKPAN}/authors/id/{f}")),
            };
            return Some(Found { package: package.to_string(), version: Some(v), distfile: f, download_uri });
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
        if !too_new(date) {
            return Some(found);
        }
        below = found.version.clone()?;
    }
    None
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
        assert_eq!(human(7 * 86400), "7d");
        assert_eq!(parse_date("1970-01-01T00:00:00"), Some(0));
        assert_eq!(parse_date("2024-08-16T22:25:06"), Some(1723847106));
        assert_eq!(parse_date("2000-03-01T00:00:00Z"), Some(951868800));
        assert_eq!(crate::http::parse_httpdate("Fri, 16 Aug 2024 22:25:06 GMT"), Some(1723847106));
        assert_eq!(crate::http::parse_httpdate("Thu, 1 Jan 1970 00:00:00 GMT"), Some(0));
        assert_eq!(crate::http::parse_httpdate("garbage"), None);
    }
}
