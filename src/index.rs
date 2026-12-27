//! Module -> distribution resolution: the 02packages index (downloaded once and cached),
//! CPAN MetaDB (for version ranges and history), and MetaCPAN.

use crate::http::{uri_escape, Http};
use crate::requirements::Requirement;
use crate::version::Version;
use anyhow::{Context, Result};
use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

#[derive(Clone, Debug)]
pub struct Found {
    pub package: String,
    pub version: Option<String>,
    /// PAUSE path "M/MI/MIYAGAWA/Foo-1.0.tar.gz"
    pub distfile: String,
    /// set when the dist must come from a specific place (BackPAN, metacpan)
    pub download_uri: Option<String>,
}

/// A parsed 02packages.details.txt.
pub struct PackagesIndex {
    map: HashMap<String, (String, String)>, // package -> (version, path)
    /// a big index (CPAN's 02packages): a sorted "pkg\tver\tpath\n" table, mmap'd
    sorted: Option<Table>,
    /// what the warning about a line whose path isn't a PAUSE path calls the index
    name: String,
    /// that warning was given: once per index
    warned: std::sync::atomic::AtomicBool,
}

/// The sidecar lookup table written next to a downloaded 02packages.details.txt.gz, so
/// that later runs binary-search it instead of gunzipping and parsing ~280k lines.
struct Table {
    map: Mmap,
    body: usize, // offset of the first record (after the header line)
}

const TABLE_MAGIC: &str = "bead-02packages-table v2";

impl PackagesIndex {
    fn new(map: HashMap<String, (String, String)>, sorted: Option<Table>) -> PackagesIndex {
        PackagesIndex { map, sorted, name: "the index".into(), warned: Default::default() }
    }

    /// The index as its warnings name it: its file, or its mirror's URL
    pub fn named(mut self, name: &str) -> PackagesIndex {
        self.name = name.to_string();
        self
    }

    pub fn parse(text: &str) -> PackagesIndex {
        let mut map = HashMap::new();
        let mut in_body = false;
        for line in text.lines() {
            if !in_body {
                if line.trim().is_empty() {
                    in_body = true;
                }
                continue;
            }
            let mut it = line.split_whitespace();
            if let Some(pkg) = it.next() {
                // a line without a version or a path is kept as a broken entry (`lookup`
                // skips it, `lookup_checked` says so), unless a whole line lists the package
                let ver = it.next().unwrap_or("");
                let path = it.next().unwrap_or("");
                let broken = path.is_empty();
                // a package listed twice: the first line, as CPAN::Common::Index and cpm read it
                match map.entry(pkg.to_string()) {
                    std::collections::hash_map::Entry::Vacant(e) => {
                        e.insert((ver.to_string(), path.to_string()));
                    }
                    std::collections::hash_map::Entry::Occupied(mut e) if !broken && e.get().1.is_empty() => {
                        e.insert((ver.to_string(), path.to_string()));
                    }
                    _ => {}
                }
            }
        }
        PackagesIndex::new(map, None)
    }

    /// An index of (package, version, pathname): what PackagesIndex::parse makes of a
    /// 02packages listing them, without writing one.
    pub fn from_entries(entries: impl IntoIterator<Item = (String, String, String)>) -> PackagesIndex {
        let mut map = HashMap::new();
        for (pkg, ver, path) in entries {
            map.entry(pkg).or_insert((ver, path));
        }
        PackagesIndex::new(map, None)
    }

    /// No whole line (a package, a version and a path): an empty or truncated download
    pub fn is_empty(&self) -> bool {
        !self.any_path(|p| !p.is_empty())
    }

    /// A line whose path is a valid PAUSE path: the main CLI's indexes need one to count
    /// as an index; one of broken lines alone is a corrupt download
    pub fn has_release(&self) -> bool {
        self.any_path(|p| !p.is_empty() && crate::dist::check_pause_path(p).is_ok())
    }

    fn any_path(&self, ok: impl Fn(&str) -> bool) -> bool {
        match &self.sorted {
            Some(t) => t.map.as_bytes().get(t.body..).unwrap_or_default().split(|&b| b == b'\n').any(|l| l.split(|&b| b == b'\t').nth(2).and_then(|p| std::str::from_utf8(p).ok()).is_some_and(&ok)),
            None => self.map.values().any(|(_, p)| ok(p)),
        }
    }

    pub fn load_file(path: &Path) -> Result<PackagesIndex> {
        crate::trace::INDEX_LOADS.add(1);
        crate::trace::mark(|| format!("loading {}", path.display()));
        if path.extension().is_some_and(|e| e == "gz")
            && let Ok(idx) = Self::load_table(path)
        {
            crate::trace::mark(|| "index table ready".into());
            return Ok(idx.named(&path.display().to_string()));
        }
        let bytes = std::fs::read(path).with_context(|| format!("reading {}", path.display()))?;
        let text = if path.extension().map(|e| e == "gz").unwrap_or(false) || bytes.starts_with(&[0x1f, 0x8b]) {
            let mut s = String::new();
            flate2::read::MultiGzDecoder::new(&bytes[..]).read_to_string(&mut s)?;
            s
        } else {
            String::from_utf8_lossy(&bytes).into_owned()
        };
        Ok(PackagesIndex::parse(&text).named(&path.display().to_string()))
    }

    /// Use (or build) the sorted table next to a .gz index. The table is valid for the .gz
    /// with the size and mtime recorded in its header.
    fn load_table(gz: &Path) -> Result<PackagesIndex> {
        let stamp = table_stamp(&gz.metadata()?)?;
        let table = gz.with_extension("table");
        if let Ok(m) = Mmap::open(&table)
            && table_is_for(&m, &stamp)
        {
            return Ok(PackagesIndex::new(HashMap::new(), Some(Table { body: stamp.len() + 1, map: m })));
        }
        // build it: gunzip, sort the records, write atomically
        let mut text = String::new();
        flate2::read::MultiGzDecoder::new(std::fs::File::open(gz)?).read_to_string(&mut text)?;
        let (records, _) = table_records(&text);
        drop(text);
        Self::write_table(gz, &stamp, &records)
    }

    /// Write `gz`'s table, `records` under `stamp`, and open it
    fn write_table(gz: &Path, stamp: &str, records: &str) -> Result<PackagesIndex> {
        let table = gz.with_extension("table");
        let mut out = String::with_capacity(stamp.len() + 1 + records.len());
        out.push_str(stamp);
        out.push('\n');
        out.push_str(records);
        crate::atomic::write_atomic(&table, out, false)?;
        let m = Mmap::open(&table)?;
        if !table_is_for(&m, stamp) {
            anyhow::bail!("index table changed while writing");
        }
        Ok(PackagesIndex::new(HashMap::new(), Some(Table { body: stamp.len() + 1, map: m })))
    }

    /// The index of a download that `Checked::read` read, now at `gz`: its table is written
    /// from the records read then, so the download is gunzipped and parsed once. An error
    /// when `gz` isn't that download (another process replaced it since).
    fn from_checked(gz: &Path, checked: Checked) -> Result<PackagesIndex> {
        use std::io::{Seek, SeekFrom};
        let mut f = std::fs::File::open(gz)?;
        let meta = f.metadata()?;
        let mut tail = [0u8; 8];
        if meta.len() != checked.len || meta.len() < 8 {
            anyhow::bail!("{} isn't the download that was read", gz.display());
        }
        f.seek(SeekFrom::End(-8))?;
        f.read_exact(&mut tail)?;
        if tail != checked.tail {
            anyhow::bail!("{} isn't the download that was read", gz.display());
        }
        crate::trace::mark(|| format!("writing the table of {}", gz.display()));
        let idx = Self::write_table(gz, &table_stamp(&meta)?, &checked.records)?;
        crate::trace::mark(|| "index table ready".into());
        Ok(idx.named(&gz.display().to_string()))
    }

    /// `lookup`, where a broken line is an error rather than absence: the main CLI's
    /// indexes own what they list, so a broken entry mustn't let a later index
    /// answer for the package
    pub fn lookup_checked(&self, package: &str) -> Result<Option<Found>, String> {
        let (_, p) = match &self.sorted {
            Some(t) => match t.find(package) {
                Some(x) => x,
                None => return Ok(None),
            },
            None => match self.map.get(package) {
                Some((v, p)) => (v.as_str(), p.as_str()),
                None => return Ok(None),
            },
        };
        if p.is_empty() {
            return Err(format!("{}'s line for {package} has no version or no path", crate::log::redact_uri(&self.name)));
        }
        crate::dist::check_pause_path(p).map_err(|e| format!("{}'s line for {package}: {e}", crate::log::redact_uri(&self.name)))?;
        Ok(self.lookup(package))
    }

    /// `package`'s line. One whose path isn't a PAUSE path (check_pause_path: `..`, an
    /// absolute path, ...) is skipped, as if it weren't there, with one warning per index
    pub fn lookup(&self, package: &str) -> Option<Found> {
        let (v, p) = match &self.sorted {
            Some(t) => t.find(package)?,
            None => self.map.get(package).map(|(v, p)| (v.as_str(), p.as_str()))?,
        };
        // a line without a version or a path: as if it weren't there
        if p.is_empty() {
            return None;
        }
        if let Err(e) = crate::dist::check_pause_path(p) {
            if !self.warned.swap(true, std::sync::atomic::Ordering::Relaxed) {
                let name = crate::log::redact_uri(&self.name);
                crate::event::warn(&format!("! Skipping {package} in {name}: {e}. Other such lines in it are skipped too."));
            }
            return None;
        }
        Some(Found {
            package: package.to_string(),
            version: if v == "undef" { None } else { Some(v.to_string()) },
            distfile: p.to_string(),
            download_uri: None,
        })
    }

}

/// The first line of the table of a .gz with this metadata
fn table_stamp(gz: &std::fs::Metadata) -> Result<String> {
    Ok(format!("{} {} {}", TABLE_MAGIC, gz.len(), gz.modified()?.duration_since(SystemTime::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0)))
}

fn table_is_for(table: &Mmap, stamp: &str) -> bool {
    table.as_bytes().split(|&b| b == b'\n').next() == Some(stamp.as_bytes())
}

/// A table's records for a 02packages text, sorted "pkg\tver\tpath\n" lines, and whether
/// any is a whole line (a package, a version and a path)
fn table_records(text: &str) -> (String, bool) {
    let mut recs: Vec<(&str, &str, &str)> = vec![];
    let mut in_body = false;
    for line in text.lines() {
        if !in_body {
            in_body = line.trim().is_empty();
            continue;
        }
        let mut it = line.split_whitespace();
        if let Some(pkg) = it.next() {
            let ver = it.next().unwrap_or("");
            recs.push((pkg, ver, it.next().unwrap_or("")));
        }
    }
    // a package's first whole line, else its broken one (see `parse`)
    recs.sort_by(|a, b| a.0.cmp(b.0).then(a.2.is_empty().cmp(&b.2.is_empty())));
    recs.dedup_by(|a, b| a.0 == b.0);
    let mut out = String::with_capacity(text.len());
    for (p, v, d) in &recs {
        out.push_str(p);
        out.push('\t');
        out.push_str(v);
        out.push('\t');
        out.push_str(d);
        out.push('\n');
    }
    (out, recs.iter().any(|r| !r.2.is_empty()))
}

/// A downloaded 02packages.details.txt.gz that was read through before it replaced the
/// copy: its table's records, kept in memory until the file is in place, and what tells
/// the file apart (its length and its last eight bytes, gzip's checksum and length of the
/// text)
struct Checked {
    len: u64,
    tail: [u8; 8],
    records: String,
}

impl Checked {
    /// Read a download: Err says why it's no index (not gzip to its end, not UTF-8, no
    /// whole line). None for one that isn't gzipped, which is read as text and not kept.
    fn read(new: &Path) -> std::result::Result<Option<Checked>, String> {
        crate::trace::INDEX_LOADS.add(1);
        crate::trace::mark(|| format!("loading {}", new.display()));
        let not_index = |e: &dyn std::fmt::Display| format!("it isn't a package index ({e})");
        let bytes = std::fs::read(new).with_context(|| format!("reading {}", new.display())).map_err(|e| not_index(&e))?;
        const EMPTY: &str = "it has no packages";
        if !bytes.starts_with(&[0x1f, 0x8b]) {
            let whole = !PackagesIndex::parse(&String::from_utf8_lossy(&bytes)).is_empty();
            return if whole { Ok(None) } else { Err(EMPTY.to_string()) };
        }
        let mut text = String::new();
        flate2::read::MultiGzDecoder::new(&bytes[..]).read_to_string(&mut text).map_err(|e| not_index(&e))?;
        let (records, whole) = table_records(&text);
        if !whole {
            return Err(EMPTY.to_string());
        }
        let Some(tail) = bytes.last_chunk::<8>() else { return Ok(None) };
        Ok(Some(Checked { len: bytes.len() as u64, tail: *tail, records }))
    }
}

/// A mirror's 02packages, from its cached copy. The mirror is asked whether the copy is
/// still its index (a conditional request, `Http::mirror`) unless it was asked within
/// `max_age`: zero, the default, asks on every run. A copy checked at a time that's still to
/// come (the clock was set back, a cache restored from elsewhere) isn't fresh.
///
/// When the mirror can't be reached and there is a copy, the copy is used, with one warning
/// a run that names the index; a 404 or 410 is an error, since the index is gone. `offline`:
/// no request at all, the copy or nothing.
pub fn mirror_index(http: &Http, cache_dir: &Path, mirror: &str, max_age: Duration, offline: bool) -> Result<PackagesIndex> {
    let local = cache_path_for(cache_dir, mirror).join("02packages.details.txt.gz");
    let url = format!("{}/modules/02packages.details.txt.gz", mirror.trim_end_matches('/'));
    // a file:// mirror is read again each time: it's local, and it may have just changed
    let remote = crate::http::file_url_path(mirror).is_none();
    let cached = || PackagesIndex::load_file(&local).ok().filter(|i| !i.is_empty());
    if offline && remote {
        return cached().map(|i| i.named(mirror)).ok_or_else(|| anyhow::anyhow!("{url} isn't in the cache, and nothing is downloaded"));
    }
    let fresh = remote && crate::http::checked_at(&local).is_some_and(|t| SystemTime::now().duration_since(t).is_ok_and(|age| age < max_age));
    // a status ("401 Unauthorized") doesn't say which url; a connection error does
    let named = |e: anyhow::Error| {
        let e = e.to_string();
        if e.contains(&url) { anyhow::anyhow!(e) } else { anyhow::anyhow!("{url}: {}", e.trim()) }
    };
    if !fresh {
        // a download is read before it replaces the copy: a page that isn't an index (a
        // login page, a file cut short) leaves the copy in use. What was read is kept, so
        // the copy's table is written from it and the download is parsed once
        let checked = std::cell::RefCell::new(None);
        let is_index = |new: &Path| {
            *checked.borrow_mut() = None;
            *checked.borrow_mut() = Checked::read(new)?;
            Ok(())
        };
        match http.mirror_checked(&url, &local, &is_index) {
            Ok(true) => {}
            Ok(false) => anyhow::bail!("Cannot fetch {url}"),
            Err(e) if e.downcast_ref::<crate::http::Unreachable>().is_some() && local.is_file() => {
                let shown = crate::log::redact_uri(&named(e).to_string());
                crate::http::say_once(format!("index copy {url}"), || format!("! Couldn't check for a newer index ({shown}): using the copy bead has, which may be out of date"));
                checked.take();
            }
            Err(e) => return Err(named(e)),
        }
        if let Some(c) = checked.into_inner()
            && let Ok(idx) = PackagesIndex::from_checked(&local, c)
        {
            return Ok(idx.named(mirror));
        }
    }
    match PackagesIndex::load_file(&local) {
        Ok(idx) if !idx.is_empty() => Ok(idx.named(mirror)),
        // a truncated or empty cached copy: drop it and fetch it once more
        _ => {
            let _ = std::fs::remove_file(&local);
            crate::http::forget_validators(&local);
            if !http.download(&url, &local).map_err(named)? {
                anyhow::bail!("Cannot fetch {url}");
            }
            let idx = PackagesIndex::load_file(&local)?;
            if idx.is_empty() {
                let _ = std::fs::remove_file(&local);
                anyhow::bail!("{url} has no packages");
            }
            Ok(idx.named(mirror))
        }
    }
}

/// A mirror's index cache: its URL as a directory name, with any credentials replaced by a
/// hash of them, so a password never ends up in a path
pub fn cache_path_for(cache_dir: &Path, mirror: &str) -> PathBuf {
    let mirror = match mirror.split_once("://") {
        Some((scheme, rest)) => {
            let authority = rest.split('/').next().unwrap_or(rest);
            match authority.rsplit_once('@') {
                Some((userinfo, _)) => format!("{scheme}://{}@{}", short_hash(userinfo), &rest[userinfo.len() + 1..]),
                None => mirror.to_string(),
            }
        }
        None => mirror.to_string(),
    };
    let mut s = String::new();
    for c in mirror.chars() {
        if c.is_ascii_alphanumeric() || c == '.' || c == '-' || c == '_' {
            s.push(c);
        } else if !s.ends_with('%') {
            s.push('%');
        }
    }
    cache_dir.join("sources").join(s)
}

/// The first 12 hex digits of `s`'s sha256: names a cache directory after something that
/// mustn't appear in it (credentials) or doesn't fit (a long URL)
pub(crate) fn short_hash(s: &str) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(s.as_bytes()).iter().take(6).map(|b| format!("{b:02x}")).collect()
}

/// Whether `distfile`, `source`'s answer for `package`, is a PAUSE path (check_pause_path);
/// a warning when it isn't, and the answer is taken as none
pub(crate) fn pause_path_ok(source: &str, package: &str, distfile: &str) -> bool {
    match crate::dist::check_pause_path(distfile) {
        Ok(_) => true,
        Err(e) => {
            crate::event::warn(&format!("! Skipping {source}'s answer for {package}: {e}"));
            false
        }
    }
}

/// What a CPAN MetaDB said about a package
pub enum MetaDbAnswer {
    Found(Found),
    /// it has no such package (a 404), or no usable line for it: the url asked
    Missing(String),
    /// its history has these versions, none within the range: the versions, the url asked
    Unsatisfied(Vec<String>, String),
}

/// CPAN MetaDB lookup. With a version range, scan the package history. (BEAD_TEST_WEB stands
/// a directory in for cpanmetadb, as for MetaCPAN: `cooldown::web`.)
/// `newest_first`: a tie goes to the newest history line (cpm), not the oldest (Menlo).
pub fn search_cpanmetadb(http: &Http, base: &str, package: &str, range: Option<&str>, newest_first: bool) -> Result<Option<Found>> {
    Ok(match ask_cpanmetadb(http, base, package, range, newest_first)? {
        MetaDbAnswer::Found(f) => Some(f),
        _ => None,
    })
}

/// `search_cpanmetadb`, with why there's no answer when there's none
pub fn ask_cpanmetadb(http: &Http, base: &str, package: &str, range: Option<&str>, newest_first: bool) -> Result<MetaDbAnswer> {
    let base = format!("{}/", base.trim_end_matches('/'));
    if let Some(range) = range {
        let url = format!("{base}history/{package}");
        let Some(text) = http.get_string(&crate::cooldown::web(&url))? else { return Ok(MetaDbAnswer::Missing(url)) };
        let req = Requirement::parse(range).unwrap_or_default();
        let mut found: Vec<(Version, String, String)> = vec![];
        for line in text.lines() {
            let mut it = line.split_whitespace();
            if let (Some(p), Some(v), Some(f), None) = (it.next(), it.next(), it.next(), it.next())
                && p == package
                && pause_path_ok("CPAN MetaDB", package, f) {
                    found.push((Version::parse(v).unwrap_or_else(Version::zero), v.to_string(), f.to_string()));
                }
        }
        let latest = found.last().map(|x| x.2.clone());
        let mut sorted = found.clone();
        if newest_first {
            sorted.reverse(); // cpm: `@found = reverse @found` before its (stable) sort
        }
        sorted.sort_by(|a, b| b.0.cmp(&a.0));
        for (vo, v, f) in sorted {
            if req.accepts(&vo) {
                let is_latest = latest.as_deref() == Some(f.as_str());
                return Ok(MetaDbAnswer::Found(Found {
                    package: package.to_string(),
                    version: Some(v),
                    download_uri: if is_latest { None } else { Some(format!("https://backpan.perl.org/authors/id/{f}")) },
                    distfile: f,
                }));
            }
        }
        // as cpm lists them: newest line first, each version once
        let mut versions: Vec<String> = vec![];
        for (_, v, _) in found.into_iter().rev() {
            if !versions.contains(&v) {
                versions.push(v);
            }
        }
        Ok(MetaDbAnswer::Unsatisfied(versions, url))
    } else {
        let url = format!("{base}package/{package}");
        let Some(text) = http.get_string(&crate::cooldown::web(&url))? else { return Ok(MetaDbAnswer::Missing(url)) };
        let mut distfile = None;
        let mut version = None;
        for line in text.lines() {
            if let Some(v) = line.strip_prefix("distfile:") {
                distfile = Some(v.trim().trim_matches(['\'', '"']).to_string());
            } else if let Some(v) = line.strip_prefix("version:") {
                version = Some(v.trim().trim_matches(['\'', '"']).to_string());
            }
        }
        Ok(match distfile.filter(|d| pause_path_ok("CPAN MetaDB", package, d)) {
            Some(d) => MetaDbAnswer::Found(Found { package: package.to_string(), version, distfile: d, download_uri: None }),
            None => MetaDbAnswer::Missing(url),
        })
    }
}

/// MetaCPAN download_url API.
pub fn search_metacpan(http: &Http, package: &str, range: Option<&str>, dev: bool) -> Result<Option<Found>> {
    let mut q = vec![];
    if dev {
        q.push("dev=1".to_string());
    }
    if let Some(r) = range {
        q.push(format!("version={}", uri_escape(r)));
    }
    let url = format!(
        "https://fastapi.metacpan.org/v1/download_url/{}{}",
        package,
        if q.is_empty() { String::new() } else { format!("?{}", q.join("&")) }
    );
    let Some(text) = http.get_string(&url)? else { return Ok(None) };
    let v: serde_json::Value = match serde_json::from_str(&text) {
        Ok(v) => v,
        Err(_) => return Ok(None),
    };
    let Some(dl) = v.get("download_url").and_then(|d| d.as_str()) else { return Ok(None) };
    let Some(idx) = dl.find("/authors/id/") else { return Ok(None) };
    let distfile = dl[idx + "/authors/id/".len()..].to_string();
    if !pause_path_ok("MetaCPAN", package, &distfile) {
        return Ok(None);
    }
    let release_version = v.get("version").map(|x| match x {
        serde_json::Value::String(s) => s.clone(),
        other => other.to_string(),
    });
    let version = metacpan_module_version(package, v.get("distribution").and_then(|d| d.as_str()), release_version, range);
    Ok(Some(Found {
        package: package.to_string(),
        version,
        download_uri: Some(format!("https://cpan.metacpan.org/authors/id/{distfile}")),
        distfile,
    }))
}

/// The module's version in what MetaCPAN's download_url found. Its `version` is the
/// release's: the module's only when it's the release's main module (Pod::Simple in
/// Pod-Simple). Another one's (Pod::Simple::HTMLLegacy 5.02 in Pod-Simple-3.48) isn't
/// there, but an exact pin is what MetaCPAN matched it by (cpanminus #684); else unknown.
fn metacpan_module_version(package: &str, distribution: Option<&str>, release_version: Option<String>, range: Option<&str>) -> Option<String> {
    if distribution.is_none_or(|d| d == package.replace("::", "-")) {
        return release_version;
    }
    let pin = range?.trim().strip_prefix("==")?.trim();
    (!pin.is_empty() && !pin.contains(',')).then(|| pin.to_string())
}

impl Table {
    /// Binary search over the sorted records (byte offsets, realigned to line starts).
    fn find(&self, package: &str) -> Option<(&str, &str)> {
        let data = self.map.as_bytes();
        let key = package.as_bytes();
        let line_at = |pos: usize| -> (usize, usize) {
            // start of the line containing pos, and its end (exclusive of '\n')
            let start = data[self.body..pos].iter().rposition(|&b| b == b'\n').map(|i| self.body + i + 1).unwrap_or(self.body);
            let end = data[start..].iter().position(|&b| b == b'\n').map(|i| start + i).unwrap_or(data.len());
            (start, end)
        };
        let (mut lo, mut hi) = (self.body, data.len());
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            let (start, end) = line_at(mid);
            let line = &data[start..end];
            let pkg = line.split(|&b| b == b'\t').next().unwrap_or(line);
            match pkg.cmp(key) {
                std::cmp::Ordering::Equal => {
                    let line = std::str::from_utf8(line).ok()?;
                    let mut it = line.split('\t').skip(1);
                    return Some((it.next()?, it.next()?));
                }
                std::cmp::Ordering::Less => lo = end + 1,
                std::cmp::Ordering::Greater => hi = start,
            }
        }
        None
    }
}

use crate::platform::Mmap;

#[cfg(test)]
mod table_tests {
    use super::*;

    /// A line whose path isn't a PAUSE path is skipped, the index's other lines kept
    #[test]
    fn bad_paths_skipped() {
        let text = "File: 02packages.details.txt\n\nGood 1 A/AU/AUTHOR/Good-1.tar.gz\nUp 1 ../../../evil/Up-1.tar.gz\nDeep 1 A/AU/AUTHOR/../../../../../../evil/Deep-1.tar.gz\nAbs 1 /tmp/evil/Abs-1.tar.gz\n";
        let idx = PackagesIndex::parse(text).named("test");
        for pkg in ["Up", "Deep", "Abs"] {
            assert!(idx.lookup(pkg).is_none(), "{pkg}");
        }
        assert_eq!(idx.lookup("Good").unwrap().distfile, "A/AU/AUTHOR/Good-1.tar.gz");
        assert!(idx.warned.load(std::sync::atomic::Ordering::Relaxed));
        let idx = PackagesIndex::from_entries([("X".into(), "1".into(), "X/../../x.tar.gz".into())]);
        assert!(idx.lookup("X").is_none());
    }

    #[test]
    fn table_lookup_matches_parse() {
        let dir = std::env::temp_dir().join(format!("bead-table-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let text = "File: 02packages.details.txt\nLine-Count: 4\n\nAcme::B 1.0 A/AU/AUTHOR/Acme-B-1.0.tar.gz\nAcme::A undef A/AU/AUTHOR/Acme-A-0.1.tar.gz\nZed 2 Z/ZE/ZED/Zed-2.tar.gz\naaa 3 A/AA/AAA/aaa-3.tar.gz\nAcme::B 9.0 B/BO/BOB/Acme-B-9.0.tar.gz\n";
        let gz = dir.join("02packages.details.txt.gz");
        let mut enc = flate2::write::GzEncoder::new(std::fs::File::create(&gz).unwrap(), flate2::Compression::fast());
        std::io::Write::write_all(&mut enc, text.as_bytes()).unwrap();
        enc.finish().unwrap();
        let parsed = PackagesIndex::parse(text);
        // listed twice: the first line, as CPAN::Common::Index and cpm read it
        assert_eq!(parsed.lookup("Acme::B").map(|f| f.distfile).as_deref(), Some("A/AU/AUTHOR/Acme-B-1.0.tar.gz"));
        for round in 0..2 {
            // round 0 builds the table, round 1 reads it back
            let idx = PackagesIndex::load_file(&gz).unwrap();
            assert!(idx.sorted.is_some(), "round {round}");
            for pkg in ["Acme::A", "Acme::B", "Zed", "aaa", "Nope", "Acme", "Zz", "a"] {
                let a = idx.lookup(pkg).map(|f| (f.version, f.distfile));
                let b = parsed.lookup(pkg).map(|f| (f.version, f.distfile));
                assert_eq!(a, b, "{pkg} round {round}");
            }
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// an index whose lines are all broken (a truncated download) lists nothing: empty,
    /// parsed or through the table, so it's fetched again rather than used
    #[test]
    fn only_broken_lines_is_empty() {
        let text = "File: 02packages.details.txt\n\nFoo 1\nBar\n";
        assert!(PackagesIndex::parse(text).is_empty());
        assert!(!PackagesIndex::parse("File: x\n\nFoo 1\nBar 1 A/AU/AUTHOR/Bar-1.tar.gz\n").is_empty());
        let bad = PackagesIndex::parse("File: x\n\nFoo 1 ../bad.tar.gz\n");
        assert!(!bad.is_empty() && !bad.has_release(), "no PAUSE path: a front end's index still, not the main CLI's");
        let dir = std::env::temp_dir().join(format!("bead-table-broken-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let gz = dir.join("02packages.details.txt.gz");
        let mut enc = flate2::write::GzEncoder::new(std::fs::File::create(&gz).unwrap(), flate2::Compression::fast());
        std::io::Write::write_all(&mut enc, text.as_bytes()).unwrap();
        enc.finish().unwrap();
        for round in 0..2 {
            assert!(PackagesIndex::load_file(&gz).unwrap().is_empty(), "round {round}");
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// an index gzipped in two members (as pigz or `cat a.gz b.gz` make) is read to the end,
    /// both through the table and parsed directly
    #[test]
    fn multi_member_gzip() {
        let dir = std::env::temp_dir().join(format!("bead-table-multigz-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut bytes = vec![];
        for part in ["File: 02packages.details.txt\nLine-Count: 2\n\nAcme::A 1.0 A/AU/AUTHOR/Acme-A-1.0.tar.gz\n", "Zed 2 Z/ZE/ZED/Zed-2.tar.gz\n"] {
            let mut enc = flate2::write::GzEncoder::new(vec![], flate2::Compression::fast());
            std::io::Write::write_all(&mut enc, part.as_bytes()).unwrap();
            bytes.extend(enc.finish().unwrap());
        }
        let gz = dir.join("02packages.details.txt.gz");
        std::fs::write(&gz, &bytes).unwrap();
        let plain = dir.join("02packages.details.txt");
        std::fs::write(&plain, &bytes).unwrap();
        for f in [&gz, &plain] {
            let idx = PackagesIndex::load_file(f).unwrap();
            assert_eq!(idx.lookup("Zed").map(|f| f.distfile).as_deref(), Some("Z/ZE/ZED/Zed-2.tar.gz"), "{}", f.display());
            assert!(idx.lookup("Acme::A").is_some());
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

#[cfg(test)]
mod metacpan_tests {
    use super::*;

    #[test]
    fn module_version() {
        let v = |pkg, dist, range| metacpan_module_version(pkg, dist, Some("3.48".into()), range);
        assert_eq!(v("Pod::Simple", Some("Pod-Simple"), Some("== 3.48")).as_deref(), Some("3.48"));
        assert_eq!(v("Pod::Simple", Some("Pod-Simple"), None).as_deref(), Some("3.48"));
        assert_eq!(v("Pod::Simple::HTMLLegacy", Some("Pod-Simple"), Some("== 5.02")).as_deref(), Some("5.02"));
        assert_eq!(v("Pod::Simple::HTMLLegacy", Some("Pod-Simple"), Some("==5.02")).as_deref(), Some("5.02"));
        assert_eq!(v("Pod::Simple::HTMLLegacy", Some("Pod-Simple"), Some(">= 5")), None);
        assert_eq!(v("Pod::Simple::HTMLLegacy", Some("Pod-Simple"), None), None);
        assert_eq!(v("Foo", None, None).as_deref(), Some("3.48"));
    }
}

#[cfg(test)]
mod cache_path_tests {
    use super::*;

    #[test]
    fn cache_path_hides_credentials() {
        let d = Path::new("/c");
        assert_eq!(cache_path_for(d, "https://darkpan.example.com/teamA/"), Path::new("/c/sources/https%darkpan.example.com%teamA%"));
        let a = cache_path_for(d, "https://alice:s3cret@darkpan.example.com/teamA/");
        let b = cache_path_for(d, "https://bob:other@darkpan.example.com/teamA/");
        assert!(!a.to_string_lossy().contains("s3cret") && !a.to_string_lossy().contains("alice"), "{}", a.display());
        assert_ne!(a, b);
        assert!(a.to_string_lossy().ends_with("darkpan.example.com%teamA%"), "{}", a.display());
    }
}

#[cfg(test)]
mod table_real_tests {
    use super::*;

    /// BEAD_TEST_02PACKAGES=/path/to/02packages.details.txt.gz cargo test real_index
    #[test]
    fn real_index_table_matches_parse() {
        let Some(gz) = std::env::var_os("BEAD_TEST_02PACKAGES") else { return };
        let dir = std::env::temp_dir().join(format!("bead-real-table-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let copy = dir.join("02packages.details.txt.gz");
        std::fs::copy(&gz, &copy).unwrap();
        let mut text = String::new();
        flate2::read::MultiGzDecoder::new(std::fs::File::open(&copy).unwrap()).read_to_string(&mut text).unwrap();
        let parsed = PackagesIndex::parse(&text);
        let table = PackagesIndex::load_file(&copy).unwrap();
        assert!(table.sorted.is_some());
        let mut n = 0;
        for pkg in parsed.map.keys() {
            let a = table.lookup(pkg).map(|f| (f.version, f.distfile));
            let b = parsed.lookup(pkg).map(|f| (f.version, f.distfile));
            assert_eq!(a, b, "{pkg}");
            n += 1;
        }
        for miss in ["", "Nope::Nope", "a", "zzzz", "Plack::", "~"] {
            assert_eq!(table.lookup(miss).is_some(), parsed.lookup(miss).is_some(), "{miss}");
        }
        eprintln!("checked {n} packages");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

#[cfg(test)]
mod freshness_tests {
    use super::*;

    /// a cached index dated in the future (the clock was set back, a cache restored from
    /// elsewhere) isn't taken for fresh until the clock catches up: the mirror is asked
    #[test]
    fn future_dated_copy_is_checked_again() {
        use std::io::{Read, Write};
        let gz = |text: &str| {
            let mut enc = flate2::write::GzEncoder::new(vec![], flate2::Compression::fast());
            enc.write_all(text.as_bytes()).unwrap();
            enc.finish().unwrap()
        };
        let newer = gz("File: 02packages.details.txt\n\nOld 1 A/AU/AUTHOR/Old-1.tar.gz\nNew 1 A/AU/AUTHOR/New-1.tar.gz\n");
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        // not joined: it's asked once, or (the bug) never
        std::thread::spawn(move || {
            for s in listener.incoming() {
                let mut s = s.unwrap();
                let mut buf = [0u8; 4096];
                let _ = s.read(&mut buf).unwrap();
                let head = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", newer.len());
                s.write_all(head.as_bytes()).unwrap();
                s.write_all(&newer).unwrap();
            }
        });
        let cache = std::env::temp_dir().join(format!("bead-index-future-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&cache);
        let mirror = format!("http://127.0.0.1:{port}");
        let local = cache_path_for(&cache, &mirror).join("02packages.details.txt.gz");
        std::fs::create_dir_all(local.parent().unwrap()).unwrap();
        std::fs::write(&local, gz("File: 02packages.details.txt\n\nOld 1 A/AU/AUTHOR/Old-1.tar.gz\n")).unwrap();
        let tomorrow = SystemTime::now() + Duration::from_secs(86400);
        std::fs::File::options().write(true).open(&local).unwrap().set_modified(tomorrow).unwrap();
        let idx = mirror_index(&Http::with_retries(0), &cache, &mirror, Duration::from_secs(3600), false).unwrap();
        let found = idx.lookup("New").is_some();
        let _ = std::fs::remove_dir_all(&cache);
        assert!(found, "the copy dated tomorrow was used without asking the mirror");
    }

    fn gz(text: &str) -> Vec<u8> {
        use std::io::Write;
        let mut enc = flate2::write::GzEncoder::new(vec![], flate2::Compression::fast());
        enc.write_all(text.as_bytes()).unwrap();
        enc.finish().unwrap()
    }

    /// a server answering every request with `status`, and how many requests it got
    fn server(status: &'static str) -> (String, std::sync::Arc<std::sync::atomic::AtomicUsize>) {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let asked = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let n = asked.clone();
        std::thread::spawn(move || {
            for s in listener.incoming() {
                let mut s = s.unwrap();
                let _ = s.read(&mut [0u8; 4096]).unwrap();
                n.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                s.write_all(format!("HTTP/1.1 {status}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").as_bytes()).unwrap();
            }
        });
        (format!("http://127.0.0.1:{port}"), asked)
    }

    fn cache_with_copy(name: &str, mirror: &str) -> PathBuf {
        let cache = std::env::temp_dir().join(format!("bead-index-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&cache);
        let local = cache_path_for(&cache, mirror).join("02packages.details.txt.gz");
        std::fs::create_dir_all(local.parent().unwrap()).unwrap();
        std::fs::write(&local, gz("File: 02packages.details.txt\n\nOld 1 A/AU/AUTHOR/Old-1.tar.gz\n")).unwrap();
        cache
    }

    /// the copy is used when the mirror can't say whether it's current (a 503 here), and
    /// not when the index is gone (404) or there's no copy
    #[test]
    fn unreachable_mirror_falls_back_to_the_copy() {
        let http = Http::with_retries(0);
        let (down, asked) = server("503 Service Unavailable");
        let cache = cache_with_copy("down", &down);
        let idx = mirror_index(&http, &cache, &down, Duration::ZERO, false).unwrap();
        assert!(idx.lookup("Old").is_some());
        assert_eq!(asked.load(std::sync::atomic::Ordering::SeqCst), 1, "it was asked");
        let _ = std::fs::remove_dir_all(&cache);
        let e = mirror_index(&http, &cache, &down, Duration::ZERO, false).err().unwrap().to_string();
        assert!(e.contains("503"), "no copy to fall back to: {e}");

        let (gone, _) = server("404 Not Found");
        let cache = cache_with_copy("gone", &gone);
        let e = mirror_index(&http, &cache, &gone, Duration::ZERO, false).err().unwrap().to_string();
        assert!(e.starts_with("Cannot fetch"), "{e}");
        let _ = std::fs::remove_dir_all(&cache);
    }

    /// a 200 that isn't an index doesn't replace the copy, which answers
    #[test]
    fn a_download_that_is_no_index_keeps_the_copy() {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let mirror = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
        std::thread::spawn(move || {
            for s in listener.incoming() {
                let mut s = s.unwrap();
                let _ = s.read(&mut [0u8; 4096]).unwrap();
                let page = "<html>Please sign in</html>";
                s.write_all(format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{page}", page.len()).as_bytes()).unwrap();
            }
        });
        let cache = cache_with_copy("page", &mirror);
        let local = cache_path_for(&cache, &mirror).join("02packages.details.txt.gz");
        let before = std::fs::read(&local).unwrap();
        let idx = mirror_index(&Http::with_retries(0), &cache, &mirror, Duration::ZERO, false).unwrap();
        assert!(idx.lookup("Old").is_some());
        assert_eq!(std::fs::read(&local).unwrap(), before, "the copy is as it was");
        let left: Vec<_> = std::fs::read_dir(local.parent().unwrap()).unwrap().flatten().map(|e| e.file_name()).filter(|n| n.to_string_lossy().contains(".tmp.")).collect();
        assert!(left.is_empty(), "{left:?}");
        let _ = std::fs::remove_dir_all(&cache);
        let e = mirror_index(&Http::with_retries(0), &cache, &mirror, Duration::ZERO, false).err().unwrap().to_string();
        assert!(e.contains("sent something else"), "with no copy it's an error: {e}");
    }

    /// a server that sends `body` for every request
    fn serving(body: Vec<u8>) -> String {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let mirror = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
        std::thread::spawn(move || {
            for s in listener.incoming() {
                let mut s = s.unwrap();
                let _ = s.read(&mut [0u8; 4096]).unwrap();
                s.write_all(format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len()).as_bytes()).unwrap();
                s.write_all(&body).unwrap();
            }
        });
        mirror
    }

    const NEW_INDEX: &str = "File: 02packages.details.txt\n\nZeta 3 A/AU/AUTHOR/Zeta-3.tar.gz\nBroken\nNew 2 A/AU/AUTHOR/New-2.tar.gz\nNew 1 A/AU/AUTHOR/New-1.tar.gz\nBroken 1 A/AU/AUTHOR/Broken-1.tar.gz\nHalf 1\n";

    /// a download's table is written from the read that checked it, and is the table a
    /// read of the copy builds
    #[test]
    fn a_download_is_read_once() {
        let mirror = serving(gz(NEW_INDEX));
        let cache = cache_with_copy("once", &mirror);
        let local = cache_path_for(&cache, &mirror).join("02packages.details.txt.gz");
        let table = local.with_extension("table");
        let loads = crate::trace::INDEX_LOADS.get();
        let idx = mirror_index(&Http::with_retries(0), &cache, &mirror, Duration::ZERO, false).unwrap();
        // other tests load indexes too, so the count is only an upper bound when it's 1
        let loads = crate::trace::INDEX_LOADS.get() - loads;
        assert!(idx.sorted.is_some(), "the index is its table");
        assert_eq!(idx.lookup("New").unwrap().distfile, "A/AU/AUTHOR/New-2.tar.gz");
        assert_eq!(idx.lookup("Broken").unwrap().distfile, "A/AU/AUTHOR/Broken-1.tar.gz");
        assert!(idx.lookup("Old").is_none() && idx.lookup("Half").is_none());
        assert!(idx.lookup_checked("Half").is_err());
        assert_eq!(std::fs::read(&local).unwrap(), gz(NEW_INDEX));
        let written = std::fs::read(&table).unwrap();
        drop(idx);
        // the table a later run finds is valid for the copy, and the same one a read builds
        let loaded = PackagesIndex::load_file(&local).unwrap();
        assert_eq!(std::fs::read(&table).unwrap(), written, "the table was valid: not rewritten");
        drop(loaded);
        std::fs::remove_file(&table).unwrap();
        PackagesIndex::load_file(&local).unwrap();
        assert_eq!(std::fs::read(&table).unwrap(), written, "the same table as a read of the copy builds");
        let _ = std::fs::remove_dir_all(&cache);
        if loads != 1 {
            eprintln!("note: {loads} index loads counted while other tests ran");
        }
    }

    /// what's kept from a download goes with that file alone
    #[test]
    fn a_checked_download_is_tied_to_its_file() {
        let dir = std::env::temp_dir().join(format!("bead-index-checked-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let new = dir.join("02packages.details.txt.gz.tmp.1");
        let local = dir.join("02packages.details.txt.gz");
        std::fs::write(&new, gz(NEW_INDEX)).unwrap();
        let read = || Checked::read(&new).unwrap().unwrap();
        // the same file, renamed
        std::fs::copy(&new, &local).unwrap();
        assert!(PackagesIndex::from_checked(&local, read()).unwrap().lookup("Zeta").is_some());
        // a file of the same length whose text has another checksum
        let mut other = gz(NEW_INDEX);
        let crc = other.len() - 8;
        other[crc] ^= 1;
        std::fs::write(&local, other).unwrap();
        assert!(PackagesIndex::from_checked(&local, read()).is_err());
        // another length, and no file
        std::fs::write(&local, gz("File: 02packages.details.txt\n\nOld 1 A/AU/AUTHOR/Old-1.tar.gz\n")).unwrap();
        assert!(PackagesIndex::from_checked(&local, read()).is_err());
        std::fs::remove_file(&local).unwrap();
        assert!(PackagesIndex::from_checked(&local, read()).is_err());

        // what the check refuses, and what it accepts without keeping
        let check = |bytes: &[u8]| {
            std::fs::write(&new, bytes).unwrap();
            Checked::read(&new).map(|c| c.is_some())
        };
        let whole = gz(NEW_INDEX);
        assert!(check(&whole[..whole.len() - 5]).unwrap_err().starts_with("it isn't a package index"), "cut short");
        let mut two = gz("File: 02packages.details.txt\n\n");
        two.extend(gz(NEW_INDEX));
        assert_eq!(check(&two), Ok(true), "gzip members one after another");
        let latin1 = {
            use std::io::Write;
            let mut enc = flate2::write::GzEncoder::new(vec![], flate2::Compression::fast());
            enc.write_all(b"File: x\n\nCaf\xe9 1 A/AU/AUTHOR/Cafe-1.tar.gz\n").unwrap();
            enc.finish().unwrap()
        };
        assert!(check(&latin1).unwrap_err().starts_with("it isn't a package index"), "not UTF-8");
        assert_eq!(check(&gz("File: x\n\nHalf 1\nBroken\n")), Err("it has no packages".to_string()));
        assert_eq!(check(&gz("")), Err("it has no packages".to_string()));
        assert_eq!(check(b"<html>Please sign in</html>"), Err("it has no packages".to_string()));
        assert_eq!(check(NEW_INDEX.as_bytes()), Ok(false), "plain text is read, as before, and not kept");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// the copy is reused without a request within `max_age`, and always when offline
    #[test]
    fn no_request_within_max_age_or_offline() {
        let http = Http::with_retries(0);
        let (mirror, asked) = server("503 Service Unavailable");
        let cache = cache_with_copy("quiet", &mirror);
        assert!(mirror_index(&http, &cache, &mirror, Duration::from_secs(3600), false).unwrap().lookup("Old").is_some());
        assert!(mirror_index(&http, &cache, &mirror, Duration::ZERO, true).unwrap().lookup("Old").is_some());
        assert_eq!(asked.load(std::sync::atomic::Ordering::SeqCst), 0);
        let _ = std::fs::remove_dir_all(&cache);
        let e = mirror_index(&http, &cache, &mirror, Duration::ZERO, true).err().unwrap().to_string();
        assert!(e.contains("isn't in the cache"), "{e}");
        assert_eq!(asked.load(std::sync::atomic::Ordering::SeqCst), 0, "offline asks nothing, copy or not");
    }
}
