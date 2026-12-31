//! `caravan lib install --dry-run`: the plan the engine's scan prints, as a tree.

use super::*;

/// A dist in `caravan lib install --dry-run`'s plan, indented two spaces a level: its name, and
/// where it comes from (AUTHOR/FILE for a PAUSE path)
pub(super) fn plan_line(depth: usize, name: &str, pathname: Option<&str>, unconfigured: bool) -> String {
    let mut line = format!("{}{}", "  ".repeat(depth), name);
    if let Some(p) = pathname.map(format_dist).filter(|p| !p.is_empty() && p != name) {
        line.push_str(&format!(" ({p})"));
    }
    if unconfigured {
        line.push_str(" [configure failed: requirements from its META only]");
    }
    line
}

/// One of a dist's requirements in the plan (-v): `- Module >= 1.0 (configure, runtime)`,
/// with recommends and suggests said
pub(super) fn plan_requirement(depth: usize, dep: &Dep) -> String {
    let v = dep.requires_version();
    let range = if v.is_empty() || v == "0" {
        String::new()
    } else if v.starts_with(|c: char| c.is_ascii_digit() || c == 'v') {
        format!(" >= {v}")
    } else {
        format!(" {v}")
    };
    let names = [(crate::store::phase::CONFIGURE, "configure"), (crate::store::phase::BUILD, "build"), (crate::store::phase::TEST, "test"), (crate::store::phase::RUNTIME, "runtime"), (crate::store::phase::DEVELOP, "develop")];
    let mut tags: Vec<&str> = names.iter().filter(|(b, _)| dep.phases & b != 0).map(|(_, n)| *n).collect();
    if !dep.is_requirement() {
        tags.push(dep.typ.as_str());
    }
    let tags = if tags.is_empty() { String::new() } else { format!(" ({})", tags.join(", ")) };
    format!("{}- {}{}{}", "  ".repeat(depth), dep.module, range, tags)
}

/// A dist for `--scandeps --format=dists`, as Menlo's format_dist spells it: `AUTHOR/FILE`
/// ("E/ET/ETHER/Try-Tiny-0.32.tar.gz" -> "ETHER/Try-Tiny-0.32.tar.gz"). A path that isn't a
/// PAUSE one (a URL) prints as it is.
pub(super) fn format_dist(path: &str) -> String {
    let path = path.trim_start_matches("authors/id/");
    let parts: Vec<&str> = path.split('/').collect();
    match parts.as_slice() {
        [a, ab, author, .., file] if a.len() == 1 && ab.len() == 2 && !path.contains("://") => format!("{author}/{file}"),
        _ => path.to_string(),
    }
}

/// A dist a dry run reached: (task, parent task, distvname, pathname)
type ScanNode = (TaskId, Option<TaskId>, String, Option<String>);

/// What a dry run found
#[derive(Default)]
pub(super) struct Scan {
    /// in the order reached
    pub(super) nodes: Vec<ScanNode>,
    /// each dist's requirements (with `Options::scan_requirements`)
    pub(super) requirements: HashMap<TaskId, Vec<Dep>>,
    /// the dists whose configure failed
    pub(super) unconfigured: HashSet<TaskId>,
}

impl Engine {
    /// `caravan lib install --dry-run`'s plan, as a tree after cpanm's dump_scandeps. A dist's parent is the nearest dist that asked for it; siblings
    /// are in name order, and the targets in command-line order, their task ids' (they're scanned
    /// in parallel, so arrival order isn't stable).
    pub(super) fn dump_scandeps(&self) {
        let Scan { nodes, requirements, unconfigured } = std::mem::take(&mut *self.scan.lock().unwrap());
        let parents = self.task_parents.lock().unwrap().clone();
        let ids: std::collections::HashSet<TaskId> = nodes.iter().map(|n| n.0).collect();
        // a parent task that made no node (it was satisfied) can't be one; walk up past it
        let node_parent = |mut p: Option<TaskId>| {
            while let Some(t) = p {
                if ids.contains(&t) {
                    return Some(t);
                }
                p = parents.get(&t).copied();
            }
            None
        };
        let mut children: HashMap<Option<TaskId>, Vec<usize>> = HashMap::new();
        for (i, n) in nodes.iter().enumerate() {
            children.entry(node_parent(n.1)).or_default().push(i);
        }
        for v in children.values_mut() {
            v.sort_by(|a, b| nodes[*a].2.cmp(&nodes[*b].2));
        }
        // roots stay in command-line order
        if let Some(r) = children.get_mut(&None) {
            r.sort_by_key(|&i| nodes[i].0);
        }
        fn walk(i: usize, depth: usize, nodes: &[ScanNode], children: &HashMap<Option<TaskId>, Vec<usize>>, out: &mut dyn FnMut(usize, usize, bool)) {
            out(i, depth, true);
            for &c in children.get(&Some(nodes[i].0)).map(|v| v.as_slice()).unwrap_or(&[]) {
                walk(c, depth + 1, nodes, children, out);
            }
            out(i, depth, false);
        }
        let roots = children.get(&None).cloned().unwrap_or_default();
        for &r in &roots {
            walk(r, 0, &nodes, &children, &mut |i, d, pre| {
                if !pre {
                    return;
                }
                let (id, _, name, path) = &nodes[i];
                println!("{}", plan_line(d, name, path.as_deref(), unconfigured.contains(id)));
                for dep in requirements.get(id).map(|v| v.as_slice()).unwrap_or(&[]) {
                    println!("{}", plan_requirement(d + 1, dep));
                }
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plan_lines() {
        assert_eq!(plan_line(0, "Try-Tiny-0.31", Some("E/ET/ETHER/Try-Tiny-0.31.tar.gz"), false), "Try-Tiny-0.31 (ETHER/Try-Tiny-0.31.tar.gz)");
        assert_eq!(plan_line(2, "Foo-1", None, true), "    Foo-1 [configure failed: requirements from its META only]");
        let dep = Dep::new("ExtUtils::MakeMaker", "6.30", "requires").on(crate::store::phase::CONFIGURE);
        assert_eq!(plan_requirement(1, &dep), "  - ExtUtils::MakeMaker >= 6.30 (configure)");
        let dep = Dep::new("Foo", ">= 1, < 2", "recommends").on(crate::store::phase::RUNTIME);
        assert_eq!(plan_requirement(0, &dep), "- Foo >= 1, < 2 (runtime, recommends)");
        assert_eq!(plan_requirement(0, &Dep::new("Bar", "0", "requires")), "- Bar");
    }

    #[test]
    fn scandeps_dist_format() {
        assert_eq!(format_dist("authors/id/E/ET/ETHER/Try-Tiny-0.32.tar.gz"), "ETHER/Try-Tiny-0.32.tar.gz");
        assert_eq!(format_dist("E/ET/ETHER/Try-Tiny-0.32.tar.gz"), "ETHER/Try-Tiny-0.32.tar.gz");
        assert_eq!(format_dist("authors/id/M/MI/MIYAGAWA/sub/Foo-1.0.tar.gz"), "MIYAGAWA/Foo-1.0.tar.gz");
        assert_eq!(format_dist("https://example.com/Foo-1.0.tar.gz"), "https://example.com/Foo-1.0.tar.gz");
    }
}
