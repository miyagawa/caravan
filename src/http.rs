//! HTTP(S) and file:// fetching (rustls, no OpenSSL), with conditional GET for indexes.

use anyhow::{anyhow, bail, Context, Result};
use std::io::Read;
use std::path::Path;
use std::time::Duration;

pub struct Http {
    agent: ureq::Agent,
}

pub fn file_url_path(url: &str) -> Option<&str> {
    url.strip_prefix("file://")
}

enum Fail {
    /// worth another try: the connection, a 5xx or 429, a body cut short
    Retry(std::io::Error),
    Fatal(anyhow::Error),
}

impl From<ureq::Error> for Fail {
    fn from(e: ureq::Error) -> Fail {
        match e {
            ureq::Error::Status(code, r) if code >= 500 || code == 429 => Fail::Retry(std::io::Error::other(format!("{code} {}", r.status_text()))),
            ureq::Error::Status(code, r) => Fail::Fatal(anyhow!("{code} {}", r.status_text())),
            e @ ureq::Error::Transport(_) => Fail::Retry(std::io::Error::other(e.to_string())),
        }
    }
}

/// Run a fetch, trying twice more (after 1s, then 3s) when it failed in a way that can pass.
fn retrying<T>(url: &str, mut f: impl FnMut() -> Result<T, Fail>) -> Result<T> {
    let mut wait = 1;
    loop {
        match f() {
            Ok(v) => return Ok(v),
            Err(Fail::Fatal(e)) => return Err(e),
            Err(Fail::Retry(e)) if wait > 3 => return Err(anyhow!("{e}")),
            Err(Fail::Retry(e)) => {
                crate::trace::mark(|| format!("retrying {url} in {wait}s: {e}"));
                std::thread::sleep(Duration::from_secs(wait));
                wait *= 3;
            }
        }
    }
}

impl Http {
    pub fn new() -> Http {
        let agent = ureq::AgentBuilder::new()
            .user_agent(concat!("bead/", env!("CARGO_PKG_VERSION")))
            .timeout_connect(Duration::from_secs(30))
            .timeout_read(Duration::from_secs(120))
            .build();
        Http { agent }
    }

    /// GET a URL into memory. Ok(None) for 404 / missing file.
    pub fn get(&self, url: &str) -> Result<Option<Vec<u8>>> {
        if let Some(p) = file_url_path(url) {
            return match std::fs::read(p) {
                Ok(b) => Ok(Some(b)),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
                Err(e) => Err(e.into()),
            };
        }
        retrying(url, || match self.request(url).call() {
            Ok(resp) => {
                let mut buf = vec![];
                resp.into_reader().read_to_end(&mut buf).map_err(Fail::Retry)?;
                Ok(Some(buf))
            }
            Err(ureq::Error::Status(404, _)) | Err(ureq::Error::Status(410, _)) => Ok(None),
            Err(e) => Err(Fail::from(e)),
        })
    }

    /// A GET; api.github.com gets $GITHUB_TOKEN / $GH_TOKEN when set (its unauthenticated
    /// rate limit is 60 an hour per IP, which shared CI runners run out of).
    fn request(&self, url: &str) -> ureq::Request {
        let mut req = self.agent.get(url);
        if url.starts_with("https://api.github.com/")
            && let Some(token) = ["GITHUB_TOKEN", "GH_TOKEN"].iter().find_map(|v| std::env::var(v).ok().filter(|t| !t.is_empty()))
        {
            req = req.set("Authorization", &format!("Bearer {token}"));
        }
        req
    }

    pub fn get_string(&self, url: &str) -> Result<Option<String>> {
        Ok(self.get(url)?.map(|b| String::from_utf8_lossy(&b).into_owned()))
    }

    /// Download to a file (atomically, via a temp file next to it).
    pub fn download(&self, url: &str, dest: &Path) -> Result<bool> {
        crate::trace::HTTP_REQUESTS.add(1);
        crate::trace::mark(|| format!("download {url}"));
        if let Some(dir) = dest.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let tmp = temp_path(dest);
        if let Some(p) = file_url_path(url) {
            if !Path::new(p).exists() {
                return Ok(false);
            }
            std::fs::copy(p, &tmp).with_context(|| format!("copying {p}"))?;
        } else {
            let found = retrying(url, || match self.request(url).call() {
                Ok(resp) => {
                    let mut f = std::fs::File::create(&tmp).map_err(|e| Fail::Fatal(e.into()))?;
                    std::io::copy(&mut resp.into_reader(), &mut f).map_err(Fail::Retry)?;
                    Ok(true)
                }
                Err(ureq::Error::Status(404, _)) | Err(ureq::Error::Status(410, _)) => Ok(false),
                Err(e) => Err(Fail::from(e)),
            })?;
            if !found {
                return Ok(false);
            }
        }
        std::fs::rename(&tmp, dest)?;
        Ok(true)
    }

    /// A HEAD request's Last-Modified, in seconds since the epoch (a file: URL's mtime);
    /// Ok(None) when it's missing or there's no such file. CPAN mirrors keep PAUSE's upload
    /// time there, which the cooldown reads (PER-91).
    pub fn last_modified(&self, url: &str) -> Result<Option<u64>> {
        if let Some(p) = file_url_path(url) {
            return Ok(std::fs::metadata(p).ok().and_then(|m| m.modified().ok()).and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_secs()));
        }
        crate::trace::HTTP_REQUESTS.add(1);
        crate::trace::mark(|| format!("head {url}"));
        let r = retrying(url, || match self.agent.head(url).call() {
            Ok(resp) => Ok(resp.header("Last-Modified").and_then(parse_httpdate)),
            Err(ureq::Error::Status(404, _)) | Err(ureq::Error::Status(410, _)) => Ok(None),
            Err(e) => Err(Fail::from(e)),
        });
        crate::trace::mark(|| format!("head {url}: {}", match &r { Ok(Some(t)) => t.to_string(), Ok(None) => "none".into(), Err(e) => format!("error {e}") }));
        r
    }

    /// Conditional download: re-fetch only if the remote is newer than `dest`.
    pub fn mirror(&self, url: &str, dest: &Path) -> Result<bool> {
        if file_url_path(url).is_some() || !dest.exists() {
            return self.download(url, dest);
        }
        let mtime = dest.metadata()?.modified()?;
        let since = httpdate(mtime);
        crate::trace::HTTP_REQUESTS.add(1);
        crate::trace::mark(|| format!("mirror {url}"));
        match self.agent.get(url).set("If-Modified-Since", &since).call() {
            Ok(resp) => {
                let tmp = temp_path(dest);
                let mut f = std::fs::File::create(&tmp)?;
                std::io::copy(&mut resp.into_reader(), &mut f)?;
                std::fs::rename(&tmp, dest)?;
                Ok(true)
            }
            Err(ureq::Error::Status(304, _)) => {
                // touch so that we don't ask again too soon
                let _ = filetime_now(dest);
                Ok(true)
            }
            Err(ureq::Error::Status(404, _)) => Ok(false),
            Err(ureq::Error::Status(code, r)) => bail!("{} {}", code, r.status_text()),
            Err(e) => Err(anyhow!("{e}")),
        }
    }
}

fn filetime_now(p: &Path) -> std::io::Result<()> {
    let f = std::fs::OpenOptions::new().append(true).open(p)?;
    f.set_modified(std::time::SystemTime::now())
}

/// "Fri, 16 Aug 2024 22:25:06 GMT" -> seconds since the epoch
pub fn parse_httpdate(s: &str) -> Option<u64> {
    let parts: Vec<&str> = s.split_whitespace().collect();
    let [_, day, mon, year, time, ..] = parts.as_slice() else { return None };
    const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    let m = MONTHS.iter().position(|x| x == mon)? + 1;
    crate::cooldown::parse_date(&format!("{year}-{m:02}-{day:0>2}T{time}"))
}

pub fn httpdate(t: std::time::SystemTime) -> String {
    let secs = t.duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0) as i64;
    let days = secs.div_euclid(86400);
    let rem = secs.rem_euclid(86400);
    let (h, m, s) = (rem / 3600, (rem % 3600) / 60, rem % 60);
    // civil from days (Howard Hinnant)
    let z = days + 719468;
    let era = z.div_euclid(146097);
    let doe = z.rem_euclid(146097);
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let mo = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if mo <= 2 { y + 1 } else { y };
    let wd = ((days % 7) + 11) % 7; // 1970-01-01 was a Thursday
    const WD: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
    const MO: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    format!("{}, {:02} {} {} {:02}:{:02}:{:02} GMT", WD[wd as usize], d, MO[(mo - 1) as usize], y, h, m, s)
}

pub fn uri_escape(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b == b'_' || b == b'-' || b == b'.' {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    #[test]
    fn date() {
        let t = std::time::UNIX_EPOCH + std::time::Duration::from_secs(784111777);
        assert_eq!(super::httpdate(t), "Sun, 06 Nov 1994 08:49:37 GMT");
    }
}

/// A temp file next to `dest`, unique per process and per call (threads share the pid).
fn temp_path(dest: &Path) -> std::path::PathBuf {
    static SEQ: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let n = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    dest.with_extension(format!("part.{}.{}", std::process::id(), n))
}
