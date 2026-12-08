//! The path the resolution-explain trace records for each `open`
//! ([`OpenTrace::path`](borzoi_sema::OpenTrace)).
//!
//! A leading raw `global` is F#'s root marker, not a namespace segment, so the
//! traced path drops it: `open global.Demo` and `open type global.Demo.Calc`
//! trace `Demo` and `Demo.Calc`. An escaped ``` ``global`` ``` is an ordinary
//! identifier, so a path it heads keeps it and names a different entity; the
//! two spellings must trace differently. A bare `global` opens nothing and
//! traces empty. An `open type` whose target is not a plain long identifier (a
//! generic application, an array) is not read, and traces empty under every
//! rooting.
//!
//! The table crosses the rooting, the target's shape and the kind of `open`,
//! and pins each row's traced path. The trace is diagnostic only (no
//! resolution reads it), so it has no FCS counterpart to grade against.

use borzoi_cst::parser::parse;
use borzoi_cst::syntax::{AstNode, ImplFile};
use borzoi_sema::{AssemblyEnv, ProjectItems, SyntaxRecovery, resolve_file};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Open,
    OpenType,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Rooting {
    /// `global.` before the path: the root marker.
    Rooted,
    /// The path alone.
    Relative,
    /// ``` ``global``. ``` before the path: an ordinary identifier.
    Escaped,
    /// `global` in place of the path.
    Bare,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Shape {
    /// One identifier: `Calc`.
    Single,
    /// A dotted path: `Demo.Calc`.
    Dotted,
    /// A generic application: `Demo.Box<int>`.
    Generic,
    /// An array: `Demo.Calc[]`.
    Array,
}

const KINDS: [Kind; 2] = [Kind::Open, Kind::OpenType];
const ROOTINGS: [Rooting; 4] = [
    Rooting::Rooted,
    Rooting::Relative,
    Rooting::Escaped,
    Rooting::Bare,
];
const SHAPES: [Shape; 4] = [Shape::Single, Shape::Dotted, Shape::Generic, Shape::Array];

impl Kind {
    fn keyword(self) -> &'static str {
        match self {
            Kind::Open => "open",
            Kind::OpenType => "open type",
        }
    }

    /// The target shapes this kind of `open` takes: a plain `open` names a
    /// namespace or module, never a type expression.
    fn shapes(self) -> &'static [Shape] {
        match self {
            Kind::Open => &[Shape::Single, Shape::Dotted],
            Kind::OpenType => &SHAPES,
        }
    }
}

/// The `open` declaration a row spells.
fn source(kind: Kind, rooting: Rooting, shape: Shape) -> String {
    let (path, suffix) = match shape {
        Shape::Single => ("Calc", ""),
        Shape::Dotted => ("Demo.Calc", ""),
        Shape::Generic => ("Demo.Box", "<int>"),
        Shape::Array => ("Demo.Calc", "[]"),
    };
    let target = match rooting {
        Rooting::Rooted => format!("global.{path}{suffix}"),
        Rooting::Relative => format!("{path}{suffix}"),
        Rooting::Escaped => format!("``global``.{path}{suffix}"),
        Rooting::Bare => format!("global{suffix}"),
    };
    format!("{} {target}\n", kind.keyword())
}

/// Every row, with the path it must trace.
const TABLE: &[(Kind, Rooting, Shape, &[&str])] = &[
    (Kind::Open, Rooting::Rooted, Shape::Single, &["Calc"]),
    (
        Kind::Open,
        Rooting::Rooted,
        Shape::Dotted,
        &["Demo", "Calc"],
    ),
    (Kind::Open, Rooting::Relative, Shape::Single, &["Calc"]),
    (
        Kind::Open,
        Rooting::Relative,
        Shape::Dotted,
        &["Demo", "Calc"],
    ),
    (
        Kind::Open,
        Rooting::Escaped,
        Shape::Single,
        &["global", "Calc"],
    ),
    (
        Kind::Open,
        Rooting::Escaped,
        Shape::Dotted,
        &["global", "Demo", "Calc"],
    ),
    (Kind::Open, Rooting::Bare, Shape::Single, &[]),
    (Kind::Open, Rooting::Bare, Shape::Dotted, &[]),
    (Kind::OpenType, Rooting::Rooted, Shape::Single, &["Calc"]),
    (
        Kind::OpenType,
        Rooting::Rooted,
        Shape::Dotted,
        &["Demo", "Calc"],
    ),
    (Kind::OpenType, Rooting::Rooted, Shape::Generic, &[]),
    (Kind::OpenType, Rooting::Rooted, Shape::Array, &[]),
    (Kind::OpenType, Rooting::Relative, Shape::Single, &["Calc"]),
    (
        Kind::OpenType,
        Rooting::Relative,
        Shape::Dotted,
        &["Demo", "Calc"],
    ),
    (Kind::OpenType, Rooting::Relative, Shape::Generic, &[]),
    (Kind::OpenType, Rooting::Relative, Shape::Array, &[]),
    (
        Kind::OpenType,
        Rooting::Escaped,
        Shape::Single,
        &["global", "Calc"],
    ),
    (
        Kind::OpenType,
        Rooting::Escaped,
        Shape::Dotted,
        &["global", "Demo", "Calc"],
    ),
    (Kind::OpenType, Rooting::Escaped, Shape::Generic, &[]),
    (Kind::OpenType, Rooting::Escaped, Shape::Array, &[]),
    (Kind::OpenType, Rooting::Bare, Shape::Single, &[]),
    (Kind::OpenType, Rooting::Bare, Shape::Dotted, &[]),
    (Kind::OpenType, Rooting::Bare, Shape::Generic, &[]),
    (Kind::OpenType, Rooting::Bare, Shape::Array, &[]),
];

fn expected(kind: Kind, rooting: Rooting, shape: Shape) -> &'static [&'static str] {
    let rows: Vec<_> = TABLE
        .iter()
        .filter(|(k, r, s, _)| (*k, *r, *s) == (kind, rooting, shape))
        .collect();
    match rows.as_slice() {
        [(_, _, _, path)] => path,
        _ => panic!(
            "the table must hold exactly one row for {kind:?} {rooting:?} {shape:?}, \
             holds {}",
            rows.len()
        ),
    }
}

/// The paths the trace records for `src`, in source order.
fn traced_paths(src: &str) -> Vec<(bool, Vec<String>)> {
    let parsed = parse(src);
    assert!(
        parsed.errors.is_empty(),
        "parse errors in {src:?}: {:?}",
        parsed.errors
    );
    let recovery = SyntaxRecovery::of(&parsed);
    let file = ImplFile::cast(parsed.root).expect("an implementation file");
    let resolved = resolve_file(
        &file,
        &ProjectItems::default(),
        &AssemblyEnv::default(),
        &recovery,
    );
    resolved
        .resolution_trace()
        .opens
        .iter()
        .filter(|o| !o.implicit)
        .map(|o| (o.is_type, o.path.clone()))
        .collect()
}

#[test]
fn every_open_traces_the_path_it_opens() {
    let mut rows = 0;
    let mut wrong = Vec::new();
    for kind in KINDS {
        for &shape in kind.shapes() {
            for rooting in ROOTINGS {
                rows += 1;
                let src = source(kind, rooting, shape);
                let want: Vec<String> = expected(kind, rooting, shape)
                    .iter()
                    .map(|s| s.to_string())
                    .collect();
                let got = traced_paths(&src);
                let want = vec![(kind == Kind::OpenType, want)];
                if got != want {
                    wrong.push(format!("{src:?}: traced {got:?}, want {want:?}"));
                }
            }
        }
    }
    assert_eq!(
        rows,
        TABLE.len(),
        "the table holds a row the crossing does not visit"
    );
    assert!(
        wrong.is_empty(),
        "wrong traced paths:\n{}",
        wrong.join("\n")
    );
}

/// The rooted and escaped spellings name different entities, so for every
/// target shape the trace reads (a plain long identifier), each must trace a
/// path, and the two must trace differently.
#[test]
fn rooted_and_escaped_spellings_trace_apart() {
    for kind in KINDS {
        for shape in [Shape::Single, Shape::Dotted] {
            let rooted = traced_paths(&source(kind, Rooting::Rooted, shape));
            let escaped = traced_paths(&source(kind, Rooting::Escaped, shape));
            for (spelling, traced) in [("rooted", &rooted), ("escaped", &escaped)] {
                assert!(
                    matches!(traced.as_slice(), [(_, path)] if !path.is_empty()),
                    "{kind:?} {shape:?}: the {spelling} spelling traces no path: {traced:?}"
                );
            }
            assert_ne!(
                rooted, escaped,
                "{kind:?} {shape:?}: `global.` and ``global``. trace alike"
            );
        }
    }
}
