//! Distribution identities: CPAN::DistnameInfo-style parsing of PAUSE paths.

use std::path::PathBuf;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Source {
    Cpan,
    Local,
}

#[derive(Clone, Debug)]
pub struct Dist {
    pub source: Source,
    /// PAUSE path, e.g. "M/MI/MIYAGAWA/Plack-1.0047.tar.gz"
    pub pathname: Option<String>,
    pub uris: Vec<String>,
    /// an already unpacked/local directory
    pub dir: Option<PathBuf>,
    pub module: Option<String>,
    pub module_version: Option<String>,
    pub cpanid: String,
    pub filename: String,
    pub distvname: String,
    pub dist: String,
    pub version: String,
    /// sha256 of the downloaded archive
    pub sha256: Option<String>,
    /// a git checkout's repository and the ref asked for (recorded in install.json, PER-90)
    pub git: Option<String>,
    pub git_ref: Option<String>,
}

impl Dist {
    pub fn empty(source: Source) -> Dist {
        Dist {
            source,
            pathname: None,
            uris: vec![],
            dir: None,
            module: None,
            module_version: None,
            cpanid: String::new(),
            filename: String::new(),
            distvname: String::new(),
            dist: String::new(),
            version: String::new(),
            sha256: None,
            git: None,
            git_ref: None,
        }
    }

    /// `path` is a PAUSE path with or without the leading "M/MI/": "MIYAGAWA/Plack-1.0.tar.gz".
    pub fn cpan(path: &str, url: Option<String>, mirrors: &[String]) -> Dist {
        let path = expand_pause_path(path);
        let mut d = Dist::empty(Source::Cpan);
        let info = DistnameInfo::new(&path);
        d.cpanid = info.cpanid;
        d.filename = info.filename;
        d.distvname = info.distvname;
        d.dist = info.dist;
        d.version = info.version;
        d.uris = match url {
            Some(u) => vec![u],
            None => mirrors.iter().map(|m| format!("{}/authors/id/{}", m.trim_end_matches('/'), path)).collect(),
        };
        d.pathname = Some(path);
        d
    }

}

/// "MIYAGAWA/Foo-1.0.tar.gz" -> "M/MI/MIYAGAWA/Foo-1.0.tar.gz"
pub fn expand_pause_path(path: &str) -> String {
    let p = path.trim_start_matches('/');
    let first = p.split('/').next().unwrap_or("");
    if first.len() >= 2 && first.chars().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '-') && !(first.len() == 1) {
        // already "M/MI/..."? only if first component is one letter
        format!("{}/{}/{}", &first[..1], &first[..2], p)
    } else {
        p.to_string()
    }
}

pub struct DistnameInfo {
    pub cpanid: String,
    pub filename: String,
    pub distvname: String,
    pub dist: String,
    pub version: String,
}

impl DistnameInfo {
    pub fn new(path: &str) -> DistnameInfo {
        let parts: Vec<&str> = path.split('/').collect();
        let filename = parts.last().copied().unwrap_or("").to_string();
        let cpanid = if parts.len() >= 3 && parts[0].len() == 1 { parts[2].to_string() } else if parts.len() >= 2 { parts[0].to_string() } else { String::new() };
        let distvname = strip_archive_ext(&filename).to_string();
        let (dist, version) = split_distvname(&distvname);
        DistnameInfo { cpanid, filename, distvname, dist, version }
    }
}

pub fn strip_archive_ext(f: &str) -> &str {
    for ext in [".tar.gz", ".tar.bz2", ".tar.xz", ".tgz", ".tbz", ".zip", ".tar"] {
        if let Some(s) = f.strip_suffix(ext) {
            return s;
        }
    }
    f
}

/// CPAN::DistnameInfo::distname_info, simplified: split "Foo-Bar-1.23" at the last '-'
/// that is followed by a version-looking string.
pub fn split_distvname(s: &str) -> (String, String) {
    let bytes = s.as_bytes();
    let mut idx = None;
    for (i, &b) in bytes.iter().enumerate() {
        if b == b'-' && i + 1 < bytes.len() {
            let next = bytes[i + 1];
            let v_digit = next == b'v' && i + 2 < bytes.len() && bytes[i + 2].is_ascii_digit();
            if next.is_ascii_digit() || v_digit {
                idx = Some(i);
            }
        }
    }
    match idx {
        Some(i) => (s[..i].to_string(), s[i + 1..].to_string()),
        None => (s.to_string(), String::new()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn distname() {
        let i = DistnameInfo::new("M/MI/MIYAGAWA/Plack-1.0047.tar.gz");
        assert_eq!(i.cpanid, "MIYAGAWA");
        assert_eq!(i.dist, "Plack");
        assert_eq!(i.version, "1.0047");
        assert_eq!(i.distvname, "Plack-1.0047");
        let (d, v) = split_distvname("Perl6-Str-v0.0.4");
        assert_eq!((d.as_str(), v.as_str()), ("Perl6-Str", "v0.0.4"));
        assert_eq!(expand_pause_path("MIYAGAWA/Plack-1.0.tar.gz"), "M/MI/MIYAGAWA/Plack-1.0.tar.gz");
        assert_eq!(expand_pause_path("M/MI/MIYAGAWA/Plack-1.0.tar.gz"), "M/MI/MIYAGAWA/Plack-1.0.tar.gz");
    }
}
