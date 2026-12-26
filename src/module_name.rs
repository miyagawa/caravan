//! Whether a string is a module (package) name. One place, with each reader's rule kept
//! apart where the readers differ: what they accept is what their source has always accepted.

/// A package name as Perl takes one: `Foo`, `Foo::Bar_2`, `Encode::JP::2022_JP`. Only the
/// first part can't start with a digit (PER-116: Encode::JP::2022_JP was dropped from an
/// artifact's provides). What a snapshot's provides, `bead add` and `--with` take.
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

#[cfg(test)]
mod tests {
    use super::*;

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
