//! Sources named for a module (a cpanfile's `dist`, `url` or `git`, or `Foo@SOURCE` on the
//! command line): each is checked for the module it was named for.

use super::*;

#[derive(Default)]
pub(super) struct NamedSources {
    known: HashMap<String, NamedSource>,
    waiting: HashMap<String, Vec<String>>,
}

/// A source named for a module, as `Engine::named_check` found it
pub(super) struct NamedSource {
    name: String,
    provides: Vec<String>,
    roots: Vec<PathBuf>,
}

impl NamedSource {
    /// A warning unless it has `module`: in `provides`, or as a .pm under one of the roots
    fn warn_unless(&self, module: &str) {
        if self.provides.iter().any(|p| p == module) || self.roots.iter().any(|r| has_module_file(r, module)) {
            return;
        }
        let mut some: Vec<&str> = self.provides.iter().map(String::as_str).take(5).collect();
        if self.provides.len() > 5 {
            some.push("...");
        }
        let has = if some.is_empty() { "no modules".to_string() } else { some.join(", ") };
        crate::event::warn(&format!("warning: {} doesn't seem to provide {module} (it provides {has})", self.name));
    }
}

/// `module`'s file under `root` (`root/Foo/Bar.pm`), there whether or not META indexes it
pub(super) fn has_module_file(root: &Path, module: &str) -> bool {
    crate::module_name::is_package(module) && root.join(format!("{}.pm", module.replace("::", "/"))).is_file()
}

/// A dist that may make modules in its build: no lib/, or a `.pm.PL` (outside blib/ and
/// dot directories)
pub(super) fn may_generate_modules(dir: &Path) -> bool {
    fn walk(d: &Path, depth: usize) -> bool {
        let Ok(rd) = std::fs::read_dir(d) else { return false };
        rd.flatten().any(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            let p = e.path();
            if p.is_dir() {
                depth < 8 && name != "blib" && !name.starts_with('.') && walk(&p, depth + 1)
            } else {
                name.ends_with(".pm.PL")
            }
        })
    }
    !dir.join("lib").is_dir() || walk(dir, 0)
}

impl Engine {
    /// A source is named for `module`: by the main CLI's project cpanfile (dist, url or
    /// git), or by `caravan lib install Foo@SOURCE`
    /// Whether any source is named for a module in this run (`pinned`)
    pub(super) fn any_named(&self) -> bool {
        !self.picker.typed.lock().unwrap().is_empty()
            || (self.opts.project && self.picker.cpanfile.get().is_some_and(|cf| cf.options.values().any(|o| o.dist.is_some() || o.url.is_some() || o.git.is_some())))
    }

    pub(super) fn pinned(&self, module: &str) -> bool {
        (crate::module_name::is_package(module) && self.picker.typed.lock().unwrap().contains_key(module))
            || (self.opts.project && self.picker.cpanfile.get().and_then(|cf| cf.options.get(module)).is_some_and(|o| o.dist.is_some() || o.url.is_some() || o.git.is_some()))
    }

    /// What a source named for `module` has: `provides` (META's, else the packages found,
    /// or a build's), and the directories its .pm files are under, indexed or not. A warning
    /// when the module isn't there, for it and for each other name for the same source that
    /// was waiting on this one (`named_wait`); the install carries on.
    pub(super) fn named_check(&self, module: &str, dist: &Dist, provides: Vec<String>, roots: Vec<PathBuf>) {
        let name = match (&dist.dir, dist.uris.first()) {
            (Some(d), _) => d.display().to_string(),
            (None, Some(u)) => crate::log::redact_uri(u),
            (None, None) => dist.distvname.clone(),
        };
        let known = NamedSource { name, provides, roots };
        if self.pinned(module) {
            known.warn_unless(module);
        }
        let key = if dist.distvname.is_empty() { source_key(dist) } else { Some(dist.distvname.clone()) };
        if let Some(key) = key {
            let mut n = self.named.lock().unwrap();
            for m in n.waiting.remove(&key).unwrap_or_default() {
                known.warn_unless(&m);
            }
            n.known.insert(key, known);
        }
    }

    /// A source to check after its build, for a task ending without one: checked by what it
    /// had before, so the other names waiting on it hear
    pub(super) fn named_unbuilt(&self, w: &Work) {
        if let (Some(after), Some(dir)) = (&w.provides_after, &w.dir) {
            self.named_check(&w.module, &after.1, after.0.clone(), vec![dir.join("lib"), dir.clone()]);
        }
    }

    /// Another name for a source a task is already building (`key`): checked now when that
    /// one's contents are known, else when they are (`named_check`)
    pub(super) fn named_wait(&self, module: &str, key: &str) {
        let mut n = self.named.lock().unwrap();
        match n.known.get(key) {
            Some(known) => known.warn_unless(module),
            None => n.waiting.entry(key.to_string()).or_default().push(module.to_string()),
        }
    }
}
