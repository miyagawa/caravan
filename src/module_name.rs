//! Whether a string is a module (package) name. One place, with each reader's rule kept
//! apart where the readers differ: what they accept is what their source has always accepted.

/// A package name as Perl takes one: `Foo`, `Foo::Bar_2`, `Encode::JP::2022_JP`. Only the
/// first part can't start with a digit. What a snapshot's provides, `caravan add` and `--with`
/// take.
pub fn is_package(s: &str) -> bool {
    !s.is_empty() && !s.starts_with(|c: char| c.is_ascii_digit()) && s.split("::").all(|part| !part.is_empty() && part.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'))
}

/// CPAN::Meta::Converter's `_is_module_name`, for reading META files as it does: a package
/// name whose first part starts with a letter (`_Foo` isn't one)
pub fn is_meta_module(s: &str) -> bool {
    s.starts_with(|c: char| c.is_ascii_alphabetic()) && is_package(s)
}

/// Letters, digits, `_` and `:` only: the module column of a cpanfile.snapshot line (Carton
/// writes what it was given), and the name in cpanm's `Foo@1.0`
pub fn is_loose(s: &str) -> bool {
    !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == ':')
}

/// A cpanfile `requires` given a git URL, an archive's URL or a path where the module name
/// goes (Carton #99): what to write instead, or None for anything else
pub fn source_as_name_hint(s: &str) -> Option<String> {
    let git = s.ends_with(".git") || s.ends_with(".git/") || s.starts_with("git@") || s.starts_with("git://");
    if git {
        return Some(format!("{s} is a git URL, not a module name. Name the module and give the URL with git:\n  requires 'Your::Module', git => '{s}';\n"));
    }
    if s.starts_with('/') || s.starts_with("./") || s.starts_with("../") || (s.starts_with("file:") && !s.starts_with("file://")) {
        // a file: URL's path as it names it (`%20` is a space), else the path as written
        let path = match crate::http::file_url_path(s) {
            Some(Ok(p)) => p.display().to_string(),
            _ => s.strip_prefix("file:").unwrap_or(s).to_string(),
        };
        return Some(format!("{s} is a path, not a module name. Name the module and give the archive or directory with path:\n  requires 'Your::Module', path => '{path}';\n"));
    }
    if s.contains("://") {
        return Some(format!("{s} is a URL, not a module name. Name the module and give the archive with url:\n  requires 'Your::Module', url => '{s}';\n"));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn source_hints() {
        for g in ["file:///p/repo.git", "https://github.com/a/b.git", "git@github.com:a/b", "git://host/r"] {
            assert!(source_as_name_hint(g).is_some_and(|h| h.contains("git => ")), "{g}");
        }
        assert!(source_as_name_hint("/abs/Foo-1.0.tar.gz").is_some_and(|h| h.contains("path => '/abs/Foo-1.0.tar.gz'")));
        assert!(source_as_name_hint("file:vendor/Foo-1.0.tar.gz").is_some_and(|h| h.contains("path => 'vendor/Foo-1.0.tar.gz'")));
        assert!(source_as_name_hint("file:vendor/My%20Dists/Foo-1.tar.gz").is_some_and(|h| h.contains("path => 'vendor/My Dists/Foo-1.tar.gz'")));
        assert!(source_as_name_hint("https://example.com/Foo-1.0.tar.gz").is_some_and(|h| h.contains("url => 'https://example.com/Foo-1.0.tar.gz'")));
        for m in ["Foo::Bar", "perl", "Foo"] {
            assert!(source_as_name_hint(m).is_none(), "{m}");
        }
    }

    #[test]
    fn rules() {
        for ok in ["Foo", "Foo::Bar", "Foo::Bar_2", "Encode::JP::2022_JP", "_Private", "Foo::_x"] {
            assert!(is_package(ok), "{ok}");
        }
        for bad in ["", "1Foo", "2Foo", "Foo::", "::Foo", "Foo:::Bar", "Foo::::Bar", "Net::SNMP::Util::OID.pm", "Foo-Bar", "Foo'Bar"] {
            assert!(!is_package(bad), "{bad}");
        }
        assert!(is_meta_module("Foo::Bar") && !is_meta_module("_Foo") && !is_meta_module("1Foo"));
        assert!(is_loose("Foo::") && is_loose("1Foo") && !is_loose("Foo-Bar") && !is_loose(""));
    }
}
