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

    /// Find META.json / META.yml (or the MYMETA pair) in a dir.
    pub fn load_first(dir: &Path, names: &[&str]) -> Option<(String, Meta)> {
        for n in names {
            let p = dir.join(n);
            if p.is_file()
                && let Ok(m) = Meta::load(&p) {
                    return Some((n.to_string(), m));
                }
        }
        None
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
        m.x_static_install = v.get("x_static_install").and_then(|x| match x {
            Value::Number(n) => n.as_i64(),
            Value::String(s) => s.parse().ok(),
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

/// Convert YAML (META.yml) to a JSON value. Scalars stay strings, as CPAN::Meta::YAML does.
pub fn yaml_to_json(text: &str) -> Result<Value> {
    use yaml_rust2::{Yaml, YamlLoader};
    let docs = YamlLoader::load_from_str(text).map_err(|e| anyhow!("YAML: {e}"))?;
    fn conv(y: &Yaml) -> Value {
        match y {
            Yaml::Real(s) | Yaml::String(s) => Value::String(s.clone()),
            Yaml::Integer(i) => Value::String(i.to_string()),
            Yaml::Boolean(b) => Value::String(if *b { "1".into() } else { "0".into() }),
            Yaml::Array(a) => Value::Array(a.iter().map(conv).collect()),
            Yaml::Hash(h) => {
                let mut m = serde_json::Map::new();
                for (k, v) in h {
                    let key = match k {
                        Yaml::String(s) | Yaml::Real(s) => s.clone(),
                        Yaml::Integer(i) => i.to_string(),
                        other => format!("{other:?}"),
                    };
                    m.insert(key, conv(v));
                }
                Value::Object(m)
            }
            Yaml::Null | Yaml::BadValue => Value::Null,
            Yaml::Alias(_) => Value::Null,
        }
    }
    Ok(docs.first().map(conv).unwrap_or(Value::Null))
}
