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

    pub fn add(&mut self, phase: &str, rel: &str, module: &str, req: &str) {
        let m = self.map.entry((phase.to_string(), rel.to_string())).or_default();
        match m.get_mut(module) {
            None => {
                let canon = crate::requirements::Requirement::parse(req).map(|r| r.as_string()).unwrap_or_else(|_| req.to_string());
                m.insert(module.to_string(), canon);
            }
            Some(existing) => {
                let mut a = crate::requirements::Requirement::parse(existing).unwrap_or_default();
                a.merge(&crate::requirements::Requirement::parse(req).unwrap_or_default());
                *existing = a.as_string();
            }
        }
    }

    pub fn merge(&mut self, other: &Prereqs) {
        for ((phase, rel), mods) in &other.map {
            for (m, r) in mods {
                self.add(phase, rel, m, r);
            }
        }
    }

    fn from_v2(v: &Value) -> Prereqs {
        let mut p = Prereqs::default();
        if let Some(phases) = v.as_object() {
            for (phase, rels) in phases {
                if let Some(rels) = rels.as_object() {
                    for (rel, mods) in rels {
                        if let Some(mods) = mods.as_object() {
                            for (m, r) in mods {
                                p.add(phase, rel, m, &value_str(r));
                            }
                        }
                    }
                }
            }
        }
        p
    }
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
        Value::Number(n) => n.to_string(),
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
        // Menlo and cpm test `$x && $x == 1`: JSON true, 1.0 and "1.0" opt in too
        m.x_static_install = v.get("x_static_install").and_then(|x| match x {
            Value::Number(n) => n.as_f64().map(|f| if f == 1.0 { 1 } else { f as i64 }),
            Value::String(s) => s.trim().parse::<f64>().ok().map(|f| if f == 1.0 { 1 } else { f as i64 }),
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

        let spec_v2 = v
            .get("meta-spec")
            .and_then(|s| s.get("version"))
            .map(|x| value_str(x).starts_with('2'))
            .unwrap_or(false)
            || v.get("prereqs").is_some();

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
            // v1.x
            let mut add = |key: &str, phase: &str, rel: &str| {
                if let Some(mods) = v.get(key).and_then(|x| x.as_object()) {
                    for (mm, r) in mods {
                        m.prereqs.add(phase, rel, mm, &value_str(r));
                    }
                }
            };
            add("requires", "runtime", "requires");
            add("recommends", "runtime", "recommends");
            add("conflicts", "runtime", "conflicts");
            add("build_requires", "build", "requires");
            add("test_requires", "test", "requires");
            add("configure_requires", "configure", "requires");
            if let Some(feats) = v.get("optional_features").and_then(|f| f.as_object()) {
                for (name, f) in feats {
                    let mut p = Prereqs::default();
                    for (key, phase) in [("requires", "runtime"), ("build_requires", "build"), ("test_requires", "test"), ("configure_requires", "configure")] {
                        if let Some(mods) = f.get(key).and_then(|x| x.as_object()) {
                            for (mm, r) in mods {
                                p.add(phase, "requires", mm, &value_str(r));
                            }
                        }
                    }
                    m.features.push(Feature { name: name.clone(), description: f.get("description").map(value_str).unwrap_or_default(), prereqs: p });
                }
            }
        }

        if let Some(prov) = v.get("provides").and_then(|p| p.as_object()) {
            for (pkg, info) in prov {
                let file = info.get("file").map(value_str).unwrap_or_default();
                let ver = info.get("version").map(value_str);
                m.provides.insert(pkg.clone(), (file, ver));
            }
        }
        m
    }

    /// effective_prereqs with the given optional features enabled.
    pub fn effective_prereqs(&self, features: &[String]) -> Prereqs {
        let mut p = self.prereqs.clone();
        for f in &self.features {
            if features.iter().any(|x| x == &f.name) {
                p.merge(&f.prereqs);
            }
        }
        p
    }
}

/// Convert YAML (META.yml) to a JSON value, read as CPAN::Meta::YAML reads it: scalars are
/// their text (`010`, `true`, `null` and `1.10` stay as written), `~` and an empty value are
/// undef, a key given twice keeps its last value (IPC-ShareLite's META.yml has two
/// no_index), and of several documents the last counts (Parse::CPAN::Meta in scalar
/// context). Built on yaml-rust2's event parser, whose loader rejects duplicate keys and
/// types plain scalars.
pub fn yaml_to_json(text: &str) -> Result<Value> {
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
    Ok(rx.docs.pop().unwrap_or(Value::Null))
}

#[cfg(test)]
mod tests {
    use super::*;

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
    fn x_static_install_is_eq_1() {
        let x = |v: serde_json::Value| Meta::from_value(&serde_json::json!({"x_static_install": v})).x_static_install;
        assert_eq!(x(serde_json::json!(1)), Some(1));
        assert_eq!(x(serde_json::json!(true)), Some(1));
        assert_eq!(x(serde_json::json!(1.0)), Some(1));
        assert_eq!(x(serde_json::json!("1.0")), Some(1));
        assert_eq!(x(serde_json::json!(2)), Some(2));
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
