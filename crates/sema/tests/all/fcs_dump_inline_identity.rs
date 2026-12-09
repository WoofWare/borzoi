//! A child given an inline root `D` answers a request carrying its sources'
//! texts byte for byte as a fresh child without one, in the same working
//! directory, answers the same request on disk with each carried text
//! written at its own name and nothing else under `D`: its **twin**. Whatever
//! it cannot answer so, it refuses.
//!
//! Every FCS oracle request of this crate's tests carries its sources inline
//! ([`VirtualSource`]), under the inline root the harness gives every
//! current-oracle child. That stands in for files only if the two are
//! answered alike, so for every op and projection taking inline text this
//! asks the current oracle (`fcs-dump`; the legacy oracle takes no texts)
//! each request of a sample twice: inline, of a child given an inline root
//! of this test's own, and as its twin, of a child given none, after the
//! request's texts are written at exactly the names the inline request
//! carries them under. The two answers must be byte-identical, a refusal
//! included, with no spelling substituted, but for one thing no request
//! decides: the number in the name FCS gives each `activePatternResult`
//! binder it generates is drawn from a counter global to the oracle's
//! process, so each occurrence of such a binder's name is renamed by order
//! of appearance, and every other byte compared as answered ([`canonical`]).
//!
//! Each request is asked in two layouts ([`Layout`]): its sources directly in
//! the root, and in a directory below it. A single-file request's source
//! stands in the root itself, so the oracle refuses one below it, with its
//! exact answer. Each worker holds one oracle child at a time, as the
//! process-wide child budget requires: every inline request of a share goes
//! to one rooted child, resident as the harness's children are, then each
//! twin to a fresh child without a root, its files written just before the
//! child starts and removed once it is answered, the root otherwise empty.
//!
//! The cells are generated programs, hand cells for the projections and
//! spellings the generators do not reach (attributes, overloads, a parse
//! error, a check error, a file with no module header, `#I`, `#r` and
//! `#load` lines, `__SOURCE_DIRECTORY__`, `__SOURCE_FILE__`, `#line`, a
//! byte order mark, an XML doc include
//! of a sibling and of a file above the source's directory), and each of
//! those mutated by the hostile source alphabet ([`source::alphabet`]): line
//! ends of each spelling, a byte order mark, Unicode line separators, a NUL,
//! directives and their lookalikes, long runs. A mutation whose result is
//! not UTF-8 is no text a request can carry, and is skipped; its dimension is
//! reached by its other entries. `cargo test` asks a sample of them
//! ([`sample`]), which covers every op crossed with every layout and every
//! text row; the whole matrix is a CI sweep
//! ([`every_inline_request_is_answered_as_its_twin_is`]).
//!
//! No op shows `__SOURCE_DIRECTORY__`'s value. FCS derives it from the
//! source's path, which the answers' ranges show, so their agreement on
//! the path holds the directory's.
//!
//! No op expands an XML doc include (FCS does so writing an XML doc file, or
//! asked for a symbol's expanded text, which no op asks for), so a request
//! whose text includes a sibling of its source, a file under the root the
//! shim refuses FCS, agrees with its twin as one including a file above the
//! root does; an op that came to expand one would be refused for the sibling,
//! and differ here.
//!
//! What the oracle refuses of an inline request, each class with the exact
//! answer it gives, is [`each_refusal_class_is_refused_with_its_answer`];
//! what the file system shim answers at and under the root, for each member
//! of FCS's file system that reaches the disk, is
//! [`the_shim_answers_as_the_twin_disk_would`]; that no spelling of a file
//! under the root is read from disk is
//! [`no_spelling_of_a_file_under_the_root_is_read_from_disk`].

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use borzoi_oracle_harness::hostile::coverage;
use borzoi_oracle_harness::hostile::fs::{Change, HostileFs, State};
use borzoi_oracle_harness::hostile::name::{self, Name};
use borzoi_oracle_harness::hostile::spelling::{self, Means};
use borzoi_oracle_harness::hostile::{Dimension, source};
use borzoi_oracle_harness::par_map::par_map;

use crate::common::{
    ensure_abbrev_fixture_built, ensure_assembly_fixture_built,
    ensure_case_pattern_dup_fixture_built, ensure_ext_universe_fixture_built,
    ensure_type_provider_fixture_built, fcs_dump_in, virtual_root, virtual_source,
    with_fcs_child_in,
};

/// The regeneration command for this harness's hostile censuses, both of
/// them: the ignored test included, as it writes `fcs_dump_inline_source`'s.
const REGENERATE: &str = "BORZOI_UPDATE_MANIFESTS=1 nix develop -c cargo test -p borzoi-sema \
     --test all fcs_dump_inline_identity:: -- --include-ignored";

/// The single-file projections the tests ask for.
const FILE_KINDS: &[&str] = &[
    "uses",
    "attrs",
    "types",
    "binder-types",
    "parse-errors",
    "check-diagnostics",
    "overloads",
    "assembly-entities",
    "extension-members",
];

/// The references single-file projection `kind` is asked with: the assembly
/// projections describe a reference and answer nothing without one, and
/// `extension-members` describes only its first, so the extension fixture
/// leads for it; the others read none.
fn kind_refs(kind: &str) -> Vec<String> {
    let assembly = ensure_assembly_fixture_built().display().to_string();
    let extensions = ensure_ext_universe_fixture_built().display().to_string();
    match kind {
        "assembly-entities" => vec![assembly, extensions],
        "extension-members" => vec![extensions, assembly],
        _ => Vec::new(),
    }
}

/// An extension member the extension fixture declares in F#, which the
/// `extension-members` twin answers must report.
const FIXTURE_EXTENSION: &str = "\"ContainsKey\"";

/// The file every project request checks before the cell, so a project op
/// reads an earlier file as well as the one under test.
const LEAD: (&str, &str) = ("Lead.fs", "module Lead\nlet lead = 1\n");

/// The hand cell whose include names a sibling of its source.
const SIBLING_INCLUDE: &str =
    "module Included\n/// <include file=\"Doc.xml\" path=\"doc/member\"/>\nlet included = 1\n";

/// The hand cell whose include names a file above its source's directory.
const ABOVE_INCLUDE: &str =
    "module Above\n/// <include file=\"../Doc.xml\" path=\"doc/member\"/>\nlet above = 1\n";

/// Cells for the projections and spellings the generated programs do not
/// reach.
const HAND_CELLS: &[&str] = &[
    "module Attrs\n[<System.Obsolete(\"o\")>]\nlet f () = 1\nlet g = f ()\n",
    "module Overloads\nlet m = System.Math.Max(1, 2)\nlet s = System.String.Join(\",\", [| \"a\" |])\n",
    "module ParseError\nlet x = (\n",
    "module CheckError\nlet x: int = \"s\"\n",
    "let headerless = 1\nlet again = headerless + 1\n",
    "#I \".\"\nlet searched = 1\n",
    "#r \"Missing.dll\"\nlet referenced = 1\n",
    "#load \"Other.fs\"\nlet loaded = 1\n",
    HERE,
    SOURCE_FILE,
    MOVED,
    LINE_MOVED,
    "\u{FEFF}module Bom\nlet bom = 1\n",
    SIBLING_INCLUDE,
    ABOVE_INCLUDE,
];

/// The hand cell holding `__SOURCE_DIRECTORY__`.
const HERE: &str = "module Here\nlet here = __SOURCE_DIRECTORY__\n";

/// The hand cell holding `__SOURCE_FILE__`.
const SOURCE_FILE: &str = "module File\nlet file = __SOURCE_FILE__\n";

/// The hand cell moving its lines to another file with a `# 1` directive.
const MOVED: &str = "module Moved\n# 1 \"Elsewhere.fs\"\nlet moved = 1\n";

/// The hand cell moving its lines to another file with a `#line` directive.
const LINE_MOVED: &str = "module LineMoved\n#line 7 \"Elsewhere.fs\"\nlet moved = __LINE__\n";

/// The text rows: the hand cells whose answer depends on where their source
/// stands, its directory or its name.
const TEXT_ROWS: &[&str] = &[
    HERE,
    SOURCE_FILE,
    MOVED,
    LINE_MOVED,
    SIBLING_INCLUDE,
    ABOVE_INCLUDE,
];

/// Where a request's sources stand under the inline root.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Layout {
    /// Directly in the root.
    Flat,
    /// In a directory of their own below the root.
    Tree,
}

/// Both layouts.
const LAYOUTS: [Layout; 2] = [Layout::Flat, Layout::Tree];

/// One cell: its file name, its text, and the hostile dimensions it draws.
struct Cell {
    name: String,
    text: String,
    hostile: BTreeSet<Dimension>,
}

/// The sample (the module docs). The hand cells come first, in
/// [`HAND_CELLS`]' order.
fn cells() -> Vec<Cell> {
    let mut bases: Vec<String> = HAND_CELLS.iter().map(|s| (*s).to_owned()).collect();
    for seed in 1..=3 {
        bases.push(
            crate::common::generator::generate(crate::common::generator::seed_tape(seed, 4096)).src,
        );
    }
    for seed in 1..=2 {
        bases.push(crate::common::scope_gen::generate_seed(seed).src);
    }
    let mut texts: Vec<(String, BTreeSet<Dimension>)> =
        bases.iter().map(|b| (b.clone(), BTreeSet::new())).collect();
    for (i, entry) in source::alphabet().entries().iter().enumerate() {
        let base = &bases[i % bases.len()];
        assert!(entry.value.varies(base), "{}", entry.why);
        let Ok(mutated) = String::from_utf8(entry.value.apply(base)) else {
            continue;
        };
        texts.push((mutated, BTreeSet::from([entry.dimension])));
    }
    texts
        .into_iter()
        .enumerate()
        .map(|(i, (text, hostile))| Cell {
            name: format!("Cell{i:03}.fs"),
            text,
            hostile,
        })
        .collect()
}

/// The sample `cargo test` runs ([`an_inline_request_is_answered_as_its_twin_is`]):
/// the cells of [`cells`] that are text rows ([`TEXT_ROWS`]). Each is asked
/// every request of every op in both layouts, so the sample covers every op
/// and projection crossed with every layout and every text row, and with
/// them every request the oracle must refuse (a single-file request below
/// the root, for each projection), as
/// [`the_sample_covers_every_class`] checks. The whole matrix of cells is
/// [`every_inline_request_is_answered_as_its_twin_is`], a CI sweep.
fn sample() -> Vec<Cell> {
    cells()
        .into_iter()
        .filter(|c| TEXT_ROWS.contains(&c.text.as_str()))
        .collect()
}

/// The index in `cells` of the cell holding `text`.
fn cell_of(cells: &[Cell], text: &str) -> usize {
    cells
        .iter()
        .position(|c| c.text == text)
        .expect("a cell holding the text")
}

/// The prefix of the name FCS gives a binder it generates to hold an active
/// pattern's result, followed by a number from a counter global to the
/// oracle's process, which differs between two children asked the same
/// request.
const GENERATED_NAME: &str = "activePatternResult";

/// Whether `text` spells `name` as a whole, not followed by another digit.
fn spells(text: &str, name: &str) -> bool {
    text.match_indices(name)
        .any(|(at, _)| !text[at + name.len()..].starts_with(|c: char| c.is_ascii_digit()))
}

/// Whether `name`, a binder's, is one FCS generated: [`GENERATED_NAME`] and a
/// number that no text of the request (`texts`) spells. A binder the source
/// declares is spelt in it; should a generated number happen to be spelt
/// there too, the binder keeps its number, and the comparison fails rather
/// than passes.
fn generated(name: &str, texts: &[&str]) -> bool {
    name.strip_prefix(GENERATED_NAME)
        .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
        && !texts.iter().any(|text| spells(text, name))
}

/// The `Name` of each binder FCS generated ([`generated`]) under a `Binders`
/// list of `value`, added to `seen` in its order of first appearance.
fn generated_binders(value: &serde_json::Value, texts: &[&str], seen: &mut Vec<String>) {
    match value {
        serde_json::Value::Object(map) => {
            for (key, field) in map {
                if key == "Binders"
                    && let serde_json::Value::Array(binders) = field
                {
                    for binder in binders {
                        if let Some(serde_json::Value::String(name)) = binder.get("Name")
                            && generated(name, texts)
                            && !seen.contains(name)
                        {
                            seen.push(name.clone());
                        }
                    }
                }
                generated_binders(field, texts, seen);
            }
        }
        serde_json::Value::Array(items) => {
            for item in items {
                generated_binders(item, texts, seen);
            }
        }
        _ => {}
    }
}

/// `answer`, one JSON line answering a request whose sources hold `texts`,
/// as answered but for the names of the binders FCS generated
/// ([`generated_binders`]): each occurrence of one as a whole word, with no
/// word character before or after it, becomes
/// [`GENERATED_NAME`] and its order of first appearance, so that the two
/// numberings of one answer agree while distinct binders stay distinct.
fn canonical(answer: &str, texts: &[&str]) -> String {
    let mut seen = Vec::new();
    generated_binders(&json(answer), texts, &mut seen);
    let word = |c: char| c.is_alphanumeric() || c == '_';
    let mut out = String::with_capacity(answer.len());
    let mut rest = answer;
    while let Some(at) = rest.find(GENERATED_NAME) {
        let (before, from) = rest.split_at(at);
        out.push_str(before);
        let digits = from[GENERATED_NAME.len()..]
            .bytes()
            .take_while(u8::is_ascii_digit)
            .count();
        let name = &from[..GENERATED_NAME.len() + digits];
        let after = &from[name.len()..];
        match seen.iter().position(|s| s == name) {
            Some(k) if !out.ends_with(word) && !after.starts_with(word) => {
                out.push_str(&format!("{GENERATED_NAME}#{k}"));
            }
            _ => out.push_str(name),
        }
        rest = after;
    }
    out.push_str(rest);
    out
}

#[test]
fn only_generated_binder_names_are_renumbered() {
    let binders = |names: &[&str]| {
        serde_json::json!({ "Binders": names.iter().map(|n| serde_json::json!({ "Name": n })).collect::<Vec<_>>() })
            .to_string()
    };
    let none: &[&str] = &[];
    // Two numberings of one answer agree, and distinct generated binders stay
    // distinct.
    assert_eq!(
        canonical(
            &binders(&[
                "activePatternResult1696",
                "activePatternResult1697",
                "activePatternResult1696"
            ]),
            none
        ),
        canonical(
            &binders(&[
                "activePatternResult5",
                "activePatternResult9",
                "activePatternResult5"
            ]),
            none
        ),
    );
    assert_ne!(
        canonical(
            &binders(&[
                "activePatternResult1696",
                "activePatternResult1697",
                "activePatternResult1696"
            ]),
            none
        ),
        canonical(
            &binders(&[
                "activePatternResult5",
                "activePatternResult5",
                "activePatternResult9"
            ]),
            none
        ),
    );
    // Binders the source declares keep their names.
    let declared = ["let activePatternResult1 = 1\nlet activePatternResult2 = 2\n"];
    assert_ne!(
        canonical(&binders(&["activePatternResult1"]), &declared),
        canonical(&binders(&["activePatternResult2"]), &declared),
    );
    // A spelling followed by another digit is not the name.
    assert!(generated(
        "activePatternResult1",
        &["let activePatternResult12 = 1"]
    ));
    // Every other byte is compared as answered: a character and its JSON
    // escape differ.
    assert_ne!(
        canonical(r#"{"Name":"é"}"#, none),
        canonical(r#"{"Name":"\u00e9"}"#, none),
    );
    // A generated binder's name is renamed wherever it occurs as a word, and
    // only as a word.
    let named = |binder: &str, other: &str| {
        format!(r#"{{"Binders":[{{"Name":"{binder}"}}],"Uses":["{other}"]}}"#)
    };
    assert_eq!(
        canonical(&named("activePatternResult7", "activePatternResult7"), none),
        canonical(&named("activePatternResult9", "activePatternResult9"), none),
    );
    assert_ne!(
        canonical(
            &named("activePatternResult7", "xactivePatternResult7"),
            none
        ),
        canonical(
            &named("activePatternResult9", "xactivePatternResult9"),
            none
        ),
    );
    assert_ne!(
        canonical(
            &named("activePatternResult7", "activePatternResult7Suffix"),
            none
        ),
        canonical(
            &named("activePatternResult9", "activePatternResult9Suffix"),
            none
        ),
    );
    // Nothing but a binder's name is renamed.
    assert_ne!(
        canonical(
            r#"{"Uses":[{"LogicalName":"activePatternResult1696"}]}"#,
            none
        ),
        canonical(
            r#"{"Uses":[{"LogicalName":"activePatternResult1697"}]}"#,
            none
        ),
    );
}

/// Where `twin` and `inline`, two answers to one request, first differ, with
/// some context either side.
fn first_difference(twin: &str, inline: &str) -> String {
    let at = twin
        .char_indices()
        .zip(inline.chars())
        .find(|((_, a), b)| a != b)
        .map_or(twin.len().min(inline.len()), |((i, _), _)| i);
    let window = |s: &str| {
        let mut start = at.saturating_sub(300).min(s.len());
        while !s.is_char_boundary(start) {
            start -= 1;
        }
        let mut end = (at + 300).min(s.len());
        while !s.is_char_boundary(end) {
            end += 1;
        }
        format!("…{}… ({} bytes)", &s[start..end], s.len())
    };
    format!(
        "  at byte {at}\n  twin:   {}\n  inline: {}",
        window(twin),
        window(inline)
    )
}

/// `{ "BatchError": message }`, a resident op's refusal.
fn batch_error(message: &str) -> serde_json::Value {
    serde_json::json!({ "BatchError": message })
}

/// `answer`, one JSON line, parsed.
fn json(answer: &str) -> serde_json::Value {
    serde_json::from_str(answer).unwrap_or_else(|e| panic!("not one JSON line ({e}): {answer}"))
}

/// Whether `answer`, a resident op's answer or one line of a path op's, is a
/// refusal or a failure rather than an answer.
fn refused(answer: &str) -> bool {
    let v = json(answer);
    v.get("BatchError").is_some() || v.get("Ok") == Some(&serde_json::Value::Bool(false))
}

/// What the oracle answers a request carrying `path` after `other`, one of
/// which names the other or a directory of it, ignoring case.
fn beside(path: &Path, other: &Path) -> String {
    format!(
        "{} is carried inline beside {}, and one names the other or a directory of it, ignoring case: no one directory tree holds both",
        path.display(),
        other.display()
    )
}

/// What the oracle answers a single-file request carrying `path`, below the
/// inline root `root` rather than in it.
fn nested_refusal(path: &Path, root: &Path) -> String {
    format!(
        "{} is carried inline below the inline root {}, and a single-file request's source stands in the root itself: FCS runs dotnet --version in the source's directory",
        path.display(),
        root.display()
    )
}

/// A `file-batch` request for `kind` of `path`, carrying `text` when given.
fn file_request(kind: &str, path: &Path, text: Option<&str>, refs: &[String]) -> String {
    let mut r = serde_json::json!({
        "kind": kind,
        "path": path.display().to_string(),
        "refs": refs,
    });
    if let Some(text) = text {
        r["text"] = serde_json::json!(text);
    }
    r.to_string()
}

/// A project request over `paths` (Compile order), carrying `texts` when
/// given: `file-batch`'s `types-project` when `kind` is given, else the
/// request of `uses-project-batch` and `xmldoc-batch`.
fn project_request(kind: Option<&str>, paths: &[PathBuf], texts: Option<&[&str]>) -> String {
    let mut r = serde_json::json!({
        "paths": paths.iter().map(|p| p.display().to_string()).collect::<Vec<_>>(),
        "refs": [],
    });
    if let Some(texts) = texts {
        r["texts"] = serde_json::json!(texts);
    }
    if let Some(kind) = kind {
        r["kind"] = serde_json::json!(kind);
    }
    r.to_string()
}

/// The lines of a path op's input: each path, or each path with its text.
fn path_op_input(paths: &[PathBuf], texts: Option<&[&str]>) -> Vec<u8> {
    let mut stdin = Vec::new();
    for (i, path) in paths.iter().enumerate() {
        let line = match texts {
            None => path.display().to_string(),
            Some(texts) => serde_json::json!({
                "path": path.display().to_string(),
                "text": texts[i],
            })
            .to_string(),
        };
        stdin.extend_from_slice(line.as_bytes());
        stdin.push(b'\n');
    }
    stdin
}

/// The arguments giving a child the inline root `root`.
fn root_args(root: &Path) -> [String; 2] {
    ["--inline-root".to_owned(), root.display().to_string()]
}

/// A fresh inline root beneath `w`, named `name`: an empty directory, spelt
/// as its real path.
fn share_root(w: &Path, name: &str) -> PathBuf {
    let root = w.join(name);
    std::fs::create_dir(&root).expect("create an inline root");
    root.canonicalize().expect("canonicalise an inline root")
}

/// The directory a source of cell `i` stands in under `root` in `layout`.
fn cell_dir(root: &Path, layout: Layout, i: usize) -> PathBuf {
    match layout {
        Layout::Flat => root.to_path_buf(),
        Layout::Tree => root.join(format!("t{i:03}")),
    }
}

/// Write each of `files` at its name under `root`, which holds nothing else,
/// run `ask`, and remove them and the directories made for them.
fn with_twin_files<T>(root: &Path, files: &[(PathBuf, String)], ask: impl FnOnce() -> T) -> T {
    let left: Vec<_> = std::fs::read_dir(root)
        .expect("read the root")
        .map(|e| e.expect("an entry").path())
        .collect();
    assert!(
        left.is_empty(),
        "{} holds {left:?} before a twin is written",
        root.display()
    );
    for (path, text) in files {
        std::fs::create_dir_all(path.parent().expect("a source has a directory"))
            .expect("create a twin's directory");
        std::fs::write(path, text).expect("write a twin's source");
    }
    let answer = ask();
    for (path, _) in files {
        std::fs::remove_file(path).expect("remove a twin's source");
    }
    for (path, _) in files {
        let mut dir = path.parent();
        while let Some(d) = dir.filter(|d| *d != root) {
            let _ = std::fs::remove_dir(d);
            dir = d.parent();
        }
    }
    answer
}

/// One request of the sample: asked inline and, unless the oracle must
/// refuse it, as its twin.
struct Req {
    /// The op and projection.
    op: String,
    layout: Layout,
    /// The cell, or `None` for a line of [`LEAD`].
    cell: Option<usize>,
    /// The inline request line.
    inline: String,
    /// The twin's request line and the files it reads, or `None` when the
    /// inline request must be refused with `must_refuse`.
    twin: Option<(String, Vec<(PathBuf, String)>)>,
    must_refuse: Option<String>,
    /// The texts the request carries ([`canonical`]).
    texts: Vec<String>,
}

/// How a request's inline answer compared with its twin's.
#[derive(Debug, PartialEq, Eq)]
enum Verdict {
    /// Both answered, alike.
    Compared,
    /// Both refused, alike.
    Agreed,
    /// Refused, as the oracle must refuse it.
    MustRefused,
    /// Otherwise: the complaint.
    Differs(String),
}

/// One request's outcome: the request, its verdict, and its twin's answer.
struct Judged {
    req: Req,
    verdict: Verdict,
    twin: Option<String>,
}

/// Judge `inline` against `twin`, the two answers to `req`.
fn judge(req: Req, twin: Option<String>, inline: String) -> Judged {
    let what = format!(
        "{} of {} ({:?})",
        req.op,
        req.cell
            .map_or("the lead file".to_owned(), |c| format!("cell {c}")),
        req.layout
    );
    let verdict = match (&req.must_refuse, &twin) {
        (Some(expected), _) => {
            if json(&inline) == batch_error(expected) {
                Verdict::MustRefused
            } else {
                Verdict::Differs(format!(
                    "{what}: answered otherwise than refused with {expected}\n  {inline}"
                ))
            }
        }
        (None, None) => Verdict::Differs(format!("{what}: no twin was asked")),
        (None, Some(twin)) => {
            let texts: Vec<&str> = req.texts.iter().map(String::as_str).collect();
            let (t, i) = (canonical(twin, &texts), canonical(&inline, &texts));
            if t != i {
                Verdict::Differs(format!(
                    "{what}: the inline answer differs from the twin's\n{}",
                    first_difference(&t, &i)
                ))
            } else if refused(twin) {
                Verdict::Agreed
            } else {
                Verdict::Compared
            }
        }
    };
    Judged { req, verdict, twin }
}

/// The requests of op `op` (`file-batch`, `uses-project-batch` or
/// `xmldoc-batch`) for cell `i` in `layout` under `root`: for `file-batch`
/// each single-file projection and `types-project`, for the others their one
/// project request. A project is [`LEAD`] and the cell.
fn requests(op: &str, i: usize, cell: &Cell, layout: Layout, root: &Path) -> Vec<Req> {
    let dir = cell_dir(root, layout, i);
    let path = dir.join(&cell.name);
    let req = |op: String, inline: String, twin, must_refuse, texts: Vec<String>| Req {
        op,
        layout,
        cell: Some(i),
        inline,
        twin,
        must_refuse,
        texts,
    };
    let project_paths = vec![dir.join(LEAD.0), path.clone()];
    let project_files = vec![
        (project_paths[0].clone(), LEAD.1.to_owned()),
        (path.clone(), cell.text.clone()),
    ];
    let project_texts = [LEAD.1, cell.text.as_str()];
    let project = |kind: Option<&str>, label: String| {
        req(
            label,
            project_request(kind, &project_paths, Some(&project_texts)),
            Some((
                project_request(kind, &project_paths, None),
                project_files.clone(),
            )),
            None,
            project_texts.iter().map(|t| (*t).to_owned()).collect(),
        )
    };
    match op {
        "file-batch" => {
            let mut reqs: Vec<Req> = FILE_KINDS
                .iter()
                .map(|kind| {
                    let refs = kind_refs(kind);
                    let inline = file_request(kind, &path, Some(&cell.text), &refs);
                    let (twin, must_refuse) = match layout {
                        Layout::Flat => (
                            Some((
                                file_request(kind, &path, None, &refs),
                                vec![(path.clone(), cell.text.clone())],
                            )),
                            None,
                        ),
                        Layout::Tree => (None, Some(nested_refusal(&path, root))),
                    };
                    req(
                        format!("file-batch {kind}"),
                        inline,
                        twin,
                        must_refuse,
                        vec![cell.text.clone()],
                    )
                })
                .collect();
            reqs.push(project(
                Some("types-project"),
                "file-batch types-project".to_owned(),
            ));
            reqs
        }
        other => vec![project(None, other.to_owned())],
    }
}

/// How many shares the per-cell requests are split into, each asked through
/// children of its own under a root of its own.
const SHARES: usize = 4;

/// Every request of op `op` that `requests_of` gives each share, judged:
/// each share's inline requests asked of one child given the share's root,
/// then each twin of a fresh child given none, one child at a time.
fn run_group(
    op: &'static str,
    w: &Path,
    roots: &[PathBuf],
    requests_of: impl Fn(usize) -> Vec<Req> + Sync,
) -> Vec<Judged> {
    par_map(roots.len(), |k| {
        let reqs = requests_of(k);
        let inline: Vec<String> = with_fcs_child_in(op, w, Some(&roots[k]), |child| {
            reqs.iter().map(|r| child.request(&r.inline)).collect()
        });
        let twins: Vec<Option<String>> = reqs
            .iter()
            .map(|r| {
                r.twin.as_ref().map(|(line, files)| {
                    with_twin_files(&roots[k], files, || {
                        with_fcs_child_in(op, w, None, |child| child.request(line))
                    })
                })
            })
            .collect();
        reqs.into_iter()
            .zip(twins)
            .zip(inline)
            .map(|((r, t), i)| judge(r, t, i))
            .collect::<Vec<_>>()
    })
    .into_iter()
    .flatten()
    .collect()
}

/// Path op `op` run beneath `w` over `paths`, carrying `texts` under the
/// inline root `root` when given: its standard output, after requiring that
/// it exited 0.
fn run_path_op(
    op: &str,
    w: &Path,
    root: Option<&Path>,
    paths: &[PathBuf],
    texts: Option<&[&str]>,
) -> String {
    let mut args: Vec<String> = Vec::new();
    if let Some(root) = root {
        args.push("--inline".to_owned());
        args.extend(root_args(root));
    }
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let out = fcs_dump_in(op, &args, w, &[], path_op_input(paths, texts));
    let stdout = String::from_utf8(out.stdout).expect("fcs-dump writes UTF-8");
    assert!(
        out.status.success(),
        "{op} exited with {:?}\nstdout {stdout}\nstderr {}",
        out.status,
        String::from_utf8_lossy(&out.stderr)
    );
    stdout
}

/// Path op `op` over every cell in `layout` under `root`, each line judged
/// inline against its twin: the cells each checked alone (`together` false),
/// or with [`LEAD`] as one project (`together` true). Alone, each cell's
/// source stands in its own directory below the root in [`Layout::Tree`],
/// and each line, an independent check, is judged against a twin of its own:
/// a fresh run with only that line's source written. Together, the one
/// project's twin is one run with every source written.
fn check_path_op(
    op: &str,
    together: bool,
    layout: Layout,
    cells: &[Cell],
    w: &Path,
    root: &Path,
) -> Vec<Judged> {
    let members: Vec<Option<usize>> = together
        .then_some(None)
        .into_iter()
        .chain((0..cells.len()).map(Some))
        .collect();
    let file = |m: &Option<usize>| match m {
        None => (LEAD.0, LEAD.1),
        Some(c) => (cells[*c].name.as_str(), cells[*c].text.as_str()),
    };
    let paths: Vec<PathBuf> = members
        .iter()
        .map(|m| {
            let dir = match (layout, together) {
                (Layout::Flat, _) => root.to_path_buf(),
                (Layout::Tree, true) => root.join("t"),
                (Layout::Tree, false) => cell_dir(root, layout, m.expect("a cell")),
            };
            dir.join(file(m).0)
        })
        .collect();
    let texts: Vec<&str> = members.iter().map(|m| file(m).1).collect();
    let files: Vec<(PathBuf, String)> = paths
        .iter()
        .zip(&texts)
        .map(|(p, t)| (p.clone(), (*t).to_owned()))
        .collect();
    let inline = run_path_op(op, w, Some(root), &paths, Some(&texts));
    let twin_lines: Vec<String> = if together {
        with_twin_files(root, &files, || run_path_op(op, w, None, &paths, None))
            .lines()
            .map(str::to_owned)
            .collect()
    } else {
        paths
            .iter()
            .zip(&files)
            .map(|(path, file)| {
                let one = with_twin_files(root, std::slice::from_ref(file), || {
                    run_path_op(op, w, None, std::slice::from_ref(path), None)
                });
                let lines: Vec<&str> = one.lines().collect();
                assert_eq!(
                    lines.len(),
                    1,
                    "{op} ({layout:?}): one line for one file: {one}"
                );
                lines[0].to_owned()
            })
            .collect()
    };
    let inline_lines: Vec<&str> = inline.lines().collect();
    assert!(
        inline_lines.len() == members.len() && twin_lines.len() == members.len(),
        "{op} ({layout:?}): {} files, answered in {} twin lines and {} inline lines",
        members.len(),
        twin_lines.len(),
        inline_lines.len()
    );
    members
        .iter()
        .enumerate()
        .map(|(k, m)| {
            let req = Req {
                op: op.to_owned(),
                layout,
                cell: *m,
                inline: String::new(),
                twin: None,
                must_refuse: None,
                texts: vec![texts[k].to_owned()],
            };
            judge(req, Some(twin_lines[k].clone()), inline_lines[k].to_owned())
        })
        .collect()
}

/// The path ops and how each is asked: its cells alone, or together with
/// [`LEAD`] as one project.
const PATH_OPS: [(&str, bool); 3] = [
    ("uses-census-batch", false),
    ("attrs-batch", false),
    ("uses-census-project", true),
];

/// The resident ops whose requests [`requests`] gives.
const RESIDENT_OPS: [&str; 3] = ["file-batch", "uses-project-batch", "xmldoc-batch"];

/// Every request of every op over `cells` in both layouts, judged: the
/// resident ops' through [`run_group`], and the path ops', each op and layout
/// under a root of its own.
fn judge_all(cells: &[Cell]) -> Vec<Judged> {
    let fs = HostileFs::new();
    let w = fs.tree().to_path_buf();
    let roots: Vec<PathBuf> = (0..SHARES)
        .map(|k| share_root(&w, &format!("share_{k}")))
        .collect();
    let mut judged: Vec<Judged> = Vec::new();
    for op in RESIDENT_OPS {
        judged.extend(run_group(op, &w, &roots, |k| {
            (k..cells.len())
                .step_by(SHARES)
                .flat_map(|i| {
                    LAYOUTS
                        .iter()
                        .flat_map(|&layout| requests(op, i, &cells[i], layout, &roots[k]))
                        .collect::<Vec<_>>()
                })
                .collect()
        }));
    }
    let configs: Vec<(Layout, &str, bool, PathBuf)> = LAYOUTS
        .iter()
        .flat_map(|&layout| {
            PATH_OPS
                .iter()
                .map(move |&(op, together)| (layout, op, together))
        })
        .enumerate()
        .map(|(k, (layout, op, together))| {
            (layout, op, together, share_root(&w, &format!("path_{k}")))
        })
        .collect();
    judged.extend(
        par_map(configs.len(), |k| {
            let (layout, op, together, root) = &configs[k];
            check_path_op(op, *together, *layout, cells, &w, root)
        })
        .into_iter()
        .flatten(),
    );
    judged
}

/// Every complaint of `judged` about cell `i`.
fn complaints_of(judged: &[Judged], i: Option<usize>) -> Vec<String> {
    judged
        .iter()
        .filter(|j| j.req.cell == i)
        .filter_map(|j| match &j.verdict {
            Verdict::Differs(why) => Some(why.clone()),
            _ => None,
        })
        .collect()
}

/// That `judged`, every request over `cells`, holds the claim: each cell was
/// asked every request once in each layout; no answer differs from its
/// twin's; and none of it is vacuous.
fn assert_identity(cells: &[Cell], judged: &[Judged]) {
    let per_layout = FILE_KINDS.len() + 1 + 2 + PATH_OPS.len();
    for i in 0..cells.len() {
        let asked = judged.iter().filter(|j| j.req.cell == Some(i)).count();
        assert_eq!(
            asked,
            2 * per_layout,
            "cell {i} was asked every request once"
        );
    }
    let complaints: Vec<String> = (0..cells.len())
        .map(Some)
        .chain(std::iter::once(None))
        .flat_map(|i| complaints_of(judged, i))
        .collect();
    assert!(
        complaints.is_empty(),
        "{} answers differ:\n{}",
        complaints.len(),
        complaints.join("\n")
    );

    // Not vacuous: every op in each layout compares some answered pair, but
    // a single-file request below the root, which is refused.
    let groups: BTreeSet<(&str, Layout)> = judged
        .iter()
        .map(|j| (j.req.op.as_str(), j.req.layout))
        .collect();
    for (op, layout) in groups {
        let of = |v: &Verdict| {
            judged
                .iter()
                .filter(|j| j.req.op == op && j.req.layout == layout && j.verdict == *v)
                .count()
        };
        if op.starts_with("file-batch ")
            && op != "file-batch types-project"
            && layout == Layout::Tree
        {
            assert!(
                of(&Verdict::MustRefused) > 0,
                "{op} ({layout:?}) refused nothing"
            );
        } else {
            assert!(
                of(&Verdict::Compared) > 0,
                "{op} ({layout:?}) compared no answered pair"
            );
        }
    }
    // The extension fixture's F# members are among those compared.
    assert!(
        judged
            .iter()
            .any(|j| j.req.op == "file-batch extension-members"
                && j.verdict == Verdict::Compared
                && j.twin
                    .as_deref()
                    .is_some_and(|t| t.contains(FIXTURE_EXTENSION))),
        "no compared extension-members answer reports {FIXTURE_EXTENSION}"
    );
    // The op that reports documentation answers both includes, alike.
    for include in [SIBLING_INCLUDE, ABOVE_INCLUDE] {
        let cell = cell_of(cells, include);
        assert!(
            judged.iter().any(|j| j.req.op == "xmldoc-batch"
                && j.req.cell == Some(cell)
                && j.verdict == Verdict::Compared),
            "xmldoc-batch did not compare cell {cell}, an include"
        );
    }
}

/// The claim over the sample ([`sample`]).
#[test]
fn an_inline_request_is_answered_as_its_twin_is() {
    let cells = sample();
    let judged = judge_all(&cells);
    assert_identity(&cells, &judged);
}

/// The claim over every cell ([`cells`]), drawing the hostile source
/// alphabet: the CI sweep of which [`an_inline_request_is_answered_as_its_twin_is`]
/// is the sample. Its census manifest, `fcs_dump_inline_source`, is
/// regenerated with [`REGENERATE`]:
///
/// ```text
/// BORZOI_UPDATE_MANIFESTS=1 nix develop -c cargo test -p borzoi-sema --test all fcs_dump_inline_identity:: -- --include-ignored
/// ```
#[test]
#[ignore = "the whole matrix, some hundreds of fresh oracle children: a CI sweep (tools/ci/corpus-sweeps.sh)"]
fn every_inline_request_is_answered_as_its_twin_is() {
    let census = coverage::open(file!(), "fcs_dump_inline_source", &[]);
    let cells = cells();
    let judged = judge_all(&cells);
    for (i, cell) in cells.iter().enumerate() {
        let outcome = if complaints_of(&judged, Some(i)).is_empty() {
            "identical"
        } else {
            "differs"
        };
        census.reached(&cell.hostile, outcome);
    }
    assert_identity(&cells, &judged);
    census.finish(REGENERATE);
}

/// The sample ([`sample`]) covers every class it is said to: every resident
/// op's every request label and every path op, crossed with both layouts and
/// every text row ([`TEXT_ROWS`]); and every request the oracle must refuse,
/// a single-file request below the root, for each projection.
#[test]
fn the_sample_covers_every_class() {
    let cells = sample();
    let root = Path::new("/sample-root");
    let mut asked: BTreeSet<(String, Layout, &str)> = BTreeSet::new();
    let mut refused: BTreeSet<String> = BTreeSet::new();
    for op in RESIDENT_OPS {
        for (i, cell) in cells.iter().enumerate() {
            for layout in LAYOUTS {
                for req in requests(op, i, cell, layout, root) {
                    if req.must_refuse.is_some() {
                        refused.insert(req.op.clone());
                    }
                    asked.insert((
                        req.op,
                        layout,
                        TEXT_ROWS
                            .iter()
                            .find(|t| **t == cell.text)
                            .copied()
                            .unwrap_or(""),
                    ));
                }
            }
        }
    }
    for (op, _) in PATH_OPS {
        for cell in &cells {
            for layout in LAYOUTS {
                asked.insert((
                    op.to_owned(),
                    layout,
                    TEXT_ROWS
                        .iter()
                        .find(|t| **t == cell.text)
                        .copied()
                        .unwrap_or(""),
                ));
            }
        }
    }
    let labels: Vec<String> = FILE_KINDS
        .iter()
        .map(|k| format!("file-batch {k}"))
        .chain(
            [
                "file-batch types-project",
                "uses-project-batch",
                "xmldoc-batch",
            ]
            .map(str::to_owned),
        )
        .chain(PATH_OPS.map(|(op, _)| op.to_owned()))
        .collect();
    let mut missing = Vec::new();
    for label in &labels {
        for layout in LAYOUTS {
            for row in TEXT_ROWS {
                if !asked.contains(&(label.clone(), layout, *row)) {
                    missing.push(format!("{label} ({layout:?}) of {row:?}"));
                }
            }
        }
    }
    assert!(
        missing.is_empty(),
        "the sample asks none of:\n{}",
        missing.join("\n")
    );
    let must_refuse: BTreeSet<String> = FILE_KINDS
        .iter()
        .map(|k| format!("file-batch {k}"))
        .collect();
    assert_eq!(refused, must_refuse, "the sample's must-refuse requests");
}

/// Every class of inline request the oracle refuses, each answered with
/// exactly its refusal:
///
/// - a name outside the grammar, one row for each way out of it: outside the
///   root (a name not absolute, and one elsewhere), a component that is not
///   ASCII (a letter in each normal form, from the hostile name alphabet), a
///   component over 100 bytes, a `..` component, a `global.json` component in
///   either case, a script's name, and two names of one request one of which
///   names the other or a directory of it, ignoring case (a prefix, and a
///   case collision); a component of exactly 100 bytes is answered;
/// - a request while the root on disk holds an entry, where the twin holds
///   nothing but the request's sources: a `global.json`, an unrelated file, a
///   file or a dangling link at a carried name, and a request carrying no
///   text;
/// - a name too long for the disk to look up, whose twin could not be
///   written;
/// - a name carried again with another text;
/// - a single-file request's source below the root;
/// - a request to a child given no inline root, or a path op's under its
///   `--inline` switch;
/// - an inline root that is not a full path as spelt (relative, or with a
///   trailing separator), not a directory, or not where it really is (a
///   link);
/// - a file read from under the root: a single-file request's, one through a
///   link into the root (and one through a link retargeted into the root
///   since the last request), a project request's naming as files the sources an
///   earlier request carried, and a project graph's source; and one through
///   a dangling link, which may be under the root;
/// - a reference under the root, of a request with text and of one without,
///   and one through a link into the root;
/// - a reference outside the one kind an inline request takes: a type
///   provider, a name not ending `.dll`, a FIFO, a missing file, for each op's
///   requests and an `--inline` path op's extra references;
/// - a project request carrying texts and `inputsMayChange`;
/// - a reference FCS has read, replaced since by an assembly of the same
///   identity with its modification time put back: that request and every
///   later one of the child;
/// - a line that is not UTF-8.
#[test]
fn each_refusal_class_is_refused_with_its_answer() {
    let fs = HostileFs::new();
    let w = fs.tree().canonicalize().expect("canonicalise the tree");
    let root = share_root(&w, "refusals");
    let at = |name: &str| root.join(name);
    let text = "module Refused\nlet x = 1\n";
    let mut failures = Vec::new();
    let mut expect_failures = Vec::new();
    let mut expect = |what: &str, answer: &str, expected: serde_json::Value| {
        if json(answer) != expected {
            expect_failures.push(format!("{what}: answered {answer}\n  expected {expected}"));
        }
    };
    let under_root = |what: &str, path: &Path| {
        format!(
            "{what} {} is under the inline root {}, from under which nothing is read from disk",
            path.display(),
            root.display()
        )
    };

    // The first normal-form twins of the hostile name alphabet.
    let normal_forms = name::alphabet()
        .entries()
        .iter()
        .find(|e| e.dimension == Dimension::Normalisation)
        .expect("the name alphabet has normal-form twins")
        .value;
    let composed = normal_forms.render("Cell", ".fs");
    let decomposed = Name {
        parts: normal_forms.twin.expect("a normal-form entry has a twin"),
        twin: None,
    }
    .render("Cell", ".fs");
    let composed = composed.to_str().expect("a UTF-8 name").to_owned();
    let decomposed = decomposed.to_str().expect("a UTF-8 name").to_owned();
    assert_ne!(composed, decomposed);
    let over_long = format!("{}.fs", "x".repeat(98));
    // (what, path, the component refused)
    let components: Vec<(&str, PathBuf, String)> = vec![
        ("a composed letter", at(&composed), composed.clone()),
        ("a decomposed letter", at(&decomposed), decomposed.clone()),
        (
            "a component over 100 bytes",
            at(&over_long),
            over_long.clone(),
        ),
        ("a .. component", at("sub/../Dot.fs"), "..".to_owned()),
        (
            "a global.json directory",
            at("global.json/A.fs"),
            "global.json".to_owned(),
        ),
        (
            "a GLOBAL.JSON directory",
            at("GLOBAL.JSON/A.fs"),
            "GLOBAL.JSON".to_owned(),
        ),
    ];
    let outside: Vec<(&str, PathBuf)> = vec![
        ("a name not absolute", PathBuf::from("Relative.fs")),
        ("a name outside the root", w.join("Outside.fs")),
    ];
    let longest = at(&format!("{}.fs", "x".repeat(97)));
    let tp_ref = ensure_type_provider_fixture_built().display().to_string();
    let fifo = fs
        .place(
            "",
            &Name {
                parts: name::PLAIN,
                twin: None,
            }
            .render("Fifo", ".dll"),
            State::Fifo,
            b"",
        )
        .expect("place a FIFO")
        .path
        .display()
        .to_string();
    let extensionless = tp_ref
        .strip_suffix(".dll")
        .expect("the fixture is a .dll")
        .to_owned();
    let missing = w.join("Missing.dll").display().to_string();
    let not_dll = |r: &str| {
        format!(
            "reference {r} is not an absolute path ending .dll, the one reference a request carrying a source's text takes"
        )
    };
    // (what, reference, the refusal)
    let bad_refs: Vec<(&str, String, String)> = vec![
        (
            "a reference not ending .dll",
            extensionless.clone(),
            not_dll(&extensionless),
        ),
        (
            "a FIFO reference",
            fifo.clone(),
            format!("reference {fifo} is not a regular file"),
        ),
        (
            "a missing reference",
            missing.clone(),
            format!("reference {missing} is not a file"),
        ),
    ];
    let root_ref = at("Ref.dll");
    let plain = w.join("Plain.fs");
    std::fs::write(&plain, text).expect("write a source outside the root");

    with_fcs_child_in("file-batch", &w, Some(&root), |child| {
        let uses = |path: &Path, text: Option<&str>, refs: &[String]| {
            file_request("uses", path, text, refs)
        };
        let script = at("Script.fsx");
        expect(
            "a script",
            &child.request(&uses(&script, Some(text), &[])),
            batch_error(&format!(
                "{} is carried inline, which only a source (.fs) or a signature (.fsi) may be: FCS resolves a script's directives against its directory",
                script.display()
            )),
        );
        for (what, path) in &outside {
            expect(
                what,
                &child.request(&uses(path, Some(text), &[])),
                batch_error(&format!(
                    "{} is carried inline outside the inline root {}",
                    path.display(),
                    root.display()
                )),
            );
        }
        for (what, path, part) in &components {
            expect(
                what,
                &child.request(&uses(path, Some(text), &[])),
                batch_error(&format!(
                    "{} is carried inline, whose name has the component '{part}': a component is 1 to 100 of the ASCII letters, digits, _, . and -, and not ., .. or global.json",
                    path.display()
                )),
            );
        }
        let answered = child.request(&uses(&longest, Some(text), &[]));
        if refused(&answered) {
            failures.push(format!("a component of 100 bytes was refused: {answered}"));
        }
        let pair = |a: &str, b: &str| vec![at(a), at(b)];
        expect(
            "two names equal but for case",
            &child.request(&project_request(
                Some("types-project"),
                &pair("Same.fs", "same.fs"),
                Some(&[text, text]),
            )),
            batch_error(&beside(&at("same.fs"), &at("Same.fs"))),
        );
        expect(
            "a name naming another as its directory",
            &child.request(&project_request(
                Some("types-project"),
                &pair("A.fs", "A.fs/B.fs"),
                Some(&[text, text]),
            )),
            batch_error(&beside(&at("A.fs/B.fs"), &at("A.fs"))),
        );

        // An entry in the root, of each kind, refuses whatever is asked.
        let held = |entry: &Path| {
            format!(
                "the inline root {} holds {} on disk, where the twin holds nothing but the request's sources",
                root.display(),
                entry.display()
            )
        };
        let global_json = at("global.json");
        let unrelated = at("Unrelated.txt");
        let on_disk = at("OnDisk.fs");
        let dangling = at("Dangling.fs");
        let carrying = |path: &Path| uses(path, Some(text), &[]);
        let entries: Vec<(&str, &PathBuf, String)> = vec![
            (
                "a global.json in the root",
                &global_json,
                carrying(&at("Pinned.fs")),
            ),
            (
                "an unrelated file in the root",
                &unrelated,
                carrying(&at("Beside.fs")),
            ),
            ("a file at a carried name", &on_disk, carrying(&on_disk)),
            (
                "a dangling link at a carried name",
                &dangling,
                carrying(&dangling),
            ),
            (
                "a file in the root, asked a request carrying no text",
                &unrelated,
                uses(&plain, None, &[]),
            ),
        ];
        for (what, entry, request) in &entries {
            if **entry == dangling {
                std::os::unix::fs::symlink(w.join("Nowhere.fs"), entry)
                    .expect("make a dangling link in the root");
            } else {
                std::fs::write(entry, "{}").expect("write a file in the root");
            }
            expect(what, &child.request(request), batch_error(&held(entry)));
            std::fs::remove_file(entry).expect("remove the entry in the root");
        }
        // Each component in the grammar, the whole past what one call takes.
        let too_long = (0..50)
            .fold(root.clone(), |p, _| p.join("x".repeat(100)))
            .join("A.fs");
        expect(
            "a name too long for the disk to look up",
            &child.request(&project_request(
                Some("types-project"),
                std::slice::from_ref(&too_long),
                Some(&[text]),
            )),
            batch_error(&format!(
                "{} is carried inline, and looking it up on disk fails with errno {}, where the twin's file would be written",
                too_long.display(),
                libc::ENAMETOOLONG
            )),
        );

        let recarried = at("Recarried.fs");
        let first = child.request(&uses(&recarried, Some(text), &[]));
        assert!(!refused(&first), "the first carriage of a name: {first}");
        expect(
            "a name carried again with another text",
            &child.request(&uses(&recarried, Some("module Other\n"), &[])),
            batch_error(&format!(
                "{} was carried before with another text: a name carries one text for the life of the oracle",
                recarried.display()
            )),
        );

        let nested = at("sub/Nested.fs");
        expect(
            "a single-file request's source below the root",
            &child.request(&uses(&nested, Some(text), &[])),
            batch_error(&nested_refusal(&nested, &root)),
        );
        let from_disk = at("Plain.fs");
        expect(
            "a single-file request's file under the root",
            &child.request(&uses(&from_disk, None, &[])),
            batch_error(&under_root("file", &from_disk)),
        );
        let linked = at("Linked.fs");
        let into = w.join("Into");
        std::os::unix::fs::symlink(&root, &into).expect("make a link into the root");
        let through = into.join("Linked.fs");
        expect(
            "a single-file request's file through a link into the root",
            &child.request(&uses(&through, None, &[])),
            batch_error(&format!(
                "file {} is under the inline root {} once links are resolved, as {}, from under which nothing is read from disk",
                through.display(),
                root.display(),
                linked.display()
            )),
        );
        let through_ref = into.join("Ref.dll");
        expect(
            "a reference through a link into the root",
            &child.request(&uses(&plain, None, &[through_ref.display().to_string()])),
            batch_error(&format!(
                "reference {} is under the inline root {} once links are resolved, as {}, from under which nothing is read from disk",
                through_ref.display(),
                root.display(),
                root_ref.display()
            )),
        );
        let unresolved = w.join("Dangle.fs");
        std::os::unix::fs::symlink(w.join("Gone.fs"), &unresolved).expect("make a dangling link");
        expect(
            "a single-file request's file through a dangling link",
            &child.request(&uses(&unresolved, None, &[])),
            batch_error(&format!(
                "file {} cannot be resolved to where it really is (a dangling link, or a loop of links), so it may be under the inline root {}",
                unresolved.display(),
                root.display()
            )),
        );
        // Where a path really is is found anew for each request: a link
        // retargeted into the root since the last one is seen.
        let outside = w.join("Outside");
        std::fs::create_dir(&outside).expect("create a directory outside the root");
        std::fs::write(outside.join("Moved.fs"), text).expect("write a file outside the root");
        let hop = w.join("Hop");
        std::os::unix::fs::symlink(&outside, &hop).expect("link outside the root");
        let via = hop.join("Moved.fs");
        let before = child.request(&uses(&via, None, &[]));
        assert!(
            !refused(&before),
            "a file through a link outside the root: {before}"
        );
        std::fs::remove_file(&hop).expect("remove the link");
        std::os::unix::fs::symlink(&root, &hop).expect("link into the root");
        expect(
            "a file through a link retargeted into the root since the last request",
            &child.request(&uses(&via, None, &[])),
            batch_error(&format!(
                "file {} is under the inline root {} once links are resolved, as {}, from under which nothing is read from disk",
                via.display(),
                root.display(),
                root.join("Moved.fs").display()
            )),
        );
        let root_ref_arg = [root_ref.display().to_string()];
        expect(
            "a reference under the root, of a request with text",
            &child.request(&uses(&at("WithRef.fs"), Some(text), &root_ref_arg)),
            batch_error(&under_root("reference", &root_ref)),
        );
        expect(
            "a reference under the root, of a request without text",
            &child.request(&uses(&plain, None, &root_ref_arg)),
            batch_error(&under_root("reference", &root_ref)),
        );
        expect(
            "a type provider",
            &child.request(&uses(
                &at("Tp.fs"),
                Some(text),
                std::slice::from_ref(&tp_ref),
            )),
            batch_error(&format!(
                "reference {tp_ref} is a type provider, whose design-time assembly the oracle cannot unload"
            )),
        );
        for (what, reference, expected) in &bad_refs {
            expect(
                what,
                &child.request(&uses(
                    &at("Tp.fs"),
                    Some(text),
                    std::slice::from_ref(reference),
                )),
                batch_error(expected),
            );
        }
    });

    with_fcs_child_in("file-batch", &w, None, |child| {
        let path = at("NoRoot.fs");
        expect(
            "a text sent to a child given no inline root",
            &child.request(&file_request("uses", &path, Some(text), &[])),
            batch_error(&format!(
                "{} is carried inline, and this child was given no inline root (--inline-root)",
                path.display()
            )),
        );
    });

    for op in ["uses-project-batch", "xmldoc-batch"] {
        with_fcs_child_in(op, &w, Some(&root), |child| {
            // The sources an earlier request carried, named as files.
            let carried = at(&format!("Earlier_{}.fs", op.replace('-', "_")));
            let paths = [carried.clone()];
            let first = child.request(&project_request(None, &paths, Some(&[text])));
            assert!(!refused(&first), "{op}: the inline request: {first}");
            let again = child.request(&project_request(None, &paths, None));
            expect(
                &format!("{op}: a project's sources carried before, named as files"),
                &again,
                batch_error(&under_root("source", &carried)),
            );
            for (what, reference, expected) in &bad_refs {
                let mut request = json(&project_request(None, &paths, Some(&[text])));
                request["refs"] = serde_json::json!([reference]);
                expect(
                    &format!("{what} of a {op} request"),
                    &child.request(&request.to_string()),
                    batch_error(expected),
                );
            }
        });
    }

    with_fcs_child_in("uses-project-graph-batch", &w, Some(&root), |child| {
        let source = at("Graph.fs");
        let request = serde_json::json!({
            "op": "check",
            "projects": [{
                "id": "graph",
                "assemblyName": "Graph",
                "target": "library",
                "langVersion": "9.0",
                "sources": [source.display().to_string()],
                "defines": [],
                "references": [],
            }],
            "check": "graph",
        });
        expect(
            "a project graph's source under the root",
            &child.request(&request.to_string()),
            batch_error(&under_root("source", &source)),
        );
    });

    with_fcs_child_in("uses-project-batch", &w, Some(&root), |child| {
        let mut request = json(&project_request(None, &[at("Changing.fs")], Some(&[text])));
        request["inputsMayChange"] = serde_json::json!(true);
        expect(
            "a request carrying texts whose inputs may change",
            &child.request(&request.to_string()),
            batch_error(
                "a request carrying its sources' texts is a fixture, and takes no inputsMayChange",
            ),
        );
    });

    // A reference FCS read, replaced by another assembly of the same identity
    // given the old modification time: FCS, keying its imports by path and
    // time, would answer from the old one, where a fresh child reads the new.
    let swapped = w.join("Swapped").join("SemaFSharpAbbrevFixture.dll");
    std::fs::create_dir(swapped.parent().expect("a directory")).expect("create its directory");
    std::fs::copy(ensure_abbrev_fixture_built(), &swapped).expect("copy the fixture");
    let replacement =
        std::fs::read(ensure_case_pattern_dup_fixture_built()).expect("read the other fixture");
    let swap_refs = [swapped.display().to_string()];
    let swap_text = "module Swap\nlet w = Lib.Widget.Make ()\n";
    let swap_request = file_request(
        "check-diagnostics",
        &at("Swap.fs"),
        Some(swap_text),
        &swap_refs,
    );
    let before = with_fcs_child_in("file-batch", &w, Some(&root), |child| {
        let before = child.request(&swap_request);
        assert!(!refused(&before), "the request before the swap: {before}");
        fs.change(&swapped, Change::SameStampReplace, &replacement)
            .expect("replace the reference, keeping its modification time");
        let poisoned = batch_error(&format!(
            "reference {} holds other bytes than when this oracle last read it: a fixture reused a path, which the oracle's precondition forbids (send inputsMayChange for inputs that may change); this child answers nothing more",
            swapped.display()
        ));
        expect(
            "a reference replaced since FCS read it, keeping its modification time",
            &child.request(&swap_request),
            poisoned.clone(),
        );
        expect(
            "a request after a reference was replaced, which names none",
            &child.request(&file_request("uses", &plain, None, &[])),
            poisoned,
        );
        before
    });
    // Not vacuous: the replacement answers otherwise, so an answer from the
    // old import would be wrong.
    let after = with_fcs_child_in("file-batch", &w, Some(&root), |child| {
        child.request(&swap_request)
    });
    assert_ne!(
        json(&before),
        json(&after),
        "the replacement reference changes the answer"
    );

    // A line that is not UTF-8, which no resident child's request can be.
    let mut line = file_request("uses", &at("NotUtf8.fs"), Some("let s = \"\""), &[]).into_bytes();
    let quote = line
        .windows(2)
        .rposition(|w| w == b"\\\"")
        .expect("the text's closing quote");
    line.insert(quote, 0xFF);
    line.push(b'\n');
    let args = root_args(&root);
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let out = fcs_dump_in("file-batch", &args, &w, &[], line);
    let stdout = String::from_utf8(out.stdout).expect("fcs-dump writes UTF-8");
    expect(
        "a line that is not UTF-8",
        stdout.trim_end(),
        batch_error(&format!(
            "the line is not UTF-8: Unable to translate bytes [FF] at index {} from specified code page to Unicode.",
            quote
        )),
    );

    // A path op under its `--inline` switch: its inline root, and its extra
    // references held to the same rule.
    let input = path_op_input(&[at("PathOp.fs")], Some(&[text]));
    let mut path_op_failures = |what: &str, args: &[&str], env: &[(&str, &str)], expected: &str| {
        let out = fcs_dump_in("attrs-batch", args, &w, env, input.clone());
        let stderr = String::from_utf8_lossy(&out.stderr);
        if out.status.success() || !out.stdout.is_empty() || !stderr.contains(expected) {
            failures.push(format!(
                "{what}: exit {:?}, stdout {}\n  stderr {stderr}\n  expected a failure saying {expected}",
                out.status,
                String::from_utf8_lossy(&out.stdout)
            ));
        }
    };
    path_op_failures(
        "an --inline path op given no inline root",
        &["--inline"],
        &[],
        "an --inline path op needs an inline root (--inline-root)",
    );
    let rooted: Vec<&str> = std::iter::once("--inline")
        .chain(args.iter().copied())
        .collect();
    let tp_refusal = format!(
        "reference {tp_ref} is a type provider, whose design-time assembly the oracle cannot unload"
    );
    let extra_refs = std::iter::once(("a type provider", tp_ref.clone(), tp_refusal)).chain(
        bad_refs
            .iter()
            .map(|(what, r, e)| (*what, r.clone(), e.clone())),
    );
    for (what, reference, expected) in extra_refs {
        path_op_failures(
            &format!("{what} among an inline path op's extra references"),
            &rooted,
            &[("BORZOI_FCS_EXTRA_REFS", reference.as_str())],
            &expected,
        );
    }

    // An inline root given at spawn that is not one.
    let link = w.join("RootLink");
    let inner = root.join("Inner");
    std::fs::create_dir(&inner).expect("create a directory in the root");
    let through_link = link.join("Inner");
    std::os::unix::fs::symlink(&root, &link).expect("make a link to the root");
    let not_full = |r: &str| {
        format!(
            "the inline root {r} is not a full path, spelt as Path.GetFullPath spells it, without a trailing separator"
        )
    };
    let not_dir = |r: &Path| {
        format!(
            "the inline root {} is not a directory spelt as where it really is, through no link",
            r.display()
        )
    };
    let trailing = format!("{}/", root.display());
    let missing_root = w.join("NoSuchRoot");
    let bad_roots: Vec<(&str, String, String)> = vec![
        (
            "a relative inline root",
            "root".to_owned(),
            not_full("root"),
        ),
        (
            "an inline root with a trailing separator",
            trailing.clone(),
            not_full(&trailing),
        ),
        (
            "an inline root that does not exist",
            missing_root.display().to_string(),
            not_dir(&missing_root),
        ),
        (
            "an inline root that is a link",
            link.display().to_string(),
            not_dir(&link),
        ),
        (
            "an inline root through a link",
            through_link.display().to_string(),
            not_dir(&through_link),
        ),
    ];
    for (what, given, expected) in &bad_roots {
        let out = fcs_dump_in(
            "inline-path-answers",
            &["--inline-root", given],
            &w,
            &[],
            Vec::new(),
        );
        let stderr = String::from_utf8_lossy(&out.stderr);
        if out.status.success() || !stderr.contains(expected.as_str()) {
            failures.push(format!(
                "{what}: exit {:?}\n  stderr {stderr}\n  expected a failure saying {expected}",
                out.status
            ));
        }
    }

    std::fs::remove_dir(&inner).expect("remove the directory in the root");

    failures.extend(expect_failures);
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// No spelling of a file under the inline root is read from disk: each
/// hostile spelling of one ([`spelling::alphabet`]), the plain one included,
/// is asked for as a single-file request's file of a child given that root,
/// in the directory the spellings are relative to. The root is empty, as a
/// rooted child requires of it, so the file is the one the spellings would
/// name were it written there (the fixtures the spellings go through stand
/// outside the root, but for the two `prepare` puts in it, which are taken
/// away). Each spelling that names it (through a link to the root's
/// directory, in another case where the file system ignores case, and so
/// on) must be refused as under the root before anything is read; what the
/// others get is the census's to pin.
#[test]
fn no_spelling_of_a_file_under_the_root_is_read_from_disk() {
    let census = coverage::open(file!(), "fcs_dump_inline_disk", &[]);
    let fs = HostileFs::new();
    spelling::prepare(&fs, "root");
    let t = fs.tree().canonicalize().expect("canonicalise the tree");
    let root = t.join("root");
    std::fs::remove_dir(root.join(spelling::INNER_DIR)).expect("take the inner directory away");
    std::fs::remove_file(root.join(spelling::FAR_LINK)).expect("take the far link away");
    let ignores_case = spelling::ignores_case(&t);
    let text_of = |p: std::ffi::OsString| {
        p.into_string()
            .unwrap_or_else(|p| panic!("{p:?} is no text"))
    };
    let mut cases: Vec<(BTreeSet<Dimension>, String, bool)> = vec![(
        BTreeSet::new(),
        root.join("Disk.fs").display().to_string(),
        true,
    )];
    for entry in spelling::alphabet().entries() {
        let spelt = if entry.dimension == Dimension::Relative {
            entry.value.relative("root", "Disk.fs")
        } else {
            entry.value.absolute(&t, "root", "Disk.fs")
        };
        let names_the_file = match entry.value.means {
            Means::TheFile => true,
            Means::TheFileIfCaseIsIgnored => ignores_case,
            Means::Nothing | Means::SomethingElse | Means::Outside => false,
        };
        cases.push((
            BTreeSet::from([entry.dimension]),
            text_of(spelt),
            names_the_file,
        ));
    }
    let mut failures = Vec::new();
    with_fcs_child_in("file-batch", &t, Some(&root), |child| {
        for (hostile, spelt, names_the_file) in &cases {
            let answer = child.request(&file_request("uses", Path::new(spelt), None, &[]));
            let outcome = match json(&answer).get("BatchError").and_then(|e| e.as_str()) {
                Some(why) if why.contains("under the inline root") => "under-the-root",
                Some(_) => "refused",
                None => "answered",
            };
            if *names_the_file && outcome != "under-the-root" {
                failures.push(format!(
                    "{spelt} ({hostile:?}) names the file, and was not refused as under the root: {answer}"
                ));
            }
            census.reached(hostile, outcome);
        }
    });
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    census.finish(REGENERATE);
}

/// A path op under its `--inline` switch reads its standard input as strict
/// UTF-8: a request holding a byte that is not UTF-8 fails the op, and is
/// never checked as the text with U+FFFD in that byte's place. The same
/// request with the byte spelt as a character is answered.
#[test]
fn an_inline_path_op_refuses_a_request_that_is_not_utf8() {
    let fs = HostileFs::new();
    let w = fs.tree();
    let source = virtual_source("inline_not_utf8", "");
    let request = |byte: &[u8]| {
        let mut line = br#"{"path":""#.to_vec();
        line.extend_from_slice(source.path().display().to_string().as_bytes());
        line.extend_from_slice(br##"","text":"module NotUtf8\nlet s = \""##);
        line.extend_from_slice(byte);
        line.extend_from_slice(br##"\"\n"}"##);
        line.push(b'\n');
        line
    };
    let root = root_args(virtual_root());
    let args: Vec<&str> = std::iter::once("--inline")
        .chain(root.iter().map(String::as_str))
        .collect();
    for op in ["uses-census-batch", "uses-census-project", "attrs-batch"] {
        let answered = fcs_dump_in(op, &args, w, &[], request("\u{FFFD}".as_bytes()));
        let answered_out = String::from_utf8_lossy(&answered.stdout);
        assert!(
            answered.status.success() && answered_out.contains("\"Ok\":true"),
            "{op} did not answer the request spelt in UTF-8:\n{answered_out}\n{}",
            String::from_utf8_lossy(&answered.stderr)
        );
        let refused = fcs_dump_in(op, &args, w, &[], request(&[0xFF]));
        let refused_out = String::from_utf8_lossy(&refused.stdout);
        assert!(
            !refused.status.success() && !refused_out.contains("\"Ok\":true"),
            "{op} answered a request holding a byte that is not UTF-8:\n{refused_out}"
        );
        assert!(
            String::from_utf8_lossy(&refused.stderr).contains("Unable to translate bytes"),
            "{op} failed for another reason:\n{}",
            String::from_utf8_lossy(&refused.stderr)
        );
    }
}

/// Every question the oracle's file system shim answers, one for each member
/// of FCS's file system that reaches the disk, as `inline-path-answers` names
/// them.
const SHIM_QUESTIONS: &[&str] = &[
    "FileExists",
    "DirectoryExists",
    "GetLastWriteTime",
    "GetCreationTime",
    "EnumerateFiles",
    "EnumerateDirectories",
    "OpenFileForRead",
    "OpenFileForWrite",
    "FileDelete",
    "DirectoryCreate",
    "DirectoryDelete",
    "CopyFrom",
    "CopyTo",
    "AssemblyLoadFrom",
];

/// The questions that write, asked only of a path at or under the root.
const SHIM_WRITES: &[&str] = &[
    "OpenFileForWrite",
    "FileDelete",
    "DirectoryCreate",
    "DirectoryDelete",
    "CopyFrom",
    "CopyTo",
];

/// Whether `path` is the root `root` or under it, ignoring case.
fn at_or_under(root: &str, path: &str) -> bool {
    let (p, r) = (path.to_ascii_lowercase(), root.to_ascii_lowercase());
    p == r || p.starts_with(&format!("{r}/"))
}

/// The reference model of the shim: what it is observed to answer `question`
/// about `path` (as `inline-path-answers` spells an observation), and whether
/// asking recorded a refusal, given the inline root `root` and the sources the
/// request in progress carries (`carried`, each holding its own name), and
/// whether `path` is outside the root as spelt yet reaches it, or may, through
/// a link (`through`). A carried source is a file holding its text, with the
/// carried write time; a directory of one under the root exists; the root
/// exists as a directory; every other question at or under the root, as
/// spelt or through a link, is refused, a refused open
/// failing as a missing file and a refused write, copy or load as the shim's
/// own `IOException`; and the disk answers elsewhere, where the grid's paths
/// name nothing, so an open fails as a missing file or, where the path's
/// directory is missing too (`parent_exists` false), as a missing directory.
fn shim_model(
    root: &str,
    carried: &[String],
    path: &str,
    through: bool,
    parent_exists: bool,
    question: &str,
) -> (String, bool) {
    #[derive(PartialEq)]
    enum Class {
        Carried,
        Root,
        Ancestor,
        UnderRoot,
        Disk,
    }
    let class = if carried.iter().any(|c| c == path) {
        Class::Carried
    } else if path.eq_ignore_ascii_case(root) {
        Class::Root
    } else if !at_or_under(root, path) && through {
        Class::UnderRoot
    } else if !at_or_under(root, path) {
        Class::Disk
    } else if carried.iter().any(|c| c.starts_with(&format!("{path}/"))) {
        Class::Ancestor
    } else {
        Class::UnderRoot
    };
    let refused = match question {
        "FileExists" | "DirectoryExists" => "false",
        "GetLastWriteTime" | "GetCreationTime" => "min",
        "EnumerateFiles" | "EnumerateDirectories" => "empty",
        "OpenFileForRead" => "threw:FileNotFoundException",
        _ => "threw:IOException",
    };
    let answer = |s: &str| (s.to_owned(), false);
    let missing_file = if parent_exists {
        "threw:FileNotFoundException"
    } else {
        "threw:DirectoryNotFoundException"
    };
    match (class, question) {
        (Class::Disk, "FileExists" | "DirectoryExists") => answer("false"),
        (Class::Disk, "GetLastWriteTime" | "GetCreationTime") => answer("other"),
        (Class::Disk, "EnumerateFiles" | "EnumerateDirectories") => {
            answer("threw:DirectoryNotFoundException")
        }
        (Class::Disk, "OpenFileForRead") => answer(missing_file),
        (Class::Disk, _) => answer("threw:FileNotFoundException"),
        (Class::Root, "FileExists") => answer("false"),
        (Class::Root, "DirectoryExists") => answer("true"),
        (Class::Carried, "FileExists") => answer("true"),
        (Class::Carried, "DirectoryExists") => answer("false"),
        (Class::Carried, "OpenFileForRead") => answer(&format!("read:{path}")),
        (Class::Carried, "GetLastWriteTime") => answer("carried"),
        (Class::Ancestor, "DirectoryExists") => answer("true"),
        _ => (refused.to_owned(), true),
    }
}

/// The oracle's file system shim answers each member of FCS's file system
/// that reaches the disk as the twin's disk would, or refuses: every pair of
/// carried sources and path on the grid, and every question (the writes only
/// at or under the root), is held to the reference model ([`shim_model`])
/// through the oracle's `inline-path-answers`, which asks the shim itself and
/// reports what it returned and whether it recorded a refusal. The grid holds
/// the root, a carried source, its directories, siblings and children, a
/// spelling that differs but for case or a trailing separator, a name equal
/// to a carried source's but for case, a sibling of the root sharing its name
/// as a prefix, a path elsewhere, and paths through a link to the root and
/// through a dangling link, which may lead anywhere. No op makes FCS ask most
/// of these questions, so the shim is tested directly; every question is
/// refused somewhere on the grid.
///
/// Each line also says where the SDK of a directory at `path` is resolved
/// (`Resolution`): a path at or under the root resolves as the root does, as
/// its twin's directory would; a link to the root, a directory that exists
/// and is a link, stops the search at itself; and one elsewhere that does not
/// exist resolves as the working directory does, which holds a `global.json`
/// so that the two differ.
#[test]
fn the_shim_answers_as_the_twin_disk_would() {
    let fs = HostileFs::new();
    let t = fs.tree().canonicalize().expect("canonicalise the tree");
    let root_path = t.join("root");
    std::fs::create_dir(&root_path).expect("create the grid's root");
    let cwd = t.join("cwd");
    std::fs::create_dir(&cwd).expect("create the grid's working directory");
    std::fs::write(cwd.join("global.json"), "{}").expect("write a global.json");
    let alias_path = t.join("alias");
    std::os::unix::fs::symlink(&root_path, &alias_path).expect("link to the root");
    let dangling_path = t.join("dangling");
    std::os::unix::fs::symlink(t.join("nowhere"), &dangling_path).expect("make a dangling link");
    let alias = alias_path.display().to_string();
    let dangling = dangling_path.display().to_string();
    let through = |path: &str| at_or_under(&alias, path) || at_or_under(&dangling, path);
    let root = root_path.display().to_string();
    let r = |rest: &str| format!("{root}{rest}");
    let (parent, last) = root.rsplit_once('/').expect("the root has a parent");
    let carried_sets: Vec<Vec<String>> = vec![
        vec![r("/a/X.fs")],
        vec![r("/a/X.fs"), r("/b/Y.fs")],
        vec![r("/X.fs")],
        vec![r("/a/b/X.fs")],
        vec![],
    ];
    let paths: Vec<String> = vec![
        r(""),
        r("/a"),
        r("/A"),
        r("/a/"),
        r("/b"),
        r("/c"),
        r("/a/b"),
        r("/a/b/c"),
        r("/a/X.fs"),
        r("/a/x.fs"),
        r("/X.fs"),
        r("/a/X.fs/c"),
        format!("{parent}/{}/a", last.to_ascii_uppercase()),
        format!("{root}x"),
        format!("{root}x/a"),
        t.join("elsewhere/a").display().to_string(),
        alias.clone(),
        format!("{alias}/a"),
        format!("{alias}/a/X.fs"),
        format!("{alias}/X.fs"),
        dangling.clone(),
        format!("{dangling}/a"),
    ];
    let mut cases = Vec::new();
    let mut stdin = Vec::new();
    for carried in &carried_sets {
        for path in &paths {
            let questions: Vec<&str> = SHIM_QUESTIONS
                .iter()
                .copied()
                .filter(|q| at_or_under(&root, path) || through(path) || !SHIM_WRITES.contains(q))
                .collect();
            let line =
                serde_json::json!({ "carried": carried, "path": path, "questions": questions });
            stdin.extend_from_slice(line.to_string().as_bytes());
            stdin.push(b'\n');
            let parent_exists = Path::new(path).parent().is_some_and(Path::exists);
            let modelled: Vec<(&str, (String, bool))> = questions
                .iter()
                .map(|q| {
                    (
                        *q,
                        shim_model(&root, carried, path, through(path), parent_exists, q),
                    )
                })
                .collect();
            let observed: serde_json::Map<String, serde_json::Value> = modelled
                .iter()
                .map(|(q, (o, _))| ((*q).to_owned(), serde_json::json!(o)))
                .collect();
            let refused: Vec<&str> = modelled
                .iter()
                .filter(|(_, (_, r))| *r)
                .map(|(q, _)| *q)
                .collect();
            cases.push((
                carried,
                path,
                serde_json::json!({ "Observed": observed, "Refused": refused }),
            ));
        }
    }
    let args = root_args(&root_path);
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let out = fcs_dump_in("inline-path-answers", &args, &cwd, &[], stdin);
    let stdout = String::from_utf8(out.stdout).expect("fcs-dump writes UTF-8");
    assert!(
        out.status.success(),
        "inline-path-answers exited with {:?}\n{}",
        out.status,
        String::from_utf8_lossy(&out.stderr)
    );
    let lines: Vec<serde_json::Value> = stdout.lines().map(json).collect();
    assert_eq!(
        lines.len(),
        cases.len(),
        "one answer line per case:\n{stdout}"
    );
    let root_resolution = cases
        .iter()
        .zip(&lines)
        .find(|((_, path, _), _)| **path == root)
        .map(|(_, line)| line["Resolution"].clone())
        .expect("the root is on the grid");
    let cwd_resolution = serde_json::json!(cwd.display().to_string());
    assert_ne!(
        root_resolution, cwd_resolution,
        "the root resolves apart from the working directory"
    );
    let failures: Vec<String> = cases
        .iter()
        .zip(&lines)
        .filter_map(|((carried, path, expected), line)| {
            let mut expected = expected.clone();
            expected["Resolution"] = if at_or_under(&root, path) {
                root_resolution.clone()
            } else if **path == alias {
                serde_json::json!(alias)
            } else {
                cwd_resolution.clone()
            };
            (*line != expected).then(|| {
                format!("{path} with {carried:?} carried: answered {line}\n  expected {expected}")
            })
        })
        .collect();
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    for q in SHIM_QUESTIONS {
        assert!(
            cases.iter().any(|(_, _, e)| e["Refused"]
                .as_array()
                .is_some_and(|r| r.iter().any(|x| x == q))),
            "the grid refuses {q} nowhere"
        );
    }
    let left: Vec<_> = std::fs::read_dir(&root_path)
        .expect("read the grid's root")
        .map(|e| e.expect("an entry").path())
        .collect();
    assert!(left.is_empty(), "the shim wrote {left:?} under the root");
}
