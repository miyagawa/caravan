//! What an install writes into the project: the snapshot, env.json and Caravan/Setup.pm.

use super::*;

/// Staged until nothing else can fail. The order is the rename order: cpanfile.snapshot.sha256,
/// cpanfile.snapshot, then Caravan/Setup.pm and env.json, which records the snapshot's hash, so a
/// publish cut short between two renames shows.
#[derive(Default)]
pub(super) struct Publication {
    files: Vec<(PathBuf, Vec<u8>)>,
    /// written through a symbolic link: a project may keep the snapshot in a shared directory
    through_links: Vec<PathBuf>,
}

impl Publication {
    pub(super) fn add(&mut self, path: PathBuf, bytes: impl Into<Vec<u8>>) {
        self.files.retain(|(p, _)| *p != path);
        self.files.push((path, bytes.into()));
    }

    pub(super) fn get(&self, path: &Path) -> Option<&[u8]> {
        self.files.iter().find(|(p, _)| p == path).map(|(_, b)| b.as_slice())
    }

    pub(super) fn publish(&self) -> Result<()> {
        for d in self.files.iter().filter_map(|(p, _)| p.parent()).filter(|d| !d.as_os_str().is_empty()) {
            std::fs::create_dir_all(d)?;
        }
        let files: Vec<(&Path, &[u8])> = self.files.iter().map(|(p, b)| (p.as_path(), b.as_slice())).collect();
        let through: Vec<&Path> = self.through_links.iter().map(PathBuf::as_path).collect();
        crate::atomic::publish(&files, &through, true)?;
        Ok(())
    }
}

/// `perl -I.caravan -MCaravan::Setup script.pl` gives a perl the project's modules as `caravan
/// exec` does, with no caravan and no JSON parser at run time.
fn setup_pm_text(inc: &[String], hide: &[&str], version: &str) -> String {
    let q = |s: &str| format!("'{}'", s.replace('\\', "\\\\").replace('\'', "\\'"));
    let list = |v: &mut dyn Iterator<Item = &str>| v.map(|s| format!("    {},\n", q(s))).collect::<String>();
    // $] for the perl it was built with: 5.34.1 -> 5.034001
    let numeric = {
        let p: Vec<u32> = version.split('.').filter_map(|x| x.parse().ok()).collect();
        match p.as_slice() {
            [a, b, c, ..] => format!("{a}.{b:03}{c:03}"),
            _ => String::new(),
        }
    };
    let check = if numeric.is_empty() {
        String::new()
    } else {
        format!(
            "warn \"! This project was installed for perl {version}, but this is perl \", sprintf('%vd', $^V), \" ($^X); run `caravan install` to build its modules for this perl.\\n\"\n    if $] != {numeric};\n"
        )
    };
    format!(
        "package Caravan::Setup;\n\
# Written by `caravan install`. `perl -I.caravan -MCaravan::Setup script.pl` (or `use Caravan::Setup;` with\n\
# -I.caravan) gives this perl the project's modules as `caravan exec` does: the artifacts' directories\n\
# first on @INC, and site_perl, where global installs live, taken off. The project's scripts\n\
# (PATH) are still `caravan exec`'s job. Machine-specific: .caravan/ isn't committed.\n\
use strict;\n\
my @inc = (\n{}\
);\n\
my %hide = map {{ $_ => 1 }} (\n{}\
);\n\
my %seen;\n\
@INC = grep {{ ref || (!$hide{{$_}} && !$seen{{$_}}++) }} @inc, @INC;\n\
{check}\
1;\n",
        list(&mut inc.iter().map(|s| s.as_str())),
        list(&mut hide.iter().copied()),
    )
}

pub(super) fn snapshot_dist_keys(s: Option<&Snapshot>) -> Vec<(String, Option<String>)> {
    s.map(|s| s.dists.iter().map(|d| (d.name.clone(), d.git.as_ref().map(|g| g.rev.clone()))).collect()).unwrap_or_default()
}

pub(super) fn dist_changes(old: &[(String, Option<String>)], new: &[(String, Option<String>)], direct: &HashSet<String>) -> Vec<crate::event::Change> {
    let split = split_distvname;
    let olds: HashSet<&(String, Option<String>)> = old.iter().collect();
    let news: HashSet<&(String, Option<String>)> = new.iter().collect();
    let mut by_name: BTreeMap<String, crate::event::Change> = BTreeMap::new();
    for (d, is_old) in old.iter().filter(|d| !news.contains(d)).map(|d| (d, true)).chain(new.iter().filter(|d| !olds.contains(d)).map(|d| (d, false))) {
        let (dist, commit) = d;
        let (name, v) = split(dist);
        let c = by_name.entry(name.clone()).or_insert_with(|| crate::event::Change { name, old: None, new: None, direct: false, old_commit: None, new_commit: None, feature: None });
        let v = v.unwrap_or_default();
        if is_old {
            c.old = Some(v);
            c.old_commit = commit.clone();
        } else {
            c.new = Some(v);
            c.new_commit = commit.clone();
        }
        c.direct |= direct.contains(dist);
    }
    by_name.into_values().collect()
}

impl App {
    pub(super) fn stage_snapshot(&self, artifacts: &[&Artifact], publication: &mut Publication) -> Result<Snapshot> {
        check_one_release_each(artifacts, self.core())?;
        let mut snap = Snapshot::new();
        for a in artifacts {
            snap.add(SnapshotDist {
                name: a.distname(),
                pathname: a.pathname().to_string(),
                provides: a.provides().clone(),
                requirements: a.requirements().map,
                git: self.snapshot_git_source(a),
            });
        }
        let mut kept = self.keep_core_pins(&mut snap);
        kept.extend(self.keep_other_platform_pins(&mut snap));
        kept.extend(self.keep_test_orphans(&mut snap));
        check_kept_one_release_each(&snap)?;
        // the snapshot as it's written, the pins it keeps from the old one included
        if let Some(min) = self.min_perl() {
            let too_new: Vec<TooNew> = snap.dists.iter().filter_map(|d| self.snapshot_dist_too_new(d, &min)).collect();
            if !too_new.is_empty() {
                bail!("cpanfile.snapshot isn't written: {}", perl_too_new_error(&min, &too_new));
            }
        }
        self.stage_integrity(artifacts, &kept, publication)?;
        publication.add(self.snapshot_path(), snap.emit());
        publication.through_links.push(self.snapshot_path());
        Ok(snap)
    }

    /// Staged after the snapshot, whose hash env.json records
    pub(super) fn stage_env(&self, artifacts: &[&Artifact], publication: &mut Publication) -> Result<()> {
        let inc: Vec<String> = artifacts.iter().flat_map(|a| a.nonempty_libs()).map(|p| p.display().to_string()).collect();
        let path: Vec<String> = artifacts.iter().flat_map(|a| a.nonempty_paths()).map(|p| p.display().to_string()).collect();
        // two dists with the same file: the first one's is loaded (Carton #293); said when @INC
        // changes, not at every install
        let last_inc = crate::project_state::read_env(&self.ctx).map(|e| e["inc"].clone());
        if last_inc.as_ref().and_then(|v| v.as_array()).is_none_or(|v| v.iter().filter_map(|s| s.as_str()).ne(inc.iter().map(String::as_str))) {
            let dirs: Vec<&Path> = artifacts.iter().map(|a| a.path.as_path()).collect();
            let manifests: Vec<crate::store::Manifest> = dirs.iter().map(|d| crate::store::Manifest::load(d).unwrap_or_default()).collect();
            crate::store::warn_clashes(&dirs, &manifests, false);
        }
        let perl = self.perl();
        let hide = perl.hidden_inc(self.core_names());
        let hide: Vec<&str> = hide.iter().map(String::as_str).collect();
        // `requires` lets exec and run pick the same perl without evaluating the cpanfile
        let built_with = serde_json::json!({"path": perl.path.display().to_string(), "version": perl.cfg("version"), "archname": perl.archname, "requires": self.cpanfile()?.requires_perl()});
        let (features, features_from) = self.selected_features_from()?;
        let inputs = crate::project_state::inputs_with(&self.ctx, publication.get(&self.snapshot_path()));
        let pp = self.ctx.pure_perl();
        let json = serde_json::json!({"version": crate::project_state::ENV_VERSION, "inc": inc, "path": path, "base": cwd().display().to_string(), "hide_inc": hide, "perl": built_with, "features": features, "features_from": features_from, "pure_perl": pp.on, "pure_perl_from": pp.from, "lock_test_deps": self.ctx.lock_test_deps(), "inputs": inputs});
        let state = self.ctx.project().state;
        // env.json last: what `caravan exec` reads, so the install is visible only when complete
        publication.add(state.join("Caravan/Setup.pm"), setup_pm_text(&inc, &hide, perl.cfg("version")));
        publication.add(state.join("env.json"), json.to_string());
        Ok(())
    }
}
