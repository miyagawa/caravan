//! Whether a module or perl already satisfies a requirement.

use super::*;

pub(crate) fn meta_perl(meta: &Meta) -> Option<String> {
    let prereqs = &meta.prereqs;
    ["configure", "build", "runtime"]
        .iter()
        .filter_map(|phase| prereqs.get(phase, "requires")?.get("perl").cloned())
        .filter_map(|want| Some((Requirement::parse(&crate::store::decimal_perl_version(&want)).ok()?.minimum?, want)))
        .max_by(|a, b| a.0.cmp(&b.0))
        .map(|(_, w)| w)
}

pub fn perl_too_new(want: &str, ceiling: &Version) -> bool {
    Requirement::parse(&crate::store::decimal_perl_version(want)).ok().and_then(|r| r.minimum).is_some_and(|v| &v > ceiling)
}

pub fn satisfy_version(version: &str, want: &str) -> bool {
    let want = crate::version::or_zero(want);
    match Requirement::parse(want) {
        Ok(r) => r.accepts_str(crate::version::or_zero(version)),
        Err(_) => false,
    }
}

fn unsatisfy_how(ver: &str, want: &str) -> String {
    if want.chars().all(|c| c.is_ascii_digit() || c == 'v' || c == '.' || c == '_') {
        format!("{ver} < {want}")
    } else {
        format!("{ver} doesn't satisfy {want}")
    }
}

impl Engine {
    /// What the run built isn't asked here: a module with a task is that task's to answer (`req_poll`).
    /// Other tools install into the lib too, so it's read from disk. A perl can ship without modules its
    /// Module::CoreList names (a distribution's minimal perl package), so core's files are looked for too.
    pub(super) fn have(&self, module: &str) -> CoreCount {
        let rel = crate::module_name::to_file(module);
        let hit = self.search_inc.iter().filter(|d| !d.is_empty()).find_map(|d| {
            let file = format!("{}/{rel}", d.trim_end_matches('/'));
            Path::new(&file).is_file().then_some((d, file))
        });
        let Some((dir, file)) = hit else {
            return CoreCount::Absent;
        };
        // ExtUtils::Install puts a dist's modules in the arch directory when it has anything in
        // blib/arch, so what's there is a compiled build's
        if self.opts.pure_perl
            && self.opts.replace_compiled
            && let Some(f) = &self.opts.final_lib
            && Path::new(dir) == Path::new(&format!("{f}/lib/perl5/{}", self.perl.archname))
        {
            return CoreCount::Absent;
        }
        if self.perl_lib_dirs.iter().any(|d| !d.is_empty() && file.starts_with(d.as_str()))
            && let Some(list) = self.core_list()
        {
            return crate::perl::core_count(module, list, self.checker.core().deprecated.contains(module));
        }
        match self.checker.find(module, std::slice::from_ref(dir), &self.perl_lib_dirs) {
            Ok(Some(found)) => found.count(),
            _ => CoreCount::Absent,
        }
    }

    /// None: what's installed in perl's lib counts as it is (cpanm into this perl's @INC)
    fn core_list(&self) -> Option<&crate::perl::CoreList> {
        if self.opts.self_contained { Some(self.picker.core_or(|| self.checker.core().clone())) } else { self.picker.core() }
    }

    /// cpanm's check_module: (satisfied?, installed version)
    pub(super) fn check_module(&self, module: &str, want: &str) -> (bool, Option<String>) {
        let (version, deprecated) = match self.have(module) {
            CoreCount::Absent => return (false, None),
            CoreCount::Version(v) => (v, false),
            CoreCount::Deprecated(v) => (v, true),
        };
        if deprecated {
            return (false, Some(version.unwrap_or_else(|| "undef".into())));
        }
        let vstr = version.clone().unwrap_or_else(|| "undef".into());
        if satisfy_version(version.as_deref().unwrap_or("0"), want) {
            (true, Some(vstr))
        } else {
            (false, version)
        }
    }

    pub(super) fn should_install(&self, job: &mut Job, module: &str, ver: &str) -> bool {
        if let Some(v) = self.core_substitutes.get(module).filter(|v| satisfy_version(crate::version::or_zero(v), ver)) {
            job.chat(&format!("Checking if you have {module} {ver} ... Yes (core {v})\n"));
            return false;
        }
        let (ok, local) = self.check_module(module, ver);
        let how = if ok {
            format!("Yes ({})", local.unwrap_or_default())
        } else if let Some(l) = local {
            format!("No ({})", unsatisfy_how(&l, ver))
        } else {
            "No".into()
        };
        job.chat(&format!("Checking if you have {module} {ver} ... {how}\n"));
        !ok
    }

    pub(super) fn check_perl_version(&self, want: &str) -> bool {
        satisfy_version(&self.perl.version, want)
    }
}
