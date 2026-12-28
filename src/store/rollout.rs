//! Installing artifacts into a lib (a rollout): where each blib directory goes (`Layout`),
//! the copy through the target perl's ExtUtils::Install, and the files two dists both install.

use super::*;

/// Where each blib directory installs.
#[derive(Clone, Debug)]
pub struct Layout {
    pub lib: PathBuf,
    pub arch: PathBuf,
    pub bin: PathBuf,
    pub script: PathBuf,
    pub man1: Option<PathBuf>,
    pub man3: Option<PathBuf>,
}

impl Layout {
    /// An install base (local::lib / -L): lib/perl5, lib/perl5/$archname, bin, man.
    pub fn base(base: &Path, archname: &str) -> Layout {
        let lib = base.join("lib/perl5");
        Layout {
            arch: lib.join(archname),
            lib,
            bin: base.join("bin"),
            script: base.join("bin"),
            man1: Some(base.join("man/man1")),
            man3: Some(base.join("man/man3")),
        }
    }

    /// The perl's site directories (installsitelib and friends), as a global install uses.
    /// CARAVAN_TEST_SITE_DIR (for caravan's own tests) stands an install base in for them.
    pub fn site(perl: &crate::perl::Perl) -> Option<Layout> {
        if let Some(d) = test_site_dir() {
            return Some(Layout::base(&d, &perl.archname));
        }
        let dir = |k: &str| Some(perl.cfg(k)).filter(|v| !v.is_empty()).map(PathBuf::from);
        let bin = dir("installsitebin")?;
        Some(Layout {
            lib: dir("installsitelib")?,
            arch: dir("installsitearch")?,
            script: dir("installsitescript").unwrap_or_else(|| bin.clone()),
            bin,
            man1: dir("installsiteman1dir"),
            man3: dir("installsiteman3dir"),
        })
    }

    /// Can we install here? (the lib, arch, bin and script dirs, or their nearest existing parents, are writable)
    pub fn writable(&self) -> bool {
        [&self.lib, &self.arch, &self.bin, &self.script].iter().all(|d| {
            let mut p: &Path = d;
            loop {
                if p.exists() {
                    return crate::platform::writable(p);
                }
                match p.parent() {
                    Some(q) => p = q,
                    None => return false,
                }
            }
        })
    }
}

/// One artifact for rollout_all.
pub struct Rollout {
    pub dir: PathBuf,
    /// write a .packlist of the installed files here
    pub packlist: Option<PathBuf>,
    /// install blib/meta's install.json and MYMETA.json here (`<arch>/.meta/<dist>`), as cpm's
    /// _install_blib_meta does
    pub meta: Option<PathBuf>,
    /// install only `meta`: the dist's own `make install` put its files in place
    pub meta_only: bool,
}

/// Runs ExtUtils::Install::install from each artifact's directory, as Carmel's rollout does:
/// one JSON request on stdin, one JSON line per artifact on stdout (its output, which
/// ExtUtils::Install prints, goes to /dev/null).
pub(super) const ROLLOUT_PL: &str = r#"
use strict;
use ExtUtils::Install ();
use File::Copy ();
use File::Path ();
use JSON::PP ();
my $req = JSON::PP::decode_json(do { local $/; <STDIN> });
my $json = JSON::PP->new->canonical;
my $devnull = $^O eq 'MSWin32' ? 'NUL' : '/dev/null';
open my $null, ">", $devnull or die "$devnull: $!";
$| = 1;
for my $job (@{ $req->{jobs} }) {
    my %from_to = %{ $req->{map} };
    $from_to{write} = $job->{packlist} if defined $job->{packlist};
    my (%result, $err);
    # Another process rebuilding the same dist swaps its artifact in and deletes this one
    # (store::import): then ExtUtils::Install, reading a cwd that's gone, installs nothing
    # and says nothing. When the artifact's path no longer names the directory read, do it
    # again from what's there now.
    ATTEMPT: for my $attempt (1 .. 5) {
        %result = ();
        undef $err;
        if (chdir $job->{dir}) {
            my @read = (stat ".")[0, 1];
            my $old = select $null;
            eval {
                ExtUtils::Install::install(\%from_to, 0, 0, 0, undef, 1, \%result) unless $job->{meta_only};
                if (defined $job->{meta}) {
                    # cpanm's two files, not the rest of blib/meta (caravan's manifest of the build),
                    # copied as ExtUtils::Install would: the source's mtime, read-only
                    File::Path::mkpath($job->{meta});
                    for my $f (qw(install.json MYMETA.json)) {
                        my @st = stat "blib/meta/$f" or next;
                        my $to = "$job->{meta}/$f";
                        unlink $to;
                        File::Copy::copy("blib/meta/$f", $to) or die "copying blib/meta/$f: $!";
                        utime $st[8], $st[9], $to;
                        chmod 0444 | ($st[2] & 0111 ? 0111 : 0), $to;
                    }
                }
                1;
            } or $err = "$@" || "failed";
            select $old;
            my @now = (stat $job->{dir})[0, 1];
            chdir "/";
            if (!@now || "@now" ne "@read") {
                $err = "$job->{dir} was replaced while it was installed";
                select undef, undef, undef, 0.05;
                next ATTEMPT;
            }
        } else {
            $err = "chdir $job->{dir}: $!";
            # between the two renames of a replace that couldn't swap
            if ($attempt < 5) { select undef, undef, undef, 0.05; next ATTEMPT }
        }
        last ATTEMPT;
    }
    print $json->encode({ dir => $job->{dir}, files => [ sort keys %{ $result{install} || {} } ], error => $err }), "\n";
}
"#;

/// The files warned about in this run: each once, as the main CLI checks @INC and then local/
pub(super) static WARNED: std::sync::Mutex<Option<std::collections::HashSet<String>>> = std::sync::Mutex::new(None);

/// Install artifacts' blib directories into `layout` with the perl's own ExtUtils::Install:
/// the dist's INSTALL.SKIP, blib/lib going to the arch dir when blib/arch has files,
/// modes and mtimes are all ExtUtils::Install's. Then links into the artifact repository in XS modules are
/// rewritten (relink_macho / relink_elf). Returns each artifact's installed files, in order.
///
/// A few perls share the work; artifacts that ship the same file go to the same one, in
/// reverse order, so the first of them in `jobs` wins, as the first on @INC does (Carton
/// #293). Each such file is warned about (`warn_clashes`).
pub fn rollout_all(perl: &Path, jobs: &[Rollout], layout: &Layout, settings: &crate::settings::Settings) -> Vec<Result<Vec<PathBuf>>> {
    let manifests: Vec<Manifest> = jobs.iter().map(|j| Manifest::read(&j.dir).unwrap_or_else(|| Manifest::scan(&j.dir))).collect();
    let n = if settings.disabled("par-rollout") { 1 } else { std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4).min(4) };
    let chunks = rollout_chunks(&manifests, n);
    if jobs.len() > 1 {
        let dirs: Vec<&Path> = jobs.iter().map(|j| j.dir.as_path()).collect();
        warn_clashes(&dirs, &manifests, false);
    }
    let mut map = serde_json::Map::new();
    for (d, to) in [("lib", Some(&layout.lib)), ("arch", Some(&layout.arch)), ("script", Some(&layout.script)), ("bin", Some(&layout.bin)), ("libdoc", layout.man3.as_ref()), ("bindoc", layout.man1.as_ref())] {
        if let Some(to) = to {
            map.insert(format!("blib/{d}"), to.display().to_string().into());
        }
    }
    let run = |idx: &[usize]| -> Vec<(usize, Result<Vec<PathBuf>>)> {
        let req = serde_json::json!({
            "map": map,
            "jobs": idx.iter().map(|&i| serde_json::json!({"dir": jobs[i].dir.display().to_string(), "packlist": jobs[i].packlist.as_ref().map(|p| p.display().to_string()), "meta": jobs[i].meta.as_ref().map(|p| p.display().to_string()), "meta_only": jobs[i].meta_only})).collect::<Vec<_>>(),
        });
        let out = (|| -> Result<std::process::Output> {
            use std::io::Write;
            let mut child = std::process::Command::new(perl)
                .arg("-e")
                .arg(ROLLOUT_PL)
                .env_remove("PERL5LIB")
                .env_remove("DESTDIR")
                .env_remove("PERL_INSTALL_ROOT")
                .stdin(std::process::Stdio::piped())
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::piped())
                .spawn()
                .with_context(|| format!("running {}", perl.display()))?;
            child.stdin.take().unwrap().write_all(req.to_string().as_bytes())?;
            Ok(child.wait_with_output()?)
        })();
        let out = match out {
            Ok(o) => o,
            Err(e) => return idx.iter().map(|&i| (i, Err(anyhow!("{e:#}")))).collect(),
        };
        let mut lines = String::from_utf8_lossy(&out.stdout).lines().map(String::from).collect::<Vec<_>>().into_iter();
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        idx.iter()
            .map(|&i| {
                let r = match lines.next().and_then(|l| serde_json::from_str::<Value>(&l).ok()) {
                    Some(v) if v["error"].is_string() => Err(anyhow!("{}", v["error"].as_str().unwrap_or_default().trim())),
                    Some(v) => Ok(v["files"].as_array().into_iter().flatten().filter_map(|f| f.as_str().map(PathBuf::from)).collect()),
                    None => Err(anyhow!("ExtUtils::Install didn't finish: {}", if stderr.is_empty() { "no output" } else { &stderr })),
                };
                (i, r)
            })
            .collect()
    };
    let mut results: Vec<Option<Result<Vec<PathBuf>>>> = (0..jobs.len()).map(|_| None).collect();
    if chunks.len() <= 1 {
        for (i, r) in chunks.first().map(|c| run(c)).unwrap_or_default() {
            results[i] = Some(r);
        }
    } else {
        std::thread::scope(|s| {
            let hs: Vec<_> = chunks.iter().map(|c| s.spawn(|| run(c))).collect();
            for h in hs {
                for (i, r) in h.join().unwrap_or_default() {
                    results[i] = Some(r);
                }
            }
        });
    }
    let results: Vec<Result<Vec<PathBuf>>> = results
        .into_iter()
        .zip(jobs.iter().zip(&manifests))
        .map(|(r, (job, manifest))| match r.unwrap_or_else(|| Err(anyhow!("not installed"))) {
            // an install that silently did nothing (a cwd gone) mustn't pass
            Ok(files) if !job.meta_only => match missing_files(&job.dir, manifest, layout).as_slice() {
                [] => Ok(files),
                [first, rest @ ..] => Err(anyhow!(
                    "ExtUtils::Install didn't put its files in place: {} isn't installed{}",
                    first.display(),
                    if rest.is_empty() { String::new() } else { format!(" (nor {} more)", rest.len()) }
                )),
            },
            r => r,
        })
        .collect();
    for ((job, manifest), r) in jobs.iter().zip(&manifests).zip(&results) {
        if let Ok(files) = r {
            relink(&job.dir, manifest, layout, files);
        }
    }
    results
}

/// The files of an artifact's blib (by its manifest, as blib/...) that aren't where ExtUtils::Install
/// puts them in `layout`: blib/lib's in the lib or, when blib/arch has files, the arch dir;
/// man pages aren't checked (a layout may have none), nor a dist with an INSTALL.SKIP
pub(super) fn missing_files(dir: &Path, manifest: &Manifest, layout: &Layout) -> Vec<PathBuf> {
    if dir.join("INSTALL.SKIP").exists() {
        return vec![];
    }
    let mut missing = vec![];
    for (d, roots) in [("lib", vec![&layout.lib, &layout.arch]), ("arch", vec![&layout.arch]), ("script", vec![&layout.script]), ("bin", vec![&layout.bin])] {
        for f in manifest.files(d) {
            if !roots.iter().any(|r| r.join(f).symlink_metadata().is_ok()) {
                missing.push(Path::new("blib").join(d).join(f));
            }
        }
    }
    missing
}

/// Where each blib directory of an artifact goes in `layout`, as ExtUtils::Install decides:
/// when blib/arch has anything, blib/lib goes to the arch dir too.
pub(super) fn blib_targets<'a>(manifest: &Manifest, layout: &'a Layout) -> impl Fn(&str) -> Option<PathBuf> + 'a {
    let lib_to_arch = manifest.files("arch").iter().any(|rel| Path::new(rel).file_name().is_some_and(|n| n != ".exists"));
    move |d: &str| match d {
        "lib" if lib_to_arch => Some(layout.arch.clone()),
        "lib" => Some(layout.lib.clone()),
        "arch" => Some(layout.arch.clone()),
        "script" => Some(layout.script.clone()),
        "bin" => Some(layout.bin.clone()),
        "libdoc" => layout.man3.clone(),
        _ => layout.man1.clone(),
    }
}

/// Split artifacts into at most `n` lists for parallel rollout. Artifacts that share a file
/// (same path under lib/arch, bin/script or a man dir) stay in one list, in reverse order,
/// so the first one's copy is the one left in place; the lists are balanced by file count.
pub(super) fn rollout_chunks(manifests: &[Manifest], n: usize) -> Vec<Vec<usize>> {
    let mut parent: Vec<usize> = (0..manifests.len()).collect();
    fn find(p: &mut [usize], mut i: usize) -> usize {
        while p[i] != i {
            p[i] = p[p[i]];
            i = p[i];
        }
        i
    }
    let mut owner: std::collections::HashMap<String, usize> = Default::default();
    for (i, m) in manifests.iter().enumerate() {
        for (d, files) in &m.dirs {
            let group = match d.as_str() {
                "lib" | "arch" => "lib",
                "script" | "bin" => "bin",
                other => other,
            };
            for rel in files {
                match owner.entry(format!("{group}/{rel}")) {
                    std::collections::hash_map::Entry::Vacant(e) => {
                        e.insert(i);
                    }
                    std::collections::hash_map::Entry::Occupied(e) => {
                        let (a, b) = (find(&mut parent, *e.get()), find(&mut parent, i));
                        parent[a.max(b)] = a.min(b);
                    }
                }
            }
        }
    }
    let mut groups: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    for i in 0..manifests.len() {
        let r = find(&mut parent, i);
        groups.entry(r).or_default().push(i);
    }
    let size = |g: &[usize]| g.iter().map(|&i| manifests[i].dirs.values().map(Vec::len).sum::<usize>()).sum::<usize>() + 1;
    let mut gs: Vec<Vec<usize>> = groups.into_values().collect();
    gs.sort_by_key(|g| std::cmp::Reverse(size(g)));
    let mut chunks: Vec<(usize, Vec<usize>)> = (0..n.max(1)).map(|_| (0, vec![])).collect();
    for g in gs {
        let c = chunks.iter_mut().min_by_key(|(load, _)| *load).unwrap();
        c.0 += size(&g);
        c.1.extend(g);
    }
    chunks
        .into_iter()
        .filter(|(_, c)| !c.is_empty())
        .map(|(_, mut c)| {
            c.sort_by(|a, b| b.cmp(a));
            c
        })
        .collect()
}

/// Where an artifact's files install, as (place, path under it): blib/lib goes to the arch
/// dir when blib/arch has files, script and bin both to bin/. Man pages aren't counted:
/// they follow the modules.
pub(super) fn install_keys(m: &Manifest) -> impl Iterator<Item = (&'static str, &str)> {
    let lib_to_arch = m.files("arch").iter().any(|rel| Path::new(rel).file_name().is_some_and(|n| n != ".exists"));
    m.dirs.iter().flat_map(move |(d, files)| {
        let to = match d.as_str() {
            "lib" if lib_to_arch => Some("arch"),
            "lib" => Some("lib"),
            "arch" => Some("arch"),
            "script" | "bin" => Some("bin"),
            _ => None,
        };
        to.into_iter().flat_map(move |to| files.iter().map(move |rel| (to, rel.as_str())))
    })
}

/// How a clash names the file: as under lib/perl5 (or the arch dir), or bin/...
pub(super) fn clash_file(to: &str, rel: &str) -> String {
    if to == "bin" { format!("bin/{rel}") } else { rel.to_string() }
}

/// The files that more than one of `manifests` installs to the same place: each file with
/// the artifacts that write it, in their order. Not an artifact with an INSTALL.SKIP
/// (`skip`), whose blib isn't what it installs.
pub fn file_clashes(manifests: &[Manifest], skip: impl Fn(usize) -> bool) -> Vec<(String, Vec<usize>)> {
    let mut first: HashMap<(&str, &str), usize> = HashMap::new();
    let mut clashes: BTreeMap<(&str, &str), Vec<usize>> = BTreeMap::new();
    for (i, m) in manifests.iter().enumerate() {
        if skip(i) {
            continue;
        }
        for key in install_keys(m) {
            match first.entry(key) {
                std::collections::hash_map::Entry::Vacant(e) => {
                    e.insert(i);
                }
                std::collections::hash_map::Entry::Occupied(e) if *e.get() != i => {
                    let w = clashes.entry(key).or_insert_with(|| vec![*e.get()]);
                    if w.last() != Some(&i) {
                        w.push(i);
                    }
                }
                std::collections::hash_map::Entry::Occupied(_) => {}
            }
        }
    }
    clashes.into_iter().map(|((to, rel), w)| (clash_file(to, rel), w)).collect()
}

/// The warning for a file `names` (dist names) all install, `used`'s copy being the one in
/// place; None when it was said already
pub(super) fn clash_line(file: &str, names: &[String], used: &str) -> Option<String> {
    if !WARNED.lock().unwrap().get_or_insert_with(Default::default).insert(file.to_string()) {
        return None;
    }
    let by = match names {
        [a, b] => format!("both {a} and {b}"),
        [rest @ .., end] => format!("{} and {end}", rest.join(", ")),
        [] => String::new(),
    };
    Some(format!("! {file} is installed by {by}; using {used}'s\n"))
}

pub(super) fn print_clashes(text: &str) {
    if !text.is_empty() && !crate::event::errors_only() {
        crate::event::above_line(|| eprint!("{text}"));
    }
}

pub(super) fn dist_name(dir: &Path) -> String {
    dir.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()
}

/// Say which files more than one of the artifacts in `dirs` installs (Carton #293: an Alt::
/// dist and the dist it replaces), once per file, with whose copy is used: the first one's
/// (a rollout, as on @INC), or the last one's (`last`: one `make install` after another).
pub fn warn_clashes(dirs: &[&Path], manifests: &[Manifest], last: bool) {
    let mut text = String::new();
    for (file, w) in file_clashes(manifests, |i| dirs[i].join("INSTALL.SKIP").exists()) {
        let names: Vec<String> = w.iter().map(|&i| dist_name(dirs[i])).collect();
        let used = if last { names.last() } else { names.first() }.cloned().unwrap_or_default();
        text.extend(clash_line(&file, &names, &used));
    }
    print_clashes(&text);
}

/// The packlist path ExtUtils::MakeMaker uses for an artifact's main package.
pub fn packlist_path(a: &Artifact, layout: &Layout) -> PathBuf {
    layout.arch.join("auto").join(a.package().replace("::", "/")).join(".packlist")
}

/// Where an artifact's install record goes in `layout`: cpanm's `<arch>/.meta/<dist>`
pub fn meta_dir(a: &Artifact, layout: &Layout) -> PathBuf {
    layout.arch.join(".meta").join(a.path.file_name().unwrap_or_default())
}

#[cfg(test)]
mod clash_tests {
    use super::{file_clashes, rollout_chunks, Manifest};

    fn m(dirs: &[(&str, &[&str])]) -> Manifest {
        Manifest { dirs: dirs.iter().map(|(d, f)| (d.to_string(), f.iter().map(|s| s.to_string()).collect())).collect() }
    }

    #[test]
    fn clashes() {
        let ms = [
            m(&[("lib", &["Crypt/RSA.pm", "Alt/Crypt/RSA/BigInt.pm"]), ("libdoc", &["Crypt::RSA.3pm"])]),
            m(&[("lib", &["Crypt/RSA.pm", "Crypt/RSA/Key.pm"]), ("libdoc", &["Crypt::RSA.3pm"]), ("script", &["rsa"])]),
            m(&[("bin", &["rsa"])]),
            // blib/lib goes to the arch dir with blib/arch: not the same file
            m(&[("lib", &["Crypt/RSA.pm"]), ("arch", &["auto/Crypt/RSA/RSA.bundle"])]),
        ];
        assert_eq!(file_clashes(&ms, |_| false), vec![("bin/rsa".to_string(), vec![1, 2]), ("Crypt/RSA.pm".to_string(), vec![0, 1])]);
        assert_eq!(file_clashes(&ms, |i| i == 0), vec![("bin/rsa".to_string(), vec![1, 2])], "an INSTALL.SKIP dist is left out");
    }

    #[test]
    fn chunks_put_the_first_writer_last() {
        let ms = [m(&[("lib", &["A.pm"])]), m(&[("lib", &["B.pm"])]), m(&[("lib", &["A.pm"])])];
        let chunks = rollout_chunks(&ms, 1);
        assert_eq!(chunks, vec![vec![2, 1, 0]]);
        let chunks = rollout_chunks(&ms, 4);
        assert!(chunks.contains(&vec![2, 0]), "{chunks:?}");
    }
}
