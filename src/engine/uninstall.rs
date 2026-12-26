//! `bead lib uninstall` and cpanm -U: a module's files, as its .packlist lists them, taken out of a lib.

use super::*;

impl Engine {
    pub(super) fn uninstall_module(&self, module: &str) -> bool {
        let mut job = Job::new(&self.log);
        let inc: Vec<String> = match &self.local_lib {
            Some(ll) => vec![format!("{}/lib/perl5/{}", ll, self.perl.archname), format!("{}/lib/perl5", ll)],
            None => vec![self.perl.cfg("installsitearch").to_string(), self.perl.cfg("installsitelib").to_string()],
        };
        let found = self.checker.find(module, &inc, &self.perl_lib_dirs).ok().flatten();
        let packlist = found.as_ref().and_then(|f| find_packlist(&inc, &f.file));
        let (Some(found), Some(packlist)) = (found, packlist) else {
            job.fail(
                &format!(
                    "{} is not found in the following directories and can't be uninstalled.\n\n{}\n\n",
                    module,
                    inc.iter().map(|d| format!("  {d}")).collect::<Vec<_>>().join("  \n")
                ),
                true,
            );
            return false;
        };
        let files = read_packlist(&packlist);
        let shadow = self.perl.inc.iter().filter(|d| self.checker.find(module, &[d.to_string()], &[]).ok().flatten().is_some()).count() >= 2;
        let _ = found;
        let files: Vec<String> = if shadow || self.local_lib.is_some() {
            files.into_iter().filter(|f| self.should_unlink(f)).collect()
        } else {
            files
        };
        job.diag(&format!("{module} contains the following files:\n\n"), false);
        for f in &files {
            job.diag(&format!("  {f}\n"), false);
        }
        job.diag("\n", false);
        job.diag("\n", false);
        for f in files.iter().chain(std::iter::once(&packlist.to_string_lossy().into_owned())) {
            job.diag(&format!("Unlink: {f}\n"), false);
            if let Err(e) = std::fs::remove_file(f) {
                job.fail(&format!("{e}: {f}"), false);
            }
        }
        job.diag("\n", false);
        job.diag(&format!("Successfully uninstalled {module}\n"), true);
        true
    }

    pub(super) fn should_unlink(&self, file: &str) -> bool {
        if let Some(ll) = &self.local_lib {
            path_under(file, ll)
        } else {
            !["installbin", "installscript", "installman1dir", "installman3dir"]
                .iter()
                .map(|k| self.perl.cfg(k))
                .any(|d| !d.is_empty() && path_under(file, d))
        }
    }
}

/// Whether `file` is in `dir`, by path components: /tmp/l doesn't hold /tmp/lib2/x (cpanm
/// compares the strings)
pub(super) fn path_under(file: &str, dir: &str) -> bool {
    Path::new(file).starts_with(dir)
}

pub(super) fn read_packlist(p: &Path) -> Vec<String> {
    crate::libs::read_packlist(p).into_iter().map(|f| f.to_string_lossy().into_owned()).collect()
}

pub(super) fn find_packlist(inc: &[String], module_file: &str) -> Option<PathBuf> {
    fn walk(d: &Path, out: &mut Vec<PathBuf>) {
        let Ok(rd) = std::fs::read_dir(d) else { return };
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() {
                walk(&p, out);
            } else if p.file_name().map(|n| n == ".packlist").unwrap_or(false) {
                out.push(p);
            }
        }
    }
    let mut packlists = vec![];
    for d in inc {
        walk(&Path::new(d).join("auto"), &mut packlists);
    }
    packlists.into_iter().find(|p| read_packlist(p).iter().any(|l| l == module_file))
}
