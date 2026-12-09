//! A request carrying its sources' texts is answered exactly as the same
//! request is with each source written, under the same file name, into a
//! fresh directory holding nothing else, whose SDK resolution is that of the
//! oracle's working directory: its **twin**.
//!
//! Every FCS oracle request of this crate's tests carries its sources inline
//! ([`VirtualSource`]): each source's text, under a name in a directory that
//! does not exist. That stands in for a file only if the two are answered
//! alike, so for every op and projection the tests send inline this asks the
//! current oracle (`fcs-dump`; the legacy oracle takes no texts) each request
//! of a sample twice, inline and as its twin, and requires the two answers to
//! be byte-identical once the inline answer spells its directory as the
//! twin's, a refusal included, but for one thing no request decides: the
//! number in the name FCS gives each `activePatternResult` binder it
//! generates is drawn from a counter global to the oracle's process, so those
//! binders are renamed by order of appearance ([`canonical`]).
//!
//! The twins are made by construction: the test runs its own oracle children
//! with a working directory of its own, `W`, and writes each twin into a
//! fresh directory beneath `W`, so the twin's SDK resolution is the working
//! directory's whatever the machine's. Each worker holds one oracle child at a
//! time, as the process-wide child budget requires: the `file-batch` requests
//! are one pass and the `uses-project-batch` requests another.
//!
//! A text holding `<include` is the one exception, decided by the text alone:
//! the oracle refuses it inline, since FCS resolves an XML doc include
//! against the source's directory, and its twin is not compared.
//!
//! The cells are generated programs, hand cells for the projections and
//! spellings the generators do not reach (attributes, overloads, a parse
//! error, a check error, a file with no module header, `#I`, `#r` and
//! `#load` lines, `__SOURCE_DIRECTORY__`, a `#line`, a byte order mark, an
//! XML doc include), and each of those mutated by the hostile source alphabet
//! ([`source::alphabet`]): line ends of each spelling, a byte order mark,
//! Unicode line separators, a NUL, directives and their lookalikes, long
//! runs. A mutation whose result is not UTF-8 is no text a request can carry,
//! and is skipped; its dimension is reached by its other entries.
//!
//! What the oracle refuses of an inline request, each class with the exact
//! answer it gives, is [`each_refusal_class_is_refused_with_its_answer`]; the
//! one question about a path under an inline source's directory that the
//! oracle answers is [`the_shim_answers_one_question_under_a_virtual_root`].

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use borzoi_oracle_harness::BatchChild;
use borzoi_oracle_harness::hostile::coverage;
use borzoi_oracle_harness::hostile::fs::{HostileFs, State};
use borzoi_oracle_harness::hostile::name::{self, Name};
use borzoi_oracle_harness::hostile::{Dimension, source};
use borzoi_oracle_harness::par_map::par_map;

use crate::common::{
    VirtualSource, ensure_assembly_fixture_built, ensure_ext_universe_fixture_built,
    ensure_type_provider_fixture_built, fcs_dump_in, virtual_source, virtual_tree,
    with_fcs_child_in,
};

/// The regeneration command for this harness's hostile census.
const REGENERATE: &str = "BORZOI_UPDATE_MANIFESTS=1 nix develop -c cargo test -p borzoi-sema \
     --test all fcs_dump_inline_identity::";

/// The single-file projections the tests ask for, each with whether it reads
/// the fixture references ([`fixture_refs`]): the assembly projections
/// describe a reference, and answer nothing without one.
const FILE_KINDS: &[(&str, bool)] = &[
    ("uses", false),
    ("attrs", false),
    ("types", false),
    ("binder-types", false),
    ("parse-errors", false),
    ("check-diagnostics", false),
    ("overloads", false),
    ("assembly-entities", true),
    ("extension-members", true),
];

/// The file every project request checks before the cell, so a project op
/// reads an earlier file as well as the one under test.
const LEAD: (&str, &str) = ("Lead.fs", "module Lead\nlet lead = 1\n");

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
    "module Here\nlet here = __SOURCE_DIRECTORY__\n",
    "module Moved\n# 1 \"Elsewhere.fs\"\nlet moved = 1\n",
    "\u{FEFF}module Bom\nlet bom = 1\n",
    "module Included\n/// <include file=\"Doc.xml\" path=\"doc/member\"/>\nlet included = 1\n",
];

/// The references of the projections that read them: the assembly fixture,
/// and the extension fixture, whose extension members `extension-members`
/// reports.
fn fixture_refs() -> Vec<String> {
    [
        ensure_assembly_fixture_built(),
        ensure_ext_universe_fixture_built(),
    ]
    .iter()
    .map(|p| p.display().to_string())
    .collect()
}

/// One cell: its file name, its text, and the hostile dimensions it draws.
struct Cell {
    name: String,
    text: String,
    hostile: BTreeSet<Dimension>,
}

impl Cell {
    /// Whether the oracle refuses the cell's text inline, as it does any text
    /// holding `<include` (compared ignoring case, as the oracle compares).
    fn includes(&self) -> bool {
        self.text.to_lowercase().contains("<include")
    }
}

/// The sample (the module docs).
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

/// `value` with the `Name` of each binder FCS generated ([`generated`]) under
/// a `Binders` list renamed by its order of first appearance in the answer
/// (`seen`), so that the two numberings of one answer agree while distinct
/// binders stay distinct.
fn rename_generated(value: &mut serde_json::Value, texts: &[&str], seen: &mut Vec<String>) {
    match value {
        serde_json::Value::Object(map) => {
            for (key, field) in map.iter_mut() {
                if key == "Binders"
                    && let serde_json::Value::Array(binders) = field
                {
                    for binder in binders.iter_mut() {
                        if let Some(serde_json::Value::String(name)) = binder.get_mut("Name")
                            && generated(name, texts)
                        {
                            let k = seen.iter().position(|s| s == name).unwrap_or_else(|| {
                                seen.push(name.clone());
                                seen.len() - 1
                            });
                            *name = format!("{GENERATED_NAME}#{k}");
                        }
                    }
                }
                rename_generated(field, texts, seen);
            }
        }
        serde_json::Value::Array(items) => {
            for item in items {
                rename_generated(item, texts, seen);
            }
        }
        _ => {}
    }
}

/// `answer`, one JSON line answering a request whose sources hold `texts`,
/// with each binder FCS generated renamed ([`rename_generated`]).
fn canonical(answer: &str, texts: &[&str]) -> String {
    let mut value = json(answer);
    rename_generated(&mut value, texts, &mut Vec::new());
    value.to_string()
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

/// The two directories of one request: the virtual one its inline spelling
/// names its sources in, and its twin's.
struct Pair {
    inline: PathBuf,
    twin: PathBuf,
}

impl Pair {
    /// A pair for `files`: a fresh virtual tree, and a fresh directory
    /// `twin` holding the files and nothing else.
    fn new(label: &str, twin: PathBuf, files: &[(&str, &str)]) -> (Pair, Vec<VirtualSource>) {
        let (inline, sources) = virtual_tree(label, files);
        assert!(
            !inline.exists(),
            "{} exists, so an inline answer could have been read from disk",
            inline.display()
        );
        std::fs::create_dir(&twin).expect("create a fresh twin directory");
        for (name, text) in files {
            std::fs::write(twin.join(name), text).expect("write a twin source");
        }
        (Pair { inline, twin }, sources)
    }

    /// `answer`, an inline answer, with its directory spelt as the twin's.
    fn as_twin(&self, answer: &str) -> String {
        answer.replace(
            &self.inline.display().to_string(),
            &self.twin.display().to_string(),
        )
    }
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

/// Whether `answer` is a resident op's refusal.
fn refused(answer: &str) -> bool {
    json(answer).get("BatchError").is_some()
}

/// What the oracle answers a request carrying `path` with a text holding
/// `<include`.
fn include_refusal(path: &Path) -> String {
    format!(
        "{} is carried inline holding <include, an XML doc include FCS resolves against the source's directory",
        path.display()
    )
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
/// given: `file-batch`'s `types-project` when `kind` is given, else
/// `uses-project-batch`'s.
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

/// One request's outcome for one cell: the op, and whether its twin was
/// answered rather than refused.
struct Asked {
    op: String,
    twin_answered: bool,
}

/// One cell's outcome: its complaints, and each request's [`Asked`].
#[derive(Default)]
struct Outcome {
    complaints: Vec<String>,
    asked: Vec<Asked>,
}

/// Compare `twin` and `inline`, the answers to one request `op` of `cell`
/// whose sources hold `texts`, into `outcome`: equal once `inline` spells its
/// directory as the twin's ([`Pair::as_twin`]) and each answer's generated
/// binders are renamed ([`canonical`]); or, for a text holding `<include`
/// carried as `refused_as`, `inline` its exact refusal.
#[allow(clippy::too_many_arguments)]
fn compare(
    outcome: &mut Outcome,
    op: String,
    cell: &Cell,
    pair: &Pair,
    texts: &[&str],
    twin: String,
    inline: String,
    refused_as: Option<PathBuf>,
) {
    let what = format!("{op} of {}", cell.name);
    outcome.asked.push(Asked {
        op,
        twin_answered: !refused(&twin),
    });
    match refused_as {
        Some(path) => {
            let expected = batch_error(&include_refusal(&path));
            if json(&inline) != expected {
                outcome.complaints.push(format!(
                    "{what}: an inline text holding <include was answered otherwise than refused for it\n  {inline}"
                ));
            }
        }
        None => {
            let twin = canonical(&twin, texts);
            let inline = canonical(&pair.as_twin(&inline), texts);
            if inline != twin {
                outcome.complaints.push(format!(
                    "{what}: the inline answer differs from the twin's\n{}",
                    first_difference(&twin, &inline)
                ));
            }
        }
    }
}

/// A project of [`LEAD`] and `cell`, inline and as its twin beneath `w`: the
/// pair, the inline paths, the twin's paths and the texts.
fn project_pair<'c>(
    label: &str,
    twin: PathBuf,
    cell: &'c Cell,
) -> (Pair, Vec<PathBuf>, Vec<PathBuf>, [&'c str; 2]) {
    let files = [LEAD, (cell.name.as_str(), cell.text.as_str())];
    let (pair, sources) = Pair::new(label, twin, &files);
    let inline_paths: Vec<PathBuf> = sources.iter().map(|s| s.path().to_path_buf()).collect();
    let twin_paths: Vec<PathBuf> = files.iter().map(|(name, _)| pair.twin.join(name)).collect();
    (pair, inline_paths, twin_paths, [LEAD.1, cell.text.as_str()])
}

/// Every `file-batch` request of `cell`, inline and as its twin beneath `w`,
/// asked of `child`: each single-file projection, and `types-project`.
fn check_cell_file(
    i: usize,
    cell: &Cell,
    w: &Path,
    refs: &[String],
    child: &mut BatchChild,
) -> Outcome {
    let mut outcome = Outcome::default();
    let (file, file_sources) = Pair::new(
        &format!("inline_identity_file_{i}"),
        w.join(format!("file_{i}")),
        &[(cell.name.as_str(), cell.text.as_str())],
    );
    let inline_path = file_sources[0].path().to_path_buf();
    let twin_path = file.twin.join(&cell.name);
    let refused_as = cell.includes().then(|| inline_path.clone());
    for (kind, reads_refs) in FILE_KINDS {
        let refs = if *reads_refs { refs } else { &[] };
        let twin = child.request(&file_request(kind, &twin_path, None, refs));
        let inline = child.request(&file_request(kind, &inline_path, Some(&cell.text), refs));
        compare(
            &mut outcome,
            format!("file-batch {kind}"),
            cell,
            &file,
            &[cell.text.as_str()],
            twin,
            inline,
            refused_as.clone(),
        );
    }
    let (project, inline_paths, twin_paths, texts) = project_pair(
        &format!("inline_identity_project_{i}"),
        w.join(format!("project_{i}")),
        cell,
    );
    let twin = child.request(&project_request(Some("types-project"), &twin_paths, None));
    let inline = child.request(&project_request(
        Some("types-project"),
        &inline_paths,
        Some(&texts),
    ));
    let refused_as = cell.includes().then(|| inline_paths[1].clone());
    compare(
        &mut outcome,
        "file-batch types-project".to_owned(),
        cell,
        &project,
        &texts,
        twin,
        inline,
        refused_as,
    );
    outcome
}

/// The `uses-project-batch` request of `cell`, inline and as its twin beneath
/// `w`, asked of `child`.
fn check_cell_project(i: usize, cell: &Cell, w: &Path, child: &mut BatchChild) -> Outcome {
    let mut outcome = Outcome::default();
    let (project, inline_paths, twin_paths, texts) = project_pair(
        &format!("inline_identity_uses_project_{i}"),
        w.join(format!("uses_project_{i}")),
        cell,
    );
    let twin = child.request(&project_request(None, &twin_paths, None));
    let inline = child.request(&project_request(None, &inline_paths, Some(&texts)));
    let refused_as = cell.includes().then(|| inline_paths[1].clone());
    compare(
        &mut outcome,
        "uses-project-batch".to_owned(),
        cell,
        &project,
        &texts,
        twin,
        inline,
        refused_as,
    );
    outcome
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

/// Path op `op` run beneath `w` over `paths`, carrying `texts` when given: its
/// standard output, after requiring that it exited 0.
fn run_path_op(op: &str, w: &Path, paths: &[PathBuf], texts: Option<&[&str]>) -> String {
    let args: &[&str] = if texts.is_some() { &["--inline"] } else { &[] };
    let out = fcs_dump_in(op, args, w, &[], path_op_input(paths, texts));
    let stdout = String::from_utf8(out.stdout).expect("fcs-dump writes UTF-8");
    assert!(
        out.status.success(),
        "{op} exited with {:?}\nstdout {stdout}\nstderr {}",
        out.status,
        String::from_utf8_lossy(&out.stderr)
    );
    stdout
}

/// The complaints about path op `op` over `members` (indices into `cells`,
/// `None` for [`LEAD`]), each line inline against its twin: the cells each in
/// a fresh directory of its own (`together` false), or all in one (`together`
/// true, a project op).
fn check_path_op(
    op: &str,
    together: bool,
    members: &[Option<usize>],
    cells: &[Cell],
    w: &Path,
) -> Vec<String> {
    let file = |m: &Option<usize>| match m {
        None => LEAD,
        Some(c) => (cells[*c].name.as_str(), cells[*c].text.as_str()),
    };
    let label = |k: usize| format!("inline_identity_{op}_{k}");
    let pairs: Vec<(Pair, Vec<VirtualSource>)> = if together {
        let files: Vec<(&str, &str)> = members.iter().map(file).collect();
        vec![Pair::new(&label(0), w.join(format!("{op}_0")), &files)]
    } else {
        members
            .iter()
            .enumerate()
            .map(|(k, m)| Pair::new(&label(k), w.join(format!("{op}_{k}")), &[file(m)]))
            .collect()
    };
    // Line `k`'s pair and source.
    let at = |k: usize| -> (&Pair, &VirtualSource) {
        if together {
            (&pairs[0].0, &pairs[0].1[k])
        } else {
            (&pairs[k].0, &pairs[k].1[0])
        }
    };
    let twin_paths: Vec<PathBuf> = (0..members.len())
        .map(|k| {
            let (pair, source) = at(k);
            pair.twin
                .join(source.path().file_name().expect("a source has a name"))
        })
        .collect();
    let inline_paths: Vec<PathBuf> = (0..members.len())
        .map(|k| at(k).1.path().to_path_buf())
        .collect();
    let texts: Vec<&str> = members.iter().map(|m| file(m).1).collect();
    let twin = run_path_op(op, w, &twin_paths, None);
    let inline = run_path_op(op, w, &inline_paths, Some(&texts));
    let twin_lines: Vec<&str> = twin.lines().collect();
    let inline_lines: Vec<&str> = inline.lines().collect();
    let mut complaints = Vec::new();
    if twin_lines.len() != members.len() || inline_lines.len() != members.len() {
        complaints.push(format!(
            "{op}: {} files, answered in {} twin lines and {} inline lines",
            members.len(),
            twin_lines.len(),
            inline_lines.len()
        ));
        return complaints;
    }
    for (k, member) in members.iter().enumerate() {
        let (pair, source) = at(k);
        let what = format!("{op}, line {k}");
        if member.is_some_and(|c| cells[c].includes()) {
            let line = json(inline_lines[k]);
            if line["Ok"] != false || line["Error"] != include_refusal(source.path()).as_str() {
                complaints.push(format!(
                    "{what}: an inline text holding <include was answered otherwise than refused for it\n  {}",
                    inline_lines[k]
                ));
            }
            continue;
        }
        let texts = [file(member).1];
        let twin = canonical(twin_lines[k], &texts);
        let inline = canonical(&pair.as_twin(inline_lines[k]), &texts);
        if inline != twin {
            complaints.push(format!(
                "{what}: the inline answer differs from the twin's\n{}",
                first_difference(&twin, &inline)
            ));
        }
    }
    complaints
}

/// How many shares the per-cell requests are split into, each asked through
/// children of its own.
const SHARES: usize = 4;

#[test]
fn an_inline_request_is_answered_as_its_twin_is() {
    let census = coverage::open(file!(), "fcs_dump_inline_source", &[]);
    let cells = cells();
    let refs = fixture_refs();
    let fs = HostileFs::new();
    let w = fs.tree().to_path_buf();

    // Two passes, so that a worker holds one oracle child at a time.
    let file_pass: Vec<Vec<(usize, Outcome)>> = par_map(SHARES, |share| {
        with_fcs_child_in("file-batch", &w, |child| {
            (share..cells.len())
                .step_by(SHARES)
                .map(|i| (i, check_cell_file(i, &cells[i], &w, &refs, child)))
                .collect()
        })
    });
    let project_pass: Vec<Vec<(usize, Outcome)>> = par_map(SHARES, |share| {
        with_fcs_child_in("uses-project-batch", &w, |child| {
            (share..cells.len())
                .step_by(SHARES)
                .map(|i| (i, check_cell_project(i, &cells[i], &w, child)))
                .collect()
        })
    });
    let mut outcomes: Vec<Outcome> = (0..cells.len()).map(|_| Outcome::default()).collect();
    for (i, outcome) in file_pass.into_iter().chain(project_pass).flatten() {
        outcomes[i].complaints.extend(outcome.complaints);
        outcomes[i].asked.extend(outcome.asked);
    }
    for (i, outcome) in outcomes.iter().enumerate() {
        assert_eq!(
            outcome.asked.len(),
            FILE_KINDS.len() + 2,
            "cell {i} was asked every request once"
        );
    }

    // The ops that check each file alone take every cell, each in a fresh
    // directory; the project op takes the lead file and every cell the oracle
    // does not refuse inline, in one, since one source it refuses refuses
    // the whole project.
    let every_cell: Vec<Option<usize>> = (0..cells.len()).map(Some).collect();
    let project: Vec<Option<usize>> = std::iter::once(None)
        .chain((0..cells.len()).filter(|&c| !cells[c].includes()).map(Some))
        .collect();
    let mut complaints: Vec<String> = Vec::new();
    complaints.extend(check_path_op(
        "uses-census-batch",
        false,
        &every_cell,
        &cells,
        &w,
    ));
    complaints.extend(check_path_op("attrs-batch", false, &every_cell, &cells, &w));
    complaints.extend(check_path_op(
        "uses-census-project",
        true,
        &project,
        &cells,
        &w,
    ));

    for (cell, outcome) in cells.iter().zip(&outcomes) {
        census.reached(
            &cell.hostile,
            if outcome.complaints.is_empty() {
                "identical"
            } else {
                "differs"
            },
        );
        complaints.extend(outcome.complaints.iter().cloned());
    }
    assert!(
        complaints.is_empty(),
        "{} answers differ:\n{}",
        complaints.len(),
        complaints.join("\n")
    );

    // Not vacuous: every per-cell op answers some cell's twin, rather than
    // refusing all of them alike.
    let ops: BTreeSet<&str> = outcomes
        .iter()
        .flat_map(|o| o.asked.iter().map(|a| a.op.as_str()))
        .collect();
    for op in ops {
        let answered = outcomes
            .iter()
            .flat_map(|o| &o.asked)
            .filter(|a| a.op == op && a.twin_answered)
            .count();
        assert!(answered > 0, "{op} refused every cell's twin");
    }
    census.finish(REGENERATE);
}

/// Every class of inline request the oracle refuses, each answered with
/// exactly its refusal:
///
/// - a name outside the grammar, one row for each way out of it: not
///   absolute, a component that is not ASCII (a letter in each normal form,
///   from the hostile name alphabet), a component over 100 bytes, a `..`
///   component, a name a script's, and two names of one request one of which
///   names the other or a directory of it, ignoring case (a prefix, and a
///   case collision); a component of exactly 100 bytes is answered;
/// - a source named in a directory that exists;
/// - a reference outside the one kind an inline request takes: a type
///   provider, a name not ending `.dll`, a FIFO, a missing file, for a
///   request's references and an `--inline` path op's extra references;
/// - a name carried again with another text, or named later as a file;
/// - a text holding `<include`;
/// - a project request carrying texts and `inputsMayChange`;
/// - a line that is not UTF-8.
///
/// A file beside an earlier request's inline source is read: the directories
/// the shim closes are the request's own.
#[test]
fn each_refusal_class_is_refused_with_its_answer() {
    let fs = HostileFs::new();
    let w = fs.tree().to_path_buf();
    let text = "module Refused\nlet x = 1\n";
    let mut failures = Vec::new();
    let mut expect_failures = Vec::new();
    let mut expect = |what: &str, answer: &str, expected: serde_json::Value| {
        if json(answer) != expected {
            expect_failures.push(format!("{what}: answered {answer}\n  expected {expected}"));
        }
    };

    let script = virtual_source("refused_script", text);
    let script_path = script.path().with_extension("fsx");
    let existing = w.join("exists");
    std::fs::create_dir(&existing).expect("create a directory that exists");
    let existing_path = existing.join("Exists.fs");
    let tp = virtual_source("refused_type_provider", text);
    let tp_ref = ensure_type_provider_fixture_built().display().to_string();
    let recarried = virtual_source("refused_recarried", text);
    let (case_root, case_sources) =
        virtual_tree("refused_case", &[("Same.fs", text), ("same.fs", text)]);
    let include = virtual_source(
        "refused_include",
        "module Included\n/// <include file=\"Doc.xml\" path=\"doc/member\"/>\nlet included = 1\n",
    );
    let changing = virtual_source("refused_changing", text);
    let (prefix_root, prefix_sources) =
        virtual_tree("refused_prefix", &[("A.fs", text), ("A.fs/B.fs", text)]);
    let (grammar_root, _) = virtual_tree("refused_grammar", &[]);
    let at = |name: &str| format!("{}/{name}", grammar_root.display());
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
    // (what, path, the component refused, or none for a name not absolute)
    let outside: Vec<(&str, String, Option<String>)> = vec![
        ("a name not absolute", "Relative.fs".to_owned(), None),
        ("a composed letter", at(&composed), Some(composed.clone())),
        (
            "a decomposed letter",
            at(&decomposed),
            Some(decomposed.clone()),
        ),
        (
            "a component over 100 bytes",
            at(&over_long),
            Some(over_long.clone()),
        ),
        ("a .. component", at("sub/../Dot.fs"), Some("..".to_owned())),
    ];
    let longest_path = PathBuf::from(at(&format!("{}.fs", "x".repeat(97))));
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
    let future = w.join("future");

    with_fcs_child_in("file-batch", &w, |child| {
        expect(
            "a script",
            &child.request(&file_request("uses", &script_path, Some(text), &[])),
            batch_error(&format!(
                "{} is carried inline, which only a source (.fs) or a signature (.fsi) may be: FCS resolves a script's directives against its directory",
                script_path.display()
            )),
        );
        expect(
            "a directory that exists",
            &child.request(&file_request("uses", &existing_path, Some(text), &[])),
            batch_error(&format!(
                "{} is carried inline in {}, which exists: an inline source is named in a directory that does not, so that no file answers for it",
                existing_path.display(),
                existing.display()
            )),
        );
        expect(
            "a type provider",
            &child.request(&file_request(
                "uses",
                tp.path(),
                Some(text),
                std::slice::from_ref(&tp_ref),
            )),
            batch_error(&format!(
                "reference {tp_ref} is a type provider, whose design-time assembly the oracle cannot unload"
            )),
        );
        let first = child.request(&file_request("uses", recarried.path(), Some(text), &[]));
        assert!(!refused(&first), "the first carriage of a name: {first}");
        expect(
            "a name carried again with another text",
            &child.request(&file_request(
                "uses",
                recarried.path(),
                Some("module Other\n"),
                &[],
            )),
            batch_error(&format!(
                "{} was carried before with another text: a name carries one text for the life of the oracle",
                recarried.path().display()
            )),
        );
        let case_paths: Vec<PathBuf> = case_sources
            .iter()
            .map(|s| s.path().to_path_buf())
            .collect();
        expect(
            "two names equal but for case",
            &child.request(&project_request(
                Some("types-project"),
                &case_paths,
                Some(&[text, text]),
            )),
            batch_error(&beside(
                &case_root.join("same.fs"),
                &case_root.join("Same.fs"),
            )),
        );
        let prefix_paths: Vec<PathBuf> = prefix_sources
            .iter()
            .map(|s| s.path().to_path_buf())
            .collect();
        expect(
            "a name naming another as its directory",
            &child.request(&project_request(
                Some("types-project"),
                &prefix_paths,
                Some(&[text, text]),
            )),
            batch_error(&beside(
                &prefix_root.join("A.fs/B.fs"),
                &prefix_root.join("A.fs"),
            )),
        );
        for (what, path, part) in &outside {
            expect(
                what,
                &child.request(&file_request("uses", Path::new(path), Some(text), &[])),
                batch_error(&match part {
                    Some(part) => format!(
                        "{path} is carried inline, whose name has the component '{part}': a component is 1 to 100 of the ASCII letters, digits, _, . and -, and not . or .."
                    ),
                    None => format!("{path} is carried inline, whose name is not absolute"),
                }),
            );
        }
        let longest = child.request(&file_request("uses", &longest_path, Some(text), &[]));
        if refused(&longest) {
            failures.push(format!("a component of 100 bytes was refused: {longest}"));
        }
        for (what, reference, expected) in &bad_refs {
            expect(
                what,
                &child.request(&file_request(
                    "uses",
                    tp.path(),
                    Some(text),
                    std::slice::from_ref(reference),
                )),
                batch_error(expected),
            );
        }
        expect(
            "a text holding <include",
            &child.request(&file_request(
                "uses",
                include.path(),
                Some(include.text()),
                &[],
            )),
            batch_error(&include_refusal(include.path())),
        );
        expect(
            "a name carried inline before, named as a file",
            &child.request(&file_request("uses", recarried.path(), None, &[])),
            batch_error(&format!(
                "{} was carried inline before, and FCS may hold that text under its name",
                recarried.path().display()
            )),
        );
        // A file beside an earlier request's inline source.
        let earlier = child.request(&file_request("uses", &future.join("A.fs"), Some(text), &[]));
        assert!(
            !refused(&earlier),
            "an inline source in a directory to come: {earlier}"
        );
        std::fs::create_dir(&future).expect("create the directory to come");
        std::fs::write(future.join("B.fs"), text).expect("write a file beside it");
        let beside_earlier = child.request(&file_request("uses", &future.join("B.fs"), None, &[]));
        if refused(&beside_earlier) {
            failures.push(format!(
                "a file beside an earlier request's inline source was refused: {beside_earlier}"
            ));
        }
    });

    with_fcs_child_in("uses-project-batch", &w, |child| {
        let mut request = json(&project_request(
            None,
            &[changing.path().to_path_buf()],
            Some(&[text]),
        ));
        request["inputsMayChange"] = serde_json::json!(true);
        expect(
            "a request carrying texts whose inputs may change",
            &child.request(&request.to_string()),
            batch_error(
                "a request carrying its sources' texts is a fixture, and takes no inputsMayChange",
            ),
        );
    });

    // A project request's references, held to the same rule by each op that
    // takes a project request.
    for op in ["uses-project-batch", "xmldoc-batch"] {
        with_fcs_child_in(op, &w, |child| {
            for (what, reference, expected) in &bad_refs {
                let mut request = json(&project_request(
                    None,
                    &[changing.path().to_path_buf()],
                    Some(&[text]),
                ));
                request["refs"] = serde_json::json!([reference]);
                expect(
                    &format!("{what} of a {op} request"),
                    &child.request(&request.to_string()),
                    batch_error(expected),
                );
            }
        });
    }

    // A line that is not UTF-8, which no resident child's request can be.
    let mut line =
        file_request("uses", Path::new("/NotUtf8.fs"), Some("let s = \"\""), &[]).into_bytes();
    let quote = line
        .windows(2)
        .rposition(|w| w == b"\\\"")
        .expect("the text's closing quote");
    line.insert(quote, 0xFF);
    line.push(b'\n');
    let out = fcs_dump_in("file-batch", &[], &w, &[], line);
    let stdout = String::from_utf8(out.stdout).expect("fcs-dump writes UTF-8");
    expect(
        "a line that is not UTF-8",
        stdout.trim_end(),
        batch_error(&format!(
            "the line is not UTF-8: Unable to translate bytes [FF] at index {} from specified code page to Unicode.",
            quote
        )),
    );

    // A path op's extra references, held to the same rule.
    let tp_refusal = format!(
        "reference {tp_ref} is a type provider, whose design-time assembly the oracle cannot unload"
    );
    let extra_refs = std::iter::once(("a type provider", tp_ref.clone(), tp_refusal)).chain(
        bad_refs
            .iter()
            .map(|(what, r, e)| (*what, r.clone(), e.clone())),
    );
    for (what, reference, expected) in extra_refs {
        let out = fcs_dump_in(
            "attrs-batch",
            &["--inline"],
            &w,
            &[("BORZOI_FCS_EXTRA_REFS", reference.as_str())],
            path_op_input(&[tp.path().to_path_buf()], Some(&[text])),
        );
        let stderr = String::from_utf8_lossy(&out.stderr);
        if out.status.success() || !out.stdout.is_empty() || !stderr.contains(&expected) {
            failures.push(format!(
                "{what} among an inline path op's extra references: exit {:?}, stdout {}\n  stderr {stderr}\n  expected a failure saying {expected}",
                out.status,
                String::from_utf8_lossy(&out.stdout)
            ));
        }
    }

    failures.extend(expect_failures);
    assert!(failures.is_empty(), "{}", failures.join("\n"));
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
    for op in ["uses-census-batch", "uses-census-project", "attrs-batch"] {
        let answered = fcs_dump_in(op, &["--inline"], w, &[], request("\u{FFFD}".as_bytes()));
        let answered_out = String::from_utf8_lossy(&answered.stdout);
        assert!(
            answered.status.success() && answered_out.contains("\"Ok\":true"),
            "{op} did not answer the request spelt in UTF-8:\n{answered_out}\n{}",
            String::from_utf8_lossy(&answered.stderr)
        );
        let refused = fcs_dump_in(op, &["--inline"], w, &[], request(&[0xFF]));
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

/// The root every path of [`the_shim_answers_one_question_under_a_virtual_root`]
/// lies under or beside.
const GRID_ROOT: &str = "/borzoi-shim-grid";

/// The questions the oracle's file system shim answers, as `inline-path-answers`
/// names them.
const SHIM_QUESTIONS: &[&str] = &[
    "FileExists",
    "DirectoryExists",
    "GetLastWriteTime",
    "GetCreationTime",
    "EnumerateFiles",
    "EnumerateDirectories",
    "OpenFileForRead",
];

/// The reference model of the shim's answers: what each question about
/// `path` is answered, given the sources the request in progress carries
/// (`carried`) and the directories no file stands under but those (`roots`).
/// A carried source is a file holding its text; under a root, the one
/// question answered is whether the exact directory of a carried source
/// exists, answered no, and every other question is refused; anywhere else
/// the disk answers. A refused question, asked of the shim itself, records a
/// refusal of the answer in progress; no other does.
fn shim_model(carried: &[String], roots: &[String], path: &str) -> serde_json::Value {
    let under = |root: &String| {
        let (p, r) = (path.to_ascii_lowercase(), root.to_ascii_lowercase());
        p == r || p.starts_with(&format!("{r}/"))
    };
    let own_directory = carried
        .iter()
        .any(|c| Path::new(c).parent().is_some_and(|d| d.as_os_str() == path));
    let answer = |q: &str| -> &str {
        if carried.iter().any(|c| c == path) {
            match q {
                "FileExists" => "true",
                "DirectoryExists" => "false",
                "OpenFileForRead" => "read",
                "GetLastWriteTime" | "GetCreationTime" => "disk",
                _ => "refuse",
            }
        } else if roots.iter().any(under) {
            if own_directory && q == "DirectoryExists" {
                "false"
            } else {
                "refuse"
            }
        } else {
            "disk"
        }
    };
    let answers: serde_json::Map<String, serde_json::Value> = SHIM_QUESTIONS
        .iter()
        .map(|q| ((*q).to_owned(), serde_json::json!(answer(q))))
        .collect();
    let refused: Vec<&str> = SHIM_QUESTIONS
        .iter()
        .copied()
        .filter(|q| answer(q) == "refuse")
        .collect();
    serde_json::json!({ "Answers": answers, "Refused": refused })
}

/// The oracle's file system shim answers, under the directory of a source
/// carried inline, exactly one question: whether the exact directory of a
/// source the request in progress carries exists, answered no. Every other
/// question there is refused: about an ancestor, a sibling or a child of that
/// directory, a spelling of it that differs but for case or a trailing
/// separator, the directory of a source an earlier request carried, or a
/// name equal to a carried source's but for case. Every pair of carried
/// sources and path on the grid is held to the reference model
/// ([`shim_model`]), through the oracle's `inline-path-answers`, which answers
/// from the shim's own classification and answer functions and asks the shim
/// itself each question. No op makes FCS ask most of these questions, so the
/// shim is tested directly.
#[test]
fn the_shim_answers_one_question_under_a_virtual_root() {
    let r = |rest: &str| format!("{GRID_ROOT}{rest}");
    let carried_sets: Vec<Vec<String>> = vec![
        vec![r("/a/X.fs")],
        vec![r("/a/X.fs"), r("/b/Y.fs")],
        vec![r("/X.fs")],
        vec![r("/a/b/X.fs")],
        // An earlier request's root, with nothing carried now.
        vec![],
    ];
    let roots = vec![r("")];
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
        "/BORZOI-SHIM-GRID/a".to_owned(),
        "/borzoi-shim-gridx".to_owned(),
        "/borzoi-shim-gridx/a".to_owned(),
        "/elsewhere/a".to_owned(),
    ];
    let mut cases = Vec::new();
    let mut stdin = Vec::new();
    for carried in &carried_sets {
        for path in &paths {
            let line = serde_json::json!({ "carried": carried, "roots": roots, "path": path });
            stdin.extend_from_slice(line.to_string().as_bytes());
            stdin.push(b'\n');
            cases.push((carried, path, shim_model(carried, &roots, path)));
        }
    }
    let fs = HostileFs::new();
    let out = fcs_dump_in("inline-path-answers", &[], fs.tree(), &[], stdin);
    let stdout = String::from_utf8(out.stdout).expect("fcs-dump writes UTF-8");
    assert!(
        out.status.success(),
        "inline-path-answers exited with {:?}\n{}",
        out.status,
        String::from_utf8_lossy(&out.stderr)
    );
    let lines: Vec<&str> = stdout.lines().collect();
    assert_eq!(
        lines.len(),
        cases.len(),
        "one answer line per case:\n{stdout}"
    );
    let failures: Vec<String> = cases
        .iter()
        .zip(&lines)
        .filter(|((_, _, expected), line)| json(line) != *expected)
        .map(|((carried, path, expected), line)| {
            format!("{path} with {carried:?} carried: answered {line}\n  expected {expected}")
        })
        .collect();
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    // Not vacuous: the one answered question is reached, and refused beside it.
    let own = |p: &str, a: &str| {
        cases
            .iter()
            .any(|(_, path, e)| path.as_str() == p && e["Answers"]["DirectoryExists"] == a)
    };
    assert!(own(&r("/a"), "false") && own(&r("/a"), "refuse"));
}
