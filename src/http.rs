//! HTTP(S) and file:// fetching (rustls, no OpenSSL), with conditional GET for indexes.

use anyhow::{anyhow, bail, Context, Result};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::Duration;

pub struct Http {
    agent: ureq::Agent,
}

/// The file a `file:` url names, as URI::file (5.34) reads it: `file:///abs`, `file:/abs`,
/// `file://localhost/abs` and `file:rel`, and bead's `file://rel` (relative too, where URI
/// sees a host). `?query`, `#fragment` and a segment's `;params` are cut; `%XX` is decoded,
/// an invalid escape (`%zz`) left as it is. An encoded `/` or NUL names no file: an error.
/// None for a url that isn't `file:`.
pub fn file_url_path(url: &str) -> Option<Result<PathBuf>> {
    let rest = url.get(..5).filter(|s| s.eq_ignore_ascii_case("file:")).map(|_| &url[5..])?;
    let rest = rest.strip_prefix("//localhost").filter(|r| r.starts_with('/')).unwrap_or(rest);
    let rest = rest.strip_prefix("//").unwrap_or(rest);
    let path = rest.split(['?', '#']).next().unwrap_or_default();
    Some(decode_path(path).map_err(|e| anyhow!("{url}: {e}")))
}

/// A url path's segments, each cut at `;` and %-decoded, joined with `/` again
fn decode_path(path: &str) -> Result<PathBuf> {
    let mut out = vec![];
    for (i, seg) in path.split('/').enumerate() {
        if i > 0 {
            out.push(b'/');
        }
        let seg = seg.split(';').next().unwrap_or_default().as_bytes();
        let mut j = 0;
        while j < seg.len() {
            let hex = |b: u8| (b as char).to_digit(16);
            match (seg[j], seg.get(j + 1).and_then(|b| hex(*b)), seg.get(j + 2).and_then(|b| hex(*b))) {
                (b'%', Some(h), Some(l)) => {
                    match (h * 16 + l) as u8 {
                        b'/' => bail!("an encoded slash (%2F) can't be part of a file name"),
                        0 => bail!("an encoded NUL (%00) can't be part of a file name"),
                        b => out.push(b),
                    }
                    j += 3;
                }
                (b, ..) => {
                    out.push(b);
                    j += 1;
                }
            }
        }
    }
    #[cfg(unix)]
    return Ok(PathBuf::from(<std::ffi::OsString as std::os::unix::ffi::OsStringExt>::from_vec(out)));
    #[cfg(not(unix))]
    return Ok(PathBuf::from(String::from_utf8_lossy(&out).into_owned()));
}

/// A path %-encoded for a url, as URI::file encodes it: what isn't a letter, a digit or one
/// of `-._~!$&'()*+,=:@/` (so a space, `%`, `?`, `#`, `;` and non-ASCII bytes are)
pub fn encode_path(path: &Path) -> String {
    #[cfg(unix)]
    let bytes = std::os::unix::ffi::OsStrExt::as_bytes(path.as_os_str()).to_vec();
    #[cfg(not(unix))]
    let bytes = path.to_string_lossy().into_owned().into_bytes();
    let mut s = String::new();
    for b in bytes {
        if b.is_ascii_alphanumeric() || b"-._~!$&'()*+,=:@/".contains(&b) {
            s.push(b as char);
        } else {
            s.push_str(&format!("%{b:02X}"));
        }
    }
    s
}

/// `file:///abs`, encoded, for an absolute path
pub fn file_url(path: &Path) -> String {
    format!("file://{}", encode_path(path))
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
            return match std::fs::read(p?) {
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
        // the temp file goes whatever happens: a transfer cut short, a 404, a failed copy
        let got = self.download_to(url, &tmp).and_then(|found| {
            if found {
                std::fs::rename(&tmp, dest)?;
            }
            Ok(found)
        });
        if !matches!(got, Ok(true)) {
            let _ = std::fs::remove_file(&tmp);
        }
        got
    }

    fn download_to(&self, url: &str, tmp: &Path) -> Result<bool> {
        if let Some(p) = file_url_path(url) {
            let p = p?;
            if !p.exists() {
                return Ok(false);
            }
            std::fs::copy(&p, tmp).with_context(|| format!("copying {}", p.display()))?;
            return Ok(true);
        }
        retrying(url, || match self.request(url).call() {
            Ok(resp) => {
                let mut f = std::fs::File::create(tmp).map_err(|e| Fail::Fatal(e.into()))?;
                std::io::copy(&mut resp.into_reader(), &mut f).map_err(Fail::Retry)?;
                Ok(true)
            }
            Err(ureq::Error::Status(404, _)) | Err(ureq::Error::Status(410, _)) => Ok(false),
            Err(e) => Err(Fail::from(e)),
        })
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
        // retried as get/download are (PER-116: a refresh failed on the first 503 or reset)
        retrying(url, || match self.request(url).set("If-Modified-Since", &since).call() {
            // ureq turns only 4xx/5xx into errors: a 304 comes back as a response with an empty
            // body, which replaced the cached copy (the advisory file; 02packages, fetched whole
            // again once its empty copy was noticed)
            Ok(resp) if resp.status() == 304 => {
                let _ = filetime_now(dest);
                Ok(true)
            }
            Ok(resp) => {
                let tmp = temp_path(dest);
                let copied = std::fs::File::create(&tmp).map_err(|e| Fail::Fatal(e.into())).and_then(|mut f| std::io::copy(&mut resp.into_reader(), &mut f).map_err(Fail::Retry));
                if let Err(e) = copied {
                    let _ = std::fs::remove_file(&tmp);
                    return Err(e);
                }
                std::fs::rename(&tmp, dest).map_err(|e| Fail::Fatal(e.into()))?;
                Ok(true)
            }
            Err(ureq::Error::Status(404, _)) | Err(ureq::Error::Status(410, _)) => Ok(false),
            Err(e) => Err(Fail::from(e)),
        })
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


/// A temp file next to `dest`, unique per process and per call (threads share the pid).
fn temp_path(dest: &Path) -> std::path::PathBuf {
    static SEQ: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let n = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    dest.with_extension(format!("part.{}.{}", std::process::id(), n))
}

#[cfg(test)]
mod tests {
    #[test]
    fn date() {
        let t = std::time::UNIX_EPOCH + std::time::Duration::from_secs(784111777);
        assert_eq!(super::httpdate(t), "Sun, 06 Nov 1994 08:49:37 GMT");
    }

    /// what URI 5.34's `URI->new($url)->file` gives (bead reads `file://rel` as relative)
    #[test]
    fn file_url_path() {
        let ok = [
            ("file:patches/Foo%20Bar-1.0.tar.gz", "patches/Foo Bar-1.0.tar.gz"),
            ("file:///tmp/100%25/x", "/tmp/100%/x"),
            ("file:///x%zz", "/x%zz"),
            ("file:///a%ZZ%41", "/a%ZZA"),
            ("file:/abs%20x", "/abs x"),
            ("file://localhost/x", "/x"),
            ("file://rel/x", "rel/x"),
            ("file:///caf%C3%A9", "/café"),
            ("file:rel%3Fq", "rel?q"),
            ("file:///a?b", "/a"),
            ("file:///a#b", "/a"),
            ("file:///a;b/c", "/a/c"),
            ("file:///a%3Bb", "/a;b"),
            ("file:./x%20y", "./x y"),
            ("FILE:///a", "/a"),
        ];
        for (u, want) in ok {
            assert_eq!(super::file_url_path(u).unwrap().unwrap(), std::path::PathBuf::from(want), "{u}");
        }
        for u in ["file:///a%2Fb/c", "file:///a%2fb", "file:///a%00b"] {
            assert!(super::file_url_path(u).unwrap().is_err(), "{u}");
        }
        assert!(super::file_url_path("https://example.com/x").is_none());
    }

    /// what URI::file->new($path) writes
    #[test]
    fn encode_path() {
        use std::path::Path;
        assert_eq!(super::file_url(Path::new("/tmp/a b%/x")), "file:///tmp/a%20b%25/x");
        assert_eq!(super::encode_path(Path::new("rel/a b")), "rel/a%20b");
        assert_eq!(super::file_url(Path::new("/x?y#z;w[]@:&=+$,!~*()'")), "file:///x%3Fy%23z%3Bw%5B%5D@:&=+$,!~*()'");
        assert_eq!(super::file_url(Path::new("/café")), "file:///caf%C3%A9");
        let p = Path::new("/tmp/100%/a b;c?d#e");
        assert_eq!(super::file_url_path(&super::file_url(p)).unwrap().unwrap(), p);
    }

    /// a 304 keeps the cached copy (ureq hands it back as a response, not an error)
    #[test]
    fn mirror_not_modified() {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            let (mut s, _) = listener.accept().unwrap();
            let mut buf = [0u8; 4096];
            let n = s.read(&mut buf).unwrap();
            let req = String::from_utf8_lossy(&buf[..n]).to_lowercase();
            s.write_all(b"HTTP/1.1 304 Not Modified\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").unwrap();
            req.contains("if-modified-since:")
        });
        let dir = std::env::temp_dir().join(format!("bead-http-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let dest = dir.join("index.json");
        std::fs::write(&dest, "{\"cached\":true}").unwrap();
        assert!(super::Http::new().mirror(&format!("http://127.0.0.1:{port}/index.json"), &dest).unwrap());
        assert!(server.join().unwrap(), "sent If-Modified-Since");
        assert_eq!(std::fs::read_to_string(&dest).unwrap(), "{\"cached\":true}");
        let _ = std::fs::remove_file(&dest);
        let _ = std::fs::remove_dir(&dir);
    }

    /// a transfer cut short leaves no .part file behind
    #[test]
    fn download_cut_short_leaves_no_part_file() {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            // the first try and both retries
            for _ in 0..3 {
                let (mut s, _) = listener.accept().unwrap();
                let mut buf = [0u8; 4096];
                let _ = s.read(&mut buf).unwrap();
                s.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 1000\r\nConnection: close\r\n\r\nshort").unwrap();
            }
        });
        let dir = std::env::temp_dir().join(format!("bead-http-part-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let dest = dir.join("Foo-1.0.tar.gz");
        assert!(super::Http::new().download(&format!("http://127.0.0.1:{port}/Foo-1.0.tar.gz"), &dest).is_err());
        server.join().unwrap();
        let left: Vec<_> = std::fs::read_dir(&dir).unwrap().flatten().map(|e| e.file_name()).collect();
        assert!(left.is_empty(), "left behind: {left:?}");
        let _ = std::fs::remove_dir(&dir);
    }
}
