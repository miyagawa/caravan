//! Fetching a release: its download (the mirrors in order, checked against the lock), the
//! download cache, vendor/cache's archives for `--cached`, and the unpack.

use super::*;

/// `caravan install --cached`: the project's vendor/cache, whose archives stand in for the
/// ones a `url` names (nothing is downloaded)
pub(super) static VENDOR_ARCHIVES: Mutex<Option<PathBuf>> = Mutex::new(None);

/// The archives' hashes read so far this run (`archive_sha256`), by file
pub(super) fn archive_hashes() -> &'static Mutex<HashMap<PathBuf, String>> {
    static SEEN: OnceLock<Mutex<HashMap<PathBuf, String>>> = OnceLock::new();
    SEEN.get_or_init(Default::default)
}

pub(crate) fn set_vendor_archives(dir: PathBuf) {
    *VENDOR_ARCHIVES.lock().unwrap() = Some(dir);
}

pub(super) fn offline() -> bool {
    crate::sources::current().mode == crate::sources::Mode::Offline
}

/// Offline, the archive that stands in for the one at `url` (not a file's), which has the
/// PAUSE path `pathname`: vendor/cache's, else the download cache's
pub(super) fn offline_archive(url: &str, pathname: &str) -> Option<PathBuf> {
    let path = crate::dist::expand_pause_path(pathname);
    let vendored = VENDOR_ARCHIVES.lock().unwrap().as_ref().and_then(|v| {
        let root = v.join("authors/id");
        crate::dist::contained(&root, &root.join(&path)).ok()
    });
    let root = crate::dirs::cache_dir().join("dists");
    let cached = crate::dist::contained(&root, &root.join(cache_namespace(url)).join(&path)).ok();
    vendored.into_iter().chain(cached).find(|f| std::fs::metadata(f).is_ok_and(|m| m.is_file() && m.len() > 0))
}

/// The sha256 of an archive file; None when it can't be read. Kept for the run once read.
pub(super) fn archive_sha256(file: &Path) -> Option<String> {
    let seen = archive_hashes();
    if let Some(h) = seen.lock().unwrap().get(file) {
        return Some(h.clone());
    }
    let h = crate::perls::sha256_file(file).ok()?;
    seen.lock().unwrap().insert(file.to_path_buf(), h.clone());
    Some(h)
}

/// For the resolver's `url` pin: whether a build of the PAUSE release `pathname` may stand
/// for the archive at `url`, which has that PAUSE path. On public CPAN it's the release.
/// On any other host it is only when the download cache has the URL's archive and the
/// build was made from the same bytes; else the engine fetches it and decides
/// (`Engine::prebuilt`); offline, vendor/cache's archive or the download cache's is the
/// URL's. `variant`: the build is another host's archive of that name (`url_archive` in
/// its install.json), which is never public CPAN's release.
pub(crate) fn url_archive_is(url: &str, pathname: &str, sha256: Option<&str>, variant: bool) -> bool {
    if url.contains("://") && cache_namespace(url) == "cpan" {
        return !variant;
    }
    let file = match crate::http::file_url_path(url) {
        Some(Ok(f)) => Some(f),
        Some(Err(_)) => None,
        // a file's url as the pin has it (`local_url`): its path
        None if !url.contains("://") => Some(PathBuf::from(url)),
        None if offline() => offline_archive(url, pathname),
        None => {
            let root = crate::dirs::cache_dir().join("dists");
            crate::dist::contained(&root, &root.join(cache_namespace(url)).join(crate::dist::expand_pause_path(pathname))).ok()
        }
    };
    match (file.and_then(|f| archive_sha256(&f)), sha256) {
        (Some(got), Some(built)) => got == built,
        _ => false,
    }
}

/// Tarballs from the public CPAN mirror network share one cache namespace (a PAUSE path
/// names the same file on all of them). Any other mirror (a darkpan) gets its own, keyed by
/// its whole base URL: two on one host (https://host/teamA, https://host/teamB) may each
/// have a different A/AU/AUTHOR/Priv-1.0.tar.gz. One at a host's root over https,
/// without credentials, is named by its host; any other (another scheme, a path,
/// credentials) is its host and path plus a hash of the whole base URL, scheme and
/// credentials included, which never appear in the name: http://host and https://host
/// may serve different files under one path, so they don't share.
pub(super) fn cache_namespace(uri: &str) -> String {
    let base = uri.split("/authors/id/").next().unwrap_or(uri);
    let (scheme, rest) = base.split_once("://").unwrap_or(("", base));
    let (authority, path) = rest.split_once('/').unwrap_or((rest, ""));
    let (userinfo, host) = match authority.rsplit_once('@') {
        Some((u, h)) => (Some(u), h),
        None => (None, authority),
    };
    let host = host.to_ascii_lowercase();
    if crate::indexes::public_cpan_host(&host) {
        return "cpan".into();
    }
    let path = path.trim_matches('/');
    if path.is_empty() && userinfo.is_none() && scheme.eq_ignore_ascii_case("https") {
        return sanitize(&host);
    }
    let key = format!("{}://{}{host}/{path}", scheme.to_ascii_lowercase(), userinfo.map(|u| format!("{u}@")).unwrap_or_default());
    let readable: String = sanitize(&if path.is_empty() { host.clone() } else { format!("{host}/{path}") }).chars().take(64).collect();
    format!("{readable}-{}", crate::index::short_hash(&key))
}

/// Where the engine keeps `pathname` fetched from `mirror`: its copy in the download
/// cache's namespace for that mirror, or, for a file: mirror (not cached), the mirror's
/// own file. None when the path would leave the cache or the mirror.
pub(crate) fn mirror_archive(cache_dir: &Path, mirror: &str, pathname: &str) -> Option<PathBuf> {
    let mirror = mirror.trim_end_matches('/');
    if let Some(dir) = crate::http::file_url_path(mirror) {
        let root = dir.ok()?.join("authors/id");
        return crate::dist::contained(&root, &root.join(pathname)).ok();
    }
    let root = cache_dir.join("dists");
    crate::dist::contained(&root, &root.join(cache_namespace(&format!("{mirror}/authors/id/{pathname}"))).join(pathname)).ok()
}

/// A file on cpan.metacpan.org is also tried on www.cpan.org, after: a CDN edge can keep
/// serving 404 for a file the other host serves
pub(super) fn with_cpan_fallback(uris: &[String]) -> Vec<String> {
    let mut out = uris.to_vec();
    for u in uris {
        for prefix in ["https://cpan.metacpan.org/authors/id/", "http://cpan.metacpan.org/authors/id/"] {
            if let Some(path) = u.strip_prefix(prefix) {
                let alt = format!("https://www.cpan.org/authors/id/{path}");
                if !out.contains(&alt) {
                    out.push(alt);
                }
            }
        }
    }
    out
}

/// Put the cached archive `c` at `dest`: link (or copy) it to a new name, then rename that over
/// dest. dest may already be a link to `c` (a second fetch of the same archive), and copying
/// onto it would truncate the cached file itself.
pub(super) fn place_cached(c: &Path, dest: &Path) -> std::io::Result<()> {
    let tmp = crate::atomic::temp_path(dest);
    if std::fs::hard_link(c, &tmp).is_err() {
        std::fs::copy(c, &tmp)?;
    }
    crate::platform::rename(&tmp, dest)
}

impl Engine {
    pub(super) fn fetch_module(&self, job: &mut Job, dist: &mut Dist) -> Option<PathBuf> {
        let mut uris = if dist.exclusive { dist.uris.clone() } else { with_cpan_fallback(&dist.uris) };
        // why each url failed, for the dist's error
        let mut causes: Vec<String> = vec![];
        let _ = take_refusal();
        // --cached: a url's archive from vendor/cache or the download cache, never the host
        if offline()
            && let Some(uri) = self.named_url(dist).filter(|u| crate::http::file_url_path(u).is_none()).cloned()
        {
            let vendored = VENDOR_ARCHIVES.lock().unwrap().as_ref().map(|v| v.join("authors/id").join(crate::dist::expand_pause_path(dist.pathname.as_deref().unwrap_or_default()))).filter(|f| f.is_file());
            match vendored {
                Some(f) => uris = vec![crate::http::file_url(&f)],
                None if self.cache_entry(dist, &uri).is_some_and(|c| std::fs::metadata(&c).is_ok_and(|m| m.is_file() && m.len() > 0)) => uris = vec![uri],
                None => {
                    let why = format!("{} isn't in vendor/cache or the download cache, and --cached installs from vendor/cache only", crate::log::redact_uri(&uri));
                    job.fail(&why, true);
                    fetch_failed(why);
                    return None;
                }
            }
        }
        let r = self.fetch_module_from(job, dist, uris, &mut causes);
        if r.is_none() {
            fetch_failed(causes.join("; "));
        }
        r
    }

    pub(super) fn fetch_module_from(&self, job: &mut Job, dist: &mut Dist, uris: Vec<String>, causes: &mut Vec<String>) -> Option<PathBuf> {
        'uris: for uri in uris {
            // a url's name without its query or fragment (a token there isn't the file's name,
            // and would reach build.log's Unpacking line)
            let fname = if !dist.filename.is_empty() { dist.filename.clone() } else { uri.split(['?', '#']).next().unwrap_or(&uri).to_string() };
            let name = fname.rsplit('/').next().unwrap_or(&fname).to_string();
            // a file: url's name as the file has it (`Foo%20Bar-1.0.tar.gz` is `Foo Bar-1.0.tar.gz`)
            let name = match crate::http::file_url_path(&fname).and_then(Result::ok) {
                Some(p) if dist.filename.is_empty() => p.file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or(name),
                _ => name,
            };
            let work = work_name(dist, &name);
            let dest = match self.work_path(&work) {
                Ok(d) => d,
                Err(e) => {
                    job.fail(&format!("Not fetching {uri}: {e}"), false);
                    causes.push(format!("not fetching {uri}: {e}"));
                    continue 'uris;
                }
            };
            if let Some(parent) = dest.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            // ordinary unpacks go before the lookahead's, urgent ones before both
            let level = if self.is_urgent() { crate::sync::LEVELS - 1 } else { 1 };
            let mut ahead = self.fetched_ahead(dist, &uri, &work, level);
            // an archive that fails its hash or to unpack may be a bad copy in the download
            // cache (an error page saved as .tar.gz, a file cut short): it's taken out, and
            // downloaded once more before the dist fails
            let mut refetched = false;
            let dir = loop {
                job.start(Step::Fetch(crate::log::redact_uri(&uri)));
                // once: a 404 won't pass, and Http has retried what might (a dropped
                // connection, a 5xx)
                let file = match ahead.is_some() {
                    true => Ok(dest.clone()),
                    false => match self.download_cached(dist, &uri, &dest) {
                        Ok(true) => Ok(dest.clone()),
                        Ok(false) if crate::http::file_url_path(&uri).is_some() => Err("no such file".to_string()),
                        Ok(false) => Err("not found (HTTP 404)".to_string()),
                        // a connection error names the url; the messages below do already
                        Err(e) => Err(crate::log::redact_uri(e.to_string().trim().trim_start_matches(&format!("{uri}: ")))),
                    },
                };
                let file = match file {
                    Ok(f) => f,
                    Err(why) => {
                        job.fail(&crate::log::redact_uri(&format!("Failed to download {uri}: {why}")), false);
                        causes.push(crate::log::redact_uri(&format!("{uri}: {why}")));
                        continue 'uris;
                    }
                };
                job.ok("");

                crate::trace::mark(|| format!("fetched {name}"));
                // the archive's hash: recorded in the artifact, and checked against the lock
                match crate::perls::sha256_file(&file) {
                    Ok(got) => {
                        if let Some(p) = &dist.pathname
                            && self.require_hashes.load(std::sync::atomic::Ordering::Relaxed)
                            && !self.integrity.get().is_some_and(|h| h.contains_key(&crate::dist::expand_pause_path(p)))
                        {
                            let why = format!("{name} has no hash in cpanfile.snapshot.sha256, and with --frozen an install from more than one package index needs every archive's: refusing to build it. Run `caravan install` without --frozen to write it, and commit it");
                            job.fail(&why, true);
                            refused(&why);
                            return None;
                        }
                        if let Some(p) = &dist.pathname
                            && let Some(want) = self.integrity.get().and_then(|h| h.get(&crate::dist::expand_pause_path(p)))
                            && *want != got
                        {
                            if !refetched && self.evict_cached(dist, &uri, &work) {
                                job.fail(&format!("{name} doesn't match cpanfile.snapshot.sha256 (expected {want}, got {got}). Removed it from the download cache; downloading it again"), false);
                                (refetched, ahead) = (true, None);
                                continue;
                            }
                            let why = format!("{name} doesn't match cpanfile.snapshot.sha256 (expected {want}, got {got}). The archive changed since it was locked; refusing to install it");
                            job.fail(&why, true);
                            refused(&why);
                            return None;
                        }
                        dist.cpan_archive = dist.pathname.is_some() && crate::pause::covers(&uri);
                        if let Some(Err(e)) = self.check_archive(dist, &uri, &got) {
                            if e.kind == crate::pause::Kind::Mismatch && !refetched && self.evict_cached(dist, &uri, &work) {
                                job.fail(&format!("{}. Removed it from the download cache; downloading it again", e.why), false);
                                (refetched, ahead) = (true, None);
                                continue;
                            }
                            let why = if e.kind == crate::pause::Kind::Mismatch { format!("{}; refusing to install it", e.why) } else { e.why };
                            job.fail(&why, true);
                            refused(&why);
                            return None;
                        }
                        dist.sha256 = Some(got);
                    }
                    // a locked archive that can't be hashed can't be checked: not installed
                    Err(e) if dist.pathname.as_ref().is_some_and(|p| self.checks_archive(p, &uri) || self.require_hashes.load(std::sync::atomic::Ordering::Relaxed) || self.integrity.get().is_some_and(|h| h.contains_key(&crate::dist::expand_pause_path(p)))) => {
                        let why = format!("Can't hash {name} to check it: {e}; refusing to install it");
                        job.fail(&why, true);
                        refused(&why);
                        return None;
                    }
                    Err(e) => self.log.log(&format!("! hashing {}: {e}\n", file.display())),
                }
                job.chat(&format!("Unpacking {name}\n"));
                let udir = self.unpack_dir(&work);
                let _ = std::fs::create_dir_all(&udir);
                let unpacked = match ahead.take() {
                    Some(d) => Ok(d),
                    None => {
                        let _g = self.unpack_sem.acquire_at(level);
                        // what an archive that fails leaves doesn't mix with the next one's files
                        crate::unpack::unpack(&file, &udir, &self.opts.settings).inspect_err(|_| _ = std::fs::remove_dir_all(&udir))
                    }
                };
                match unpacked {
                    Ok(d) => {
                        crate::trace::mark(|| format!("unpacked {name}"));
                        for w in crate::unpack::take_warnings(&d) {
                            job.diag(&format!("! {w}\n"), false);
                        }
                        break d;
                    }
                    Err(e) if !refetched && self.evict_cached(dist, &uri, &work) => {
                        job.fail(&format!("Failed to unpack {name}: {e}. Removed it from the download cache; downloading it again"), false);
                        refetched = true;
                    }
                    Err(e) => {
                        job.fail(&format!("Failed to unpack {name}: {e}"), false);
                        causes.push(format!("failed to unpack {name}: {e}"));
                        continue 'uris;
                    }
                }
            };
            // only an archive that unpacked (and matched its lock) is kept for later runs
            self.cache_store(dist, &uri, &dest);

            // dist name/version from the directory if we didn't know it (URL / file)
            if dist.distvname.is_empty() {
                let d = crate::dist::DistnameInfo::new(&name);
                dist.distvname = d.distvname;
                dist.dist = d.dist;
                dist.version = d.version;
            }
            return Some(dir);
        }
        None
    }

    /// Whether the archive of `pathname` from `uri` is one to check against CHECKSUMS: from public
    /// CPAN, its hash not locked yet, in an install that records it
    pub(super) fn checks_archive(&self, pathname: &str, uri: &str) -> bool {
        self.check_sums.load(std::sync::atomic::Ordering::Relaxed) && crate::pause::covers(uri) && !self.integrity.get().is_some_and(|h| h.contains_key(&crate::dist::expand_pause_path(pathname)))
    }

    /// `pause::check` for the archive of `dist` from `uri`, whose hash is `sha256`; None when
    /// it isn't one to check (`checks_archive`)
    pub(super) fn check_archive(&self, dist: &Dist, uri: &str, sha256: &str) -> Option<Result<(), crate::pause::Refused>> {
        let p = dist.pathname.as_ref().filter(|p| self.checks_archive(p, uri))?;
        let offline = crate::sources::current().mode == crate::sources::Mode::Offline;
        Some(crate::pause::check(&self.http, &self.cache_dir, p, sha256, self.require_signatures.load(std::sync::atomic::Ordering::Relaxed), offline))
    }

    /// Where the archive named `work` (work_name) goes in the work directory: an error for
    /// one that would leave it
    pub(super) fn work_path(&self, work: &str) -> Result<PathBuf> {
        crate::dist::contained(&self.base, &self.base.join(work))
    }

    /// Where an archive unpacks: each dist into its own dir, to avoid clashes between parallel jobs
    pub(super) fn unpack_dir(&self, name: &str) -> PathBuf {
        self.base.join(format!(".unpack-{}", sanitize(name)))
    }

    /// The download cache's copy of `uri`'s archive: PAUSE paths are immutable, so it's
    /// reused across runs. None for an archive that isn't cached (file:, no PAUSE path), or
    /// whose path would leave the cache (a PAUSE path is checked when it's made, and this
    /// is checked again before anything is read, written or deleted)
    pub(super) fn cache_entry(&self, dist: &Dist, uri: &str) -> Option<PathBuf> {
        let p = dist.pathname.as_ref().filter(|_| !uri.starts_with("file:"))?;
        let root = self.cache_dir.join("dists");
        crate::dist::contained(&root, &root.join(cache_namespace(uri)).join(p))
            .map_err(|e| self.log.log(&format!("-> not caching {p}: {e}\n")))
            .ok()
    }

    /// Download through the content cache. A download goes in only once it unpacked and
    /// matched its lock (cache_store), so a broken one isn't handed out again.
    pub(super) fn download_cached(&self, dist: &Dist, uri: &str, dest: &Path) -> Result<bool> {
        // an empty file is what an earlier caravan left when it copied a cached archive onto a
        // hard link of itself: not a cache hit
        if let Some(c) = self.cache_entry(dist, uri)
            && std::fs::metadata(&c).is_ok_and(|m| m.is_file() && m.len() > 0) {
                place_cached(&c, dest)?;
                return Ok(true);
            }
        let _g = self.fetch_sem.acquire();
        self.http.download(uri, dest)
    }

    /// Keep the archive at `file` in the download cache, unless it's there already
    pub(super) fn cache_store(&self, dist: &Dist, uri: &str, file: &Path) {
        let Some(c) = self.cache_entry(dist, uri) else { return };
        if std::fs::metadata(&c).is_ok_and(|m| m.is_file() && m.len() > 0) {
            return;
        }
        if let Some(parent) = c.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let tmp = crate::atomic::temp_path(&c);
        if std::fs::copy(file, &tmp).is_ok() {
            let _ = crate::platform::rename(&tmp, &c);
        }
        let _ = std::fs::remove_file(&tmp);
    }

    /// Take a bad archive out of the download cache, with the work copy and what it
    /// unpacked to, so the next fetch downloads it anew. False when `uri` isn't cached, so
    /// another download would fetch the same thing.
    pub(super) fn evict_cached(&self, dist: &Dist, uri: &str, name: &str) -> bool {
        let Some(c) = self.cache_entry(dist, uri) else { return false };
        let _ = std::fs::remove_file(&c);
        // its hash was the bad copy's
        archive_hashes().lock().unwrap().remove(&c);
        if let Ok(w) = self.work_path(name) {
            let _ = std::fs::remove_file(w);
        }
        let _ = std::fs::remove_dir_all(self.unpack_dir(name));
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cpan_fallback() {
        let u = |s: &str| s.to_string();
        assert_eq!(
            with_cpan_fallback(&[u("https://cpan.metacpan.org/authors/id/R/RJ/RJBS/Test-Fatal-0.019.tar.gz")]),
            vec![u("https://cpan.metacpan.org/authors/id/R/RJ/RJBS/Test-Fatal-0.019.tar.gz"), u("https://www.cpan.org/authors/id/R/RJ/RJBS/Test-Fatal-0.019.tar.gz")]
        );
        // a DarkPAN, or www.cpan.org already: as given
        assert_eq!(with_cpan_fallback(&[u("https://darkpan.example/authors/id/A/AB/ABC/X-1.tar.gz")]).len(), 1);
        assert_eq!(with_cpan_fallback(&[u("https://cpan.metacpan.org/authors/id/A/AB/ABC/X-1.tar.gz"), u("https://www.cpan.org/authors/id/A/AB/ABC/X-1.tar.gz")]).len(), 2);
    }

    #[test]
    fn cache_namespace_keys_by_mirror() {
        let p = "/authors/id/A/AU/AUTHOR/Priv-1.0.tar.gz";
        // the public mirrors share one namespace
        for m in ["https://www.cpan.org", "http://cpan.metacpan.org", "https://fastly.metacpan.org", "http://www.cpan.org/pub/CPAN", "https://backpan.perl.org"] {
            assert_eq!(cache_namespace(&format!("{m}{p}")), "cpan", "{m}");
        }
        // a darkpan at a host's root keeps its host name
        assert_eq!(cache_namespace(&format!("https://DarkPAN.example.com{p}")), "darkpan.example.com");
        assert_eq!(cache_namespace(&format!("https://darkpan.example.com:8080/{p}")), "darkpan.example.com_8080");
        // over http it's another mirror: its own namespace, not https's
        let plain = cache_namespace(&format!("http://darkpan.example.com{p}"));
        assert_ne!(plain, "darkpan.example.com");
        assert!(plain.starts_with("darkpan.example.com-"), "{plain}");
        // two paths on one host don't share
        let a = cache_namespace(&format!("https://darkpan.example.com/teamA{p}"));
        let b = cache_namespace(&format!("https://darkpan.example.com/teamB{p}"));
        assert_ne!(a, b);
        assert!(a.starts_with("darkpan.example.com_teamA-"), "{a}");
        assert_eq!(a, cache_namespace(&format!("https://darkpan.example.com/teamA/{p}")), "a trailing slash is the same mirror");
        // sanitizing alone would make these one name
        assert_ne!(cache_namespace(&format!("https://h.example/team_a{p}")), cache_namespace(&format!("https://h.example/team/a{p}")));
        // credentials: hashed, never in the name; different ones don't share
        let c = cache_namespace(&format!("https://alice:s3cret@darkpan.example.com{p}"));
        let d = cache_namespace(&format!("https://bob:other@darkpan.example.com{p}"));
        assert!(!c.contains("s3cret") && !c.contains("alice"), "{c}");
        assert_ne!(c, d);
        assert_ne!(c, "darkpan.example.com");
    }

    #[test]
    fn place_cached_twice_keeps_the_cache() {
        let d = std::env::temp_dir().join(format!("caravan-place-cached-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let (c, dest) = (d.join("cache.tar.gz"), d.join("Foo-1.0.tar.gz"));
        std::fs::write(&c, b"archive").unwrap();
        place_cached(&c, &dest).unwrap();
        place_cached(&c, &dest).unwrap();
        assert_eq!(std::fs::read(&c).unwrap(), b"archive");
        assert_eq!(std::fs::read(&dest).unwrap(), b"archive");
        std::fs::remove_dir_all(&d).unwrap();
    }
}
