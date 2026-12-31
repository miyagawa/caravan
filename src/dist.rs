//! Distribution identities: CPAN::DistnameInfo-style parsing of PAUSE paths.

use std::path::{Path, PathBuf};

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
    /// the archive came from public CPAN (recorded in install.json)
    pub cpan_archive: bool,
    /// a git checkout's repository and the ref asked for (recorded in install.json)
    pub git: Option<String>,
    pub git_ref: Option<String>,
    /// the commit checked out: the build is keyed by it
    pub git_rev: Option<String>,
    /// found among the pinned versions (the snapshot): what the lock says, never cooled down
    pub pinned: bool,
    /// the build of it the project's resolver picked in the artifact repository: used as it
    /// is, with nothing looked up or fetched
    pub prebuilt: Option<PathBuf>,
    /// its `uris` are the only places its archive comes from (the main CLI's index pin): no
    /// other host is tried for it
    pub exclusive: bool,
    /// a cpanfile `url`'s dist: the url (a file's or a directory's as its real path), which
    /// its build records as what it was made from, for the resolver's `url` pin
    pub asked: Option<String>,
    /// named by a URL (a target, or a cpanfile `url`) that has a PAUSE path, not found in an
    /// index: `uris` is that URL alone. On a host that isn't public CPAN, a build of the
    /// PAUSE release is used only when it was made from the same bytes (`Engine::prebuilt`)
    pub from_url: bool,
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
            cpan_archive: false,
            git: None,
            git_ref: None,
            git_rev: None,
            pinned: false,
            prebuilt: None,
            exclusive: false,
            asked: None,
            from_url: false,
        }
    }

    /// `path` is a PAUSE path with or without the leading "M/MI/": "MIYAGAWA/Plack-1.0.tar.gz".
    /// An error for one that isn't (check_pause_path): it would name a file outside the
    /// mirror, the download cache or the work directory.
    pub fn cpan(path: &str, url: Option<String>, mirrors: &[String]) -> anyhow::Result<Dist> {
        let path = check_pause_path(path).map_err(|e| anyhow::anyhow!("{e}"))?;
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
        Ok(d)
    }

}

/// `path` (from an index, a snapshot, MetaDB or MetaCPAN, or a cpanfile's `dist`) as a
/// PAUSE path, expanded: "AUTHOR/Foo-1.0.tar.gz" or "A/AU/AUTHOR/Foo-1.0.tar.gz", relative,
/// with no empty, `.` or `..` component and no backslash, NUL or other control character. Such a path is joined to
/// the download cache, the work directory and `--save-dists`, and to a mirror's URL: one
/// that isn't could name any file there. The error says what's wrong with it.
pub fn check_pause_path(path: &str) -> Result<String, String> {
    let bad = |why: &str| Err(format!("Invalid PAUSE path {path:?}: {why}"));
    if path.is_empty() {
        return bad("it's empty");
    }
    if path.contains(['\\', '\0']) {
        return bad("it has a backslash or a NUL");
    }
    if path.contains(|c: char| c.is_control()) {
        return bad("it has a control character");
    }
    if path.starts_with('/') {
        return bad("it's absolute");
    }
    if let Some(c) = path.split('/').find(|c| c.is_empty() || *c == "." || *c == "..") {
        return bad(if c.is_empty() { "it has an empty component" } else { "it has a . or .. component" });
    }
    let id_ok = |id: &str| id.len() >= 2 && id.bytes().take(2).all(|b| b.is_ascii_uppercase()) && id.bytes().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'-');
    let parts: Vec<&str> = path.split('/').collect();
    // A/AU/AUTHOR/file..., or AUTHOR/file... (which expand_pause_path makes the former)
    let full = parts.len() >= 4 && parts[0].len() == 1 && parts[1].len() == 2 && id_ok(parts[2]) && parts[2].starts_with(parts[1]) && parts[1].starts_with(parts[0]);
    let short = parts.len() >= 2 && id_ok(parts[0]);
    if !full && !short {
        return bad("it isn't AUTHOR/... or A/AU/AUTHOR/...");
    }
    let expanded = if full { path.to_string() } else { expand_pause_path(path) };
    // a distvname is a directory name: `...tar.gz` would make it `..`
    let distvname = DistnameInfo::new(&expanded).distvname;
    if distvname == "." || distvname == ".." {
        return bad("its archive is named after . or ..");
    }
    Ok(expanded)
}

/// Whether `s` is one path component and only names something in its directory: not
/// empty, `.` or `..`, and with no slash, backslash or NUL (a cpanid or distvname that names
/// an artifact's directory)
pub fn safe_component(s: &str) -> bool {
    !s.is_empty() && s != "." && s != ".." && !s.contains(['/', '\\', '\0'])
}

/// `path` with `.` and `..` resolved by name (no filesystem access); a `..` with nothing
/// before it to take away is kept
pub fn lexical_normalize(path: &Path) -> PathBuf {
    use std::path::Component;
    let mut out: Vec<Component> = vec![];
    for c in path.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => match out.last() {
                Some(Component::Normal(_)) => {
                    out.pop();
                }
                Some(Component::RootDir | Component::Prefix(_)) => {}
                _ => out.push(c),
            },
            c => out.push(c),
        }
    }
    out.iter().collect()
}

/// `path`, when it's lexically under `root` (and isn't root itself): what the download
/// cache, the work directory and the artifact repository check a path made from index data
/// against before they read, write, rename or delete it. An error names both.
pub fn contained(root: &Path, path: &Path) -> anyhow::Result<PathBuf> {
    let (r, p) = (lexical_normalize(root), lexical_normalize(path));
    // normalized, a `..` is only ever at the front: a path under root has none after it
    if p != r && p.starts_with(&r) {
        return Ok(path.to_path_buf());
    }
    anyhow::bail!("{} isn't under {}", path.display(), root.display())
}

/// "MIYAGAWA/Foo-1.0.tar.gz" -> "M/MI/MIYAGAWA/Foo-1.0.tar.gz"
pub fn expand_pause_path(path: &str) -> String {
    let p = path.trim_start_matches('/');
    let first = p.split('/').next().unwrap_or("");
    if first.len() >= 2 && first.chars().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '-') {
        // (a path that's "M/MI/..." already starts with one letter, and is left as it is)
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
    let ends = token_ends(b);
    while let Some(e) = unit(b, end, &ends) {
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
/// `ends` is `token_ends(b)`.
fn unit(b: &[u8], pos: usize, ends: &[Option<usize>]) -> Option<usize> {
    let mut a_end = pos;
    while a_end < b.len() && matches!(b[a_end], b'-' | b'+' | b'.') {
        a_end += 1;
    }
    // [-+.]* is greedy: the longest run first, then shorter
    (pos..=a_end).rev().find_map(|a| ends[a])
}

/// For each position, where the token loop (greedy *) then the terminator first end when
/// they start there. Worked out from the end of the name back, since a position's answer
/// only depends on later ones: linear, and no deeper for a long name.
fn token_ends(b: &[u8]) -> Vec<Option<usize>> {
    let n = b.len();
    let alnum = |i: usize| i < n && b[i].is_ascii_alphanumeric();
    let mut ends: Vec<Option<usize>> = vec![None; n + 1];
    // for a position in a run of alphanumerics: the first end among the positions after
    // it up to the run's end, the furthest first (one more token, the longest first)
    let mut later: Option<usize> = None;
    for pos in (0..n).rev() {
        let mut r = None;
        if alnum(pos) {
            later = if alnum(pos + 1) { later.or(ends[pos + 1]) } else { ends[pos + 1] };
            r = later;
        }
        if r.is_none() && b[pos] == b'_' {
            let after_nondigit = pos > 0 && !b[pos - 1].is_ascii_digit();
            let before_nondigit = pos + 1 == n || !b[pos + 1].is_ascii_digit();
            if after_nondigit || before_nondigit {
                r = ends[pos + 1];
            }
        }
        // no more tokens: the terminator, then the lookbehind
        if r.is_none() {
            let c = b[pos];
            let term = (c.is_ascii_alphabetic() && (pos + 1 == n || !b[pos + 1].is_ascii_alphabetic())) || (c.is_ascii_digit() && b.get(pos + 1) == Some(&b'-'));
            let e = pos + 1;
            if term && !(e >= 2 && matches!(b[e - 1], b'v' | b'V') && matches!(b[e - 2], b'.' | b'_' | b'-')) {
                r = Some(e);
            }
        }
        ends[pos] = r;
    }
    ends
}

/// A dist's name without its version, from its release name ("JSON-PP-4.19" => "JSON-PP")
pub(crate) fn name_of(distvname: &str) -> String {
    DistnameInfo::new(&format!("{distvname}.tar.gz")).dist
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

    /// A path from an index or a snapshot that could name a file outside the
    /// download cache, the work directory or the mirror is refused
    #[test]
    fn pause_paths_checked() {
        for ok in ["M/MI/MIYAGAWA/Plack-1.0.tar.gz", "MIYAGAWA/Plack-1.0.tar.gz", "L/LO/LOCAL/sub/Foo-1.tar.gz", "AB-C9/Foo-1.zip"] {
            assert!(check_pause_path(ok).is_ok(), "{ok}");
        }
        assert_eq!(check_pause_path("MIYAGAWA/Plack-1.0.tar.gz").unwrap(), "M/MI/MIYAGAWA/Plack-1.0.tar.gz");
        for bad in [
            "",
            "../../../evil/Foo-1.0.tar.gz",
            "A/AU/AUTHOR/../../../../../../evil/Foo-1.0.tar.gz",
            "AUTHOR/../Foo-1.0.tar.gz",
            "AUTHOR/./Foo-1.0.tar.gz",
            "AUTHOR//Foo-1.0.tar.gz",
            "AUTHOR/Foo-1.0.tar.gz/",
            "/etc/passwd",
            "/M/MI/MIYAGAWA/Plack-1.0.tar.gz",
            "M/MI/MIYAGAWA\\..\\Plack-1.0.tar.gz",
            "M/MI/MIYAGAWA/Plack\0-1.0.tar.gz",
            "Foo-1.0.tar.gz",
            "authors/id/M/MI/MIYAGAWA/Plack-1.0.tar.gz",
            "M/MX/MIYAGAWA/Plack-1.0.tar.gz",
            "M/MI/miyagawa/Plack-1.0.tar.gz",
            "A/AU/AUTHOR",
            "AUTHOR/...tar.gz",
        ] {
            assert!(check_pause_path(bad).is_err(), "{bad:?}");
        }
        assert!(check_pause_path("../x/Foo.tar.gz").unwrap_err().contains("\"../x/Foo.tar.gz\""));
        // a snapshot's `pathname: ...\r\r` kept a CR, and lost another each time it was written
        for p in ["A/AA/AAA/Foo-1.0.tar.gz\r", "AAA/Foo\t-1.0.tar.gz", "AAA/Foo-1.0\u{1}.tar.gz", "AAA/Foo\u{85}.tar.gz"] {
            assert!(check_pause_path(p).unwrap_err().contains("control character"), "{p:?}");
        }
        for c in ["", ".", "..", "a/b", "a\\b", "a\0b"] {
            assert!(!safe_component(c), "{c:?}");
        }
        assert!(safe_component("MIYAGAWA@1a2b") && safe_component("Plack-1.0"));
    }

    #[test]
    fn contained_paths() {
        let root = Path::new("/c/dists");
        assert!(contained(root, Path::new("/c/dists/ns/M/MI/MIYAGAWA/Foo.tar.gz")).is_ok());
        assert!(contained(root, Path::new("/c/dists/ns/./A/../B")).is_ok());
        for bad in ["/c/dists", "/c/dists/ns/../../evil", "/c/dists/../dists2/x", "/elsewhere/x", "/c/dists/ns/../.."] {
            assert!(contained(root, Path::new(bad)).is_err(), "{bad}");
        }
        // a relative root: a leading .. isn't dropped
        assert!(contained(Path::new("cache"), Path::new("cache/../../x")).is_err());
        assert!(contained(Path::new("../cache"), Path::new("../cache/x")).is_ok());
        assert_eq!(lexical_normalize(Path::new("/a/../../b/./c")), Path::new("/b/c"));
        assert_eq!(lexical_normalize(Path::new("a/../../b")), Path::new("../b"));
    }
}
