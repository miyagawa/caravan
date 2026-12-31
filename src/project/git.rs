//! The commits a cpanfile's git sources build.

use super::*;

#[derive(Default)]
pub(super) enum GitRefresh {
    #[default]
    None,
    All,
    /// modules named, and the snapshot dists that provide them
    Named(HashSet<String>),
}

#[derive(Default)]
pub(super) struct GitState {
    /// the commit each one builds, shared with the Pickers
    pub(super) revs: crate::resolve::picker::GitRevs,
    pub(super) refresh: RefCell<GitRefresh>,
    /// the ones whose repository was asked this run (`git_key`)
    asked: RefCell<HashSet<String>>,
    unindexed: OnceLock<Vec<SnapshotDist>>,
}

impl App {
    pub(super) fn snapshot_git(&self, module: &str) -> Option<&SnapshotDist> {
        self.snapshot_unindexed(module).filter(|d| d.git.is_some())
    }

    /// The snapshot's dist with no PAUSE path (from git or a url) that provides `module`
    fn snapshot_unindexed(&self, module: &str) -> Option<&SnapshotDist> {
        let dists = self.state.git.unindexed.get_or_init(|| self.snapshot().ok().flatten().map(|s| s.dists.into_iter().filter(|d| d.pathname.is_empty()).collect()).unwrap_or_default());
        dists.iter().find(|d| d.provides.contains_key(module))
    }

    fn git_refreshes(&self, module: &str) -> bool {
        match &*self.state.git.refresh.borrow() {
            GitRefresh::None => false,
            GitRefresh::All => true,
            GitRefresh::Named(names) => names.contains(module) || self.snapshot_git(module).is_some_and(|d| names.contains(&d.name)),
        }
    }

    /// The commit a cpanfile git source builds, as far as it's known without asking its repository
    pub(super) fn git_rev_known(&self, module: &str, url: &str, git_ref: Option<&str>) -> Option<String> {
        let key = crate::resolve::picker::git_key(url, git_ref);
        if let Some(c) = self.state.git.revs.lock().unwrap().get(&key) {
            return Some(c.clone());
        }
        let c = match git_ref.filter(|r| crate::snapshot::is_commit_id(r)) {
            Some(r) => r.to_ascii_lowercase(),
            None if self.git_refreshes(module) => return None,
            None => {
                let g = self.snapshot_git(module)?.git.as_ref()?;
                if g.url != crate::log::mask_uri_passwords(url) || g.git_ref.as_deref() != git_ref {
                    return None;
                }
                g.rev.clone()
            }
        };
        self.state.git.revs.lock().unwrap().insert(key, c.clone());
        Some(c)
    }

    /// `git ls-remote` clones nothing, so a commit that's built already is used as it is. A ref it
    /// can't name (an abbreviated commit ID) or a repository it can't reach is left to the clone.
    /// With `--frozen`, a snapshot with no commit (an older caravan's) builds what the ref names now.
    pub(super) fn resolve_git_pins(&self) -> Result<()> {
        let Ok(cf) = self.cpanfile() else { return Ok(()) };
        for (m, o) in &cf.options {
            let Some(url) = &o.git else { continue };
            let git_ref = o.git_ref.as_deref();
            let key = crate::resolve::picker::git_key(url, git_ref);
            let refresh = self.git_refreshes(m);
            if git_ref.is_some_and(crate::snapshot::is_commit_id) || self.state.git.asked.borrow().contains(&key) || (!refresh && self.git_rev_known(m, url, git_ref).is_some()) {
                continue;
            }
            self.state.git.asked.borrow_mut().insert(key.clone());
            let shown = crate::log::redact_uri(url);
            let what = git_ref.map(|r| format!("'{r}'")).unwrap_or_else(|| "the default branch".into());
            let recorded = self.snapshot_git(m).and_then(|d| d.git.clone());
            let same_source = recorded.as_ref().is_some_and(|g| g.url == shown && g.git_ref.as_deref() == git_ref);
            if self.state.frozen.get() {
                match &recorded {
                    Some(g) if !same_source => bail!(
                        "cpanfile.snapshot has {m} from {}{} at {}, and the cpanfile asks for {shown}{}. --frozen builds only what the snapshot records: run `caravan install` to update it\n",
                        g.url,
                        g.git_ref.as_deref().map(|r| format!(" '{r}'")).unwrap_or_default(),
                        crate::event::short_commit(&g.rev),
                        git_ref.map(|r| format!(" '{r}'")).unwrap_or_default(),
                    ),
                    None if self.snapshot_unindexed(m).is_some() => eprintln!("! cpanfile.snapshot records no commit for {m} ({shown}), as an older caravan wrote it: building the commit {what} names now. Run `caravan install` to record it."),
                    _ => {}
                }
            }
            match crate::engine::git_ls_remote(url, git_ref) {
                Ok(Some(c)) => {
                    if refresh && same_source {
                        let was = recorded.as_ref().map(|g| g.rev.as_str()).unwrap_or_default();
                        if was == c {
                            crate::event::say(&format!("{m} is up to date: {what} of {shown} is still at {}", crate::event::short_commit(&c)));
                        } else {
                            crate::event::say(&format!("{m}: {what} of {shown} is at {} now (was {})", crate::event::short_commit(&c), crate::event::short_commit(was)));
                        }
                    }
                    self.state.git.revs.lock().unwrap().insert(key, c);
                }
                Ok(None) => {}
                Err(e) => {
                    if refresh {
                        eprintln!("! Couldn't ask {shown} which commit {what} names: {e}");
                    }
                }
            }
        }
        Ok(())
    }

    /// None for a build an older caravan made, which didn't record its commit.
    pub(super) fn snapshot_git_source(&self, a: &Artifact) -> Option<crate::snapshot::GitSource> {
        let (url, built_ref) = a.git()?;
        let rev = a.git_rev()?.to_string();
        // the ref of the cpanfile's source for it: one build serves every ref naming its commit
        let cf = self.cpanfile().ok();
        let git_ref = match cf.as_ref().and_then(|cf| cf.options.iter().find(|(m, o)| o.git.as_deref() == Some(url) && a.provides_pkg(m))) {
            Some((_, o)) => o.git_ref.clone(),
            None => built_ref.map(str::to_string),
        };
        Some(crate::snapshot::GitSource { url: crate::log::mask_uri_passwords(url), git_ref, rev })
    }
}
