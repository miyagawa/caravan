//! The cooldown (PER-91): when bead picks a new version from CPAN, it skips releases
//! uploaded less than N ago and takes the newest older one that fits, so a compromised or
//! broken upload has time to be caught first. Set with `--cooldown 7d` or BEAD_COOLDOWN.
//! It never touches what the snapshot pins, or explicit pins (`== 1.0`, dist, url, git).
//! Release dates come from MetaCPAN, cached (they never change).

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

/// When `pathname` (A/AU/AUTHOR/Dist-1.0.tar.gz) was released: the cache, else MetaCPAN's
/// release API
pub fn release_date(http: &Http, cache_dir: &Path, pathname: &str) -> Option<u64> {
    let file = cache_dir.join("release-dates").join(pathname.replace('/', "%"));
    if let Some(t) = std::fs::read_to_string(&file).ok().and_then(|s| s.trim().parse().ok()) {
        return Some(t);
    }
    let parts: Vec<&str> = pathname.split('/').collect();
    let author = parts.get(2)?;
    let release = crate::dist::DistnameInfo::new(pathname).distvname;
    let text = http.get_string(&format!("https://fastapi.metacpan.org/v1/release/{author}/{release}")).ok()??;
    let v: serde_json::Value = serde_json::from_str(&text).ok()?;
    let t = parse_date(v["date"].as_str().or_else(|| v["release"]["date"].as_str())?)?;
    if let Some(p) = file.parent() {
        let _ = std::fs::create_dir_all(p);
    }
    let _ = std::fs::write(&file, t.to_string());
    Some(t)
}

/// The newest release of `package` that fits `range` and is older than the cooldown,
/// below `below` (the too-new version): MetaCPAN, a few steps back at most
pub fn older_release(http: &Http, cache_dir: &Path, package: &str, range: Option<&str>, below: &str) -> Option<Found> {
    let mut below = below.to_string();
    for _ in 0..8 {
        let r = match range.filter(|r| !r.is_empty() && *r != "0") {
            // a bare version is a minimum
            Some(r) if r.trim_start().starts_with(|c: char| c.is_ascii_digit() || c == 'v') => format!(">= {}, < {below}", r.trim()),
            Some(r) => format!("{r}, < {below}"),
            None => format!("< {below}"),
        };
        let (found, date) = download_url(http, package, Some(&r))?;
        let _ = std::fs::create_dir_all(cache_dir.join("release-dates"));
        let _ = std::fs::write(cache_dir.join("release-dates").join(found.distfile.replace('/', "%")), date.to_string());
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
    }
}
