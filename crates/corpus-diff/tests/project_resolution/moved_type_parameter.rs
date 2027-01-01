//! `moved_type_parameter::undo` held to F#'s compiler, in a grid: each way that
//! a type's member can fill a slot, crossed with each shape of its parameters.
//! After the undoing, FCS must place every use of the type's `'K` in the type's
//! header. Where F# doesn't move it, the records must be as FCS gave them.
//!
//! And held to accepting nothing else, without FCS: a use of `'K` said to be
//! declared at each `'K` of a file in turn ([`SOURCE`]).

use std::fmt::Write as _;

use borzoi_corpus_diff::handler_diff::{Handler, Outcome, Variant};
use borzoi_corpus_diff::moved_type_parameter::undo;
use borzoi_corpus_diff::perturb::perturb;
use borzoi_corpus_diff::{DeclSite, FileUses, ProjectUse, UseDecl};
use borzoi_cst::syntax::SyntaxNode;

use super::*;

/// The slot's type, the parameters of the member that fills it, and whether F#
/// moves `'K` to one of them.
const SHAPES: [(&str, &str, bool); 22] = [
    ("'K -> int", "a", false),
    ("'K -> int", "(a: 'K)", true),
    ("'K -> int", "((a: 'K))", true),
    (
        "'K -> int",
        "([<System.ComponentModel.Description \"x\">] a: 'K)",
        true,
    ),
    ("'K -> int", "(_: 'K)", true),
    ("'K -> int", "((a: 'K): 'K)", true),
    ("'K -> int", "((a: 'K) as b)", false),
    ("'K * 'K -> int", "(a, b)", false),
    ("'K * 'K -> int", "(a: 'K, b)", true),
    ("'K * 'K -> int", "(a, b: 'K)", true),
    ("'K * 'K -> int", "(a: 'K, b: 'K)", true),
    ("'K * 'K -> int", "((a: 'K), (b: 'K))", true),
    ("'K -> 'K -> int", "(a: 'K) b", true),
    ("'K -> 'K -> int", "(a: 'K) (b: 'K)", true),
    ("'K list -> int", "(a: 'K list)", false),
    ("'K list * 'K -> int", "(a: 'K list, b: 'K)", true),
    ("('K * 'K) * 'K -> int", "((a: 'K, b: 'K), c)", false),
    ("('K * 'K) * 'K -> int", "((a: 'K, b), (c: 'K))", true),
    ("?a: 'K -> int", "(?a: 'K)", false),
    ("?a: 'K -> int", "((?a): 'K)", false),
    ("('K * 'K) -> int", "((a: 'K, b))", false),
    ("Id<'K> -> int", "(a: 'K)", false),
];

/// What the member belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Owner {
    ClassInterface,
    RecordInterface,
    UnionInterface,
    StructInterface,
    /// The member writes a list of type parameters with nothing in it, `< >`.
    EmptyList,
    /// The same, written `< .. >`.
    OpenList,
    Override,
    Default,
    /// Fills no slot.
    OrdinaryMember,
    /// F# moves the `let`'s own `'K`, which isn't undone (#1857).
    ObjectExpression,
    /// The same in a member, whose type's `'K` it uses.
    ObjectInMember,
    /// F# places it in the original type's header, so it isn't undone.
    Augmentation,
    /// Has a type parameter of its own, `'A`, so it's left alone, though F#
    /// moves the type's `'K`.
    OwnParameter,
}

const OWNERS: [Owner; 13] = [
    Owner::ClassInterface,
    Owner::RecordInterface,
    Owner::UnionInterface,
    Owner::StructInterface,
    Owner::EmptyList,
    Owner::OpenList,
    Owner::Override,
    Owner::Default,
    Owner::OrdinaryMember,
    Owner::ObjectExpression,
    Owner::ObjectInMember,
    Owner::Augmentation,
    Owner::OwnParameter,
];

/// One cell's source: the slot, and the member that fills it. The body uses
/// `'K` too.
fn cell(n: usize, owner: Owner, slot: &str, params: &str) -> String {
    let body = "(ignore (Unchecked.defaultof<'K>); 0)";
    let interface = format!("type I{n}<'K> =\n    abstract M : {slot}\n");
    // Another member uses `'K`, which F# leaves alone.
    let after = "    member _.After(z: 'K list) = z\n";
    let implementation =
        format!("    interface I{n}<'K> with\n        member _.M {params} = {body}\n{after}");
    match owner {
        Owner::ClassInterface => format!("{interface}type T{n}<'K>() =\n{implementation}"),
        Owner::EmptyList | Owner::OpenList => {
            let list = if owner == Owner::EmptyList {
                "< >"
            } else {
                "< .. >"
            };
            let implementation = implementation.replace("_.M ", &format!("_.M{list} "));
            format!("{interface}type T{n}<'K>() =\n{implementation}")
        }
        Owner::RecordInterface => {
            format!("{interface}type T{n}<'K> =\n    {{ F{n} : 'K list }}\n{implementation}")
        }
        Owner::UnionInterface => {
            format!("{interface}type T{n}<'K> =\n    | C{n} of 'K list\n{implementation}")
        }
        Owner::StructInterface => {
            format!("{interface}[<Struct>]\ntype T{n}<'K>(z: 'K list) =\n{implementation}")
        }
        Owner::Override => format!(
            "[<AbstractClass>]\ntype B{n}<'K>() =\n    abstract M : {slot}\n\
             type T{n}<'K>() =\n    inherit B{n}<'K>()\n    override _.M {params} = {body}\n{after}"
        ),
        Owner::Default => format!(
            "type T{n}<'K>() =\n    abstract M : {slot}\n    default _.M {params} = {body}\n{after}"
        ),
        Owner::OrdinaryMember => {
            format!("type T{n}<'K>() =\n    member _.M {params} = {body}\n")
        }
        Owner::ObjectExpression => format!(
            "{interface}let t{n}<'K> () : I{n}<'K> =\n    {{ new I{n}<'K> with\n        member _.M {params} = {body} }}\n"
        ),
        Owner::ObjectInMember => format!(
            "{interface}type T{n}<'K>() =\n    member _.O() : I{n}<'K> =\n        {{ new I{n}<'K> with\n            override _.M {params} = {body} }}\n"
        ),
        Owner::Augmentation => format!(
            "type T{n}<'K>() =\n    abstract M : {slot}\ntype T{n}<'K> with\n    default _.M {params} = {body}\n"
        ),
        Owner::OwnParameter => format!(
            "type I{n}<'K> =\n    abstract M<'A> : {slot}\ntype T{n}<'K>() =\n    interface I{n}<'K> with\n        member _.M<'A> {params} = {body}\n"
        ),
    }
}

/// A property, of which F# moves the `'K` in one accessor alone. The comment is
/// one that the edited copy changes, so the handlers are asked about the `'K`s
/// after it there.
const PROPERTY: &str = "type IP<'K> =
    abstract P : 'K with get, set
type TP<'K>(z: 'K) =
    interface IP<'K> with
        member _.P with get () : 'K = z and set (v: (* ab *) 'K) = ignore (Unchecked.defaultof<'K>)
";

/// More properties, and members and types with two type parameters.
const REST: &str = "
type P<'K> =
    abstract Prop : 'K with get, set
    abstract Item : 'K -> 'K with get, set
type TQ<'K>(z: 'K) =
    interface P<'K> with
        member _.Prop with get () : 'K = z and set (v: 'K) = ignore (Unchecked.defaultof<'K>)
        member _.Item with get (i: 'K) : 'K = i and set (i: 'K) (v: 'K) = ()
type G<'K> =
    abstract M<'B> : 'B -> 'K -> int
type TG<'K>() =
    interface G<'K> with
        member _.M<'B> (b: 'B) a = (ignore (Unchecked.defaultof<'B>); 0)
type E<'K, 'V>() =
    interface System.Collections.Generic.IEqualityComparer<'K> with
        member _.Equals(x: 'K, y: 'K) = (ignore (Unchecked.defaultof<'V>); false)
        member _.GetHashCode(x: 'K) = 0
    interface System.IEquatable<'V> with
        member _.Equals(v: 'V) = (ignore (Unchecked.defaultof<'K>); false)
";

fn is_type_parameter(u: &ProjectUse) -> bool {
    u.symbol_kind.as_deref() == Some("genericparameter")
}

fn place(u: &ProjectUse) -> (usize, usize) {
    match &u.decl {
        UseDecl::InProject(d) => (d.start, d.end),
        other => panic!("a type parameter of this file, not {other:?}"),
    }
}

/// A file whose members can move `'K`, between `⟦` and `⟧`, to the places
/// between `‹` and `›`, from the last header between `«` and `»` before them.
const SOURCE: &str = "module M
type I<'K> =
    abstract M : 'K -> 'K
    abstract Pair : 'K * 'K -> 'K
    abstract List : 'K list -> int
    abstract P : 'K with get, set
type Base<«'K»>() =
    abstract O : 'K -> 'K
    ⟦default _.O(a: ‹'K›) = a⟧
type T<«'K»>(z: 'K) =
    inherit Base<'K>()
    let field (a: 'K) : 'K = a
    member _.Ordinary(a: 'K) : 'K = a
    static member Static(a: 'K) = a
    member _.Object() =
        { new I<'K> with
            member _.M(a: 'K) = a
            member _.Pair((a: 'K, b)) = b
            member _.List(a: 'K list) = 0
            member _.P with get () = z and set (v: 'K) = () }
    ⟦override _.O(a: ‹'K›) : 'K = a⟧
    interface I<'K> with
        ⟦member _.M(a: ‹'K›) : 'K =
            let inner (b: 'K) : 'K = b
            let list (c: 'K list) = c
            let o = { new Base<'K>() with override _.O(d: 'K) = (fun (e: 'K) -> e) d }
            inner a⟧
        ⟦member _.Pair((a: ‹'K›), (b: ‹'K›)) : 'K = a⟧
        ⟦member _.List(a: 'K list) : int = 0⟧
        member _.P
            with ⟦get () : 'K = (fun (a: 'K) -> a) z⟧
            and ⟦set (v: ‹'K›) = (fun (a: 'K) -> ()) v⟧
type T<'K> with
    override _.ToString() = \"\"
    default _.Augments(a: 'K) = a
type Own<'K>() =
    interface I<'K> with
        member _.M<'K>(a: 'K) : 'K = a
        member _.Pair<'A>(a: 'K, b: 'K) : 'K = a
        member _.List<'``K``>(a: 'K) : 'K = a
        member _.Quoted<'``K``>(a: '``K``) : 'K = a
type Quoted<'``K``>() =
    interface I<'K> with
        member _.M(a: 'K) : 'K = a
        member _.Pair((a: '``K``), (b: 'K)) : 'K = a
";

/// Every use of `'K` in [`SOURCE`], said to be declared at every `'K` in turn,
/// is given the header only where it lies in a member that can move `'K` and
/// is said to be declared at one of that member's own places.
#[test]
fn only_a_members_own_annotation_is_taken_for_the_header() {
    /// A member that can move `'K`.
    struct Member {
        range: std::ops::Range<usize>,
        places: Vec<usize>,
        header: usize,
    }
    let mut source = String::new();
    let mut header = 0;
    let mut members: Vec<Member> = Vec::new();
    for c in SOURCE.chars() {
        let at = source.len();
        match c {
            '«' => header = at,
            '⟦' => members.push(Member {
                range: at..at,
                places: Vec::new(),
                header,
            }),
            '⟧' => members.last_mut().unwrap().range.end = at,
            '‹' => members.last_mut().unwrap().places.push(at),
            '»' | '›' => {}
            _ => source.push(c),
        }
    }
    let parse = source_parse(&source, FileKind::Impl);
    let parse = parse.parse().expect("it parses");

    // Each `'K`, in backticks or not: FCS calls both `K`.
    let mut all: Vec<(usize, usize)> = Vec::new();
    for name in ["'K", "'``K``"] {
        all.extend(
            source
                .match_indices(name)
                .map(|(at, _)| (at, at + name.len())),
        );
    }
    let path = PathBuf::from("/M.fs");
    let record = |at: (usize, usize), declared: (usize, usize)| ProjectUse {
        name: "K".to_string(),
        logical_name: None,
        xml_doc_sig: None,
        value: None,
        start: at.0,
        end: at.1,
        is_from_definition: false,
        is_compiler_generated: false,
        decl: UseDecl::InProject(DeclSite {
            file: path.clone(),
            start: declared.0,
            end: declared.1,
        }),
        symbols: Vec::new(),
        symbol_kind: Some("genericparameter".to_string()),
        assembly: None,
        full_name: None,
        declaring: None,
        generic_arity: None,
        is_constructor: false,
    };
    // Every `'K` is declared at itself too, so that each header is.
    let given: Vec<ProjectUse> = all
        .iter()
        .flat_map(|&at| all.iter().map(move |&declared| (at, declared)))
        .map(|(at, declared)| record(at, declared))
        .collect();
    let mut files = [FileUses {
        path: path.clone(),
        diagnostics: Vec::new(),
        uses: given.clone(),
        in_no_file: Arc::from([]),
    }];
    undo(&mut files, &[&parse.root]);
    let mut accepted = 0;
    for (was, is) in given.iter().zip(&files[0].uses) {
        let declared = place(was);
        let by = members
            .iter()
            .find(|m| m.range.contains(&was.start) && m.places.contains(&declared.0));
        let want = by.map_or(declared, |m| (m.header, m.header + 2));
        accepted += usize::from(by.is_some());
        let line = |at: usize| source[..at].lines().count();
        assert_eq!(
            is,
            &record((was.start, was.end), want),
            "line {}, said to be declared on line {}",
            line(was.start),
            line(declared.0)
        );
    }
    // One in `Base`, two in `O`, eight in `M`, three in `Pair` at two places each, and two in `set`.
    assert_eq!(accepted, 1 + 2 + 8 + 3 * 2 + 2);
}

/// Makes one record differ from what FCS gave.
type Doctor = fn(&mut ProjectUse);

fn change_decl(u: &mut ProjectUse, change: fn(&mut DeclSite)) {
    match &mut u.decl {
        UseDecl::InProject(d) => change(d),
        other => panic!("{other:?}"),
    }
}

/// A cell of the grid, and where its text is in its file.
struct Cell {
    owner: Owner,
    params: &'static str,
    /// Whether F# moves `'K` to one of the parameters.
    bare: bool,
    span: std::ops::Range<usize>,
}

/// The grid has a file for each owner, because comparing one takes time that
/// grows faster than the file.
#[test]
#[ignore = "builds/runs FCS; use --ignored for oracle smoke"]
fn a_moved_type_parameter_is_put_back_exactly_where_fsharp_moves_it() {
    const START: &str = "module Grid\ntype Id<'K> = 'K\n";
    let mut oracle = UsesProjectOracle::for_fixtures();
    let mut checked = std::collections::HashSet::new();
    let mut undone = 0;
    for owner in OWNERS {
        let mut source = START.to_string();
        let mut cells = Vec::new();
        for (slot, params, bare) in SHAPES {
            let start = source.len();
            write!(source, "{}", cell(cells.len(), owner, slot, params)).unwrap();
            checked.insert((owner, slot, params));
            cells.push(Cell {
                owner,
                params,
                bare,
                span: start..source.len(),
            });
        }
        undone += check(&mut oracle, &source, &cells, source.len());
    }
    assert_eq!(checked.len(), OWNERS.len() * SHAPES.len());
    let mut source = START.to_string();
    let start = source.len();
    source.push_str(PROPERTY);
    let rest = source.len();
    source.push_str(REST);
    let property = Cell {
        owner: Owner::ClassInterface,
        params: "get () and set (v: 'K)",
        bare: true,
        span: start..rest,
    };
    undone += check(&mut oracle, &source, &[property], rest);
    assert_eq!(
        undone,
        8 * SHAPES.iter().filter(|(_, _, bare)| *bare).count() + 1
    );
}

/// Check one file, which holds `cells` and from `rest` on [`REST`] or nothing.
/// Returns how many of the cells had a move undone.
fn check(oracle: &mut UsesProjectOracle, source: &str, cells: &[Cell], rest: usize) -> usize {
    let tmp = tempfile::tempdir().expect("tempdir");
    let project = tmp.path().join("Grid.fsproj");
    write(
        &project,
        "<Project><ItemGroup><Compile Include=\"Grid.fs\" /></ItemGroup></Project>",
    );
    write(&tmp.path().join("Grid.fs"), source);
    let loaded = load_lsp_project(&project).expect("the LSP serves this project");
    let json = oracle.uses_project(&loaded).expect("FCS answers");
    let sources = [(
        loaded.parses.paths()[0].clone(),
        Arc::clone(&loaded.parses.texts()[0]),
    )];
    let raw = parse_project_uses(&json, &sources).expect("parse FCS uses");
    let mut errors: Vec<_> = raw[0].error_diagnostics().collect();
    errors.extend(raw[0].errors_in_no_file());
    assert!(errors.is_empty(), "F# accepts every cell: {errors:#?}");
    let root: &SyntaxNode = loaded.parses.files()[0].file.syntax();
    let mut fixed: Vec<FileUses> = raw.clone();
    undo(&mut fixed, &[root]);

    // Where the type that owns the member declares `'K`: at its `T…<'K>`.
    let header = |text: &str, from: usize| {
        let at = text
            .find("T")
            .map(|t| text[t..].find("<'K").unwrap() + t)
            .unwrap();
        (from + at + 1, from + at + 3)
    };
    let mut undone_cells = Vec::new();
    for Cell {
        owner,
        params,
        bare,
        span,
    } in cells
    {
        let text = &source[span.clone()];
        let within =
            |u: &&ProjectUse| is_type_parameter(u) && span.start <= u.start && u.end <= span.end;
        let before: Vec<&ProjectUse> = raw[0].uses.iter().filter(within).collect();
        let after: Vec<&ProjectUse> = fixed[0].uses.iter().filter(within).collect();
        let context = format!("{owner:?} {params}\n{text}");
        assert_eq!(before.len(), after.len(), "{context}");
        let changed = before.iter().zip(&after).any(|(b, a)| b != a);
        let fills = !matches!(
            owner,
            Owner::OrdinaryMember
                | Owner::ObjectExpression
                | Owner::ObjectInMember
                | Owner::Augmentation
                | Owner::OwnParameter
        );
        assert_eq!(
            changed,
            fills && *bare,
            "moved by F#, and put back: {context}"
        );
        if !fills {
            continue;
        }
        if changed {
            undone_cells.push(span.clone());
        }
        // Every `'K` from the type's header on is the type's own.
        let own = text.rfind("type T").unwrap() + span.start;
        let declared = header(&source[own..span.end], own);
        for u in after.iter().filter(|u| u.start >= own) {
            assert_eq!(place(u), declared, "{:?}: {context}", u.start..u.end);
        }
    }

    // The right place isn't accepted for a record that differs in one thing.
    let changes: [(&str, Doctor); 5] = [
        ("another kind of symbol", |u| {
            u.symbol_kind = Some("type".to_string());
        }),
        ("another name", |u| u.name = "Z".to_string()),
        ("starting earlier", |u| change_decl(u, |d| d.start -= 1)),
        ("ending later", |u| change_decl(u, |d| d.end += 1)),
        ("in another file", |u| {
            change_decl(u, |d| d.file = PathBuf::from("/elsewhere/Grid.fs"));
        }),
    ];
    let is_moved = |i: usize| raw[0].uses[i] != fixed[0].uses[i];
    for (what, change) in changes {
        let mut doctored = raw.clone();
        for (i, u) in doctored[0].uses.iter_mut().enumerate() {
            if is_moved(i) {
                change(u);
            }
        }
        let mut undone = doctored.clone();
        undo(&mut undone, &[root]);
        assert_eq!(undone[0].uses, doctored[0].uses, "{what}");
    }
    // Nor where FCS has no declaration in the header.
    let headers: Vec<(usize, usize)> = (0..raw[0].uses.len())
        .filter(|&i| is_moved(i))
        .map(|i| place(&fixed[0].uses[i]))
        .collect();
    let mut doctored = raw.clone();
    for u in &mut doctored[0].uses {
        if headers.contains(&(u.start, u.end)) {
            u.decl = UseDecl::Unlocated;
        }
    }
    let mut undone = doctored.clone();
    undo(&mut undone, &[root]);
    assert_eq!(undone[0].uses, doctored[0].uses);

    // The properties and the rest: every place is one in a header.
    let declarations: Vec<(usize, usize)> = source[rest..]
        .match_indices(['<', ','])
        .filter_map(|(at, _)| {
            let line = source[..rest + at].rfind('\n').unwrap() + 1;
            let head = source[line..].starts_with("type ")
                || source[line..rest + at].ends_with("_.M")
                || source[line..rest + at].ends_with("abstract M");
            let quote = rest + at + source[rest + at..].find('\'')?;
            head.then_some((quote, quote + 2))
        })
        .collect();
    let mut seen = 0;
    for u in fixed[0]
        .uses
        .iter()
        .filter(|u| is_type_parameter(u) && u.start >= rest)
    {
        assert!(
            declarations.contains(&place(u)),
            "{:?} {:?} at {:?}",
            u.name,
            &source[u.start..u.end],
            place(u)
        );
        seen += 1;
    }
    assert!(
        seen > 30 || rest == source.len(),
        "the rest holds type parameters: {seen}"
    );

    // And our own answers agree with what is left, but where F# moves `'K` to a
    // member of an object expression (#1857), or to one with a type parameter
    // of its own, which nothing puts back: each of those cells has a
    // difference, and nothing else has.
    let comparison = compare(&loaded, &fixed);
    let differs = |span: &std::ops::Range<usize>| {
        let mut all = comparison.divergences.iter();
        all.any(|d| span.contains(&d.range.0))
    };
    for Cell {
        owner,
        params,
        bare,
        span,
    } in cells
    {
        let left_alone = matches!(
            owner,
            Owner::ObjectExpression | Owner::ObjectInMember | Owner::OwnParameter
        );
        assert_eq!(
            differs(span),
            left_alone && *bare,
            "{owner:?} {params}: {:#?}",
            comparison.divergences
        );
    }
    let outside: Vec<_> = comparison
        .divergences
        .iter()
        .filter(|d| !cells.iter().any(|c| c.span.contains(&d.range.0)))
        .collect();
    assert!(outside.is_empty(), "{outside:#?}");
    // Without the undoing, the cells whose moves it undoes would differ too.
    let unfixed = compare(&loaded, &raw);
    for Cell {
        owner,
        params,
        span,
        ..
    } in cells
    {
        if undone_cells.contains(span) {
            let mut all = unfixed.divergences.iter();
            assert!(
                all.any(|d| span.contains(&d.range.0)),
                "{owner:?} {params}: we answer here"
            );
        }
    }
    undone_cells.len()
}

/// The runner undoes the moves in what FCS says of a project's own text and of
/// the edited copy that the handlers are asked about.
#[test]
#[ignore = "builds/runs FCS; use --ignored for oracle smoke"]
fn a_moved_type_parameter_is_no_divergence_for_the_names_or_the_handlers() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let project = tmp.path().join("P.fsproj");
    write(
        &project,
        "<Project><ItemGroup><Compile Include=\"A.fs\" /></ItemGroup></Project>",
    );
    let source = format!("module A\n\n{PROPERTY}");
    write(&tmp.path().join("A.fs"), &source);
    let run = run_handler_fixtures(vec![project]);
    assert_eq!(run.divergence_details, Vec::<String>::new());
    let [record] = &run.projects[..] else {
        panic!("one project");
    };
    let ProjectVerdict::Comparable { handlers, .. } = &record.verdict else {
        panic!("not comparable: {:?}", record.verdict);
    };
    assert_eq!(handlers.perturbed_skip, None);
    // The edited copy was asked about the setter's `'K`, in its annotation and
    // in its body, at places that aren't the ones in the original.
    let parse = source_parse(&source, FileKind::Impl);
    let copy = perturb(&source, &parse.parse().expect("it parses").root, None);
    let comment = source.find("(* ab *)").expect("the comment");
    let moved: Vec<usize> = source[comment..]
        .match_indices("'K")
        .map(|(at, _)| comment + at)
        .collect();
    assert_eq!(moved.len(), 2);
    for at in moved {
        let there = copy.map(at);
        assert_ne!(there, at, "the edit moves it");
        assert!(
            handlers.probes.iter().any(|p| {
                p.variant == Variant::Perturbed
                    && p.range == (there, there + 2)
                    && p.handler == Handler::Definition
                    && p.outcome == Outcome::Located
            }),
            "no edited probe found the `'K` at {there}: {:#?}",
            handlers.probes
        );
    }
}
