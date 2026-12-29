//! Register tests that generate inputs and check their coverage.
//!
//! Add a row to `boundaries.tsv` for each file under `crates/` that runs
//! a generative differential or a perturbation sweep. For example, if a
//! test called `demo` varies file names and working directories, put
//! `draws` in the status column and `demo=name+cwd` in the last column.
//! The test then calls `open(file!(), "demo", &[])` to start its census.
//! If none of the input kinds apply, use `not-applicable` and explain why.
//!
//! [`check`] compares the table with the source files. Every generator
//! identified by [`scan`] needs a row. A file that declares a census must
//! use this library, mention the census by name and have a manifest with
//! keys for exactly the declared dimensions and the ordinary cases.
//!
//! [`scan`] looks for proptest, known random number generators, shared
//! perturbation code, `hostile::` and file names such as `*_grid.rs` or
//! `*_sweep.rs`. A test that loops over tables can escape detection.
//! Include its row even if the scan doesn't find it.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::str::FromStr;

use proc_macro2::{TokenStream, TokenTree};

use super::census::{Census, Declared};
use super::{Dimension, Kind};
use crate::manifest::{self, Manifest};

/// The contents of the checked-in `boundaries.tsv`.
pub const BOUNDARIES: &str = include_str!("boundaries.tsv");

/// Maximum number of [`Status::Pending`] rows at each stage of the plan.
/// Reserve these rows for existing tests and lower the limits as you
/// classify them. New generators must declare their inputs or explain why
/// no kind applies.
pub const PENDING_BACKLOG: &[(u8, usize)] = &[(2, 81), (3, 223)];

/// The library's own sources, which [`scan`] passes over.
const LIBRARY: &str = "crates/oracle-harness/src/hostile/";

/// The workspace this crate was built in.
pub fn workspace() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .expect("the crate sits at <workspace>/crates/<crate>")
        .to_owned()
}

/// How a source file uses the hostile input library.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Status {
    /// An existing test still needs a decision about which inputs apply.
    Pending {
        /// The stage of the plan that covers this file.
        level: u8,
    },
    /// None of the library's input kinds applies to this file.
    NotApplicable {
        /// Why these inputs don't apply.
        reason: String,
    },
    /// The file runs these censuses.
    Draws(Vec<Declared>),
}

/// One row of `boundaries.tsv`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Boundary {
    /// Source path relative to the workspace.
    pub path: String,
    /// The coverage decision for this file.
    pub status: Status,
}

/// Reads tab-separated rows in ascending order by source path. Each path
/// can appear only once. Empty lines and lines starting with `#` are ignored.
///
/// After the path, supply a status and one more column.
///
/// - `draws` lists censuses and their input kinds, for example
///   `files=name+fs;requests=wire`.
/// - `not-applicable` gives the reason none of the input kinds applies.
/// - `pending` gives the stage of the plan that covers an existing test.
///
/// # Errors
///
/// Returns the first malformed line with its line number and the reason.
pub fn parse(table: &str) -> Result<Vec<Boundary>, String> {
    let mut rows: Vec<Boundary> = Vec::new();
    for (i, line) in table.lines().enumerate() {
        let bad = |why: &str| format!("line {}: {why}: {line:?}", i + 1);
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let fields: Vec<&str> = line.split('\t').collect();
        let [path, status, detail] = fields[..] else {
            return Err(bad("a row is path, status and detail, tab-separated"));
        };
        let status = match status {
            "pending" => Status::Pending {
                level: detail
                    .parse()
                    .map_err(|_| bad("a pending row's detail is its level"))?,
            },
            "not-applicable" => {
                if detail.trim().len() < 10 {
                    return Err(bad("a row that applies no kind says why"));
                }
                Status::NotApplicable {
                    reason: detail.to_owned(),
                }
            }
            "draws" => {
                let mut censuses: Vec<Declared> = Vec::new();
                for part in detail.split(';') {
                    let (census, kinds) = part
                        .split_once('=')
                        .ok_or_else(|| bad("a census is name=kind+kind"))?;
                    let valid_name = !census.is_empty()
                        && census
                            .bytes()
                            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_');
                    if !valid_name {
                        return Err(bad("a census's name is lower-case words joined by `_`"));
                    }
                    let mut set = BTreeSet::new();
                    for kind in kinds.split('+') {
                        let kind = Kind::from_id(kind)
                            .ok_or_else(|| bad(&format!("{kind:?} is no hostile kind")))?;
                        if !set.insert(kind) {
                            return Err(bad("a census names a kind twice"));
                        }
                    }
                    if censuses.iter().any(|c| c.census == census) {
                        return Err(bad("a file names a census twice"));
                    }
                    censuses.push(Declared {
                        harness: path.to_owned(),
                        census: census.to_owned(),
                        kinds: set,
                    });
                }
                Status::Draws(censuses)
            }
            _ => return Err(bad("the status is pending, not-applicable or draws")),
        };
        if let Some(previous) = rows.last()
            && previous.path.as_str() >= path
        {
            return Err(bad("rows are sorted by path, each path once"));
        }
        rows.push(Boundary {
            path: path.to_owned(),
            status,
        });
    }
    Ok(rows)
}

/// Extracts `<crate>` from a workspace path under `crates/<crate>/`.
fn crate_of(path: &str) -> Option<&str> {
    path.strip_prefix("crates/")?.split('/').next()
}

/// Locates the census manifest at
/// `crates/<crate>/tests/manifests/hostile/<census>.txt`.
///
/// # Panics
///
/// Panics if the declared source path doesn't start with `crates/`.
pub fn manifest_path(workspace: &Path, declared: &Declared) -> PathBuf {
    let krate = crate_of(&declared.harness).unwrap_or_else(|| {
        panic!(
            "{} is not under crates/<crate>/, so its census has nowhere to be pinned",
            declared.harness
        )
    });
    workspace
        .join("crates")
        .join(krate)
        .join("tests/manifests/hostile")
        .join(format!("{}.txt", declared.census))
}

/// Starts the census named in [`BOUNDARIES`] for this test file.
///
/// Pass `file!()` for `file` and a reason for each dimension your test can't
/// exercise. Call [`Census::finish`] when the run is complete. Dropping the
/// census before then panics unless the thread is already unwinding.
///
/// # Panics
///
/// Panics if the table is malformed or doesn't list this census for the
/// file. Also panics if an exclusion names an undeclared kind, repeats
/// a dimension or gives a blank reason.
pub fn open(file: &str, census: &str, excluded: &[(Dimension, &'static str)]) -> Census {
    let declared = declared(BOUNDARIES, file, census).unwrap_or_else(|e| panic!("{e}"));
    Census::new(declared, excluded).require_finish()
}

/// Looks up a census by source file and name.
///
/// # Errors
///
/// Returns an error if the table is malformed or the file has no census
/// with this name.
pub fn declared(table: &str, file: &str, census: &str) -> Result<Declared, String> {
    let rows = parse(table).map_err(|e| format!("boundaries.tsv: {e}"))?;
    rows.iter()
        .find(|row| row.path == file)
        .and_then(|row| match &row.status {
            Status::Draws(censuses) => censuses.iter().find(|c| c.census == census),
            _ => None,
        })
        .cloned()
        .ok_or_else(|| {
            format!(
                "boundaries.tsv does not say that {file} runs a census named {census:?}. Add \
                 `{file}<TAB>draws<TAB>{census}=<kind>+<kind>` to \
                 crates/oracle-harness/src/hostile/boundaries.tsv."
            )
        })
}

/// A source file that [`scan`] identified as a generator.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Generator {
    /// The file, relative to the workspace.
    pub path: String,
    /// The clues that identified this file as a generator.
    pub markers: BTreeSet<&'static str>,
    /// Whether the file uses `hostile::`.
    pub draws: bool,
    /// Ordinary string literals that might name a census.
    strings: BTreeSet<String>,
}

/// A token from the source file with enclosing groups removed.
#[derive(Debug, PartialEq, Eq)]
enum Token {
    Ident(String),
    Punct(char),
    Literal(String),
}

fn flatten(stream: TokenStream, out: &mut Vec<Token>) {
    for tree in stream {
        match tree {
            TokenTree::Group(group) => flatten(group.stream(), out),
            TokenTree::Ident(ident) => out.push(Token::Ident(ident.to_string())),
            TokenTree::Punct(punct) => out.push(Token::Punct(punct.as_char())),
            TokenTree::Literal(literal) => out.push(Token::Literal(literal.to_string())),
        }
    }
}

/// Identifiers that mark a generator wherever they occur.
const IDENT_MARKERS: &[(&str, &str)] = &[
    ("TestRunner", "a proptest runner"),
    ("prop_oneof", "a proptest strategy"),
    ("prop_compose", "a proptest strategy"),
    ("Strategy", "a proptest strategy"),
    ("BoxedStrategy", "a proptest strategy"),
    ("SplitMix64", "a hand-rolled random number generator"),
    ("Rng", "a hand-rolled random number generator"),
    ("seed_tape", "a seeded tape of choices"),
    ("seeded_tape", "a seeded tape of choices"),
    ("generate_seed", "a seeded generator"),
    ("soak_parameters", "a seeded soak"),
    ("perturbations", "the read-set perturbation sweep"),
    ("fifo_perturbations", "the read-set perturbation sweep"),
];

/// Module names that identify shared generators in a path such as `name::item`.
const PATH_MARKERS: &[(&str, &str)] = &[
    ("soundness", "the read-set perturbation sweep"),
    ("perturb", "the source-text perturbation"),
    ("xml_pump", "the XML nesting pump"),
    ("repetition_shapes", "the tall-tree shapes"),
    ("modifier_metamorphic", "the custom-modifier probe"),
    ("shape_metamorphic", "the compiler-shape probe"),
];

/// Parts of a file's name that mark a generator.
const NAME_MARKERS: &[&str] = &[
    "_grid",
    "_matrix",
    "_gen_diff",
    "_generative",
    "_generated",
    "_sweep",
    "_perturbation",
    "_metamorphic",
    "_exhaustive",
    "soak",
];

/// Checks the file name and Rust source for signs of a generator.
/// Returns `None` if neither contains a marker.
///
/// # Errors
///
/// Returns an error if the source can't be tokenised as Rust.
pub fn classify(path: &str, text: &str) -> Result<Option<Generator>, String> {
    // Look for identifier tokens so a marker in a comment or a
    // string literal cannot turn an ordinary file into a generator.
    let stream = TokenStream::from_str(text).map_err(|e| format!("{path} does not lex: {e}"))?;
    let mut tokens = Vec::new();
    flatten(stream, &mut tokens);
    let mut markers = BTreeSet::new();
    let mut draws = false;
    let mut strings = BTreeSet::new();
    for (i, token) in tokens.iter().enumerate() {
        let next_is = |c: char| tokens.get(i + 1) == Some(&Token::Punct(c));
        match token {
            Token::Ident(ident) => {
                if ident == "proptest" && next_is('!') {
                    markers.insert("a proptest block");
                }
                if let Some((_, why)) = IDENT_MARKERS.iter().find(|(name, _)| name == ident) {
                    markers.insert(*why);
                }
                let in_path = next_is(':') && tokens.get(i + 2) == Some(&Token::Punct(':'));
                if in_path {
                    if let Some((_, why)) = PATH_MARKERS.iter().find(|(name, _)| name == ident) {
                        markers.insert(*why);
                    }
                    if ident == "hostile" {
                        markers.insert("the hostile-value library");
                        draws = true;
                    }
                }
            }
            Token::Literal(literal) => {
                // A plain string literal's content, which is all a census's
                // name can be (lower-case words, nothing to unescape).
                if let Some(content) = literal
                    .strip_prefix('"')
                    .and_then(|rest| rest.strip_suffix('"'))
                {
                    strings.insert(content.to_owned());
                }
            }
            Token::Punct(_) => {}
        }
    }
    let stem = Path::new(path)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or_default();
    if NAME_MARKERS.iter().any(|marker| stem.contains(marker)) {
        markers.insert("its file name");
    }
    Ok((!markers.is_empty()).then(|| Generator {
        path: path.to_owned(),
        markers,
        draws,
        strings,
    }))
}

/// Collects Rust files under `dir`. Only an optional directory may be missing.
fn rust_files(dir: &Path, optional: bool, out: &mut Vec<PathBuf>) {
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) if optional && e.kind() == std::io::ErrorKind::NotFound => return,
        Err(e) => panic!("list {}: {e}", dir.display()),
    };
    for entry in entries {
        let entry = entry.expect("read a directory entry");
        let path = entry.path();
        // The entry's own type: a link is not followed, so the scan stays in
        // the checkout and never opens what is not a regular file.
        let kind = entry.file_type().expect("a directory entry's type");
        if kind.is_dir() {
            rust_files(&path, false, out);
        } else if kind.is_file() {
            if path.extension().is_some_and(|e| e == "rs") {
                out.push(path);
            }
        } else {
            panic!(
                "{} is a link or a special file among the sources: the scan reads only \
                 regular files, and will not pass over one it cannot classify",
                path.display()
            );
        }
    }
}

/// Finds generators under `crates/*/src` and `crates/*/tests`, sorted by
/// path. Skips the hostile input library itself.
///
/// # Panics
///
/// Panics if a directory can't be listed, a source path isn't UTF-8 or a
/// source file can't be read or tokenised.
pub fn scan(workspace: &Path) -> Vec<Generator> {
    let mut files = Vec::new();
    let crates = workspace.join("crates");
    for krate in
        std::fs::read_dir(&crates).unwrap_or_else(|e| panic!("read {}: {e}", crates.display()))
    {
        let krate = krate.expect("read a directory entry").path();
        if !krate.is_dir() {
            continue;
        }
        rust_files(&krate.join("src"), true, &mut files);
        rust_files(&krate.join("tests"), true, &mut files);
    }
    let mut generators: Vec<Generator> = files
        .iter()
        .filter_map(|file| {
            let relative = file
                .strip_prefix(workspace)
                .expect("a scanned file is under the workspace")
                .to_str()
                .unwrap_or_else(|| panic!("{} is not text", file.display()));
            // The library is what the generators draw from, not one of them.
            if relative.starts_with(LIBRARY) {
                return None;
            }
            let text = std::fs::read_to_string(file)
                .unwrap_or_else(|e| panic!("read {}: {e}", file.display()));
            classify(relative, &text).unwrap_or_else(|e| panic!("{e}"))
        })
        .collect();
    generators.sort_by(|a, b| a.path.cmp(&b.path));
    generators
}

/// Returns the key for ordinary cases and one key per declared dimension.
fn manifest_keys(declared: &Declared) -> BTreeSet<String> {
    let mut keys = BTreeSet::from(["plain".to_owned()]);
    keys.extend(
        declared
            .kinds
            .iter()
            .flat_map(|k| k.dimensions())
            .map(Dimension::key),
    );
    keys
}

/// Counts from a successful check of the coverage table.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Coverage {
    /// Files that the scanner identified as generators and found in the table.
    pub generators: usize,
    /// Rows that declare a census.
    pub drawing: usize,
    /// Rows explaining why no input kind applies.
    pub not_applicable: usize,
    /// Rows still awaiting a decision, grouped by stage of the plan.
    pub pending: BTreeMap<u8, usize>,
}

/// Compares the coverage table with the generators and their manifests.
///
/// # Errors
///
/// Returns a parse error for a malformed table. Otherwise returns all
/// discrepancies, one message per problem.
///
/// # Panics
///
/// Panics if [`scan`] can't inspect the source files.
pub fn check(workspace: &Path, table: &str) -> Result<Coverage, Vec<String>> {
    let rows = parse(table).map_err(|e| vec![format!("the table is malformed: {e}")])?;
    let generators = scan(workspace);
    let by_path: BTreeMap<&str, &Generator> =
        generators.iter().map(|g| (g.path.as_str(), g)).collect();
    let rows_by_path: BTreeMap<&str, &Boundary> =
        rows.iter().map(|r| (r.path.as_str(), r)).collect();
    let mut problems = Vec::new();
    let mut coverage = Coverage::default();

    for generator in &generators {
        if rows_by_path.contains_key(generator.path.as_str()) {
            coverage.generators += 1;
        } else {
            problems.push(format!(
                "{} is a generator ({}) with no row. Add one saying which hostile kinds it \
                 draws (`draws`), or why none applies (`not-applicable`).",
                generator.path,
                generator
                    .markers
                    .iter()
                    .copied()
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        }
    }

    let mut census_owner: BTreeMap<(String, String), &str> = BTreeMap::new();
    for row in &rows {
        if !workspace.join(&row.path).is_file() {
            problems.push(format!("{} has a row and does not exist.", row.path));
            continue;
        }
        let generator = by_path.get(row.path.as_str());
        let draws = generator.is_some_and(|g| g.draws);
        match &row.status {
            Status::Pending { level } => {
                *coverage.pending.entry(*level).or_default() += 1;
                if draws {
                    problems.push(format!(
                        "{} is pending and uses the hostile library: say what it draws.",
                        row.path
                    ));
                }
            }
            Status::NotApplicable { .. } => {
                coverage.not_applicable += 1;
                if draws {
                    problems.push(format!(
                        "{} applies no hostile kind, its row says, and it uses the hostile \
                         library.",
                        row.path
                    ));
                }
            }
            Status::Draws(censuses) => {
                coverage.drawing += 1;
                if !draws {
                    problems.push(format!(
                        "{} draws hostile values, its row says, and it never uses the hostile \
                         library.",
                        row.path
                    ));
                }
                for declared in censuses {
                    if generator.is_some_and(|g| !g.strings.contains(&declared.census)) {
                        problems.push(format!(
                            "{} never names its census {:?}.",
                            row.path, declared.census
                        ));
                    }
                    let Some(krate) = crate_of(&row.path) else {
                        problems.push(format!("{} is not under crates/<crate>/.", row.path));
                        continue;
                    };
                    let key = (krate.to_owned(), declared.census.clone());
                    if let Some(other) = census_owner.insert(key, &row.path) {
                        problems.push(format!(
                            "{} and {other} both name a census {:?}: one crate's censuses \
                             share a directory of manifests.",
                            row.path, declared.census
                        ));
                    }
                    let path = manifest_path(workspace, declared);
                    let pinned = std::fs::read_to_string(&path)
                        .map_err(|e| e.to_string())
                        .and_then(|text| {
                            Manifest::parse(&text).map_err(|(line, e)| format!("line {line}: {e}"))
                        });
                    match pinned {
                        Err(e) => problems.push(format!(
                            "{}'s census {:?} has no readable manifest at {} ({e}): the \
                             census has never run.",
                            row.path,
                            declared.census,
                            path.display()
                        )),
                        Ok(pinned) => {
                            let keys: BTreeSet<String> = pinned
                                .entries()
                                .iter()
                                .map(|e| manifest::key_of(e).to_owned())
                                .collect();
                            let owed = manifest_keys(declared);
                            if keys != owed {
                                problems.push(format!(
                                    "{}'s census {:?} is pinned over other dimensions than its \
                                     row declares (only pinned: {:?}; only declared: {:?}): \
                                     rerun the census.",
                                    row.path,
                                    declared.census,
                                    keys.difference(&owed).collect::<Vec<_>>(),
                                    owed.difference(&keys).collect::<Vec<_>>()
                                ));
                            }
                        }
                    }
                }
            }
        }
    }
    if problems.is_empty() {
        Ok(coverage)
    } else {
        Err(problems)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Builds a workspace with one crate. Each pair gives a path within
    /// the crate and the contents to write there.
    fn workspace_of(files: &[(&str, &str)]) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        for (path, text) in files {
            let path = dir.path().join("crates/demo").join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        dir
    }

    const DRAWING: &str = r#"
        use borzoi_oracle_harness::hostile;
        #[test]
        fn sweep() {
            let census = hostile::coverage::open(file!(), "demo_changes", &[]);
        }
    "#;

    fn manifest_for(kinds: &[Kind]) -> String {
        let declared = Declared {
            harness: "crates/demo/tests/x.rs".into(),
            census: "demo_changes".into(),
            kinds: kinds.iter().copied().collect(),
        };
        manifest_keys(&declared)
            .into_iter()
            .map(|key| format!("{key}\treached\n"))
            .collect()
    }

    #[test]
    fn the_checked_in_table_matches_the_workspace() {
        match check(&workspace(), BOUNDARIES) {
            Ok(coverage) => {
                eprintln!("hostile coverage: {coverage:?}");
                for (level, pending) in &coverage.pending {
                    let ceiling = PENDING_BACKLOG
                        .iter()
                        .find(|(l, _)| l == level)
                        .map_or(0, |(_, n)| *n);
                    assert!(
                        *pending <= ceiling,
                        "{pending} rows are pending at level {level}, and the backlog of \
                         harnesses that predate the library was {ceiling}: a new generator \
                         says what it draws or why nothing applies, it is not pending"
                    );
                }
            }
            Err(problems) => panic!(
                "crates/oracle-harness/src/hostile/boundaries.tsv does not match the \
                 workspace:\n  {}",
                problems.join("\n  ")
            ),
        }
    }

    #[test]
    fn markers_are_tokens_not_text() {
        let quiet = r#"
            // proptest! { } and SplitMix64 in a comment
            const DOC: &str = "TestRunner::new and hostile::name";
            fn strategy_free() {}
        "#;
        assert_eq!(classify("crates/demo/tests/plain.rs", quiet), Ok(None));
        for (text, marker) in [
            ("proptest! { fn f(x in 0..1) {} }", "a proptest block"),
            (
                "fn s() -> impl Strategy<Value = u8> { 0u8 }",
                "a proptest strategy",
            ),
            (
                "fn f() { let mut r = SplitMix64(1); }",
                "a hand-rolled random number generator",
            ),
            (
                "fn f() { soundness::sweep(); }",
                "the read-set perturbation sweep",
            ),
            ("fn f() { xml_pump::pumps(); }", "the XML nesting pump"),
            (
                "fn f() { hostile::name::alphabet(); }",
                "the hostile-value library",
            ),
        ] {
            let found = classify("crates/demo/tests/plain.rs", text)
                .unwrap()
                .unwrap();
            assert!(
                found.markers.contains(marker),
                "{text}: {:?}",
                found.markers
            );
        }
        // A module declaration is not a use of the module.
        assert_eq!(
            classify(
                "crates/demo/src/lib.rs",
                "pub mod xml_pump; pub mod hostile;"
            ),
            Ok(None)
        );
        // A file's name alone marks it.
        let grid = classify("crates/demo/tests/all/case_grid.rs", "fn f() {}").unwrap();
        assert!(grid.unwrap().markers.contains("its file name"));
        assert!(classify("crates/demo/tests/bad.rs", "fn f() { \" }").is_err());
    }

    #[test]
    fn a_generator_with_no_row_fails() {
        let ws = workspace_of(&[("tests/new_sweep.rs", "proptest! {}")]);
        let problems = check(ws.path(), "").unwrap_err();
        assert_eq!(problems.len(), 1, "{problems:?}");
        assert!(problems[0].starts_with(
            "crates/demo/tests/new_sweep.rs is a generator (a proptest block, its file name) \
             with no row"
        ));
        // With a row of any status, it passes.
        for row in [
            "pending\t2",
            "not-applicable\tits values are internal model terms",
        ] {
            let table = format!("crates/demo/tests/new_sweep.rs\t{row}\n");
            check(ws.path(), &table).unwrap();
        }
    }

    /// Count rows by status and group pending rows by stage.
    #[test]
    fn a_passing_check_counts_its_rows() {
        let ws = workspace_of(&[
            ("tests/a_sweep.rs", "proptest! {}"),
            ("tests/b_sweep.rs", "proptest! {}"),
            ("tests/c_sweep.rs", "proptest! {}"),
            ("tests/d_sweep.rs", "proptest! {}"),
            ("tests/e_sweep.rs", "proptest! {}"),
        ]);
        let table = "crates/demo/tests/a_sweep.rs\tnot-applicable\tits values are model terms\n\
                     crates/demo/tests/b_sweep.rs\tnot-applicable\tits values are model terms\n\
                     crates/demo/tests/c_sweep.rs\tpending\t2\n\
                     crates/demo/tests/d_sweep.rs\tpending\t3\n\
                     crates/demo/tests/e_sweep.rs\tpending\t3\n";
        assert_eq!(
            check(ws.path(), table),
            Ok(Coverage {
                generators: 5,
                drawing: 0,
                not_applicable: 2,
                pending: BTreeMap::from([(2, 1), (3, 2)]),
            })
        );
    }

    /// Allow an absent `tests/` directory. Fail if a directory exists
    /// but cannot be listed.
    #[test]
    fn the_walk_refuses_a_directory_it_cannot_list() {
        let ws = workspace_of(&[("src/lib.rs", "")]);
        let walk = |dir: &Path, optional: bool| {
            std::panic::catch_unwind(|| {
                let _guard = crate::panic_silence::silence_panics_here();
                let mut out = Vec::new();
                rust_files(dir, optional, &mut out);
                out
            })
        };
        let absent = ws.path().join("crates/demo/tests");
        assert_eq!(walk(&absent, true).ok(), Some(Vec::new()));
        assert!(
            walk(&absent, false).is_err(),
            "a required directory is absent"
        );
        // A file where the directory should be fails to list, though the
        // directory is optional.
        let file = ws.path().join("crates/demo/src/lib.rs");
        assert!(walk(&file, true).is_err(), "a file listed as a directory");
    }

    #[test]
    fn a_row_for_a_missing_file_fails() {
        let ws = workspace_of(&[("src/lib.rs", "")]);
        let problems = check(ws.path(), "crates/demo/tests/gone.rs\tpending\t2\n").unwrap_err();
        assert_eq!(
            problems,
            ["crates/demo/tests/gone.rs has a row and does not exist."]
        );
    }

    #[test]
    fn declared_censuses_require_library_use_name_and_manifest() {
        let table = "crates/demo/tests/x.rs\tdraws\tdemo_changes=change+cwd\n";
        let manifest = manifest_for(&[Kind::FsChange, Kind::WorkingDirectory]);
        let good = workspace_of(&[
            ("tests/x.rs", DRAWING),
            ("tests/manifests/hostile/demo_changes.txt", &manifest),
        ]);
        let coverage = check(good.path(), table).unwrap();
        assert_eq!((coverage.generators, coverage.drawing), (1, 1));

        // No manifest: the census never ran.
        let unrun = workspace_of(&[("tests/x.rs", DRAWING)]);
        let problems = check(unrun.path(), table).unwrap_err();
        assert!(
            problems[0].contains("the census has never run"),
            "{problems:?}"
        );

        // A manifest over other dimensions than the row declares.
        let narrow = workspace_of(&[
            ("tests/x.rs", DRAWING),
            (
                "tests/manifests/hostile/demo_changes.txt",
                &manifest_for(&[Kind::FsChange]),
            ),
        ]);
        let problems = check(narrow.path(), table).unwrap_err();
        assert!(
            problems[0].contains("only declared: [\"cwd."),
            "{problems:?}"
        );

        // A file that does not use the library, or never names the census.
        let idle = workspace_of(&[
            ("tests/x.rs", "proptest! {}"),
            ("tests/manifests/hostile/demo_changes.txt", &manifest),
        ]);
        let problems = check(idle.path(), table).unwrap_err();
        assert!(
            problems[0].contains("never uses the hostile library"),
            "{problems:?}"
        );
        assert!(
            problems[1].contains("never names its census"),
            "{problems:?}"
        );
    }

    #[test]
    fn a_file_that_draws_cannot_be_pending_or_not_applicable() {
        let ws = workspace_of(&[("tests/x.rs", DRAWING)]);
        for row in ["pending\t2", "not-applicable\tno hostile kind applies here"] {
            let table = format!("crates/demo/tests/x.rs\t{row}\n");
            let problems = check(ws.path(), &table).unwrap_err();
            assert!(problems[0].contains("uses the hostile"), "{problems:?}");
        }
    }

    #[test]
    fn malformed_tables_are_refused() {
        for (table, why) in [
            ("a.rs\tpending\n", "tab-separated"),
            ("a.rs\tpending\tsoon\n", "its level"),
            ("a.rs\tnot-applicable\tno\n", "says why"),
            ("a.rs\tnot-applicable\t   123456789  \n", "says why"),
            ("a.rs\tdraws\tx=nonsense\n", "no hostile kind"),
            ("a.rs\tdraws\tX=fs\n", "lower-case"),
            ("a.rs\tdraws\tx=fs+fs\n", "a kind twice"),
            ("a.rs\tdraws\tx=fs;x=cwd\n", "a census twice"),
            ("a.rs\tskipped\tx\n", "the status is"),
            ("b.rs\tpending\t2\na.rs\tpending\t2\n", "sorted by path"),
            ("a.rs\tpending\t2\na.rs\tpending\t2\n", "sorted by path"),
        ] {
            let error = parse(table).unwrap_err();
            assert!(error.contains(why), "{table:?}: {error}");
        }
        // Ten characters are reason enough.
        assert!(parse("a.rs\tnot-applicable\t1234567890\n").is_ok());
        let rows = parse("# comment\n\na.rs\tdraws\tone=fs+name;two=wire\n").unwrap();
        let Status::Draws(censuses) = &rows[0].status else {
            panic!("{rows:?}")
        };
        assert_eq!(censuses.len(), 2);
        assert_eq!(
            censuses[0].kinds,
            BTreeSet::from([Kind::FileName, Kind::FsState])
        );
    }

    #[test]
    fn a_census_is_declared_only_by_the_table() {
        let table = "crates/demo/tests/x.rs\tdraws\tone=fs+name\ny.rs\tpending\t2\n";
        let found = declared(table, "crates/demo/tests/x.rs", "one").unwrap();
        assert_eq!(found.kinds, BTreeSet::from([Kind::FileName, Kind::FsState]));
        assert_eq!(found.harness, "crates/demo/tests/x.rs");
        for (file, census) in [
            ("crates/demo/tests/x.rs", "two"),
            ("y.rs", "one"),
            ("z.rs", "one"),
        ] {
            let error = declared(table, file, census).unwrap_err();
            assert!(error.contains("does not say"), "{error}");
        }
    }
}
