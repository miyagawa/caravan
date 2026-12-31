//! HTTP(S) and file:// fetching (rustls, no OpenSSL), with conditional GET for indexes.

use anyhow::{anyhow, bail, Context, Result};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::Duration;

pub struct Http {
    /// for a host reached directly
    agent: ureq::Agent,
    /// for http:// and https:// urls when the environment names a proxy for them
    http_proxy: Option<Via>,
    https_proxy: Option<Via>,
    /// NO_PROXY's entries: hosts (and their subdomains), IPs, CIDR blocks, `*`
    no_proxy: Vec<String>,
    /// how many more times a fetch that failed in a way that can pass is tried
    /// (`Settings::retries`)
    retries: u32,
    /// the logins ~/.netrc (or $NETRC) has for mirror hosts
    netrc: std::sync::Arc<crate::netrc::Netrc>,
}

/// A proxy from the environment: the variable and its value (password masked), and an agent
/// that goes through it, or why there is none (a value caravan can't use)
struct Via {
    shown: String,
    agent: std::result::Result<ureq::Agent, String>,
}

/// The file a `file:` url names, as URI::file (5.34) reads it: `file:///abs`, `file:/abs`,
/// `file://localhost/abs` and `file:rel`, and caravan's `file://rel` (relative too, where URI
/// sees a host). `?query`, `#fragment` and a segment's `;params` are cut; `%XX` is decoded,
/// an invalid escape (`%zz`) left as it is. An encoded `/` or NUL names no file: an error.
/// None for a url that isn't `file:`. On Windows `file:///C:/dir/x` is `C:/dir/x`, and
/// `file:////server/share/x` the UNC path.
pub fn file_url_path(url: &str) -> Option<Result<PathBuf>> {
    let rest = url.get(..5).filter(|s| s.eq_ignore_ascii_case("file:")).map(|_| &url[5..])?;
    // `file:///x`, `file://localhost/x`, and with a login (`file://me@localhost/x`): /x
    let rest = match rest.strip_prefix("//") {
        Some(r) => {
            let (authority, path) = r.split_at(r.find('/').unwrap_or(r.len()));
            let host = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
            if host.is_empty() || host.eq_ignore_ascii_case("localhost") { path } else { r }
        }
        None => rest,
    };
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
    return Ok(PathBuf::from(drive_path(&String::from_utf8_lossy(&out))));
}

/// Whether `s` starts with a drive (`C:`) that a `/` or nothing follows
fn starts_with_drive(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':' && matches!(b.get(2), None | Some(b'/'))
}

/// A `file:` url's path as Windows names the file: `/C:/dir/x` is `C:/dir/x`
#[cfg_attr(unix, allow(dead_code))]
fn drive_path(path: &str) -> &str {
    path.strip_prefix('/').filter(|p| starts_with_drive(p)).unwrap_or(path)
}

/// A Windows path as a url spells it: `/` between its parts, and none of the `\\?\` that
/// canonicalize puts in front
#[cfg_attr(unix, allow(dead_code))]
fn windows_slashes(path: &str) -> String {
    let s = path.replace('\\', "/");
    match (s.strip_prefix("//?/UNC/"), s.strip_prefix("//?/")) {
        (Some(unc), _) => format!("//{unc}"),
        (None, Some(rest)) => rest.to_string(),
        (None, None) => s,
    }
}

/// What follows `file://` for a Windows path: `/C:/dir/x` for `C:\dir\x`, `//server/share/x`
/// for `\\server\share\x` (which `file_url_path` reads back as they were); a path with
/// neither is as on Unix
#[cfg_attr(unix, allow(dead_code))]
fn windows_url_path(path: &str) -> String {
    let s = windows_slashes(path);
    if starts_with_drive(&s) { format!("/{s}") } else { s }
}

/// A path %-encoded for a url, as URI::file encodes it: what isn't a letter, a digit or one
/// of `-._~!$&'()*+,=:@/` (so a space, `%`, `?`, `#`, `;` and non-ASCII bytes are). On
/// Windows the path's `\` are the url's `/`.
pub fn encode_path(path: &Path) -> String {
    #[cfg(unix)]
    let bytes = std::os::unix::ffi::OsStrExt::as_bytes(path.as_os_str()).to_vec();
    #[cfg(not(unix))]
    let bytes = windows_slashes(&path.to_string_lossy()).into_bytes();
    encode_bytes(&bytes)
}

fn encode_bytes(bytes: &[u8]) -> String {
    let mut s = String::new();
    for &b in bytes {
        if b.is_ascii_alphanumeric() || b"-._~!$&'()*+,=:@/".contains(&b) {
            s.push(b as char);
        } else {
            s.push_str(&format!("%{b:02X}"));
        }
    }
    s
}

/// `file:///abs`, encoded, for an absolute path; on Windows `file:///C:/dir/x` for `C:\dir\x`
pub fn file_url(path: &Path) -> String {
    #[cfg(unix)]
    return format!("file://{}", encode_path(path));
    #[cfg(not(unix))]
    return format!("file://{}", encode_bytes(windows_url_path(&path.to_string_lossy()).as_bytes()));
}

/// Whether NO_PROXY's entries take in a url's host (`rest`: what follows `scheme://`): `*`
/// takes in all; `example.com` or `.example.com` that host and its subdomains; an IP that
/// address, a CIDR block (`10.0.0.0/8`) those in it; `host:port` only that port
fn no_proxy_matches(entries: &[String], rest: &str, scheme: &str) -> bool {
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    let hostport = authority.rsplit_once('@').map_or(authority, |(_, h)| h).to_ascii_lowercase();
    let (host, port) = match hostport.strip_prefix('[') {
        Some(v6) => match v6.split_once(']') {
            Some((h, p)) => (h.to_string(), p.strip_prefix(':').and_then(|p| p.parse().ok())),
            None => return false,
        },
        None => match hostport.rsplit_once(':') {
            Some((h, p)) => (h.to_string(), p.parse().ok()),
            None => (hostport.clone(), None),
        },
    };
    let host = host.trim_end_matches('.');
    let port: u16 = port.unwrap_or(if scheme.eq_ignore_ascii_case("https") { 443 } else { 80 });
    let ip = host.parse::<std::net::IpAddr>().ok();
    entries.iter().any(|e| {
        if e == "*" {
            return true;
        }
        // an entry's port: `host:port`, `[v6]:port`; a bare IPv6 address has none
        let (name, want) = match e.strip_prefix('[') {
            Some(v6) => match v6.split_once(']') {
                Some((h, p)) => (h, p.strip_prefix(':').and_then(|p| p.parse::<u16>().ok())),
                None => (e.as_str(), None),
            },
            None if e.matches(':').count() == 1 => match e.split_once(':') {
                Some((h, p)) => (h, p.parse::<u16>().ok()),
                None => (e.as_str(), None),
            },
            None => (e.as_str(), None),
        };
        if want.is_some_and(|w| w != port) {
            return false;
        }
        if let (Some(ip), Some((net, bits))) = (ip, name.split_once('/')) {
            return match (net.parse::<std::net::IpAddr>(), bits.parse::<u32>()) {
                (Ok(std::net::IpAddr::V4(n)), Ok(b)) if b <= 32 => match ip {
                    std::net::IpAddr::V4(a) => b == 0 || (u32::from(a) ^ u32::from(n)) >> (32 - b) == 0,
                    _ => false,
                },
                (Ok(std::net::IpAddr::V6(n)), Ok(b)) if b <= 128 => match ip {
                    std::net::IpAddr::V6(a) => b == 0 || (u128::from(a) ^ u128::from(n)) >> (128 - b) == 0,
                    _ => false,
                },
                _ => false,
            };
        }
        let name = name.trim_start_matches("*.").trim_start_matches('.').trim_end_matches('.');
        if let (Some(ip), Ok(n)) = (ip, name.parse::<std::net::IpAddr>()) {
            return ip == n;
        }
        !name.is_empty() && (host == name || host.strip_suffix(name).is_some_and(|h| h.ends_with('.')))
    })
}

/// rustls with the root certificates built into caravan, and those the system trusts as well
/// (a company's CA, a TLS-inspecting proxy's; cpm #249): the PEM file `$SSL_CERT_FILE`
/// names and the directories of PEM files `$SSL_CERT_DIR` lists (as PATH lists its own), as
/// OpenSSL reads them, else the platform's store (`Verifier`). A file or directory that
/// can't be read, or holds no certificate, is said once and left out.
fn tls_config() -> std::sync::Arc<rustls::ClientConfig> {
    static CONFIG: std::sync::OnceLock<std::sync::Arc<rustls::ClientConfig>> = std::sync::OnceLock::new();
    CONFIG
        .get_or_init(|| {
            let mut roots = rustls::RootCertStore { roots: webpki_roots::TLS_SERVER_ROOTS.to_vec() };
            let named = add_named_roots(&mut roots, |k| std::env::var_os(k).filter(|v| !v.is_empty()));
            // ring, as ureq's own config has it (aws-lc-rs, the post-quantum one, builds C)
            #[allow(deprecated)]
            let provider = std::sync::Arc::new(rustls::crypto::ring::default_provider());
            let verifier = Verifier::new(roots, if named { Box::new(Vec::new) } else { Box::new(platform_roots) }, provider.clone());
            let config = rustls::ClientConfig::builder_with_provider(provider)
                .with_protocol_versions(&[&rustls::version::TLS12, &rustls::version::TLS13])
                .expect("ring supports TLS 1.2 and 1.3")
                .dangerous()
                .with_custom_certificate_verifier(std::sync::Arc::new(verifier))
                .with_no_client_auth();
            std::sync::Arc::new(config)
        })
        .clone()
}

/// SSL_CERT_FILE's and SSL_CERT_DIR's certificates into `roots`; whether either is set (as
/// OpenSSL, curl and rustls-native-certs read them, they replace the platform's store)
fn add_named_roots(roots: &mut rustls::RootCertStore, env: impl Fn(&str) -> Option<std::ffi::OsString>) -> bool {
    let (file, dirs) = (env("SSL_CERT_FILE"), env("SSL_CERT_DIR"));
    if let Some(file) = &file
        && let Err(e) = add_cert_file(roots, Path::new(file))
    {
        eprintln!("! SSL_CERT_FILE={}: {e:#}; leaving it out", Path::new(file).display());
    }
    for dir in dirs.iter().flat_map(std::env::split_paths).filter(|d| !d.as_os_str().is_empty()) {
        if let Err(e) = add_cert_dir(roots, &dir) {
            eprintln!("! SSL_CERT_DIR: {}: {e:#}", dir.display());
        }
    }
    file.is_some() || dirs.is_some()
}

/// The platform's trusted certificates (rustls-native-certs): the macOS keychains' trust
/// settings, the Windows store, the CA bundle and directory a Linux distribution keeps
/// (where update-ca-certificates puts a company's CA). What can't be read is left out, and
/// CARAVAN_TRACE says why.
fn platform_roots() -> Vec<rustls::pki_types::CertificateDer<'static>> {
    let started = std::time::Instant::now();
    let found = rustls_native_certs::load_native_certs();
    crate::trace::mark(|| format!("{} certificates from the system's store in {:.1}ms", found.certs.len(), started.elapsed().as_secs_f64() * 1000.0));
    for e in &found.errors {
        crate::trace::mark(|| format!("the system's certificate store: {e}"));
    }
    found.certs
}

/// What reads the system's roots, when `Verifier` first needs them
type Loader = Box<dyn Fn() -> Vec<rustls::pki_types::CertificateDer<'static>> + Send + Sync>;

/// A server's certificate checked against caravan's roots first, and only when none of them
/// issued it (`UnknownIssuer`) against the system's: reading the platform's store costs
/// ~80ms on macOS (the keychains), which a run that reaches only public hosts shouldn't
/// pay. The system's store is read once, the first time it's needed.
struct Verifier {
    builtin: std::sync::Arc<rustls::client::WebPkiServerVerifier>,
    system: std::sync::OnceLock<Option<std::sync::Arc<rustls::client::WebPkiServerVerifier>>>,
    load: Loader,
    provider: std::sync::Arc<rustls::crypto::CryptoProvider>,
}

impl std::fmt::Debug for Verifier {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Verifier").finish_non_exhaustive()
    }
}

impl Verifier {
    fn new(roots: rustls::RootCertStore, load: Loader, provider: std::sync::Arc<rustls::crypto::CryptoProvider>) -> Verifier {
        let builtin = rustls::client::WebPkiServerVerifier::builder_with_provider(std::sync::Arc::new(roots), provider.clone()).build().expect("caravan's roots aren't empty");
        Verifier { builtin, system: std::sync::OnceLock::new(), load, provider }
    }

    /// The verifier with the system's roots; None when it has none
    fn system(&self) -> Option<&rustls::client::WebPkiServerVerifier> {
        self.system
            .get_or_init(|| {
                let mut roots = rustls::RootCertStore::empty();
                roots.add_parsable_certificates((self.load)());
                rustls::client::WebPkiServerVerifier::builder_with_provider(std::sync::Arc::new(roots), self.provider.clone()).build().ok()
            })
            .as_deref()
    }
}

impl rustls::client::danger::ServerCertVerifier for Verifier {
    fn verify_server_cert(
        &self,
        end_entity: &rustls::pki_types::CertificateDer<'_>,
        intermediates: &[rustls::pki_types::CertificateDer<'_>],
        server_name: &rustls::pki_types::ServerName<'_>,
        ocsp: &[u8],
        now: rustls::pki_types::UnixTime,
    ) -> std::result::Result<rustls::client::danger::ServerCertVerified, rustls::Error> {
        match self.builtin.verify_server_cert(end_entity, intermediates, server_name, ocsp, now) {
            Err(e @ rustls::Error::InvalidCertificate(rustls::CertificateError::UnknownIssuer)) => match self.system() {
                // the system's error when it knows the issuer (the name doesn't match, say)
                Some(system) => match system.verify_server_cert(end_entity, intermediates, server_name, ocsp, now) {
                    Err(rustls::Error::InvalidCertificate(rustls::CertificateError::UnknownIssuer)) => Err(e),
                    r => r,
                },
                None => Err(e),
            },
            r => r,
        }
    }

    fn verify_tls12_signature(&self, message: &[u8], cert: &rustls::pki_types::CertificateDer<'_>, dss: &rustls::DigitallySignedStruct) -> std::result::Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        self.builtin.verify_tls12_signature(message, cert, dss)
    }

    fn verify_tls13_signature(&self, message: &[u8], cert: &rustls::pki_types::CertificateDer<'_>, dss: &rustls::DigitallySignedStruct) -> std::result::Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        self.builtin.verify_tls13_signature(message, cert, dss)
    }

    fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
        self.builtin.supported_verify_schemes()
    }
}

/// The certificates of the PEM files in a directory into `roots`, as OpenSSL's `-CApath`
/// (a `c_rehash` directory: its hash-named links and the files they name are read once).
/// Its certificates count even when one of its files can't be read, which is said.
fn add_cert_dir(roots: &mut rustls::RootCertStore, dir: &Path) -> Result<()> {
    if !dir.is_dir() {
        bail!("no such directory");
    }
    let found = rustls_native_certs::load_certs_from_paths(None, Some(dir));
    let (added, _) = roots.add_parsable_certificates(found.certs);
    if let Some(e) = found.errors.first() {
        bail!("{e}");
    }
    if added == 0 {
        bail!("no certificate in it");
    }
    Ok(())
}

/// The certificates of a PEM file into `roots`
fn add_cert_file(roots: &mut rustls::RootCertStore, file: &Path) -> Result<()> {
    use rustls::pki_types::{pem::PemObject, CertificateDer};
    let certs = CertificateDer::pem_file_iter(file).map_err(|e| anyhow!("{e}"))?.collect::<std::result::Result<Vec<_>, _>>().map_err(|e| anyhow!("{e}"))?;
    let (added, _) = roots.add_parsable_certificates(certs);
    if added == 0 {
        bail!("no certificate in it");
    }
    Ok(())
}

enum Fail {
    /// worth another try: the connection, a 5xx or 429, a body cut short
    Retry(std::io::Error),
    Fatal(anyhow::Error),
}

/// The error of a fetch that got nothing usable from the server, every retry included: it
/// couldn't be reached (directly or through the proxy), timed out, answered 5xx or 429, or
/// sent a body that isn't what was asked for (`mirror_checked`). Not a 4xx.
#[derive(Debug)]
pub struct Unreachable(String);

impl std::fmt::Display for Unreachable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Unreachable {}

impl From<ureq::Error> for Fail {
    fn from(e: ureq::Error) -> Fail {
        match e {
            ureq::Error::Status(code, r) if code >= 500 || code == 429 => Fail::Retry(std::io::Error::other(format!("{code} {}", r.status_text()))),
            ureq::Error::Status(code, r) => Fail::Fatal(anyhow!("{code} {}", r.status_text())),
            e @ ureq::Error::Transport(_) => Fail::Retry(std::io::Error::other(e.to_string())),
        }
    }
}

/// The wait before retry `n` (0-based): 1s, 3s, 9s, 27s, then 30s each
fn backoff(n: u32) -> Duration {
    Duration::from_secs(3u64.saturating_pow(n).min(30))
}

/// Run a fetch, trying it `retries` more times (after 1s, 3s, 9s, ... `backoff`) when it
/// failed in a way that can pass
fn retrying<T>(url: &str, retries: u32, mut f: impl FnMut() -> Result<T, Fail>) -> Result<T> {
    let mut n = 0;
    loop {
        match f() {
            Ok(v) => return Ok(v),
            Err(Fail::Fatal(e)) => return Err(e),
            Err(Fail::Retry(e)) if n >= retries => return Err(Unreachable(e.to_string()).into()),
            Err(Fail::Retry(e)) => {
                let wait = backoff(n);
                crate::trace::mark(|| format!("retrying {url} in {}s: {e}", wait.as_secs()));
                std::thread::sleep(wait);
                n += 1;
            }
        }
    }
}

impl Http {
    /// A client that goes through the proxy the environment names, as curl, cpanm and cpm do:
    /// `https_proxy`/`HTTPS_PROXY` for https:// urls, `http_proxy`/`HTTP_PROXY` for http://,
    /// `all_proxy`/`ALL_PROXY` for either, except for the hosts in `no_proxy`/`NO_PROXY`.
    /// The proxy is an http one or a SOCKS one (`socks5://`, `socks5h://`, `socks4://`,
    /// `socks4a://`; cpanminus #633).
    /// It retries as CARAVAN_RETRIES says (`Settings::env`); a project's work, whose caravan.toml
    /// may say otherwise, uses `with_retries`.
    pub fn new() -> Http {
        Http::with_retries(crate::settings::Settings::env().retries())
    }

    /// A client (as `new`) that tries a fetch that failed in a way that can pass `retries`
    /// more times
    pub fn with_retries(retries: u32) -> Http {
        static NETRC: std::sync::OnceLock<std::sync::Arc<crate::netrc::Netrc>> = std::sync::OnceLock::new();
        let netrc = NETRC.get_or_init(|| std::sync::Arc::new(crate::netrc::Netrc::load(&|k| std::env::var(k).ok()))).clone();
        Http::with_env(|k| std::env::var(k).ok(), netrc, retries, (30, 120))
    }

    /// A client for what a run can do without: one try, and seconds rather than minutes to
    /// connect and to answer
    pub fn quick() -> Http {
        Http::with_env(|k| std::env::var(k).ok(), Default::default(), 0, (5, 10))
    }

    fn with_env(env: impl Fn(&str) -> Option<String>, netrc: std::sync::Arc<crate::netrc::Netrc>, retries: u32, (connect, read): (u64, u64)) -> Http {
        let builder = || {
            ureq::AgentBuilder::new()
                .user_agent(concat!("caravan/", env!("CARGO_PKG_VERSION")))
                .timeout_connect(Duration::from_secs(connect))
                .timeout_read(Duration::from_secs(read))
                .try_proxy_from_env(false)
                // redirects are followed in `call`, which decides where a login may go
                .redirects(0)
                .tls_config(tls_config())
        };
        let first = |names: &[&'static str]| names.iter().find_map(|&k| env(k).filter(|v| !v.trim().is_empty()).map(|v| (k, v.trim().to_string())));
        let via = |names: &[&'static str]| {
            first(names).map(|(k, v)| {
                let shown = format!("{k}={}", crate::log::mask_uri_passwords(&v));
                let (scheme, rest) = v.split_once("://").map_or((None, v.as_str()), |(s, r)| (Some(s.to_ascii_lowercase()), r));
                // socks5h is curl's name for SOCKS5 that leaves the host name to the proxy to
                // look up, which is what ureq's socks5 does (an IP address aside)
                let proto = match scheme.as_deref() {
                    None | Some("http") => Ok("http"),
                    Some("socks5h" | "socks5" | "socks") => Ok("socks5"),
                    Some(s @ ("socks4" | "socks4a")) => Ok(s),
                    Some(s) => Err(format!("{shown}: caravan talks to a proxy over http or SOCKS only, not {s}")),
                };
                let agent = proto.and_then(|p| ureq::Proxy::new(format!("{p}://{rest}")).map(|p| builder().proxy(p).build()).map_err(|e| format!("{shown}: {e}")));
                Via { shown, agent }
            })
        };
        let no_proxy = first(&["no_proxy", "NO_PROXY"])
            .map(|(_, v)| v.split(',').map(|e| e.trim().to_ascii_lowercase()).filter(|e| !e.is_empty()).collect())
            .unwrap_or_default();
        Http {
            agent: builder().build(),
            http_proxy: via(&["http_proxy", "HTTP_PROXY", "all_proxy", "ALL_PROXY"]),
            https_proxy: via(&["https_proxy", "HTTPS_PROXY", "all_proxy", "ALL_PROXY"]),
            no_proxy,
            retries,
            netrc,
        }
    }

    /// The agent for a url, and the proxy it goes through (None: directly)
    fn agent_for(&self, url: &str) -> Result<(&ureq::Agent, Option<&str>), Fail> {
        let (scheme, rest) = url.split_once("://").unwrap_or(("", url));
        let via = match scheme.to_ascii_lowercase().as_str() {
            "https" => self.https_proxy.as_ref(),
            "http" => self.http_proxy.as_ref(),
            _ => None,
        };
        let Some(via) = via.filter(|_| !no_proxy_matches(&self.no_proxy, rest, scheme)) else {
            return Ok((&self.agent, None));
        };
        match &via.agent {
            Ok(a) => Ok((a, Some(&via.shown))),
            Err(e) => Err(Fail::Fatal(anyhow!("{e}"))),
        }
    }

    /// A failed call's error, saying which proxy it went through: a refused connection is
    /// the proxy's, and isn't tried again (a dead proxy stays dead for the next second)
    fn failed(e: ureq::Error, proxy: Option<&str>) -> Fail {
        let refused = matches!(&e, ureq::Error::Transport(t) if t.kind() == ureq::ErrorKind::ConnectionFailed);
        match (Fail::from(e), proxy) {
            // not worth another try, but the server wasn't reached: `Unreachable`
            (Fail::Retry(e), Some(p)) if refused => Fail::Fatal(Unreachable(format!("{e} (through the proxy {p})")).into()),
            (Fail::Retry(e), Some(p)) => Fail::Retry(std::io::Error::other(format!("{e} (through the proxy {p})"))),
            (Fail::Fatal(e), Some(p)) => Fail::Fatal(e.context(format!("through the proxy {p}"))),
            (f, None) => f,
        }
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
        crate::trace::HTTP_REQUESTS.add(1);
        retrying(url, self.retries, || {
            let (resp, proxy, _) = self.call(url, &[], None)?;
            match resp {
                Ok(resp) => {
                    let mut buf = vec![];
                    body(url, resp).read_to_end(&mut buf).map_err(Fail::Retry)?;
                    Ok(Some(buf))
                }
                Err(ureq::Error::Status(404, _)) | Err(ureq::Error::Status(410, _)) => Ok(None),
                Err(e) => Err(Http::failed(e, proxy)),
            }
        })
    }

    /// A GET; api.github.com gets $CARAVAN_GITHUB_TOKEN when it's set (its unauthenticated
    /// rate limit is 60 an hour per IP, which shared CI runners run out of). Only caravan's
    /// own variable: a GITHUB_TOKEN or GH_TOKEN in the environment is never sent. It asks for
    /// gzip, except for a file that's compressed already (see `body`).
    /// With `auth` false (a redirect to somewhere else) no login is sent. `gzip`: whether
    /// to ask for it, decided by the url the fetch started with, which is also what its
    /// body is decoded by (`body`), wherever a redirect leads.
    fn request(&self, url: &str, auth: bool, gzip: bool) -> Result<(ureq::Request, Option<&str>), Fail> {
        let (agent, proxy) = self.agent_for(url)?;
        let mut req = agent.get(url);
        if gzip {
            req = req.set("Accept-Encoding", "gzip");
        }
        if !auth {
            return Ok((req, proxy));
        }
        if let Some(auth) = self.netrc_auth(url) {
            req = req.set("Authorization", &auth);
        }
        if url.starts_with("https://api.github.com/")
            && let Some(token) = std::env::var("CARAVAN_GITHUB_TOKEN").ok().filter(|t| !t.is_empty())
        {
            req = req.set("Authorization", &format!("Bearer {token}"));
        }
        Ok((req, proxy))
    }

    /// Send a GET for `url` with `headers`, following up to five redirects. A redirect gets
    /// the login (a .netrc entry, the url's own user and password) only when it stays on
    /// the url's scheme, host and port, or moves from http to https on the same host: a
    /// server on another port of the host is another server. The response, or ureq's error
    /// for a 4xx or 5xx, the proxy the last request went through, and the url that answered.
    ///
    /// `headers` go to every request, or with `headers_for` (a url without its login,
    /// `sans_login`) only to that url: a copy's validators are the server's that sent the
    /// copy, and no other's. A redirect that names no place to go, and any other 3xx but a
    /// 304, is an error: its body isn't the file.
    #[allow(clippy::type_complexity)]
    fn call(&self, url: &str, headers: &[(&str, String)], headers_for: Option<&str>) -> Result<(std::result::Result<ureq::Response, ureq::Error>, Option<&str>, String), Fail> {
        let mut at = url.to_string();
        for _ in 0..=5 {
            let (mut req, proxy) = self.request(&at, at == url || same_server(url, &at), !compressed_file(url))?;
            if headers_for.is_none_or(|u| u == sans_login(&at)) {
                for (k, v) in headers {
                    req = req.set(k, v);
                }
            }
            let resp = match req.call() {
                Ok(resp) if matches!(resp.status(), 301 | 302 | 303 | 307 | 308) => resp,
                Ok(resp) if (300..400).contains(&resp.status()) && resp.status() != 304 => {
                    return Err(Fail::Fatal(anyhow!("{} {}: not a response caravan can follow", resp.status(), resp.status_text())));
                }
                r => return Ok((r, proxy, at)),
            };
            let from = url::Url::parse(&at).ok();
            let Some(mut next) = resp.header("Location").and_then(|l| from?.join(l).ok()).filter(|n| matches!(n.scheme(), "http" | "https")) else {
                return Err(Fail::Fatal(anyhow!("{} {} without a Location caravan can follow", resp.status(), resp.status_text())));
            };
            // the url's own login goes along where a login may
            match url::Url::parse(url) {
                Ok(first) if same_server(url, next.as_str()) && next.username().is_empty() => {
                    let _ = next.set_username(first.username());
                    let _ = next.set_password(first.password());
                }
                Ok(_) if !same_server(url, next.as_str()) => {
                    let _ = next.set_username("");
                    let _ = next.set_password(None);
                }
                _ => {}
            }
            at = next.into();
        }
        Err(Fail::Fatal(anyhow!("too many redirects")))
    }

    /// `Authorization: Basic` for an http(s) url whose host has a login in .netrc, when the
    /// url has no password of its own (with a user, the entry for that user). Over plain
    /// http it's sent too, as curl sends it (a DarkPAN on a private network), and said once
    /// per host. A redirect to another server doesn't carry it (`call`).
    fn netrc_auth(&self, url: &str) -> Option<String> {
        let (scheme, rest) = url.split_once("://")?;
        let scheme = scheme.to_ascii_lowercase();
        if scheme != "http" && scheme != "https" {
            return None;
        }
        let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
        let (userinfo, hostport) = authority.rsplit_once('@').map_or((None, authority), |(u, h)| (Some(u), h));
        if userinfo.is_some_and(|u| u.contains(':')) {
            return None;
        }
        let host = match hostport.strip_prefix('[') {
            Some(v6) => v6.split(']').next().unwrap_or_default(),
            None => hostport.rsplit_once(':').filter(|(_, p)| p.chars().all(|c| c.is_ascii_digit())).map_or(hostport, |(h, _)| h),
        };
        match self.netrc.lookup(host, userinfo)? {
            crate::netrc::Found::Login { login, password } => {
                if scheme == "http" {
                    say_once(format!("http {host}"), || format!("! sending the .netrc password for {host} over plain http"));
                }
                Some(format!("Basic {}", crate::netrc::basic(login, password)))
            }
            crate::netrc::Found::Refused { path, why } => {
                say_once(format!("refused {}", path.display()), || format!("! {}: {why}; its login for {host} isn't used", path.display()));
                None
            }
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
        let tmp = crate::atomic::temp_path(dest);
        // the temp file goes whatever happens: a transfer cut short, a 404, a failed copy
        let got = self.download_to(url, &tmp).and_then(|found| {
            if found {
                crate::platform::rename(&tmp, dest)?;
            }
            Ok(found)
        });
        if !matches!(got, Ok(true)) {
            let _ = std::fs::remove_file(&tmp);
        }
        got
    }

    fn download_to(&self, url: &str, tmp: &Path) -> Result<bool> {
        let web = test_web_archive(url);
        let url = web.as_deref().unwrap_or(url);
        if let Some(p) = file_url_path(url) {
            let p = p?;
            if !p.exists() {
                return Ok(false);
            }
            std::fs::copy(&p, tmp).with_context(|| format!("copying {}", p.display()))?;
            return Ok(true);
        }
        retrying(url, self.retries, || {
            let (resp, proxy, _) = self.call(url, &[], None)?;
            match resp {
                Ok(resp) => {
                    let mut f = std::fs::File::create(tmp).map_err(|e| Fail::Fatal(e.into()))?;
                    std::io::copy(&mut body(url, resp), &mut f).map_err(Fail::Retry)?;
                    Ok(true)
                }
                Err(ureq::Error::Status(404, _)) | Err(ureq::Error::Status(410, _)) => Ok(false),
                Err(e) => Err(Http::failed(e, proxy)),
            }
        })
    }

    /// A conditional download (a mirror's 02packages, the advisory feeds): it sends back the
    /// validators the server gave for the copy, its ETag and Last-Modified, kept in
    /// `<dest>.validators`, and fetches the file whole when there are none. Not the copy's
    /// mtime: that's when it was downloaded, so a newer index published with an older mtime
    /// (a private mirror synced with `rsync -t`) would never be fetched, and a server that
    /// compares If-Modified-Since exactly (nginx does) never matches it.
    pub fn mirror(&self, url: &str, dest: &Path) -> Result<bool> {
        self.mirror_checked(url, dest, &|_| Ok(()))
    }

    /// `mirror`, with a look at what was downloaded before it replaces the copy: `check`
    /// reads the new file where it's written and says why it's no good. A body that fails
    /// it leaves the copy and its validators as they were, and is an `Unreachable` error:
    /// the server answered, with something else (a login page, a file cut short).
    ///
    /// The validators are kept with the url that sent the copy (the last of a chain of
    /// redirects) and go back to that url alone. The copy and its validators are replaced
    /// together under a lock on their directory, so two refreshes at once don't leave one's
    /// copy with the other's validators.
    pub fn mirror_checked(&self, url: &str, dest: &Path, check: &dyn Fn(&Path) -> std::result::Result<(), String>) -> Result<bool> {
        let web = test_web_index(url);
        let url = web.as_deref().unwrap_or(url);
        if file_url_path(url).is_some() {
            forget_validators(dest);
            return self.download(url, dest);
        }
        if let Some(dir) = dest.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let have = dest.exists();
        let mut headers: Vec<(&str, String)> = vec![];
        let stored = if have { std::fs::read_to_string(validators_path(dest)).ok() } else { None };
        let mut lines = stored.as_deref().unwrap_or_default().lines();
        let (etag, modified, sent_by) = (lines.next().unwrap_or_default(), lines.next().unwrap_or_default(), lines.next().unwrap_or_default());
        // a file written before the url was kept: the url asked for
        let sent_by = if sent_by.trim().is_empty() { sans_login(url) } else { sent_by.trim().to_string() };
        if stored.is_some() {
            // what the server sent, as it was: a mismatched If-Modified-Since next to a
            // matching If-None-Match gets nginx's 200
            if !etag.trim().is_empty() {
                headers.push(("If-None-Match", etag.trim().to_string()));
            }
            if !modified.trim().is_empty() {
                headers.push(("If-Modified-Since", modified.trim().to_string()));
            }
        }
        crate::trace::HTTP_REQUESTS.add(1);
        crate::trace::mark(|| format!("mirror {url}"));
        retrying(url, self.retries, || {
            let (resp, proxy, at) = self.call(url, &headers, Some(&sent_by))?;
            match resp {
                // ureq turns only 4xx/5xx into errors: a 304 comes back as a response with an
                // empty body, which must not replace the copy. The copy is as new as the
                // server's: its validators say when that was last asked (`checked_at`), and
                // the copy keeps its mtime, so the index table built from it stays good
                Ok(resp) if resp.status() == 304 && have => {
                    if filetime_now(&validators_path(dest)).is_err() {
                        let _ = filetime_now(dest);
                    }
                    Ok(true)
                }
                Ok(resp) if resp.status() == 304 => Err(Fail::Fatal(anyhow!("304 Not Modified, with no copy to keep"))),
                Ok(resp) => {
                    let [etag, modified] = [resp.header("ETag"), resp.header("Last-Modified")].map(|h| h.unwrap_or_default().to_string());
                    let mut reader = body(url, resp);
                    let tmp = crate::atomic::temp_path(dest);
                    let copied = std::fs::File::create(&tmp).map_err(|e| Fail::Fatal(e.into())).and_then(|mut f| std::io::copy(&mut reader, &mut f).map_err(Fail::Retry));
                    if let Err(e) = copied {
                        let _ = std::fs::remove_file(&tmp);
                        return Err(e);
                    }
                    if let Err(why) = check(&tmp) {
                        let _ = std::fs::remove_file(&tmp);
                        return Err(Fail::Fatal(Unreachable(format!("{} sent something else: {why}", crate::log::redact_uri(&sans_login(&at)))).into()));
                    }
                    let _both = dest.parent().and_then(|d| crate::atomic::FileLock::lock_dir(d).ok());
                    crate::platform::rename(&tmp, dest).map_err(|e| Fail::Fatal(e.into()))?;
                    // the copy's validators: none (a server that sends neither) means the next
                    // request fetches it whole; one that can't be written, the same
                    if etag.is_empty() && modified.is_empty() || crate::atomic::write_atomic(&validators_path(dest), format!("{etag}\n{modified}\n{}\n", sans_login(&at)), false).is_err() {
                        forget_validators(dest);
                    }
                    Ok(true)
                }
                Err(ureq::Error::Status(404, _)) | Err(ureq::Error::Status(410, _)) => Ok(false),
                Err(e) => Err(Http::failed(e, proxy)),
            }
        })
    }
}

/// `url` without a user and password: what a copy's validators are kept under, so no
/// password is written next to it
fn sans_login(url: &str) -> String {
    match url::Url::parse(url) {
        Ok(mut u) => {
            let _ = u.set_username("");
            let _ = u.set_password(None);
            u.into()
        }
        Err(_) => url.to_string(),
    }
}

/// Whether a redirect from `from` to `to` stays with the same server: the same scheme, host
/// and port, or the host's https from its http, each on its default port
fn same_server(from: &str, to: &str) -> bool {
    let (Ok(a), Ok(b)) = (url::Url::parse(from), url::Url::parse(to)) else { return false };
    a.host_str() == b.host_str()
        && (a.scheme() == b.scheme() && a.port_or_known_default() == b.port_or_known_default() || a.scheme() == "http" && b.scheme() == "https" && a.port().is_none() && b.port().is_none())
}

/// A note on stderr, once a run for each `key`
pub(crate) fn say_once(key: String, text: impl FnOnce() -> String) {
    static SAID: std::sync::Mutex<Option<std::collections::HashSet<String>>> = std::sync::Mutex::new(None);
    if SAID.lock().unwrap().get_or_insert_default().insert(key) && !crate::event::errors_only() {
        crate::event::warn(&text());
    }
}

/// A url for a file that's compressed already (a tarball, 02packages.details.txt.gz): no
/// Accept-Encoding, and its body is kept as it comes. Apache mirrors label a .gz file with
/// `Content-Encoding: gzip` (or x-gzip) by its extension, and decoding that would save the
/// .tar under the .tar.gz's name. (Why caravan decodes gzip itself: ureq's gzip feature
/// decodes whatever is labelled, with no way to turn it off for one request.)
fn compressed_file(url: &str) -> bool {
    let path = url.split(['?', '#']).next().unwrap_or_default().to_ascii_lowercase();
    [".gz", ".tgz", ".bz2", ".tbz", ".xz", ".txz", ".zip", ".zst"].iter().any(|e| path.ends_with(e))
}

/// A response's body, gzip-decoded when the server sent `Content-Encoding: gzip` for a
/// request that asked for it
fn body(url: &str, resp: ureq::Response) -> Box<dyn Read + Send + Sync> {
    let gzip = !compressed_file(url) && resp.header("Content-Encoding").is_some_and(|e| e.trim().eq_ignore_ascii_case("gzip") || e.trim().eq_ignore_ascii_case("x-gzip"));
    let reader = resp.into_reader();
    if gzip { Box::new(flate2::read::MultiGzDecoder::new(reader)) } else { reader }
}

fn validators_path(dest: &Path) -> PathBuf {
    let mut s = dest.as_os_str().to_owned();
    s.push(".validators");
    PathBuf::from(s)
}

/// Drop what `Http::mirror` kept for `dest`, so its next request fetches it whole (for a
/// copy that turned out bad, or was replaced)
pub fn forget_validators(dest: &Path) {
    let _ = std::fs::remove_file(validators_path(dest));
}

/// When `Http::mirror` last had `dest` from the server, or found it unchanged there
pub fn checked_at(dest: &Path) -> Option<std::time::SystemTime> {
    let at = |p: &Path| p.metadata().and_then(|m| m.modified()).ok();
    at(dest).max(at(&validators_path(dest))).filter(|_| dest.exists())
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



/// CARAVAN_TEST_WEB=DIR: a CPAN host's index (`/modules/02packages.details.txt.gz`, of
/// cpan.metacpan.org, the default mirror) from DIR/public/<host>/modules, when the test wrote
/// one there (`Caravan::Test::Web->public_index`), so a test can stand in for public CPAN's
/// 02packages. Without it, the index is fetched as it always is.
fn test_web_index(url: &str) -> Option<String> {
    let dir = std::env::var_os("CARAVAN_TEST_WEB").filter(|d| !d.is_empty())?;
    let (host, rest) = crate::indexes::CPAN_ARCHIVES.iter().find_map(|h| Some((h, url.strip_prefix(h)?.strip_prefix("/modules/")?)))?;
    let file = Path::new(&dir).join("public").join(host.strip_prefix("https://").unwrap_or(host)).join("modules").join(rest);
    file.is_file().then(|| file_url(&file))
}

/// CARAVAN_TEST_WEB=DIR (caravan's tests): each of CPAN's archive hosts (www.cpan.org,
/// cpan.metacpan.org, backpan) serves DIR/<host>/authors/id, as `cooldown::web` stands DIR in
/// for MetaCPAN and cpanmetadb, so a release found in the stand-in's history is downloaded
/// from it, and a test can leave a release off some of the hosts
fn test_web_archive(url: &str) -> Option<String> {
    let dir = std::env::var_os("CARAVAN_TEST_WEB").filter(|d| !d.is_empty())?;
    let (host, rest) = crate::indexes::CPAN_ARCHIVES.iter().find_map(|h| Some((h, url.strip_prefix(h)?.strip_prefix("/authors/id/")?)))?;
    let host = host.strip_prefix("https://").unwrap_or(host);
    Some(file_url(&Path::new(&dir).join(host).join("authors/id").join(rest)))
}

#[cfg(test)]
mod tests {
    #[test]
    fn date() {
        let t = std::time::UNIX_EPOCH + std::time::Duration::from_secs(784111777);
        assert_eq!(super::httpdate(t), "Sun, 06 Nov 1994 08:49:37 GMT");
    }

    /// what URI 5.34's `URI->new($url)->file` gives (caravan reads `file://rel` as relative)
    #[test]
    fn file_url_path() {
        let ok = [
            ("file:patches/Foo%20Bar-1.0.tar.gz", "patches/Foo Bar-1.0.tar.gz"),
            ("file:///tmp/100%25/x", "/tmp/100%/x"),
            ("file:///x%zz", "/x%zz"),
            ("file:///a%ZZ%41", "/a%ZZA"),
            ("file:/abs%20x", "/abs x"),
            ("file://localhost/x", "/x"),
            // a login (masked in logs) on a local URL
            ("file://alice:pw@localhost/x", "/x"),
            ("file://me@/x", "/x"),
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

    /// a Windows path and its url: a drive, a UNC share, what canonicalize returns
    #[test]
    fn windows_file_urls() {
        let url = |p: &str| format!("file://{}", super::encode_bytes(super::windows_url_path(p).as_bytes()));
        assert_eq!(url(r"C:\Users\me\a b\Foo-1.0.tar.gz"), "file:///C:/Users/me/a%20b/Foo-1.0.tar.gz");
        assert_eq!(url("C:/pan"), "file:///C:/pan");
        assert_eq!(url(r"C:\"), "file:///C:/");
        assert_eq!(url(r"\\?\C:\pan\authors"), "file:///C:/pan/authors");
        assert_eq!(url(r"\\server\share\pan"), "file:////server/share/pan");
        assert_eq!(url(r"\\?\UNC\server\share\pan"), "file:////server/share/pan");
        assert_eq!(url(r"\proj\patches/x.tar.gz"), "file:///proj/patches/x.tar.gz");
        assert_eq!(super::windows_slashes(r"vendor\A-1.tar.gz"), "vendor/A-1.tar.gz");
        // read back
        assert_eq!(super::drive_path("/C:/pan/authors"), "C:/pan/authors");
        assert_eq!(super::drive_path("/c:"), "c:");
        assert_eq!(super::drive_path("C:/pan"), "C:/pan");
        assert_eq!(super::drive_path("//server/share/pan"), "//server/share/pan");
        for unix in ["/abs/x", "/C:x/y", "/ab:/x", "rel/C:/x", "/1:/x"] {
            assert_eq!(super::drive_path(unix), unix);
        }
    }

    /// on Windows itself: a path's url names the same file again
    #[test]
    #[cfg(windows)]
    fn windows_paths_round_trip() {
        use std::path::Path;
        let dir = std::env::temp_dir().canonicalize().unwrap();
        let url = super::file_url(&dir);
        assert!(url.starts_with("file:///") && !url.contains('\\') && !url.contains("%5C") && !url.contains('?'), "{url}");
        let back = super::file_url_path(&url).unwrap().unwrap();
        assert!(back.is_absolute() && back.is_dir(), "{}", back.display());
        assert_eq!(back.canonicalize().unwrap(), dir);
        assert_eq!(super::file_url(Path::new(r"C:\pan\a b")), "file:///C:/pan/a%20b");
        assert_eq!(super::file_url_path("file:///C:/pan/a%20b").unwrap().unwrap(), Path::new(r"C:\pan\a b"));
        assert_eq!(super::encode_path(Path::new(r"vendor\A-1.tar.gz")), "vendor/A-1.tar.gz");
    }

    /// An index published with a Last-Modified older than the copy (a private
    /// mirror synced with `rsync -t`) is still fetched: the copy's validators are the
    /// server's, not its download time. A copy with none is fetched whole; a 304 keeps it
    /// (ureq hands it back as a response, not an error)
    #[test]
    fn mirror_sends_the_servers_validators() {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            let mut reqs = vec![];
            for i in 0..4 {
                let (mut s, _) = listener.accept().unwrap();
                let mut buf = [0u8; 4096];
                let n = s.read(&mut buf).unwrap();
                reqs.push(String::from_utf8_lossy(&buf[..n]).to_lowercase());
                let resp = match i {
                    0 => "HTTP/1.1 200 OK\r\nLast-Modified: Wed, 01 Jan 2020 00:00:00 GMT\r\nContent-Length: 3\r\nConnection: close\r\n\r\nold",
                    // republished, still with an mtime older than the copy's download
                    1 => "HTTP/1.1 200 OK\r\nLast-Modified: Fri, 01 Jan 2021 00:00:00 GMT\r\nETag: \"v2\"\r\nContent-Length: 3\r\nConnection: close\r\n\r\nnew",
                    _ => "HTTP/1.1 304 Not Modified\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                };
                s.write_all(resp.as_bytes()).unwrap();
            }
            reqs
        });
        let dir = std::env::temp_dir().join(format!("caravan-http-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let dest = dir.join("02packages.details.txt");
        let url = format!("http://127.0.0.1:{port}/modules/02packages.details.txt");
        let http = super::Http::new();
        // a copy with no validators: fetched whole
        std::fs::write(&dest, "stale").unwrap();
        super::forget_validators(&dest);
        assert!(http.mirror(&url, &dest).unwrap());
        assert_eq!(std::fs::read_to_string(&dest).unwrap(), "old");
        assert!(http.mirror(&url, &dest).unwrap());
        assert_eq!(std::fs::read_to_string(&dest).unwrap(), "new", "the republished index");
        let mtime = std::fs::metadata(&dest).unwrap().modified().unwrap();
        std::thread::sleep(std::time::Duration::from_millis(20));
        assert!(http.mirror(&url, &dest).unwrap());
        assert_eq!(std::fs::read_to_string(&dest).unwrap(), "new", "the 304 kept it");
        assert_eq!(std::fs::metadata(&dest).unwrap().modified().unwrap(), mtime, "and its mtime (the index table's stamp)");
        assert!(super::checked_at(&dest).unwrap() > mtime, "the check is the validators'");
        // the validators that went with a copy go with it
        super::forget_validators(&dest);
        assert!(http.mirror(&url, &dest).unwrap());
        let reqs = server.join().unwrap();
        assert!(!reqs[0].contains("if-"), "{}", reqs[0]);
        assert!(reqs[1].contains("if-modified-since: wed, 01 jan 2020 00:00:00 gmt\r\n") && !reqs[1].contains("if-none-match"), "{}", reqs[1]);
        assert!(reqs[2].contains("if-none-match: \"v2\"\r\n") && reqs[2].contains("if-modified-since: fri, 01 jan 2021 00:00:00 gmt\r\n"), "{}", reqs[2]);
        assert!(!reqs[3].contains("if-"), "{}", reqs[3]);
        super::forget_validators(&dest);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// mirror: a gzipped body is decoded, the server's validators are kept and sent back as
    /// they were (not the copy's mtime), and the 304 keeps the copy
    #[test]
    fn mirror_gzip_and_validators() {
        use std::io::{Read, Write};
        let body = b"{\"live\":true}";
        let mut gz = flate2::write::GzEncoder::new(vec![], flate2::Compression::default());
        gz.write_all(body).unwrap();
        let gz = gz.finish().unwrap();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            let mut reqs = vec![];
            for i in 0..2 {
                let (mut s, _) = listener.accept().unwrap();
                let mut buf = [0u8; 4096];
                let n = s.read(&mut buf).unwrap();
                reqs.push(String::from_utf8_lossy(&buf[..n]).to_lowercase());
                if i == 0 {
                    let head = format!("HTTP/1.1 200 OK\r\nContent-Encoding: gzip\r\nETag: \"abc-1\"\r\nLast-Modified: Fri, 25 Dec 2026 19:05:54 GMT\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", gz.len());
                    s.write_all(head.as_bytes()).unwrap();
                    s.write_all(&gz).unwrap();
                } else {
                    s.write_all(b"HTTP/1.1 304 Not Modified\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").unwrap();
                }
            }
            reqs
        });
        let dir = std::env::temp_dir().join(format!("caravan-http-refresh-{}", std::process::id()));
        let dest = dir.join("feed.json");
        let url = format!("http://127.0.0.1:{port}/feed.json");
        let http = super::Http::new();
        assert!(http.mirror(&url, &dest).unwrap());
        assert_eq!(std::fs::read(&dest).unwrap(), body, "decoded");
        assert!(http.mirror(&url, &dest).unwrap());
        assert_eq!(std::fs::read(&dest).unwrap(), body, "the 304 kept it");
        let reqs = server.join().unwrap();
        assert!(reqs[0].contains("accept-encoding: gzip") && !reqs[0].contains("if-"), "{}", reqs[0]);
        assert!(reqs[1].contains("if-none-match: \"abc-1\"\r\n"), "{}", reqs[1]);
        assert!(reqs[1].contains("if-modified-since: fri, 25 dec 2026 19:05:54 gmt\r\n"), "{}", reqs[1]);
        super::forget_validators(&dest);
        let _ = std::fs::remove_file(&dest);
        let _ = std::fs::remove_dir(&dir);
    }

    /// One request per path, answered with a gzip-encoded body; the requests, lowercased
    fn gzip_server(paths: usize, body: &'static [u8]) -> (u16, std::thread::JoinHandle<Vec<String>>) {
        use std::io::{Read, Write};
        let mut gz = flate2::write::GzEncoder::new(vec![], flate2::Compression::default());
        gz.write_all(body).unwrap();
        let gz = gz.finish().unwrap();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            let mut reqs = vec![];
            for _ in 0..paths {
                let (mut s, _) = listener.accept().unwrap();
                let mut buf = [0u8; 4096];
                let n = s.read(&mut buf).unwrap();
                reqs.push(String::from_utf8_lossy(&buf[..n]).to_lowercase());
                let head = format!("HTTP/1.1 200 OK\r\nContent-Encoding: gzip\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", gz.len());
                s.write_all(head.as_bytes()).unwrap();
                s.write_all(&gz).unwrap();
            }
            reqs
        });
        (port, server)
    }

    /// mirror and get ask for gzip and keep the decoded body; a .gz file's body is kept as
    /// it comes, even labelled `Content-Encoding: gzip` (as Apache labels .gz files)
    #[test]
    fn gzip_decoded_except_for_compressed_files() {
        let (port, server) = gzip_server(4, b"{\"plain\":true}");
        let dir = std::env::temp_dir().join(format!("caravan-http-gzip-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let http = super::Http::new();
        let dest = dir.join("feed.json");
        // a fresh one, then one with a copy there (with no validators from the server: whole)
        assert!(http.mirror(&format!("http://127.0.0.1:{port}/feed.json"), &dest).unwrap());
        assert_eq!(std::fs::read(&dest).unwrap(), b"{\"plain\":true}");
        std::fs::write(&dest, "old").unwrap();
        assert!(http.mirror(&format!("http://127.0.0.1:{port}/feed.json"), &dest).unwrap());
        assert_eq!(std::fs::read(&dest).unwrap(), b"{\"plain\":true}");
        assert_eq!(http.get(&format!("http://127.0.0.1:{port}/x.json")).unwrap().unwrap(), b"{\"plain\":true}");
        let tgz = dir.join("Foo-1.0.tar.gz");
        assert!(http.download(&format!("http://127.0.0.1:{port}/Foo-1.0.tar.gz"), &tgz).unwrap());
        assert_eq!(&std::fs::read(&tgz).unwrap()[..2], &[0x1f, 0x8b], "still gzip");
        let reqs = server.join().unwrap();
        assert!(reqs[..3].iter().all(|r| r.contains("accept-encoding: gzip")), "{reqs:?}");
        assert!(!reqs[1].contains("if-"), "{}", reqs[1]);
        assert!(!reqs[3].contains("accept-encoding"), "{}", reqs[3]);
        let _ = std::fs::remove_dir_all(&dir);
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
        let dir = std::env::temp_dir().join(format!("caravan-http-part-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let dest = dir.join("Foo-1.0.tar.gz");
        assert!(super::Http::with_retries(2).download(&format!("http://127.0.0.1:{port}/Foo-1.0.tar.gz"), &dest).is_err());
        server.join().unwrap();
        let left: Vec<_> = std::fs::read_dir(&dir).unwrap().flatten().map(|e| e.file_name()).collect();
        assert!(left.is_empty(), "left behind: {left:?}");
        let _ = std::fs::remove_dir(&dir);
    }

    /// a 503 is tried again as many times as the client's retries say, and no more; a 404
    /// isn't tried again
    #[test]
    fn retries_as_set() {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            let mut paths = vec![];
            for i in 0..4 {
                let (mut s, _) = listener.accept().unwrap();
                let mut buf = [0u8; 4096];
                let n = s.read(&mut buf).unwrap();
                paths.push(String::from_utf8_lossy(&buf[..n]).split(' ').nth(1).unwrap_or_default().to_string());
                let resp = match i {
                    0 | 1 => "HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                    2 => "HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok",
                    _ => "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                };
                s.write_all(resp.as_bytes()).unwrap();
            }
            paths
        });
        let url = |p: &str| format!("http://127.0.0.1:{port}/{p}");
        let started = std::time::Instant::now();
        let e = super::Http::with_retries(0).get(&url("a")).unwrap_err().to_string();
        assert!(e.starts_with("503"), "{e}");
        assert!(started.elapsed() < std::time::Duration::from_millis(900), "no retry, no wait: {:?}", started.elapsed());
        assert_eq!(super::Http::with_retries(1).get(&url("b")).unwrap().as_deref(), Some(&b"ok"[..]), "the second try");
        assert!(super::Http::with_retries(3).get(&url("c")).unwrap().is_none(), "a 404 once");
        assert_eq!(server.join().unwrap(), ["/a", "/b", "/b", "/c"]);
        assert_eq!([0, 1, 2, 3, 4, 9].map(|n| super::backoff(n).as_secs()), [1, 3, 9, 27, 30, 30]);
    }

    /// a client seeing only these environment variables
    fn http_with(vars: &[(&str, &str)]) -> super::Http {
        let vars: Vec<(String, String)> = vars.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        let env = move |k: &str| vars.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone());
        let netrc = std::sync::Arc::new(crate::netrc::Netrc::load(&env));
        super::Http::with_env(env, netrc, crate::settings::RETRIES, (30, 120))
    }

    #[test]
    fn no_proxy_entries() {
        let e = |s: &str| s.split(',').map(|e| e.trim().to_ascii_lowercase()).collect::<Vec<_>>();
        let m = |list: &str, url: &str| {
            let (scheme, rest) = url.split_once("://").unwrap();
            super::no_proxy_matches(&e(list), rest, scheme)
        };
        assert!(m("*", "https://cpan.metacpan.org/x"));
        assert!(m("example.com", "https://example.com/x"));
        assert!(m("example.com", "https://Mirror.Example.COM./x"), "a subdomain, any case, a trailing dot");
        assert!(m(".example.com", "https://example.com/x"));
        assert!(!m("example.com", "https://notexample.com/x"), "a suffix only at a dot");
        assert!(!m("mirror.example.com", "https://example.com/x"));
        assert!(m("localhost, 127.0.0.1", "http://127.0.0.1:5000/x"));
        assert!(m("127.0.0.1:5000", "http://127.0.0.1:5000/x"));
        assert!(!m("127.0.0.1:5000", "http://127.0.0.1:5001/x"), "another port");
        assert!(m("example.com:443", "https://example.com/x"), "the scheme's port");
        assert!(m("10.0.0.0/8", "http://10.1.2.3/x"));
        assert!(!m("10.0.0.0/8", "http://11.1.2.3/x"));
        assert!(m("::1", "http://[::1]:8080/x"));
        assert!(m("[::1]:8080", "http://[::1]:8080/x"));
        assert!(m("fd00::/8", "http://[fd12::1]/x"));
        assert!(m("example.com", "https://user:pw@example.com/x"), "past the userinfo");
        assert!(!m("", "https://example.com/x"));
    }

    /// a dead proxy: the fetch fails, naming it; NO_PROXY's host is reached directly
    #[test]
    fn proxy_from_env() {
        let http = http_with(&[("HTTP_PROXY", "http://127.0.0.1:1"), ("https_proxy", "http://u:secret@127.0.0.1:1/")]);
        let started = std::time::Instant::now();
        let e = http.get("http://example.invalid/x").unwrap_err().to_string();
        assert!(e.contains("through the proxy HTTP_PROXY=http://127.0.0.1:1"), "{e}");
        // (Windows takes 2s to say a local port refused the connection)
        let once = std::time::Duration::from_secs(if cfg!(windows) { 3 } else { 1 });
        assert!(started.elapsed() < once, "a refused proxy isn't tried again: {:?}", started.elapsed());

        let (port, server) = gzip_server(1, b"direct");
        let got = http_with(&[("ALL_PROXY", "http://127.0.0.1:1"), ("NO_PROXY", "example.com, 127.0.0.1")]).get(&format!("http://127.0.0.1:{port}/x")).unwrap();
        assert_eq!(got.as_deref(), Some(&b"direct"[..]));
        server.join().unwrap();

        let e = http_with(&[("https_proxy", "https://127.0.0.1:1080")]).get("https://example.invalid/x").unwrap_err().to_string();
        assert!(e.contains("https_proxy=https://127.0.0.1:1080: caravan talks to a proxy over http or SOCKS only, not https"), "{e}");

        let started = std::time::Instant::now();
        let e = http_with(&[("ALL_PROXY", "SOCKS5H://127.0.0.1:1")]).get("http://example.invalid/x").unwrap_err().to_string();
        assert!(e.contains("through the proxy ALL_PROXY=SOCKS5H://127.0.0.1:1"), "{e}");
        assert!(started.elapsed() < once, "a refused SOCKS proxy isn't tried again: {:?}", started.elapsed());
    }

    #[test]
    fn proxy_named_masked() {
        let http = http_with(&[("https_proxy", "http://u:secret@127.0.0.1:1/")]);
        let e = http.get("https://example.invalid/x").unwrap_err().to_string();
        assert!(e.contains("through the proxy https_proxy=http://u:*****@127.0.0.1:1/"), "the password masked: {e}");
    }

    #[test]
    fn cert_file_errors() {
        let mut roots = rustls::RootCertStore::empty();
        assert!(super::add_cert_file(&mut roots, std::path::Path::new("/nonexistent/ca.pem")).is_err());
        let f = std::env::temp_dir().join(format!("caravan-http-ca-{}.pem", std::process::id()));
        std::fs::write(&f, "not a certificate\n").unwrap();
        let e = super::add_cert_file(&mut roots, &f).unwrap_err().to_string();
        let _ = std::fs::remove_file(&f);
        assert_eq!(e, "no certificate in it");
    }

    /// A CA and a certificate for `localhost` it issued, made with the openssl command (None
    /// without one): the CA's PEM file and the certificate's DER
    fn test_ca(dir: &std::path::Path) -> Option<(std::path::PathBuf, rustls::pki_types::CertificateDer<'static>)> {
        use rustls::pki_types::{pem::PemObject, CertificateDer};
        std::fs::create_dir_all(dir).unwrap();
        std::fs::write(dir.join("leaf.ext"), "basicConstraints=CA:FALSE\nsubjectAltName=DNS:localhost\nextendedKeyUsage=serverAuth\n").unwrap();
        let ec = ["-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:P-256", "-nodes"];
        let steps: [Vec<&str>; 3] = [
            [&["req", "-x509"][..], &ec, &["-keyout", "ca.key", "-out", "ca.pem", "-days", "2", "-subj", "/CN=caravan test CA", "-addext", "basicConstraints=critical,CA:TRUE", "-addext", "keyUsage=critical,keyCertSign"]].concat(),
            [&["req"][..], &ec, &["-keyout", "leaf.key", "-out", "leaf.csr", "-subj", "/CN=localhost"]].concat(),
            vec!["x509", "-req", "-in", "leaf.csr", "-CA", "ca.pem", "-CAkey", "ca.key", "-CAcreateserial", "-out", "leaf.pem", "-days", "2", "-extfile", "leaf.ext"],
        ];
        for args in steps {
            let ok = std::process::Command::new("openssl").args(args).current_dir(dir).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).status().is_ok_and(|s| s.success());
            if !ok {
                return None;
            }
        }
        let leaf = CertificateDer::from_pem_file(dir.join("leaf.pem")).unwrap();
        Some((dir.join("ca.pem"), leaf))
    }

    /// cpm #249: a server whose CA isn't among caravan's roots is trusted when the system's
    /// store has it (read only then), or SSL_CERT_DIR's directory does
    #[test]
    fn system_roots_are_trusted() {
        use rustls::client::danger::ServerCertVerifier;
        use rustls::pki_types::{pem::PemObject, CertificateDer, ServerName, UnixTime};
        let dir = std::env::temp_dir().join(format!("caravan-http-roots-{}", std::process::id()));
        let Some((ca, leaf)) = test_ca(&dir) else {
            eprintln!("skipped: no openssl command to make a CA with");
            return;
        };
        let ca_der = CertificateDer::from_pem_file(&ca).unwrap();
        #[allow(deprecated)]
        let provider = std::sync::Arc::new(rustls::crypto::ring::default_provider());
        let builtin = || rustls::RootCertStore { roots: webpki_roots::TLS_SERVER_ROOTS.to_vec() };
        let verify = |v: &super::Verifier, name: &'static str| v.verify_server_cert(&leaf, &[], &ServerName::try_from(name).unwrap(), &[], UnixTime::now());
        let unknown = |r: Result<_, rustls::Error>| matches!(r, Err(rustls::Error::InvalidCertificate(rustls::CertificateError::UnknownIssuer)));

        let none = super::Verifier::new(builtin(), Box::new(Vec::new), provider.clone());
        assert!(unknown(verify(&none, "localhost")), "not among caravan's roots");

        let asked = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let (n, c) = (asked.clone(), ca_der.clone());
        let system = super::Verifier::new(builtin(), Box::new(move || {
            n.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            vec![c.clone()]
        }), provider.clone());
        assert!(verify(&system, "localhost").is_ok(), "the system's store has its CA");
        assert!(verify(&system, "localhost").is_ok());
        assert_eq!(asked.load(std::sync::atomic::Ordering::Relaxed), 1, "the store is read once");
        let e = verify(&system, "other.example").unwrap_err();
        assert!(matches!(e, rustls::Error::InvalidCertificate(rustls::CertificateError::NotValidForName | rustls::CertificateError::NotValidForNameContext { .. })), "the system's own error: {e:?}");

        // SSL_CERT_DIR: a directory of PEM files, read with the built-in roots
        let certs = dir.join("certs");
        std::fs::create_dir_all(&certs).unwrap();
        std::fs::copy(&ca, certs.join("corp-ca.pem")).unwrap();
        let mut roots = builtin();
        let env = |dirs: String| move |k: &str| (k == "SSL_CERT_DIR").then(|| std::ffi::OsString::from(dirs.clone()));
        let listed = std::env::join_paths([std::path::Path::new("/nonexistent"), &certs]).unwrap();
        assert!(super::add_named_roots(&mut roots, env(listed.to_string_lossy().into_owned())), "named: no platform store");
        assert_eq!(roots.len(), webpki_roots::TLS_SERVER_ROOTS.len() + 1);
        assert!(verify(&super::Verifier::new(roots, Box::new(Vec::new), provider.clone()), "localhost").is_ok());
        let empty = dir.join("empty");
        std::fs::create_dir_all(&empty).unwrap();
        let mut roots = rustls::RootCertStore::empty();
        assert_eq!(super::add_cert_dir(&mut roots, &empty).unwrap_err().to_string(), "no certificate in it");
        assert_eq!(super::add_cert_dir(&mut roots, std::path::Path::new("/nonexistent")).unwrap_err().to_string(), "no such directory");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// a request through a proxy asks it for the whole url
    #[test]
    fn proxy_is_asked() {
        let (port, server) = gzip_server(1, b"proxied");
        let got = http_with(&[("http_proxy", &format!("127.0.0.1:{port}"))]).get("http://mirror.invalid/modules/x.json?q=1").unwrap();
        assert_eq!(got.as_deref(), Some(&b"proxied"[..]));
        let reqs = server.join().unwrap();
        assert!(reqs[0].starts_with("get http://mirror.invalid/modules/x.json?q=1 http/1.1"), "{reqs:?}");
    }

    /// A server answering each request with the next of `answers`; the requests, lowercased
    fn answering(answers: Vec<String>) -> (u16, std::thread::JoinHandle<Vec<String>>) {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            let mut reqs = vec![];
            for a in answers {
                let (mut s, _) = listener.accept().unwrap();
                let mut buf = [0u8; 4096];
                let n = s.read(&mut buf).unwrap();
                reqs.push(String::from_utf8_lossy(&buf[..n]).to_lowercase());
                s.write_all(a.as_bytes()).unwrap();
            }
            reqs
        });
        (port, server)
    }

    fn ok(body: &str) -> String {
        format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len())
    }

    /// a request's Authorization header, lowercased
    #[cfg_attr(not(unix), allow(dead_code))]
    fn auth(req: &str) -> Option<&str> {
        req.lines().find_map(|l| l.strip_prefix("authorization: "))
    }

    /// a netrc file with `mode`, and the client that reads it
    #[cfg(unix)]
    fn netrc_http(name: &str, text: &str, mode: u32) -> (super::Http, std::path::PathBuf) {
        use std::os::unix::fs::PermissionsExt;
        let f = std::env::temp_dir().join(format!("caravan-netrc-{name}-{}", std::process::id()));
        std::fs::write(&f, text).unwrap();
        std::fs::set_permissions(&f, std::fs::Permissions::from_mode(mode)).unwrap();
        (http_with(&[("NETRC", f.to_str().unwrap()), ("HOME", "/nonexistent")]), f)
    }

    /// a .netrc login is sent as Basic auth to its host only (and the url's user), not when
    /// the url has a password, and not to another host a redirect names
    #[cfg(unix)]
    #[test]
    fn netrc_login() {
        let (other, elsewhere) = answering(vec![ok("e")]);
        let moved = format!("HTTP/1.1 302 Found\r\nLocation: http://localhost:{other}/e\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
        let (port, server) = answering(vec![ok("a"), ok("b"), ok("c"), ok("d"), moved]);
        let (http, f) = netrc_http("login", "machine 127.0.0.1 login alice password s3cret\nmachine 127.0.0.1 login carol password c\nmachine localhost login lo password nope\n", 0o600);
        let got = |url: String| http.get(&url).unwrap().map(|b| String::from_utf8(b).unwrap());
        assert_eq!(got(format!("http://127.0.0.1:{port}/a")).as_deref(), Some("a"));
        assert_eq!(got(format!("http://carol@127.0.0.1:{port}/b")).as_deref(), Some("b"));
        assert_eq!(got(format!("http://bob:pw@127.0.0.1:{port}/c")).as_deref(), Some("c"));
        assert_eq!(got(format!("http://dave@127.0.0.1:{port}/d")).as_deref(), Some("d"));
        assert_eq!(got(format!("http://127.0.0.1:{port}/moved")).as_deref(), Some("e"));
        let _ = std::fs::remove_file(&f);
        let reqs = server.join().unwrap();
        let b = |l: &str, p: &str| format!("basic {}", crate::netrc::basic(l, p).to_lowercase());
        assert_eq!(auth(&reqs[0]), Some(b("alice", "s3cret").as_str()), "the host's first login");
        assert_eq!(auth(&reqs[1]), Some(b("carol", "c").as_str()), "the url's user's");
        assert_eq!(auth(&reqs[2]), Some(b("bob", "pw").as_str()), "the url's own password");
        assert_eq!(auth(&reqs[3]), Some(b("dave", "").as_str()), "a user with no login there: the url's, as ureq sends it");
        assert_eq!(auth(&reqs[4]), Some(b("alice", "s3cret").as_str()));
        assert_eq!(auth(&elsewhere.join().unwrap()[0]), None, "not to the redirect's host, though .netrc has one for it");
    }

    #[test]
    fn redirect_to_the_same_server() {
        let same = super::same_server;
        assert!(same("http://h:8080/a", "http://h:8080/b"));
        assert!(same("https://h/a", "https://h:443/b"));
        assert!(same("http://h/a", "https://h/a"), "the host's https");
        assert!(!same("http://h:8080/a", "http://h:9090/a"), "another port");
        assert!(!same("https://h/a", "http://h/a"), "down to http");
        assert!(!same("http://h:8080/a", "https://h/a"));
        assert!(!same("http://h/a", "http://other/a"));
    }

    /// a redirect that names no place to go, or another 3xx, is an error and not the file:
    /// the copy stays
    #[test]
    fn redirect_without_a_location_is_no_file() {
        let nowhere = "HTTP/1.1 302 Found\r\nContent-Length: 4\r\nConnection: close\r\n\r\noops".to_string();
        let choices = "HTTP/1.1 300 Multiple Choices\r\nContent-Length: 4\r\nConnection: close\r\n\r\noops".to_string();
        let odd = "HTTP/1.1 302 Found\r\nLocation: ftp://elsewhere/x\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_string();
        let (port, server) = answering(vec![nowhere, choices, odd]);
        let dir = std::env::temp_dir().join(format!("caravan-http-noloc-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let dest = dir.join("index");
        std::fs::write(&dest, "good").unwrap();
        let http = http_with(&[]);
        for _ in 0..3 {
            let e = http.mirror(&format!("http://127.0.0.1:{port}/index"), &dest).unwrap_err().to_string();
            assert!(e.starts_with("30"), "{e}");
            assert_eq!(std::fs::read_to_string(&dest).unwrap(), "good");
        }
        server.join().unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// a copy's validators go back to the url that sent the copy, the end of the redirects,
    /// and to no other; a body `check` turns down leaves the copy and its validators
    #[test]
    fn validators_stay_with_the_url_that_sent_them() {
        let tagged = |body: &str, tag: &str| format!("HTTP/1.1 200 OK\r\nETag: \"{tag}\"\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
        let not_modified = "HTTP/1.1 304 Not Modified\r\nConnection: close\r\n\r\n".to_string();
        let (cdn, cdn_server) = answering(vec![tagged("one", "v1"), not_modified, tagged("<html>", "v2")]);
        let moved = format!("HTTP/1.1 302 Found\r\nLocation: http://localhost:{cdn}/index\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
        let (port, server) = answering(vec![moved.clone(), moved.clone(), moved]);
        let dir = std::env::temp_dir().join(format!("caravan-http-sentby-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let dest = dir.join("index");
        let http = http_with(&[]);
        let url = format!("http://me:secret@127.0.0.1:{port}/index");
        let no_html = |p: &std::path::Path| if std::fs::read_to_string(p).unwrap().starts_with('<') { Err("a web page".to_string()) } else { Ok(()) };
        assert!(http.mirror_checked(&url, &dest, &no_html).unwrap());
        let kept = std::fs::read_to_string(super::validators_path(&dest)).unwrap();
        assert_eq!(kept, format!("\"v1\"\n\nhttp://localhost:{cdn}/index\n"));
        assert!(http.mirror_checked(&url, &dest, &no_html).unwrap(), "a 304 from where the copy came");
        let e = http.mirror_checked(&url, &dest, &no_html).unwrap_err();
        assert!(e.downcast_ref::<super::Unreachable>().is_some(), "{e}");
        assert!(e.to_string().contains("a web page") && !e.to_string().contains("secret"), "{e}");
        assert_eq!(std::fs::read_to_string(&dest).unwrap(), "one", "the copy is kept");
        assert_eq!(std::fs::read_to_string(super::validators_path(&dest)).unwrap(), kept, "with its validators");
        let (first, last) = (server.join().unwrap(), cdn_server.join().unwrap());
        assert!(first.iter().all(|r| !r.contains("if-none-match")), "nothing conditional to the url that redirects: {first:?}");
        assert!(!last[0].contains("if-none-match") && last[1].contains("if-none-match: \"v1\"") && last[2].contains("if-none-match: \"v1\""), "{last:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// a compressed file's url asks for no encoding, and that holds where a redirect leads,
    /// whose url may have no extension: the body is saved as it comes
    #[test]
    fn redirect_keeps_the_first_urls_encoding() {
        let (cdn, cdn_server) = answering(vec![ok("tarball")]);
        let moved = format!("HTTP/1.1 302 Found\r\nLocation: http://127.0.0.1:{cdn}/blob/1234\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
        let (port, server) = answering(vec![moved]);
        assert_eq!(http_with(&[]).get(&format!("http://127.0.0.1:{port}/Foo-1.0.tar.gz")).unwrap().as_deref(), Some(&b"tarball"[..]));
        server.join().unwrap();
        assert!(!cdn_server.join().unwrap()[0].contains("accept-encoding"), "no gzip asked of the redirect's url");
    }

    /// a proxy that refuses the connection isn't tried again, and is `Unreachable`, as a
    /// server that does is: a cached copy may stand in
    #[test]
    fn refused_proxy_is_unreachable() {
        let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let e = http_with(&[("http_proxy", &format!("127.0.0.1:{port}"))]).get("http://mirror.invalid/x").unwrap_err();
        assert!(e.downcast_ref::<super::Unreachable>().is_some(), "{e}");
        assert!(e.to_string().contains("through the proxy"), "{e}");
    }

    /// a .netrc others can read isn't used
    #[cfg(unix)]
    #[test]
    fn netrc_others_can_read() {
        let (port, server) = answering(vec![ok("a")]);
        let (http, f) = netrc_http("open", "machine 127.0.0.1 login alice password s3cret\n", 0o644);
        assert!(http.get(&format!("http://127.0.0.1:{port}/a")).unwrap().is_some());
        let _ = std::fs::remove_file(&f);
        assert_eq!(auth(&server.join().unwrap()[0]), None);
    }

    /// A SOCKS5 server (no auth) for one connection: it connects to 127.0.0.1 at the port
    /// asked for, whatever the host, and says which host and port it was asked for
    fn socks5_server() -> (u16, std::thread::JoinHandle<String>) {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            let (mut c, _) = listener.accept().unwrap();
            let mut head = [0u8; 2];
            c.read_exact(&mut head).unwrap();
            let mut methods = vec![0u8; head[1] as usize];
            c.read_exact(&mut methods).unwrap();
            c.write_all(&[5, 0]).unwrap();
            let mut req = [0u8; 4];
            c.read_exact(&mut req).unwrap();
            assert_eq!(&req[..3], &[5, 1, 0], "CONNECT");
            let host = match req[3] {
                3 => {
                    let mut n = [0u8; 1];
                    c.read_exact(&mut n).unwrap();
                    let mut name = vec![0u8; n[0] as usize];
                    c.read_exact(&mut name).unwrap();
                    String::from_utf8(name).unwrap()
                }
                1 => {
                    let mut ip = [0u8; 4];
                    c.read_exact(&mut ip).unwrap();
                    std::net::Ipv4Addr::from(ip).to_string()
                }
                t => panic!("address type {t}"),
            };
            let mut p = [0u8; 2];
            c.read_exact(&mut p).unwrap();
            let target_port = u16::from_be_bytes(p);
            let mut t = std::net::TcpStream::connect(("127.0.0.1", target_port)).unwrap();
            c.write_all(&[5, 0, 0, 1, 127, 0, 0, 1, 0, 0]).unwrap();
            let (mut c2, mut t2) = (c.try_clone().unwrap(), t.try_clone().unwrap());
            std::thread::spawn(move || {
                let _ = std::io::copy(&mut c2, &mut t2);
            });
            let _ = std::io::copy(&mut t, &mut c);
            format!("{host}:{target_port}")
        });
        (port, server)
    }

    /// a socks5h:// proxy is asked to connect to the url's host by name (cpanminus #633)
    #[test]
    fn socks_proxy() {
        let (port, server) = gzip_server(1, b"through socks");
        let (socks, proxy) = socks5_server();
        let got = http_with(&[("all_proxy", &format!("socks5h://127.0.0.1:{socks}"))]).get(&format!("http://mirror.invalid:{port}/x.json")).unwrap();
        assert_eq!(got.as_deref(), Some(&b"through socks"[..]));
        assert_eq!(proxy.join().unwrap(), format!("mirror.invalid:{port}"));
        assert!(server.join().unwrap()[0].starts_with("get /x.json http/1.1"), "asked for the path, not the url");
    }
}
