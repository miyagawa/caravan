//! `caravan add` and `caravan remove`: the cpanfile's edit, and the install that follows.

use super::*;

/// A caravan.toml `caravan add -i` writes: its path, the bytes it had (None: no file), its new text
type SavedToml = (PathBuf, Option<Vec<u8>>, String);

/// A cpanfile as `caravan add`/`remove` edit it: its bytes, and their text. A cpanfile is Perl
/// source, so it needn't be UTF-8; one that isn't is read as Latin-1, which gives every byte
/// back unchanged.
struct CpanfileText {
    bytes: Vec<u8>,
    text: String,
    latin1: bool,
}

impl CpanfileText {
    pub(super) fn encode(&self, text: &str) -> Option<Vec<u8>> {
        if !self.latin1 {
            return Some(text.as_bytes().to_vec());
        }
        text.chars().map(|c| u8::try_from(u32::from(c)).ok()).collect()
    }
}

fn read_cpanfile(path: &Path) -> Result<Option<CpanfileText>> {
    let bytes = match std::fs::read(path) {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => bail!("Can't read {}: {e}\n", path.display()),
    };
    Ok(Some(match String::from_utf8(bytes.clone()) {
        Ok(text) => CpanfileText { bytes, text, latin1: false },
        Err(_) => CpanfileText { text: bytes.iter().map(|&b| char::from(b)).collect(), bytes, latin1: true },
    }))
}

/// A requirement as `caravan add` says it changed: `any` for none (0), `>= 1.0` for a bare
/// version, which means at least that one; a range as it is
fn requirement_shown(req: &str) -> String {
    let req = req.trim();
    if req.is_empty() || req == "0" {
        "any".into()
    } else if req.chars().next().is_some_and(|c| c.is_ascii_digit() || c == 'v') {
        format!(">= {req}")
    } else {
        req.to_string()
    }
}

impl App {
    /// `caravan add`'s edit and install, for the specs given (`caravan audit fix` widens ranges
    /// with it). `save_indexes`: the command line's indexes are saved to caravan.toml.
    pub(super) fn add_specs(&self, a: AddArgs, save_indexes: bool) -> Result<()> {
        let path = cpanfile_to_edit(&self.ctx);
        let AddArgs { phase, specs } = a;
        let old = read_cpanfile(&path)?;
        let old_text = old.as_ref().map_or("", |o| o.text.as_str());
        let adds: Vec<(String, crate::cpanfile_edit::Spec)> = specs.iter().map(|s| (phase.clone(), s.clone())).collect();
        let text = crate::cpanfile_edit::edit(&path, old_text, &self.edit_perl()?.path, &adds, &[]).map_err(|e| anyhow!("{e}\n"))?;
        let changes: Vec<_> = specs.iter().map(|s| crate::cpanfile_edit::Change::Add { phase: phase.clone(), spec: s.clone() }).collect();
        self.verify_edit(&path, old.as_ref().map_or("", |o| o.text.as_str()), &text, &changes, "add")?;
        // the main CLI: a module the section requires already is a change of its requirement
        let before = if old.is_some() { CpanFile::load(&path, Some(&self.edit_perl()?.path)).ok() } else { None };
        for s in &specs {
            let v = s.version.as_deref().map(|v| format!(" ({v})")).unwrap_or_default();
            let from = s.opts.first().map(|(_, v)| format!(" from {}", crate::log::redact_uri(v))).unwrap_or_default();
            let had = before.as_ref().and_then(|cf| cf.prereqs.get(&phase, "requires")?.get(&s.module).cloned());
            if let Some(had) = had {
                crate::event::say(&format!("Changing {}'s requirement: {} -> {}{from}", s.module, requirement_shown(&had), requirement_shown(s.version.as_deref().unwrap_or("0"))));
            } else {
                crate::event::say(&format!("Adding {}{v}{from} to {}", s.module, crate::paths::file_name(&path)));
            }
        }
        if matches!(phase.as_str(), "build" | "configure") {
            let them = if specs.len() == 1 { "it" } else { "them" };
            crate::event::say(&format!("A project install uses only runtime, test and develop requirements, so it doesn't install {them}: {phase} requirements are for a dist's own build"));
        }
        let toml = if save_indexes { self.saved_indexes()? } else { None };
        self.edit_and_install_with(&path, old, &text, toml)
    }

    /// The main CLI's `caravan add`: each module named without a source is looked up before the
    /// cpanfile is touched (by an App that's thrown away after: what it reads is from before
    /// the edit), and one no index has fails the add with nothing written. An index that
    /// couldn't be read isn't a miss: the install says so.
    pub(super) fn check_add_names(&self, specs: &[crate::cpanfile_edit::Spec]) -> Result<()> {
        let mut errors = String::new();
        for s in specs.iter().filter(|s| s.opts.is_empty()) {
            let m = s.module.as_str();
            if m == "perl" || self.core().contains_key(m) || self.lookup_failure(m).is_some() || self.lookups().has_release(m, s.version.as_deref()) {
                continue;
            }
            errors.push_str(&self.explain_missing(m, "0", self.mirror().as_deref()));
        }
        if errors.is_empty() { Ok(()) } else { Err(anyhow!("{errors}")) }
    }

    /// `remove MODULE...`: drop their requires lines from the cpanfile, then install.
    pub(super) fn cmd_remove(&self, modules: &[String]) -> Result<()> {
        let path = self.cpanfile_path();
        let old = read_cpanfile(&path)?.ok_or_else(|| anyhow!("Can't read {}: no such file\n", path.display()))?;
        let text = crate::cpanfile_edit::edit(&path, &old.text, &self.edit_perl()?.path, &[], modules).map_err(|e| anyhow!("{e}\n"))?;
        let changes: Vec<_> = modules.iter().map(|m| crate::cpanfile_edit::Change::Remove(m.clone())).collect();
        self.verify_edit(&path, &old.text, &text, &changes, "remove")?;
        for m in modules {
            crate::event::say(&format!("Removing {m} from {}", crate::paths::file_name(&path)));
        }
        self.edit_and_install(&path, Some(old), &text)
    }

    /// `caravan add`/`remove`'s edit checked before it's written (cpanfile_edit::verify): the
    /// cpanfile is left as it is when the edit wouldn't do what was asked
    fn verify_edit(&self, path: &Path, old: &str, new: &str, changes: &[crate::cpanfile_edit::Change], cmd: &str) -> Result<()> {
        let name = path.display().to_string();
        crate::cpanfile_edit::verify(old, new, &self.edit_perl()?.path, &name, changes)
            .map_err(|e| anyhow!("{}\ncaravan {cmd} left {name} as it is; edit it by hand, then run caravan install.\n", e.trim_end_matches('.')))
    }

    /// The perl that reads the cpanfile for an edit: the project's, found without exiting
    fn edit_perl(&self) -> Result<&Perl> {
        if self.state.perl.get().is_none() {
            let _ = self.state.perl.set(Perl::find_in(None, Some(&self.ctx)).map_err(|e| anyhow!("{e:#}\n"))?);
        }
        Ok(self.perl())
    }

    /// `caravan add -i URL`: the caravan.toml that saves the command line's indexes as `[[index]]`
    /// entries, as uv's `add --index` does: its path, the bytes it had (None: no
    /// file) and its new text. None when it has them all.
    fn saved_indexes(&self) -> Result<Option<SavedToml>> {
        let urls = crate::indexes::cli_list();
        let Some(config) = self.ctx.toml().filter(|_| !urls.is_empty()) else { return Ok(None) };
        let path = config.path.clone();
        let old = match std::fs::read(&path) {
            Ok(b) => Some(b),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(e) => bail!("{}: {e}\n", path.display()),
        };
        let text = old.as_deref().map(String::from_utf8_lossy).unwrap_or_default();
        // the cpanfile as it is before the add (not kept: the install reads the edited one)
        let cpanfile = self.cpanfile_path();
        let cf = match cpanfile.is_file() {
            true => {
                let mut cf = CpanFile::load(&cpanfile, Some(&self.edit_perl()?.path))?;
                cf.absolute_mirrors(&cpanfile)?;
                Some(cf)
            }
            false => None,
        };
        let mirrors = cf.as_ref().map(|c| c.mirrors.clone()).unwrap_or_default();
        let Some(new) = crate::indexes::toml_with_indexes(&text, &urls, config, &mirrors).map_err(|e| anyhow!("{e}\n"))? else { return Ok(None) };
        crate::caravan_toml::parse(&path, &new).map_err(|e| anyhow!("caravan add -i would leave {} broken, so it's left as it is: {e}\n", path.display()))?;
        // caravan.toml's indexes are asked after the cpanfile's mirror lines
        if crate::indexes::for_run(cf.as_ref(), None).is_ok_and(|s| s.searched().any(|i| i.from == "cpanfile")) {
            eprintln!("! {} lists its indexes after the cpanfile's mirror lines: where both have a module, the cpanfile's wins on the next run", path.display());
        }
        crate::event::say(&format!("Adding the index{} {} to {}", if urls.len() == 1 { "" } else { "es" }, urls.iter().map(|u| crate::log::redact_uri(u)).collect::<Vec<_>>().join(", "), crate::paths::file_name(&path)));
        Ok(Some((path, old, new)))
    }

    fn edit_and_install(&self, path: &Path, old: Option<CpanfileText>, new: &str) -> Result<()> {
        self.edit_and_install_with(path, old, new, None)
    }

    /// Write the cpanfile (and `toml`: caravan.toml's path, old bytes, new text), then
    /// install; both are put back as they were if either write or the install fails
    fn edit_and_install_with(&self, path: &Path, old: Option<CpanfileText>, new: &str, toml: Option<SavedToml>) -> Result<()> {
        let bytes = match &old {
            Some(o) => o.encode(new).ok_or_else(|| anyhow!("{} isn't UTF-8, and the edit adds characters Latin-1 can't hold; not changing it\n", path.display()))?,
            None => new.as_bytes().to_vec(),
        };
        // what can exit or fail outside the install's Result is settled before the edit, so
        // a failure never leaves the edited cpanfile behind
        let _ = self.ctx.settings.cooldown().secs();
        if self.state.perl.get().is_none() {
            let _ = self.state.perl.set(Perl::find_in(None, Some(&self.ctx)).map_err(|e| anyhow!("{e:#}\n"))?);
        }
        // lock-test-deps: what the cpanfile requires before the edit, read where it is
        if old.is_some() && self.ctx.lock_test_deps() {
            *self.state.cpanfile_before.borrow_mut() = self.requirements_by_os(path).into_iter().flat_map(|(_, r)| r).map(|(m, _)| m).collect();
        }
        // an interrupt is a failure too (the signal handler ends caravan, so it restores)
        let mut files: Vec<(&Path, Option<&[u8]>)> = vec![(path, old.as_ref().map(|o| o.bytes.as_slice()))];
        if let Some((p, b, _)) = &toml {
            files.push((p.as_path(), b.as_deref()));
        }
        let guard = crate::runner::restore_on_signal(&files);
        let restore = |toml_written: bool| -> Result<()> {
            match &old {
                Some(o) => std::fs::write(path, &o.bytes)?,
                None => std::fs::remove_file(path)?,
            }
            CpanFile::forget(path);
            eprintln!("! Restored {}", path.display());
            if toml_written && let Some((p, b, _)) = &toml {
                match b {
                    Some(b) => std::fs::write(p, b)?,
                    None => std::fs::remove_file(p)?,
                }
                eprintln!("! Restored {}", p.display());
            }
            Ok(())
        };
        std::fs::write(path, &bytes)?;
        CpanFile::forget(path);
        if let Some((p, _, text)) = &toml
            && let Err(e) = crate::atomic::write_atomic(p, text, false)
        {
            drop(guard);
            restore(false)?;
            bail!("{}: {e}\n", p.display());
        }
        // the edited files' indexes are checked before the install reads them, which would
        // exit on a bad one without restoring them
        if !self.ctx.cached {
            let check = || -> Result<(), String> {
                let mut cf = CpanFile::load(path, Some(&self.perl().path)).map_err(|e| e.to_string())?;
                cf.absolute_mirrors(path).map_err(|e| e.to_string())?;
                let edited = match &toml {
                    Some((p, _, text)) => Some(crate::caravan_toml::parse(p, text)?),
                    None => None,
                };
                crate::indexes::for_run(Some(&cf), edited.as_ref().or(self.ctx.toml())).map(|_| ())
            };
            if let Err(e) = check() {
                drop(guard);
                restore(toml.is_some())?;
                bail!("{}\n", e.trim_end());
            }
        }
        let res = self.cmd_install();
        drop(guard);
        if res.is_err() {
            restore(true)?;
        }
        res
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requirement_shown_as_caravan_add_says_it() {
        assert_eq!(requirement_shown("0"), "any");
        assert_eq!(requirement_shown("1.0"), ">= 1.0");
        assert_eq!(requirement_shown("v1.2.3"), ">= v1.2.3");
        assert_eq!(requirement_shown(">= 1.0, < 2"), ">= 1.0, < 2");
        assert_eq!(requirement_shown("== 0.30"), "== 0.30");
    }
}
