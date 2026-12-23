//! `copper cpm` (or copper run as `cpm`): cpm's `install` command on copper's native install.
//!
//! A thin shim: cpm's options are mapped onto `copper install -L DIR` / `-g`. With no
//! modules it installs the cpanfile's requirements (runtime, build and test by default, as
//! cpm does), preferring the versions in cpanfile.snapshot when there is one. Options
//! that need machinery copper doesn't have (--target-perl, cpm.yml, --sudo) are refused.

use std::path::Path;
use std::process::ExitCode;

use crate::options::KeepSatisfying;
use crate::{InstallArgs, InstallExtra};

const HELP: &str = "Usage: cpm install [options] [module ...]   (copper's cpm-compatible install)

  -L, --local-lib-contained DIR   install into DIR (default: local)
  -g, --global                    install into the perl's site library
  -w, --workers N                 parallel jobs (default: CPU count)
      --test / --no-test          run tests (default: no)
      --cpanfile FILE             the cpanfile to install from (default: cpanfile)
      --snapshot FILE             versions to prefer (default: cpanfile.snapshot)
  -r, --resolver SPEC             02packages[,URL], metadb, metacpan
      --mirror URL, --mirror-only, --dev, --reinstall, --pp, --man-pages
      --with-{requires,recommends,suggests,configure,build,test,runtime,develop}
      --without-..., --with-all, --feature NAME, --show-build-log-on-failure, -v
      --configure-timeout/--build-timeout/--test-timeout SECS
  Accepted and ignored: --home, --prebuilt, --retry, --color, --show-progress, --exclude-vendor
  Not supported: --target-perl, --cpmfile, --sudo
";

pub fn main(argv: &[String]) -> ExitCode {
    match argv.first().map(String::as_str) {
        Some("install") => install(&argv[1..]),
        Some("version" | "--version" | "-V") => {
            println!("cpm (copper {}) {}", env!("CARGO_PKG_VERSION"), crate::NAME);
            ExitCode::SUCCESS
        }
        Some("help" | "--help" | "-h") | None => {
            print!("{HELP}");
            ExitCode::SUCCESS
        }
        Some(c) => {
            eprintln!("Unknown command: '{c}'. Run `cpm help` to show help.");
            ExitCode::from(1)
        }
    }
}

fn install(args: &[String]) -> ExitCode {
    let mut a = InstallArgs::default();
    let mut x = InstallExtra { cascade: true, ..Default::default() };
    let mut local = "local".to_string();
    let mut cpanfile: Option<String> = None;
    let mut snapshot = "cpanfile.snapshot".to_string();
    // phases and relationships, cpm's defaults
    let mut with: std::collections::BTreeMap<&str, bool> =
        [("requires", true), ("recommends", false), ("suggests", false), ("configure", false), ("build", true), ("test", true), ("runtime", true), ("develop", false)].into_iter().collect();
    let mut it = args.iter().peekable();
    while let Some(arg) = it.next() {
        let (k, inline) = match arg.split_once('=') {
            Some((k, v)) if k.starts_with("--") => (k, Some(v.to_string())),
            _ => (arg.as_str(), None),
        };
        let mut val = || inline.clone().or_else(|| it.next().cloned());
        macro_rules! need {
            () => {
                match val() {
                    Some(v) => v,
                    None => return usage(&format!("{k} needs a value")),
                }
            };
        }
        match k {
            "-L" | "--local-lib-contained" => local = need!(),
            "-g" | "--global" => a.global = true,
            "-w" | "--workers" => a.jobs = need!().parse().ok(),
            "--test" => a.test = true,
            "--no-test" => a.test = false,
            "--cpanfile" => cpanfile = Some(need!()),
            "--snapshot" => snapshot = need!(),
            "-r" | "--resolver" => a.resolver.push(need!()),
            "--mirror" => a.mirror.push(need!()),
            "--mirror-only" => a.mirror_only = true,
            "--dev" => x.dev = true,
            "--reinstall" => a.reinstall = true,
            "--pp" | "--pureperl" | "--pureperl-only" => x.pure_perl = true,
            "--man-pages" => x.man_pages = true,
            "--feature" => a.features.push(need!()),
            "--show-build-log-on-failure" => a.show_build_log_on_failure = true,
            "-v" | "--verbose" => a.verbose = true,
            "--configure-timeout" => x.configure_timeout = need!().parse().ok(),
            "--build-timeout" => x.build_timeout = need!().parse().ok(),
            "--test-timeout" => x.test_timeout = need!().parse().ok(),
            "--with-all" => with.values_mut().for_each(|v| *v = true),
            "--home" => {
                need!();
            }
            "--no-static-install" => x.no_static_install = true,
            "--prebuilt" | "--no-prebuilt" | "--retry" | "--no-retry" | "--color" | "--no-color" | "--show-progress" | "--no-show-progress" | "--exclude-vendor"
            | "--no-exclude-vendor" | "--static-install" => {}
            "--target-perl" | "--cpmfile" | "--sudo" => {
                eprintln!("{k} isn't supported by copper's cpm");
                return ExitCode::from(2);
            }
            "-h" | "--help" => {
                print!("{HELP}");
                return ExitCode::SUCCESS;
            }
            k if k.starts_with("--with-") || k.starts_with("--without-") => {
                let on = k.starts_with("--with-");
                let name = k.trim_start_matches("--with-").trim_start_matches("--without-");
                match with.get_mut(name) {
                    Some(v) => *v = on,
                    None => return usage(&format!("Unknown option: {}", k.trim_start_matches('-'))),
                }
            }
            k if k.starts_with('-') && k != "-" => return usage(&format!("Unknown option: {}", k.trim_start_matches('-'))),
            _ => a.targets.push(arg.clone()),
        }
    }
    // --reinstall installs a target even if what's there satisfies it
    let from_cpanfile = a.targets.is_empty();
    x.keep_satisfying_targets = match (a.reinstall, from_cpanfile) {
        (true, _) => KeepSatisfying::No,
        (false, true) => KeepSatisfying::All,
        (false, false) => KeepSatisfying::Ranged,
    };
    a.with_recommends = with["recommends"];
    a.with_suggests = with["suggests"];
    if !a.global {
        a.local_lib = Some(local);
    }
    if a.targets.is_empty() {
        // the cpanfile's requirements become the targets
        let path = cpanfile.unwrap_or_else(|| "cpanfile".into());
        let cf = match crate::cpanfile::CpanFile::load(Path::new(&path), None) {
            Ok(c) => c,
            Err(e) => {
                eprintln!("{e:#}");
                return ExitCode::from(1);
            }
        };
        let prereqs = cf.prereqs_with(&a.features);
        let mut reqs = crate::requirements::Requirements::default();
        for phase in ["configure", "build", "test", "runtime", "develop"].into_iter().filter(|p| with[p]) {
            for rel in ["requires", "recommends", "suggests"].into_iter().filter(|r| with[r]) {
                for (m, v) in prereqs.get(phase, rel).into_iter().flatten() {
                    reqs.add(m, v);
                }
            }
        }
        x.perl_req = reqs.map.get("perl").filter(|v| !v.is_empty() && *v != "0").cloned();
        if a.mirror.is_empty() {
            a.mirror = cf.mirrors.clone();
        }
        x.cpanfile = Some(cf.clone());
        a.targets = reqs.map.iter().filter(|(m, _)| *m != "perl").map(|(m, v)| if v.is_empty() || v == "0" { m.clone() } else { format!("{m}~{v}") }).collect();
        if a.targets.is_empty() {
            eprintln!("There are no dependencies to install in {path}.");
            return ExitCode::SUCCESS;
        }
        // like cpm: the snapshot's versions first, then the usual lookups
        if Path::new(&snapshot).is_file() {
            match crate::carmel::snapshot_index(Path::new(&snapshot)) {
                Ok(idx) => x.pins = Some(idx),
                Err(e) => {
                    eprintln!("{e:#}");
                    return ExitCode::from(1);
                }
            }
        }
    }
    crate::install_with(a, x)
}

fn usage(msg: &str) -> ExitCode {
    eprintln!("{msg}\nRun `cpm install --help` for the options.");
    ExitCode::from(2)
}
