//! META.json / META.yml / MYMETA.* parsing (CPAN::Meta::Spec v1.x and v2), normalized
//! to v2-style prereqs: phase -> relationship -> module -> requirement.

use anyhow::{anyhow, Result};
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::Path;

pub type ReqMap = BTreeMap<String, String>;

#[derive(Clone, Debug, Default)]
pub struct Prereqs {
    /// (phase, relationship) -> module -> version requirement
    pub map: BTreeMap<(String, String), ReqMap>,
}

impl Prereqs {
    pub fn get(&self, phase: &str, rel: &str) -> Option<&ReqMap> {
        self.map.get(&(phase.to_string(), rel.to_string()))
    }

    /// Record a requirement as a META or cpm.yml names it, for one (phase, relationship):
    /// a module named twice merges. One that doesn't parse (left after Converter's cleaning)
    /// is kept as written, so merging it into a dist's requirements is the error
    /// ([`Self::merged_requirements`]). It can't conflict: a META's module map has a module
    /// once, and `Foo: Bar` (old META.yml) adds both at 0.
    pub fn add(&mut self, phase: &str, rel: &str, module: &str, req: &str) {
        let m = self.map.entry((phase.to_string(), rel.to_string())).or_default();
        if crate::requirements::try_add_to(m, module, req).is_err() {
            m.insert(module.to_string(), req.to_string());
        }
    }

    /// Add a requirement, Err on a conflict or an unparsable one (CPAN::Meta::Requirements'
    /// croak), as for the user's cpanfile.
    pub fn try_add(&mut self, phase: &str, rel: &str, module: &str, req: &str) -> std::result::Result<(), String> {
        crate::requirements::try_add_to(self.map.entry((phase.to_string(), rel.to_string())).or_default(), module, req)
    }

    /// CPAN::Meta::Prereqs' merged_requirements: these phases' `rel` requirements in one
    /// set. Err on a conflict between phases, or a requirement that doesn't parse, naming the
    /// module, both requirements and their phases. `source` (`the cpanfile`) says where they
    /// come from; a dist's own (None) says only the phases, the caller names the dist:
    /// `conflicting requirements for Bar: runtime requires == 1.0, and test requires >= 2`.
    pub fn merged_requirements(&self, phases: &[&str], rel: &str, source: Option<&str>) -> std::result::Result<crate::requirements::Requirements, String> {
        let mut reqs = crate::requirements::Requirements::default();
        let mut on: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
        for phase in phases {
            for (m, r) in self.get(phase, rel).into_iter().flatten() {
                if let Err(e) = reqs.try_add(m, r) {
                    let show = crate::requirements::display;
                    let why = e.strip_prefix("illegal requirements: ").unwrap_or(&e);
                    let Some(had) = reqs.get(m) else {
                        return Err(format!("{m}: {why} ({phase} {rel})"));
                    };
                    let had_on = on.get(m.as_str()).cloned().unwrap_or_default();
                    return Err(match source {
                        Some(source) => format!("conflicting requirements for {m}: {source} {rel} {m} {} on {}, and {m} {} on {phase} ({why})", show(had), had_on.join(" and "), show(r)),
                        None => {
                            let verb = if had_on.len() > 1 { rel.strip_suffix('s').unwrap_or(rel) } else { rel };
                            format!("conflicting requirements for {m}: {} {verb} {}, and {phase} {rel} {} ({why})", had_on.join(" and "), show(had), show(r))
                        }
                    });
                }
                on.entry(m).or_default().push(phase);
            }
        }
        Ok(reqs)
    }

    /// These prereqs with the chosen features' merged in, as CPAN::Meta's effective_prereqs
    /// and Module::CPANfile's prereqs_with: Err on a requirement a feature can't merge with,
    /// naming the module, both requirements and where each comes from (`base`: `the cpanfile`,
    /// `the META`, or with it the features merged before).
    pub fn with_features(&self, features: &[Feature], chosen: &[String], base: &str) -> std::result::Result<Prereqs, String> {
        let mut p = self.clone();
        // (phase, rel, module) -> the features its requirement so far comes from
        let mut from: BTreeMap<(&str, &str, &str), Vec<String>> = BTreeMap::new();
        for f in features.iter().filter(|f| chosen.contains(&f.name)) {
            for ((phase, rel), mods) in &f.prereqs.map {
                for (m, r) in mods {
                    let before = p.get(phase, rel).and_then(|x| x.get(m)).cloned();
                    let here = format!("feature '{}'", f.name);
                    // only what bead installs from is merged strictly: a feature's `conflicts`
                    // (or an x_ relationship) is kept as the feature has it, and fails nothing
                    if !["requires", "recommends", "suggests"].contains(&rel.as_str()) {
                        let m_ = p.map.entry((phase.clone(), rel.clone())).or_default();
                        if crate::requirements::try_add_to(m_, m, r).is_err() {
                            m_.insert(m.clone(), r.clone());
                        }
                        continue;
                    }
                    if let Err(e) = p.try_add(phase, rel, m, r) {
                        let why = e.strip_prefix("illegal requirements: ").unwrap_or(&e);
                        let Some(before) = before else {
                            return Err(format!("{m}: {why} ({here})"));
                        };
                        let mut there: Vec<String> = vec![];
                        if self.get(phase, rel).is_some_and(|x| x.contains_key(m)) {
                            there.push(base.to_string());
                        }
                        there.extend(from.get(&(phase.as_str(), rel.as_str(), m.as_str())).into_iter().flatten().cloned());
                        let verb = |n: usize| if n > 1 { rel.strip_suffix('s').unwrap_or(rel).to_string() } else { rel.clone() };
                        let on = if phase == "runtime" { String::new() } else { format!(" on {phase}") };
                        let show = crate::requirements::display;
                        return Err(format!(
                            "conflicting requirements for {m}: {} {} {m} {}{on}, and {here} {} {m} {}{on} ({why})",
                            there.join(" and "),
                            verb(there.len()),
                            show(&before),
                            verb(1),
                            show(r)
                        ));
                    }
                    from.entry((phase.as_str(), rel.as_str(), m.as_str())).or_default().push(here);
                }
            }
        }
        Ok(p)
    }

    /// A v2 prereqs hash, cleaned up as CPAN::Meta::Converter does: phases and relationships
    /// it doesn't know get an x_ prefix, and each module map goes through [`version_map`].
    fn from_v2(v: &Value) -> Prereqs {
        let mut p = Prereqs::default();
        if let Some(phases) = v.as_object() {
            for (phase, rels) in phases {
                let Some(rels) = rels.as_object() else { continue };
                let known_phase = ["configure", "build", "test", "runtime", "develop"].contains(&phase.as_str());
                let phase = if known_phase { phase.clone() } else { prefix_custom(phase) };
                for (rel, mods) in rels {
                    if known_phase && ["requires", "recommends", "suggests", "conflicts"].contains(&rel.as_str()) {
                        p.add_version_map(&phase, rel, mods);
                    } else if let Some(mods) = mods.as_object() {
                        // custom: Converter keeps it as is
                        let rel = if known_phase { prefix_custom(rel) } else { rel.clone() };
                        for (m, r) in mods {
                            p.add(&phase, &rel, m, &value_str(r));
                        }
                    }
                }
            }
        }
        p
    }

    /// A v1 prereqs set (the top level of a v1 META, or one of its optional_features), as
    /// Converter's _prereqs_from_1: build_requires, configure_requires, and runtime's requires,
    /// recommends, conflicts. test_requires isn't a v1 prereq (it becomes x_test_requires).
    fn from_v1(v: &Value) -> Prereqs {
        let mut p = Prereqs::default();
        for (key, phase, rel) in [
            ("build_requires", "build", "requires"),
            ("configure_requires", "configure", "requires"),
            ("requires", "runtime", "requires"),
            ("recommends", "runtime", "recommends"),
            ("conflicts", "runtime", "conflicts"),
        ] {
            if let Some(x) = v.get(key).filter(|x| truthy(x)) {
                p.add_version_map(phase, rel, x);
            }
        }
        p
    }

    /// Converter's _version_map: a module map has keys that aren't module names dropped,
    /// undef/''/undef/<undef> as 0, a module name given as the version (old bad META.yml:
    /// `Foo: Bar`) adds both at 0, and a version that doesn't parse is cleaned by its
    /// bad_version_hook. A list is each module at 0; a single string is that module at 0.
    pub fn add_version_map(&mut self, phase: &str, rel: &str, v: &Value) {
        let add = |p: &mut Prereqs, m: &str, r: &str| p.add(phase, rel, m, r);
        match v {
            Value::Object(mods) => {
                for (m, r) in mods {
                    if !is_module_name(m) {
                        continue;
                    }
                    let r = match r {
                        Value::Null => "0".to_string(),
                        r => value_str(r),
                    };
                    let r = if r.is_empty() || r == "undef" || r == "<undef>" { "0".to_string() } else { r };
                    if is_module_name(&r) && !crate::version::is_lax(&r) {
                        add(self, m, "0");
                        add(self, &r, "0");
                    }
                    add(self, m, &clean_requirement(&r));
                }
            }
            Value::Array(a) => {
                let mods: serde_json::Map<String, Value> = a.iter().map(|m| (value_str(m), Value::from(0))).collect();
                self.add_version_map(phase, rel, &Value::Object(mods));
            }
            Value::Null => {}
            other => {
                let m = value_str(other);
                if !m.is_empty() {
                    add(self, &m, "0");
                }
            }
        }
    }
}

/// Converter's _is_module_name
fn is_module_name(s: &str) -> bool {
    let mut parts = s.split("::");
    let first = parts.next().unwrap_or("");
    first.starts_with(|c: char| c.is_ascii_alphabetic())
        && first.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        && parts.all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'))
}

/// Converter's _prefix_custom: `x_` in front, replacing a leading `x-` or `x`
fn prefix_custom(k: &str) -> String {
    if k.starts_with("x_") {
        return k.to_string();
    }
    let rest = if k.get(..2).is_some_and(|p| p.eq_ignore_ascii_case("x-")) {
        &k[2..]
    } else if k.starts_with(['x', 'X']) {
        &k[1..]
    } else {
        k
    };
    format!("x_{rest}")
}

/// Perl truth for a META value
fn truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::String(s) => !(s.is_empty() || s == "0"),
        Value::Number(n) => n.as_f64() != Some(0.0),
        _ => true,
    }
}

/// A requirement string as CPAN::Meta::Requirements reads it with Converter's
/// bad_version_hook: each comma-separated part's version, if version->new rejects it, is
/// trimmed and loses its trailing [a-z]+, and is 0 if that still doesn't parse.
fn clean_requirement(r: &str) -> String {
    use crate::version::is_lax;
    fn hook(v: &str) -> String {
        let v = v.trim().trim_end_matches(|c: char| c.is_ascii_lowercase()).trim();
        // version->new takes a lone "." too (.inf becomes 0.)
        if v == "." || (is_lax(v) && !v.is_empty()) { v.to_string() } else { "0".to_string() }
    }
    let parts: Vec<String> = r
        .split(',')
        .map(|part| {
            let part = part.trim();
            let (op, ver) = ["==", ">=", "<=", "!=", ">", "<"]
                .iter()
                .find_map(|op| part.strip_prefix(op).map(|v| (*op, v.trim())))
                .unwrap_or(("", part));
            let ver = if is_lax(ver) { ver.to_string() } else { hook(ver) };
            // Requirements: no leading '.'
            let ver = if ver.starts_with('.') { format!("0{ver}") } else { ver };
            if op.is_empty() { ver } else { format!("{op} {ver}") }
        })
        .collect();
    parts.join(", ")
}

#[derive(Clone, Debug)]
pub struct Feature {
    pub name: String,
    #[allow(dead_code)] // for the UI (feature prompts, `bead info`)
    pub description: String,
    pub prereqs: Prereqs,
}

#[derive(Clone, Debug, Default)]
pub struct Meta {
    pub name: String,
    pub version: String,
    pub dynamic_config: Option<bool>,
    pub prereqs: Prereqs,
    pub provides: BTreeMap<String, (String, Option<String>)>, // package -> (file, version)
    pub features: Vec<Feature>,
    pub x_static_install: Option<i64>,
    pub x_use_unsafe_inc: Option<String>,
    pub no_index_dirs: Vec<String>,
    pub no_index_files: Vec<String>,
    pub no_index_packages: Vec<String>,
    pub no_index_namespaces: Vec<String>,
    /// CPAN::Meta's struct has a prereqs key: always for a v1 file (Converter adds it), for
    /// v2 only if the file has one. cpanm's --installdeps on a static META counts that as
    /// configured.
    pub has_prereqs: bool,
}

fn value_str(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        // as perl prints the number JSON::PP read: 1.0 is 1
        Value::Number(n) => match (n.is_f64(), n.as_f64()) {
            (true, Some(f)) if f.fract() == 0.0 && f.abs() < 1e15 => format!("{}", f as i64),
            _ => n.to_string(),
        },
        Value::Null => "0".into(),
        Value::Bool(b) => if *b { "1".into() } else { "0".into() },
        other => other.to_string(),
    }
}

impl Meta {
    pub fn load(path: &Path) -> Result<Meta> {
        let text = std::fs::read_to_string(path).or_else(|_| {
            std::fs::read(path).map(|b| String::from_utf8_lossy(&b).into_owned())
        })?;
        let name = path.file_name().and_then(|s| s.to_str()).unwrap_or("");
        let value = if name.ends_with(".json") { serde_json::from_str(&text)? } else { yaml_to_json(&text)? };
        Ok(Meta::from_value(&value))
    }

    /// The first of `names` (META.json, META.yml, or the MYMETA pair) that exists in a dir,
    /// loaded. As cpanm: if that one doesn't parse, there's no META (no falling back to the
    /// next file).
    pub fn load_first(dir: &Path, names: &[&str]) -> Option<(String, Meta)> {
        let n = names.iter().find(|n| dir.join(n).is_file())?;
        Meta::load(&dir.join(n)).ok().map(|m| (n.to_string(), m))
    }

    pub fn from_value(v: &Value) -> Meta {
        let mut m = Meta {
            name: v.get("name").map(value_str).unwrap_or_default(),
            version: v.get("version").map(value_str).unwrap_or_default(),
            ..Default::default()
        };
        m.dynamic_config = v.get("dynamic_config").map(|d| match d {
            Value::Bool(b) => *b,
            Value::Number(n) => n.as_i64().unwrap_or(1) != 0,
            Value::String(s) => s != "0" && !s.is_empty(),
            _ => true,
        });
        // Menlo and cpm test `$x && $x == 1`: JSON true, 1.0 and "1.0" opt in too, and 1.5
        // doesn't (PER-116: `as i64` truncated it to 1)
        let int = |f: f64| if f == 1.0 { 1 } else if f.fract() == 0.0 { f as i64 } else { 0 };
        m.x_static_install = v.get("x_static_install").and_then(|x| match x {
            Value::Number(n) => n.as_f64().map(int),
            Value::String(s) => s.trim().parse::<f64>().ok().map(int),
            Value::Bool(b) => Some(i64::from(*b)),
            _ => None,
        });
        m.x_use_unsafe_inc = v.get("x_use_unsafe_inc").map(value_str);
        // as CPAN::Meta::Converter cleans it up (_no_index_directory, _no_index_1_2): a bare
        // string or list means both directories and files, `dir` replaces `directory`, `files`
        // is `file`, and an old META's `private` stands in for a missing no_index
        if let Some(ni) = v.get("no_index").or_else(|| v.get("private")) {
            let list = |x: Option<&Value>| -> Vec<String> {
                match x {
                    Some(Value::Array(a)) => a.iter().map(value_str).collect(),
                    Some(Value::String(s)) => vec![s.clone()],
                    _ => vec![],
                }
            };
            match ni {
                Value::Object(o) => {
                    m.no_index_dirs = list(o.get("dir").or_else(|| o.get("directory")));
                    m.no_index_files = list(o.get("file").or_else(|| o.get("files")));
                    m.no_index_packages = list(o.get("package"));
                    m.no_index_namespaces = list(o.get("namespace"));
                }
                other => {
                    m.no_index_dirs = list(Some(other));
                    m.no_index_files = m.no_index_dirs.clone();
                }
            }
        }

        // Converter's _extract_spec_version: a known meta-spec version wins; with no meta-spec
        // hash the file is 1.0; else a prereqs key means 2
        let spec_v2 = match v.get("meta-spec") {
            Some(Value::Object(spec)) => {
                let known = spec.get("version").map(value_str).filter(|x| {
                    let mut it = x.splitn(2, '.');
                    it.next().is_some_and(|a| !a.is_empty() && a.bytes().all(|b| b.is_ascii_digit()))
                        && it.next().is_none_or(|b| !b.is_empty() && b.bytes().all(|b| b.is_ascii_digit()))
                }).and_then(|x| x.parse::<f64>().ok()).filter(|f| [1.0, 1.1, 1.2, 1.3, 1.4, 2.0].contains(f));
                match known {
                    Some(f) => f == 2.0,
                    None => v.get("prereqs").is_some(),
                }
            }
            _ => false,
        };

        m.has_prereqs = !spec_v2 || v.get("prereqs").is_some();
        if spec_v2 {
            if let Some(pr) = v.get("prereqs") {
                m.prereqs = Prereqs::from_v2(pr);
            }
            if let Some(feats) = v.get("optional_features").and_then(|f| f.as_object()) {
                for (name, f) in feats {
                    m.features.push(Feature {
                        name: name.clone(),
                        description: f.get("description").map(value_str).unwrap_or_default(),
                        prereqs: f.get("prereqs").map(Prereqs::from_v2).unwrap_or_default(),
                    });
                }
            }
        } else {
            m.prereqs = Prereqs::from_v1(v);
            // _upgrade_optional_features: a list of one-key maps is a map; no configure phase
            let feats: Vec<(String, Value)> = match v.get("optional_features") {
                Some(Value::Object(o)) => o.iter().map(|(k, f)| (k.clone(), f.clone())).collect(),
                Some(Value::Array(a)) => a.iter().filter_map(|f| f.as_object()?.iter().next().map(|(k, f)| (k.clone(), f.clone()))).collect(),
                _ => vec![],
            };
            for (name, f) in feats {
                let mut prereqs = Prereqs::from_v1(&f);
                prereqs.map.retain(|(phase, _), _| phase != "configure");
                m.features.push(Feature { name, description: f.get("description").map(value_str).unwrap_or_default(), prereqs });
            }
        }

        if let Some(prov) = v.get("provides").and_then(|p| p.as_object()) {
            for (pkg, info) in prov {
                let file = info.get("file").map(value_str).unwrap_or_default();
                // `"version": null` is no version, as CPAN::Meta reads it (undef), not 0
                let ver = info.get("version").filter(|v| !v.is_null()).map(value_str);
                m.provides.insert(pkg.clone(), (file, ver));
            }
        }
        m
    }

    /// effective_prereqs with the given optional features enabled: Err on a feature's
    /// requirement that can't merge with the rest (CPAN::Meta croaks). With no features,
    /// it's `prereqs`.
    pub fn effective_prereqs(&self, features: &[String]) -> std::result::Result<Prereqs, String> {
        self.prereqs.with_features(&self.features, features, "the META")
    }
}

/// Convert YAML (META.yml) to a JSON value, read as CPAN::Meta::YAML reads it: scalars are
/// their text (`010`, `true`, `null` and `1.10` stay as written), `~` and an empty value are
/// undef, a key given twice keeps its last value (IPC-ShareLite's META.yml has two
/// no_index), and of several documents the last counts (Parse::CPAN::Meta in scalar
/// context). Built on yaml-rust2's event parser, whose loader rejects duplicate keys and
/// types plain scalars.
pub fn yaml_to_json(text: &str) -> Result<Value> {
    Ok(yaml_documents(text)?.pop().unwrap_or(Value::Null))
}

/// Each document of a YAML stream, converted as [`yaml_to_json`] converts it.
pub fn yaml_documents(text: &str) -> Result<Vec<Value>> {
    use yaml_rust2::parser::{Event, MarkedEventReceiver, Parser};
    use yaml_rust2::scanner::{Marker, TScalarStyle};
    enum Frame {
        Map(serde_json::Map<String, Value>, Option<String>),
        Seq(Vec<Value>),
    }
    #[derive(Default)]
    struct Rx {
        stack: Vec<Frame>,
        docs: Vec<Value>,
    }
    impl Rx {
        fn push(&mut self, v: Value) {
            match self.stack.last_mut() {
                Some(Frame::Seq(a)) => a.push(v),
                Some(Frame::Map(m, key)) => match key.take() {
                    Some(k) => {
                        m.insert(k, v); // a repeated key: the last one wins
                    }
                    None => {
                        *key = Some(match v {
                            Value::String(s) => s,
                            Value::Null => String::new(),
                            other => other.to_string(),
                        })
                    }
                },
                None => self.docs.push(v),
            }
        }
    }
    impl MarkedEventReceiver for Rx {
        fn on_event(&mut self, ev: Event, _: Marker) {
            match ev {
                Event::Scalar(s, style, _, _) => {
                    let plain = style == TScalarStyle::Plain;
                    self.push(if plain && (s == "~" || s.is_empty()) { Value::Null } else { Value::String(s) });
                }
                Event::SequenceStart(..) => self.stack.push(Frame::Seq(vec![])),
                Event::MappingStart(..) => self.stack.push(Frame::Map(serde_json::Map::new(), None)),
                Event::SequenceEnd => {
                    if let Some(Frame::Seq(a)) = self.stack.pop() {
                        self.push(Value::Array(a));
                    }
                }
                Event::MappingEnd => {
                    if let Some(Frame::Map(m, _)) = self.stack.pop() {
                        self.push(Value::Object(m));
                    }
                }
                Event::Alias(_) => self.push(Value::Null),
                _ => {}
            }
        }
    }
    let mut rx = Rx::default();
    Parser::new_from_str(text).load(&mut rx, true).map_err(|e| anyhow!("YAML: {e}"))?;
    Ok(rx.docs)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn prereqs(v: serde_json::Value) -> Prereqs {
        Prereqs::from_v2(&v)
    }

    #[test]
    fn custom_prefix_takes_non_ascii_keys() {
        // the second byte of "xé" is inside the é
        assert_eq!(prefix_custom("xé"), "x_é");
        assert_eq!(prefix_custom("X-foo"), "x_foo");
        assert_eq!(prefix_custom("é"), "x_é");
    }

    #[test]
    fn a_dists_phases_merge_strictly() {
        let p = prereqs(serde_json::json!({
            "runtime": {"requires": {"Bar": "== 1.0", "Net::HTTP": ">= 0, != 6.04, != 6.05", "Net::SSLeay": "> 1.45"}, "conflicts": {"Gone": "== 1.0"}},
            "build": {"requires": {"Bar": "2"}, "conflicts": {"Gone": "< 0.5"}},
            "test": {"requires": {"Net::HTTP": "6", "Net::SSLeay": "1.5"}},
        }));
        assert_eq!(
            p.merged_requirements(&["runtime", "build"], "requires", None).unwrap_err(),
            "conflicting requirements for Bar: runtime requires == 1.0, and build requires >= 2 (minimum 2 exceeds exact specification 1.0)"
        );
        // != and > narrow another phase's >=, as on CPAN (Net-Twitter, Protocol-HTTP2)
        let r = p.merged_requirements(&["runtime", "test"], "requires", None).unwrap();
        assert_eq!(r.get("Net::HTTP"), Some(">= 6, != 6.04, != 6.05"));
        assert_eq!(r.get("Net::SSLeay"), Some("1.5"));
        // conflicts aren't requirements: merged, these two would fail (`== 1.0`, `< 0.5`), but
        // the engine merges only what it installs (engine's deps_from_prereqs test), and a
        // feature's conflicts replace the rest's
        assert!(p.merged_requirements(&["runtime", "build"], "conflicts", None).is_err());
        let mut m = Meta { prereqs: p.clone(), ..Default::default() };
        m.features.push(Feature { name: "f".into(), description: String::new(), prereqs: prereqs(serde_json::json!({"runtime": {"conflicts": {"Gone": "== 2"}}})) });
        let e = m.effective_prereqs(&["f".into()]).unwrap();
        assert_eq!(e.get("runtime", "conflicts").unwrap()["Gone"], "== 2");
        // a feature that can't merge is an error naming both sides
        m.features.push(Feature { name: "pg".into(), description: String::new(), prereqs: prereqs(serde_json::json!({"runtime": {"requires": {"Bar": "2"}}})) });
        assert_eq!(
            m.effective_prereqs(&["pg".into()]).unwrap_err(),
            "conflicting requirements for Bar: the META requires Bar == 1.0, and feature 'pg' requires Bar >= 2 (minimum 2 exceeds exact specification 1.0)"
        );
        assert!(m.effective_prereqs(&[]).is_ok());
    }

    #[test]
    fn an_unparsable_meta_requirement_fails_when_merged() {
        // Converter's cleaning makes `1.2abc` 1.2 (as cpanm reads it); only what's left
        // unparsable fails, when a dist's requirements are merged
        let p = prereqs(serde_json::json!({"runtime": {"requires": {"A": "1.2abc"}}}));
        assert_eq!(p.get("runtime", "requires").unwrap()["A"], "1.2");
        let mut p = Prereqs::default();
        p.add("runtime", "requires", "B", ">= 1,,2");
        assert_eq!(p.get("runtime", "requires").unwrap()["B"], ">= 1,,2");
        assert!(p.merged_requirements(&["runtime"], "requires", None).unwrap_err().starts_with("B: illegal requirement string"));
    }

    #[test]
    fn yaml_as_cpan_meta_yaml_reads_it() {
        // scalars stay as written, ~ and empty are undef, a repeated key keeps the last,
        // and of several documents the last counts
        let v = yaml_to_json("---\na: ~\nb:\nc: null\nd: 010\ne: true\nh: 1.10\nk: 1\nk: 2\n").unwrap();
        assert_eq!(v, serde_json::json!({"a": null, "b": null, "c": "null", "d": "010", "e": "true", "h": "1.10", "k": "2"}));
        assert_eq!(yaml_to_json("---\nname: First\n---\nname: Second\n").unwrap(), serde_json::json!({"name": "Second"}));
        // IPC-ShareLite-0.17: no_index twice
        let m = Meta::from_value(&yaml_to_json("---\nname: IPC-ShareLite\nversion: 0.17\nno_index:\n  directory: [t]\nno_index:\n  directory: [inc]\nconfigure_requires:\n  ExtUtils::MakeMaker: 0\n").unwrap());
        assert_eq!(m.no_index_dirs, ["inc"]);
        assert!(m.prereqs.map.contains_key(&("configure".to_string(), "requires".to_string())));
    }

    #[test]
    fn provides_null_version_is_none() {
        let m = Meta::from_value(&serde_json::json!({"meta-spec": {"version": 2}, "provides": {
            "A": {"file": "lib/A.pm", "version": null}, "B": {"file": "lib/B.pm"}, "C": {"file": "lib/C.pm", "version": "1.2"}, "D": {"file": "lib/D.pm", "version": 0}}}));
        assert_eq!(m.provides["A"], ("lib/A.pm".to_string(), None));
        assert_eq!(m.provides["B"], ("lib/B.pm".to_string(), None));
        assert_eq!(m.provides["C"].1.as_deref(), Some("1.2"));
        assert_eq!(m.provides["D"].1.as_deref(), Some("0"));
        // a YAML `~` is null too
        let m = Meta::from_value(&yaml_to_json("---\nname: X\nprovides:\n  X:\n    file: lib/X.pm\n    version: ~\n").unwrap());
        assert_eq!(m.provides["X"].1, None);
    }

    #[test]
    fn prereqs_cleaned_as_converter_does() {
        // checked against CPAN::Meta 2.150013's load
        let m = Meta::from_value(&serde_json::json!({"meta-spec": {"version": 2}, "prereqs": {"runtime": {"requires": {
            "A": "1.23-TRIAL", "B": "1.2beta", "G": "2.0RC1", "N": "<undef>", "M": "Foo::Bar", "Foo-Bar": "1", "1Foo": "1",
            "Foo::Bar::": "1", "R": ">= 1.2, garbage", "S": ".5", "J": "== 1.0"}}, "weird": {"requires": {"W": "1"}}}}));
        let r = m.prereqs.get("runtime", "requires").unwrap();
        let got: Vec<(&str, &str)> = r.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
        assert_eq!(got, [("A", "0"), ("B", "1.2"), ("Foo::Bar", "0"), ("G", "0"), ("J", "== 1.0"), ("M", "0"), ("N", "0"), ("R", "1.2"), ("S", "0.5")]);
        assert!(m.prereqs.get("x_weird", "requires").is_some());
    }

    #[test]
    fn v1_as_converter_does() {
        // test_requires isn't a v1 prereq; features take recommends/conflicts, drop configure,
        // and may be a list of maps; with no meta-spec a file is v1 even with a prereqs key
        let m = Meta::from_value(&yaml_to_json("---\nmeta-spec:\n  version: 1.4\nrequires:\n  A: 1\ntest_requires:\n  T: 1\nbuild_requires: C::D\noptional_features:\n  - foo:\n      requires:\n        FA: 1\n      recommends:\n        FR: 1\n      configure_requires:\n        FC: 1\n").unwrap());
        assert!(m.prereqs.get("test", "requires").is_none());
        assert_eq!(m.prereqs.get("build", "requires").unwrap().get("C::D").map(String::as_str), Some("0"));
        let f = &m.features[0];
        assert_eq!(f.name, "foo");
        assert!(f.prereqs.get("runtime", "recommends").is_some() && f.prereqs.get("configure", "requires").is_none());
        let m = Meta::from_value(&serde_json::json!({"requires": {"A": 1}, "prereqs": {"runtime": {"requires": {"Z": 9}}}}));
        assert!(m.prereqs.get("runtime", "requires").unwrap().contains_key("A"));
        let m = Meta::from_value(&serde_json::json!({"meta-spec": {"version": "1.4"}, "requires": {"A": 1}, "prereqs": {"runtime": {"requires": {"B": 1}}}}));
        assert!(m.prereqs.get("runtime", "requires").unwrap().contains_key("A"));
    }

    #[test]
    fn x_static_install_is_eq_1() {
        let x = |v: serde_json::Value| Meta::from_value(&serde_json::json!({"x_static_install": v})).x_static_install;
        assert_eq!(x(serde_json::json!(1)), Some(1));
        assert_eq!(x(serde_json::json!(true)), Some(1));
        assert_eq!(x(serde_json::json!(1.0)), Some(1));
        assert_eq!(x(serde_json::json!("1.0")), Some(1));
        assert_eq!(x(serde_json::json!(2)), Some(2));
        assert_ne!(x(serde_json::json!(1.5)), Some(1));
        assert_ne!(x(serde_json::json!("1.5")), Some(1));
        assert_ne!(x(serde_json::json!(0.9)), Some(1));
        assert_eq!(x(serde_json::json!(false)), Some(0));
    }

    #[test]
    fn has_prereqs_as_cpan_meta_struct() {
        let m = |v: serde_json::Value| Meta::from_value(&v).has_prereqs;
        assert!(m(serde_json::json!({"meta-spec": {"version": "1.4"}})));
        assert!(m(serde_json::json!({"meta-spec": {"version": 2}, "prereqs": {}})));
        assert!(!m(serde_json::json!({"meta-spec": {"version": 2}})));
    }
}

