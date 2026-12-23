//! Editing a cpanfile's requirements in place (`copper add` / `copper remove`): only the
//! `requires` lines change; comments, layout and everything else are kept.

use anyhow::{bail, Result};

/// A requirement from the command line: `Foo`, `Foo@1.2` (exactly), `Foo>=1.0,<2` (a range,
/// CPAN::Meta's operators straight after the name, as uv and pip write them).
#[derive(Debug, Clone, PartialEq)]
pub struct Spec {
    pub module: String,
    pub version: Option<String>,
}

pub fn parse_spec(s: &str) -> Result<Spec> {
    let s = s.trim();
    if let Some((m, v)) = s.split_once('~')
        && valid_module(m)
    {
        let r = v.trim().replace(' ', "");
        let r = if r.starts_with(['<', '>', '=', '!']) { r } else { format!(">={r}") };
        bail!("write the range right after the name: '{m}{r}' (cpanm's {m}~RANGE is for copper cpanm)");
    }
    let (module, version) = if let Some(i) = s.find(['<', '>', '=', '!']) {
        (s[..i].trim_end(), Some(normalize_range(&s[i..])?))
    } else if let Some((m, v)) = s.split_once('@') {
        (m, Some(format!("== {}", v.trim())))
    } else {
        (s, None)
    };
    if !valid_module(module) {
        bail!("not a module name: {module}");
    }
    Ok(Spec { module: module.to_string(), version: version.filter(|v| !v.is_empty() && v != "0") })
}

fn valid_module(m: &str) -> bool {
    !m.is_empty() && m.split("::").all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')) && !m.starts_with(|c: char| c.is_ascii_digit())
}

/// `>=1.0,<2` -> `>= 1.0, < 2`, CPAN::Meta's spelling
fn normalize_range(r: &str) -> Result<String> {
    let mut parts = vec![];
    for p in r.split(',').map(str::trim) {
        let i = p.find(|c: char| !matches!(c, '<' | '>' | '=' | '!')).unwrap_or(p.len());
        let (op, v) = (&p[..i], p[i..].trim());
        if !matches!(op, ">=" | "<=" | ">" | "<" | "==" | "!=") || v.is_empty() {
            bail!("not a version range: {r} (use >=, <=, >, <, == or !=, joined by commas)");
        }
        parts.push(format!("{op} {v}"));
    }
    // a lone minimum is written the usual cpanfile way: requires 'Foo', '1.0';
    if let [p] = parts.as_slice()
        && let Some(v) = p.strip_prefix(">= ")
    {
        return Ok(v.to_string());
    }
    Ok(parts.join(", "))
}

/// A `copper install -L DIR` target in copper's syntax, as the engine (cpanm's syntax) takes
/// it: `Foo>=1.0,<2` -> `Foo~>= 1.0, < 2`. Paths, URLs and `Foo@1.2` pass through.
pub fn engine_target(s: &str) -> Result<String> {
    if s.contains('/') || s.contains(".tar") || s.contains(".zip") || s == "." {
        return Ok(s.to_string());
    }
    let spec = parse_spec(s)?;
    Ok(match spec.version {
        Some(v) if !s.contains('@') => format!("{}~{}", spec.module, v),
        _ => s.to_string(),
    })
}

fn quote(s: &str) -> String {
    format!("'{}'", s.replace('\\', "\\\\").replace('\'', "\\'"))
}

fn requires_line(indent: &str, spec: &Spec) -> String {
    match &spec.version {
        Some(v) => format!("{indent}requires {}, {};", quote(&spec.module), quote(v)),
        None => format!("{indent}requires {};", quote(&spec.module)),
    }
}

/// The module a `requires 'Foo' ...;` line declares, if the line is one.
fn requires_module(line: &str) -> Option<String> {
    let rest = line.trim_start().strip_prefix("requires")?;
    if !rest.starts_with([' ', '\t', '(']) {
        return None;
    }
    let rest = rest.trim_start().trim_start_matches('(').trim_start();
    let q = rest.chars().next().filter(|c| *c == '\'' || *c == '"')?;
    let end = rest[1..].find(q)?;
    Some(rest[1..1 + end].to_string())
}

/// Which `on 'phase' => sub {` block each line is in ("runtime" outside any), by brace depth.
fn phases(lines: &[&str]) -> Vec<String> {
    let mut out = vec![];
    let mut stack: Vec<(String, i32)> = vec![];
    let mut depth = 0i32;
    for l in lines {
        let code = l.split('#').next().unwrap_or("");
        out.push(stack.last().map(|(p, _)| p.clone()).unwrap_or_else(|| "runtime".into()));
        let t = code.trim_start();
        if let Some(rest) = t.strip_prefix("on ").or_else(|| t.strip_prefix("on(")) {
            let p = rest.trim_start().trim_start_matches(['\'', '"']);
            let name: String = p.chars().take_while(|c| c.is_ascii_alphanumeric()).collect();
            if code.contains('{') {
                stack.push((name, depth));
            }
        }
        depth += code.matches('{').count() as i32 - code.matches('}').count() as i32;
        while stack.last().is_some_and(|(_, d)| depth <= *d) {
            stack.pop();
        }
    }
    out
}

/// Add (or update) `spec` in `phase` ("runtime", "test", "develop", ...).
pub fn add(text: &str, spec: &Spec, phase: &str) -> String {
    let lines: Vec<&str> = text.lines().collect();
    let ph = phases(&lines);
    let mut out: Vec<String> = lines.iter().map(|l| l.to_string()).collect();
    // an existing declaration in that phase: rewrite it, keeping its indentation
    if let Some(i) = (0..lines.len()).find(|&i| ph[i] == phase && requires_module(lines[i]).as_deref() == Some(&spec.module)) {
        let indent: String = lines[i].chars().take_while(|c| c.is_whitespace()).collect();
        out[i] = requires_line(&indent, spec);
        return finish(out);
    }
    if phase == "runtime" {
        // after the last top-level requires, else at the top
        let at = (0..lines.len()).rev().find(|&i| ph[i] == "runtime" && requires_module(lines[i]).is_some()).map(|i| i + 1).unwrap_or(0);
        out.insert(at, requires_line("", spec));
        return finish(out);
    }
    // into an existing `on 'phase' => sub {` block, else a new one
    let opener = (0..lines.len()).find(|&i| {
        let t = lines[i].trim_start();
        let names_phase = t.contains(&format!("'{phase}'")) || t.contains(&format!("\"{phase}\""));
        (t.starts_with("on ") || t.starts_with("on(")) && names_phase && t.contains('{')
    });
    match opener {
        Some(i) => {
            let last = (i + 1..lines.len()).take_while(|&j| ph[j] == phase).last().unwrap_or(i);
            let at = (i + 1..=last).rev().find(|&j| requires_module(lines[j]).is_some()).map(|j| j + 1).unwrap_or(i + 1);
            out.insert(at, requires_line("    ", spec));
        }
        None => {
            if out.last().is_some_and(|l| !l.trim().is_empty()) {
                out.push(String::new());
            }
            out.push(format!("on '{phase}' => sub {{"));
            out.push(requires_line("    ", spec));
            out.push("};".into());
        }
    }
    finish(out)
}

/// Remove `module`'s requires lines (in any phase). None if it isn't declared.
pub fn remove(text: &str, module: &str) -> Option<String> {
    let lines: Vec<&str> = text.lines().collect();
    let keep: Vec<String> = lines.iter().filter(|l| requires_module(l).as_deref() != Some(module)).map(|l| l.to_string()).collect();
    (keep.len() != lines.len()).then(|| finish(keep))
}

fn finish(lines: Vec<String>) -> String {
    let mut s = lines.join("\n");
    s.push('\n');
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec(s: &str) -> Spec {
        parse_spec(s).unwrap()
    }

    #[test]
    fn specs() {
        assert_eq!(spec("Plack"), Spec { module: "Plack".into(), version: None });
        assert_eq!(spec("Plack@1.0047").version.as_deref(), Some("== 1.0047"));
        assert_eq!(spec("Plack>=1.0,<2").version.as_deref(), Some(">= 1.0, < 2"));
        assert_eq!(spec("Plack >= 1.0, < 2").version.as_deref(), Some(">= 1.0, < 2"));
        assert_eq!(spec("Plack==1.0047").version.as_deref(), Some("== 1.0047"));
        assert!(parse_spec("Plack~>= 1.0").unwrap_err().to_string().contains("'Plack>=1.0'"));
        assert!(parse_spec("Plack~>1.0").is_err());
        assert!(parse_spec("Plack=>1.0").is_err());
        assert_eq!(engine_target("Plack>=1.0,<2").unwrap(), "Plack~>= 1.0, < 2");
        assert_eq!(spec("Plack>=1.0").version.as_deref(), Some("1.0"));
        assert_eq!(engine_target("Plack@1.0047").unwrap(), "Plack@1.0047");
        assert_eq!(engine_target("MIYAGAWA/Plack-1.0047.tar.gz").unwrap(), "MIYAGAWA/Plack-1.0047.tar.gz");
        assert!(parse_spec("Foo-Bar").is_err());
        assert!(parse_spec("1Foo").is_err());
    }

    #[test]
    fn add_runtime() {
        assert_eq!(add("", &spec("Plack"), "runtime"), "requires 'Plack';\n");
        let cf = "# deps\nrequires 'Moo';\n\non 'test' => sub {\n    requires 'Test::More';\n};\n";
        assert_eq!(add(cf, &spec("Plack"), "runtime"), "# deps\nrequires 'Moo';\nrequires 'Plack';\n\non 'test' => sub {\n    requires 'Test::More';\n};\n");
        assert_eq!(add(cf, &spec("Moo@2.0"), "runtime"), "# deps\nrequires 'Moo', '== 2.0';\n\non 'test' => sub {\n    requires 'Test::More';\n};\n");
    }

    #[test]
    fn add_phase() {
        let cf = "requires 'Moo';\n\non 'test' => sub {\n    requires 'Test::More';\n};\n";
        assert_eq!(add(cf, &spec("Test::Deep"), "test"), "requires 'Moo';\n\non 'test' => sub {\n    requires 'Test::More';\n    requires 'Test::Deep';\n};\n");
        assert_eq!(add(cf, &spec("Test::More>=0.98"), "test"), "requires 'Moo';\n\non 'test' => sub {\n    requires 'Test::More', '0.98';\n};\n");
        assert_eq!(add("requires 'Moo';\n", &spec("Perl::Tidy"), "develop"), "requires 'Moo';\n\non 'develop' => sub {\n    requires 'Perl::Tidy';\n};\n");
        // a test requirement with the same name doesn't count as the runtime one
        assert_eq!(add(cf, &spec("Test::More"), "runtime"), "requires 'Moo';\nrequires 'Test::More';\n\non 'test' => sub {\n    requires 'Test::More';\n};\n");
    }

    #[test]
    fn remove_module() {
        let cf = "requires 'Moo';\nrequires \"Plack\", '1.0';\n";
        assert_eq!(remove(cf, "Plack").as_deref(), Some("requires 'Moo';\n"));
        assert_eq!(remove(cf, "Nope"), None);
    }
}
