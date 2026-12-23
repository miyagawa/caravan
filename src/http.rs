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

impl Http {
    pub fn new() -> Http {
        let agent = ureq::AgentBuilder::new()
            .user_agent(concat!("copper/", env!("CARGO_PKG_VERSION")))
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
        match self.agent.get(url).call() {
            Ok(resp) => {
                let mut buf = vec![];
                resp.into_reader().read_to_end(&mut buf)?;
                Ok(Some(buf))
            }
            Err(ureq::Error::Status(404, _)) | Err(ureq::Error::Status(410, _)) => Ok(None),
            Err(ureq::Error::Status(code, r)) => bail!("{} {}", code, r.status_text()),
            Err(e) => Err(anyhow!("{e}")),
        }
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
            match self.agent.get(url).call() {
                Ok(resp) => {
                    let mut f = std::fs::File::create(&tmp)?;
                    std::io::copy(&mut resp.into_reader(), &mut f)?;
                }
                Err(ureq::Error::Status(404, _)) | Err(ureq::Error::Status(410, _)) => return Ok(false),
                Err(ureq::Error::Status(code, r)) => bail!("{} {}", code, r.status_text()),
                Err(e) => return Err(anyhow!("{e}")),
            }
        }
        std::fs::rename(&tmp, dest)?;
        Ok(true)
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
