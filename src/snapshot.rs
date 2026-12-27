//! cpanfile.snapshot, in the Carton format (version 1.0) that Carton and Carmel read and
//! write. The emitter reproduces Carton::Snapshot::Emitter byte for byte.

use anyhow::{bail, Result};
use std::collections::BTreeMap;
use std::path::Path;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SnapshotDist {
    pub name: String,
    pub pathname: String,
    /// package => version (None is written as `undef`)
    pub provides: BTreeMap<String, Option<String>>,
    /// module => requirement string
    pub requirements: BTreeMap<String, String>,
    /// a dist built from a git repository: where from, and the commit (its `pathname` is
    /// empty; the snapshot's pathname line says this, `GitSource::pathname`)
    pub git: Option<GitSource>,
}

/// The git source of a snapshot dist: the repository (credentials masked), the ref the
/// cpanfile asked for (None: the default branch), and the commit that resolved to.
///
/// It's written in the dist's `pathname:` line, as Cargo.lock writes a git source:
/// `git+URL?ref=REF#COMMIT`, or `git+URL#COMMIT` without a ref. Carton's parser takes any
/// text after `pathname: ` and dies on any other line it doesn't know, so a line of its
/// own would make the snapshot unreadable to Carton.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GitSource {
    pub url: String,
    pub git_ref: Option<String>,
    pub rev: String,
}

impl GitSource {
    pub fn pathname(&self) -> String {
        match &self.git_ref {
            Some(r) => format!("git+{}?ref={r}#{}", self.url, self.rev),
            None => format!("git+{}#{}", self.url, self.rev),
        }
    }

    /// `git+URL[?ref=REF]#COMMIT`; None when it isn't one
    pub fn parse(p: &str) -> Option<GitSource> {
        let rest = p.strip_prefix("git+")?;
        let (left, rev) = rest.rsplit_once('#')?;
        if !is_commit_id(rev) {
            return None;
        }
        let (url, git_ref) = match left.rsplit_once("?ref=") {
            Some((u, r)) if !r.is_empty() => (u, Some(r.to_string())),
            _ => (left, None),
        };
        (!url.is_empty()).then(|| GitSource { url: url.to_string(), git_ref, rev: rev.to_ascii_lowercase() })
    }
}

/// A full commit ID: 40 hex digits (SHA-1), or 64 (a SHA-256 repository)
pub fn is_commit_id(s: &str) -> bool {
    (s.len() == 40 || s.len() == 64) && s.bytes().all(|b| b.is_ascii_hexdigit())
}

impl SnapshotDist {
    /// Its dist name and version, as CPAN::DistnameInfo reads them: from its pathname, or
    /// for a dist from a url or git (no pathname), from its name
    pub fn info(&self) -> crate::dist::DistnameInfo {
        if self.pathname.is_empty() {
            crate::dist::DistnameInfo::new(&format!("{}.tar.gz", self.name))
        } else {
            crate::dist::DistnameInfo::new(&crate::dist::expand_pause_path(&self.pathname))
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Snapshot {
    pub version: String,
    pub dists: Vec<SnapshotDist>,
    /// package -> index into dists (the first dist that provides it), built by parse and add
    index: std::collections::HashMap<String, usize>,
}

impl Snapshot {
    pub fn new() -> Snapshot {
        Snapshot { version: "1.0".into(), dists: vec![], index: Default::default() }
    }

    pub fn load(path: &Path) -> Result<Snapshot> {
        parse(&std::fs::read_to_string(path)?)
    }

    /// The distribution that provides `module`.
    pub fn find_module(&self, module: &str) -> Option<&SnapshotDist> {
        self.index.get(module).map(|&i| &self.dists[i])
    }

    pub fn add(&mut self, dist: SnapshotDist) {
        let before = self.dists.len();
        self.dists.retain(|d| d.name != dist.name);
        if self.dists.len() != before {
            // a replaced dist shifts the indexes after it
            self.dists.push(dist);
            self.reindex();
            return;
        }
        // a new dist goes last: only its own packages need indexing (a full reindex per add
        // is quadratic over a snapshot); earlier dists keep the packages they provide
        let i = self.dists.len();
        for p in dist.provides.keys() {
            self.index.entry(p.clone()).or_insert(i);
        }
        self.dists.push(dist);
    }

    fn reindex(&mut self) {
        self.index.clear();
        for (i, d) in self.dists.iter().enumerate() {
            for p in d.provides.keys() {
                self.index.entry(p.clone()).or_insert(i);
            }
        }
    }

    pub fn emit(&self) -> String {
        let mut out = String::new();
        out.push_str(&format!("# carton snapshot format: version {}\n", self.version));
        out.push_str("DISTRIBUTIONS\n");
        let mut dists: Vec<&SnapshotDist> = self.dists.iter().collect();
        dists.sort_by(|a, b| a.name.cmp(&b.name));
        for d in dists {
            out.push_str(&format!("  {}\n", d.name));
            match &d.git {
                Some(g) => out.push_str(&format!("    pathname: {}\n", g.pathname())),
                None => out.push_str(&format!("    pathname: {}\n", d.pathname)),
            }
            out.push_str("    provides:\n");
            for (p, v) in &d.provides {
                out.push_str(&format!("      {} {}\n", p, v.as_deref().unwrap_or("undef")));
            }
            out.push_str("    requirements:\n");
            for (m, r) in &d.requirements {
                out.push_str(&format!("      {} {}\n", m, if r.is_empty() { "0" } else { r }));
            }
        }
        out
    }
}

/// Carton's `([v0-9\._,=\!<>\s]+|undef)`, which has no end anchor: the value is the longest
/// prefix in that class (`1.0-TRIAL` reads as 1.0), else `undef` (`undefined` reads as undef)
fn req_value(s: &str) -> Option<&str> {
    let n = s.find(|c: char| !(c.is_ascii_digit() || "v._,=!<>".contains(c) || c.is_whitespace())).unwrap_or(s.len());
    if n > 0 {
        Some(s[..n].trim())
    } else {
        s.starts_with("undef").then_some("undef")
    }
}

/// Parse a snapshot the way Carton::Snapshot::Parser does (a line-based state machine).
pub fn parse(data: &str) -> Result<Snapshot> {
    let mut snap = parse_dists(data)?;
    snap.reindex();
    Ok(snap)
}

fn parse_dists(data: &str) -> Result<Snapshot> {
    #[derive(PartialEq)]
    enum St {
        Init,
        Section,
        Dists,
        DistMeta,
        Props,
    }
    let mut snap = Snapshot::new();
    let mut st = St::Init;
    let mut cur: Option<SnapshotDist> = None;
    let mut prop = "";
    let lines: Vec<&str> = data.split('\n').map(|l| l.strip_suffix('\r').unwrap_or(l)).collect();
    // split /\r?\n/ drops every trailing empty line: a snapshot may end in blank lines
    let mut end = lines.len();
    while end > 0 && lines[end - 1].is_empty() {
        end -= 1;
    }
    let lines = &lines[..end];
    let indent = |l: &str| l.len() - l.trim_start().len();
    for line in lines.iter().copied().chain(std::iter::once("__EOF__")) {
        loop {
            match st {
                St::Init => {
                    let Some(v) = line.strip_prefix("# carton snapshot format: version ") else {
                        bail!("Could not parse snapshot file: {line}");
                    };
                    if !v.starts_with("1.0") {
                        bail!("Could not parse snapshot file: unsupported format version {v}");
                    }
                    snap.version = "1.0".into();
                    st = St::Section;
                }
                St::Section => {
                    if line == "DISTRIBUTIONS" {
                        st = St::Dists;
                    } else if line == "__EOF__" {
                        return Ok(snap);
                    } else {
                        bail!("Could not parse snapshot file: {line}");
                    }
                }
                St::Dists => {
                    if let Some(name) = line.strip_prefix("  ").filter(|n| !n.is_empty() && !n.contains(char::is_whitespace)) {
                        cur = Some(SnapshotDist { name: name.to_string(), ..Default::default() });
                        st = St::DistMeta;
                    } else if !line.starts_with(char::is_whitespace) && !line.is_empty() {
                        st = St::Section;
                        continue;
                    } else {
                        bail!("Could not parse snapshot file: {line}");
                    }
                }
                St::DistMeta => {
                    // Carton writes `pathname: ` with its trailing space when there's no
                    // pathname; an editor that strips trailing whitespace leaves `pathname:`
                    if let Some(p) = line.strip_prefix("    pathname: ").or_else(|| (line == "    pathname:").then_some("")) {
                        // it names the archive in the download cache and on the mirror;
                        // a dist from git or a URL has none
                        let d = cur.as_mut().unwrap();
                        if p.starts_with("git+") {
                            match GitSource::parse(p) {
                                Some(g) => d.git = Some(g),
                                None => bail!("Could not parse snapshot file: {}'s pathname: {p:?} isn't git+URL[?ref=REF]#COMMIT", d.name),
                            }
                            d.pathname = String::new();
                            break;
                        }
                        if let Some(e) = (!p.is_empty()).then(|| crate::dist::check_pause_path(p).err()).flatten() {
                            bail!("Could not parse snapshot file: {}'s pathname: {e}", d.name);
                        }
                        d.pathname = p.to_string();
                        d.git = None;
                    } else if indent(line) == 4 && line.trim() == "provides:" {
                        prop = "provides";
                        st = St::Props;
                    } else if indent(line) == 4 && line.trim() == "requirements:" {
                        prop = "requirements";
                        st = St::Props;
                    } else if indent(line) <= 2 && !line.trim().is_empty() {
                        if let Some(d) = cur.take() {
                            snap.dists.push(d);
                        }
                        st = St::Dists;
                        continue;
                    } else {
                        bail!("Could not parse snapshot file: {line}");
                    }
                }
                St::Props => {
                    let body = line.strip_prefix("      ");
                    let parsed = body.and_then(|b| {
                        let (m, v) = b.split_once(' ')?;
                        let ok = crate::module_name::is_loose(m);
                        ok.then_some((m, v))
                    });
                    if let Some((m, v)) = parsed.and_then(|(m, v)| req_value(v).map(|v| (m, v))) {
                        let v = if v.is_empty() { if prop == "provides" { "undef" } else { "0" } } else { v };
                        let d = cur.as_mut().unwrap();
                        if prop == "provides" {
                            d.provides.insert(m.to_string(), if v == "undef" { None } else { Some(v.to_string()) });
                        } else {
                            // Carton reads it through CMR: `>= 0, != 1` is `!= 1`, and a
                            // requirement nothing can meet (one line's, or two lines for
                            // one module together) dies
                            // (a module's first line starts from no requirement, not
                            // from `0`: `< 0.0` alone reads, as it does there)
                            let mut req = d.requirements.get(m).and_then(|r| crate::requirements::Requirement::parse(r).ok()).unwrap_or_default();
                            if let Err(e) = req.add_string(v) {
                                bail!("Could not parse snapshot file: {}'s requirement on {m} ({v}): {e}", d.name);
                            }
                            d.requirements.insert(m.to_string(), req.as_string());
                        }
                    } else if indent(line) <= 4 && !line.trim().is_empty() {
                        st = St::DistMeta;
                        continue;
                    } else {
                        bail!("Could not parse snapshot file: {line}");
                    }
                }
            }
            break;
        }
    }
    Ok(snap)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Two lines for one module merged to `< 0.0`, which was written and then refused when
    /// read back: a first line was merged into `>= 0`, which CPAN::Meta::Requirements
    /// doesn't start from
    #[test]
    fn written_requirement_reads_back() {
        let head = "# carton snapshot format: version 1.0\nDISTRIBUTIONS\n  A-1\n    pathname: A/AA/AAA/A-1.tar.gz\n    provides:\n    requirements:\n";
        let snap = parse(&format!("{head}      X <.006\n      X <.0\n")).unwrap();
        assert_eq!(snap.dists[0].requirements["X"], "< 0.0");
        let out = snap.emit();
        assert_eq!(parse(&out).unwrap().emit(), out);
        assert_eq!(parse(&format!("{head}      X < 0.0\n")).unwrap().dists[0].requirements["X"], "< 0.0");
        // as before: `0` and a range, in either order
        assert_eq!(parse(&format!("{head}      X 0\n      X < 2\n")).unwrap().dists[0].requirements["X"], "< 2");
        assert_eq!(parse(&format!("{head}      X < 2\n")).unwrap().dists[0].requirements["X"], "< 2");
        assert!(parse(&format!("{head}      X 0\n      X < 0.0\n")).is_err());
    }

    const SAMPLE: &str = "# carton snapshot format: version 1.0
DISTRIBUTIONS
  Hash-MultiValue-0.16
    pathname: A/AR/ARISTOTLE/Hash-MultiValue-0.16.tar.gz
    provides:
      Hash::MultiValue 0.16
    requirements:
      ExtUtils::MakeMaker 0
      perl 5.008001
  Try-Tiny-0.30
    pathname: E/ET/ETHER/Try-Tiny-0.30.tar.gz
    provides:
      Try::Tiny 0.30
      Try::Tiny::ScopeGuard undef
    requirements:
      Carp 0
      ExtUtils::MakeMaker 0
";

    /// A pathname that isn't a PAUSE path is an error naming the dist; none is fine
    #[test]
    fn bad_pathname_refused() {
        let e = parse(&SAMPLE.replace("E/ET/ETHER/Try-Tiny-0.30.tar.gz", "E/ET/ETHER/../../../../evil.tar.gz")).unwrap_err().to_string();
        assert!(e.contains("Try-Tiny-0.30's pathname") && e.contains("../../../../evil.tar.gz"), "{e}");
        assert!(parse(&SAMPLE.replace("E/ET/ETHER/Try-Tiny-0.30.tar.gz", "/etc/passwd")).is_err());
        assert_eq!(parse(&SAMPLE.replace("E/ET/ETHER/Try-Tiny-0.30.tar.gz", "")).unwrap().dists[1].pathname, "");
    }

    #[test]
    fn round_trip() {
        let s = parse(SAMPLE).unwrap();
        assert_eq!(s.dists.len(), 2);
        assert_eq!(s.find_module("Try::Tiny::ScopeGuard").unwrap().name, "Try-Tiny-0.30");
        assert_eq!(s.dists[1].provides["Try::Tiny::ScopeGuard"], None);
        assert_eq!(s.emit(), SAMPLE);
    }

    #[test]
    fn add_keeps_the_index() {
        let d = |name: &str, pkgs: &[&str]| SnapshotDist { name: name.into(), provides: pkgs.iter().map(|p| (p.to_string(), None)).collect(), ..Default::default() };
        let mut s = Snapshot::new();
        s.add(d("A-1", &["A", "Shared"]));
        s.add(d("B-1", &["B", "Shared"]));
        assert_eq!(s.find_module("Shared").unwrap().name, "A-1");
        assert_eq!(s.find_module("B").unwrap().name, "B-1");
        // replacing A moves it last: Shared is B's now, as a fresh index would say
        s.add(d("A-1", &["A", "Shared"]));
        assert_eq!(s.find_module("Shared").unwrap().name, "B-1");
        assert_eq!(s.find_module("A").unwrap().name, "A-1");
    }

    #[test]
    fn reads_as_carton_does() {
        // trailing blank lines (a hand edit, a merge): split /\r?\n/ drops them all
        assert_eq!(parse(&format!("{SAMPLE}\n\n")).unwrap().emit(), SAMPLE);
        // a value with junk after it: Carton's unanchored regex keeps the prefix
        let s = SAMPLE.replace("Hash::MultiValue 0.16", "Hash::MultiValue 0.16-TRIAL").replace("Carp 0", "Carp 1.2.3a").replace("Try::Tiny::ScopeGuard undef", "Try::Tiny::ScopeGuard undefined");
        let out = parse(&s).unwrap().emit();
        assert!(out.contains("      Hash::MultiValue 0.16\n"), "{out}");
        assert!(out.contains("      Carp v1.2.3\n"), "{out}"); // through CMR, as Carton
        assert!(out.contains("      Try::Tiny::ScopeGuard undef\n"), "{out}");
    }

    #[test]
    fn empty_pathname_both_forms() {
        let d = SnapshotDist { name: "Foo-1".into(), provides: [("Foo".to_string(), Some("1".to_string()))].into(), ..Default::default() };
        let mut s = Snapshot::new();
        s.add(d);
        let out = s.emit();
        // as Carton's emitter: `pathname: ` keeps its trailing space
        assert!(out.contains("\n    pathname: \n"), "{out:?}");
        assert_eq!(parse(&out).unwrap().emit(), out);
        let stripped = out.replace("    pathname: \n", "    pathname:\n");
        let p = parse(&stripped).unwrap();
        assert_eq!(p.dists[0].pathname, "");
        assert_eq!(p.emit(), out);
    }

    /// A git dist's commit is in its pathname line, which Carton reads as any text
    #[test]
    fn git_source_round_trip() {
        let rev = "3f2a9c1e0b5d4a6f7e8c9d0a1b2c3d4e5f6a7b8c";
        for (g, line) in [
            (GitSource { url: "https://github.com/me/Foo.git".into(), git_ref: Some("fix-x".into()), rev: rev.into() }, format!("git+https://github.com/me/Foo.git?ref=fix-x#{rev}")),
            (GitSource { url: "git@github.com:me/Foo.git".into(), git_ref: None, rev: rev.into() }, format!("git+git@github.com:me/Foo.git#{rev}")),
        ] {
            assert_eq!(g.pathname(), line);
            assert_eq!(GitSource::parse(&line), Some(g.clone()));
            let mut s = Snapshot::new();
            s.add(SnapshotDist { name: "Foo-1".into(), provides: [("Foo".to_string(), Some("1".to_string()))].into(), git: Some(g.clone()), ..Default::default() });
            let out = s.emit();
            assert!(out.contains(&format!("\n    pathname: {line}\n")), "{out}");
            let back = parse(&out).unwrap();
            assert_eq!(back.dists[0].pathname, "", "no PAUSE path");
            assert_eq!(back.dists[0].git.as_ref(), Some(&g));
            assert_eq!(back.emit(), out);
        }
        assert!(GitSource::parse("git+https://x/y.git#abc").is_none(), "an abbreviated commit");
        assert!(parse("# carton snapshot format: version 1.0\nDISTRIBUTIONS\n  Foo-1\n    pathname: git+https://x/y.git\n    provides:\n      Foo 1\n").is_err());
    }

    #[test]
    fn rejects_garbage() {
        assert!(parse("hello\n").is_err());
        assert!(parse("# carton snapshot format: version 1.0\nDISTRIBUTIONS\n  Foo-1\n    bogus\n").is_err());
    }
}
