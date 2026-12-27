//! `bead diff` and `carmel diff`: what changed between two snapshots, in the dists, their Changes and their code.

use super::*;

impl App {
    pub(super) fn cmd_diff_carmel(&self) -> Result<()> {
        let p = self.snapshot_path();
        let rel = relative_to(&p, &cwd());
        let out = std::process::Command::new("git").arg("show").arg(format!("HEAD:{rel}")).stderr(std::process::Stdio::null()).output()?;
        if !out.status.success() || out.stdout.is_empty() {
            bail!("Can't retrieve snapshot content (not in git repository?)\n");
        }
        let old = parse_snapshot_bytes(&out.stdout)?;
        let new = Snapshot::load(&p)?;
        self.diff(&old, &new);
        Ok(())
    }

    pub(super) fn cmd_difftool(&self, args: &[String]) -> Result<()> {
        let (Some(a), Some(b)) = (args.first(), args.get(1)) else { bail!("Usage: carmel difftool LOCAL REMOTE\n") };
        self.diff(&Snapshot::load(Path::new(a))?, &Snapshot::load(Path::new(b))?);
        Ok(())
    }

    pub(super) fn diff(&self, old: &Snapshot, new: &Snapshot) {
        if self.verbose {
            return self.text_diff(old, new);
        }
        // Carmel's diff goes by distvname: a commit-only change isn't one
        for c in snapshot_changes(old, new, false) {
            println!("{}", c.summary());
        }
    }

    /// `bead diff [REF | OLD NEW] [--no-changes]`: what changed in cpanfile.snapshot since
    /// git's HEAD (or REF, or between two snapshot files), and for each upgraded or
    /// downgraded dist, what its changelog adds (PER-76).
    pub(super) fn cmd_diff(&self, args: &[String]) -> Result<()> {
        let mut no_changes = false;
        // --code: the code diff of the upgraded dists (Some(empty): all of them), Carmel #86
        let mut code: Option<Vec<String>> = None;
        let mut pos = vec![];
        for a in args {
            match a.as_str() {
                "--no-changes" => no_changes = true,
                "--code" => code = Some(vec![]),
                s if s.starts_with("--code=") => code = Some(s["--code=".len()..].split(',').filter(|m| !m.is_empty()).map(String::from).collect()),
                s if s.starts_with('-') && is_main_cli() => return Err(anyhow::Error::new(crate::UsageError::unexpected(s, &["--no-changes", "--code", "--cpanfile", "--help"], command_help("diff").unwrap_or_default()))),
                s if s.starts_with('-') => bail!("Usage: bead diff [REF | OLD.snapshot NEW.snapshot] [--no-changes] [--code[=MODULE,...]]\n"),
                s => pos.push(s.to_string()),
            }
        }
        let (old, new, against) = match pos.as_slice() {
            [] => (self.git_snapshot("HEAD")?, Snapshot::load(&self.snapshot_path())?, "HEAD".to_string()),
            [r] => (self.git_snapshot(r)?, Snapshot::load(&self.snapshot_path())?, r.clone()),
            [a, b] => (Snapshot::load(Path::new(a))?, Snapshot::load(Path::new(b))?, a.clone()),
            _ => bail!("Usage: bead diff [REF | OLD.snapshot NEW.snapshot] [--no-changes] [--code[=MODULE,...]]\n"),
        };
        let changes = snapshot_changes(&old, &new, true);
        if changes.is_empty() {
            println!("No changes to the snapshot since {against}");
            return Ok(());
        }
        if let Some(only) = code {
            return self.code_diff(&changes, &new, &only);
        }
        for c in &changes {
            println!("{}", c.summary());
        }
        // the cache only, and nothing said when there's none (BEAD_NO_AUDIT=1: no section)
        if let Some(data) = crate::audit::passive_enabled().then(|| self.advisory_data(crate::audit::Fetch::CachedOnly).ok()).flatten() {
            let lines = advisory_changes(&data, &changes);
            if !lines.is_empty() {
                println!();
                println!("Security advisories:");
                for l in &lines {
                    println!("  {l}");
                }
            }
        }
        if no_changes {
            return Ok(());
        }
        let tmp = bead_home().join("tmp").join(format!("diff-{}", std::process::id()));
        for c in changes.iter().filter(|c| c.kind == 'M') {
            let (Some(o), Some(n)) = (&c.old, &c.new) else { continue };
            println!();
            let head = format!("{} {}", c.dist, c.span());
            if o.pathname.is_empty() || n.pathname.is_empty() {
                println!("{head}: not from CPAN, no changelog to compare");
                continue;
            }
            let read = |side: &ChangeSide| -> Result<Option<(String, String)>> {
                let file = self.dist_archive(&side.pathname, &side.provides, &tmp)?;
                Ok(crate::unpack::read_top_file(&file, is_changelog)?.map(|(name, b)| (name, String::from_utf8_lossy(&b).into_owned())))
            };
            // a downgrade: the entries in (new, old], which the change drops, from the old
            // (newer) release's changelog, as an upgrade shows (old, new] from the new one's
            let down = Version::parse(&n.version).zip(Version::parse(&o.version)).is_some_and(|(n, o)| n < o);
            let (from, to) = if down { (n, o) } else { (o, n) };
            match (read(from), read(to)) {
                (Ok(from_log), Ok(Some((name, to_text)))) => {
                    let from_text = from_log.map(|(_, t)| t).unwrap_or_default();
                    let added = changelog_added(&from_text, &to_text, &from.version, &to.version);
                    if added.is_empty() {
                        println!("{head}: {} in {name}", if down { "nothing dropped" } else { "nothing new" });
                        continue;
                    }
                    if down {
                        println!("{head}, dropping ({name}):");
                    } else {
                        println!("{head} ({name}):");
                    }
                    const MAX: usize = 60;
                    for l in added.iter().take(MAX) {
                        println!("  {l}");
                    }
                    if added.len() > MAX {
                        println!("  ... {} more lines", added.len() - MAX);
                    }
                }
                (Ok(_), Ok(None)) => println!("{head}: no changelog"),
                (Err(e), _) | (_, Err(e)) => println!("{head}: can't read the archives: {e}"),
            }
        }
        let _ = std::fs::remove_dir_all(&tmp);
        Ok(())
    }

    /// bead diff --code: each upgraded dist's old and new archives unpacked side by side and
    /// compared with `git diff --no-index`, as Dist-1.0/lib/... vs Dist-1.1/lib/...
    pub(super) fn code_diff(&self, changes: &[SnapshotChange], new: &Snapshot, only: &[String]) -> Result<()> {
        let wanted = |c: &SnapshotChange| {
            only.is_empty()
                || only.iter().any(|m| m == &c.dist || new.dists.iter().any(|d| d.name.starts_with(&format!("{}-", c.dist)) && d.provides.contains_key(m)))
        };
        let picked: Vec<&SnapshotChange> = changes.iter().filter(|c| c.kind == 'M' && wanted(c)).collect();
        if picked.is_empty() {
            bail!("No upgraded dist {}to show the code of\n", if only.is_empty() { String::new() } else { format!("providing {} ", only.join(", ")) });
        }
        let tmp = bead_home().join("tmp").join(format!("diff-{}", std::process::id()));
        let result = (|| -> Result<()> {
            for c in picked {
                let (Some(o), Some(n)) = (&c.old, &c.new) else { continue };
                if o.pathname.is_empty() || n.pathname.is_empty() {
                    println!("{} {}: not from CPAN, no archives to compare", c.dist, c.span());
                    continue;
                }
                let work = tmp.join("code").join(&c.dist);
                let side = |s: &ChangeSide, label: String, sub: &str| -> Result<String> {
                    let file = self.dist_archive(&s.pathname, &s.provides, &tmp)?;
                    let into = work.join(sub);
                    std::fs::create_dir_all(&into)?;
                    let root = crate::unpack::unpack(&file, &into, &self.ctx.settings)?;
                    std::fs::rename(&root, work.join(&label))?;
                    Ok(label)
                };
                let a = side(o, format!("{}-{}", c.dist, o.version), "a")?;
                let b = side(n, format!("{}-{}", c.dist, n.version), "b")?;
                std::io::Write::flush(&mut std::io::stdout())?;
                let st = std::process::Command::new("git")
                    .args(["--no-pager", "diff", "--no-index", "--no-prefix", "--"])
                    .args([&a, &b])
                    .current_dir(&work)
                    .status()
                    .map_err(|e| anyhow!("running git diff: {e}"))?;
                // 1: they differ; no code: killed, as by SIGPIPE under `| head`
                if st.code().is_none() {
                    return Ok(());
                }
                if !matches!(st.code(), Some(0 | 1)) {
                    bail!("git diff failed for {}\n", c.dist);
                }
            }
            Ok(())
        })();
        let _ = std::fs::remove_dir_all(&tmp);
        result
    }

    pub(super) fn git_snapshot(&self, rev: &str) -> Result<Snapshot> {
        let rel = relative_to(&self.snapshot_path(), &cwd());
        let out = std::process::Command::new("git").arg("show").arg(format!("{rev}:{rel}")).stderr(std::process::Stdio::null()).output()?;
        if !out.status.success() || out.stdout.is_empty() {
            bail!("Can't read {rel} at {rev}: not in a git repository, or not committed there\n");
        }
        parse_snapshot_bytes(&out.stdout)
    }

    /// A snapshot dist's archive: from the download cache, else downloaded into `tmp`.
    pub(super) fn dist_archive(&self, pathname: &str, provides: &[String], tmp: &Path) -> Result<PathBuf> {
        // the dist's own mirrors' copies only (PER-176)
        if let Some(p) = self.archive_mirrors_for(pathname, Some(provides)).iter().filter_map(|m| crate::engine::mirror_archive(&cache_dir(), m, pathname)).find(|p| p.is_file()) {
            return Ok(p);
        }
        // from the mirrors a build fetches it from: the indexes in order, the default last
        // (PER-239), or a front end's mirrors
        let dest = tmp.join(pathname);
        std::fs::create_dir_all(dest.parent().unwrap())?;
        let mut tried = vec![];
        for base in self.archive_mirrors_for(pathname, Some(provides)) {
            let url = format!("{}/authors/id/{pathname}", base.trim_end_matches('/'));
            match self.http.download(&url, &dest) {
                Ok(true) => return Ok(dest),
                Ok(false) => tried.push(format!("{}: not found", crate::log::redact_uri(&url))),
                Err(e) => tried.push(crate::log::redact_uri(&format!("{url}: {e:#}"))),
            }
        }
        let sources = self.sources();
        if self.index_set().is_none() && self.mirror().is_some() && !sources.allows(crate::sources::Service::CpanIndex) {
            bail!("{pathname} isn't on the project's mirror, and {}: CPAN wasn't asked ({})", sources.why(), tried.join("; "));
        }
        bail!("{}", tried.join("; "))
    }

    /// `diff -v`: a git diff of "Dist\n  AUTHOR/Dist-1.0.tar.gz" listings.
    pub(super) fn text_diff(&self, old: &Snapshot, new: &Snapshot) {
        let mut dists: BTreeMap<String, [Option<String>; 2]> = BTreeMap::new();
        for (i, s) in [old, new].iter().enumerate() {
            for d in &s.dists {
                let path = strip_pause_prefix(&d.pathname);
                let info = d.info();
                dists.entry(info.dist).or_default()[i] = Some(path);
            }
        }
        let mut keys: Vec<&String> = dists.keys().collect();
        keys.sort_by_key(|k| k.to_lowercase());
        let mut text = [String::new(), String::new()];
        for k in keys {
            for i in 0..2 {
                if let Some(p) = &dists[k][i] {
                    text[i].push_str(&format!("{k}\n  {p}\n"));
                }
            }
        }
        let tmp = bead_home().join("tmp");
        let _ = std::fs::create_dir_all(&tmp);
        let files: Vec<PathBuf> = (0..2).map(|i| crate::atomic::temp_path(&tmp.join(format!("difftool-{i}")))).collect();
        for i in 0..2 {
            let _ = std::fs::write(&files[i], &text[i]);
        }
        let mut c = std::process::Command::new("git");
        c.arg("diff").arg("--no-index");
        if crate::event::color_ok(std::io::IsTerminal::is_terminal(&std::io::stdout())) {
            c.arg("--color");
        }
        if let Ok(out) = c.arg(&files[0]).arg(&files[1]).output() {
            print!("{}", String::from_utf8_lossy(&out.stdout));
        }
        for f in files {
            let _ = std::fs::remove_file(f);
        }
    }
}

/// A dist that differs between two snapshots: A(dded), D(eleted) or M(odified)
pub(super) struct SnapshotChange {
    pub(super) kind: char,
    pub(super) dist: String,
    pub(super) old: Option<ChangeSide>,
    pub(super) new: Option<ChangeSide>,
}

pub(super) struct ChangeSide {
    pub(super) version: String,
    pub(super) pathname: String,
    /// the commit a dist from git was built from
    pub(super) commit: Option<String>,
    /// the packages that snapshot says it provides: a pin on one says where its archive is
    pub(super) provides: Vec<String>,
}

impl SnapshotChange {
    /// How a changed dist differs: "0.32 -> 0.33"; for a dist from git that moved to
    /// another commit, "0.32: 3f2a9c1 -> 8b0e7d2" or "0.32 -> 0.33, 3f2a9c1 -> 8b0e7d2"
    pub(super) fn span(&self) -> String {
        let (Some(o), Some(n)) = (&self.old, &self.new) else { return String::new() };
        self.span_with(o, n, &o.version, &n.version)
    }

    fn span_with(&self, o: &ChangeSide, n: &ChangeSide, old_v: &str, new_v: &str) -> String {
        match crate::event::commit_change(o.commit.as_deref(), n.commit.as_deref()) {
            Some(c) if o.version == n.version => format!("{}: {c}", o.version),
            Some(c) => format!("{old_v} -> {new_v}, {c}"),
            None => format!("{old_v} -> {new_v}"),
        }
    }

    pub(super) fn summary(&self) -> String {
        let color = |code: u8, t: &str| {
            if crate::event::color_ok(std::io::IsTerminal::is_terminal(&std::io::stdout())) {
                format!("\x1b[{code}m{t}\x1b[0m")
            } else {
                t.to_string()
            }
        };
        match (&self.old, &self.new) {
            (None, Some(n)) => format!("{} {} ({})", color(33, "A"), self.dist, color(32, &n.version)),
            (Some(o), None) => format!("{} {} ({})", color(33, "D"), self.dist, color(31, &o.version)),
            (Some(o), Some(n)) => format!("{} {} ({})", color(32, "M"), self.dist, self.span_with(o, n, &color(31, &o.version), &color(32, &n.version))),
            _ => String::new(),
        }
    }
}

/// (distvname, version, pathname, git commit)
pub(super) type SideKey = (String, String, String, Option<String>);

/// The dists that differ between two snapshots. `commits`: a dist from git that moved to
/// another commit is a change too (the main CLI), not only another version (Carmel).
pub(super) fn snapshot_changes(old: &Snapshot, new: &Snapshot, commits: bool) -> Vec<SnapshotChange> {
    // dist name => [old, new] as (distvname, version, pathname); a dist from a url or git
    // has no pathname, so it goes by its snapshot name
    let mut dists: BTreeMap<String, [Option<SideKey>; 2]> = BTreeMap::new();
    let mut provides: BTreeMap<(String, usize), Vec<String>> = BTreeMap::new();
    for (i, s) in [old, new].iter().enumerate() {
        for d in &s.dists {
            let info = d.info();
            let key = if info.dist.is_empty() { d.name.clone() } else { info.dist.clone() };
            let commit = d.git.as_ref().filter(|_| commits).map(|g| g.rev.clone());
            provides.insert((key.clone(), i), d.provides.keys().cloned().collect());
            dists.entry(key).or_default()[i] = Some((info.distvname, info.version, d.pathname.clone(), commit));
        }
    }
    let mut keys: Vec<String> = dists.keys().cloned().collect();
    keys.sort_by_key(|k| k.to_lowercase());
    let side = |x: &Option<SideKey>, k: &str, i: usize| {
        x.as_ref().map(|(_, v, p, c)| ChangeSide { version: v.clone(), pathname: p.clone(), commit: c.clone(), provides: provides.get(&(k.to_string(), i)).cloned().unwrap_or_default() })
    };
    let mut out = vec![];
    for k in keys {
        let [o, n] = &dists[&k];
        let kind = match (o, n) {
            (Some(o), Some(n)) if o.0 == n.0 && o.2 == n.2 && o.3 == n.3 => continue,
            (None, Some(_)) => 'A',
            (Some(_), None) => 'D',
            (Some(_), Some(_)) => 'M',
            _ => continue,
        };
        out.push(SnapshotChange { kind, dist: k.clone(), old: side(o, &k, 0), new: side(n, &k, 1) });
    }
    out
}

pub(super) fn is_changelog(name: &str) -> bool {
    matches!(name.to_ascii_lowercase().as_str(), "changes" | "changelog" | "changes.md" | "changelog.md" | "changes.txt" | "history" | "history.md" | "news" | "changes.pod")
}

/// Whether a changelog line starts the entry for `version`: "0.32  2024-08-16",
/// "v0.32", "## [0.32] - ...", "Version 0.32", "0.32:".
pub(super) fn starts_entry(line: &str, version: &str) -> bool {
    let v = version.trim_start_matches('v');
    !v.is_empty()
        && line.split_whitespace().take(3).any(|w| {
            let w = w.trim_matches(|c: char| matches!(c, '#' | '*' | '-' | '[' | ']' | '(' | ')' | ':' | ',' | '=' | '\'' | '"'));
            w.strip_prefix('v').unwrap_or(w) == v
        })
}

/// What `new` adds over `old`, for a changelog. By version first: from the line that starts
/// `new_v`'s entry to the one that starts `old_v`'s (newest first or last). Else by text:
/// past the lines both start with (the title), up to where `new` goes on as `old` did
/// (three lines in a row).
pub(super) fn changelog_added<'a>(old: &str, new: &'a str, old_v: &str, new_v: &str) -> Vec<&'a str> {
    let o: Vec<&str> = old.lines().collect();
    let n: Vec<&'a str> = new.lines().collect();
    let trim = |mut v: Vec<&'a str>| {
        while v.last().is_some_and(|l| l.trim().is_empty()) {
            v.pop();
        }
        while v.first().is_some_and(|l| l.trim().is_empty()) {
            v.remove(0);
        }
        v
    };
    if let (Some(a), Some(b)) = (n.iter().position(|l| starts_entry(l, new_v)), n.iter().position(|l| starts_entry(l, old_v))) {
        if a < b {
            return trim(n[a..b].to_vec());
        }
        // newest last: from just after the old entry's end, which is the next entry's start
        let after = (b + 1..n.len()).find(|&i| i >= a || starts_entry_any(n[i])).unwrap_or(a);
        return trim(n[after.min(a)..].to_vec());
    }
    let mut p = 0;
    while p < o.len() && p < n.len() && o[p].trim_end() == n[p].trim_end() {
        p += 1;
    }
    let rest = &o[p..];
    let key: Vec<&str> = rest.iter().map(|l| l.trim_end()).filter(|l| !l.trim().is_empty()).take(3).collect();
    let mut end = n.len();
    if !key.is_empty() {
        'scan: for q in p..n.len() {
            let mut k = 0;
            for l in &n[q..] {
                let l = l.trim_end();
                if l.trim().is_empty() {
                    continue;
                }
                if l != key[k] {
                    continue 'scan;
                }
                k += 1;
                if k == key.len() {
                    end = q;
                    break 'scan;
                }
            }
        }
    }
    trim(n[p..end].to_vec())
}

/// A line that looks like the start of some version's entry: a version number among its
/// first words
pub(super) fn starts_entry_any(line: &str) -> bool {
    !line.starts_with([' ', '\t'])
        && line.split_whitespace().take(3).any(|w| {
            let w = w.trim_matches(|c: char| matches!(c, '#' | '*' | '-' | '[' | ']' | '(' | ')' | ':' | ','));
            let w = w.strip_prefix('v').unwrap_or(w);
            w.contains('.') && w.chars().all(|c| c.is_ascii_digit() || c == '.' || c == '_')
        })
}
