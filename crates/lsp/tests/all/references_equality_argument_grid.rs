//! Find-references over the left of an argument shaped `x = v`, held to FCS
//! both ways over a generated grid, and to what `main` listed before the
//! handler listed any such left side.
//!
//! `f (x = v)` is an equality passed positionally when `f` is a function,
//! and a named argument (or a union case's named field) when `f` is a
//! method, a constructor or a case: the same syntax, read two ways. FCS
//! decides each cell; the grid only generates them. In a file the project
//! serves, the handler lists the left side only where the application's head
//! is one bare identifier that the resolver records as a function or a
//! value; everywhere else it leaves the left side out, as `main` does.
//!
//! Three grids:
//!
//! - [`equality_arguments_are_listed_as_fcs_reads_them`]: the callee (a
//!   module function, bare and qualified, a local function, a function-typed
//!   parameter, a static and an instance method, a constructor, an in-file
//!   and an FSharp.Core union case, each bare, parenthesised once and twice,
//!   and annotated; a lambda, an `if` and a `match` that yield a function;
//!   a dot-lambda's method) by the argument's shape (alone, in doubled
//!   parentheses, in a tuple, optional) by what sits around the `=`;
//! - [`enclosing_constructs_are_graded_by_fcs`]: the construct the `x = v`
//!   sits in (a plain call, a query `join` and `groupJoin … into`, a
//!   builder's join-like custom operation with its own condition word,
//!   custom operations with and without a projection, some named like a
//!   local function, a plain call in a list comprehension and in builders'
//!   computation expressions, and both kinds of indexer), each with a bare
//!   and, where the construct has one, a dotted head;
//! - [`competing_bare_heads_are_graded_by_fcs`]: a bare head `B` that a
//!   function of the file, a function of an opened module, an auto-opened
//!   function and a static method reached by `open type` compete for.
//!
//! For each cell FCS accepts:
//!
//! - **sound**: every location find-references lists from `x`'s binder is a
//!   use FCS reports of `x`, and every location listed from a cursor on the
//!   label is a use of the symbol FCS reports there;
//! - **complete, pinned**: the uses FCS reports of `x` that are not listed
//!   are exactly the left sides of the cells the grid's `declines` names;
//! - **nothing lost**: every location `main` listed, from the binder and from
//!   the label, is still listed (`tests/manifests/references_equality_argument_grid_main/`,
//!   one file per grid, recorded at `main`'s `58ede1d`).
//!
//! Whatever FCS says, an optional label (`?x = v`) is never listed, from the
//! binder or from the label: it is a label under any head.
//!
//! Cells FCS rejects are not graded (FCS's answer about a program it rejects
//! is recovery), but are counted. Files a grid adds beside its cells must
//! check cleanly. Where a cell's listing is known to disagree with FCS on
//! `main` too, and the disagreement is outside this change, the grid pins
//! the cell as such (`known_wrong`), so it fails if the cell starts agreeing
//! or another cell starts disagreeing.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use borzoi::handlers::references;
use borzoi::position::{offset_to_position, position_to_offset};
use borzoi::uri::UriExt as _;
use lsp_types::{
    PartialResultParams, ReferenceContext, ReferenceParams, TextDocumentIdentifier,
    TextDocumentPositionParams, Uri, WorkDoneProgressParams,
};
use tempfile::TempDir;

use crate::common::{
    FileUses, OracleRefScope, invoke_fcs_dump_project_with_refs, parse_fcs_uses_project,
};

/// The declarations of every cell, after its `module` line. Every callee's
/// parameter is named `x`, as is `run`'s, so the label and the local collide.
const PRELUDE: &str = "\
type T(x: bool) =
    static member S(x: bool) = x
    static member S2(x: bool, y: bool) = x && y
    static member O(?x: bool) = defaultArg x false
    member _.I(x: bool) = x
    member _.I2(x: bool, y: bool) = x && y
    member _.IO(?x: bool) = defaultArg x false
type U =
    | Case of bool
    | Named of x: bool
    | Case2 of bool * bool
    | Named2 of x: bool * y: bool
type Ix() =
    member _.Item with get (x: bool) = x
type Ob(x: bool) =
    abstract M: unit -> bool
    default _.M() = x
type Bld() =
    member _.For(xs: 'a list, f: 'a -> 'b list) = List.collect f xs
    member _.Yield(v: 'a) = [ v ]
    [<CustomOperation(\"zipOn\", IsLikeJoin = true, JoinConditionWord = \"by\")>]
    member _.ZipOn(outer: 'a list, inner: 'b list, x: 'a -> 'k, y: 'b -> 'k, r: 'a -> 'b -> 'c) =
        [ for a in outer do
              for b in inner do
                  if x a = y b then
                      yield r a b ]
    [<CustomOperation(\"keep\", MaintainsVariableSpace = true)>]
    member _.Keep(src: 'a list, [<ProjectionParameter>] x: 'a -> bool) = List.filter x src
    [<CustomOperation(\"keep2\", MaintainsVariableSpace = true)>]
    member _.Keep2(src: 'a list, [<ProjectionParameter>] x: 'a -> bool) = List.filter x src
    [<CustomOperation(\"pick\", MaintainsVariableSpace = true)>]
    member _.Pick(src: 'a list, x: bool) = if x then src else []
    [<CustomOperation(\"pick2\", MaintainsVariableSpace = true)>]
    member _.Pick2(src: 'a list, x: bool) = if x then src else []
let bld = Bld()
let g (x: bool) = x
let g2 (x: bool, y: bool) = x && y
module M =
    let g (x: bool) = x
    let xs = [ true ]
    let ix = Ix()
let run (x: bool) (p: bool -> bool) =
    let lf (c: bool) = c
    let t = T(true)
    let xs = [ true ]
    let ix = Ix()
    let keep2 (x: bool) = x
    let pick2 (x: bool) = x
";

/// The text of `run`'s binder `x`, which the cursor asks from unless the
/// call marks its own binder with `⟪x⟫`.
const BINDER: &str = "let run (x";

/// What may sit between the label and the value: the `=`, with whatever
/// FCS reads as trivia around it.
const EQUALS: &[&str] = &[
    " = ",
    "=",
    " (* c *) = ",
    " = (* c *) ",
    " (* c *)= ",
    " =(* c *) ",
    "\n            = ",
    " // c\n            = ",
];

/// Every callee taking one `bool`, as a head of an application.
fn single_heads() -> Vec<String> {
    let names = [
        "g", "M.g", "lf", "p", "T.S", "t.I", "T", "Case", "Named", "Some", "U.Case", "U.Named",
    ];
    let wrappers: [fn(&str) -> String; 4] = [
        |h| h.to_string(),
        |h| format!("({h})"),
        |h| format!("(({h}))"),
        |h| format!("({h} : bool -> _)"),
    ];
    let mut heads: Vec<String> = names
        .iter()
        .flat_map(|n| wrappers.iter().map(move |w| w(n)))
        .collect();
    heads.extend(
        [
            "(fun (c: bool) -> c)",
            "(if true then g else lf)",
            "(match 0 with _ -> T.S)",
        ]
        .map(str::to_string),
    );
    heads
}

/// One generated call, with `«x»` around the label and `‹x›` around the
/// value side, beside its callee head.
fn calls() -> Vec<(String, String)> {
    let mut calls = Vec::new();
    let label = "«x»";
    let value = "‹x›";
    for head in single_heads() {
        for eq in EQUALS {
            calls.push((head.to_string(), format!("{head} ({label}{eq}{value})")));
        }
        calls.push((head.to_string(), format!("{head} (({label} = {value}))")));
        calls.push((
            head.to_string(),
            format!("{head} ((* c *) {label} = {value})"),
        ));
    }
    for head in ["g2", "T.S2", "t.I2", "Case2", "Named2", "U.Named2"] {
        for eq in EQUALS {
            calls.push((
                head.to_string(),
                format!("{head} ({label}{eq}{value}, true)"),
            ));
            calls.push((
                head.to_string(),
                format!("{head} (true, {label}{eq}{value})"),
            ));
        }
    }
    for head in ["T.O", "t.IO"] {
        for eq in EQUALS {
            calls.push((
                head.to_string(),
                format!("{head} (?{label}{eq}Some {value})"),
            ));
        }
    }
    for eq in EQUALS {
        calls.push((
            "_.I".to_string(),
            format!("[ t ] |> List.map _.I({label}{eq}{value})"),
        ));
    }
    // An optional label under heads the handler can prove a function: FCS
    // rejects each, and the label is never listed ([`grade`]).
    for head in LISTED {
        calls.push((head.to_string(), format!("{head} (?{label} = {value})")));
    }
    // The shapes the filter leaves out for a reason other than the head: an
    // explicit construction's and an object expression's arguments.
    for eq in EQUALS {
        calls.push(("new T".to_string(), format!("new T({label}{eq}{value})")));
        calls.push((
            "new Ob".to_string(),
            format!("{{ new Ob({label}{eq}{value}) with override _.M() = true }}"),
        ));
    }
    calls
}

/// The heads, written bare, under which the handler lists the left side of
/// an equality: one identifier the resolver records as a function or a value
/// (a module function, a local function, a function-typed parameter).
const LISTED: &[&str] = &["g", "g2", "lf", "p"];

/// Whether find-references leaves out the left side of `cell`, where FCS
/// reads it as the local `x`: every head but the bare [`LISTED`] ones, except
/// under doubled parentheses, `f ((x = x))`, whose inner pair makes the
/// argument an equality whatever the callee is, and second in a tuple,
/// `f (true, x = x)`, which the label filter does not read as a label. Decided
/// per cell, so listing or losing one more fails.
fn declines(cell: &Cell) -> bool {
    !LISTED.contains(&cell.head.as_str())
        && !cell.call.contains("((«x»")
        && !cell.call.contains("(true, «x»")
}

struct Cell {
    /// The cell's key in the record of `main`'s lists.
    key: String,
    head: String,
    call: String,
    path: PathBuf,
    src: String,
    binder: usize,
    label: (usize, usize),
    value: Option<(usize, usize)>,
}

/// A byte range of a cell's source.
type Span = (usize, usize);

/// Appends `call` to `src`, its markers removed: `«…»` the label, `‹…›` the
/// value side, `⟪…⟫` the binder. Returns their ranges.
fn splice(src: &mut String, call: &str) -> (Option<Span>, Option<Span>, Option<Span>) {
    let (mut label, mut value, mut binder) = (None, None, None);
    let mut rest = call;
    while let Some(i) = rest.find(['«', '‹', '⟪']) {
        src.push_str(&rest[..i]);
        let open = rest[i..].chars().next().expect("a marker");
        let close = match open {
            '«' => '»',
            '‹' => '›',
            _ => '⟫',
        };
        let after_open = &rest[i + open.len_utf8()..];
        let j = after_open.find(close).expect("closed marker");
        let start = src.len();
        src.push_str(&after_open[..j]);
        let range = Some((start, src.len()));
        match open {
            '«' => label = range,
            '‹' => value = range,
            _ => binder = range,
        }
        rest = &after_open[j + close.len_utf8()..];
    }
    src.push_str(rest);
    (label, value, binder)
}

fn render(grid: &str, index: usize, head: &str, call: &str, dir: &Path) -> Cell {
    let module = format!("{grid}{index:03}");
    let mut src = format!("module {module}\n{PRELUDE}    ");
    let (label, value, binder) = splice(&mut src, call);
    src.push_str(" |> ignore\n");
    let binder = match binder {
        Some((start, _)) => start,
        None => src.find(BINDER).expect("binder") + BINDER.len() - 1,
    };
    Cell {
        key: format!("{grid} {call:?}"),
        head: head.to_string(),
        call: call.to_string(),
        path: dir.join(format!("{module}.fs")),
        src,
        binder,
        label: label.expect("label"),
        value,
    }
}

fn params(uri: &Uri, source: &str, byte: usize) -> ReferenceParams {
    ReferenceParams {
        text_document_position: TextDocumentPositionParams {
            text_document: TextDocumentIdentifier { uri: uri.clone() },
            position: offset_to_position(source, byte),
        },
        work_done_progress_params: WorkDoneProgressParams::default(),
        partial_result_params: PartialResultParams::default(),
        context: ReferenceContext {
            include_declaration: false,
        },
    }
}

/// The ranges in `cell`'s file find-references lists from `byte`; none where
/// it gives no list.
fn listed(state: &mut borzoi::server::State, cell: &Cell, byte: usize) -> BTreeSet<(usize, usize)> {
    let uri = Uri::from_file_path(&cell.path).unwrap();
    let locations = references::handle(state, params(&uri, &cell.src, byte)).unwrap_or_default();
    locations
        .iter()
        .map(|location| {
            assert_eq!(
                location.uri, uri,
                "{}: a location in another file",
                cell.call
            );
            (
                position_to_offset(&cell.src, location.range.start),
                position_to_offset(&cell.src, location.range.end),
            )
        })
        .collect()
}

/// The record of what `main` listed at `58ede1d`, by cell key.
const MAIN_LISTS: &str = "tests/manifests/references_equality_argument_grid_main";

/// Set to write [`MAIN_LISTS`] from this run's lists. Only meaningful on a
/// commit whose handler lists no left side, which is what the file records.
const RECORD_MAIN: &str = "BORZOI_RECORD_MAIN_REFERENCES";

/// What one cell listed: from the binder, and from the label.
type Lists = (BTreeSet<(usize, usize)>, BTreeSet<(usize, usize)>);

fn format_ranges(ranges: &BTreeSet<(usize, usize)>) -> String {
    ranges
        .iter()
        .map(|(s, e)| format!("{s}..{e}"))
        .collect::<Vec<_>>()
        .join(",")
}

fn parse_ranges(text: &str) -> BTreeSet<(usize, usize)> {
    text.split(',')
        .filter(|r| !r.is_empty())
        .map(|r| {
            let (s, e) = r.split_once("..").expect("a range");
            (s.parse().expect("a start"), e.parse().expect("an end"))
        })
        .collect()
}

/// `grid`'s record, one file per grid, so the grids, which run side by side,
/// never write one file.
fn main_lists_path(grid: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join(MAIN_LISTS)
        .join(format!("{grid}.txt"))
}

/// Holds `ours` to the record of `main`'s lists for `grid`: every cell is in
/// it, and every location it lists is still listed. With [`RECORD_MAIN`] set,
/// rewrites `grid`'s file from `ours` instead.
fn nothing_lost(grid: &str, ours: &BTreeMap<String, Lists>) -> Vec<String> {
    let path = main_lists_path(grid);
    let text = crate::common::host_fs::read_to_string(&path).unwrap_or_default();
    let prefix = format!("{grid} ");
    if std::env::var_os(RECORD_MAIN).is_some() {
        let mut lines: Vec<String> = text
            .lines()
            .filter(|l| !l.starts_with(&prefix))
            .map(str::to_string)
            .collect();
        for (key, (binder, label)) in ours {
            lines.push(format!(
                "{key}\tbinder:{}\tlabel:{}",
                format_ranges(binder),
                format_ranges(label)
            ));
        }
        lines.sort();
        fs::write(&path, lines.join("\n") + "\n").unwrap();
        return Vec::new();
    }
    let mut main: BTreeMap<&str, Lists> = BTreeMap::new();
    for line in text.lines().filter(|l| l.starts_with(&prefix)) {
        let mut fields = line.split('\t');
        let key = fields.next().expect("a key");
        let binder = fields
            .next()
            .and_then(|f| f.strip_prefix("binder:"))
            .expect("binder");
        let label = fields
            .next()
            .and_then(|f| f.strip_prefix("label:"))
            .expect("label");
        main.insert(key, (parse_ranges(binder), parse_ranges(label)));
    }
    let mut wrong = Vec::new();
    let ours_keys: BTreeSet<&str> = ours.keys().map(String::as_str).collect();
    let main_keys: BTreeSet<&str> = main.keys().copied().collect();
    for key in ours_keys.symmetric_difference(&main_keys) {
        wrong.push(format!("{key}: in only one of this grid and {MAIN_LISTS}"));
    }
    for (key, (binder, label)) in ours {
        let Some((main_binder, main_label)) = main.get(key.as_str()) else {
            continue;
        };
        for lost in main_binder.difference(binder) {
            wrong.push(format!(
                "{key}: from the binder, main listed {lost:?}, now not"
            ));
        }
        for lost in main_label.difference(label) {
            wrong.push(format!(
                "{key}: from the label, main listed {lost:?}, now not"
            ));
        }
    }
    wrong
}

/// What [`grade`] counted over a grid.
#[derive(Debug, Default)]
struct Tally {
    equalities: usize,
    labels: usize,
    rejected: usize,
    declined: usize,
    /// Cells where the left side is an equality and is listed.
    listed: usize,
}

/// Writes `cells` and `extra` (files every cell's project also compiles,
/// before the cells) as one project, asks FCS once, and grades every cell
/// FCS accepts: the binder's list against FCS's uses of `x`, the left sides
/// `declines` names excepted and counted (and the value side where
/// `value_declined` names the cell), and the label's list against the symbol
/// FCS reports at the label. A cell `known_wrong` names must disagree,
/// and no other may. Then holds the lists to `main`'s ([`nothing_lost`]).
fn grade(
    grid: &str,
    dir: &Path,
    cells: &[Cell],
    extra: &[(PathBuf, String)],
    declines: impl Fn(&Cell) -> bool,
    value_declined: impl Fn(&Cell) -> bool,
    known_wrong: impl Fn(&Cell) -> bool,
) -> Tally {
    let mut sources: Vec<(PathBuf, String)> = extra.to_vec();
    sources.extend(cells.iter().map(|c| (c.path.clone(), c.src.clone())));
    let items: String = sources
        .iter()
        .map(|(path, _)| format!("    <Compile Include=\"{}\" />\n", path.display()))
        .collect();
    fs::write(
        dir.join("Grid.fsproj"),
        format!("<Project>\n  <ItemGroup>\n{items}  </ItemGroup>\n</Project>\n"),
    )
    .unwrap();
    for (path, src) in &sources {
        fs::write(path, src).unwrap();
    }
    let paths: Vec<&Path> = sources.iter().map(|(p, _)| p.as_path()).collect();
    let json =
        invoke_fcs_dump_project_with_refs(&paths, &[], OracleRefScope::SdkPlusExtra, &[], None);
    let fcs: Vec<FileUses> = parse_fcs_uses_project(&json, &sources);
    let fcs_file = |path: &Path| {
        fcs.iter()
            .find(|f| f.path.file_name() == path.file_name())
            .unwrap_or_else(|| panic!("FCS reported nothing for {}", path.display()))
    };
    for (path, _) in extra {
        let file = fcs_file(path);
        assert!(
            file.errors.is_empty(),
            "FCS rejects the grid's own file {}: {:?}",
            path.display(),
            file.errors
        );
    }

    let mut state = crate::common::state();
    for (path, src) in &sources {
        state
            .docs
            .insert(Uri::from_file_path(path).unwrap(), src.clone());
    }

    let mut tally = Tally::default();
    let mut wrong = Vec::new();
    let mut ours: BTreeMap<String, Lists> = BTreeMap::new();
    for cell in cells {
        let from_binder = listed(&mut state, cell, cell.binder);
        let from_label = listed(&mut state, cell, cell.label.0);
        assert!(
            ours.insert(cell.key.clone(), (from_binder.clone(), from_label.clone()))
                .is_none(),
            "two cells keyed {}",
            cell.key
        );
        // An optional label (`?x = v`) is a label whatever the head, whether
        // or not FCS accepts the call: never listed from the binder, and no
        // list from it.
        if cell.call.contains("?«x»") {
            if from_binder.contains(&cell.label) {
                wrong.push(format!("{}: the optional label is listed", cell.call));
            }
            if !from_label.is_empty() {
                wrong.push(format!(
                    "{}: from the optional label, listed {from_label:?}",
                    cell.call
                ));
            }
        }
        let file = fcs_file(&cell.path);
        // An error in no file (an unresolved import, say) means FCS checked
        // another program than this one, whatever uses it still reports.
        let of_the_project: Vec<_> = file.errors.iter().filter(|e| e.in_no_file).collect();
        assert!(
            of_the_project.is_empty(),
            "FCS did not check the project cleanly: {of_the_project:?}"
        );
        if !file.errors.is_empty() {
            tally.rejected += 1;
            continue;
        }
        let mut cell_wrong = Vec::new();
        let at = |(start, end): (usize, usize)| {
            file.uses
                .iter()
                .find(|u| u.start == start && u.end == end)
                .and_then(|u| u.decl.clone())
        };
        let local = file
            .uses
            .iter()
            .find(|u| u.is_from_definition && u.start == cell.binder)
            .and_then(|u| u.decl.clone())
            .unwrap_or_else(|| panic!("{}: FCS reports no binder", cell.call));
        if let Some(value) = cell.value {
            assert_eq!(
                at(value).as_ref(),
                Some(&local),
                "{}: FCS reads the value side as another symbol",
                cell.call
            );
        }
        let fcs_uses: BTreeSet<(usize, usize)> = file
            .uses
            .iter()
            .filter(|u| !u.is_from_definition && u.decl.as_ref() == Some(&local))
            .map(|u| (u.start, u.end))
            .collect();
        let equality = fcs_uses.contains(&cell.label);
        if equality {
            tally.equalities += 1;
        } else {
            tally.labels += 1;
        }

        for extra in from_binder.difference(&fcs_uses) {
            cell_wrong.push(format!(
                "{}: listed {:?}, which FCS does not report as a use of `x`",
                cell.call,
                &cell.src[extra.0..extra.1]
            ));
        }
        for missing in fcs_uses.difference(&from_binder) {
            let allowed = (*missing == cell.label && declines(cell))
                || (Some(*missing) == cell.value && value_declined(cell));
            if !allowed {
                cell_wrong.push(format!(
                    "{}: FCS's use at {missing:?} is not listed",
                    cell.call
                ));
            }
        }
        if equality && from_binder.contains(&cell.label) {
            tally.listed += 1;
        }
        if declines(cell) && equality {
            tally.declined += 1;
            if from_binder.contains(&cell.label) {
                cell_wrong.push(format!(
                    "{}: the left side is listed, so `declines` is out of date",
                    cell.call
                ));
            }
        }

        if !from_label.is_empty() {
            let label_decl = at(cell.label);
            for (start, end) in &from_label {
                let fcs_decl = file
                    .uses
                    .iter()
                    .find(|u| u.start == *start && u.end == *end)
                    .and_then(|u| u.decl.clone());
                if label_decl.is_none() || fcs_decl != label_decl {
                    cell_wrong.push(format!(
                        "{}: from the label, listed {start}..{end}, a use of {fcs_decl:?}, where FCS's label is {label_decl:?}",
                        cell.call
                    ));
                }
            }
        }
        match (known_wrong(cell), cell_wrong.is_empty()) {
            (true, true) => wrong.push(format!(
                "{}: pinned as disagreeing with FCS, but agrees",
                cell.call
            )),
            (true, false) => eprintln!("known disagreement: {}", cell_wrong.join("; ")),
            (false, _) => wrong.extend(cell_wrong),
        }
    }
    eprintln!("{grid}: {} cells: {tally:?}", cells.len());
    wrong.extend(nothing_lost(grid, &ours));
    assert!(
        wrong.is_empty(),
        "{} disagreements:\n{}",
        wrong.len(),
        wrong.join("\n")
    );
    tally
}

#[test]
fn equality_arguments_are_listed_as_fcs_reads_them() {
    let tmp = TempDir::new().unwrap();
    let cells: Vec<Cell> = calls()
        .iter()
        .enumerate()
        .map(|(i, (head, call))| render("Cell", i, head, call, tmp.path()))
        .collect();
    let tally = grade(
        "Cell",
        tmp.path(),
        &cells,
        &[],
        declines,
        |_| false,
        |_| false,
    );
    assert!(
        tally.equalities > 0 && tally.labels > 0 && tally.declined > 0 && tally.listed > 0,
        "both readings are reached, and a declined and a listed equality: {tally:?}"
    );
}

/// The constructs an `x = v` can sit in, each as `(construct, head, call)`,
/// with a bare head and a dotted one.
fn construct_calls() -> Vec<(&'static str, &'static str, String)> {
    let mut out = Vec::new();
    for head in ["g", "M.g"] {
        out.push(("call", head, format!("{head} («x» = ‹x›)")));
        out.push(("call", head, format!("{head}(«x» = ‹x›)")));
        out.push(("optional label", head, format!("{head} (?«x» = ‹x›)")));
        out.push((
            "call in a computation expression",
            head,
            format!("[ for _ in [ 0 ] -> {head} («x» = ‹x›) ]"),
        ));
        out.push((
            "call in a computation expression",
            head,
            format!("seq {{ yield {head} («x» = ‹x›) }}"),
        ));
        out.push((
            "call in a computation expression",
            head,
            format!("async {{ return {head} («x» = ‹x›) }}"),
        ));
        out.push((
            "call in a computation expression",
            head,
            format!("bld {{ for _ in xs do yield {head} («x» = ‹x›) }}"),
        ));
        out.push((
            "call in a computation expression",
            head,
            format!("query {{ for _ in xs do select ({head} («x» = ‹x›)) }}"),
        ));
    }
    for head in ["xs", "M.xs"] {
        out.push((
            "join",
            head,
            format!("query {{ for ⟪x⟫ in {head} do join y in {head} on («x» = y); select x }}"),
        ));
        out.push((
            "groupJoin",
            head,
            format!(
                "query {{ for ⟪x⟫ in {head} do groupJoin y in {head} on («x» = y) into gs; select gs }}"
            ),
        ));
        out.push((
            "join-like custom operation",
            head,
            format!("bld {{ for ⟪x⟫ in {head} do zipOn y in {head} by («x» = y); yield x }}"),
        ));
        out.push((
            "custom operation",
            head,
            format!("bld {{ for ⟪x⟫ in {head} do keep («x» = true); yield x }}"),
        ));
    }
    for head in ["keep", "keep2"] {
        out.push((
            "custom operation with a projection",
            head,
            format!("bld {{ for ⟪x⟫ in xs do {head} («x» = true); yield x }}"),
        ));
    }
    for head in ["pick", "pick2"] {
        out.push((
            "custom operation",
            head,
            format!("bld {{ for _ in xs do {head} («x» = ‹x›); yield 0 }}"),
        ));
    }
    for head in ["ix", "M.ix"] {
        out.push(("dotted indexer", head, format!("{head}.[«x» = ‹x›]")));
        out.push(("indexer", head, format!("{head}[«x» = ‹x›]")));
    }
    out
}

/// The left side of `x = v` in a construct, a bare and a dotted head each:
/// FCS decides whether it is an equality. The handler lists it under a call
/// of the bare function `g`, alone or in a list comprehension.
///
/// Inside a builder's computation expression (`seq`, `async`, `query`, a
/// builder of the cell's own) the resolver records neither side of a call's
/// `x = v`, nor of a custom operation's argument, so neither is listed, as
/// on `main`. A custom operation's left side is left out by the label
/// filter. `keep2` and `pick2` are also local functions of `run`, so their
/// names compete with the operations'.
///
/// Indexers are pinned as disagreeing with FCS (`main` lists the left of
/// `ix.[x = v]` and `ix[x = v]` from the binder, and FCS reads it as the
/// indexer's named argument), which is outside this change.
#[test]
fn enclosing_constructs_are_graded_by_fcs() {
    let tmp = TempDir::new().unwrap();
    let constructs = construct_calls();
    let cells: Vec<Cell> = constructs
        .iter()
        .enumerate()
        .map(|(i, (construct, head, call))| {
            let mut cell = render("Ctor", i, head, call, tmp.path());
            cell.key = format!("Ctor {construct} {call:?}");
            cell.head = format!("{construct}: {head}");
            cell
        })
        .collect();
    let listed_here = |cell: &Cell| {
        cell.head == "call: g"
            || cell.head == "call in a computation expression: g" && cell.call.starts_with('[')
    };
    let tally = grade(
        "Ctor",
        tmp.path(),
        &cells,
        &[],
        |cell| !listed_here(cell),
        |cell| cell.call.contains(" { "),
        |cell| cell.head.contains("indexer"),
    );
    assert!(
        tally.equalities > 0 && tally.declined > 0 && tally.listed > 0,
        "both readings are reached, and a declined and a listed equality: {tally:?}"
    );
}

/// What a competition cell's own file declares or opens before the call.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Local {
    /// `let B (x: bool) = x`.
    Function,
    /// `open {ns}.Lib`, whose `B` is a function.
    OpenModule,
    /// `open type {ns}.S`, whose `B` is a static method.
    OpenType,
}

/// Every ordering of every subset of `items`.
fn orderings<T: Copy + PartialEq>(items: &[T]) -> Vec<Vec<T>> {
    let mut out = vec![Vec::new()];
    for (i, &item) in items.iter().enumerate() {
        let rest: Vec<T> = items
            .iter()
            .enumerate()
            .filter(|(j, _)| *j != i)
            .map(|(_, &t)| t)
            .collect();
        for tail in orderings(&rest) {
            let mut v = vec![item];
            v.extend(tail);
            if !out.contains(&v) {
                out.push(v);
            }
        }
    }
    out
}

/// A bare head `B (x = v)` whose `B` competes: a function of the cell's own
/// file, a function of an opened module, a function of an `[<AutoOpen>]`
/// module, and a static method reached by `open type`, each with a parameter
/// `x`, in every order the cell's file can put its own declarations. FCS
/// decides which `B` each cell names. Each cell is a namespace of its own,
/// of two files, in one project.
///
/// The handler lists the left side exactly where the resolver records `B`
/// as a function: wherever FCS reads a method, the resolver must not. It
/// leaves `B` unrecorded, and the left side unlisted as on `main`, in the
/// cells of [`UNPROVED_COMPETITIONS`].
/// The competition cells, by whether `[<AutoOpen>]` provides `B` and what the
/// cell's own file declares in order, where FCS reads `B` as a function and
/// the resolver does not record it as one: an `open` of a module after an
/// `open type` (the resolver does not decide which one a later name comes
/// from), and an auto-opened `B` alone.
const UNPROVED_COMPETITIONS: &[(bool, &[Local])] = &[
    (false, &[Local::OpenType, Local::OpenModule]),
    (
        false,
        &[Local::Function, Local::OpenType, Local::OpenModule],
    ),
    (
        false,
        &[Local::OpenType, Local::Function, Local::OpenModule],
    ),
    (true, &[]),
    (true, &[Local::OpenType, Local::OpenModule]),
    (true, &[Local::Function, Local::OpenType, Local::OpenModule]),
    (true, &[Local::OpenType, Local::Function, Local::OpenModule]),
];

#[test]
fn competing_bare_heads_are_graded_by_fcs() {
    let tmp = TempDir::new().unwrap();
    let mut libs = Vec::new();
    let mut cells = Vec::new();
    for auto_open in [false, true] {
        for locals in orderings(&[Local::Function, Local::OpenModule, Local::OpenType]) {
            if !auto_open && locals.is_empty() {
                continue;
            }
            for call in ["B («x» = ‹x›)", "B(«x» = ‹x›)", "B (?«x» = ‹x›)"] {
                let ns = format!("Nb{:03}", cells.len());
                let mut lib = format!(
                    "namespace {ns}\ntype S =\n    static member B(x: bool) = x\nmodule Lib =\n    let B (x: bool) = x\n"
                );
                if auto_open {
                    lib.push_str("[<AutoOpen>]\nmodule Auto =\n    let B (x: bool) = x\n");
                }
                libs.push((tmp.path().join(format!("{ns}Lib.fs")), lib));
                let mut src = format!("module {ns}.Main\n");
                for local in &locals {
                    src.push_str(&match local {
                        Local::Function => "let B (x: bool) = x\n".to_string(),
                        Local::OpenModule => format!("open {ns}.Lib\n"),
                        Local::OpenType => format!("open type {ns}.S\n"),
                    });
                }
                src.push_str("let x = true\nlet r = ");
                let binder = src.len() - "x = true\nlet r = ".len();
                let (label, value, _) = splice(&mut src, call);
                src.push('\n');
                let unproved = UNPROVED_COMPETITIONS
                    .iter()
                    .any(|(a, l)| *a == auto_open && *l == locals.as_slice());
                cells.push(Cell {
                    key: format!("Nb auto_open={auto_open} {locals:?} {call:?}"),
                    head: if unproved { "unproved B" } else { "B" }.to_string(),
                    call: format!("auto_open={auto_open} {locals:?}: {call}"),
                    path: tmp.path().join(format!("{ns}Main.fs")),
                    src,
                    binder,
                    label: label.expect("label"),
                    value,
                });
            }
        }
    }
    let tally = grade(
        "Nb",
        tmp.path(),
        &cells,
        &libs,
        |cell| cell.head == "unproved B",
        |_| false,
        |_| false,
    );
    assert!(
        tally.equalities > 0 && tally.labels > 0 && tally.listed > 0,
        "both readings are reached, and a listed equality: {tally:?}"
    );
    assert_eq!(
        tally.declined,
        2 * UNPROVED_COMPETITIONS.len(),
        "every unproved competition is an equality to FCS: {tally:?}"
    );
    let optional = cells.iter().filter(|c| c.call.contains("?«x»")).count();
    assert_eq!(
        tally.rejected, optional,
        "FCS accepts every competition but the optional labels', which name no optional parameter: {tally:?}"
    );
}
