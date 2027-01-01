//! The copy into `local/` (`caravan install --local`): which lib a rollout may take over, its
//! marks, the atomic swap of the new tree into place, and the recovery of one that was killed.

use super::*;

/// Written into a rolled-out lib: the artifacts in it, each with when it was built
/// (`store::artifact_stamp`: a build made again at the same path is another one).
/// A rollout that would write the same list leaves the lib alone; the file also marks the
/// lib as made by a rollout.
pub(super) const ROLLOUT_MARK: &str = ".caravan-rollout";

/// Written into the local/ the main CLI rolls out: the name of the cpanfile it's
/// from, so a project's other cpanfile never takes it over unasked
pub(super) const ROLLOUT_OWNER: &str = ".caravan-cpanfile";

/// What a rollout puts in a lib, the only entries of it that a rollout replaces: anything
/// else (a vendor/cache next to Carton's --path vendor, a notes.txt, a lib/App.pm) is left
/// where it is. The mark goes last, so a lib half-swapped isn't taken for a finished one.
pub(super) const ROLLOUT_ENTRIES: [&str; 6] = ["lib/perl5", "bin", "man", ".carmel", ROLLOUT_OWNER, ROLLOUT_MARK];

/// The file a rollout writes first into each directory it makes next to the lib (its
/// content: "tmp" or "old"). recover_rollouts touches no directory without it.
pub(super) const SCRATCH_MARK: &str = ".caravan-rollout-scratch";

/// What a rollout of `arts` for this perl writes as its mark; `meta`: with the install
/// records (a lib rolled out without them is rolled out again)
pub(super) fn rollout_mark(archname: &str, arts: &[PathBuf], meta: bool) -> String {
    let mut list: Vec<String> = arts.iter().map(|p| format!("{}\t{}", p.display(), crate::store::artifact_stamp(p))).collect();
    list.sort();
    format!("{archname}{}\n{}\n", if meta { "\tmeta" } else { "" }, list.join("\n"))
}

/// Which of the project's cpanfiles rolled out the local/ in `dir`, if the main CLI's rollout
/// did: the one `.caravan-cpanfile` names; an older caravan's, with none, is `cpanfile`'s
pub(super) fn rollout_owner(dir: &Path) -> Option<String> {
    if !dir.join(ROLLOUT_MARK).exists() {
        return None;
    }
    Some(std::fs::read_to_string(dir.join(ROLLOUT_OWNER)).map(|o| o.trim_end().to_string()).unwrap_or_else(|_| "cpanfile".to_string()))
}

/// Whether `dir` is the local/ rolled out from this cpanfile: `caravan install` keeps it in
/// sync, and `caravan exec` loads from it first
pub(super) fn rolled_out_for(p: &crate::project_state::Project, dir: &Path) -> bool {
    rollout_owner(dir).is_some_and(|o| o == p.name)
}

/// A lib a rollout may replace, checked in rollout_into for every caller (Carton's --path
/// included) and before a command writes its lock files: missing, empty (empty
/// directories only), or made by a rollout (`.caravan-rollout`, or `.carmel` from Carmel or an
/// older caravan), or a Perl lib an installer made (what Carton and cpanm -L leave, so a
/// project's local/ from Carton or cpanm is taken over): in lib/, bin/, man/ and share/,
/// only files under lib/perl5/ or listed in one of its .packlists. Another file there, such
/// as a lib/Project.pm or a bin/mine, says the directory isn't a lib, and it isn't taken
/// over. Entries next to those (a notes.txt, the vendor/cache of Carton's --path vendor) are
/// never the rollout's and don't count: swap_rollout leaves them alone. The lib is the
/// project's local/, which is its to replace.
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

/// A directory next to the lib `real` for a rollout's work: `.local.tmp-<pid>` (the new lib)
/// and `.local.old-<pid>` (the old entries, during the swap) for local/
pub(super) fn rollout_scratch(real: &Path, kind: &str) -> PathBuf {
    let name = real.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    real.with_file_name(format!(".{name}.{kind}-{}", std::process::id()))
}

/// Make the scratch directory `dir` anew, with its mark
pub(super) fn make_scratch(dir: &Path, kind: &str) -> Result<()> {
    use anyhow::Context as _;
    if std::fs::symlink_metadata(dir).is_ok() {
        std::fs::remove_dir_all(dir).or_else(|_| std::fs::remove_file(dir)).with_context(|| format!("Can't remove {}", dir.display()))?;
    }
    std::fs::create_dir_all(dir)?;
    std::fs::write(dir.join(SCRATCH_MARK), kind)?;
    Ok(())
}

/// Whether `path` is a scratch directory of `kind` that a rollout into the lib named `lib`
/// made: named `.<lib>.<kind>-<pid>`, a directory itself (not a link to one), holding the
/// mark that says so. A `.local.old-backup` of the user's, or a link someone put there,
/// is neither restored from nor removed.
pub(super) fn is_scratch(path: &Path, lib: &str, kind: &str) -> bool {
    let Some(n) = path.file_name().and_then(|n| n.to_str()) else { return false };
    let Some(pid) = n.strip_prefix(&format!(".{lib}.{kind}-")) else { return false };
    !pid.is_empty()
        && pid.bytes().all(|b| b.is_ascii_digit())
        && std::fs::symlink_metadata(path).is_ok_and(|m| m.is_dir())
        && std::fs::symlink_metadata(path.join(SCRATCH_MARK)).is_ok_and(|m| m.is_file())
        && std::fs::read_to_string(path.join(SCRATCH_MARK)).is_ok_and(|k| k == kind)
}

/// Clear what rollouts into `real` that were killed left next to it; the caller holds the
/// lock, so none of it is a running rollout's. A new lib (`tmp`) is removed. Old entries
/// (`old`) mean a swap that didn't finish: each goes back in place of what the swap had put
/// there, so the lib is as it was before, the mark and the user's own files included. An
/// entry that can't be put back is an error, and the old entries stay where they are for
/// the next run to put back: they're removed only once every one of them is in place.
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
    // a rollout killed while it made its directory left it empty, or with a mark that's
    // empty still (made, not yet written): a directory with a rollout's name that holds
    // nothing, or nothing but such a mark, goes too (remove_dir takes nothing else)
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

/// Move each rollout entry `old` holds back into `base`, in place of what's there now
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

/// Swap the rollout's entries of `base` for the new lib's in `tmp`: the old ones are moved
/// aside into `old` and put back if a rename fails, so a failed swap leaves `base` as it
/// was. Once the swap is done `old` moves into `tmp`, for the caller to remove with it: an
/// `old` that's found later is a swap that didn't finish (recover_rollouts). `old` is
/// removed only when the swap is done or everything in it is back in `base`.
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
        // the old lib goes back rather than staying moved aside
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

/// The files under `base`'s bin/ and man/, relative to it, that the rollout it holds didn't
/// install: those its `.caravan-rollout` names no artifact for. Every file is the installer's in
/// a lib without one (check_rollout_target refused it otherwise) or with Carmel's `.carmel`.
/// An artifact that's gone since leaves its files unknown, and they're kept.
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
        let mut files = vec![];
        crate::store::walk_files(&base.join(d), &mut files);
        kept.extend(files.iter().filter_map(|f| f.strip_prefix(base).ok()).map(|r| r.to_string_lossy().into_owned()).filter(|r| !known.contains(r) && !r.ends_with("/.DS_Store")));
    }
    kept
}

/// The files in `dir` (top-level `names`), relative to it: everything under lib/, bin/, man/
/// and share/ but empty directories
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
            // left as they are by the rollout
            _ => {}
        }
    }
    files
}

/// The files in `dir` (top-level `names`) that no Perl installer put there, relative to it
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
    /// The main CLI's "Copied N dists into local/" a rollout held back
    pub(super) fn report_copied(&self) {
        if let Some((into, done)) = self.copied.borrow_mut().take() {
            self.report(&crate::event::Event::RolledOut { into: &into, dists: &done, lines: crate::event::RolloutLines::Count });
        }
    }

    /// local/ is one cpanfile's: another of the project's cpanfiles doesn't replace it
    /// unasked. The owner a rollout into `base` records.
    pub(super) fn check_rollout_owner(&self, base: &Path) -> Result<Option<String>> {
        let p = self.ctx.project();
        if let Some(o) = rollout_owner(base)
            && o != p.name
        {
            bail!("{} holds the modules copied from {o}; not replacing them with {}'s. A project has one local/: remove it first to give it to {}.\n", base.display(), p.name, p.name);
        }
        Ok(Some(p.name.clone()))
    }

    /// Copy the artifacts' files into `base` (a local::lib layout), replacing what's there,
    /// unless it already holds exactly these artifacts (`force`: `carmel rollout` asked for it).
    pub(super) fn rollout_into(&self, base: PathBuf, arts: &[PathBuf], force: bool) -> Result<()> {
        // cpanm's install records (`<arch>/.meta/<dist>/install.json` and MYMETA.json): Carton
        // builds cpanfile.snapshot from them, and drops every dist without one, so a project
        // can go back to `carton install` over this local/.
        let mark = rollout_mark(&self.perl().archname, arts, true);
        let owner = self.check_rollout_owner(&base)?;
        // build next to it and swap its entries in with renames, so local/ never has a
        // half-written lib/perl5 (Carmel #67); next to the directory itself when local/ is a
        // link, so the renames stay on its file system
        let real = std::fs::canonicalize(&base).or_else(|_| std::path::absolute(&base)).unwrap_or_else(|_| base.clone());
        // one rollout into a lib at a time: the lock is on the
        // directory that holds the lib, so it leaves no file. Without the lock (a file system
        // that can't lock a directory) nothing is swept: what's next to the lib may be a
        // running rollout's.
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
                    let name = p.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
                    done.push((name, files.iter().map(|f| f.strip_prefix(&tmp).unwrap_or(f).to_path_buf()).collect()));
                }
                Err(e) => {
                    // the dists installed before it are still listed
                    if lines == RolloutLines::Each {
                        self.report(&crate::event::Event::RolledOut { into: &base, dists: &done, lines });
                    }
                    // nothing of the half-made lib stays next to local/
                    let _ = std::fs::remove_dir_all(&tmp);
                    bail!("installing {}: {e:#}", p.display());
                }
            }
        }
        // a lib the rollout put nothing in isn't marked done: the next install
        // would keep it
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
            *self.copied.borrow_mut() = Some((base.clone(), done));
        } else {
            self.report(&crate::event::Event::RolledOut { into: &base, dists: &done, lines });
        }
        // what's in bin/ and man/ that no artifact of the last rollout installed is kept
        // (Carton #248): linked into the new lib unless the new one writes the same path.
        // The files themselves stay in `base` until the swap, so a swap that fails or is
        // interrupted leaves them there.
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
        let tmp = std::env::temp_dir().join(format!("caravan-rollout-target-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        let w = |p: &str, s: &str| {
            let p = tmp.join(p);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, s).unwrap();
        };
        assert!(check_rollout_target(&tmp).is_ok(), "missing");
        std::fs::create_dir_all(tmp.join("lib/perl5")).unwrap();
        assert!(check_rollout_target(&tmp).is_ok(), "empty directories");
        // a cpanm -L or Carton lib, made somewhere else and moved here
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
        // entries next to the lib directories are left alone, so they don't count
        std::fs::remove_file(tmp.join("lib/Project.pm")).unwrap();
        w("README", "");
        w("cache/modules/02packages.details.txt", "");
        assert!(check_rollout_target(&tmp).is_ok(), "{:?}", check_rollout_target(&tmp));
        w("share/mine", "");
        assert!(check_rollout_target(&tmp).unwrap_err().to_string().contains("share/mine"));
        std::fs::remove_dir_all(&tmp).unwrap();
    }
}
