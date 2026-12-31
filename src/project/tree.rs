//! `caravan list`, `tree` and `look`.

use super::*;

/// caravan tree's lines: a dist per line, indented under the one that requires it, with the
/// phase of a requirement that isn't needed at run time (`[build]`, `[configure]`, `[test]`)
fn print_tree(g: &crate::resolve::ResolvedGraph, starts: &[usize]) {
    use crate::store::phase;
    for (i, depth, phases) in g.tree_lines(starts) {
        let a = g.artifact(i);
        let mark = if phases == 0 || phases & phase::RUNTIME != 0 {
            String::new()
        } else {
            let names: Vec<&str> = [(phase::CONFIGURE, "configure"), (phase::BUILD, "build"), (phase::TEST, "test"), (phase::DEVELOP, "develop")].into_iter().filter(|(b, _)| phases & b != 0).map(|(_, n)| n).collect();
            format!(" [{}]", names.join(", "))
        };
        println!("{}{} ({}){mark}", " ".repeat(depth), a.package(), a.version_str());
    }
}

impl App {
    pub(super) fn cmd_list(&self) -> Result<()> {
        let g = self.graph()?;
        let mut list: Vec<&Artifact> = g.artifacts().map(|(a, _)| a).collect();
        list.sort_by(|a, b| a.package().cmp(b.package()));
        for a in list {
            println!("{} ({})", a.package(), a.version_str());
        }
        // a pin this perl's core is used in place of
        if let Some(s) = self.snapshot()? {
            for d in s.dists.iter().filter(|d| self.state.on_core.borrow().contains(&d.name)) {
                let (module, core_v) = self.core_in_place(d);
                println!("{module} ({core_v}, core; cpanfile.snapshot pins {})", d.name);
            }
        }
        Ok(())
    }

    pub(super) fn cmd_tree(&self) -> Result<()> {
        let g = self.graph()?;
        print_tree(&g, &g.root_nodes());
        Ok(())
    }

    /// The part of the tree under the first dist that provides `module`.
    pub(super) fn cmd_subtree(&self, module: &str) -> Result<()> {
        let g = self.graph()?;
        let Some(i) = g.find(module) else {
            bail!("Can't find a module named '{module}' in the cpanfile dependencies\n");
        };
        print_tree(&g, &[i]);
        Ok(())
    }

    /// Who requires `module`: the dists whose requirements (any phase) name one of its
    /// dist's packages, up to the cpanfile. Every path, not only the first the tree takes.
    pub(super) fn cmd_tree_invert(&self, module: &str) -> Result<()> {
        let g = self.graph()?;
        let Some(target) = g.find(module) else {
            bail!("Can't find a module named '{module}' in the cpanfile dependencies\n");
        };
        // requirers of node i: (node or None for the cpanfile, the module asked for, its
        // requirement); a dist once, by the first of its requirements that i satisfied
        let requirers = |i: usize| -> Vec<(Option<usize>, &str, &str)> {
            let mut v: Vec<(Option<usize>, &str, &str)> = g.rec.roots.iter().filter(|e| e.to == Some(i)).map(|e| (None, e.module.as_str(), e.req.as_str())).collect();
            for (j, edges) in g.rec.edges.iter().enumerate() {
                if let Some(e) = edges.iter().find(|e| e.to == Some(i) && j != i) {
                    v.push((Some(j), &e.module, &e.req));
                }
            }
            v
        };
        // as cargo tree -i: a dist's requirers are shown the first time it appears; later
        // appearances end in (*)
        fn walk<'g>(i: usize, depth: usize, g: &'g ResolvedGraph, requirers: &dyn Fn(usize) -> Vec<(Option<usize>, &'g str, &'g str)>, shown: &mut HashSet<usize>) {
            shown.insert(i);
            for (who, m, r) in requirers(i) {
                let pad = " ".repeat(depth);
                let req = if matches!(r.trim(), "" | "0") { String::new() } else { format!(" {}", show_req(r)) };
                match who {
                    None => println!("{pad}the cpanfile (requires {m}{req})"),
                    Some(j) => {
                        let a = g.artifact(j);
                        if shown.contains(&j) {
                            println!("{pad}{} ({}) (requires {m}{req}) (*)", a.package(), a.version_str());
                        } else {
                            println!("{pad}{} ({}) (requires {m}{req})", a.package(), a.version_str());
                            walk(j, depth + 1, g, requirers, shown);
                        }
                    }
                }
            }
        }
        let a = g.artifact(target);
        println!("{} ({})", a.package(), a.version_str());
        walk(target, 1, &g, &requirers, &mut HashSet::new());
        Ok(())
    }

    fn artifact_for(&self, module: &str) -> Result<PathBuf> {
        let g = self.graph()?;
        g.find(module)
            .map(|i| g.rec.nodes[i].0.clone())
            .ok_or_else(|| anyhow!("Can't find a module named '{module}' in the cpanfile dependencies\n"))
    }

    /// `look`: a shell in the build directory of the pinned build that provides `module`.
    /// The main CLI says where first.
    pub(super) fn cmd_look(&self, module: &str) -> Result<()> {
        let shell = crate::platform::user_shell().ok_or_else(|| anyhow!("SHELL isn't set: caravan look opens a shell in the build directory"))?;
        let dir = self.artifact_for(module)?;
        eprintln!("Entering {} with {shell}", dir.display());
        crate::platform::run_interactive(std::process::Command::new(&shell).current_dir(&dir)).map_err(|e| anyhow!("can't run {shell}: {e}"))?;
        Ok(())
    }
}
