//! Which of the cpanfile's features a project installs, and the note on what it recommends.

use super::*;

/// Which cpanfile features a main CLI command installs
#[derive(Clone, Default)]
pub enum FeatureChoice {
    /// caravan update, add, run...: what the last install chose, when it was chosen explicitly;
    /// otherwise what it inherited, as it reads now (`Default`)
    #[default]
    Keep,
    /// a plain caravan install: caravan.toml's `features`, else none
    Default,
    /// caravan install --feature NAME (repeated) / --no-features
    Explicit(Vec<String>),
    /// caravan install --all-features
    All,
}

/// Where a feature selection came from, as env.json's `features_from` records it: chosen on
/// the command line ("explicit"), or inherited ("CARAVAN_FEATURES", "caravan.toml", or "default":
/// none). An inherited one follows them when they change; an explicit one stays until the
/// next caravan install chooses again.
pub(crate) const FEATURES_EXPLICIT: &str = "explicit";

/// The first of `want` that isn't in `names`, as an error names it, with the ones there are
fn unknown_feature(want: &[String], names: &[String]) -> Option<String> {
    let bad = want.iter().find(|w| !names.contains(w))?;
    let list = if names.is_empty() { String::new() } else { format!(" (its features: {})", names.join(", ")) };
    Some(format!("'{bad}'{list}"))
}

/// The features a project inherits (`Ctx::inherited_features`), each one the cpanfile's
fn default_features(ctx: &Ctx, names: &[String]) -> Result<(Vec<String>, &'static str, String)> {
    let (want, Some(at)) = ctx.inherited_features() else {
        return Ok((vec![], "default", "default".into()));
    };
    if let Some(bad) = unknown_feature(&want, names) {
        bail!("{at}: the cpanfile has no feature {bad}\n");
    }
    Ok((want, if at == "CARAVAN_FEATURES" { "CARAVAN_FEATURES" } else { "caravan.toml" }, at))
}

/// The features env.json records and whether they were chosen explicitly; an env.json from
/// before `features_from` counts a selection as explicit, unless it's empty (the default)
pub(crate) fn recorded_features(env: &serde_json::Value) -> (Vec<String>, bool) {
    let list: Vec<String> = env["features"].as_array().map(|a| a.iter().filter_map(|v| v.as_str().map(String::from)).collect()).unwrap_or_default();
    let explicit = match env["features_from"].as_str() {
        Some(f) => f == FEATURES_EXPLICIT,
        None => !list.is_empty(),
    };
    (list, explicit)
}

/// The line naming the modules of the cpanfile's `recommends` and `suggests` an install skipped
fn optional_note(recommends: &BTreeSet<&str>, suggests: &BTreeSet<&str>) -> Option<String> {
    let rels: Vec<(&str, &BTreeSet<&str>)> = [("recommends", recommends), ("suggests", suggests)].into_iter().filter(|(_, m)| !m.is_empty()).collect();
    if rels.is_empty() {
        return None;
    }
    let named: Vec<String> = rels.iter().map(|(rel, m)| format!("{rel} {}", m.iter().copied().collect::<Vec<_>>().join(", "))).collect();
    let lines: Vec<String> = rels.iter().map(|(rel, _)| format!("`{rel}`")).collect();
    Some(format!("Skipped the cpanfile's {}. {}", named.join("; "), optional_advice(&lines.join(" and "))))
}

/// How to have caravan install take what a cpanfile's `recommends` or `suggests` lines name
pub(crate) fn optional_advice(lines: &str) -> String {
    format!("To install them, change the {lines} lines to `requires`, inside a cpanfile `feature` if they're optional")
}

impl App {
    /// the main CLI: the cpanfile features installed (on @INC, in local/), as uv
    /// installs extras: caravan.toml's `features`, else none, unless asked for. `caravan install
    /// --feature NAME` / `--all-features` / `--no-features` choose them; the other commands
    /// keep what the last install chose explicitly (.caravan/env.json), and follow caravan.toml
    /// when the last install inherited them (`FeatureChoice`).
    pub(super) fn selected_features(&self) -> Result<Vec<String>> {
        Ok(self.selected_features_from()?.0)
    }

    /// The cpanfile's other features: pinned, and not on @INC
    pub(super) fn unselected_features(&self) -> Result<Vec<String>> {
        let chosen = self.selected_features()?;
        Ok(self.cpanfile()?.features.iter().map(|f| f.name.clone()).filter(|n| !chosen.contains(n)).collect())
    }

    /// `selected_features`, and env.json's `features_from` for them
    pub(super) fn selected_features_from(&self) -> Result<(Vec<String>, &'static str)> {
        if let Some(f) = self.ctx.features.get() {
            return Ok(f.clone());
        }
        let names: Vec<String> = self.cpanfile()?.features.iter().map(|f| f.name.clone()).collect();
        let (chosen, from, why) = match &self.ctx.opts.features {
            FeatureChoice::All => (names, FEATURES_EXPLICIT, "--all-features".to_string()),
            FeatureChoice::Explicit(want) => {
                if let Some(bad) = unknown_feature(want, &names) {
                    bail!("The cpanfile has no feature {bad}\n");
                }
                (want.clone(), FEATURES_EXPLICIT, if want.is_empty() { "--no-features" } else { "--feature" }.to_string())
            }
            FeatureChoice::Default => default_features(&self.ctx, &names)?,
            FeatureChoice::Keep => {
                let env = std::fs::read_to_string(self.ctx.project().env_json()).ok().and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok());
                match env.as_ref().map(recorded_features) {
                    Some((last, true)) => (last.into_iter().filter(|n| names.contains(n)).collect(), FEATURES_EXPLICIT, "chosen by an earlier caravan install, in env.json".to_string()),
                    _ => default_features(&self.ctx, &names)?,
                }
            }
        };
        crate::trace::mark(|| format!("setting install.features = [{}] ({why})", chosen.join(", ")));
        Ok(self.ctx.features.get_or_init(|| (chosen, from)).clone())
    }

    /// `caravan install`'s note after its summary: the modules the cpanfile's `recommends` and
    /// `suggests` lines name, which an install skips, for its phases and the features
    /// selected. Not one the cpanfile requires too, or that a dependency brought in or this
    /// perl's core has at the version asked. What the dependencies recommend isn't said.
    pub(super) fn note_optional(&self) -> Result<()> {
        if crate::event::errors_only() {
            return Ok(());
        }
        let prereqs = self.cpanfile()?.prereqs_with(&self.selected_features()?)?;
        const PHASES: [&str; 3] = ["runtime", "test", "develop"];
        let required = |m: &str| PHASES.iter().any(|p| prereqs.get(p, "requires").is_some_and(|r| r.contains_key(m)));
        let repo = self.repo();
        let on_inc = self.state.on_inc.borrow();
        let installed: Vec<&Artifact> = on_inc.iter().filter_map(|p| repo.by_path(p)).collect();
        let there = |m: &str, want: &str| {
            let fits = |v: &str| Requirement::parse(want).is_ok_and(|r| r.accepts_str(crate::version::or_zero(v)));
            // a dist on @INC hides core's
            match installed.iter().find(|a| a.provides_pkg(m)) {
                Some(a) => fits(&a.version_str_for(m)),
                None => self.running_core().get(m).is_some_and(|v| fits(v)),
            }
        };
        let skipped = |rel: &str| -> BTreeSet<&str> {
            let named = PHASES.iter().filter_map(|p| prereqs.get(p, rel)).flatten();
            named.filter(|(m, want)| *m != "perl" && !required(m) && !there(m, want)).map(|(m, _)| m.as_str()).collect()
        };
        if let Some(note) = optional_note(&skipped("recommends"), &skipped("suggests")) {
            crate::event::say(&note);
        }
        Ok(())
    }

    /// The main CLI's install summary: a dist added or changed in the snapshot only for a
    /// cpanfile feature the install didn't select (so not on @INC) says which, as
    /// `+ Cpanel-JSON-XS 4.86 (feature json, not selected)`
    pub(super) fn mark_unselected_features(&self, graph: &ResolvedGraph, changes: &mut [crate::event::Change]) -> Result<()> {
        let left_out = self.unselected_features()?;
        if left_out.is_empty() || changes.is_empty() {
            return Ok(());
        }
        let on_inc: HashSet<PathBuf> = self.runtime_set(graph)?.into_iter().collect();
        for f in &left_out {
            let others: Vec<String> = left_out.iter().filter(|n| *n != f).cloned().collect();
            let reqs = self.requirements_without(&[], &others)?;
            for p in graph.runtime_closure(|m| reqs.map.contains_key(m)).into_iter().filter(|p| !on_inc.contains(p)) {
                let Some(file) = p.file_name().map(|n| n.to_string_lossy().into_owned()) else { continue };
                let (name, _) = split_distvname(&file);
                if let Some(c) = changes.iter_mut().find(|c| c.name == name && c.new.is_some() && c.feature.is_none()) {
                    c.feature = Some(f.clone());
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn optional_notes() {
        let set = |m: &[&'static str]| m.iter().copied().collect::<BTreeSet<&str>>();
        assert_eq!(super::optional_note(&set(&[]), &set(&[])), None);
        assert_eq!(
            super::optional_note(&set(&["B", "A"]), &set(&[])).unwrap(),
            "Skipped the cpanfile's recommends A, B. To install them, change the `recommends` lines to `requires`, inside a cpanfile `feature` if they're optional"
        );
        assert_eq!(
            super::optional_note(&set(&["A"]), &set(&["C"])).unwrap(),
            "Skipped the cpanfile's recommends A; suggests C. To install them, change the `recommends` and `suggests` lines to `requires`, inside a cpanfile `feature` if they're optional"
        );
    }
}
