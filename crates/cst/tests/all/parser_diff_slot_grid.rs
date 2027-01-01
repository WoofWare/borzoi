//! Differential test (`parser::parse` vs FCS): a slot, `abstract inline M<'a> :
//! int -> int with get, set`, and the two specifications a signature file
//! writes the same way, `member M : int` and `val x : int`.
//!
//! FCS holds all three as a `SynValSig`. Each part of one has a closed list of
//! spellings here ([`PARTS`]), and the grid is every slot one or two spellings
//! from a plain one, under each keyword that opens one ([`OPENERS`]): FCS's
//! `abstractMemberFlags` in either kind of file, and its `memberFlags` and
//! `val` in a signature. Our parser accepts a cell exactly where FCS does, and
//! with its tree; and the trees of two cells are equal exactly where
//! [`Spelling::means`] says the two are one slot, so no part of it is one the
//! comparison leaves out.
//!
//! What a source generator is given of a file, its syntax wire, says as much:
//! two cells that are not one slot have two wires, but for what
//! [`without_what_no_wire_says`] takes away.
//!
//! The properties of a class are held to the same: `member val P = 0 with get,
//! set`, and `member x.P with get () = 0`.

use std::collections::{BTreeMap, HashSet};
use std::io::Write;

use borzoi_cst::language_version::LanguageVersion;
use borzoi_cst::parser::{FileKind, ParseOptions, parse, parse_sig, parse_with_options};
use tempfile::NamedTempFile;

use crate::common::normalised_ast::{NormalisedRoot, normalise_fcs_dump, normalise_parse};
use crate::common::{fcs_ast_batch, fcs_parse_had_errors, par_map};

/// Where a slot stands.
struct Home {
    is_signature: bool,
    before: &'static str,
    indent: &'static str,
    /// Another slot, to stand after the cell's.
    next: &'static str,
}

/// A type in an implementation file.
const IMPLEMENTATION: &Home = &Home {
    is_signature: false,
    before: "type I =\n",
    indent: "    ",
    next: "abstract Z : int",
};

/// A type in a signature file.
const SIGNATURE: &Home = &Home {
    is_signature: true,
    before: "module N\ntype I =\n",
    indent: "    ",
    next: "member Z : int",
};

/// A module in a signature file.
const MODULE: &Home = &Home {
    is_signature: true,
    before: "module N\n",
    indent: "",
    next: "val z : int",
};

/// The keywords that open a slot, each where it does, but for `static` alone in
/// a signature, which our parser does not take (#1957).
const OPENERS: &[(&Home, &str)] = &[
    (IMPLEMENTATION, "abstract"),
    (IMPLEMENTATION, "abstract member"),
    (IMPLEMENTATION, "static abstract"),
    (IMPLEMENTATION, "static abstract member"),
    (SIGNATURE, "abstract"),
    (SIGNATURE, "abstract member"),
    (SIGNATURE, "static abstract"),
    (SIGNATURE, "static abstract member"),
    (SIGNATURE, "static member"),
    (SIGNATURE, "member"),
    (SIGNATURE, "override"),
    (SIGNATURE, "default"),
    (MODULE, "val"),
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

/// A property's accessors, the plain spelling first.
const ACCESSORS: &[Spelling] = &[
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
    as_it_is(" with private"),
    as_it_is(" with get, private"),
    as_it_is(" with private, set"),
    as_it_is(" with private private get"),
    as_it_is(" with get, , set"),
    as_it_is(" with , set"),
    as_it_is(" with get set"),
    as_it_is(" with get, set,"),
    as_it_is(" with"),
];

/// Stands in a spelling for a line break and the slot's own indentation.
const LINE: char = '⏎';

/// The parts of a slot in the order they are written, the plain spelling of
/// each first. The keyword stands after the first of them.
const PARTS: &[&[Spelling]] = &[
    // What stands before the keyword.
    &[
        as_it_is(""),
        as_it_is("[<A>] "),
        like("[<A>]⏎", "[<A>] "),
        as_it_is("[<B>] "),
        as_it_is("[<A; B>] "),
        as_it_is("[<A>] [<B>] "),
        as_it_is("private "),
        as_it_is("[<A>] private "),
        as_it_is("inline "),
    ],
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
        // `..>` is one token, an operator.
        as_it_is("<'a, ..>"),
        as_it_is("<'a, .. >"),
        as_it_is("<'b, .. >"),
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
        as_it_is(" : 'a when 'a : equality"),
        as_it_is(" : ('a -> 'a) when 'a : equality"),
        as_it_is(" : #seq<int> -> int"),
        as_it_is(" :"),
        as_it_is(""),
    ],
    ACCESSORS,
    // Its value, whose own spellings are #1956's.
    &[
        as_it_is(""),
        as_it_is(" = 1"),
        as_it_is(" = 2"),
        as_it_is(" ="),
    ],
];

/// A slot: what opens it, and the spelling of each part.
struct Cell {
    opener: &'static (&'static Home, &'static str),
    spellings: Vec<&'static Spelling>,
}

impl Cell {
    fn source(&self) -> String {
        let (home, keyword) = self.opener;
        let Home {
            before,
            indent,
            next,
            ..
        } = home;
        let (first, rest) = self.spellings.split_first().expect("a slot has parts");
        let first = first.text.replace(LINE, &format!("\n{indent}"));
        let rest: String = rest.iter().map(|s| s.text).collect();
        format!("{before}{indent}{first}{keyword}{rest}\n{indent}{next}\n")
    }

    fn means(&self) -> Vec<&'static str> {
        let (home, keyword) = self.opener;
        let spellings = self.spellings.iter().map(|s| s.means);
        [home.before, keyword]
            .into_iter()
            .chain(spellings)
            .collect()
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

/// The syntax wire of `source`, which has no error.
fn wire(source: &str, is_signature: bool) -> Vec<u8> {
    let parse = parse_with_options(
        source,
        ParseOptions {
            file_kind: if is_signature {
                FileKind::Sig
            } else {
                FileKind::Impl
            },
            symbols: &HashSet::new(),
            lang: LanguageVersion::V11_0,
        },
    );
    borzoi_syntax_wire::write(&parse)
        .unwrap_or_else(|_| panic!("no wire, for {:?}:\n{source}", parse.errors))
}

/// A source, and what it means: two sources mean one thing if F# reads them as one.
struct Source {
    text: String,
    is_signature: bool,
    means: Vec<&'static str>,
}

/// A source that FCS accepts, and its tree of it.
struct Read<'a> {
    source: &'a Source,
    tree: &'a NormalisedRoot,
    wire: Vec<u8>,
}

/// `means`, but for the two things in the grid that are on no wire: the `..` that
/// ends a list of type parameters, and whether a property's `set` is before its `get`.
fn without_what_no_wire_says(means: &[&str]) -> Vec<String> {
    means
        .iter()
        .map(|part| {
            part.replace(", .. >", ">")
                .replace("<..>", "< >")
                .replace("set v = () and get () = 1", "get () = 1 and set v = ()")
        })
        .collect()
}

/// The sources whose tree is one of another meaning's, or not its own meaning's,
/// and those whose wire is one of another meaning's.
fn misread(read: &[Read]) -> Vec<String> {
    let mut failures = Vec::new();
    let mut of_tree: BTreeMap<String, usize> = BTreeMap::new();
    let mut of_meaning: BTreeMap<&[&str], usize> = BTreeMap::new();
    let mut of_wire: BTreeMap<&[u8], usize> = BTreeMap::new();
    for (i, Read { source, tree, wire }) in read.iter().enumerate() {
        let Source { text, means, .. } = source;
        let first = &read[*of_tree.entry(format!("{tree:?}")).or_insert(i)];
        if first.source.means != *means {
            failures.push(format!("{text}reads as\n{}", first.source.text));
        }
        let first = &read[*of_meaning.entry(means).or_insert(i)];
        if first.tree != *tree {
            failures.push(format!("{text}reads unlike\n{}", first.source.text));
        }
        let first = &read[*of_wire.entry(wire).or_insert(i)];
        if without_what_no_wire_says(&first.source.means) != without_what_no_wire_says(means) {
            failures.push(format!("{text}has the wire of\n{}", first.source.text));
        }
    }
    failures
}

/// Holds our parser to FCS on each of `sources`, and both trees and the wire to
/// what the sources mean.
fn hold(sources: &[Source]) {
    let graded = par_map(sources.len(), |i| {
        let source = &sources[i];
        let (tree, failure) = grade(&source.text, source.is_signature);
        let tree = match failure {
            None => tree.map(|tree| (tree, wire(&source.text, source.is_signature))),
            Some(_) => None,
        };
        (tree, failure)
    });
    let mut failures: Vec<String> = sources
        .iter()
        .zip(&graded)
        .filter_map(|(source, (_, failure))| Some(format!("{}{}", source.text, failure.as_ref()?)))
        .collect();
    let read: Vec<Read> = sources
        .iter()
        .zip(&graded)
        .filter_map(|(source, (tree, _))| {
            let (tree, wire) = tree.as_ref()?;
            Some(Read {
                source,
                tree,
                wire: wire.clone(),
            })
        })
        .collect();
    failures.extend(misread(&read));
    assert!(
        failures.is_empty(),
        "{} failures in {} sources:\n\n{}",
        failures.len(),
        sources.len(),
        failures.join("\n\n")
    );
    assert!(!read.is_empty() && read.len() < sources.len());
}

#[test]
fn diff_every_part_of_a_slot() {
    let slots = slots();
    let sources: Vec<Source> = OPENERS
        .iter()
        .flat_map(|opener| {
            slots.iter().map(move |spellings| Cell {
                opener,
                spellings: spellings.clone(),
            })
        })
        .map(|cell| Source {
            text: cell.source(),
            is_signature: cell.opener.0.is_signature,
            means: cell.means(),
        })
        .collect();
    hold(&sources);
}

/// An auto-property's accessors are written as a slot's are, and are held to
/// the same.
#[test]
fn diff_every_auto_propertys_accessors() {
    let mut sources = Vec::new();
    for keyword in [
        "member val",
        "static member val",
        "override val",
        "default val",
    ] {
        for name in ["P", "P : int", "private P"] {
            for accessors in ACCESSORS {
                let text = accessors.text;
                sources.push(Source {
                    text: format!(
                        "type C() =\n    {keyword} {name} = 0{text}\n    member _.Z = 1\n"
                    ),
                    is_signature: false,
                    means: vec![keyword, name, accessors.means],
                });
            }
        }
    }
    hold(&sources);
}

/// The accessors of a property that gives each a body.
const EXPLICIT_ACCESSORS: &[Spelling] = &[
    as_it_is("get () = 1"),
    as_it_is("set v = ()"),
    as_it_is("private get () = 1"),
    as_it_is("private set v = ()"),
    as_it_is("[<A>] get () = 1"),
    as_it_is("get () = 1 and set v = ()"),
    as_it_is("set v = () and get () = 1"),
    as_it_is("get () = 1 and private set v = ()"),
    as_it_is("private get () = 1 and set v = ()"),
    as_it_is("private get () = 1 and internal set v = ()"),
    as_it_is("get () = 1 and get () = 1"),
    as_it_is("foo () = 1"),
];

#[test]
fn diff_every_propertys_keyword_and_accessors() {
    let mut sources = Vec::new();
    for (keyword, name) in [
        ("member", "x.P"),
        ("static member", "P"),
        ("override", "x.P"),
        ("default", "x.P"),
    ] {
        for accessors in EXPLICIT_ACCESSORS {
            let text = accessors.text;
            sources.push(Source {
                text: format!("type C() =\n    {keyword} {name} with {text}\n    member _.Z = 1\n"),
                is_signature: false,
                means: vec![keyword, accessors.means],
            });
        }
    }
    hold(&sources);
}
