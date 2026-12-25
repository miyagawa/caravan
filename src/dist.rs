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
    /// found among the pinned versions (the snapshot): what the lock says, never cooled down
    pub pinned: bool,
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
            pinned: false,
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
    /// CPAN::DistnameInfo->new: cpanid from `X/XY/CPANID/`, filename everything after it
    /// (PAUSE subdirectories kept), and dist/version from distname_info when it's an archive.
    pub fn new(path: &str) -> DistnameInfo {
        let mut p = path.to_string();
        while p.contains("//") {
            p = p.replace("//", "/");
        }
        let (cpanid, filename) = match pause_prefix(&p) {
            Some((id, rest)) => (id.to_string(), rest.to_string()),
            None => (String::new(), p.clone()),
        };
        let base = p.rsplit('/').next().unwrap_or("");
        let distvname = strip_archive_ext(base).map(String::from).unwrap_or_default();
        let (dist, version) = if distvname.is_empty() { (String::new(), String::new()) } else { distname_info(&distvname) };
        DistnameInfo { cpanid, filename, distvname, dist, version }
    }
}

/// `^(((.*?/)?authors/)?id/)?([A-Z])/(\4[A-Z])/(\5[-A-Z0-9]*)/`: the cpanid and the rest
fn pause_prefix(p: &str) -> Option<(&str, &str)> {
    fn try_at(s: &str) -> Option<(&str, &str)> {
        let mut it = s.splitn(4, '/');
        let (a, b, c, rest) = (it.next()?, it.next()?, it.next()?, it.next()?);
        let ok = a.len() == 1
            && a.bytes().all(|x| x.is_ascii_uppercase())
            && b.len() == 2
            && b.starts_with(a)
            && b.as_bytes()[1].is_ascii_uppercase()
            && c.starts_with(b)
            && c.bytes().all(|x| x.is_ascii_uppercase() || x.is_ascii_digit() || x == b'-');
        ok.then_some((c, rest))
    }
    if let Some(r) = try_at(p) {
        return Some(r);
    }
    // the optional `(.*?/)?authors/id/` or `id/` in front, shortest first
    let mut from = 0;
    while let Some(i) = p[from..].find("id/") {
        let at = from + i;
        let lead = &p[..at];
        if (lead.is_empty() || lead == "authors/" || lead.ends_with("/authors/"))
            && let Some(r) = try_at(&p[at + 3..])
        {
            return Some(r);
        }
        from = at + 1;
    }
    None
}

/// the archive name without its extension, for what CPAN::DistnameInfo counts as one:
/// `([^/]+)\.(tar\.(?:g?z|bz2)|zip|tgz)$`, any case
pub fn strip_archive_ext(f: &str) -> Option<&str> {
    let lower = f.to_ascii_lowercase();
    for ext in [".tar.gz", ".tar.z", ".tar.bz2", ".zip", ".tgz"] {
        if lower.ends_with(ext) && f.len() > ext.len() {
            return Some(&f[..f.len() - ext.len()]);
        }
    }
    None
}

/// CPAN::DistnameInfo::distname_info: (dist, version), version "" for none (undef).
pub fn distname_info(file: &str) -> (String, String) {
    let b = file.as_bytes();
    // the regex: ^((?:UNIT)+)(.*)$. Once a UNIT matches, the rest (more units, or .*) always
    // succeeds, so perl never backtracks into an earlier unit: take each unit's first match
    let mut end = 0;
    while let Some(e) = unit(b, end) {
        end = e;
    }
    if end == 0 {
        return (file.to_string(), String::new());
    }
    let mut dist = file[..end].to_string();
    let mut version = file[end..].to_string();
    if version.is_empty()
        && let Some(d) = dist.strip_suffix("-undef")
    {
        dist = d.to_string();
    }
    if let Some(v) = version.strip_suffix("-withoutworldwriteables") {
        version = v.to_string();
    }
    // ^(-[Vv].*)-(\d.*): Unicode-Collate-Standard-V3_1_1-0.1, the V3_1_1 is the dist's
    // (.* is greedy: the last -digit)
    if version.len() > 1 && version.starts_with('-') && matches!(version.as_bytes()[1], b'V' | b'v')
        && let Some(i) = last_dash_digit(&version, 2)
    {
        dist.push_str(&version[..i]);
        version = version[i + 1..].to_string();
    }
    // (.+_.*)-(\d.*): Task-Deprecations5_14-1.00 (5_14 is the dist's); greedy, so the last
    // -digit after an underscore that has something before it
    if let Some(u) = version.get(1..).and_then(|v| v.find('_')).map(|u| u + 1)
        && let Some(i) = last_dash_digit(&version, u + 1)
    {
        dist.push_str(&version[..i]);
        version = version[i + 1..].to_string();
    }
    if let Some(d) = dist.strip_suffix(".pm") {
        dist = d.to_string();
    }
    // -(\d+\w)$ when there's no version: Foo-Bar-2a
    if version.is_empty()
        && let Some(i) = dist.rfind('-')
    {
        let t = &dist[i + 1..];
        let tb = t.as_bytes();
        if tb.len() >= 2 && tb[..tb.len() - 1].iter().all(|c| c.is_ascii_digit()) && (tb[tb.len() - 1].is_ascii_alphanumeric() || tb[tb.len() - 1] == b'_') {
            version = t.to_string();
            dist.truncate(i);
        }
    }
    // a bare-number version takes the dist's last -word: Foo-1.0-2 style splits
    if !version.is_empty() && version.bytes().all(|c| c.is_ascii_digit())
        && let Some(i) = dist.rfind('-')
        && i + 1 < dist.len()
        && dist[i + 1..].bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
    {
        version = format!("{}{}", &dist[i + 1..], version);
        dist.truncate(i);
    }
    let has_d_dot_d = version.as_bytes().windows(3).any(|w| w[0].is_ascii_digit() && w[1] == b'.' && w[2].is_ascii_digit());
    let lead: &[char] = if has_d_dot_d { &['-', '_', '.'] } else { &['-', '_'] };
    version = version.trim_start_matches(lead).to_string();
    (dist, version)
}

/// the last `-` followed by a digit, at or after `from`
fn last_dash_digit(s: &str, from: usize) -> Option<usize> {
    let b = s.as_bytes();
    (from..b.len().saturating_sub(1)).rev().find(|&i| b[i] == b'-' && b[i + 1].is_ascii_digit())
}

/// One UNIT of distname_info's regex, from `pos`; where perl's backtracking first finds
/// it ending:
///   [-+.]* (?:[A-Za-z0-9]+|(?<=\D)_|_(?=\D))* (?:[A-Za-z](?=[^A-Za-z]|$)|\d(?=-)) (?<![._-][vV])
fn unit(b: &[u8], pos: usize) -> Option<usize> {
    let mut a_end = pos;
    while a_end < b.len() && matches!(b[a_end], b'-' | b'+' | b'.') {
        a_end += 1;
    }
    // [-+.]* is greedy: the longest run first, then shorter
    for a in (pos..=a_end).rev() {
        let mut failed = vec![false; b.len() + 1];
        if let Some(e) = tokens(b, a, &mut failed) {
            return Some(e);
        }
    }
    None
}

/// The token loop (greedy *) then the terminator; `failed` remembers positions already
/// tried (the terminator only depends on where it starts), which keeps this linear.
fn tokens(b: &[u8], pos: usize, failed: &mut [bool]) -> Option<usize> {
    if failed[pos] {
        return None;
    }
    // one more token first (greedy), longest alnum run first
    let mut run = pos;
    while run < b.len() && b[run].is_ascii_alphanumeric() {
        run += 1;
    }
    for e in (pos + 1..=run).rev() {
        if let Some(r) = tokens(b, e, failed) {
            return Some(r);
        }
    }
    if pos < b.len() && b[pos] == b'_' {
        let after_nondigit = pos > 0 && !b[pos - 1].is_ascii_digit();
        let before_nondigit = pos + 1 == b.len() || !b[pos + 1].is_ascii_digit();
        if (after_nondigit || before_nondigit)
            && let Some(r) = tokens(b, pos + 1, failed)
        {
            return Some(r);
        }
    }
    // no more tokens: the terminator, then the lookbehind
    if pos < b.len() {
        let c = b[pos];
        let term = (c.is_ascii_alphabetic() && (pos + 1 == b.len() || !b[pos + 1].is_ascii_alphabetic())) || (c.is_ascii_digit() && b.get(pos + 1) == Some(&b'-'));
        let e = pos + 1;
        if term && !(e >= 2 && matches!(b[e - 1], b'v' | b'V') && matches!(b[e - 2], b'.' | b'_' | b'-')) {
            return Some(e);
        }
    }
    failed[pos] = true;
    None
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
        let (d, v) = distname_info("Perl6-Str-v0.0.4");
        assert_eq!((d.as_str(), v.as_str()), ("Perl6-Str", "v0.0.4"));
        // CPAN::DistnameInfo's rules (tests/distname-diff checks all of 02packages)
        let dv = |p: &str| {
            let i = DistnameInfo::new(p);
            (i.dist, i.version)
        };
        let s = |a: &str, b: &str| (a.to_string(), b.to_string());
        assert_eq!(dv("J/JC/JCRISTY/Image-Magick-7.1.2-38.tar.gz"), s("Image-Magick", "7.1.2-38"));
        assert_eq!(dv("B/BM/BMIDD/perl5.00402-bindist04-msvcAlpha.tar.gz"), s("perl", "5.00402-bindist04-msvcAlpha"));
        assert_eq!(dv("A/AB/ABC/combine_4.005.tar.gz"), s("combine", "4.005"));
        assert_eq!(dv("A/AB/ABC/Gapp-0.26-withoutworldwriteables.tar.gz"), s("Gapp", "0.26"));
        assert_eq!(dv("A/AB/ABC/CGI.pm-3.0.tar.gz"), s("CGI", "3.0"));
        assert_eq!(dv("A/AB/ABC/Unicode-Collate-Standard-V3_1_1-0.1.tar.gz"), s("Unicode-Collate-Standard-V3_1_1", "0.1"));
        assert_eq!(dv("A/AB/ABC/Task-Deprecations5_14-1.00.tar.gz"), s("Task-Deprecations5_14", "1.00"));
        assert_eq!(dv("A/AB/ABC/Foo-Bar-1.0.TAR.GZ"), s("Foo-Bar", "1.0"));
        assert_eq!(dv("A/AB/ABC/Ref.pm.gz"), s("", ""));
        let i = DistnameInfo::new("A/AA/AAMEND/RADIUS/RADIUS-XMLParser-2.30.tar.gz");
        assert_eq!((i.cpanid.as_str(), i.filename.as_str()), ("AAMEND", "RADIUS/RADIUS-XMLParser-2.30.tar.gz"));
        assert_eq!(expand_pause_path("MIYAGAWA/Plack-1.0.tar.gz"), "M/MI/MIYAGAWA/Plack-1.0.tar.gz");
        assert_eq!(expand_pause_path("M/MI/MIYAGAWA/Plack-1.0.tar.gz"), "M/MI/MIYAGAWA/Plack-1.0.tar.gz");
    }
}
