//! Git sources: a cpanfile's `git`/`ref` or a `git+https://...#ref` target, cloned once a run
//! into the work directory and built as a released dist is.

use super::*;

/// The GIT_SSH_COMMAND caravan's git commands get, if any (cpm #191): with no terminal on
/// stdin (CI, a script), ssh in batch mode, so a key that isn't loaded or a host that isn't
/// known fails the clone at once instead of waiting on a prompt nobody answers. Never when
/// the user chose an ssh command (GIT_SSH_COMMAND, GIT_SSH or core.sshCommand), and not on a
/// terminal, where ssh may still ask for a passphrase. Worked out once.
pub(super) fn git_ssh_command() -> Option<&'static str> {
    static CMD: OnceLock<Option<&'static str>> = OnceLock::new();
    *CMD.get_or_init(|| {
        let tty = std::io::IsTerminal::is_terminal(&std::io::stdin());
        let var = |k: &str| std::env::var_os(k).is_some_and(|v| !v.is_empty());
        let config = || {
            std::process::Command::new("git").args(["config", "--get", "core.sshCommand"]).stdin(std::process::Stdio::null()).stderr(std::process::Stdio::null()).output().is_ok_and(|o| o.status.success() && !o.stdout.trim_ascii().is_empty())
        };
        ssh_batch_mode(tty, var, config).then_some("ssh -o BatchMode=yes")
    })
}

/// `git_ssh_command`'s decision: `config` (whether core.sshCommand is set) is asked last,
/// since it runs git
pub(super) fn ssh_batch_mode(tty: bool, var: impl Fn(&str) -> bool, config: impl FnOnce() -> bool) -> bool {
    !tty && !var("GIT_SSH_COMMAND") && !var("GIT_SSH") && !config()
}

/// A git command as caravan runs them: no prompt for credentials (GIT_TERMINAL_PROMPT=0), no
/// stdin, and ssh in batch mode off a terminal (`git_ssh_command`)
pub(super) fn git_command(args: &[&str]) -> std::process::Command {
    let mut cmd = std::process::Command::new("git");
    cmd.args(args).env("GIT_TERMINAL_PROMPT", "0").stdin(std::process::Stdio::null());
    if let Some(ssh) = git_ssh_command() {
        cmd.env("GIT_SSH_COMMAND", ssh);
    }
    cmd
}

/// The commit a git repository's ref names now, asked with `git ls-remote` (no clone):
/// a tag (the commit an annotated one points to) before a branch, as `git checkout` takes
/// them; a full `refs/...` name as it is; with no ref, the default branch (HEAD).
/// Ok(None): no ref of that name, as for an abbreviated commit ID, which only a clone can
/// resolve. Err: git's error (credentials masked).
pub(crate) fn git_ls_remote(url: &str, git_ref: Option<&str>) -> Result<Option<String>, String> {
    let wanted: Vec<String> = match git_ref {
        None => vec!["HEAD".into()],
        Some(r) if r.starts_with("refs/") => vec![format!("{r}^{{}}"), r.to_string()],
        Some(r) => vec![format!("refs/tags/{r}^{{}}"), format!("refs/tags/{r}"), format!("refs/heads/{r}")],
    };
    let mut args = vec!["ls-remote", "--", url];
    args.extend(wanted.iter().map(String::as_str));
    let out = git_command(&args).output().map_err(|e| format!("couldn't run git: {e}"))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        let said: Vec<&str> = err.lines().map(str::trim).filter(|l| !l.is_empty()).filter(|l| ["fatal:", "error:", "ERROR:", "remote:"].iter().any(|p| l.starts_with(p))).take(2).collect();
        return Err(mask_uri_passwords(&if said.is_empty() { "git ls-remote failed".to_string() } else { said.join(" ") }));
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let refs: HashMap<&str, &str> = text.lines().filter_map(|l| l.split_once('\t')).map(|(sha, name)| (name.trim(), sha.trim())).collect();
    Ok(wanted.iter().find_map(|w| refs.get(w.as_str())).filter(|s| crate::snapshot::is_commit_id(s)).map(|s| s.to_ascii_lowercase()))
}

/// What names one checkout: the repository's URL as given and the commit or ref asked for
pub(super) fn git_clone_key(url: &str, rev: Option<&str>, commit: Option<&str>) -> (String, Option<String>, Option<String>) {
    (url.to_string(), rev.map(str::to_string), commit.map(str::to_string))
}

/// The work directory's name for a checkout: the URL (as shown, `shown`) made a file name,
/// for the reader, and a hash of the key itself, since two URLs can make the same name
pub(super) fn git_clone_dir(url: &str, shown: &str, rev: Option<&str>, commit: Option<&str>) -> String {
    let key = format!("{url}\0{}\0{}", rev.unwrap_or_default(), commit.unwrap_or_default());
    let name = if shown == url { sanitize(url) } else { sanitize(shown).replace("_____", "") };
    format!(".git-{name}-{}", crate::index::short_hash(&key))
}

impl Engine {
    /// cpanm's git targets: a shallow clone (a full one to check out a ref) into the work
    /// directory, with its submodules, then built like a local directory. With `commit`
    /// (the commit the project's snapshot records, or what the ref names now), that
    /// commit alone is fetched, or the whole repository when the host won't serve one commit,
    /// and checked out. The build is keyed by the commit it checked out (`source_key`).
    ///
    /// Each checkout of a repository has its own directory and is cloned once in a run: two
    /// requirements on one (two packages of the dist) share the clone, and the build after it.
    pub(super) fn git_clone(&self, job: &mut Job, url: &str, rev: Option<&str>, commit: Option<&str>) -> Option<Dist> {
        // the URL may have credentials: they're masked wherever it's shown, and not in the
        // directory's name, which the build's output shows
        let shown = mask_uri_passwords(url);
        let cell = self.git_clones.lock().unwrap().entry(git_clone_key(url, rev, commit)).or_default().clone();
        let dir = self.base.join(git_clone_dir(url, &shown, rev, commit));
        // Err: why it failed, for each task that asks
        let cloned = cell.get_or_init(|| self.git_clone_into(job, url, &shown, rev, commit, &dir).ok_or_else(|| take_fetch_error().unwrap_or_default()));
        match cloned {
            Ok(d) => {
                let mut d = d.clone();
                // what the ref names, for the project's next walk to find this build by
                if let Some(h) = &d.git_rev {
                    self.picker.learn_git_rev(url, rev, h);
                }
                d.git_ref = rev.map(str::to_string);
                Some(d)
            }
            Err(e) => {
                fetch_failed(e.clone());
                None
            }
        }
    }

    /// The clone and checkout themselves, into `dir`
    pub(super) fn git_clone_into(&self, job: &mut Job, url: &str, shown: &str, rev: Option<&str>, commit: Option<&str>, dir: &Path) -> Option<Dist> {
        let (shown, dir) = (shown.to_string(), dir.to_path_buf());
        let _ = std::fs::remove_dir_all(&dir);
        job.start(Step::Clone(shown.clone()));
        // Err: what git said went wrong, for the error
        let git = |args: &[&str], cwd: &Path| -> Result<String, String> {
            let out = git_command(args).current_dir(cwd).output();
            match out {
                Ok(o) => {
                    // git may say the URL
                    let err = String::from_utf8_lossy(&o.stderr);
                    let stdout = String::from_utf8_lossy(&o.stdout).into_owned();
                    self.log.log(&mask_uri_passwords(&stdout));
                    self.log.log(&err);
                    if o.status.success() {
                        return Ok(stdout);
                    }
                    // its error lines (`ERROR: Repository not found.`, `fatal: ...`), not the advice after them
                    let lines: Vec<&str> = err.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
                    let said: Vec<&str> = lines.iter().copied().filter(|l| ["fatal:", "error:", "ERROR:", "remote:"].iter().any(|p| l.starts_with(p))).take(2).collect();
                    let said = if said.is_empty() { lines.last().copied().unwrap_or("git failed").to_string() } else { said.join(" ") };
                    Err(mask_uri_passwords(&said))
                }
                Err(e) => {
                    self.log.log(&format!("! Couldn't run git: {e}\n"));
                    Err(format!("couldn't run git: {e}"))
                }
            }
        };
        let dirs = dir.to_string_lossy().into_owned();
        // the one commit: a shallow fetch of it, as GitHub and git's own protocol v2 serve,
        // into a repository whose origin is the URL (relative submodule URLs go by it)
        let shallow = commit.is_some_and(|c| {
            let ok = std::fs::create_dir_all(&dir).is_ok()
                && git(&["init", "--quiet"], &dir).is_ok()
                && git(&["remote", "add", "origin", url], &dir).is_ok()
                && git(&["fetch", "--quiet", "--depth", "1", "origin", c], &dir).is_ok();
            if !ok {
                self.log.log(&format!("Fetching only {c} of {shown} didn't work: cloning all of it\n"));
                let _ = std::fs::remove_dir_all(&dir);
            }
            ok
        });
        if !shallow {
            let mut args = vec!["clone", "--quiet"];
            if rev.is_none() && commit.is_none() {
                args.extend(["--depth", "1"]);
            }
            args.extend(["--", url, &dirs]);
            if let Err(e) = git(&args, &self.base) {
                // the main CLI's error says why (`App::explain_missing`); -v shows this step
                job.fail(&format!("Failed cloning git repository {shown}: {e}"), !self.opts.project);
                fetch_failed(format!("cloning {shown} failed: {e}"));
                return None;
            }
        }
        job.ok("");
        if let Some(want) = commit.or(rev) {
            job.start(Step::Checkout(match (rev, commit) {
                (Some(r), Some(c)) if r != c => format!("{r} ({})", &c[..c.len().min(12)]),
                _ => want.to_string(),
            }));
            if let Err(e) = git(&["checkout", "--quiet", want], &dir) {
                job.fail(&format!("Failed to checkout '{want}': {e}"), true);
                let why = if commit.is_some() { " (the commit may be gone: a force-push, or a deleted branch)" } else { "" };
                fetch_failed(format!("checking out '{want}' of {shown} failed: {e}{why}"));
                return None;
            }
            job.ok("");
        }
        let head = git(&["rev-parse", "HEAD"], &dir).ok().map(|s| s.trim().to_ascii_lowercase()).filter(|s| crate::snapshot::is_commit_id(s));
        // submodules at the commits the checked-out tree pins, theirs too (cpanminus PR
        // #475): a dist that keeps code or its build tooling in one can't build without it.
        // git's own settings still apply (protocol.file.allow keeps local-path submodules out).
        if dir.join(".gitmodules").is_file() {
            job.start(Step::Checkout("submodules".into()));
            if let Err(e) = git(&["submodule", "update", "--init", "--recursive", "--quiet"], &dir) {
                job.fail(&format!("Failed to check out the submodules of {shown}: {e}"), true);
                fetch_failed(format!("checking out the submodules of {shown} failed: {e}"));
                return None;
            }
            job.ok("");
        }
        let mut d = Dist::empty(Source::Local);
        d.dir = Some(dir);
        d.git = Some(url.to_string());
        d.git_ref = rev.map(str::to_string);
        d.git_rev = head;
        Some(d)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ssh_batch_mode_off_a_terminal() {
        let none = |_: &str| false;
        assert!(ssh_batch_mode(false, none, || false), "CI: batch mode");
        assert!(!ssh_batch_mode(true, none, || panic!("not asked on a terminal")), "a terminal keeps ssh's prompts");
        for v in ["GIT_SSH_COMMAND", "GIT_SSH"] {
            assert!(!ssh_batch_mode(false, |k| k == v, || panic!("not asked when {v} is set")), "{v} is the user's");
        }
        assert!(!ssh_batch_mode(false, none, || true), "core.sshCommand is the user's");
    }

    /// two repositories whose URLs make the same file name, and two refs of one, each have
    /// their own checkout; a login in the URL isn't in the directory's name
    #[test]
    fn git_checkouts_dont_share_a_directory() {
        let dir = |url: &str, rev: Option<&str>, commit: Option<&str>| git_clone_dir(url, &mask_uri_passwords(url), rev, commit);
        let (a, b) = ("/tmp/a-b/c.git", "/tmp/a-b_c.git");
        assert_eq!(sanitize(a), sanitize(b));
        assert_ne!(dir(a, None, None), dir(b, None, None));
        assert_ne!(git_clone_key(a, None, None), git_clone_key(b, None, None));
        assert_ne!(dir(a, Some("v1"), None), dir(a, Some("v2"), None));
        assert_ne!(dir(a, Some("v1"), None), dir(a, None, Some("v1")));
        assert_ne!(dir(a, Some("a/b"), None), dir(a, Some("a_b"), None));
        assert_eq!(dir(a, Some("v1"), None), dir(a, Some("v1"), None));
        let login = dir("https://me:secret@git.example.com/r.git", None, None);
        assert!(!login.contains("secret"), "{login}");
    }
}
