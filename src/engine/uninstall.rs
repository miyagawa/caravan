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
        // -f doesn't ask (cpanm's ask_permission)
        if !self.opts.force && !prompt_bool(&format!("Are you sure you want to uninstall {module}?"), "y") {
            return false;
        }
        job.diag("\n", false);
        let mut failed = 0;
        for f in &files {
            job.diag(&format!("Unlink: {f}\n"), false);
            if let Err(e) = self.unlink(f, false) {
                job.fail(&format!("{e}: {f}"), false);
                failed += 1;
            }
        }
        // a file that's still there means the module may be too: the run fails, and the
        // .packlist stays, so it can be uninstalled again (cpanminus #262)
        if failed > 0 {
            job.diag("\n", false);
            job.fail(&format!("Uninstalling {module} failed: {failed} {} couldn't be removed.", if failed == 1 { "file" } else { "files" }), true);
            return false;
        }
        job.diag(&format!("Unlink: {}\n", packlist.display()), false);
        if let Err(e) = self.unlink(&packlist.to_string_lossy(), false) {
            job.fail(&format!("{e}: {}", packlist.display()), false);
        }
        // the install record (.meta/<dist>/install.json), which `bead lib list` reads: a
        // dist whose files are gone isn't installed (cpanm leaves it, cpanminus #415)
        for d in self.meta_records(&packlist, module) {
            job.diag(&format!("Unlink: {}\n", d.display()), false);
            if let Err(e) = self.unlink(&d.to_string_lossy(), true) {
                job.fail(&format!("{e}: {}", d.display()), false);
            }
        }
        job.diag("\n", false);
        job.diag(&format!("Successfully uninstalled {module}\n"), true);
        true
    }

    /// Remove a file (or with `tree`, a directory), through sudo with --sudo (cpanm doesn't,
    /// cpanminus #262)
    fn unlink(&self, path: &str, tree: bool) -> std::io::Result<()> {
        if self.opts.sudo {
            let st = std::process::Command::new("sudo").args(["rm", if tree { "-rf" } else { "-f" }, "--", path]).status()?;
            return if st.success() { Ok(()) } else { Err(std::io::Error::other(format!("sudo rm exited with {st}"))) };
        }
        if tree { std::fs::remove_dir_all(path) } else { std::fs::remove_file(path) }
    }

    /// The `.meta/<dist>` directories that record the install a .packlist is of: their
    /// install.json names the packlist's module (auto/Foo/Bar/.packlist is Foo::Bar's), or
    /// lists `module` among what it provides
    fn meta_records(&self, packlist: &Path, module: &str) -> Vec<PathBuf> {
        let owner = packlist
            .parent()
            .and_then(|d| d.to_str())
            .and_then(|d| d.rsplit_once("/auto/"))
            .map(|(_, rel)| rel.replace('/', "::"));
        let mut dirs: Vec<PathBuf> = std::fs::read_dir(self.meta_root()).into_iter().flatten().flatten().map(|e| e.path()).collect();
        dirs.sort();
        dirs.into_iter()
            .filter(|d| {
                let Ok(text) = std::fs::read_to_string(d.join("install.json")) else { return false };
                let Ok(v) = serde_json::from_str::<serde_json::Value>(&text) else { return false };
                v["name"].as_str().is_some_and(|n| Some(n) == owner.as_deref()) || v["provides"].get(module).is_some()
            })
            .collect()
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

/// cpanm's prompt_bool: the question and its default on stdout, and whether the answer read
/// from stdin is `y`. The default is the answer to an empty line, to the end of input, and,
/// unasked, when stdin isn't a terminal and has nothing left to read.
fn prompt_bool(question: &str, default: &str) -> bool {
    use std::io::{BufRead, IsTerminal, Write};
    use std::os::unix::fs::FileTypeExt;
    let stdin = std::io::stdin();
    // a terminal on both ends, or stdout going to a pipe (not a file or a device)
    let out_kind = std::fs::metadata("/dev/stdout").map(|m| m.file_type());
    let is_tty = stdin.is_terminal() && (std::io::stdout().is_terminal() || !out_kind.is_ok_and(|t| t.is_file() || t.is_char_device()));
    let mut input = stdin.lock();
    if !is_tty && input.fill_buf().map_or(true, |b| b.is_empty()) {
        return default.eq_ignore_ascii_case("y");
    }
    print!("{question} [{default}] ");
    let _ = std::io::stdout().flush();
    // bytes, as cpanm compares them: an answer that isn't text is not `y`. Only the end of
    // input (ctrl-D) is the default; an answer that can't be read is a no.
    let mut answer = vec![];
    match input.read_until(b'\n', &mut answer) {
        Ok(0) => println!(),
        Ok(_) => {}
        Err(_) => return false,
    }
    answer_is_yes(&answer, default)
}

/// Whether the line `answer` (as read, its newline included) is `y`; an empty one is `default`
fn answer_is_yes(answer: &[u8], default: &str) -> bool {
    let answer = answer.strip_suffix(b"\n").unwrap_or(answer);
    (if answer.is_empty() { default.as_bytes() } else { answer }).eq_ignore_ascii_case(b"y")
}

#[cfg(test)]
mod prompt_tests {
    use super::answer_is_yes;

    #[test]
    fn only_y_or_an_empty_line_with_a_y_default_is_yes() {
        assert!(answer_is_yes(b"y\n", "y") && answer_is_yes(b"Y\n", "n") && answer_is_yes(b"\n", "y") && answer_is_yes(b"", "y"));
        for no in [&b"n\n"[..], b"yes\n", b"\xff\n", b"\xe9y\n", b"y \n"] {
            assert!(!answer_is_yes(no, "y"), "{no:?}");
        }
        assert!(!answer_is_yes(b"\n", "n"));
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
