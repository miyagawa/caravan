//! `caravan info` and `caravan lib info`: what they say about a module, as text and as JSON.
//!
//! The project's command (`project::info`) and the lib's (`lib_info`) each fill an [`Info`]
//! from what they read, and this prints it: one schema for both, with the fields that
//! apply to only one of them `null` in the other.

use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// Which command an [`Info`] is for: they word some lines differently
#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum Kind {
    #[default]
    Project,
    Lib,
}

/// The distribution that provides the module
#[derive(Default)]
pub(crate) struct Dist {
    /// Plack
    pub name: String,
    pub version: String,
    pub main_module: Option<String>,
    /// M/MI/MIYAGAWA/Plack-1.0057.tar.gz; None for one that's no PAUSE release
    pub pathname: Option<String>,
}

impl Dist {
    /// Plack-1.0057
    pub fn distvname(&self) -> String {
        if self.version.is_empty() { self.name.clone() } else { format!("{}-{}", self.name, self.version) }
    }
}

/// Where the release comes from
#[derive(Default)]
pub(crate) struct Source {
    /// index, dist, url, path, git or core
    pub kind: &'static str,
    /// the index's URL (credentials masked), for `index`
    pub index: Option<String>,
    /// how the index is named in the text: `CPAN`, or the index as caravan names it
    pub index_shown: Option<String>,
    pub public: Option<bool>,
    pub pathname: Option<String>,
    pub url: Option<String>,
    pub path: Option<String>,
    /// (url, ref, commit)
    pub git: Option<(String, Option<String>, Option<String>)>,
}

/// What the project pins, or the destination has, for a requirement
pub(crate) struct Have {
    pub version: Option<String>,
    /// Dist-1.0, when a dist provides it
    pub dist: Option<String>,
    pub core: bool,
}

pub(crate) struct Req {
    pub module: String,
    /// None: the snapshot's list, which keeps configure, build and runtime as one
    pub phase: Option<String>,
    pub relationship: String,
    pub requirement: String,
    pub have: Option<Have>,
    /// the optional feature that asks for it; None: the release itself
    pub feature: Option<String>,
}

/// Who requires the module in the project
pub(crate) struct By {
    /// None: the cpanfile
    pub dist: Option<(String, String)>,
    pub module: String,
    pub phase: Option<String>,
    pub relationship: String,
    pub requirement: String,
    /// a cpanfile feature's requirement: its name, and whether the project installs it
    pub feature: Option<(String, bool)>,
}

pub(crate) struct Provided {
    pub module: String,
    pub version: Option<String>,
    pub file: Option<String>,
}

pub(crate) struct Core {
    pub perl: String,
    pub version: Option<String>,
    /// the perl's copy is what's used
    pub used: bool,
    pub file: Option<String>,
}

/// What a perl's site library or a local::lib has of the module (`caravan lib info`)
pub(crate) struct Installed {
    /// site or local_lib
    pub place: &'static str,
    pub root: String,
    pub version: Option<String>,
    pub file: String,
    /// install.json or packlist
    pub record: Option<&'static str>,
    /// Dist-1.0, from the install record
    pub dist: Option<String>,
}

pub(crate) struct Latest {
    pub version: String,
    pub pathname: String,
    pub held_back_by: Option<String>,
}

/// `caravan info --outdated`: a newer release, and whether `caravan update` takes it
pub(crate) struct Outdated {
    pub version: String,
    pub update_takes_it: bool,
    pub held_back_by: Option<String>,
    /// `caravan list --outdated`'s words for it
    pub hint: String,
}

#[derive(Default)]
pub(crate) struct Info {
    pub kind: Kind,
    pub module: String,
    /// the module's own version; None: it has none
    pub version: Option<String>,
    pub dist: Option<Dist>,
    pub source: Source,
    /// the cpanfile's requirement on the module
    pub requirement: Option<String>,
    pub abstract_: Option<String>,
    pub license: Vec<String>,
    pub author: Vec<String>,
    pub homepage: Option<String>,
    pub repository: Option<String>,
    pub bugtracker: Option<String>,
    /// MYMETA.json, MYMETA.yml, cpanfile.snapshot; None: nothing to read them from
    pub metadata_from: Option<String>,
    pub dynamic_config: Option<bool>,
    /// the release's runtime requirement on perl
    pub perl: Option<String>,
    pub requires: Vec<Req>,
    /// the project's requirers; None outside a project
    pub required_by: Option<Vec<By>>,
    pub provides: Vec<Provided>,
    pub core: Option<Core>,
    pub build: Option<PathBuf>,
    pub local: Option<String>,
    pub sha256: Option<String>,
    pub installed: Option<Installed>,
    /// YYYY-MM-DD
    pub release_date: Option<String>,
    pub latest: Option<Latest>,
    pub outdated: Option<Outdated>,
    /// `--outdated --dev`: a newer developer release, and the line that says how to take it
    pub developer_release: Option<(String, String)>,

    // what only the text says
    /// `--outdated` was given: the answer is fresh, and a note needn't point to it
    pub checked: bool,
    /// with `--outdated`: why no index could say whether there's a newer release
    pub not_checked: Option<String>,
    /// the pinned version, which `latest` is newer than or not
    pub pinned_version: Option<String>,
    /// where the lib's "has" column looks: `perl 5.34.1`, or the local::lib
    pub have_where: String,
    /// `installed: no (in ...)`
    pub installed_where: String,
    /// why there's no metadata, when there's none
    pub no_metadata: Option<String>,
    pub notes: Vec<String>,
}

/// What a build says: its metadata, its requirements with what `have` says is in use for each,
/// and the files of the modules it `provides`
pub(crate) fn from_build(a: &crate::store::Artifact, provides: &BTreeMap<String, Option<String>>, info: &mut Info, have: &mut dyn FnMut(&str) -> Option<Have>) {
    describe(&a.path, info);
    let meta = a.meta();
    if let Some(meta) = meta {
        requirements(meta, info, have);
    }
    let manifest = a.manifest();
    let file = |pkg: &str| {
        let rel = crate::module_name::to_file(pkg);
        meta.and_then(|m| m.provides.get(pkg)).map(|(f, _)| f.clone()).filter(|f| !f.is_empty()).or_else(|| ["lib", "arch"].iter().any(|d| manifest.files(d).contains(&rel)).then(|| format!("lib/{rel}")))
    };
    info.provides = provides.iter().map(|(p, v)| Provided { module: p.clone(), version: v.clone().filter(|v| !v.is_empty()), file: file(p) }).collect();
    info.build = Some(a.path.clone());
}

/// The descriptive fields of a build's configured metadata: the first of
/// `store::META_FILES` in `dir`, read as JSON or YAML
fn describe(dir: &Path, info: &mut Info) {
    let Some(name) = crate::store::META_FILES.iter().find(|n| dir.join(n).is_file()) else { return };
    let path = dir.join(name);
    let Ok(text) = std::fs::read(&path).map(|b| String::from_utf8_lossy(&b).into_owned()) else { return };
    let v: Value = match if name.ends_with(".json") { serde_json::from_str(&text).ok() } else { crate::meta::yaml_to_json(&text).ok() } {
        Some(v) => v,
        None => return,
    };
    let s = |x: &Value| x.as_str().map(str::trim).filter(|s| !s.is_empty() && *s != "unknown").map(String::from);
    let list = |x: &Value| -> Vec<String> {
        match x {
            Value::Array(a) => a.iter().filter_map(s).collect(),
            other => s(other).into_iter().collect(),
        }
    };
    info.metadata_from = Path::new(name).file_name().map(|n| n.to_string_lossy().into_owned());
    info.abstract_ = s(&v["abstract"]);
    info.license = list(&v["license"]);
    info.author = list(&v["author"]);
    let r = &v["resources"];
    info.homepage = s(&r["homepage"]);
    // v2: {url, web, type}; v1: a string
    info.repository = s(&r["repository"]).or_else(|| s(&r["repository"]["url"])).or_else(|| s(&r["repository"]["web"]));
    info.bugtracker = s(&r["bugtracker"]).or_else(|| s(&r["bugtracker"]["web"])).or_else(|| s(&r["bugtracker"]["mailto"]));
    info.dynamic_config = match &v["dynamic_config"] {
        Value::Bool(b) => Some(*b),
        Value::Number(n) => Some(n.as_i64().unwrap_or(1) != 0),
        Value::String(x) => Some(x != "0" && !x.is_empty()),
        _ => None,
    };
}

/// A build's requirements, every phase and relationship, with what `have` says is in use for
/// each; the runtime requirement on perl goes to `info.perl`
fn requirements(meta: &crate::meta::Meta, info: &mut Info, have: &mut dyn FnMut(&str) -> Option<Have>) {
    for ((phase, rel), map) in &meta.prereqs.map {
        for (module, req) in map {
            if module == "perl" {
                if phase == "runtime" && rel == "requires" {
                    info.perl = Some(crate::resolve::show_req(req));
                }
                continue;
            }
            info.requires.push(Req { module: module.clone(), phase: Some(phase.clone()), relationship: rel.clone(), requirement: req.clone(), have: have(module), feature: None });
        }
    }
    // the optional features' own, which an install takes only when asked
    for f in &meta.features {
        for ((phase, rel), map) in &f.prereqs.map {
            for (module, req) in map.iter().filter(|(m, _)| *m != "perl") {
                info.requires.push(Req { module: module.clone(), phase: Some(phase.clone()), relationship: rel.clone(), requirement: req.clone(), have: have(module), feature: Some(f.name.clone()) });
            }
        }
    }
    info.requires.sort_by_key(|r| (r.feature.is_some(), phase_order(r.phase.as_deref()), rel_order(&r.relationship)));
}

fn phase_order(p: Option<&str>) -> usize {
    ["runtime", "configure", "build", "test", "develop"].iter().position(|x| Some(*x) == p).unwrap_or(5)
}

fn rel_order(r: &str) -> usize {
    ["requires", "recommends", "suggests", "conflicts"].iter().position(|x| *x == r).unwrap_or(4)
}

/// A requirement as the text shows it: nothing for any version
fn req_shown(r: &str) -> String {
    if matches!(r.trim(), "" | "0") { String::new() } else { format!(" {}", crate::resolve::show_req(r)) }
}

impl Info {
    fn lib(&self) -> bool {
        self.kind == Kind::Lib
    }

    /// What's in use for a requirement, as the text's second column has it
    fn have_shown(&self, h: Option<&Have>) -> String {
        match (h, self.lib()) {
            (None, true) => "missing".into(),
            (None, false) => "not pinned".into(),
            (Some(h), true) if h.core => format!("core {}", h.version.as_deref().unwrap_or("(no version)")),
            (Some(h), false) if h.core => "core".into(),
            (Some(h), _) => h.version.clone().unwrap_or_else(|| "(no version)".into()),
        }
    }

    pub(crate) fn text(&self, all: bool) -> String {
        let mut out = Text::default();
        // the module and its version, and its dist when it isn't the dist's main module
        let version = self.version.clone().unwrap_or_else(|| "(no version)".into());
        let within = self.dist.as_ref().filter(|d| d.main_module.as_deref() != Some(self.module.as_str())).map(|d| format!(" in {}", d.distvname())).unwrap_or_default();
        out.line(format!("{} {version}{within}", self.module));
        if let Some(a) = &self.abstract_ {
            out.line(a.clone());
        }
        if self.lib() {
            self.write_release(&mut out);
        } else if self.source.kind == "core" {
            self.write_core(&mut out);
        } else {
            self.write_pin(&mut out);
        }
        for (k, v) in [("license", self.license.join(", ")), ("author", self.author.join(", "))] {
            if !v.is_empty() {
                out.field(k, &v);
            }
        }
        for (k, v) in [("homepage", &self.homepage), ("repository", &self.repository), ("bugtracker", &self.bugtracker), ("perl", &self.perl)] {
            if let Some(v) = v {
                out.field(k, v);
            }
        }
        self.write_requires(all, &mut out);
        if let Some(by) = &self.required_by {
            write_required_by(by, &mut out);
        }
        self.write_provides(all, !within.is_empty(), &mut out);
        match (&self.build, &self.no_metadata) {
            (Some(b), _) => out.field("build", &crate::event::tilde(&b.display().to_string())),
            (None, Some(why)) => out.field("build", why),
            _ => {}
        }
        if let Some(l) = &self.local {
            out.field("local", l);
        }
        match (&self.sha256, self.lib(), self.source.kind) {
            (Some(h), _, _) => out.field("sha256", &h[..h.len().min(12)]),
            (None, false, "url" | "path" | "git") => out.field("sha256", "(not recorded)"),
            _ => {}
        }
        if !self.notes.is_empty() {
            out.line(format!("note: {}", self.notes.join("; ")));
        }
        out.0
    }

    /// Where the release comes from
    fn from(&self) -> String {
        let s = &self.source;
        match s.kind {
            "index" | "dist" => {
                let path = s.pathname.as_deref().map(short_path).unwrap_or_default();
                match (s.kind, &s.index_shown) {
                    ("dist", _) => format!("{path} (dist: in the cpanfile)"),
                    (_, Some(i)) => format!("{path} ({i})"),
                    _ => path,
                }
            }
            "url" => s.url.clone().unwrap_or_default(),
            "path" => s.path.clone().unwrap_or_default(),
            "git" => match &s.git {
                Some((url, r, commit)) => format!("git+{url}{}{}", r.as_deref().map(|r| format!("#{r}")).unwrap_or_default(), commit.as_deref().map(|c| format!(" at {}", &c[..c.len().min(12)])).unwrap_or_default()),
                None => String::new(),
            },
            _ => String::new(),
        }
    }

    fn cpanfile_asks(&self) -> String {
        self.requirement.as_deref().map(|r| format!("   cpanfile: {}", if matches!(r.trim(), "" | "0") { "any version".to_string() } else { crate::resolve::show_req(r) })).unwrap_or_default()
    }

    /// caravan lib info: the release, and what the destination has
    fn write_release(&self, out: &mut Text) {
        let mut l = self.from();
        if let Some(d) = &self.release_date {
            l.push_str(&format!(", released {d}"));
        }
        if let Some(latest) = self.latest.as_ref().filter(|l| Some(l.pathname.as_str()) != self.source.pathname.as_deref()) {
            l.push_str(&format!("; latest {}", latest.version));
            if let Some(h) = &latest.held_back_by {
                l.push_str(&format!(", held back by {h}"));
            }
        }
        out.field("release", &l);
        match &self.installed {
            Some(i) => {
                let record = match (&i.dist, i.record) {
                    (Some(d), Some(r)) => format!(" ({d}, {})", if r == "packlist" { ".packlist" } else { r }),
                    (None, Some(r)) => format!(" ({})", if r == "packlist" { ".packlist" } else { r }),
                    _ => String::new(),
                };
                out.field("installed", &format!("{} in {}{record}", i.version.as_deref().unwrap_or("(no version)"), crate::event::tilde(&i.file)));
            }
            None => out.field("installed", &format!("no (in {})", self.installed_where)),
        }
        if let Some(c) = &self.core {
            out.field("core", &format!("perl {} has {}", c.perl, c.version.as_deref().unwrap_or("it, with no version")));
        }
    }

    /// A module left to the perl
    fn write_core(&self, out: &mut Text) {
        let cpanfile = self.cpanfile_asks();
        let c = self.core.as_ref();
        out.line(format!("{}{cpanfile}", format_field("core", &format!("perl {}, not pinned", c.map(|c| c.perl.as_str()).unwrap_or_default()))));
        if let Some(f) = c.and_then(|c| c.file.as_deref()) {
            out.field("file", &crate::event::tilde(f));
        }
    }

    /// The project's pin, and what's newer
    fn write_pin(&self, out: &mut Text) {
        let (from, cpanfile) = (self.from(), self.cpanfile_asks());
        out.line(format!("{}{cpanfile}", format_field("pinned", &from)));
        match (&self.outdated, &self.latest, self.checked) {
            (Some(o), _, _) => out.field("newer", &format!("{}  {}", o.version, o.hint)),
            (None, _, true) if self.not_checked.is_some() => out.field("newer", &format!("not checked: {}", self.not_checked.as_deref().unwrap_or_default())),
            (None, _, true) => out.field("newer", &format!("none: {} is the latest release", self.pinned_version.as_deref().unwrap_or("the pin"))),
            (None, Some(l), false) if self.newer(&l.version) => out.field("latest", &format!("{} (in caravan's index copy; --outdated checks the index)", l.version)),
            _ => {}
        }
        if let Some((_, how)) = &self.developer_release {
            out.line(format!("{:<11} {how}", ""));
        }
        if let Some(c) = &self.core {
            let v = c.version.as_deref().unwrap_or("it, with no version");
            out.field("core", &if c.used { format!("perl {} has {v} (used instead of the pin)", c.perl) } else { format!("perl {} has {v}; the pin is used", c.perl) });
        }
    }

    /// The requirements: runtime's, each with what's in use; the rest as counts, or under
    /// their own headings with `all`
    fn write_requires(&self, all: bool, out: &mut Text) {
        let group = |phase: Option<&str>, rel: &str| -> Vec<&Req> { self.requires.iter().filter(|r| r.feature.is_none() && r.phase.as_deref() == phase && r.relationship == rel).collect() };
        let rows = |reqs: &[&Req], indent: usize, w: usize| -> Vec<String> { reqs.iter().map(|r| format!("{:indent$}{:<w$}  {}", "", format!("{}{}", r.module, req_shown(&r.requirement)), self.have_shown(r.have.as_ref()))).collect() };
        let width = |reqs: &[&Req]| reqs.iter().map(|r| r.module.len() + req_shown(&r.requirement).len()).max().unwrap_or(0);
        if self.metadata_from.as_deref() == Some("cpanfile.snapshot") {
            let reqs = group(None, "requires");
            if !reqs.is_empty() {
                out.line("requires (configure, build and runtime, as cpanfile.snapshot has them):".into());
                let w = width(&reqs);
                rows(&reqs, 2, w).into_iter().for_each(|l| out.line(l));
            }
        } else if self.metadata_from.is_some() {
            let runtime = group(Some("runtime"), "requires");
            let mut others: Vec<(String, Vec<&Req>)> = vec![];
            for r in &self.requires {
                let (Some(phase), rel) = (r.phase.as_deref(), r.relationship.as_str()) else { continue };
                if r.feature.is_none() && phase == "runtime" && rel == "requires" {
                    continue;
                }
                let label = match (&r.feature, rel) {
                    (None, "requires") => phase.to_string(),
                    (None, _) => format!("{phase} {rel}"),
                    (Some(f), "requires") if phase == "runtime" => format!("feature {f}"),
                    (Some(f), "requires") => format!("feature {f}, {phase}"),
                    (Some(f), _) => format!("feature {f}, {phase} {rel}"),
                };
                match others.iter_mut().find(|(l, _)| *l == label) {
                    Some((_, v)) => v.push(r),
                    None => others.push((label, vec![r])),
                }
            }
            if runtime.is_empty() && others.is_empty() {
                out.field("requires", "nothing");
            } else {
                // one column for what's in use, past the widest row at its own indent
                let nested: Vec<&Req> = if all { others.iter().flat_map(|(_, v)| v.iter().copied()).collect() } else { vec![] };
                let w = width(&runtime).max(if nested.is_empty() { 0 } else { width(&nested) + 2 });
                let head = if self.lib() && !runtime.is_empty() { format!("{:<w$}  {} has", "requires:", self.have_where, w = w + 2) } else { "requires:".to_string() };
                out.line(if runtime.is_empty() && !all { format_field("requires", "nothing at run time") } else { head });
                rows(&runtime, 2, w).into_iter().for_each(|l| out.line(l));
                if all {
                    for (label, reqs) in &others {
                        out.line(format!("  {label}{}:", if label.contains(' ') { "" } else { " requires" }));
                        rows(reqs, 4, w.saturating_sub(2)).into_iter().for_each(|l| out.line(l));
                    }
                } else if !others.is_empty() {
                    let counts: Vec<String> = others.iter().map(|(l, v)| format!("{l} {}", v.len())).collect();
                    out.line(format!("  also: {} (--all lists them)", counts.join(", ")));
                }
                if self.dynamic_config == Some(true) && self.metadata_from.as_deref().is_some_and(|m| !m.starts_with("MYMETA")) {
                    out.line("  (may change at configure: dynamic_config)".into());
                }
            }
        }
    }

    /// `named`: the text's first line names the dist, as the module isn't its main one
    fn write_provides(&self, all: bool, named: bool, out: &mut Text) {
        if !self.provides.is_empty() {
            let n = self.provides.len();
            let packages = if n == 1 { "1 package".to_string() } else { format!("{n} packages") };
            let file = self.provides.iter().find(|p| p.module == self.module).and_then(|p| p.file.as_deref()).filter(|_| named).map(|f| format!(", {} in {f}", self.module)).unwrap_or_default();
            if all {
                out.field("provides", &format!("{packages}{file}"));
                let w = self.provides.iter().map(|p| p.module.len() + 1 + p.version.as_deref().map_or(12, str::len)).max().unwrap_or(0);
                for p in &self.provides {
                    out.line(format!("  {:<w$}  {}", format!("{} {}", p.module, p.version.as_deref().unwrap_or("(no version)")), p.file.as_deref().unwrap_or("")));
                }
            } else if n > 1 || !file.is_empty() {
                out.field("provides", &format!("{packages}{file} (--all lists them)"));
            }
        }
    }

    /// `v` is newer than the pin
    fn newer(&self, v: &str) -> bool {
        let p = |s: &str| crate::version::Version::parse(s).unwrap_or_else(crate::version::Version::zero);
        self.pinned_version.as_deref().is_some_and(|pin| p(v) > p(pin))
    }

    pub(crate) fn json(&self) -> Value {
        let s = &self.source;
        let have = |h: &Option<Have>| h.as_ref().map(|h| json!({"version": h.version, "dist": h.dist, "core": h.core}));
        json!({
            "module": self.module,
            "version": self.version,
            "dist": self.dist.as_ref().map(|d| json!({"name": d.name, "version": d.version, "main_module": d.main_module, "pathname": d.pathname})),
            "source": {
                "type": s.kind,
                "index": s.index,
                "public": s.public,
                "pathname": s.pathname,
                "url": s.url,
                "path": s.path,
                "git": s.git.as_ref().map(|(url, r, commit)| json!({"url": url, "ref": r, "commit": commit})),
            },
            "requirement": self.requirement.as_deref().map(|r| if matches!(r.trim(), "" | "0") { "0".to_string() } else { crate::resolve::show_req(r) }),
            "abstract": self.abstract_,
            "license": self.license,
            "author": self.author,
            "resources": {"homepage": self.homepage, "repository": self.repository, "bugtracker": self.bugtracker},
            "metadata_from": self.metadata_from,
            "dynamic_config": self.dynamic_config,
            "perl": self.perl,
            "requires": self.requires.iter().map(|r| json!({"module": r.module, "phase": r.phase, "relationship": r.relationship, "requirement": if matches!(r.requirement.trim(), "" | "0") { "0".to_string() } else { crate::resolve::show_req(&r.requirement) }, "have": have(&r.have), "feature": r.feature})).collect::<Vec<_>>(),
            "required_by": self.required_by.as_ref().map(|by| by.iter().map(|b| json!({
                "by": if b.dist.is_some() { "dist" } else { "cpanfile" },
                "dist": b.dist.as_ref().map(|(d, v)| if v.is_empty() { d.clone() } else { format!("{d}-{v}") }),
                "version": b.dist.as_ref().map(|(_, v)| v),
                "module": b.module,
                "phase": b.phase,
                "relationship": b.relationship,
                "feature": b.feature.as_ref().map(|(f, _)| f),
                "feature_selected": b.feature.as_ref().map(|(_, on)| on),
                "requirement": if matches!(b.requirement.trim(), "" | "0") { "0".to_string() } else { crate::resolve::show_req(&b.requirement) },
            })).collect::<Vec<_>>()),
            "provides": self.provides.iter().map(|p| json!({"module": p.module, "version": p.version, "file": p.file})).collect::<Vec<_>>(),
            "core": self.core.as_ref().map(|c| json!({"perl": c.perl, "version": c.version, "used": c.used})),
            "build": self.build.as_ref().map(|b| b.display().to_string()),
            "local": self.local,
            "sha256": self.sha256,
            "installed": self.installed.as_ref().map(|i| json!({"where": i.place, "root": i.root, "version": i.version, "file": i.file, "record": i.record})),
            "release_date": self.release_date,
            "latest": self.latest.as_ref().map(|l| json!({"version": l.version, "pathname": l.pathname, "held_back_by": l.held_back_by})),
            "outdated": self.outdated.as_ref().map(|o| json!({"version": o.version, "update_takes_it": o.update_takes_it, "held_back_by": o.held_back_by})),
            "developer_release": self.developer_release.as_ref().map(|(v, _)| json!({"version": v})),
        })
    }

    /// Print it: `--json`, or the text (`all`: every phase and every package)
    pub(crate) fn print(&self, json: bool, all: bool) {
        if json {
            println!("{}", serde_json::to_string_pretty(&self.json()).unwrap_or_default());
        } else {
            print!("{}", self.text(all));
        }
    }
}

/// M/MI/MIYAGAWA/Plack-1.0057.tar.gz as MIYAGAWA/Plack-1.0057.tar.gz
pub(crate) fn short_path(p: &str) -> String {
    let parts: Vec<&str> = p.split('/').collect();
    match parts.as_slice() {
        [a, ab, id, rest @ ..] if a.len() == 1 && ab.len() == 2 && id.starts_with(ab) && ab.starts_with(a) && !rest.is_empty() => format!("{id}/{}", rest.join("/")),
        _ => p.to_string(),
    }
}

/// A `caravan info` or `caravan lib info` argument that's more than a module name: the usage
/// error (exit 2) that says what each command takes
pub(crate) fn usage_error(path: &[&str], msg: &str) -> crate::errors::UsageError {
    crate::errors::UsageError(format!("error: {msg}\n\n{}\n\nFor more information, try '--help'.\n", crate::help::usage(path)))
}

fn write_required_by(by: &[By], out: &mut Text) {
    if by.is_empty() {
        out.field("required by", "nothing in this project");
    } else {
        out.line("required by:".into());
        // one line a requirer, with each of its requirements
        let mut who: Vec<(String, Vec<String>)> = vec![];
        for b in by {
            let name = match &b.dist {
                None => "cpanfile".to_string(),
                Some((d, v)) if v.is_empty() => d.clone(),
                Some((d, v)) => format!("{d} {v}"),
            };
            let mark = match (b.phase.as_deref(), b.relationship.as_str()) {
                (None | Some("runtime"), "requires") => String::new(),
                (Some(p), "requires") => format!(" [{p}]"),
                (Some(p), rel) => format!(" [{p} {rel}]"),
                (None, rel) => format!(" [{rel}]"),
            };
            let feature = match &b.feature {
                Some((f, true)) => format!(" (feature {f})"),
                Some((f, false)) => format!(" (feature {f}, not selected)"),
                None => String::new(),
            };
            let what = format!("{}{}{mark}{feature}", b.module, req_shown(&b.requirement));
            match who.iter_mut().find(|(n, _)| *n == name) {
                Some((_, v)) => v.push(what),
                None => who.push((name, vec![what])),
            }
        }
        let w = who.iter().map(|(n, _)| n.len()).max().unwrap_or(0);
        for (n, v) in who {
            out.line(format!("  {n:<w$}   {}", v.join(", ")));
        }
    }
}

fn format_field(name: &str, value: &str) -> String {
    format!("{:<11} {value}", format!("{name}:"))
}

#[derive(Default)]
struct Text(String);

impl Text {
    fn line(&mut self, s: String) {
        self.0.push_str(s.trim_end());
        self.0.push('\n');
    }

    fn field(&mut self, name: &str, value: &str) {
        self.line(format_field(name, value));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates() {
        assert_eq!(crate::clock::ymd(0), "1970-01-01");
        assert_eq!(crate::clock::ymd(crate::cooldown::parse_date("2023-01-05T12:00:00").unwrap()), "2023-01-05");
        assert_eq!(crate::clock::ymd(crate::cooldown::parse_date("2024-02-29T23:59:59").unwrap()), "2024-02-29");
        assert_eq!(crate::clock::ymd(crate::cooldown::parse_date("1999-12-31T00:00:00").unwrap()), "1999-12-31");
    }

    #[test]
    fn pause_paths() {
        assert_eq!(short_path("M/MI/MIYAGAWA/Plack-1.0057.tar.gz"), "MIYAGAWA/Plack-1.0057.tar.gz");
        assert_eq!(short_path("MIYAGAWA/Plack-1.0057.tar.gz"), "MIYAGAWA/Plack-1.0057.tar.gz");
        assert_eq!(short_path("M/MI/MIYAGAWA/sub/Plack-1.0057.tar.gz"), "MIYAGAWA/sub/Plack-1.0057.tar.gz");
    }

    fn sample() -> Info {
        let mut i = Info { module: "Plack::Request".into(), pinned_version: Some("1.0057".into()), ..Default::default() };
        i.dist = Some(Dist { name: "Plack".into(), version: "1.0057".into(), main_module: Some("Plack".into()), pathname: Some("M/MI/MIYAGAWA/Plack-1.0057.tar.gz".into()) });
        i.source = Source { kind: "index", index: Some("https://www.cpan.org".into()), index_shown: Some("CPAN".into()), public: Some(true), pathname: Some("M/MI/MIYAGAWA/Plack-1.0057.tar.gz".into()), ..Default::default() };
        i.requirement = Some("1.0048".into());
        i.metadata_from = Some("MYMETA.json".into());
        i.requires = vec![
            Req { module: "URI".into(), phase: Some("runtime".into()), relationship: "requires".into(), requirement: "1.59".into(), have: Some(Have { version: Some("5.40".into()), dist: Some("URI-5.40".into()), core: false }), feature: None },
            Req { module: "parent".into(), phase: Some("runtime".into()), relationship: "requires".into(), requirement: "0".into(), have: Some(Have { version: Some("0.244".into()), dist: None, core: true }), feature: None },
            Req { module: "Nope".into(), phase: Some("runtime".into()), relationship: "requires".into(), requirement: "0".into(), have: None, feature: None },
            Req { module: "Test::More".into(), phase: Some("test".into()), relationship: "requires".into(), requirement: "0.88".into(), have: None, feature: None },
            Req { module: "DBD::Pg".into(), phase: Some("runtime".into()), relationship: "requires".into(), requirement: "3".into(), have: None, feature: Some("pg".into()) },
        ];
        i.required_by = Some(vec![
            By { dist: None, module: "Plack".into(), phase: Some("runtime".into()), relationship: "requires".into(), requirement: "1.0048".into(), feature: None },
            By { dist: None, module: "Plack::Request".into(), phase: Some("test".into()), relationship: "requires".into(), requirement: "0".into(), feature: None },
            By { dist: None, module: "Plack".into(), phase: Some("runtime".into()), relationship: "requires".into(), requirement: "1.1".into(), feature: Some(("web".into(), false)) },
            By { dist: Some(("Starman".into(), "0.4019".into())), module: "Plack".into(), phase: Some("runtime".into()), relationship: "requires".into(), requirement: "0.9971".into(), feature: None },
        ]);
        i.provides = vec![Provided { module: "Plack".into(), version: Some("1.0057".into()), file: Some("lib/Plack.pm".into()) }, Provided { module: "Plack::Request".into(), version: None, file: Some("lib/Plack/Request.pm".into()) }];
        i.latest = Some(Latest { version: "1.0058".into(), pathname: "M/MI/MIYAGAWA/Plack-1.0058.tar.gz".into(), held_back_by: None });
        i
    }

    #[test]
    fn project_text() {
        let t = sample().text(false);
        assert!(t.starts_with("Plack::Request (no version) in Plack-1.0057\npinned:     MIYAGAWA/Plack-1.0057.tar.gz (CPAN)   cpanfile: >= 1.0048\nlatest:     1.0058 (in caravan's index copy; --outdated checks the index)\n"), "{t}");
        assert!(t.contains("requires:\n  URI >= 1.59  5.40\n  parent       core\n  Nope         not pinned\n  also: test 1, feature pg 1 (--all lists them)\n"), "{t}");
        assert!(t.contains("required by:\n  cpanfile         Plack >= 1.0048, Plack::Request [test], Plack >= 1.1 (feature web, not selected)\n  Starman 0.4019   Plack >= 0.9971\n"), "{t}");
        assert!(t.contains("provides:   2 packages, Plack::Request in lib/Plack/Request.pm (--all lists them)\n"), "{t}");
        let t = sample().text(true);
        assert!(t.contains("  test requires:\n    Test::More >= 0.88  not pinned\n  feature pg:\n    DBD::Pg >= 3        not pinned\n"), "{t}");
        assert!(t.contains("provides:   2 packages, Plack::Request in lib/Plack/Request.pm\n  Plack 1.0057                 lib/Plack.pm\n  Plack::Request (no version)  lib/Plack/Request.pm\n"), "{t}");
    }

    #[test]
    fn lib_text_and_json() {
        let mut i = sample();
        i.kind = Kind::Lib;
        i.required_by = None;
        i.requirement = None;
        i.have_where = "perl 5.34.1".into();
        i.installed_where = "perl 5.34.1's site library".into();
        i.release_date = Some("2023-01-05".into());
        i.latest.as_mut().unwrap().held_back_by = Some("the cooldown (2 days old; cooldown 7d)".into());
        let t = i.text(false);
        assert!(t.contains("release:    MIYAGAWA/Plack-1.0057.tar.gz (CPAN), released 2023-01-05; latest 1.0058, held back by the cooldown (2 days old; cooldown 7d)\ninstalled:  no (in perl 5.34.1's site library)\n"), "{t}");
        assert!(t.contains("requires:      perl 5.34.1 has\n  URI >= 1.59  5.40\n  parent       core 0.244\n  Nope         missing\n"), "{t}");
        let j = i.json();
        assert_eq!(j["source"]["type"], "index");
        assert_eq!(j["requires"][0]["have"]["version"], "5.40");
        assert_eq!(j["requires"][2]["have"], Value::Null);
        assert_eq!(j["required_by"], Value::Null);
        assert_eq!(j["latest"]["held_back_by"], "the cooldown (2 days old; cooldown 7d)");
        assert_eq!(j["outdated"], Value::Null);
    }
}
