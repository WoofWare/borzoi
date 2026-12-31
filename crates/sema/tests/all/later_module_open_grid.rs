//! What an `open` in a `rec` block names, wherever that comes in the block.
//!
//! F# reads the parts of a `rec` block in an order of its own
//! (`TcMutRecDefns_ComputeEnvs`): first all the modules, then all the `open`s,
//! and the module abbreviations towards the end. So an `open` can name a module
//! that the file declares further down, and what that holds hides what the
//! libraries have by the same names. The walk reads a file from the top, so at
//! the `open` it has read nothing of such a module.
//!
//! Each program has a `rec` block with a module `Opened`, an `open` and a use of a
//! name that both the module and a library have. They cross
//!
//! - what is `rec` ([`Block`]);
//! - where the module is, and whether there is another of its name outside the
//!   block ([`Place`]);
//! - what the `open` names: the module, one nested in it, or either of those by an
//!   abbreviation ([`Named`]);
//! - where the `open` is ([`From`]);
//! - what the module declares, and how the use reads it ([`USES`]).
//!
//! FCS checks them all as one project. Some of them it reports, but it still says
//! what each use reads, and every answer must be that.

use crate::common::full_bcl_env;
use crate::common::use_grade::{FcsVerdict, FileBuilder, Graded, OurVerdict, Site, grade_in};

/// The block that is `rec`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Block {
    /// The module that is the whole file.
    File,
    Namespace,
    /// A module in the file's own.
    Nested,
}

/// Where a module `Opened` is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Place {
    /// In the block, after the use.
    Later,
    /// The same, and another is before the block.
    LaterAndBeforeTheBlock,
    /// In the block, before the use.
    Earlier,
    /// The same, and another is after the block.
    EarlierAndAfterTheBlock,
}

impl Place {
    /// Whether the file has room for the other module.
    fn fits(self, block: Block) -> bool {
        match self {
            Place::Later | Place::Earlier => true,
            // F# rejects two modules of one path, as both would be in the namespace.
            Place::LaterAndBeforeTheBlock => block == Block::Nested,
            Place::EarlierAndAfterTheBlock => block != Block::File,
        }
    }
}

/// What the `open` names. The abbreviation `Short` is beside the module that has the
/// use, on either side of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Named {
    Module,
    Nested,
    Abbreviation { is_later: bool },
    NestedInAbbreviation { is_later: bool },
}

impl Named {
    const ALL: [Named; 6] = [
        Named::Module,
        Named::Nested,
        Named::Abbreviation { is_later: false },
        Named::Abbreviation { is_later: true },
        Named::NestedInAbbreviation { is_later: false },
        Named::NestedInAbbreviation { is_later: true },
    ];

    fn path(self) -> &'static str {
        match self {
            Named::Module => "Opened",
            Named::Nested => "Opened.Nested",
            Named::Abbreviation { .. } => "Short",
            Named::NestedInAbbreviation { .. } => "Short.Nested",
        }
    }
}

/// Where the `open` is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum From {
    /// In the module that has the use.
    TheModule,
    /// In the block, before that module.
    Before,
    /// In the block, after it.
    After,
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
    (block, place, named, from): (Block, Place, Named, From),
    (declaration, use_, probed): (&str, &str, &str),
) -> (String, Site) {
    let mut file = FileBuilder::new(index);
    let label = format!("{block:?}, {place:?}, {named:?}, {from:?}, {declaration:?}");
    let opened = |indent: &str| {
        let depth = match named {
            Named::Module | Named::Abbreviation { .. } => "    ",
            Named::Nested | Named::NestedInAbbreviation { .. } => "        ",
        };
        [
            format!("{indent}module Opened ="),
            format!("{indent}    module Nested ="),
            format!("{indent}        let filler = 0"),
            format!("{indent}{depth}{declaration}"),
        ]
        .join("\n")
    };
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
            if place == Place::LaterAndBeforeTheBlock {
                file.line(&opened(""));
            }
            file.line("module rec Around =");
            "    "
        }
    };
    let is_earlier = matches!(place, Place::Earlier | Place::EarlierAndAfterTheBlock);
    let abbreviates = |later: bool| {
        matches!(named, Named::Abbreviation { is_later } | Named::NestedInAbbreviation { is_later }
            if is_later == later)
    };
    let open = format!("{indent}open {}", named.path());
    let short = format!("{indent}module Short = Opened");
    if from == From::Before {
        file.line(&open);
    }
    if abbreviates(false) {
        file.line(&short);
    }
    if is_earlier {
        file.line(&opened(indent));
    }
    let mut sites = Vec::new();
    file.line(&format!("{indent}module Uses ="));
    file.line(&format!("{indent}    open System"));
    if from == From::TheModule {
        file.line(&format!("    {open}"));
    }
    file.probe(
        &format!("{indent}    let it () = {use_}"),
        probed,
        label,
        &mut sites,
    );
    if !is_earlier {
        file.line(&opened(indent));
    }
    if abbreviates(true) {
        file.line(&short);
    }
    if from == From::After {
        file.line(&open);
    }
    if place == Place::EarlierAndAfterTheBlock {
        if block == Block::Namespace {
            file.line(&format!("namespace Other{index}"));
        }
        file.line(&opened(""));
    }
    (file.text, sites.remove(0))
}

#[test]
fn an_open_in_a_rec_block_names_what_fsharp_opens() {
    let mut files = Vec::new();
    let mut sites = Vec::new();
    // Whether we have to answer. No dotted path is answered past an `open` of one of
    // the project's own modules (#1981).
    let mut has_to_answer = Vec::new();
    let places = [
        Place::Later,
        Place::LaterAndBeforeTheBlock,
        Place::Earlier,
        Place::EarlierAndAfterTheBlock,
    ];
    for block in [Block::File, Block::Namespace, Block::Nested] {
        for place in places.into_iter().filter(|place| place.fits(block)) {
            for named in Named::ALL {
                for from in [From::TheModule, From::Before, From::After] {
                    for case in USES {
                        let index = files.len();
                        let (text, site) = program(index, (block, place, named, from), case);
                        files.push((format!("Program{index}.fs"), text));
                        sites.push(site);
                        has_to_answer.push(
                            matches!(place, Place::Earlier | Place::EarlierAndAfterTheBlock)
                                && matches!(named, Named::Module | Named::Nested)
                                && from == From::TheModule
                                && !case.2.contains('.'),
                        );
                    }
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
    let mut read = 0;
    for (site, has_to_answer) in graded.iter().zip(has_to_answer) {
        let is_right = match (&site.fcs, &site.ours) {
            (FcsVerdict::Resolved(file, range), OurVerdict::Committed(f, r)) => {
                (file, range) == (f, r)
            }
            (_, OurVerdict::Declined) => !has_to_answer,
            _ => false,
        };
        read += usize::from(matches!(site.fcs, FcsVerdict::Resolved(..)));
        if !is_right {
            let Graded {
                label, fcs, ours, ..
            } = site;
            failures.push(format!("{label}: F# {fcs:?}, ours {ours:?}"));
        }
    }
    eprintln!(
        "later_module_open_grid: {} programs, F# reads the file's own name in {read}",
        graded.len()
    );
    assert!(
        failures.is_empty(),
        "{} failures:\n{}",
        failures.len(),
        failures.join("\n")
    );
}
