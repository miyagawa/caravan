//! cpm.yml (Module::cpmfile) loading, for `bead cpm`.
//!
//! A cpmfile is YAML: `prereqs` (phase -> relationship -> module -> options) and `features`
//! (id -> `description`, `prereqs`). A module's options are `version` and cpm's sources
//! (`git`/`ref`, `url`, `dist`/`mirror`) and `dev`. It's read into the [`CpanFile`] model a
//! cpanfile becomes, so the rest of an install treats both the same.

// stage 5b deletes this: the front ends are aliases now (src/alias.rs)
#![allow(dead_code)]

use crate::cpanfile::{CpanFile, ModuleOptions};
use crate::meta::{Feature, Prereqs};
use anyhow::{anyhow, bail, Result};
use serde_json::Value;
use std::path::Path;

/// The phases and relationships Module::cpmfile::Prereqs reads, in its walk order; others are ignored
const PHASES: [&str; 5] = ["runtime", "configure", "build", "test", "develop"];
const RELATIONSHIPS: [&str; 3] = ["requires", "recommends", "suggests"];

pub fn load(path: &Path) -> Result<CpanFile> {
    let text = std::fs::read_to_string(path).map_err(|e| anyhow!("reading {}: {e}", path.display()))?;
    let mut cf = parse(&text).map_err(|e| anyhow!("{}: {e}", path.display()))?;
    cf.absolute_urls(path)?;
    Ok(cf)
}

/// As Module::cpmfile->load: the stream's first document
fn parse(text: &str) -> Result<CpanFile> {
    let doc = crate::meta::yaml_documents(text)?.into_iter().next().unwrap_or(Value::Null);
    let mut cf = CpanFile::default();
    // options gathered as Module::cpmfile's effective_requirements merges them: prereqs, then
    // each feature, a later entry's keys replacing an earlier one's
    let mut options = std::collections::BTreeMap::<String, ModuleOptions>::new();
    cf.prereqs = prereqs(&doc["prereqs"], &mut options)?;
    if let Some(features) = doc["features"].as_object() {
        // sorted by id, as Module::cpmfile keeps them
        let mut ids: Vec<&String> = features.keys().collect();
        ids.sort();
        for id in ids {
            let f = &features[id];
            cf.features.push(Feature { name: id.clone(), description: f["description"].as_str().unwrap_or("").into(), prereqs: prereqs(&f["prereqs"], &mut options)? });
        }
    }
    cf.options = options.into_iter().filter(|(_, o)| *o != ModuleOptions::default()).collect();
    Ok(cf)
}

fn prereqs(v: &Value, options: &mut std::collections::BTreeMap<String, ModuleOptions>) -> Result<Prereqs> {
    let mut p = Prereqs::default();
    for phase in PHASES {
        for rel in RELATIONSHIPS {
            let Some(mods) = v[phase][rel].as_object() else { continue };
            for (m, o) in mods {
                let o = match o {
                    Value::Null => &serde_json::Map::new(),
                    Value::Object(o) => o,
                    _ => bail!("{phase}.{rel}.{m}: expected a mapping of options (version, git, ref, url, dist, mirror, dev)"),
                };
                let s = |k: &str| o.get(k).and_then(Value::as_str).filter(|s| !s.is_empty()).map(String::from);
                let r = s("version").unwrap_or_else(|| "0".into());
                crate::requirements::check_versions(&r).and_then(|()| p.try_add(phase, rel, m, &r)).map_err(|e| anyhow::anyhow!("{phase}.{rel}.{m}: {e}"))?;
                let e = options.entry(m.clone()).or_default();
                for (k, slot) in [("dist", &mut e.dist), ("mirror", &mut e.mirror), ("url", &mut e.url), ("git", &mut e.git), ("ref", &mut e.git_ref)] {
                    if o.contains_key(k) {
                        *slot = s(k);
                    }
                }
                if let Some(d) = o.get("dev") {
                    // YAML's false and null are false, as is perl's "" and "0"
                    e.dev = d.as_str().is_some_and(|d| !["", "0", "false", "False", "FALSE", "null", "Null", "NULL", "~"].contains(&d));
                }
            }
        }
    }
    Ok(p)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prereqs_features_options() {
        let cf = parse(
            "prereqs:
    runtime:
        requires:
            File::pushd: { version: '== 1.014' }
            Plain:
            App::ChangeShebang: { git: 'https://github.com/skaji/change-shebang', ref: '0.05' }
            Cookie::Baker: { dist: KAZEBURO/Cookie-Baker-0.08.tar.gz, mirror: 'http://www.cpan.org/' }
            Try::Tiny: { version: '0.28', url: 'http://backpan.perl.org/authors/id/E/ET/ETHER/Try-Tiny-0.28.tar.gz' }
            Dev::Mod: { dev: 1 }
            NoDev::Mod: { dev: false }
        recommends:
            JSON::XS:
        conflicts:
            Ignored::Rel:
    test:
        requires:
            Test::More: { version: 0.98 }
    bogus:
        requires:
            Ignored::Phase:
features:
    zzz:
        prereqs:
            runtime:
                requires:
                    Z:
    hoge:
        description: Hoge support
        prereqs:
            runtime:
                requires:
                    common::sense: { version: '== 3.75' }
                    File::pushd: { version: '< 2' }
",
        )
        .unwrap();
        let rt = cf.prereqs.get("runtime", "requires").unwrap();
        assert_eq!(rt["File::pushd"], "== 1.014");
        assert_eq!(rt["Plain"], "0");
        assert_eq!(rt["Try::Tiny"], "0.28");
        assert!(!rt.contains_key("common::sense"), "a feature's prereqs only with --feature");
        assert!(cf.prereqs.get("runtime", "recommends").unwrap().contains_key("JSON::XS"));
        assert_eq!(cf.prereqs.get("test", "requires").unwrap()["Test::More"], "0.98");
        assert!(cf.prereqs.get("runtime", "conflicts").is_none() && cf.prereqs.get("bogus", "requires").is_none());
        assert_eq!(cf.features.iter().map(|f| f.name.as_str()).collect::<Vec<_>>(), ["hoge", "zzz"]);
        assert_eq!(cf.features[0].description, "Hoge support");
        let with = cf.prereqs_with(&["hoge".into()]).unwrap();
        let rt = with.get("runtime", "requires").unwrap();
        assert_eq!(rt["common::sense"], "== 3.75");
        assert_eq!(rt["File::pushd"], "== 1.014", "versions merge as Module::cpmfile's merge_version");
        let o = |m: &str| cf.options_for(m).cloned().unwrap_or_default();
        assert_eq!(o("App::ChangeShebang").git.as_deref(), Some("https://github.com/skaji/change-shebang"));
        assert_eq!(o("App::ChangeShebang").git_ref.as_deref(), Some("0.05"));
        assert_eq!(o("Cookie::Baker").dist.as_deref(), Some("KAZEBURO/Cookie-Baker-0.08.tar.gz"));
        assert_eq!(o("Cookie::Baker").mirror.as_deref(), Some("http://www.cpan.org/"));
        assert!(o("Try::Tiny").url.as_deref().unwrap().starts_with("http://backpan.perl.org/"));
        assert!(o("Dev::Mod").dev && !o("NoDev::Mod").dev);
        assert!(cf.options_for("File::pushd").is_none(), "a version alone isn't an option");
        assert!(cf.mirrors.is_empty());
    }

    #[test]
    fn empty_and_errors() {
        let cf = parse("").unwrap();
        assert!(cf.prereqs.map.is_empty() && cf.features.is_empty());
        assert!(parse("prereqs:\n  runtime:\n    requires:\n      Foo: 1.0\n").is_err(), "options must be a mapping");
        assert!(parse("prereqs: [\n").is_err());
        assert!(load(Path::new("/nonexistent/cpm.yml")).is_err());
    }
}
