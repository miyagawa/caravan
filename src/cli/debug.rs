//! `caravan debug`: hooks for the test suite, which compare caravan's parsers with perl's.

use crate::{audit, cpanfile, dist, meta, perl, pmfile, project, requirements, snapshot, static_install, version, NAME};
use std::process::ExitCode;

pub(super) fn debug_main(args: &[String]) -> ExitCode {
    match args.first().map(|s| s.as_str()) {
        // caravan debug cpanfile FILE: evaluate and dump as JSON
        Some("cpanfile") => {
            let Some(file) = args.get(1) else { return ExitCode::from(2) };
            let perl = perl::Perl::find(None).ok();
            let res = cpanfile::CpanFile::load(std::path::Path::new(file), perl.as_ref().map(|p| p.path.as_path()));
            match res {
                Ok(cf) => {
                    let mut prereqs = serde_json::Map::new();
                    for ((phase, rel), mods) in &cf.prereqs.map {
                        let e = prereqs.entry(phase.clone()).or_insert_with(|| serde_json::json!({}));
                        e[rel.as_str()] = serde_json::to_value(mods).unwrap();
                    }
                    let feats: Vec<_> = cf.features.iter().map(|f| f.name.clone()).collect();
                    println!("{}", serde_json::json!({"prereqs": prereqs, "features": feats, "mirrors": cf.mirrors}));
                    ExitCode::SUCCESS
                }
                Err(e) => {
                    eprintln!("{e}");
                    ExitCode::from(1)
                }
            }
        }
        Some("find-build") => {
            let module = args.get(1).map(|s| s.as_str()).unwrap_or("");
            let req = args.get(2).map(|s| s.as_str()).unwrap_or("0");
            if let Some(p) = project::find_build(module, req) {
                println!("{}", p.display());
            }
            ExitCode::SUCCESS
        }
        // caravan debug provides DIR...: the provides caravan records for a built dist dir, from
        // META or (with none) Parse::PMFile, as JSON per line; perl from $PATH
        Some("provides") => {
            for d in &args[1..] {
                let dir = std::path::Path::new(d);
                let meta = meta::Meta::load_first(dir, &["META.json", "META.yml"]).map(|(_, m)| m).unwrap_or_default();
                let p = if meta.provides.is_empty() {
                    pmfile::extract_packages(dir, &meta, std::path::Path::new("perl"))
                } else {
                    meta.provides.iter().map(|(k, (f, v))| (k.clone(), pmfile::Provided { file: f.clone(), version: v.clone() })).collect()
                };
                let o: serde_json::Map<String, serde_json::Value> = p.into_iter().map(|(k, p)| (k, serde_json::json!({"file": p.file, "version": p.version}))).collect();
                println!("{}\t{}", d, serde_json::Value::Object(o));
            }
            ExitCode::SUCCESS
        }
        // caravan debug static-version: "FILE<TAB>PACKAGE" lines on stdin, each printed back with
        // how caravan reads that package's $VERSION without perl: the version, "undef" (none set),
        // or "DYNAMIC" (asks Module::Metadata). For tests/static-version-diff.
        Some("static-version") => {
            use std::io::BufRead;
            for line in std::io::stdin().lock().lines().map_while(Result::ok) {
                let Some((f, pkg)) = line.split_once('\t') else { continue };
                let r = match pmfile::static_version(std::path::Path::new(f), pkg) {
                    pmfile::StaticVersion::Found(Some(v)) => v,
                    pmfile::StaticVersion::Found(None) => "undef".into(),
                    pmfile::StaticVersion::Dynamic => "DYNAMIC".into(),
                };
                println!("{line}\t{r}");
            }
            ExitCode::SUCCESS
        }
        // caravan debug distname: PAUSE paths on stdin, each printed back with cpanid, filename,
        // distvname, dist and version, tab-separated, as CPAN::DistnameInfo would give them
        // ("" for undef). For tests/distname-diff.
        Some("distname") => {
            use std::io::BufRead;
            for line in std::io::stdin().lock().lines().map_while(Result::ok) {
                let i = dist::DistnameInfo::new(&line);
                println!("{line}\t{}\t{}\t{}\t{}\t{}", i.cpanid, i.filename, i.distvname, i.dist, i.version);
            }
            ExitCode::SUCCESS
        }
        // caravan debug meta FILE...: each META/MYMETA file as caravan reads it, one JSON line (the
        // shape tests/meta-diff/run compares with CPAN::Meta->load_file)
        Some("meta") => {
            fn pj(p: &meta::Prereqs) -> serde_json::Value {
                let mut o = serde_json::Map::new();
                for ((phase, rel), mods) in &p.map {
                    let e = o.entry(phase.clone()).or_insert_with(|| serde_json::json!({}));
                    e[rel.as_str()] = serde_json::to_value(mods).unwrap_or_default();
                }
                serde_json::Value::Object(o)
            }
            for f in &args[1..] {
                match meta::Meta::load(std::path::Path::new(f)) {
                    Ok(m) => {
                        let feats: serde_json::Map<String, serde_json::Value> =
                            m.features.iter().map(|x| (x.name.clone(), serde_json::json!({"description": x.description, "prereqs": pj(&x.prereqs)}))).collect();
                        println!("{f}\t{}", serde_json::json!({"name": m.name, "version": m.version, "dynamic_config": m.dynamic_config, "prereqs": pj(&m.prereqs), "features": feats}));
                    }
                    Err(e) => println!("{f}\t{}", serde_json::json!({"error": e.to_string()})),
                }
            }
            ExitCode::SUCCESS
        }
        // caravan debug clean-req: each stdin line (a META prereq version) as CPAN::Meta's
        // Converter cleans it, for comparing with CPAN::Meta::Requirements
        Some("clean-req") => {
            for l in std::io::stdin().lines().map_while(Result::ok) {
                let mut p = meta::Prereqs::default();
                p.add_version_map("runtime", "requires", &serde_json::json!({"M": l}));
                println!("{}\t{}", l, p.get("runtime", "requires").and_then(|m| m.get("M")).cloned().unwrap_or_default());
            }
            ExitCode::SUCCESS
        }
        // caravan debug yaml FILE...: each YAML file as caravan reads it (META.yml), as one JSON
        // line, or "ERR: ..."; for comparing with CPAN::Meta::YAML
        Some("yaml") => {
            for f in &args[1..] {
                let text = std::fs::read(f).map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default();
                match meta::yaml_to_json(&text) {
                    Ok(v) => println!("{f}\t{v}"),
                    Err(e) => println!("{f}\tERR: {e}"),
                }
            }
            ExitCode::SUCCESS
        }
        // caravan debug audit-match FILE: each release version of each dist in a CPANSA release
        // file, with the advisories caravan finds for it (tests/audit-diff)
        Some("audit-match") => match args.get(1).map(|f| audit::debug_match(&std::path::PathBuf::from(f))) {
            Some(Ok(())) => ExitCode::SUCCESS,
            Some(Err(e)) => {
                eprintln!("{e:#}");
                ExitCode::from(1)
            }
            None => {
                eprintln!("Usage: caravan debug audit-match FILE");
                ExitCode::from(2)
            }
        },
        // caravan debug static-build DIR...: build blib in each dist dir as a static install
        // does, man pages included, with the perl on $PATH (tests/static-build-diff)
        Some("static-build") => {
            let Ok(perl) = perl::Perl::detect_cached(std::path::Path::new("perl")) else { return ExitCode::from(1) };
            let startperl = perl.cfg("startperl").to_string();
            let mut ok = true;
            for d in &args[1..] {
                let dir = std::path::Path::new(d);
                let meta = meta::Meta::load_first(dir, &["META.json", "META.yml"]).map(|(_, m)| m).unwrap_or_default();
                let r = static_install::build(dir, &meta, &perl.path, &startperl)
                    .and_then(|_| static_install::manify(dir, &perl.path, perl.cfg("man1ext"), perl.cfg("man3ext")));
                if let Err(e) = r {
                    eprintln!("{d}: {e}");
                    ok = false;
                }
            }
            if ok { ExitCode::SUCCESS } else { ExitCode::from(1) }
        }
        Some("static") => {
            for d in &args[1..] {
                println!("{}\t{}", d, static_install::explain(std::path::Path::new(d)));
            }
            ExitCode::SUCCESS
        }
        // caravan debug version [--accepts]: for tests/version-diff. Reads lines on stdin and
        // prints each with how caravan reads it: a version's components ("1.2.3", trailing
        // zeros dropped) or "INVALID"; with --accepts, "REQ<TAB>VERSION" lines get 1, 0 or
        // "ERR" (a requirement caravan can't parse)
        Some("version") => {
            use std::io::BufRead;
            let accepts = args.iter().any(|a| a == "--accepts");
            if args.iter().any(|a| a == "--strings") {
                // lines: str REQ | add REQ... | tryadd REQ... | merge REQ...: the requirement
                // string for module M afterwards (tests/version-diff/strings)
                let mut out = String::new();
                for line in std::io::stdin().lock().lines().map_while(Result::ok) {
                    let f: Vec<&str> = line.split('\t').collect();
                    let res = match f[0] {
                        "str" => requirements::Requirement::parse(f.get(1).copied().unwrap_or("")).map(|r| r.as_string()).unwrap_or_else(|_| "ERR".into()),
                        "add" | "tryadd" => {
                            let mut r = requirements::Requirements::default();
                            let mut e = "";
                            for x in &f[1..] {
                                if r.try_add("M", x).is_err() {
                                    e = "ERR:";
                                }
                            }
                            format!("{}{}", if f[0] == "tryadd" { e } else { "" }, r.get("M").unwrap_or(""))
                        }
                        "merge" => {
                            let mut a = requirements::Requirement::default();
                            let mut err = false;
                            for x in &f[1..] {
                                match requirements::Requirement::parse(x) {
                                    Ok(b) => err |= a.try_merge(&b).is_err(),
                                    Err(_) => err = true,
                                }
                            }
                            if err { "ERR".into() } else { a.as_string() }
                        }
                        _ => continue,
                    };
                    out.push_str(&format!("{line}\t=>\t{res}\n"));
                }
                print!("{out}");
                return ExitCode::SUCCESS;
            }
            let mut out = String::new();
            for line in std::io::stdin().lock().lines().map_while(Result::ok) {
                let res = if accepts {
                    let Some((req, v)) = line.split_once('\t') else { continue };
                    match requirements::Requirement::parse(req) {
                        Ok(r) => if r.accepts_str(v) { "1" } else { "0" }.to_string(),
                        Err(_) => "ERR".into(),
                    }
                } else {
                    match version::Version::parse(&line) {
                        Some(v) => {
                            let mut p = v.parts().to_vec();
                            while p.len() > 1 && p.last() == Some(&0) {
                                p.pop();
                            }
                            p.iter().map(|n| n.to_string()).collect::<Vec<_>>().join(".")
                        }
                        None => "INVALID".into(),
                    }
                };
                out.push_str(&format!("{line}\t{res}\n"));
            }
            print!("{out}");
            ExitCode::SUCCESS
        }
        // caravan debug snapshot FILE: parse and re-emit (round-trip check)
        Some("snapshot") => {
            let Some(file) = args.get(1) else { return ExitCode::from(2) };
            match snapshot::Snapshot::load(std::path::Path::new(file)) {
                Ok(s) => {
                    print!("{}", s.emit());
                    ExitCode::SUCCESS
                }
                Err(e) => {
                    eprintln!("{e}");
                    ExitCode::from(1)
                }
            }
        }
        _ => {
            eprintln!("{NAME}: unknown debug hook");
            ExitCode::from(1)
        }
    }
}
