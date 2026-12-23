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
}

impl PackagesIndex {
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
            if let (Some(pkg), Some(ver), Some(path)) = (it.next(), it.next(), it.next()) {
                map.insert(pkg.to_string(), (ver.to_string(), path.to_string()));
            }
        }
        PackagesIndex { map }
    }

    pub fn load_file(path: &Path) -> Result<PackagesIndex> {
        let bytes = std::fs::read(path).with_context(|| format!("reading {}", path.display()))?;
        let text = if path.extension().map(|e| e == "gz").unwrap_or(false) || bytes.starts_with(&[0x1f, 0x8b]) {
            let mut s = String::new();
            flate2::read::GzDecoder::new(&bytes[..]).read_to_string(&mut s)?;
            s
        } else {
            String::from_utf8_lossy(&bytes).into_owned()
        };
        Ok(PackagesIndex::parse(&text))
    }

    pub fn lookup(&self, package: &str) -> Option<Found> {
        self.map.get(package).map(|(v, p)| Found {
            package: package.to_string(),
            version: if v == "undef" { None } else { Some(v.clone()) },
            distfile: p.clone(),
            download_uri: None,
        })
    }

}

/// Cached index of a mirror's 02packages, refreshed at most every `max_age`.
pub fn mirror_index(http: &Http, cache_dir: &Path, mirror: &str, max_age: Duration) -> Result<PackagesIndex> {
    let local = cache_path_for(cache_dir, mirror).join("02packages.details.txt.gz");
    let fresh = local
        .metadata()
        .and_then(|m| m.modified())
        .map(|t| SystemTime::now().duration_since(t).unwrap_or_default() < max_age)
        .unwrap_or(false);
    let url = format!("{}/modules/02packages.details.txt.gz", mirror.trim_end_matches('/'));
    if !fresh && !http.mirror(&url, &local)? {
        anyhow::bail!("Cannot fetch {url}");
    }
    match PackagesIndex::load_file(&local) {
        Ok(idx) if !idx.map.is_empty() => Ok(idx),
        // a truncated or empty cached copy: drop it and fetch it once more
        _ => {
            let _ = std::fs::remove_file(&local);
            if !http.download(&url, &local)? {
                anyhow::bail!("Cannot fetch {url}");
            }
            let idx = PackagesIndex::load_file(&local)?;
            if idx.map.is_empty() {
                let _ = std::fs::remove_file(&local);
                anyhow::bail!("{url} has no packages");
            }
            Ok(idx)
        }
    }
}

pub fn cache_path_for(cache_dir: &Path, mirror: &str) -> PathBuf {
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

fn strip_leading(distfile: &str) -> String {
    // "M/MI/MIYAGAWA/..." stays; cpanm strips "./../" prefixes from metadb output
    distfile.to_string()
}

/// CPAN MetaDB lookup. With a version range, scan the package history.
pub fn search_cpanmetadb(http: &Http, base: &str, package: &str, range: Option<&str>) -> Result<Option<Found>> {
    let base = format!("{}/", base.trim_end_matches('/'));
    if let Some(range) = range {
        let Some(text) = http.get_string(&format!("{base}history/{package}"))? else { return Ok(None) };
        let req = Requirement::parse(range).unwrap_or_default();
        let mut found: Vec<(Version, String, String)> = vec![];
        for line in text.lines() {
            let mut it = line.split_whitespace();
            if let (Some(p), Some(v), Some(f), None) = (it.next(), it.next(), it.next(), it.next())
                && p == package {
                    found.push((Version::parse(v).unwrap_or_else(Version::zero), v.to_string(), f.to_string()));
                }
        }
        let latest = found.last().map(|x| x.2.clone());
        let mut sorted = found.clone();
        sorted.sort_by(|a, b| b.0.cmp(&a.0));
        for (vo, v, f) in sorted {
            if req.accepts(&vo) {
                let is_latest = latest.as_deref() == Some(f.as_str());
                return Ok(Some(Found {
                    package: package.to_string(),
                    version: Some(v),
                    download_uri: if is_latest { None } else { Some(format!("http://backpan.perl.org/authors/id/{f}")) },
                    distfile: strip_leading(&f),
                }));
            }
        }
        Ok(None)
    } else {
        let Some(text) = http.get_string(&format!("{base}package/{package}"))? else { return Ok(None) };
        let mut distfile = None;
        let mut version = None;
        for line in text.lines() {
            if let Some(v) = line.strip_prefix("distfile:") {
                distfile = Some(v.trim().trim_matches(['\'', '"']).to_string());
            } else if let Some(v) = line.strip_prefix("version:") {
                version = Some(v.trim().trim_matches(['\'', '"']).to_string());
            }
        }
        Ok(distfile.map(|d| Found { package: package.to_string(), version, distfile: strip_leading(&d), download_uri: None }))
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
    let version = v.get("version").map(|x| match x {
        serde_json::Value::String(s) => s.clone(),
        other => other.to_string(),
    });
    Ok(Some(Found {
        package: package.to_string(),
        version,
        download_uri: Some(format!("http://cpan.metacpan.org/authors/id/{distfile}")),
        distfile,
    }))
}
