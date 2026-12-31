//! Package indexes: where the main CLI looks modules up and downloads them from.
//!
//! Where they come from, closest first:
//!
//! - the command line: `-i URL` / `--index URL` (repeatable), `--default-index URL`
//! - the environment: `CARAVAN_INDEX` (a comma-separated list), `CARAVAN_DEFAULT_INDEX`
//! - the project: every top-level cpanfile `mirror 'URL'` line, then caravan.toml's
//!   `[[index]]` entries (`name`, `url`, `default = true`, `explicit = true`)
//!
//! The compatibility front ends don't read these: their own flags are mapped onto the mirrors
//! and the source policy (`crate::sources`).

use std::collections::BTreeMap;
use std::sync::Mutex;

#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct IndexId(pub String);

impl std::fmt::Display for IndexId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Index {
    pub id: IndexId,
    /// without a trailing `/`; a directory is a `file://` URL
    pub url: String,
    pub explicit: bool,
    pub from: String,
    pub named: bool,
}

impl Index {
    pub fn new(url: &str, from: &str) -> Index {
        let url = normalize(url);
        Index { id: IndexId(name_for(&url)), url, explicit: false, from: from.to_string(), named: false }
    }

    pub fn shown(&self) -> String {
        let url = crate::log::redact_uri(&self.url);
        if self.named { format!("{} ({url})", self.id) } else { url }
    }
}

pub const CPAN: &str = "https://www.cpan.org";

/// In order: a release www.cpan.org purged is still on cpan.metacpan.org, and on BackPAN
pub const CPAN_ARCHIVES: &[&str] = &["https://www.cpan.org", "https://cpan.metacpan.org", "https://backpan.perl.org"];

#[derive(Clone, Debug, Default, PartialEq)]
pub struct IndexSet {
    pub list: Vec<Index>,
    pub default: Option<Index>,
    pub pins: BTreeMap<String, Index>,
}

impl IndexSet {
    pub fn replaces_cpan(&self) -> bool {
        self.default.as_ref().is_some_and(|d| !public_cpan(&d.url))
    }

    pub fn default_url(&self) -> &str {
        self.default.as_ref().map_or(CPAN, |d| d.url.as_str())
    }

    pub fn urls(&self) -> Vec<String> {
        self.searched().map(|i| i.url.clone()).chain([self.default_url().to_string()]).collect()
    }

    /// Not the explicit ones. A public CPAN mirror in the list keeps its place, so with
    /// `-i https://www.cpan.org -i https://pan.corp` CPAN owns what both list.
    pub fn searched(&self) -> impl Iterator<Item = &Index> {
        self.list.iter().filter(|i| !i.explicit)
    }

    /// `--frozen` then wants every archive's hash, as an archive could come from either. A pin or
    /// listed index at the default's URL is the default.
    pub fn has_others(&self) -> bool {
        let default = self.default_url();
        self.searched().chain(self.pins.values()).any(|i| i.url != default)
    }

    pub fn listed(&self, url: &str) -> bool {
        let url = url.trim_end_matches('/');
        self.list.iter().any(|i| i.url == url)
    }

    pub fn is_custom(&self) -> bool {
        !self.list.is_empty() || self.default.is_some() || !self.pins.is_empty()
    }

    pub fn pin(&self, module: &str) -> Option<&Index> {
        self.pins.get(module)
    }

    pub fn find(&self, url: &str) -> Option<&Index> {
        let url = url.trim_end_matches('/');
        self.list.iter().chain(&self.default).chain(self.pins.values()).find(|i| i.url == url)
    }

    pub fn has_private(&self) -> bool {
        self.replaces_cpan() || self.searched().chain(self.pins.values()).any(|i| !public_cpan(&i.url))
    }

    pub fn shown(&self, url: &str) -> String {
        match self.find(url) {
            Some(i) => i.shown(),
            None if !self.replaces_cpan() && public_cpan(url) => "CPAN".to_string(),
            None => crate::log::redact_uri(url.trim_end_matches('/')),
        }
    }

    /// In order. `from` is None when the index isn't known (a snapshot's pin, `--frozen`).
    pub fn archive_urls(&self, from: Option<&str>) -> Vec<String> {
        let default_chain = || self.default_archive_urls();
        let mut out: Vec<String> = match from.map(|f| f.trim_end_matches('/')) {
            // public CPAN as the default: its archive chain
            Some(u) if u == self.default_url() && !self.replaces_cpan() && !self.listed(u) => default_chain(),
            Some(u) => return vec![u.to_string()],
            None => self.searched().map(|i| i.url.clone()).chain(default_chain()).collect(),
        };
        let mut seen = std::collections::HashSet::new();
        out.retain(|u| seen.insert(u.clone()));
        out
    }

    /// What a lookup service's answer for the default downloads from, even when an index in the
    /// list has the default's URL
    pub fn default_archive_urls(&self) -> Vec<String> {
        let chain = CPAN_ARCHIVES.iter().map(|s| s.to_string());
        let mut out: Vec<String> = match &self.default {
            Some(d) if public_cpan(&d.url) => std::iter::once(d.url.clone()).chain(chain).collect(),
            Some(d) => vec![d.url.clone()],
            None => chain.collect(),
        };
        let mut seen = std::collections::HashSet::new();
        out.retain(|u| seen.insert(u.trim_end_matches('/').to_string()));
        out
    }

    pub fn download_mirrors(&self) -> Vec<String> {
        self.archive_urls(None)
    }

    pub fn trace(&self) {
        for i in &self.list {
            crate::trace::mark(|| format!("index {} = {}{} ({})", i.id, crate::log::redact_uri(&i.url), if i.explicit { ", explicit" } else { "" }, i.from));
        }
        match &self.default {
            Some(d) => crate::trace::mark(|| format!("default index {} = {} ({})", d.id, crate::log::redact_uri(&d.url), d.from)),
            None => crate::trace::mark(|| "default index: public CPAN".to_string()),
        }
        for (m, i) in &self.pins {
            crate::trace::mark(|| format!("{m} pinned to the index {}", i.shown()));
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct Layer {
    pub list: Vec<Index>,
    pub default: Option<Index>,
}

static CLI: Mutex<Option<(Vec<String>, Option<String>)>> = Mutex::new(None);

pub fn set_cli(list: Vec<String>, default: Option<String>) {
    *CLI.lock().unwrap() = Some((list, default));
}

pub fn cli_list() -> Vec<String> {
    CLI.lock().unwrap().as_ref().map(|(l, _)| l.clone()).unwrap_or_default()
}

/// As absolute options again, for a caravan process this one starts (`caravan tool upgrade --all`)
pub fn cli_args() -> Vec<String> {
    let cli = CLI.lock().unwrap().clone().unwrap_or_default();
    cli.0.iter().map(|u| format!("--index={}", url_or_dir(u))).chain(cli.1.map(|u| format!("--default-index={}", url_or_dir(&u)))).collect()
}

fn url_or_dir(s: &str) -> String {
    let base = INVOKED.get().cloned().or_else(|| std::env::current_dir().ok()).unwrap_or_default();
    match crate::http::file_url_path(s) {
        Some(Ok(p)) if p.is_relative() => crate::http::file_url(&base.join(p)),
        _ if s.contains("://") || s.starts_with("file:") => s.to_string(),
        _ => crate::http::file_url(&base.join(crate::options::expand_tilde(s))),
    }
}

/// A relative index directory is taken against this, not the project root or a build directory
/// caravan changes to later
static INVOKED: std::sync::OnceLock<std::path::PathBuf> = std::sync::OnceLock::new();

pub fn remember_cwd() {
    if let Ok(d) = std::env::current_dir() {
        let _ = INVOKED.set(d);
    }
}

fn cli_layer() -> Layer {
    let cli = CLI.lock().unwrap().clone().unwrap_or_default();
    Layer { list: cli.0.iter().map(|u| Index::new(&url_or_dir(u), "--index")).collect(), default: cli.1.map(|u| Index::new(&url_or_dir(&u), "--default-index")) }
}

/// Set but empty is unset
fn env_layer() -> Layer {
    let list = std::env::var("CARAVAN_INDEX").ok().map(|v| v.split(',').map(str::trim).filter(|s| !s.is_empty()).map(|u| Index::new(&url_or_dir(u), "CARAVAN_INDEX")).collect()).unwrap_or_default();
    let default = std::env::var("CARAVAN_DEFAULT_INDEX").ok().map(|v| v.trim().to_string()).filter(|v| !v.is_empty()).map(|u| Index::new(&url_or_dir(&u), "CARAVAN_DEFAULT_INDEX"));
    Layer { list, default }
}

fn project_layer(cpanfile: Option<&crate::cpanfile::CpanFile>, toml: Option<&crate::caravan_toml::Config>) -> Result<(Layer, BTreeMap<String, Index>), String> {
    let mut layer = Layer::default();
    let mut pins: BTreeMap<String, Index> = BTreeMap::new();
    if let Some(cf) = cpanfile {
        layer.list.extend(cf.mirrors.iter().map(|m| Index::new(m, "cpanfile")));
    }
    if let Some(c) = toml {
        for e in &c.indexes {
            let i = Index { id: IndexId(e.name.clone()), url: normalize(&e.url), explicit: e.explicit, from: c.at(e.line), named: true };
            if e.default {
                layer.default = Some(i);
            } else {
                layer.list.push(i);
            }
        }
        for s in &c.sources {
            let Some(e) = c.indexes.iter().find(|e| e.name == s.index) else { continue };
            pins.insert(s.module.clone(), Index { id: IndexId(e.name.clone()), url: normalize(&e.url), explicit: e.explicit, from: c.at(s.line), named: true });
        }
    }
    if let Some(cf) = cpanfile {
        for (m, o) in &cf.options {
            // which one the archive comes from isn't for caravan to choose
            if let (Some(_), Some(mirror), Some(other)) = (&o.dist, &o.mirror, pins.get(m))
                && normalize(mirror) != other.url
            {
                return Err(format!("{m} is pinned to two indexes: the cpanfile's dist's mirror => {} and {} ({})", crate::log::redact_uri(mirror), other.shown(), other.from));
            }
            // with a dist, url or git, `mirror` is where that archive is, not an index
            let Some(url) = o.mirror.as_deref().filter(|_| o.dist.is_none() && o.url.is_none() && o.git.is_none()) else { continue };
            let i = Index::new(url, "cpanfile");
            if let Some(other) = pins.get(m).filter(|p| p.url != i.url) {
                return Err(format!("{m} is pinned to two indexes: the cpanfile's mirror => {} and {} ({})", crate::log::redact_uri(&i.url), other.shown(), other.from));
            }
            pins.insert(m.clone(), i);
        }
    }
    Ok((layer, pins))
}

/// An index listed twice is kept where it comes first; the closest layer's default wins.
pub fn merge(layers: Vec<Layer>, pins: BTreeMap<String, Index>) -> IndexSet {
    let default = layers.iter().find_map(|l| l.default.clone());
    let mut list: Vec<Index> = vec![];
    for i in layers.into_iter().flat_map(|l| l.list) {
        if list.iter().any(|x| x.url == i.url) || default.as_ref().is_some_and(|d| d.url == i.url) {
            continue;
        }
        list.push(i);
    }
    let mut taken: Vec<String> = default.iter().map(|d| d.id.0.clone()).collect();
    for i in list.iter_mut() {
        i.id = IndexId(unique_name(&i.id.0, &taken));
        taken.push(i.id.0.clone());
    }
    IndexSet { list, default, pins }
}

pub fn for_run(cpanfile: Option<&crate::cpanfile::CpanFile>, toml: Option<&crate::caravan_toml::Config>) -> Result<IndexSet, String> {
    let (project, pins) = project_layer(cpanfile, toml)?;
    Ok(merge(vec![cli_layer(), env_layer(), project], pins))
}

/// What `caravan lib`, which doesn't read caravan.toml, leaves out
pub fn project_sets(toml: Option<&crate::caravan_toml::Config>) -> bool {
    project_layer(None, toml).map_or(true, |(l, pins)| !l.list.is_empty() || l.default.is_some() || !pins.is_empty())
}

pub fn outside_project() -> IndexSet {
    merge(vec![cli_layer(), env_layer()], BTreeMap::new())
}

pub fn removed_settings() -> Result<(), String> {
    // CARAVAN_MIRROR_ONLY=0 (or empty) asked for nothing: as if unset
    let set = |v: &str| std::env::var_os(v).is_some_and(|x| !x.is_empty() && !(v == "CARAVAN_MIRROR_ONLY" && x == "0"));
    if set("CARAVAN_MIRROR_ONLY") {
        return Err(format!(
            "CARAVAN_MIRROR_ONLY={} is gone: set the mirror as the default index, CARAVAN_DEFAULT_INDEX=URL (or caravan.toml's [[index]] with default = true), which replaces public CPAN",
            std::env::var("CARAVAN_MIRROR_ONLY").unwrap_or_default()
        ));
    }
    if set("CARAVAN_MIRROR") {
        return Err("CARAVAN_MIRROR is gone: CARAVAN_DEFAULT_INDEX=URL replaces public CPAN with that index, and CARAVAN_INDEX=URL asks it before CPAN".to_string());
    }
    Ok(())
}

/// `caravan add -i URL`: caravan.toml's text with an `[[index]]` for each new URL, before the
/// file's first, as the command line's indexes were asked before caravan.toml's. None: all are
/// there already. A URL with a login is refused: caravan.toml is shared.
pub fn toml_with_indexes(old: &str, urls: &[String], config: &crate::caravan_toml::Config, cpanfile_mirrors: &[String]) -> Result<Option<String>, String> {
    let mut taken: Vec<String> = config.indexes.iter().map(|e| e.name.clone()).collect();
    let have = |u: &str| config.indexes.iter().any(|e| normalize(&e.url) == u) || cpanfile_mirrors.iter().any(|m| normalize(m) == u);
    let mut added = String::new();
    let mut new_urls: Vec<String> = vec![];
    for u in urls {
        let url = normalize(&url_or_dir(u));
        if have(&url) || new_urls.contains(&url) {
            continue;
        }
        if let Some(why) = bad_toml_url(&url) {
            return Err(format!("{} can't be saved to caravan.toml: it {why}", crate::log::redact_uri(&url)));
        }
        let name = unique_name(&name_for(&url), &taken);
        taken.push(name.clone());
        let shown = if url.contains("://") && crate::http::file_url_path(&url).is_none() { format!("{url}/") } else { url.clone() };
        added.push_str(&format!("[[index]]\nname = {}\nurl = {}\n\n", toml_string(&name), toml_string(&shown)));
        new_urls.push(url);
    }
    if added.is_empty() {
        return Ok(None);
    }
    // the parse gives the first [[index]]'s first key; the header, however it's spelled
    // (`[["\u0069ndex"]]`), is the nearest table header above it
    let lines: Vec<&str> = old.split_inclusive('\n').collect();
    let first = config.indexes.iter().map(|e| e.line).min().and_then(|key_line| {
        let h = (1..key_line.min(lines.len() + 1)).rev().find(|&l| lines[l - 1].trim_start().starts_with('['))?;
        Some(lines[..h - 1].iter().map(|l| l.len()).sum::<usize>())
    });
    let text = match first {
        Some(i) => format!("{}{added}{}", &old[..i], &old[i..]),
        None if old.is_empty() => added.trim_end().to_string() + "\n",
        None => format!("{}{}{}", old, if old.ends_with("\n\n") { "" } else if old.ends_with('\n') { "\n" } else { "\n\n" }, added.trim_end()) + "\n",
    };
    Ok(Some(text))
}

pub(crate) fn toml_string(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            c if c.is_control() => out.push_str(&format!("\\u{:04X}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// A base URL without the trailing `/`; a path from `/` is a `file://` URL
pub fn normalize(url: &str) -> String {
    crate::options::mirror_url(url)
}

/// A name for the index at `url`: its host (and port), or a directory's last component
pub fn name_for(url: &str) -> String {
    if let Some(Ok(p)) = crate::http::file_url_path(url) {
        return p.file_name().map(|n| n.to_string_lossy().into_owned()).filter(|n| !n.is_empty()).unwrap_or_else(|| "local".to_string());
    }
    let rest = url.split_once("://").map_or(url, |(_, r)| r);
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    let host = authority.rsplit_once('@').map_or(authority, |(_, h)| h).to_ascii_lowercase();
    let name: String = host.chars().map(|c| if c.is_ascii_alphanumeric() || c == '.' || c == '-' { c } else { '-' }).collect();
    if name.is_empty() { "index".to_string() } else { name }
}

pub fn unique_name(base: &str, taken: &[String]) -> String {
    if !taken.iter().any(|t| t == base) {
        return base.to_string();
    }
    (2..).map(|n| format!("{base}-{n}")).find(|n| !taken.iter().any(|t| t == n)).unwrap_or_default()
}

pub fn bad_toml_url(url: &str) -> Option<&'static str> {
    if url.contains('?') {
        return Some("has a query (?...): an index is found by its path");
    }
    if url.contains('#') {
        return Some("has a fragment (#...): an index is found by its path");
    }
    let authority = url.split_once("://").map(|(_, r)| r.split('/').next().unwrap_or_default());
    if authority.is_some_and(|a| a.contains('@')) {
        return Some("has a login in it: caravan.toml is shared, so put the login in ~/.netrc (machine HOST login USER password ...)");
    }
    None
}

/// Its releases are on MetaCPAN and cpanmetadb. Only a fixed list of hosts: any other mirror
/// may be a DarkPAN. With CARAVAN_TEST_WEB, its `cpan.metacpan.org` directory stands in.
pub fn public_cpan(url: &str) -> bool {
    let url = match std::env::var_os("CARAVAN_TEST_WEB").filter(|d| !d.is_empty()) {
        Some(dir) => match url.strip_prefix(&crate::http::file_url(std::path::Path::new(&dir))) {
            Some(rest) => format!("https:/{rest}"),
            None => url.to_string(),
        },
        None => url.to_string(),
    };
    let Some(rest) = url.split_once("://").map(|(_, r)| r) else { return false };
    let authority = rest.split('/').next().unwrap_or("");
    let host = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
    let host = host.split(':').next().unwrap_or(host).to_ascii_lowercase();
    public_cpan_host(&host)
}

/// `host` is lowercase, with no port
pub fn public_cpan_host(host: &str) -> bool {
    const PUBLIC: &[&str] = &["www.cpan.org", "cpan.org", "cpan.metacpan.org", "backpan.perl.org", "cpan.cpantesters.org", "www.cpan.org.", "cpan.perl.org"];
    PUBLIC.contains(&host) || host.ends_with(".metacpan.org")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn idx(url: &str, from: &str) -> Index {
        Index::new(url, from)
    }

    #[test]
    fn layers_merge_in_order() {
        let cli = Layer { list: vec![idx("https://a.example/", "--index")], default: None };
        let env = Layer { list: vec![idx("https://b.example", "CARAVAN_INDEX"), idx("https://a.example", "CARAVAN_INDEX")], default: Some(idx("https://proxy.example", "CARAVAN_DEFAULT_INDEX")) };
        let project = Layer { list: vec![idx("https://c.example", "cpanfile"), idx("https://proxy.example", "cpanfile")], default: Some(idx("https://other.example", "caravan.toml:3")) };
        let s = merge(vec![cli, env, project], BTreeMap::new());
        assert_eq!(s.list.iter().map(|i| (i.url.as_str(), i.from.as_str())).collect::<Vec<_>>(), [("https://a.example", "--index"), ("https://b.example", "CARAVAN_INDEX"), ("https://c.example", "cpanfile")]);
        assert_eq!(s.default.as_ref().map(|d| d.url.as_str()), Some("https://proxy.example"), "the closest layer's default");
        assert!(s.replaces_cpan());
        assert_eq!(s.download_mirrors(), ["https://a.example", "https://b.example", "https://c.example", "https://proxy.example"]);
        assert_eq!(s.archive_urls(Some("https://b.example/")), ["https://b.example"], "a private index's archives from it alone");
    }

    #[test]
    fn others_by_url() {
        let proxy = || Some(idx("https://proxy.example/", "--default-index"));
        let pin = |url: &str| BTreeMap::from([("Foo".to_string(), idx(url, "cpanfile"))]);
        assert!(!merge(vec![Layer { list: vec![], default: proxy() }], BTreeMap::new()).has_others(), "a default alone");
        assert!(!merge(vec![Layer { list: vec![], default: proxy() }], pin("https://proxy.example")).has_others(), "a pin to the default is the default");
        assert!(merge(vec![Layer { list: vec![], default: proxy() }], pin("https://pan.example")).has_others(), "a pin elsewhere");
        assert!(merge(vec![Layer { list: vec![idx("https://pan.example", "--index")], default: proxy() }], BTreeMap::new()).has_others(), "a second index asked");
        assert!(!merge(vec![Layer { list: vec![], default: None }], pin(CPAN)).has_others(), "a pin to public CPAN, the built-in default");
        let explicit = Index { explicit: true, ..idx("https://pan.example", "caravan.toml:1") };
        assert!(!merge(vec![Layer { list: vec![explicit], default: proxy() }], BTreeMap::new()).has_others(), "an explicit index nothing is pinned to isn't asked");
    }

    #[test]
    fn public_cpan_default() {
        let s = merge(vec![Layer { list: vec![idx("https://cpan.metacpan.org/", "cpanfile"), idx("file:///srv/pan", "cpanfile")], default: None }], BTreeMap::new());
        assert!(!s.replaces_cpan());
        assert_eq!(s.default_url(), CPAN, "a public mirror in the list stays in the list");
        assert_eq!(s.searched().map(|i| i.url.as_str()).collect::<Vec<_>>(), ["https://cpan.metacpan.org", "file:///srv/pan"], "in the order given");
        assert_eq!(s.download_mirrors(), ["https://cpan.metacpan.org", "file:///srv/pan", "https://www.cpan.org", "https://backpan.perl.org"]);
        assert_eq!(s.archive_urls(Some(CPAN)), CPAN_ARCHIVES, "the built-in default: its archive chain");
        assert_eq!(s.archive_urls(Some("https://cpan.metacpan.org/")), ["https://cpan.metacpan.org"], "a listed index alone, public or not");
        assert_eq!(s.list[1].id.0, "pan");
        assert_eq!(s.shown(CPAN), "CPAN");
        let s = merge(vec![Layer { list: vec![idx("https://www.cpan.org", "--index"), idx("https://pan.corp", "--index")], default: None }], BTreeMap::new());
        assert_eq!(s.searched().map(|i| i.url.as_str()).collect::<Vec<_>>(), ["https://www.cpan.org", "https://pan.corp"]);
        assert_eq!(s.default, None);
        let s = merge(vec![Layer { list: vec![], default: Some(idx("https://cpan.metacpan.org", "--default-index")) }], BTreeMap::new());
        assert!(!s.replaces_cpan());
        assert_eq!(s.archive_urls(Some("https://cpan.metacpan.org")), ["https://cpan.metacpan.org", "https://www.cpan.org", "https://backpan.perl.org"]);
    }

    #[test]
    fn names() {
        assert_eq!(name_for("https://user:pw@Pan.Corp:8443/x"), "pan.corp-8443");
        assert_eq!(name_for("file:///srv/darkpan"), "darkpan");
        assert_eq!(unique_name("pan.corp", &["pan.corp".into(), "pan.corp-2".into()]), "pan.corp-3");
        let s = merge(vec![Layer { list: vec![idx("https://h.example/a", "--index"), idx("https://h.example/b", "--index")], default: None }], BTreeMap::new());
        assert_eq!(s.list.iter().map(|i| i.id.0.as_str()).collect::<Vec<_>>(), ["h.example", "h.example-2"]);
    }

    #[test]
    fn add_saves_indexes() {
        let cfg = |text: &str| crate::caravan_toml::parse(std::path::Path::new("/p/caravan.toml"), text).unwrap();
        let urls = vec!["https://pan.corp/".to_string()];
        assert_eq!(toml_with_indexes("", &urls, &cfg(""), &[]).unwrap().unwrap(), "[[index]]\nname = \"pan.corp\"\nurl = \"https://pan.corp/\"\n");
        let old = "[install]\nshow-logs = true\n\n[[index]]\nname = \"pan.corp\"\nurl = \"https://other.corp/\"\n";
        let new = toml_with_indexes(old, &urls, &cfg(old), &[]).unwrap().unwrap();
        assert_eq!(new, "[install]\nshow-logs = true\n\n[[index]]\nname = \"pan.corp-2\"\nurl = \"https://pan.corp/\"\n\n[[index]]\nname = \"pan.corp\"\nurl = \"https://other.corp/\"\n", "first, with a name of its own");
        let parsed = cfg(&new);
        assert_eq!(parsed.indexes.iter().map(|e| e.name.as_str()).collect::<Vec<_>>(), ["pan.corp-2", "pan.corp"]);
        assert_eq!(toml_with_indexes(&new, &urls, &parsed, &[]).unwrap(), None, "there already");
        assert_eq!(toml_with_indexes("", &urls, &cfg(""), &["https://pan.corp".to_string()]).unwrap(), None, "the cpanfile has it");
        let spaced = "[ install ]\nshow-logs = true\n\n  [[ index ]]\nname = \"x\"\nurl = \"https://x/\"\n";
        let new = toml_with_indexes(spaced, &urls, &cfg(spaced), &[]).unwrap().unwrap();
        assert_eq!(cfg(&new).indexes.iter().map(|e| e.name.as_str()).collect::<Vec<_>>(), ["pan.corp", "x"], "before a spaced header too");
        let escaped = "[install]\nshow-logs = true\n\n[[\"\\u0069ndex\"]] # old\nname = \"x\"\nurl = \"https://x/\"\n";
        let new = toml_with_indexes(escaped, &urls, &cfg(escaped), &[]).unwrap().unwrap();
        assert_eq!(cfg(&new).indexes.iter().map(|e| e.name.as_str()).collect::<Vec<_>>(), ["pan.corp", "x"], "before an escaped header");
        assert_eq!(toml_with_indexes("[install]\nshow-logs = true", &urls, &cfg(""), &[]).unwrap().unwrap(), "[install]\nshow-logs = true\n\n[[index]]\nname = \"pan.corp\"\nurl = \"https://pan.corp/\"\n");
        let e = toml_with_indexes("", &["https://alice:s3cret@pan.corp/".to_string()], &cfg(""), &[]).unwrap_err();
        assert!(e.contains(".netrc") && !e.contains("s3cret"), "{e}");
    }

    #[test]
    fn toml_urls() {
        assert!(bad_toml_url("https://u:p@pan.corp/").unwrap().contains(".netrc"));
        assert!(bad_toml_url("https://pan.corp/?x=1").is_some());
        assert!(bad_toml_url("https://pan.corp/#x").is_some());
        assert_eq!(bad_toml_url("https://pan.corp/team"), None);
    }

    #[test]
    fn public_cpan_mirrors() {
        for m in ["https://www.cpan.org/", "http://cpan.metacpan.org", "https://fastly.metacpan.org/x", "https://u:p@cpan.org:443/"] {
            assert!(public_cpan(m), "{m}");
        }
        for m in ["https://darkpan.example.com/", "file:///srv/minicpan", "cpan.org", "https://cpan.metacpan.org.example.com/"] {
            assert!(!public_cpan(m), "{m}");
        }
    }
}
