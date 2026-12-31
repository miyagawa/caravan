//! The copy into `local/` (`caravan install --local`), and the recovery of one that was killed.

use super::*;

/// The artifacts in a rolled-out lib, each with when it was built. A rollout that would write the
/// same list leaves the lib alone.
pub(super) const ROLLOUT_MARK: &str = ".caravan-rollout";

/// The name of the cpanfile local/ is from, so a project's other cpanfile never takes it over
/// unasked
pub(super) const ROLLOUT_OWNER: &str = ".caravan-cpanfile";

/// The only entries of a lib that a rollout replaces. The mark goes last, so a lib half-swapped
/// isn't taken for a finished one.
pub(super) const ROLLOUT_ENTRIES: [&str; 6] = ["lib/perl5", "bin", "man", ".carmel", ROLLOUT_OWNER, ROLLOUT_MARK];

/// Written first into each directory a rollout makes next to the lib; recover_rollouts touches no
/// directory without it.
pub(super) const SCRATCH_MARK: &str = ".caravan-rollout-scratch";

pub(super) fn rollout_mark(archname: &str, arts: &[PathBuf], meta: bool) -> String {
    let mut list: Vec<String> = arts.iter().map(|p| format!("{}\t{}", p.display(), crate::store::artifact_stamp(p))).collect();
    list.sort();
    format!("{archname}{}\n{}\n", if meta { "\tmeta" } else { "" }, list.join("\n"))
}

/// An older caravan's local/, with no `.caravan-cpanfile`, is `cpanfile`'s
pub(super) fn rollout_owner(dir: &Path) -> Option<String> {
    if !dir.join(ROLLOUT_MARK).exists() {
        return None;
    }
    Some(std::fs::read_to_string(dir.join(ROLLOUT_OWNER)).map(|o| o.trim_end().to_string()).unwrap_or_else(|_| "cpanfile".to_string()))
}

pub(super) fn rolled_out_for(p: &crate::project_state::Project, dir: &Path) -> bool {
    rollout_owner(dir).is_some_and(|o| o == p.name)
}

/// A lib a rollout may replace: missing, empty, made by a rollout, or a Perl lib an installer made
/// (Carton, cpanm -L), with only files under lib/perl5/ or in one of its .packlists. Entries next
/// to lib/, bin/, man/ and share/ don't count: swap_rollout leaves them alone.
pub(super) fn check_rollout_target(dir: &Path) -> Result<()> {
    let names: Vec<String> = match std::fs::read_dir(dir) {
        Ok(d) => d.filter_map(|e| e.ok()).map(|e| e.file_name().to_string_lossy().into_owned()).collect(),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => bail!("Can't read {}: {e}\n", dir.display()),
    };
    if dir.join(".carmel").exists() || dir.join(ROLLOUT_MARK).exists() {
        return Ok(());
    }
    let foreign = foreign_files(dir, &names);
    if !foreign.is_empty() {
        let more = if foreign.len() > 3 { ", ..." } else { "" };
        bail!(
            "{} isn't empty and wasn't made by caravan or a Perl installer (it has {}{more}); not replacing it. Move those files out, or remove it\n",
            dir.display(),
            foreign.iter().take(3).cloned().collect::<Vec<_>>().join(", ")
        );
    }
    Ok(())
}

/// `.local.tmp-<pid>` (the new lib) and `.local.old-<pid>` (the old entries, during the swap)
pub(super) fn rollout_scratch(real: &Path, kind: &str) -> PathBuf {
    let name = crate::paths::file_name(real);
    real.with_file_name(format!(".{name}.{kind}-{}", std::process::id()))
}

pub(super) fn make_scratch(dir: &Path, kind: &str) -> Result<()> {
    use anyhow::Context as _;
    if std::fs::symlink_metadata(dir).is_ok() {
        std::fs::remove_dir_all(dir).or_else(|_| std::fs::remove_file(dir)).with_context(|| format!("Can't remove {}", dir.display()))?;
    }
    std::fs::create_dir_all(dir)?;
    std::fs::write(dir.join(SCRATCH_MARK), kind)?;
    Ok(())
}

/// A `.local.old-backup` of the user's, or a link someone put there, is neither restored from nor
/// removed.
pub(super) fn is_scratch(path: &Path, lib: &str, kind: &str) -> bool {
    let Some(n) = path.file_name().and_then(|n| n.to_str()) else { return false };
    let Some(pid) = n.strip_prefix(&format!(".{lib}.{kind}-")) else { return false };
    !pid.is_empty()
        && pid.bytes().all(|b| b.is_ascii_digit())
        && std::fs::symlink_metadata(path).is_ok_and(|m| m.is_dir())
        && std::fs::symlink_metadata(path.join(SCRATCH_MARK)).is_ok_and(|m| m.is_file())
        && std::fs::read_to_string(path.join(SCRATCH_MARK)).is_ok_and(|k| k == kind)
}

/// The caller holds the lock, so none of it is a running rollout's. Old entries mean a swap that
/// didn't finish: they're removed only once every one of them is back in place.
pub(super) fn recover_rollouts(real: &Path) -> Result<()> {
    let (Some(dir), Some(name)) = (real.parent(), real.file_name()) else { return Ok(()) };
    let name = name.to_string_lossy();
    let mut found: Vec<PathBuf> = std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()).collect();
    found.sort();
    for old in found.iter().filter(|p| is_scratch(p, &name, "old")) {
        restore_entries(old, real).map_err(|e| anyhow!("Can't put back what an interrupted install moved out of {}: {e:#}\nIts files are in {}\n", real.display(), old.display()))?;
        let _ = std::fs::remove_dir_all(old);
    }
    for tmp in found.iter().filter(|p| is_scratch(p, &name, "tmp")) {
        let _ = std::fs::remove_dir_all(tmp);
    }
    // a rollout killed while it made its directory left it empty, or with an empty mark
    for kind in ["tmp", "old"] {
        let prefix = format!(".{name}.{kind}-");
        for p in &found {
            let pid = p.file_name().and_then(|n| n.to_str()).and_then(|n| n.strip_prefix(&prefix));
            if pid.is_some_and(|pid| !pid.is_empty() && pid.bytes().all(|b| b.is_ascii_digit())) && std::fs::symlink_metadata(p).is_ok_and(|m| m.is_dir()) {
                let mark = p.join(SCRATCH_MARK);
                let alone = std::fs::read_dir(p).is_ok_and(|d| d.flatten().all(|e| e.file_name() == SCRATCH_MARK));
                if alone && std::fs::symlink_metadata(&mark).is_ok_and(|m| m.is_file() && m.len() == 0) {
                    let _ = std::fs::remove_file(&mark);
                }
                let _ = std::fs::remove_dir(p);
            }
        }
    }
    Ok(())
}

pub(super) fn restore_entries(old: &Path, base: &Path) -> Result<()> {
    use anyhow::Context as _;
    for entry in ROLLOUT_ENTRIES {
        let from = old.join(entry);
        if std::fs::symlink_metadata(&from).is_err() {
            continue;
        }
        let at = base.join(entry);
        if let Ok(m) = std::fs::symlink_metadata(&at) {
            if m.is_dir() { std::fs::remove_dir_all(&at) } else { std::fs::remove_file(&at) }.with_context(|| format!("removing {}", at.display()))?;
        }
        if let Some(d) = at.parent() {
            std::fs::create_dir_all(d)?;
        }
        crate::platform::rename(&from, &at).with_context(|| format!("moving {} to {}", from.display(), at.display()))?;
    }
    Ok(())
}

/// Once the swap is done `old` moves into `tmp`: an `old` that's found later is a swap that didn't
/// finish (recover_rollouts).
pub(super) fn swap_rollout(base: &Path, tmp: &Path, old: &Path) -> Result<()> {
    make_scratch(old, "old")?;
    std::fs::create_dir_all(old.join("lib"))?;
    let mut placed: Vec<&str> = vec![];
    let res = (|| -> Result<()> {
        std::fs::create_dir_all(base.join("lib"))?;
        for e in ROLLOUT_ENTRIES {
            if std::fs::symlink_metadata(base.join(e)).is_ok() {
                crate::platform::rename(base.join(e), old.join(e))?;
            }
        }
        for e in ROLLOUT_ENTRIES {
            if std::fs::symlink_metadata(tmp.join(e)).is_ok() {
                crate::platform::rename(tmp.join(e), base.join(e))?;
                placed.push(e);
            }
        }
        Ok(())
    })();
    if let Err(e) = res {
        for p in placed {
            let _ = crate::platform::rename(base.join(p), tmp.join(p));
        }
        if let Err(back) = restore_entries(old, base) {
            bail!("Can't move the new lib into {}: {e}\nand can't put the old one back: {back:#}\nIts files are in {}; the next install puts them back.\n", base.display(), old.display());
        }
        let _ = std::fs::remove_dir_all(old);
        bail!("Can't move the new lib into {}: {e}\n", base.display());
    }
    if crate::platform::rename(old, tmp.join(".old")).is_err() {
        let _ = std::fs::remove_dir_all(old);
    }
    Ok(())
}

/// The files in bin/ and man/ that the last rollout didn't install. An artifact that's gone since
/// leaves its files unknown, and they're kept.
pub(super) fn kept_files(base: &Path) -> Vec<String> {
    let Ok(mark) = std::fs::read_to_string(base.join(ROLLOUT_MARK)) else { return vec![] };
    let mut known = std::collections::HashSet::new();
    for line in mark.lines().skip(1) {
        let art = Path::new(line.split('\t').next().unwrap_or_default());
        let Some(m) = crate::store::Manifest::load(art) else { continue };
        for (d, to) in [("script", "bin"), ("bin", "bin"), ("libdoc", "man/man3"), ("bindoc", "man/man1")] {
            known.extend(m.files(d).iter().map(|f| format!("{to}/{f}")));
        }
    }
    let mut kept = vec![];
    for d in ["bin", "man"] {
        let files = crate::paths::files_and_links(&base.join(d));
        kept.extend(files.iter().filter_map(|f| f.strip_prefix(base).ok()).map(|r| r.to_string_lossy().into_owned()).filter(|r| !known.contains(r) && !r.ends_with("/.DS_Store")));
    }
    kept
}

pub(super) fn lib_files(dir: &Path, names: &[String]) -> Vec<String> {
    fn walk(d: &Path, rel: &str, out: &mut Vec<String>) {
        let Ok(rd) = std::fs::read_dir(d) else {
            out.push(rel.to_string());
            return;
        };
        let mut entries: Vec<_> = rd.filter_map(|e| e.ok()).collect();
        entries.sort_by_key(|e| e.file_name());
        for e in entries {
            let name = e.file_name().to_string_lossy().into_owned();
            let r = format!("{rel}/{name}");
            if e.file_type().is_ok_and(|t| t.is_dir()) {
                walk(&e.path(), &r, out);
            } else if name != ".DS_Store" {
                out.push(r);
            }
        }
    }
    let mut files = vec![];
    let mut names = names.to_vec();
    names.sort();
    for n in &names {
        let p = dir.join(n);
        let is_dir = std::fs::symlink_metadata(&p).is_ok_and(|m| m.is_dir());
        match n.as_str() {
            ".DS_Store" => {}
            "lib" | "bin" | "man" | "share" => {
                if is_dir {
                    walk(&p, n, &mut files)
                } else {
                    files.push(n.clone())
                }
            }
            _ => {}
        }
    }
    files
}

pub(super) fn foreign_files(dir: &Path, names: &[String]) -> Vec<String> {
    let mut files = lib_files(dir, names);
    if files.is_empty() {
        return files;
    }
    // what the .packlists list, by every path suffix: a moved project's lib still matches
    let mut listed = std::collections::HashSet::new();
    for pl in crate::libs::packlists(&dir.join("lib/perl5")) {
        for path in crate::libs::read_packlist(&pl) {
            let path = path.to_string_lossy();
            for (i, _) in path.match_indices('/') {
                listed.insert(path[i + 1..].to_string());
            }
        }
    }
    files.retain(|f| !(f.starts_with("lib/perl5/") || listed.contains(f)));
    files
}

impl App {
    pub(super) fn report_copied(&self) {
        if let Some((into, done)) = self.state.copied.borrow_mut().take() {
            crate::event::report(&crate::event::Event::RolledOut { into: &into, dists: &done, lines: crate::event::RolloutLines::Count });
        }
    }

    pub(super) fn check_rollout_owner(&self, base: &Path) -> Result<Option<String>> {
        let p = self.ctx.project();
        if let Some(o) = rollout_owner(base)
            && o != p.name
        {
            bail!("{} holds the modules copied from {o}; not replacing them with {}'s. A project has one local/: remove it first to give it to {}.\n", base.display(), p.name, p.name);
        }
        Ok(Some(p.name.clone()))
    }

    pub(super) fn rollout_into(&self, base: PathBuf, arts: &[PathBuf], force: bool) -> Result<()> {
        // cpanm's install records: Carton drops every dist without one, so a project can go back to
        // `carton install` over this local/
        let mark = rollout_mark(&self.perl().archname, arts, true);
        let owner = self.check_rollout_owner(&base)?;
        // built next to it and swapped in with renames, so local/ never has a half-written lib/perl5
        // (Carmel #67); next to a link's target, so the renames stay on its file system
        let real = std::fs::canonicalize(&base).or_else(|_| std::path::absolute(&base)).unwrap_or_else(|_| base.clone());
        // without the lock nothing is swept: what's next to the lib may be a running rollout's
        if let Some(d) = real.parent() {
            std::fs::create_dir_all(d).map_err(|e| anyhow!("Can't make {}: {e}", d.display()))?;
        }
        let lock = real.parent().and_then(|d| crate::atomic::FileLock::take_dir(d).ok());
        if lock.is_some() {
            recover_rollouts(&real)?;
        }
        if !force && std::fs::read_to_string(base.join(ROLLOUT_MARK)).is_ok_and(|m| m == mark) {
            return Ok(());
        }
        check_rollout_target(&base)?;
        let tmp = rollout_scratch(&real, "tmp");
        make_scratch(&tmp, "tmp")?;
        let archname = self.perl().archname.clone();
        use crate::event::RolloutLines;
        let lines = if crate::event::verbose_steps() { RolloutLines::Each } else { RolloutLines::Count };
        // as Carmel's rollout: ExtUtils::Install from each artifact, no packlists
        let layout = crate::store::Layout::base(&tmp, &archname);
        let jobs: Vec<crate::store::Rollout> = arts
            .iter()
            .map(|p| crate::store::Rollout { dir: p.clone(), packlist: None, meta: Some(layout.arch.join(".meta").join(p.file_name().unwrap_or_default())), meta_only: false })
            .collect();
        let results = crate::store::rollout_all(&self.perl().path, &jobs, &layout, &self.ctx.settings);
        let mut done = vec![];
        for (p, r) in arts.iter().zip(results) {
            match r {
                Ok(files) => {
                    let name = crate::paths::file_name(p);
                    done.push((name, files.iter().map(|f| f.strip_prefix(&tmp).unwrap_or(f).to_path_buf()).collect()));
                }
                Err(e) => {
                    if lines == RolloutLines::Each {
                        crate::event::report(&crate::event::Event::RolledOut { into: &base, dists: &done, lines });
                    }
                    let _ = std::fs::remove_dir_all(&tmp);
                    bail!("installing {}: {e:#}", p.display());
                }
            }
        }
        // not marked done, or the next install would keep it
        if done.iter().all(|(_, files)| files.is_empty()) && arts.iter().any(|p| crate::store::Manifest::installs_files(p)) {
            let _ = std::fs::remove_dir_all(&tmp);
            bail!("installing the artifacts into {} installed nothing", base.display());
        }
        std::fs::create_dir_all(&tmp)?;
        std::fs::write(tmp.join(ROLLOUT_MARK), &mark)?;
        if let Some(o) = &owner {
            std::fs::write(tmp.join(ROLLOUT_OWNER), format!("{o}\n"))?;
        }
        if lines == RolloutLines::Count {
            *self.state.copied.borrow_mut() = Some((base.clone(), done));
        } else {
            crate::event::report(&crate::event::Event::RolledOut { into: &base, dists: &done, lines });
        }
        // files no artifact installed are kept (Carton #248), and stay in `base` until the swap, so a
        // swap that fails leaves them there
        let swapped = (|| -> Result<()> {
            for rel in kept_files(&base) {
                let (from, to) = (base.join(&rel), tmp.join(&rel));
                if std::fs::symlink_metadata(&to).is_err() {
                    if let Some(d) = to.parent() {
                        std::fs::create_dir_all(d)?;
                    }
                    if std::fs::hard_link(&from, &to).is_err() {
                        match std::fs::read_link(&from) {
                            Ok(target) => crate::platform::symlink(target, &to)?,
                            Err(_) => drop(std::fs::copy(&from, &to)?),
                        }
                    }
                }
            }
            swap_rollout(&base, &tmp, &rollout_scratch(&real, "old"))
        })();
        let _ = std::fs::remove_dir_all(&tmp);
        swapped
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rollout_target() {
        let tmp = crate::testutil::TempDir::new("rollout-target");
        let w = |p: &str, s: &str| {
            let p = tmp.join(p);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, s).unwrap();
        };
        assert!(check_rollout_target(&tmp).is_ok(), "missing");
        std::fs::create_dir_all(tmp.join("lib/perl5")).unwrap();
        assert!(check_rollout_target(&tmp).is_ok(), "empty directories");
        w("lib/perl5/Foo.pm", "");
        w("lib/perl5/darwin/auto/Foo/.packlist", "/old/local/bin/foo\n/old/local/man/man3/Foo.3pm type=file\n");
        w("bin/foo", "");
        w("man/man3/Foo.3pm", "");
        w(".DS_Store", "");
        assert!(check_rollout_target(&tmp).is_ok(), "{:?}", check_rollout_target(&tmp));
        w("bin/mine", "");
        let e = check_rollout_target(&tmp).unwrap_err().to_string();
        assert!(e.contains("bin/mine") && !e.contains("bin/foo"), "{e}");
        std::fs::remove_file(tmp.join("bin/mine")).unwrap();
        w("lib/Project.pm", "");
        assert!(check_rollout_target(&tmp).unwrap_err().to_string().contains("lib/Project.pm"));
        w(".caravan-rollout", "");
        assert!(check_rollout_target(&tmp).is_ok(), "made by a rollout");
        std::fs::remove_file(tmp.join(".caravan-rollout")).unwrap();
        std::fs::remove_file(tmp.join("lib/Project.pm")).unwrap();
        w("README", "");
        w("cache/modules/02packages.details.txt", "");
        assert!(check_rollout_target(&tmp).is_ok(), "{:?}", check_rollout_target(&tmp));
        w("share/mine", "");
        assert!(check_rollout_target(&tmp).unwrap_err().to_string().contains("share/mine"));
    }
}
