//! An `open` in a `rec` block, of a module that the file declares further down.
//!
//! F# opens such a module, and so its contents hide what earlier `open`s and
//! the libraries have by the same names. The walk reads a file from the top, so
//! at the `open` it has read nothing of the module.
//!
//! Each program has the `rec` block, the module and a use after the `open`, for
//! every combination of
//!
//! - the block: a file's `rec` module, a `rec` namespace, or a nested `rec`
//!   module ([`Block`]);
//! - whether the module comes before the `open` or after the use;
//! - what the `open` names: the module, or one nested in it;
//! - what the module declares, under a name that a library also has, and how the
//!   use reads it ([`USES`]).
//!
//! FCS checks them all as one project, and every answer must be FCS's.

use crate::common::full_bcl_env;
use crate::common::use_grade::{FcsVerdict, FileBuilder, Graded, OurVerdict, Site, grade_in};

/// The block that is `rec`, around the module, the `open` and the use.
#[derive(Debug, Clone, Copy)]
enum Block {
    File,
    Namespace,
    Nested,
}

/// What the module declares, a use of it, and the part of the use that is
/// probed.
const USES: [(&str, &str, &str); 5] = [
    (
        "type DateTime () = static member UtcNow = 1",
        "DateTime.UtcNow",
        "DateTime.UtcNow",
    ),
    ("module List = let map = 1", "List.map", "List.map"),
    ("let id (x : int) = 1", "id 1", "id"),
    ("type Case = | None of int", "None 1", "None"),
    ("exception Failure of int", "Failure 1", "Failure"),
];

/// A file with one program, and the site of its use.
fn program(
    index: usize,
    block: Block,
    is_earlier: bool,
    opens_nested: bool,
    (declaration, use_, probed): (&str, &str, &str),
) -> (String, Site) {
    let mut file = FileBuilder::new(index);
    let label = format!("{block:?}, {declaration:?}, earlier={is_earlier}, nested={opens_nested}");
    let indent = match block {
        Block::File => {
            file.line(&format!("module rec Program{index}"));
            ""
        }
        Block::Namespace => {
            file.line(&format!("namespace rec Program{index}"));
            ""
        }
        Block::Nested => {
            file.line(&format!("module Program{index}"));
            file.line("module rec Around =");
            "    "
        }
    };
    let module = |file: &mut FileBuilder| {
        file.line(&format!("{indent}module Opened ="));
        file.line(&format!("{indent}    module Nested ="));
        let depth = if opens_nested { "        " } else { "    " };
        file.line(&format!("{indent}        let filler = 0"));
        file.line(&format!("{indent}{depth}{declaration}"));
    };
    if is_earlier {
        module(&mut file);
    }
    let mut sites = Vec::new();
    file.line(&format!("{indent}module Uses ="));
    file.line(&format!("{indent}    open System"));
    let path = if opens_nested {
        "Opened.Nested"
    } else {
        "Opened"
    };
    file.line(&format!("{indent}    open {path}"));
    file.probe(
        &format!("{indent}    let it () = {use_}"),
        probed,
        label,
        &mut sites,
    );
    if !is_earlier {
        module(&mut file);
    }
    (file.text, sites.remove(0))
}

#[test]
fn an_open_of_a_later_module_hides_what_the_libraries_have() {
    let mut files = Vec::new();
    let mut sites = Vec::new();
    // Whether we have to answer. No dotted path is answered past an `open` of one of
    // the project's own modules (#1981).
    let mut has_to_answer = Vec::new();
    for block in [Block::File, Block::Namespace, Block::Nested] {
        for is_earlier in [true, false] {
            for opens_nested in [true, false] {
                for case in USES {
                    let index = files.len();
                    let (text, site) = program(index, block, is_earlier, opens_nested, case);
                    files.push((format!("Program{index}.fs"), text));
                    sites.push(site);
                    has_to_answer.push(is_earlier && !case.2.contains('.'));
                }
            }
        }
    }
    let named = files
        .iter()
        .map(|(name, text)| (name.as_str(), text.clone()));
    let named: Vec<(&str, String)> = named.collect();
    let graded = grade_in("later_module_open_grid", &named, &sites, full_bcl_env());
    let mut failures = Vec::new();
    for (site, has_to_answer) in graded.iter().zip(has_to_answer) {
        let is_right = match (&site.fcs, &site.ours) {
            (FcsVerdict::Resolved(file, range), OurVerdict::Committed(f, r)) => {
                (file, range) == (f, r)
            }
            (FcsVerdict::Resolved(..), OurVerdict::Declined) => !has_to_answer,
            _ => false,
        };
        if !is_right {
            let Graded {
                label, fcs, ours, ..
            } = site;
            failures.push(format!("{label}: F# {fcs:?}, ours {ours:?}"));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
