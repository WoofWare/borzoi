//! Which assemblies an assembly's `[<assembly: InternalsVisibleTo>]`
//! attributes name: its friends, which F# lets see its `internal`
//! declarations.
//!
//! F# reads each argument with `System.Reflection.AssemblyName(arg).Name` and
//! compares that with the referencing assembly's name, ordinally
//! (`AddNonLocalCcu`, CheckDeclarations.fs); an argument that doesn't parse
//! names nobody. A `PublicKey=` in the argument plays no part. The arguments
//! come from the manifest's attributes whose type is
//! `System.Runtime.CompilerServices.InternalsVisibleToAttribute`, with one
//! string argument (`GetInternalsVisibleToAttributes`, CompilerImports.fs;
//! `TryFindInternalsVisibleToAttr` reads nothing from a null one).

use crate::reader::{EnumWidths, FixedArg, Image};

/// One attribute that is, or may be, an `InternalsVisibleTo`.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum Grant {
    /// It names this simple assembly name, or nobody (an argument
    /// `AssemblyName` refuses), but never another name.
    Named(String),
    /// It may name any assembly, and why we can't say which.
    Unread(String),
}

/// The simple name `AssemblyName(arg).Name` gives `arg`, where `arg` is in a
/// spelling whose name we can be sure of: the text before its first comma is
/// non-empty and made of ASCII letters, digits, `_`, `.` and `-`. Such text
/// holds nothing the parser rewrites (no quote, escape or white space), so
/// the parser either gives that text as the name or refuses the whole
/// argument, whatever follows the comma. Any other spelling is `None`: the
/// parser may read a name from it that the text doesn't show.
pub fn certain_simple_name(arg: &str) -> Option<&str> {
    let token = arg.split_once(',').map_or(arg, |(token, _)| token);
    let plain = !token.is_empty()
        && token
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-'));
    plain.then_some(token)
}

/// The attribute's full name, as F# matches it (`classifyILAttrib`).
const IVT: &str = "System.Runtime.CompilerServices.InternalsVisibleToAttribute";

/// The `InternalsVisibleTo` attributes of `image`'s manifest, in its order.
pub(crate) fn grants(image: &Image) -> Vec<Grant> {
    let widths = EnumWidths::new();
    let mut grants = Vec::new();
    for raw in &image.assembly_attributes {
        let owner = match image.attribute_owning_type(raw) {
            Ok(owner) => owner,
            Err(e) => {
                grants.push(Grant::Unread(format!(
                    "an assembly attribute's type can't be named ({e:?})"
                )));
                continue;
            }
        };
        // F# joins the namespace and the name before it compares them, so
        // where the reader splits them doesn't matter.
        let joined = if owner.namespace.is_empty() {
            owner.name.clone()
        } else {
            format!("{}.{}", owner.namespace, owner.name)
        };
        if joined != IVT {
            continue;
        }
        let decoded = match image.decode_attribute(raw, &widths) {
            Ok(decoded) => decoded,
            Err(e) => {
                grants.push(Grant::Unread(format!(
                    "an InternalsVisibleTo doesn't decode ({e:?})"
                )));
                continue;
            }
        };
        match decoded.fixed_args.as_slice() {
            [FixedArg::String(Some(arg))] => grants.push(match certain_simple_name(arg) {
                Some(name) => Grant::Named(name.to_string()),
                None => Grant::Unread(format!(
                    "an InternalsVisibleTo whose name we can't be sure of ({arg:?})"
                )),
            }),
            // `TryFindInternalsVisibleToAttr` reads nothing from either.
            [] | [FixedArg::String(None)] => {}
            other => grants.push(Grant::Unread(format!(
                "an InternalsVisibleTo with other arguments ({other:?})"
            ))),
        }
    }
    grants
}

/// Whether `grants` may name the assembly `name`: one names it, or can't be
/// read. `None` for a name we don't know, which any grant may name.
pub fn may_name(grants: &[Grant], name: Option<&str>) -> bool {
    grants.iter().any(|grant| match (grant, name) {
        (Grant::Named(named), Some(name)) => named == name,
        (Grant::Named(_), None) | (Grant::Unread(_), _) => true,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_is_certain_only_in_the_plain_spelling() {
        assert_eq!(certain_simple_name("Lib.Tests"), Some("Lib.Tests"));
        assert_eq!(
            certain_simple_name("Lib.Tests, PublicKey=0024000004800000"),
            Some("Lib.Tests")
        );
        assert_eq!(certain_simple_name("a-b_c.9"), Some("a-b_c.9"));
        for other in [
            "",
            ",PublicKey=00",
            " Lib",
            "Lib ",
            "\"Lib\"",
            "Li\\,b",
            "Lib\t",
            "Lïb",
            "Lib=1",
        ] {
            assert_eq!(certain_simple_name(other), None, "{other:?}");
        }
    }

    #[test]
    fn a_grant_may_name_an_assembly() {
        let named = |n: &str| Grant::Named(n.to_string());
        assert!(may_name(&[named("App")], Some("App")));
        // F# compares the names ordinally.
        assert!(!may_name(&[named("App")], Some("app")));
        assert!(!may_name(&[named("Other")], Some("App")));
        assert!(!may_name(&[], Some("App")));
        assert!(may_name(&[Grant::Unread("?".into())], Some("App")));
        assert!(may_name(&[named("Other")], None));
        assert!(!may_name(&[], None));
    }
}
