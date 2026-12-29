//! Entry points for the fuzz targets in `fuzz/` (see fuzz/README.md), one per parser that
//! reads bytes caravan didn't write. Compiled only under `--cfg fuzzing`, which cargo-fuzz sets
//! when it builds this crate as a library.
//!
//! Each function takes a fuzzer's input and returns; a panic, a hang or a broken invariant
//! is a finding.

use crate::requirements::Requirement;
use crate::version::Version;
use std::path::{Path, PathBuf};

/// A directory of this process's own for the targets that need files
fn scratch(name: &str) -> PathBuf {
    std::env::temp_dir().join(format!("caravan-fuzz-{}", std::process::id())).join(name)
}

fn fresh(name: &str) -> PathBuf {
    let dir = scratch(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// cpanfile: what the perl shim reports of one (`cpanfile::from_json`, when the input is
/// JSON), and the text scanner `caravan add`/`remove` and script blocks use (cpanfile_edit)
pub fn cpanfile(data: &[u8]) {
    let Ok(text) = std::str::from_utf8(data) else { return };
    if let Ok(v) = serde_json::from_str::<serde_json::Value>(text) {
        if let Ok(cf) = crate::cpanfile::from_json(&v) {
            let features: Vec<String> = cf.features.iter().map(|f| f.name.clone()).collect();
            let _ = cf.prereqs_with(&features);
            let _ = cf.requires_perl();
            for m in cf.options.keys() {
                let o = cf.options_for(m).unwrap();
                let _ = (o.build_key(), o.build_options_json());
            }
        }
        let _ = crate::cpanfile_edit::Lines::from_json(&v);
        return;
    }
    let _ = crate::cpanfile_edit::absolute_paths(text, Path::new("/project"));
    // the first line names what to add and remove; the rest is the cpanfile
    let (spec, body) = text.split_once('\n').unwrap_or((text, ""));
    let _ = crate::target::parse_lib(spec);
    let _ = crate::target::parse_add(spec, |_| None);
    let lines = crate::cpanfile_edit::Lines::default();
    let adds: Vec<_> = crate::cpanfile_edit::parse_spec(spec).ok().map(|s| ("runtime".to_string(), s)).into_iter().collect();
    for text in [body, text] {
        if let Ok(out) = crate::cpanfile_edit::edit_with("cpanfile", text, &lines, &adds, &[]) {
            // an edit keeps every line that was there
            assert!(out.len() >= text.len() || adds.is_empty(), "an add shortened the cpanfile");
        }
        let _ = crate::cpanfile_edit::edit_with("cpanfile", text, &lines, &[], &[spec.to_string()]);
    }
}

/// cpanfile.snapshot: parse, and what's parsed is written and read back the same
pub fn snapshot(data: &[u8]) {
    let Ok(text) = std::str::from_utf8(data) else { return };
    let Ok(snap) = crate::snapshot::parse(text) else { return };
    for d in &snap.dists {
        let _ = d.info();
        for m in d.provides.keys() {
            assert!(snap.find_module(m).is_some(), "a provided package isn't indexed");
        }
    }
    let out = snap.emit();
    let again = crate::snapshot::parse(&out).unwrap_or_else(|e| panic!("emitted snapshot doesn't parse: {e}\n{out}"));
    assert_eq!(out, again.emit(), "snapshot changes when written again");
}

fn meta_value(v: &serde_json::Value) {
    let m = crate::meta::Meta::from_value(v);
    let features: Vec<String> = m.features.iter().map(|f| f.name.clone()).collect();
    let _ = m.effective_prereqs(&[]);
    if let Ok(p) = m.effective_prereqs(&features) {
        let _ = p.merged_requirements(&["configure", "build", "test", "runtime"], "requires", None);
    }
}

/// META.json / MYMETA.json
pub fn meta_json(data: &[u8]) {
    let text = String::from_utf8_lossy(data);
    if let Ok(v) = serde_json::from_str(&text) {
        meta_value(&v);
    }
}

/// META.yml / MYMETA.yml: the YAML reader, then the same as META.json
pub fn meta_yaml(data: &[u8]) {
    let text = String::from_utf8_lossy(data);
    if let Ok(docs) = crate::meta::yaml_documents(&text) {
        for v in &docs {
            meta_value(v);
        }
    }
}

/// Versions and requirement ranges, one per line (the first four lines): parsing, the
/// ordering's consistency, and a requirement printing as one that reads back the same
pub fn version(data: &[u8]) {
    use std::cmp::Ordering;
    let Ok(text) = std::str::from_utf8(data) else { return };
    let strs: Vec<&str> = text.split('\n').take(4).collect();
    let vs: Vec<Version> = strs
        .iter()
        .filter_map(|s| {
            let v = Version::parse(s);
            if crate::version::is_lax(s) {
                assert!(v.is_some(), "is_lax, but doesn't parse: {s:?}");
            }
            v
        })
        .collect();
    for v in &vs {
        let c = v.canonical();
        let _ = (v.to_string(), v.is_zero(), v.parts().len());
        let back = Version::parse(&c).unwrap_or_else(|| panic!("canonical form doesn't parse: {c:?}"));
        assert_eq!(&back, v, "canonical form {c:?} is another version than {v}");
        assert_eq!(v.cmp(v), Ordering::Equal);
    }
    for a in &vs {
        for b in &vs {
            assert_eq!(a.cmp(b), b.cmp(a).reverse(), "{a} and {b} don't compare the same both ways");
            assert_eq!(a == b, a.cmp(b) == Ordering::Equal);
            for c in &vs {
                if a <= b && b <= c {
                    assert!(a <= c, "{a} <= {b} <= {c}, but not {a} <= {c}");
                }
            }
        }
    }
    let mut map = std::collections::BTreeMap::new();
    for s in &strs {
        let _ = crate::requirements::check_versions(s);
        let _ = crate::requirements::display(s);
        let _ = crate::requirements::try_add_to(&mut map, "M", s);
        let _ = crate::requirements::merge_strings(strs[0], s);
        let Ok(r) = Requirement::parse(s) else { continue };
        let shown = r.as_string();
        let back = Requirement::parse(&shown).unwrap_or_else(|e| panic!("{s:?} prints as {shown:?}, which doesn't parse: {e}"));
        assert_eq!(back.as_string(), shown, "{s:?} prints as {shown:?}, which prints differently again");
        for v in &vs {
            assert_eq!(r.accepts(v), back.accepts(v), "{s:?} and its printed form {shown:?} differ on {v}");
        }
        let _ = (r.is_any(), r.accepts_str(strs[0]));
        let mut merged = r.clone();
        if let Ok(other) = Requirement::parse(strs[0])
            && merged.try_merge(&other).is_ok()
        {
            // a merge only narrows
            for v in &vs {
                assert!(!merged.accepts(v) || (r.accepts(v) && other.accepts(v)), "merging {s:?} and {:?} accepts {v}, which one of them refuses", strs[0]);
            }
        }
    }
}

/// 02packages: the parser, and the sorted lookup table built from the same text, which has
/// to answer every lookup as the parsed index does; then that table with the input's bytes
/// as its records, which a lookup has to survive
pub fn index(data: &[u8]) {
    use crate::index::PackagesIndex;
    use std::io::Write;
    let text = String::from_utf8_lossy(data);
    let idx = PackagesIndex::parse(&text);
    let mut names: Vec<&str> = text.lines().filter_map(|l| l.split_whitespace().next()).take(64).collect();
    names.push("Foo::Bar");
    let answers = |idx: &PackagesIndex| -> Vec<String> {
        let mut out = vec![format!("{} {}", idx.is_empty(), idx.has_release())];
        for n in &names {
            out.push(format!("{n}: {:?} {:?}", idx.lookup(n), idx.lookup_checked(n).map_err(|_| ())));
        }
        out
    };
    let want = answers(&idx);
    let dir = fresh("index");
    let gz = dir.join("02packages.details.txt.gz");
    let mut enc = flate2::write::GzEncoder::new(vec![], flate2::Compression::fast());
    enc.write_all(text.as_bytes()).unwrap();
    std::fs::write(&gz, enc.finish().unwrap()).unwrap();
    // built, then read back from the file it left
    for _ in 0..2 {
        let table = PackagesIndex::load_file(&gz).unwrap();
        assert_eq!(answers(&table), want, "the lookup table answers differently from the parsed index");
    }
    let table = gz.with_extension("table");
    let Ok(written) = std::fs::read(&table) else { return };
    let header = written.split(|&b| b == b'\n').next().unwrap();
    std::fs::write(&table, [header, b"\n", data].concat()).unwrap();
    let _ = answers(&PackagesIndex::load_file(&gz).unwrap());
}

/// A distribution's file name or PAUSE path (CPAN::DistnameInfo)
pub fn distname(data: &[u8]) {
    let Ok(s) = std::str::from_utf8(data) else { return };
    let (dist, version) = crate::dist::distname_info(s);
    let _ = (dist.len(), version.len());
    let info = crate::dist::DistnameInfo::new(s);
    let _ = format!("{} {} {} {}", info.cpanid, info.filename, info.dist, info.version);
    let _ = crate::dist::strip_archive_ext(s);
    let expanded = crate::dist::expand_pause_path(s);
    if let Ok(p) = crate::dist::check_pause_path(s) {
        // a path that's accepted stays under authors/id
        assert!(!p.split('/').any(|c| c == ".." || c.is_empty()) && !p.starts_with('/'), "accepted PAUSE path {p:?}");
    }
    let _ = crate::dist::check_pause_path(&expanded);
    let _ = crate::dist::safe_component(s);
    let _ = crate::dist::lexical_normalize(Path::new(s));
    let _ = crate::cooldown::dist_name(s);
    let _ = crate::snapshot::GitSource::parse(s).map(|g| g.pathname());
    let _ = crate::dist::Dist::cpan(s, None, &["https://cpan.example/".to_string()]);
}

/// Unpack an archive named `name` (which decides tar or zip when its first bytes don't)
/// into a directory, then check that nothing else changed and that no symlink in it points
/// out of it
fn unpack(data: &[u8], name: &str) {
    use std::os::unix::fs::MetadataExt;
    let root = fresh(&format!("unpack-{name}"));
    let dest = root.join("dest");
    std::fs::create_dir(&dest).unwrap();
    let canary = root.join("canary");
    std::fs::write(&canary, b"canary").unwrap();
    let archive = root.join(name);
    std::fs::write(&archive, data).unwrap();

    let _ = crate::unpack::read_top_file(&archive, |_| true);
    let unpacked = crate::unpack::unpack(&archive, &dest, &crate::settings::Settings::default());
    if let Ok(dir) = &unpacked {
        assert!(dir.starts_with(&dest) && dir != &dest, "unpacked to {}", dir.display());
        let _ = crate::unpack::take_warnings(dir);
    }

    let mut names: Vec<String> = std::fs::read_dir(&root).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
    names.sort();
    let mut want = vec!["canary".to_string(), "dest".to_string(), name.to_string()];
    want.sort();
    assert_eq!(names, want, "something was written next to the unpack directory");
    assert_eq!(std::fs::read(&canary).unwrap(), b"canary", "a file outside the unpack directory changed");
    assert_eq!(std::fs::symlink_metadata(&canary).unwrap().nlink(), 1, "a file outside the unpack directory was linked to");
    assert_eq!(std::fs::read(&archive).unwrap(), data, "the archive changed");
    assert!(std::fs::symlink_metadata(&dest).unwrap().is_dir(), "the unpack directory was replaced");

    fn walk(dest: &Path, dir: &Path) {
        for e in std::fs::read_dir(dir).unwrap() {
            let path = e.unwrap().path();
            let m = std::fs::symlink_metadata(&path).unwrap();
            if m.is_symlink() {
                let target = std::fs::read_link(&path).unwrap();
                assert!(!target.is_absolute(), "{} links to {}", path.display(), target.display());
                let to = crate::dist::lexical_normalize(&path.parent().unwrap().join(&target));
                assert!(to.starts_with(dest), "{} links to {}, outside the unpack directory", path.display(), target.display());
                // and where it leads on disk, through any other link
                if let Ok(real) = std::fs::canonicalize(&path) {
                    assert!(real.starts_with(std::fs::canonicalize(dest).unwrap()), "{} leads to {}", path.display(), real.display());
                }
            } else if m.is_dir() {
                walk(dest, &path);
            } else {
                assert!(m.is_file(), "{} is a special file", path.display());
            }
        }
    }
    walk(&dest, &dest);
}

/// A tar archive: plain, gzip or bzip2 by its first bytes
pub fn unpack_tar(data: &[u8]) {
    unpack(data, "Dist-1.0.tar.gz");
}

/// A zip archive
pub fn unpack_zip(data: &[u8]) {
    unpack(data, "Dist-1.0.zip");
}

/// A distroprefs YAML file: its documents' matchers, and what each recipe does
pub fn distroprefs(data: &[u8]) {
    let Ok(text) = std::str::from_utf8(data) else { return };
    // nothing to load: skip the file work (most of a fuzzer's inputs)
    if crate::meta::yaml_documents(text).is_err() {
        return;
    }
    let dir = fresh("distroprefs");
    std::fs::write(dir.join("fuzz.yml"), data).unwrap();
    let prefs = crate::distroprefs::Prefs::load(&[dir]);
    let _ = (prefs.check(), prefs.take_load_warnings());
    for a in prefs.apply_all() {
        let _ = (a.changes_build(), a.info_json());
        for phase in crate::distroprefs::PHASES {
            let _ = (a.env_for(phase), a.args_for(phase));
        }
        let _ = crate::distroprefs::build_key(None, Some(&a));
    }
    let perl = crate::perl::Perl { path: "/usr/bin/perl".into(), version: "5.040000".into(), archname: "darwin-2level".into(), config: Default::default(), inc: vec![] };
    // matching, without the documents that ask perl for %Config
    if !text.contains("perlconfig") {
        let _ = prefs.for_pathname(Some("M/MI/MIYAGAWA/Plack-1.0050.tar.gz"), &perl);
    }
}

/// A CPAN author directory's CHECKSUMS, and the dates and durations the cooldown reads
pub fn checksums(data: &[u8]) {
    let text = String::from_utf8_lossy(data);
    if let Some(dates) = crate::cooldown::parse_checksums(&text) {
        let _ = dates.len();
    }
    let _ = crate::pause::verify(data);
    let first = text.lines().next().unwrap_or("");
    let _ = crate::cooldown::parse_date(first).map(crate::cooldown::age);
    let _ = crate::cooldown::parse(first).map(crate::cooldown::human);
    let _ = crate::caravan_toml::parse_age(first);
}

/// A .netrc
pub fn netrc(data: &[u8]) {
    let Ok(text) = std::str::from_utf8(data) else { return };
    let n = crate::netrc::Netrc::from_text(text);
    for m in n.machines() {
        let _ = n.lookup(m, None).is_some();
        let _ = n.lookup(m, Some("user")).is_some();
    }
    let _ = n.lookup("cpan.example.", None).is_some();
}

/// A .pm file's `$VERSION`, for `main`, `Foo::Bar` and the packages it declares
pub fn pmfile(data: &[u8]) {
    let text = String::from_utf8_lossy(data);
    let mut packages = vec!["main".to_string(), "Foo::Bar".to_string()];
    for line in text.lines() {
        if let Some(rest) = line.trim_start().strip_prefix("package")
            && let Some(name) = rest.split(|c: char| c.is_whitespace() || c == ';' || c == '{').find(|t| !t.is_empty())
            && packages.len() < 8
        {
            packages.push(name.to_string());
        }
    }
    for p in &packages {
        if let crate::pmfile::StaticVersion::Found(Some(v)) = crate::pmfile::static_version_in(data, p) {
            // a version it reads without perl is one version.pm reads
            assert!(Version::parse(&v).is_some(), "static version {v:?} of {p} isn't a version");
        }
    }
}

/// caravan.toml
pub fn caravan_toml(data: &[u8]) {
    let Ok(text) = std::str::from_utf8(data) else { return };
    if let Ok(c) = crate::caravan_toml::parse(Path::new("/project/caravan.toml"), text) {
        let _ = c.cooldown_policy();
    }
}
