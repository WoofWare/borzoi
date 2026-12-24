//! Differential test (`parser::parse` vs FCS): a slot, `abstract inline M<'a> :
//! int -> int with get, set`, and the two specifications a signature file
//! writes the same way, `member M : int` and `val x : int`.
//!
//! FCS holds all three as a `SynValSig`. Each part of one has a closed list of
//! spellings here ([`PARTS`]), and the grid is every slot one or two spellings
//! from a plain one, under each keyword that opens one. Our parser accepts a
//! cell exactly where FCS does, and with its tree; and the trees of two cells
//! of one keyword are equal exactly where [`Spelling::means`] says the two are
//! one slot, so no part of it is one the comparison leaves out.

use std::collections::BTreeMap;
use std::io::Write;

use borzoi_cst::parser::{parse, parse_sig};
use tempfile::NamedTempFile;

use crate::common::normalised_ast::{NormalisedRoot, normalise_fcs_dump, normalise_parse};
use crate::common::{fcs_ast_batch, fcs_parse_had_errors, par_map};

/// What opens a slot, and the file it stands in.
struct Opener {
    is_signature: bool,
    before: &'static str,
    /// A slot of the same kind, to stand after the cell's.
    next: &'static str,
}

const fn opener(is_signature: bool, before: &'static str, next: &'static str) -> Opener {
    Opener {
        is_signature,
        before,
        next,
    }
}

const OPENERS: &[Opener] = &[
    opener(false, "type I =\n    abstract", "    abstract Z : int\n"),
    opener(
        false,
        "type I =\n    abstract member",
        "    abstract Z : int\n",
    ),
    opener(
        false,
        "type I =\n    static abstract",
        "    abstract Z : int\n",
    ),
    opener(
        false,
        "type I =\n    static abstract member",
        "    abstract Z : int\n",
    ),
    opener(
        true,
        "module N\ntype I =\n    abstract",
        "    abstract Z : int\n",
    ),
    opener(
        true,
        "module N\ntype I =\n    abstract member",
        "    abstract Z : int\n",
    ),
    opener(
        true,
        "module N\ntype I =\n    static abstract member",
        "    abstract Z : int\n",
    ),
    opener(
        true,
        "module N\ntype I =\n    member",
        "    member Z : int\n",
    ),
    opener(
        true,
        "module N\ntype I =\n    static member",
        "    member Z : int\n",
    ),
    opener(
        true,
        "module N\ntype I =\n    override",
        "    member Z : int\n",
    ),
    opener(
        true,
        "module N\ntype I =\n    default",
        "    member Z : int\n",
    ),
    opener(true, "module N\nval", "val z : int\n"),
];

/// One spelling of a part.
struct Spelling {
    text: &'static str,
    /// The spelling this one reads as, itself unless it is another way to
    /// write that one.
    means: &'static str,
}

const fn as_it_is(text: &'static str) -> Spelling {
    Spelling { text, means: text }
}

const fn like(text: &'static str, means: &'static str) -> Spelling {
    Spelling { text, means }
}

/// The parts of a slot in the order they are written, the plain spelling of
/// each first.
const PARTS: &[&[Spelling]] = &[
    // What stands between the keyword and the name.
    &[
        as_it_is(" "),
        as_it_is(" inline "),
        as_it_is(" mutable "),
        as_it_is(" inline mutable "),
        as_it_is(" mutable inline "),
        as_it_is(" private "),
        as_it_is(" internal "),
        as_it_is(" public "),
        as_it_is(" inline private "),
        as_it_is(" private inline "),
        as_it_is(" mutable private "),
        as_it_is(" private mutable "),
        as_it_is(" private private "),
        as_it_is(" inline inline "),
    ],
    // The name.
    &[
        as_it_is("M"),
        as_it_is("N"),
        like("``M``", "M"),
        as_it_is("``a b``"),
        as_it_is("(+)"),
        as_it_is("( * )"),
        as_it_is("(|A|)"),
        as_it_is("(|A|_|)"),
        as_it_is("M.N"),
        as_it_is(""),
    ],
    // Its type parameters.
    &[
        as_it_is(""),
        as_it_is("<'a>"),
        like(" <'a>", "<'a>"),
        as_it_is("<'b>"),
        as_it_is("<^a>"),
        as_it_is("<'a, 'b>"),
        as_it_is("<[<Measure>] 'a>"),
        as_it_is("<'a when 'a : equality>"),
        as_it_is("<'a when 'a : equality and 'a : comparison>"),
        as_it_is("< >"),
        like("<>", "< >"),
        as_it_is("<..>"),
        like("< .. >", "<..>"),
        as_it_is("<'a, ..>"),
        as_it_is("<'a,>"),
        as_it_is("<'a, .., 'b>"),
        as_it_is("<int>"),
        as_it_is("<_>"),
    ],
    // Its type.
    &[
        as_it_is(" : int"),
        as_it_is(" : int -> int"),
        as_it_is(" : (int -> int)"),
        as_it_is(" : int * int -> int"),
        as_it_is(" : (int * int) -> int"),
        as_it_is(" : int -> (int -> int)"),
        as_it_is(" : a: int -> int"),
        as_it_is(" : b: int -> int"),
        as_it_is(" : ?a: int -> int"),
        as_it_is(" : [<A>] a: int -> int"),
        as_it_is(" : 'a -> 'a"),
        as_it_is(" : 'a -> 'a when 'a : equality"),
        as_it_is(" : #seq<int> -> int"),
        as_it_is(" :"),
        as_it_is(""),
    ],
    // Its accessors.
    &[
        as_it_is(""),
        as_it_is(" with get"),
        as_it_is(" with set"),
        as_it_is(" with get, set"),
        like(" with set, get", " with get, set"),
        like(" with ``get``", " with get"),
        as_it_is(" with get, get"),
        as_it_is(" with set, set"),
        as_it_is(" with get, set, get"),
        as_it_is(" with get and set"),
        as_it_is(" with get,"),
        as_it_is(" with private get"),
        as_it_is(" with private set"),
        as_it_is(" with internal set"),
        as_it_is(" with get, private set"),
        like(" with private set, get", " with get, private set"),
        as_it_is(" with private get, set"),
        as_it_is(" with private get, internal set"),
        as_it_is(" with foo"),
        as_it_is(" with get, foo"),
        as_it_is(" with foo, set"),
        as_it_is(" with (+)"),
        as_it_is(" with get ()"),
        as_it_is(" with inline get"),
        as_it_is(" with"),
    ],
    // Its value.
    &[
        as_it_is(""),
        as_it_is(" = 1"),
        as_it_is(" = 2"),
        as_it_is(" ="),
    ],
];

/// A slot: what opens it, and the spelling of each part.
struct Cell {
    opener: &'static Opener,
    spellings: Vec<&'static Spelling>,
}

impl Cell {
    fn source(&self) -> String {
        let slot: String = self.spellings.iter().map(|s| s.text).collect();
        format!("{}{slot}\n{}", self.opener.before, self.opener.next)
    }

    fn means(&self) -> Vec<&'static str> {
        self.spellings.iter().map(|s| s.means).collect()
    }
}

/// Every choice of a spelling for each part with at most two that are not the
/// part's plain one.
fn slots() -> Vec<Vec<&'static Spelling>> {
    let mut slots: Vec<(usize, Vec<&'static Spelling>)> = vec![(0, Vec::new())];
    for part in PARTS {
        slots = slots
            .iter()
            .flat_map(|(changed, slot)| {
                part.iter().enumerate().filter_map(move |(i, spelling)| {
                    let changed = changed + usize::from(i > 0);
                    let mut slot = slot.clone();
                    slot.push(spelling);
                    (changed <= 2).then_some((changed, slot))
                })
            })
            .collect();
    }
    slots.into_iter().map(|(_, slot)| slot).collect()
}

/// FCS's tree of `source`, if it accepts it, and how ours differs, if it does.
fn grade(source: &str, is_signature: bool) -> (Option<NormalisedRoot>, Option<String>) {
    let suffix = if is_signature { ".fsi" } else { ".fs" };
    let mut tmp = NamedTempFile::with_suffix(suffix).expect("create tempfile");
    tmp.write_all(source.as_bytes()).expect("write source");
    let json = fcs_ast_batch(tmp.path());
    let theirs = (!fcs_parse_had_errors(&json)).then(|| normalise_fcs_dump(&json));
    let ours = if is_signature {
        parse_sig(source)
    } else {
        parse(source)
    };
    let failure = match &theirs {
        None if ours.errors.is_empty() => Some("FCS rejects it and we do not".to_owned()),
        Some(_) if !ours.errors.is_empty() => {
            Some(format!("FCS accepts it; our errors: {:?}", ours.errors))
        }
        Some(theirs) if normalise_parse(&ours) != *theirs => {
            Some("both accept, with different trees".to_owned())
        }
        _ => None,
    };
    (theirs, failure)
}

#[test]
fn diff_every_part_of_a_slot() {
    let slots = slots();
    let cells: Vec<Cell> = OPENERS
        .iter()
        .flat_map(|opener| {
            slots.iter().map(move |spellings| Cell {
                opener,
                spellings: spellings.clone(),
            })
        })
        .collect();
    let graded = par_map(cells.len(), |i| {
        grade(&cells[i].source(), cells[i].opener.is_signature)
    });

    let mut failures: Vec<String> = cells
        .iter()
        .zip(&graded)
        .filter_map(|(cell, (_, failure))| Some(format!("{}{}", cell.source(), failure.as_ref()?)))
        .collect();
    let mut accepted = 0;
    for opener in OPENERS {
        // FCS's trees under this keyword, by how each prints, beside what each
        // cell of that tree means.
        let mut read: BTreeMap<String, (&Cell, Vec<&str>)> = BTreeMap::new();
        let mut meant: BTreeMap<Vec<&str>, (&Cell, String)> = BTreeMap::new();
        for (cell, (tree, _)) in cells.iter().zip(&graded) {
            let Some(tree) = tree.as_ref().filter(|_| std::ptr::eq(cell.opener, opener)) else {
                continue;
            };
            accepted += 1;
            let tree = format!("{tree:?}");
            let means = cell.means();
            let (first, theirs) = read
                .entry(tree.clone())
                .or_insert_with(|| (cell, means.clone()));
            if *theirs != means {
                failures.push(format!("{}reads as\n{}", cell.source(), first.source()));
            }
            let (first, theirs) = meant.entry(means).or_insert_with(|| (cell, tree.clone()));
            if *theirs != tree {
                failures.push(format!("{}reads unlike\n{}", cell.source(), first.source()));
            }
        }
    }
    assert!(
        failures.is_empty(),
        "{} failures in {} cells:\n\n{}",
        failures.len(),
        cells.len(),
        failures.join("\n\n")
    );
    assert!(accepted > 0 && accepted < cells.len());
}

/// An auto-property's accessors are written as a slot's are. Our parser accepts
/// each spelling of them exactly where FCS does, and with its tree, which holds
/// an accessor's own modifier for no auto-property.
#[test]
fn diff_every_auto_propertys_accessors() {
    let accessors = PARTS[4];
    let failures: Vec<String> = [
        "member val P = 0",
        "member val P : int = 0",
        "member val private P = 0",
        "static member val P = 0",
    ]
    .iter()
    .flat_map(|head| {
        accessors.iter().filter_map(move |accessors| {
            let source = format!(
                "type C() =\n    {head}{}\n    member _.Z = 1\n",
                accessors.text
            );
            let (_, failure) = grade(&source, false);
            Some(format!("{source}{}", failure?))
        })
    })
    .collect();
    assert!(failures.is_empty(), "{}", failures.join("\n\n"));
}
