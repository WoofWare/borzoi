//! The printer over the corpus: every file lowered to a tree (dropping the
//! declarations the tree does not model), printed, and held to the round-trip
//! property ([`super::check_printed`]); and every file the lowering keeps
//! whole and FCS checks with no error, compared with its printing by what
//! FCS's checker says of each ([`super::check_level`]).
//!
//! Three results:
//!
//! * **Hard invariant: every tree round-trips.** A file whose tree prints as
//!   text FCS rejects or reads back differently is a printer bug (or a hole in
//!   the tree's types), whatever else the file holds.
//! * **The manifest: how much of each file the tree models, exactly.** One keyed
//!   line per file, `kept=K dropped=D` (declarations, counting a nested module's
//!   own declarations rather than the module), or why the file has no tree
//!   (a signature file, a parse error) or no grade (`fcs-error`: fcs-dump
//!   cannot serialise the parse of a stress test this deep). Modelling more of F# moves lines, and
//!   the regenerated manifest shows which files gained; losing coverage moves
//!   them back, visibly.
//! * **The check-level manifest: how each file's printing checks against the
//!   file.** The population is every `.fs` and `.fsx` file that lowers whole
//!   ([`lower_whole`]: no declaration dropped and at least one kept) and that
//!   FCS checks alone, as written, with no error at the version it is lowered
//!   at. A file is lowered as the oracle reads it, under the symbols FCS
//!   checks it under ([`super::symbols`]), so the line of a file with a
//!   conditional-compilation directive is of the branch FCS checks. One keyed
//!   line per file of the population: the [`Verdict`] of the two checks,
//!   which is one-sided (a difference is one FCS sees; `same` says only that
//!   no record the comparison holds differs). A file with no line is outside
//!   the population, so one that leaves it (a declaration no longer lowers,
//!   the file no longer checks) moves the manifest as a changed verdict does.
//!   The manifest pins the printer's and the lowering's known defects with
//!   everything else; the pairs in [`super::check_level`] hold the comparison
//!   itself.
//!
//! The round trip keeps doc comments. F#'s parse of a file says which
//! declaration each comment is on, and [`super::doc_comments::read`] puts it on
//! that declaration of the tree. F# must then read the same lines on the same
//! declaration of the printing. If a file has doc comments, its manifest line
//! says how many were kept (` docs=N`), and how many were lost for each reason
//! (` docs lost: N REASON`). Each comment is counted once. A `///` that F#
//! doesn't put on anything, such as one before an expression, isn't counted. If
//! we can't use F#'s parse of the file, the line says ` docs not read: REASON`,
//! and the tree goes through the round trip without its comments.
//!
//! The check-level comparison keeps them too, and compares which symbols F#
//! gives each comment to. It has no such fallback: the sweep fails if it can't
//! read the comments of a file of the population.
//!
//! A file whose `#nowarn` and `#warnon` directives the tree can't hold counts as
//! one more thing dropped ([`super::nowarn`]).
//!
//! The decline census the round trip prints ranks what to model next.
//!
//! A second corpus is the files WoofWare.Myriad's source generators write, at
//! a pinned commit: what a generator built on `borzoi-print` has to print. It
//! is held to the same invariant, with a manifest of its own per file, and its
//! census is pinned too: one line per decline reason, with the number of
//! declarations dropped for it. A declaration counts under the first reason
//! the lowering meets, so a reason's count is a lower bound. These files name
//! types of other files, so FCS checks none of them alone and none has a
//! check-level line.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::{Path, PathBuf};

use borzoi_cst::parser::{Parse, parse_with_symbols};
use borzoi_cst::syntax::SyntaxKind;
use borzoi_oracle_harness::manifest::Manifest;
use borzoi_print::tree::ImplFile;
use borzoi_print::version::{DefaultVersion, Version};
use borzoi_print::{print_impl_file, print_impl_file_with_every_break};

use super::check_level::{Check, SourceKind, Verdict, check, compare};
use super::doc_comments::{Read, checked_documentation, read};
use super::lower::{Decline, Tally, lower_file_lossy, lower_file_strict};
use super::nowarn;
use super::symbols::{hold_branches, read_as_checked};
use super::{CheckFailure, FcsErrorRecord, check_printed, fcs_record_at, panic_message};
use crate::common::corpus_manifest::{
    check_manifest, corpus_relative, regenerate_ignored, sort_by_corpus_key,
};
use crate::common::normalised_ast::{NormalisedRoot, normalise_fcs_dump, normalise_parse};
use crate::common::{
    catch_unwind_silent, collect_fsharp_corpus_files, corpus_root, myriad_corpus_root, par_map,
    read_corpus_source,
};

enum Outcome {
    /// Why the file has no tree at all.
    Skipped(&'static str),
    /// The file's tree round-tripped.
    RoundTripped {
        kept: usize,
        dropped: Vec<Decline>,
        docs: Docs,
    },
    /// The file's tree did not round-trip: a printer bug.
    Failed(String),
}

/// The doc comments of the declarations that were kept.
#[derive(Debug, Default, PartialEq, Eq)]
struct Docs {
    kept: usize,
    /// How many were lost, for each reason.
    lost: BTreeMap<&'static str, usize>,
    /// Why the comments couldn't be read, if they couldn't.
    unread: Option<&'static str>,
}

impl std::fmt::Display for Docs {
    /// What the manifest says, after the declarations: nothing if there are no
    /// comments.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if let Some(why) = self.unread {
            write!(f, " docs not read: {why}")?;
        }
        if self.kept > 0 || !self.lost.is_empty() {
            write!(f, " docs={}", self.kept)?;
        }
        for (i, (why, n)) in self.lost.iter().enumerate() {
            let before = if i == 0 { " docs lost:" } else { "," };
            write!(f, "{before} {n} {why}")?;
        }
        Ok(())
    }
}

/// `tree` with the doc comments of `src`, or why they can't be read. It was
/// lowered from `root`, our parse of `src`.
fn with_docs(
    src: &str,
    root: &NormalisedRoot,
    tree: &ImplFile<DefaultVersion>,
    tally: &Tally,
) -> Result<Read<DefaultVersion>, &'static str> {
    if !src.contains("///") {
        return Ok(Read::of_none(tree.clone()));
    }
    let record = fcs_record_at(src, DefaultVersion::LANGUAGE);
    if let Ok(FcsErrorRecord { error: Some(_) }) = serde_json::from_str(&record) {
        return Err("fcs-error");
    }
    // `parser_corpus_diff` keeps a manifest of these.
    match catch_unwind_silent(|| normalise_fcs_dump(&record)) {
        Ok(theirs) if theirs == *root => Ok(read(tree, &record, Some(&tally.fates))),
        Ok(_) => Err("F# parses the file differently"),
        Err(_) => Err("not normalisable"),
    }
}

/// `src`, an implementation file's text, as a tree at the corpus's version,
/// with what lowering it kept and dropped; or why it has no tree. It is read
/// under the symbols that F# defines when [`fcs_record_at`] parses a text.
fn lower_source(src: &str) -> Result<(ImplFile<DefaultVersion>, Tally), &'static str> {
    lower_parse(&parse_as_compiled(src))
}

fn parse_as_compiled(src: &str) -> Parse {
    let symbols = ["COMPILED", "EDITING"].map(str::to_owned);
    parse_with_symbols(src, &HashSet::from(symbols))
}

/// [`lower_source`] of the text `parse` is the parse of.
fn lower_parse(parse: &Parse) -> Result<(ImplFile<DefaultVersion>, Tally), &'static str> {
    lower_root(&normalised(parse)?, parse)
}

fn normalised(parse: &Parse) -> Result<NormalisedRoot, &'static str> {
    if !parse.errors.is_empty() {
        return Err("parse errors");
    }
    catch_unwind_silent(|| normalise_parse(parse)).map_err(|_| "not normalisable")
}

/// [`lower_source`] of the text that `parse` is the parse of, and `root` what `parse` normalises to.
fn lower_root(
    root: &NormalisedRoot,
    parse: &Parse,
) -> Result<(ImplFile<DefaultVersion>, Tally), &'static str> {
    let nowarn = nowarn::of_parse(parse);
    lower_file_lossy::<DefaultVersion>(root, nowarn).map_err(|Decline(why)| why)
}

/// Whether the text `parse` is the parse of holds a conditional-compilation
/// directive, so that what it declares depends on the symbols defined where
/// it is read. Every such dependence starts at an `#if`.
fn holds_a_conditional_directive(parse: &Parse) -> bool {
    parse
        .root
        .descendants_with_tokens()
        .any(|element| element.kind() == SyntaxKind::HASH_IF)
}

/// The tree whose printing the check-level comparison checks against `src`,
/// a text of `kind`: `src` parsed as the oracle reads it
/// ([`read_as_checked`]: at its version and under its symbols) and lowered
/// with no declaration dropped and at least one kept. It has the text's doc
/// comments, but for any that the tree has nowhere to put. `None` for a text
/// with no such tree.
///
/// # Panics
///
/// Panics if the text's doc comments can't be read ([`whole_with_docs`]).
pub fn lower_whole(src: &str, kind: SourceKind) -> Option<ImplFile<DefaultVersion>> {
    let parse = read_as_checked(src, kind).parse;
    let whole = whole_tree(&parse)?;
    let tree = whole_with_docs(src, &parse, &whole);
    Some(tree.unwrap_or_else(|why| panic!("doc comments not read: {why}: {src}")))
}

/// The tree of a text that lowers whole, without its doc comments.
struct Whole {
    root: NormalisedRoot,
    tree: ImplFile<DefaultVersion>,
    tally: Tally,
}

/// The tree of the text `parse` is the parse of, if lowering it drops no
/// declaration and keeps at least one.
fn whole_tree(parse: &Parse) -> Option<Whole> {
    let root = normalised(parse).ok()?;
    let (tree, tally) = lower_root(&root, parse).ok()?;
    (tally.kept > 0 && tally.dropped.is_empty()).then_some(Whole { root, tree, tally })
}

/// `whole` with the doc comments of `src`, or why they can't be read. `parse`
/// is the parse of `src` that `whole` is the tree of.
///
/// The comments come from F#'s parse of `src`, which is not always under the
/// symbols of `parse`. So a text that has both `///` and a
/// conditional-compilation directive is refused: the two parses could read
/// different comments on the same declaration.
fn whole_with_docs(
    src: &str,
    parse: &Parse,
    whole: &Whole,
) -> Result<ImplFile<DefaultVersion>, &'static str> {
    if src.contains("///") && holds_a_conditional_directive(parse) {
        return Err("the file has a conditional directive");
    }
    with_docs(src, &whole.root, &whole.tree, &whole.tally).map(|read| read.file)
}

fn sweep_file(path: &std::path::Path) -> Outcome {
    let src = match read_corpus_source(path) {
        Ok(src) => src,
        Err(err) if err.is_non_utf8() => return Outcome::Skipped("non-utf8"),
        Err(err) => panic!("{err}"),
    };
    if path.extension().and_then(|e| e.to_str()) == Some("fsi") {
        return Outcome::Skipped("signature file");
    }
    sweep_source(&src)
}

/// A text as a tree with its doc comments, and what lowering it kept.
struct Source {
    tree: ImplFile<DefaultVersion>,
    tally: Tally,
    docs: Docs,
}

/// Reads `src`, an implementation file's text; or gives the round trip's
/// outcome, if that is already settled.
fn read_source(src: &str) -> Result<Source, Outcome> {
    let parse = parse_as_compiled(src);
    let lowered = normalised(&parse).and_then(|root| Ok((lower_root(&root, &parse)?, root)));
    let ((tree, tally), root) = match lowered {
        Ok(lowered) => lowered,
        Err(why) => return Err(Outcome::Skipped(why)),
    };
    let read = match catch_unwind_silent(|| with_docs(src, &root, &tree, &tally)) {
        Ok(read) => read,
        Err(payload) => {
            let why = panic_message(&*payload);
            let why = format!("reading the doc comments panicked: {why}");
            return Err(Outcome::Failed(why));
        }
    };
    let mut docs = Docs::default();
    let read = match read {
        Ok(read) => read,
        Err(why) => {
            docs.unread = Some(why);
            return Ok(Source { tree, tally, docs });
        }
    };
    let tree = read.file;
    docs.kept = read.kept;
    for why in read.lost {
        *docs.lost.entry(why).or_default() += 1;
    }
    Ok(Source { tree, tally, docs })
}

/// What the round trip makes of `src`, an implementation file's text.
fn sweep_source(src: &str) -> Outcome {
    let Source { tree, tally, docs } = match read_source(src) {
        Ok(source) => source,
        Err(outcome) => return outcome,
    };
    for printed in [
        print_impl_file(&tree),
        print_impl_file_with_every_break(&tree),
    ] {
        match catch_unwind_silent(|| check_printed(&printed, &tree)) {
            Ok(Ok(())) => {}
            // fcs-dump could not grade the text; `parser_corpus_diff` buckets the
            // same files' sources the same way.
            Ok(Err(CheckFailure::FcsError(_))) => return Outcome::Skipped("fcs-error"),
            Ok(Err(why)) => {
                return Outcome::Failed(format!("{why}\n--- printed ---\n{printed}--- end ---"));
            }
            Err(payload) => {
                return Outcome::Failed(format!(
                    "the check panicked: {}",
                    panic_message(&*payload)
                ));
            }
        }
    }
    Outcome::RoundTripped {
        kept: tally.kept,
        dropped: tally.dropped,
        docs,
    }
}

/// What the round-trip sweep finds of a corpus each of whose trees
/// round-trips.
struct RoundTrips {
    /// Each file, by its corpus-relative path, with its manifest line's value.
    files: Vec<(String, String)>,
    /// The number of declarations dropped for each reason.
    census: BTreeMap<&'static str, usize>,
}

/// Lower, print and read back each of `files`, which lie under `root`, and
/// report what was kept and dropped. Panics if there is no file, if no
/// declaration is kept, or if a tree does not round-trip.
fn round_trips(root: &Path, mut files: Vec<PathBuf>) -> RoundTrips {
    assert!(!files.is_empty(), "no F# files to sweep under {root:?}");
    sort_by_corpus_key(root, &mut files);

    let outcomes = par_map(files.len(), |i| sweep_file(&files[i]));

    let mut entries = Vec::new();
    let mut failures = Vec::new();
    let mut census: BTreeMap<&'static str, usize> = BTreeMap::new();
    let (mut kept_total, mut dropped_total) = (0, 0);
    let mut docs_census: BTreeMap<&str, usize> = BTreeMap::new();
    let mut docs_total = 0;
    for (path, outcome) in files.iter().zip(outcomes) {
        let key = corpus_relative(root, path);
        let verdict = match outcome {
            Outcome::Skipped(why) => why.to_owned(),
            Outcome::RoundTripped {
                kept,
                dropped,
                docs,
            } => {
                kept_total += kept;
                dropped_total += dropped.len();
                for Decline(why) in &dropped {
                    *census.entry(why).or_default() += 1;
                }
                docs_total += docs.kept;
                for (why, n) in &docs.lost {
                    *docs_census.entry(why).or_default() += n;
                }
                format!("kept={kept} dropped={}{docs}", dropped.len())
            }
            Outcome::Failed(why) => {
                failures.push(format!("{key}: {why}"));
                continue;
            }
        };
        entries.push((key, verdict));
    }

    let mut ranked: Vec<_> = census.iter().collect();
    ranked.sort_by(|a, b| b.1.cmp(a.1).then(a.0.cmp(b.0)));
    eprintln!(
        "{} files | {kept_total} declarations printed and round-tripped | {dropped_total} dropped",
        files.len()
    );
    eprintln!("dropped declarations by reason:");
    for (why, n) in &ranked {
        eprintln!("  {n:>6}  {why}");
    }

    eprintln!("{docs_total} doc comments kept");
    eprintln!("doc comments lost, by reason:");
    for (why, n) in &docs_census {
        eprintln!("  {n:>6}  {why}");
    }

    assert!(
        failures.is_empty(),
        "{} corpus trees did not round-trip:\n{}",
        failures.len(),
        failures
            .iter()
            .take(5)
            .map(String::as_str)
            .collect::<Vec<_>>()
            .join("\n\n")
    );
    assert!(kept_total > 0, "no declaration under {root:?} was printed");
    RoundTrips {
        files: entries,
        census,
    }
}

/// Hold `entries` to the manifest `name`.
fn check_entries(name: &str, entries: impl IntoIterator<Item = (String, String)>) {
    let manifest = Manifest::from_keyed(entries).unwrap_or_else(|e| panic!("manifest entry: {e}"));
    check_manifest(
        name,
        &manifest,
        &regenerate_ignored("print_roundtrip::corpus"),
    );
}

/// The F# files under `root`.
fn corpus_files(root: &Path) -> Vec<PathBuf> {
    collect_fsharp_corpus_files(root)
        .unwrap_or_else(|err| panic!("walk F# corpus under {}: {err}", root.display()))
}

#[test]
#[ignore = "full-corpus print round trip (~30 s); run with --ignored under nix develop"]
fn every_corpus_tree_round_trips() {
    let root = corpus_root();
    let found = round_trips(&root, corpus_files(&root));
    check_entries("print_roundtrip_corpus", found.files);
}

/// Whether Myriad wrote the file at `path`, by the comment it opens each file
/// it writes with. No name says so: most are `Generated….fs`, and one is
/// `ListCata.fs`.
fn is_generated(path: &Path) -> bool {
    read_corpus_source(path)
        .unwrap_or_else(|err| panic!("{err}"))
        .contains("This code was generated by myriad.")
}

#[test]
#[ignore = "print round trip of Myriad's generated files; run with --ignored under nix develop"]
fn every_generated_tree_round_trips() {
    let root = myriad_corpus_root();
    let mut files = corpus_files(&root);
    files.retain(|path| is_generated(path));
    let found = round_trips(&root, files);
    check_entries("print_roundtrip_myriad", found.files);
    let census = found.census.into_iter();
    check_entries(
        "print_census_myriad",
        census.map(|(why, n)| (why.to_owned(), n.to_string())),
    );
}

/// Each doc comment stays on its own declaration, whatever is dropped around
/// it, or is counted as lost for a reason. Each row is a text, what the manifest
/// would say about its doc comments, and the documentation that F# gives to the
/// symbols that its printing defines.
#[test]
fn a_doc_comment_is_kept_or_lost_for_a_reason() {
    type Documented<'a> = &'a [(&'a str, &'a [&'a str])];
    let table: &[(&str, &str, Documented)] = &[
        ("let x = 1 // plain\n", "", &[]),
        (
            "/// on M\nmodule M\n/// on x\n///\n///   more\nlet x = 1\n",
            " docs=2",
            &[("M", &[" on M"]), ("x", &[" on x", "", "   more"])],
        ),
        (
            "module M\n/// <summary>on x</summary>\nlet x = 1\n",
            " docs=1",
            &[("x", &[" <summary>on x</summary>"])],
        ),
        // Dropped declarations, with comments and without.
        (
            "module M\n/// one\nopen type System.Math\n/// two\nlet inline private a () = 2\n\
             /// gone\ntype C () = class end\n/// three\nlet b = 3\n",
            " docs=2 docs lost: 1 in a dropped declaration",
            &[("a", &[" two"]), ("b", &[" three"])],
        ),
        (
            "module M\n/// on N\nmodule N =\n  /// gone\n  type C () = class end\n  \
             /// on x\n  let x = 1\n/// on O\nmodule O =\n  let y = 2\n",
            " docs=3 docs lost: 1 in a dropped declaration",
            &[("N", &[" on N"]), ("x", &[" on x"]), ("O", &[" on O"])],
        ),
        (
            "namespace A\n/// gone\nlet x = 1\n/// on T\ntype T = { X : int }\n\
             namespace B\n/// on U\ntype U = { Y : int }\n",
            " docs=2 docs lost: 1 in a dropped declaration",
            &[("T", &[" on T"]), ("U", &[" on U"])],
        ),
        // F# puts neither of these on a declaration.
        ("module M\n//// four\nlet x = 1\n", "", &[]),
        ("module M\nlet x =\n  /// nothing\n  1\n", "", &[]),
        // Every way of asking F# about a file has to define the same symbols.
        (
            "module M\n#if COMPILED\n/// yes\n#else\n/// no\n#endif\nlet x = 1\n",
            " docs=1",
            &[("x", &[" yes"])],
        ),
        (
            "module M\n#if EDITING\n/// yes\n#else\n/// no\n#endif\nlet x = 1\n",
            " docs=1",
            &[("x", &[" yes"])],
        ),
        (
            "module M\n#if INTERACTIVE\n/// yes\n#else\n/// no\n#endif\nlet x = 1\n",
            " docs=1",
            &[("x", &[" no"])],
        ),
        (
            "module M\n/// on f\nlet f () =\n  /// local\n  let y = 1\n  y\n",
            " docs=2",
            &[("f", &[" on f"]), ("y", &[" local"])],
        ),
        (
            "module M\nlet f =\n  async {\n    /// local\n    use a = new System.IO.MemoryStream()\n    \
             return a.Length\n  }\n",
            // F# doesn't show this one.
            " docs=1",
            &[],
        ),
        (
            "module M\nlet f =\n  fun a ->\n    fun b ->\n      /// local\n      let y = a + b\n      y\n",
            " docs=1",
            &[("y", &[" local"])],
        ),
        (
            "module M\n/// on U\ntype U =\n  | A of\n      /// field\n      q : int\n",
            " docs=2",
            &[("U", &[" on U"]), ("q", &[" field"])],
        ),
        (
            "module M\n/// on E\nexception E of\n  /// field\n  q : int\n",
            " docs=2",
            &[("E", &[" on E"]), ("q", &[" field"])],
        ),
        (
            "module M\ntype T = { X : int }\n/// extends\ntype T with\n  /// on A\n  \
             static member A = 1\n",
            " docs=1 docs lost: 1 on a type extension (F# ignores it)",
            &[("A", &[" on A"])],
        ),
        (
            "module M\nlet x =\n  [ { new System.IDisposable with\n        /// member\n        \
             member _.Dispose () = () } ]\n",
            " docs=0 docs lost: 1 on a member of an object expression in an expression \
             (F# ignores it)",
            &[],
        ),
        (
            "module M\n///close\nlet x = 1\n/// far\n///close\nlet y = 1\n/// a\n/// \n\
             /// b\nlet z = 1\n",
            " docs=0 docs lost: 3 spacing that the printer can't write",
            &[],
        ),
        (
            "module M\n///\nlet x = 1\n",
            " docs=0 docs lost: 1 only whitespace",
            &[],
        ),
        (
            "module M\n/// \u{1}\nlet x = 1\n",
            " docs=0 docs lost: 1 a character that XML can't represent",
            &[],
        ),
    ];
    let mut wrong = Vec::new();
    for (text, manifest, documented) in table {
        let Ok(source) = read_source(text) else {
            panic!("no tree: {text}");
        };
        match sweep_source(text) {
            Outcome::RoundTripped { docs, .. } if docs.to_string() == *manifest => {}
            Outcome::RoundTripped { docs, .. } => {
                wrong.push(format!("{text}  wanted {manifest:?}, found {docs}"));
            }
            Outcome::Skipped(why) => wrong.push(format!("{text}  skipped: {why}")),
            Outcome::Failed(why) => wrong.push(format!("{text}  {why}")),
        }
        let found = checked_documentation(&print_impl_file(&source.tree));
        let found: Vec<(&str, Vec<&str>)> = found
            .iter()
            .map(|(name, lines)| (name.as_str(), lines.iter().map(String::as_str).collect()))
            .collect();
        let wanted: Vec<_> = documented.iter().map(|(n, ls)| (*n, ls.to_vec())).collect();
        if found != wanted {
            wrong.push(format!("{text}  wanted {wanted:?}, found {found:?}"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// A function's statements are nested in the tree, so this one is nested too deeply for a comment on
/// its `let` ([`super::local_docs`]). The rest of the file still goes through the round trip.
#[test]
fn a_comment_in_a_very_deep_expression_is_lost() {
    let statements = "  ()\n".repeat(1_050);
    let text = format!("/// on f\nlet f () =\n  /// local\n  let x = 1\n{statements}");
    let outcome = crate::common::fcs_record::on_deep_stack(|| sweep_source(&text));
    let Outcome::RoundTripped { kept, docs, .. } = outcome else {
        panic!("it doesn't round-trip");
    };
    let lost = " docs=1 docs lost: 1 in an expression, in a file that is nested too deeply";
    assert_eq!((kept, docs.to_string().as_str()), (1, lost));
}

/// A comment inside an attribute counts too. F# parses these attributes, though
/// its type checker refuses them.
#[test]
fn a_doc_comment_in_an_attribute_is_kept() {
    let attribute = "[<System.Obsolete(\n  /// local\n  let y = \"a\"\n  y)>]";
    let indent = |text: &str| format!("  {}", text.replace('\n', "\n  "));
    let indented = indent(attribute);
    let further = indent(&indented);
    for text in [
        format!("{attribute}\nmodule M\nlet x = 1\n"),
        format!("module M\n{attribute}\nmodule N =\n  let x = 1\n"),
        format!("module M\ntype T =\n{indented}\n  abstract A : int\n"),
        format!("module M\ntype T =\n  abstract A :\n{further}\n    arg : int -> int\n"),
    ] {
        match sweep_source(&text) {
            Outcome::RoundTripped { dropped, docs, .. } => assert_eq!(
                (dropped, docs.to_string().as_str()),
                (vec![], " docs=1"),
                "{text}"
            ),
            Outcome::Skipped(why) => panic!("{text}  skipped: {why}"),
            Outcome::Failed(why) => panic!("{text}  {why}"),
        }
    }
}

/// The census names the construct a type definition is dropped for: each
/// text's one declaration is dropped for the reason beside it, and no two
/// constructs share a reason.
#[test]
fn a_dropped_type_definition_is_counted_under_its_construct() {
    let table: [(&str, &[&str]); 36] = [
        ("type extension: no members", &["type T with\n    end\n"]),
        (
            "type extension: access",
            &["type internal T with\n    member _.A = 1\n"],
        ),
        (
            "type extension: in a group",
            &["type T with\n    member _.A = 1\nand U with\n    member _.A = 1\n"],
        ),
        (
            "type member: static",
            &[
                "type T =\n    static member A = 1\n",
                "type T =\n    abstract A : int\n    static member B = 1\n",
            ],
        ),
        (
            "type member: instance",
            &[
                "type T =\n    member _.A = 1\n",
                "type T =\n    abstract A : int\n    member _.B = 1\n",
            ],
        ),
        (
            "member: inline",
            &["type T =\n    { X : int }\n    static member inline A () = 1\n"],
        ),
        (
            "member: access",
            &["type T =\n    | X\n    static member private A = 1\n"],
        ),
        (
            "member: type parameters",
            &["type T =\n    { X : int }\n    static member A<'a> (x : 'a) = x\n"],
        ),
        (
            "member: named by an operator",
            &["type T =\n    { X : int }\n    static member (+) (a : T, b : T) = a\n"],
        ),
        (
            "type member: override",
            &["type T =\n    { X : int }\n    override _.ToString () = \"\"\n"],
        ),
        (
            "type member: default",
            &["type T =\n    abstract A : int\n    default _.A = 1\n"],
        ),
        (
            "type member: explicit constructor",
            &["type T =\n    new () = { }\n"],
        ),
        (
            "type member: primary constructor",
            &[
                "type T (x : int)\n",
                "type T () =\n    let a = 1\n    member _.A = a\n",
            ],
        ),
        (
            "type parameter constraints",
            &[
                "type T<'a when 'a : null> = { X : 'a }\n",
                "type T<'a when 'a : null> (x : 'a) =\n    member _.A = x\n",
            ],
        ),
        (
            "type member: let",
            &["type T =\n    | X\n    static let a = 1\n"],
        ),
        (
            "type member: use",
            &[
                "type T =\n    use a = f ()\n",
                "type T =\n    use rec a = f ()\n",
            ],
        ),
        (
            "type member: do",
            &["type T =\n    | X\n    static do ignore 1\n"],
        ),
        (
            "type member: val field",
            &["type T =\n    val X : int\n    new () = { X = 1 }\n"],
        ),
        (
            "type member: inherit",
            &["type T =\n    inherit I\n    abstract A : int\n"],
        ),
        (
            "type member: interface implementation",
            &[
                "type T =\n    abstract A : int\n    interface I with\n        member _.A = 1\n",
                "type T with\n    interface I with\n        member _.A = 1\n",
            ],
        ),
        (
            "interface implementation: static member",
            &["type T =\n    { X : int }\n    interface I with\n        static member A = 1\n"],
        ),
        (
            "type member: property with accessors",
            &["type T =\n    abstract A : int\n    member _.B with get () = 1\n"],
        ),
        (
            "type member: auto-property",
            &["type T =\n    { X : int }\n    static member val A = 1\n"],
        ),
        (
            "type member: abstract slot",
            &["type T =\n    { X : int }\n    abstract A : int\n"],
        ),
        ("type: class … end", &["type T = class end\n"]),
        (
            "type: struct … end",
            &["type T =\n    struct\n        val X : int\n    end\n"],
        ),
        (
            "type: interface … end",
            &["type T =\n    interface\n        abstract A : int\n    end\n"],
        ),
        (
            "abstract slot: static",
            &["type T =\n    abstract A : int\n    static abstract B : int -> int\n"],
        ),
        (
            "abstract slot: type parameters",
            &["type T =\n    abstract A<'a> : 'a -> int\n"],
        ),
        (
            "abstract slot: inline",
            &["type T =\n    abstract inline A : int -> int\n"],
        ),
        (
            "abstract slot: a property with groups of parameters",
            &["type T =\n    abstract A : int -> int -> int with get, set\n"],
        ),
        (
            "abstract slot: named by an operator",
            &["type T =\n    abstract (+) : int -> int\n"],
        ),
        (
            "abstract slot: named or attributed result",
            &["type T =\n    abstract A : int -> [<A>] int\n"],
        ),
        (
            "abstract slot: constraints",
            &["type T =\n    abstract A : 'a -> int when 'a : equality\n"],
        ),
        (
            "attribute target",
            &["type T =\n    { X : int\n      [<field: A>]\n      Y : int }\n"],
        ),
        (
            "record spread in a definition",
            &["type T = { X : int; ...U }\n"],
        ),
    ];
    let mut wrong = Vec::new();
    for (reason, texts) in table {
        for text in texts {
            let found = lower_source(text).map(|(_, tally)| (tally.kept, tally.dropped));
            if found != Ok((0, vec![Decline(reason)])) {
                wrong.push(format!("{text}  wanted {reason:?}, found {found:?}"));
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    let reasons: BTreeSet<&str> = table.iter().map(|(reason, _)| *reason).collect();
    assert_eq!(reasons.len(), table.len(), "two constructs share a reason");
}

/// The round trip and F# read the same branch of an `#if`.
#[test]
fn a_file_is_lowered_under_the_symbols_f_sharp_parses_it_with() {
    for symbol in ["COMPILED", "EDITING", "INTERACTIVE", "DEBUG"] {
        let src = format!("#if {symbol}\nlet x = 1\n#else\nlet x = 2\n#endif\n");
        let theirs = normalise_fcs_dump(&fcs_record_at(&src, DefaultVersion::LANGUAGE));
        let theirs = lower_file_strict::<DefaultVersion>(&theirs).expect("one binding");
        let (ours, _) = lower_source(&src).expect("one binding");
        assert_eq!(ours, theirs, "{symbol}");
    }
}

/// What the check-level sweep finds of one `.fs` or `.fsx` file.
struct CheckLevel {
    /// What the file is checked as.
    kind: SourceKind,
    /// Whether the file holds a conditional-compilation directive.
    conditional: bool,
    /// Each symbol asked of the oracle to read the file, with its answer
    /// ([`super::symbols::Reading::asked`]).
    asked: BTreeMap<String, bool>,
    /// Whether the file lowers whole.
    whole: bool,
    /// What the comparison says, if the file is of the population (the module
    /// docs define it). There is no verdict without the file's doc comments,
    /// so an error says why they can't be read.
    graded: Option<Result<Graded, &'static str>>,
}

/// What the check-level comparison says of a file of the population.
struct Graded {
    verdict: Verdict,
    /// How many of the file's branches the reading printed was held to the
    /// oracle on, or how the two readings differ ([`hold_branches`]).
    branches: Result<usize, String>,
}

/// The check-level sweep's findings of the corpus file at `path`, or `None`
/// for a file that is no `.fs` or `.fsx` file in UTF-8.
fn check_level_file(path: &std::path::Path) -> Option<CheckLevel> {
    let extension = path.extension().and_then(|e| e.to_str())?;
    let kind = match extension.to_ascii_lowercase().as_str() {
        "fs" => SourceKind::File,
        "fsx" => SourceKind::Script,
        _ => return None,
    };
    let src = match read_corpus_source(path) {
        Ok(src) => src,
        Err(err) if err.is_non_utf8() => return None,
        Err(err) => panic!("{err}"),
    };
    let reading = read_as_checked(&src, kind);
    let whole = whole_tree(&reading.parse);
    let graded = whole.as_ref().and_then(|whole| {
        let Check::Clean(original) = check(&src, kind) else {
            return None;
        };
        let tree = whole_with_docs(&src, &reading.parse, whole);
        Some(tree.map(|tree| Graded {
            verdict: compare(&original, &check(&print_impl_file(&tree), kind)),
            branches: hold_branches(&src, kind, &reading),
        }))
    });
    Some(CheckLevel {
        kind,
        conditional: holds_a_conditional_directive(&reading.parse),
        asked: reading.asked,
        whole: whole.is_some(),
        graded,
    })
}

/// A file with a conditional-compilation directive is of the population, as
/// a `.fs` file and as a `.fsx` one, whichever branch the oracle takes, and
/// its reading is held to the oracle on each branch: the text of #1586, and
/// its like for a symbol the oracle does not define.
#[test]
fn a_file_with_a_conditional_directive_has_a_check_level_verdict() {
    let directory = tempfile::tempdir().expect("a temporary directory");
    let grade = |name: &str, text: &str| {
        let path = directory.path().join(name);
        std::fs::write(&path, text).expect("write the file");
        let found = check_level_file(&path).expect("a source file");
        let Graded { verdict, branches } = found
            .graded
            .expect("a file of the population")
            .expect("its doc comments are read");
        (found.conditional, verdict.to_string(), branches)
    };
    assert_eq!(
        grade("Plain.fs", "let x = 1\n"),
        (false, "same".to_owned(), Ok(0))
    );
    for (text, branches) in [
        (
            "#if INTERACTIVE\nlet x = 1\n#else\nlet x = \"one\"\n#endif\n",
            2,
        ),
        (
            "#if COMPILED\nlet x = 1\n#else\nlet x = \"one\"\n#endif\n",
            2,
        ),
        ("let x = 1\n#if UNDEFINED\nlet y = 2\n#endif\n", 1),
    ] {
        for name in ["Conditional.fs", "Conditional.fsx"] {
            assert_eq!(
                grade(name, text),
                (true, "same".to_owned(), Ok(branches)),
                "{name}: {text}"
            );
        }
    }
}

/// F#'s parse doesn't read this file under the symbols that its check does, so
/// it could give `x` the other comment. The file has no verdict.
#[test]
fn a_file_with_doc_comments_and_a_directive_is_refused() {
    let directory = tempfile::tempdir().expect("a temporary directory");
    let path = directory.path().join("Both.fs");
    let text = "#if INTERACTIVE\n/// one\n#else\n/// two\n#endif\nlet x = 1\n";
    std::fs::write(&path, text).expect("write the file");
    let found = check_level_file(&path).expect("a source file");
    let refused = Some(Err("the file has a conditional directive"));
    assert_eq!(
        found.graded.map(|graded| graded.map(|_| ())),
        refused,
        "{text}"
    );
}

/// The symbols FCS defines where it checks a corpus file, of those the
/// corpus's directives read: its answers, pinned, so that a file comes to be
/// read on another branch only with a change here.
const ORACLE_DEFINED: [&str; 1] = ["INTERACTIVE"];

#[test]
#[ignore = "full-corpus check-level differential (~1.5 min); run with --ignored under nix develop"]
fn every_clean_whole_file_keeps_its_check_level_verdict() {
    let root = corpus_root();
    let mut files = collect_fsharp_corpus_files(&root)
        .unwrap_or_else(|err| panic!("walk F# corpus under {}: {err}", root.display()));
    sort_by_corpus_key(&root, &mut files);

    let found = par_map(files.len(), |i| check_level_file(&files[i]));

    let mut entries: Vec<(String, String)> = Vec::new();
    let mut misread: Vec<String> = Vec::new();
    let mut without_docs: Vec<String> = Vec::new();
    let mut held = 0;
    for (path, found) in files.iter().zip(&found) {
        let Some(graded) = found.as_ref().and_then(|found| found.graded.as_ref()) else {
            continue;
        };
        let key = corpus_relative(&root, path);
        let Graded { verdict, branches } = match graded {
            Ok(graded) => graded,
            Err(why) => {
                without_docs.push(format!("{key}: {why}"));
                continue;
            }
        };
        match branches {
            Ok(branches) => held += branches,
            Err(why) => misread.push(format!("{key}: {why}")),
        }
        entries.push((key, verdict.to_string()));
    }
    let mut census: BTreeMap<&str, usize> = BTreeMap::new();
    for (_, verdict) in &entries {
        *census.entry(verdict).or_default() += 1;
    }
    let mut ranked: Vec<_> = census.into_iter().collect();
    ranked.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(b.0)));
    eprintln!(
        "{} files | {} lower whole and check with no error",
        files.len(),
        entries.len()
    );
    for (verdict, n) in &ranked {
        eprintln!("  {n:>6}  {verdict}");
    }

    let conditional: Vec<&CheckLevel> = found
        .iter()
        .flatten()
        .filter(|found| found.conditional)
        .collect();
    let whole = conditional.iter().filter(|found| found.whole).count();
    let graded = conditional
        .iter()
        .filter(|found| found.graded.is_some())
        .count();
    let on_a_defined_symbol = conditional
        .iter()
        .filter(|found| found.graded.is_some() && found.asked.values().any(|&defined| defined))
        .count();
    // Each answer of the oracle's, by the kind of file it was asked for.
    let answers: BTreeSet<(SourceKind, &str, bool)> = found
        .iter()
        .flatten()
        .flat_map(|found| {
            found
                .asked
                .iter()
                .map(|(symbol, &defined)| (found.kind, symbol.as_str(), defined))
        })
        .collect();
    let symbols: BTreeSet<&str> = answers.iter().map(|&(_, symbol, _)| symbol).collect();
    let defined: BTreeSet<&str> = answers
        .iter()
        .filter(|&&(_, _, defined)| defined)
        .map(|&(_, symbol, _)| symbol)
        .collect();
    eprintln!(
        "{} files hold a conditional directive | {whole} of them lower whole | {graded} of those \
         check with no error, {on_a_defined_symbol} of them read under a symbol the oracle defines",
        conditional.len()
    );
    eprintln!(
        "the corpus's directives read {} symbols, of which the oracle defines {defined:?} | \
         {} answers taken from it, two checks each the first time the process asks for one | \
         {held} branches held to it, a check each",
        symbols.len(),
        answers.len()
    );
    assert!(
        misread.is_empty(),
        "the oracle does not read {} files as they are lowered:\n{}",
        misread.len(),
        misread.join("\n")
    );
    assert!(
        without_docs.is_empty(),
        "the doc comments of {} files can't be read:\n{}",
        without_docs.len(),
        without_docs.join("\n")
    );
    assert!(
        graded > 0,
        "no file with a conditional directive has a verdict"
    );
    assert!(
        held > 0,
        "no branch of a file with a verdict was held to the oracle"
    );
    assert!(
        defined.iter().eq(&ORACLE_DEFINED),
        "of the symbols the corpus's directives read FCS defines {defined:?}, not {ORACLE_DEFINED:?}"
    );

    let manifest = Manifest::from_keyed(entries).unwrap_or_else(|e| panic!("manifest entry: {e}"));
    check_manifest(
        "print_check_level_corpus",
        &manifest,
        &regenerate_ignored("print_roundtrip::corpus"),
    );
}

/// A file whose comments can't be read is still held to the round trip.
#[test]
fn a_file_whose_comments_cannot_be_read_is_still_printed() {
    let deep = "    ()\n".repeat(2200);
    for (text, wanted) in [
        // F#'s parse is too deep to serialise, but only for a declaration that is dropped.
        (
            format!("module M\nlet x = \"///\"\ntype C () =\n  member _.A () =\n{deep}"),
            (1, 1, " docs not read: fcs-error"),
        ),
        // Only our parser takes this.
        (
            "/// on f\nlet inline f (x : obj) : int = (# \"unbox.any !0\" type (int) x : int #)\n"
                .to_owned(),
            (0, 1, " docs not read: F# parses the file differently"),
        ),
    ] {
        match sweep_source(&text) {
            Outcome::RoundTripped {
                kept,
                dropped,
                docs,
            } => assert_eq!((kept, dropped.len(), docs.to_string().as_str()), wanted),
            Outcome::Skipped(why) => panic!("skipped: {why}"),
            Outcome::Failed(why) => panic!("{why}"),
        }
    }
}

/// The parse alone says which of two declarations of the same name has a comment.
#[test]
fn a_comment_that_moves_is_noticed() {
    let text = |a, b| format!("module M\nmodule A =\n{a}  let x = 1\nmodule B =\n{b}  let x = 1\n");
    let on_a = text("  /// on x\n", "");
    let on_b = text("", "  /// on x\n");
    let Ok(source) = read_source(&on_a) else {
        panic!("no tree");
    };
    assert!(check_printed(&on_a, &source.tree).is_ok());
    assert!(check_printed(&on_b, &source.tree).is_err());
}
