//! Shared helpers for the CST crate's integration tests.
//!
//! The crate has one test binary (`tests/all/main.rs`); this is a `mod`-declared
//! submodule of it, so every case group (`tests/all/corpus.rs`,
//! `tests/all/lexer_diff.rs`, `tests/all/lexfilter_diff/`, …) reaches it as
//! `crate::common`. (A `tests/foo.rs` *outside* `all/` would be compiled as a
//! second test binary, which is the trap `all_case_groups_are_declared` guards.)
//!
//! The *process plumbing* for driving `fcs-dump` lives in the shared
//! `borzoi-oracle-harness` dev-crate ([`BoundedCommand`], [`BatchChild`]),
//! over the process-global spawn lock in `borzoi-spawn`: this module only
//! knows the subcommands and their JSON. The lock has to be the *one* lock in
//! the process — a per-harness copy excludes nothing against the other spawns a
//! test binary makes — and the bounded-wait logic is worth writing once rather
//! than once per oracle.

#![allow(dead_code)] // each importer uses a different subset.

pub mod accessor_coverage;
pub mod corpus_manifest;
pub mod fcs_record;
pub mod normalised_ast;
pub mod oracle;
mod range_audit;
pub mod recovery;
pub mod swallowed;

#[allow(unused_imports)]
pub use range_audit::{assert_ast_ranges_match, assert_sig_ast_ranges_match, ast_ranges_match};

use std::collections::{BTreeSet, HashSet};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use borzoi_cst::language_version::LanguageVersion;
use borzoi_cst::lexer::{LexError, Token};
use borzoi_cst::lexfilter::{FilteredToken, OffsideSeverity, Virtual, filter_collect_swallowed};
use borzoi_cst::parser::{
    FileKind, Parse, ParseOptions, parse, parse_sig, parse_with_options, parse_with_symbols,
};
use borzoi_cst::tokens::lex_full_trivia_at;
use borzoi_oracle_harness::{BatchChild, BoundedCommand};

pub use oracle::Oracle;

/// The sweeps here silence their *expected* panics; the implementation is shared
/// with sema's and the LSP's sweeps, because a hook swap races once a crate's
/// cases share one test binary. See that module for the whole story.
pub use borzoi_oracle_harness::panic_silence::catch_unwind_silent;

/// `f` applied to each of `0..len`, on one worker per core, returned in index
/// order: the corpus sweeps' files are independent, and a serial walk leaves
/// all but one core (and all but one `fcs-dump` child) idle.
///
/// `f` runs on worker threads, so whatever it builds must be `Send` to come
/// back; a rowan tree is not, so a sweep hands it an index and parses there.
/// A panic in `f` is re-raised here with its own payload.
///
/// The workers have the deep stack ([`fcs_record::spawn_deep`]): a corpus
/// file's FCS record, and our own trees over it, may be as deep as fcs-dump
/// emits.
pub fn par_map<T: Send>(len: usize, f: impl Fn(usize) -> T + Sync) -> Vec<T> {
    let workers = std::thread::available_parallelism()
        .map_or(4, |n| n.get())
        .min(len)
        .max(1);
    let next = std::sync::atomic::AtomicUsize::new(0);
    let mut out: Vec<(usize, T)> = std::thread::scope(|scope| {
        let handles: Vec<_> = (0..workers)
            .map(|_| {
                fcs_record::spawn_deep(scope, || {
                    let mut mine = Vec::new();
                    loop {
                        let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        if i >= len {
                            return mine;
                        }
                        mine.push((i, f(i)));
                    }
                })
            })
            .collect();
        handles
            .into_iter()
            .flat_map(|h| h.join().unwrap_or_else(|p| std::panic::resume_unwind(p)))
            .collect()
    });
    out.sort_by_key(|(i, _)| *i);
    assert_eq!(out.len(), len, "every index has a result");
    out.into_iter().map(|(_, t)| t).collect()
}
use serde::Deserialize;
use tempfile::NamedTempFile;

// ============================================================================
// Workspace pathing
// ============================================================================

/// The workspace root, two `..` jumps above the CST crate's `CARGO_MANIFEST_DIR`.
/// `tools/fcs-dump` and `tools/fcs-dump-legacy` live there.
fn workspace_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("crates/ parent")
        .parent()
        .expect("workspace root parent")
        .to_path_buf()
}

// ============================================================================
// fcs-dump invocation
// ============================================================================

/// Run `fcs-dump <subcommand> <source>` and return its stdout as a UTF-8 string.
///
/// Runs the current oracle ([`Oracle::Current`]): `BORZOI_FCS_DUMP` (path to a
/// pre-built framework-dependent binary) when set; otherwise `tools/fcs-dump`,
/// built by [`Oracle::bin`] (sentinel-gated, so the build runs at most once per
/// source change across the whole `cargo test`), and execs the resulting
/// apphost on every call.
///
/// Building then exec-ing the binary directly — rather than `dotnet run` per
/// call — avoids a race: `dotnet run` does an MSBuild incremental-build check on
/// every invocation, mutating `obj/Release/net10.0/*.cache`, so N parallel test
/// threads racing those shared files produce non-deterministic build failures.
/// The hot path here has no shared mutable build state.
///
/// Most callers now go through the batched [`fcs_ast_batch`] &co. instead; this
/// one-shot form remains for [`invoke_fcs_dump_with_defines`] (batch mode can't
/// carry `#if` symbols).
pub fn invoke_fcs_dump(subcommand: &str, source: &Path) -> String {
    invoke_fcs_dump_with_defines(subcommand, source, &[])
}

/// Like [`invoke_fcs_dump`], but passes `defines` as trailing
/// conditional-compilation symbols (`fcs-dump ast <file> SYM…`), so `#if SYM`
/// selects the active branch the caller intends. Only the `ast` subcommand
/// honours them.
/// Build the base `fcs-dump <subcommand>` command, without source arguments,
/// so callers that need to drive stdin/stdout themselves (e.g. the
/// `ast-batch` corpus sweep) can configure the pipes. Honours the same
/// `BORZOI_FCS_DUMP` / build-once strategy as [`invoke_fcs_dump`].
pub fn fcs_dump_command(subcommand: &str) -> Command {
    Oracle::Current.command(subcommand)
}

pub fn invoke_fcs_dump_with_defines(subcommand: &str, source: &Path, defines: &[&str]) -> String {
    let mut cmd = fcs_dump_command(subcommand);
    cmd.arg(source);
    for d in defines {
        cmd.arg(d);
    }

    // Bounded, like the batch children: this is the path `#if`-carrying tests take
    // (batch mode can't pass defines), and it is where a wedged fcs-dump was
    // observed hanging `parser_diff_ifdef` indefinitely.
    let out = BoundedCommand::new(cmd).run_ok(format_args!("fcs-dump {subcommand}"));
    String::from_utf8(out.stdout).expect("fcs-dump stdout is UTF-8")
}

// ============================================================================
// Batched fcs-dump invocation
// ============================================================================
//
// One-shot `invoke_fcs_dump` spawns a fresh `dotnet fcs-dump` process per call,
// paying the ~150-300 ms .NET + FCS startup *every* time — and the per-case
// `parser_diff_*` / `lexfilter_diff` / `lexer_diff` tests make ~1800 such calls
// across the crate. The `*-batch` subcommands (already used by the corpus
// sweep, `parser_corpus_diff.rs`) instead read source paths from stdin and emit
// one JSON line per path, so the startup is paid once per *pool slot* rather
// than once per case. `BatchChild` drives such a child in lock-step: write a
// path, read exactly the one response line it produces — hence [`BatchPool`],
// which holds several so that libtest's threads don't queue behind one.

/// A pool of interchangeable `fcs-dump <subcommand>` children.
///
/// A single child *cannot* serve concurrent callers: requests and responses are
/// matched positionally, so overlapping round-trips would cross their answers.
/// One child therefore serialises every FCS round-trip in the process — which,
/// now that the whole crate's cases live in one test binary (`tests/all/`),
/// means serialising the entire suite behind one .NET process. But the children
/// are stateless with respect to *each other*: `n` of them serve `n` of libtest's
/// threads concurrently, each round-trip holding its own child exclusively.
///
/// Slots spawn lazily and [`request`](Self::request) prefers the lowest idle
/// slot, so the pool converges on roughly as many children as there is real
/// concurrency, rather than eagerly paying `n` .NET startups.
struct BatchPool {
    oracle: Oracle,
    subcommand: &'static str,
    slots: Vec<Mutex<Option<BatchChild>>>,
}

/// Cap on `fcs-dump` children resident in this process *across all pools*.
///
/// Each child is a resident FCS/.NET process holding hundreds of MB, and a
/// child, once spawned, lives until the test binary exits. The budget is
/// process-wide rather than per-pool because the pools do not take turns: the
/// parser diffs drive `ast`, the lex-filter diffs drive `tokens-filtered` and
/// the lexer diffs `tokens-raw`, and libtest interleaves all three — so a
/// per-pool cap of *n* would leave `FCS_POOLS * n` children resident.
///
/// Kept deliberately modest, and overridable with `BORZOI_FCS_CHILDREN`.
/// The gain is steeply diminishing — the children are CPU-hungry, so a handful
/// already saturates the cores — while the cost is not: a dev box often has
/// sibling worktrees running their own suites, and a pool sized to *this*
/// process's core count is antisocial about a machine it doesn't own. The
/// default allows two children per pool; the legacy oracle's pools spawn only
/// for requests below the support floor, so most runs hold six.
///
/// The budget is divided evenly among the [`FCS_POOLS`] pools, so it is clamped
/// *up* to that many: the pools serve different `fcs-dump` subcommands and are
/// not interchangeable, so each needs at least one child to make progress at all,
/// and a budget of 1 is simply not satisfiable. Clamping is the honest response —
/// the alternative, rounding each pool's share up to 1, would quietly hold
/// `FCS_POOLS` children while claiming to honour a budget of one.
fn requested_fcs_children() -> usize {
    std::env::var("BORZOI_FCS_CHILDREN")
        .ok()
        .and_then(|s| s.parse::<usize>().ok())
        .filter(|n| *n > 0)
        .unwrap_or(2 * FCS_POOLS)
}

/// The budget actually in force: `requested`, raised to one child per pool.
pub fn effective_fcs_children(requested: usize) -> usize {
    requested.max(FCS_POOLS)
}

/// How many children one pool may hold, given a `requested` process-wide budget.
///
/// Pure and public so `oracle_pool.rs` can search the whole input range for a
/// setting that overruns the budget — integer division makes that easy to get
/// subtly wrong, and the failure (more resident .NET processes than asked for)
/// is invisible until a runner is OOM-killed.
pub fn fcs_slots_per_pool(requested: usize) -> usize {
    effective_fcs_children(requested) / FCS_POOLS
}

/// The number of [`BatchPool`]s in this process: the current oracle's `ast`,
/// parser-stream, raw-token and `file-batch` pools, and the legacy oracle's
/// `ast`, parser-stream and `file-batch` pools. The child budget is split
/// evenly between them. Asserted in [`BatchPool::new`], so adding a pool
/// without updating this fails loudly rather than quietly overrunning the
/// budget.
const FCS_POOLS: usize = 7;

impl BatchPool {
    /// Size the pool to libtest's own default thread count, capped at this pool's
    /// share of the process-wide [`requested_fcs_children`] budget.
    fn new(oracle: Oracle, subcommand: &'static str) -> Self {
        static LIVE_POOLS: AtomicUsize = AtomicUsize::new(0);
        let nth = LIVE_POOLS.fetch_add(1, Ordering::Relaxed) + 1;
        assert!(
            nth <= FCS_POOLS,
            "{nth} fcs-dump pools but FCS_POOLS is {FCS_POOLS}: raise it (and the \
             child budget), or the budget silently overruns"
        );

        let share = fcs_slots_per_pool(requested_fcs_children());
        let n = std::thread::available_parallelism().map_or(4, |n| n.get());
        Self {
            oracle,
            subcommand,
            slots: (0..n.min(share)).map(|_| Mutex::new(None)).collect(),
        }
    }

    /// Ask an idle child about `source`, holding it for the whole round-trip.
    /// Falls back to *blocking* on a round-robin slot when every child is busy,
    /// so a saturated pool queues rather than spawning without bound.
    fn request(&self, source: &Path) -> String {
        self.request_line(&source.display().to_string())
    }

    /// [`Self::request`] with a raw request line, for a subcommand whose line
    /// carries more than the path.
    fn request_line(&self, line: &str) -> String {
        for slot in &self.slots {
            if let Ok(mut guard) = slot.try_lock() {
                return self.round_trip(&mut guard, line);
            }
        }
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let i = NEXT.fetch_add(1, Ordering::Relaxed) % self.slots.len();
        let mut guard = self.slots[i]
            .lock()
            .expect("fcs-dump batch mutex poisoned (a previous request failed)");
        self.round_trip(&mut guard, line)
    }

    /// Spawn this slot's child on first use — bounded and self-healing; see the
    /// harness crate for the wedge/crash recovery it provides — then drive one
    /// lock-step request through it. (The batch payload carries an extra `Path`
    /// field over the one-shot dump; the JSON consumers read by field name and
    /// ignore it.)
    fn round_trip(&self, slot: &mut Option<BatchChild>, line: &str) -> String {
        slot.get_or_insert_with(|| BatchChild::spawn(self.oracle.bin(), &[self.subcommand]))
            .request(line)
    }

    /// Runs `f` with a child of this pool's oracle and subcommand that gives
    /// each request `within` and one attempt, in place of the child of the
    /// pool's last slot: the slot is locked while `f` runs, its own child is
    /// ended first, and it is left empty, to spawn again at its next request.
    /// A slot so accounts for one process at most, and the process-wide
    /// budget ([`requested_fcs_children`]) holds.
    ///
    /// A panic of `f` is carried past the slot's release, so it does not
    /// poison the slot for the pool's other callers.
    fn lend_slot<T>(&self, within: Duration, f: impl FnOnce(&mut BatchChild) -> T) -> T {
        const GRACE: Duration = Duration::from_secs(5);
        let slot = self.slots.last().expect("a pool has a slot");
        let mut held = slot
            .lock()
            .expect("fcs-dump batch mutex poisoned (a previous request failed)");
        if let Some(own) = held.take() {
            own.finish(GRACE);
        }
        let (bin, subcommand) = (self.oracle.bin(), self.subcommand);
        let mut child = BatchChild::with_factory(
            Box::new(move || {
                let mut command = Command::new(&bin);
                command.arg(subcommand);
                command
            }),
            "fcs-dump, a bounded child in a pool's slot",
            within,
            1,
        );
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| f(&mut child)));
        child.finish(GRACE);
        drop(held);
        result.unwrap_or_else(|panic| std::panic::resume_unwind(panic))
    }
}

/// Run `source` through the shared `ast-batch` pool and return its JSONL line.
/// Drop-in for one-shot `invoke_fcs_dump("ast", source)`, but amortising the
/// process startup across the whole test binary. Batch mode keeps
/// `ConditionalDefines` empty, so callers that need `#if` symbols must stay on
/// [`invoke_fcs_dump_with_defines`].
pub fn fcs_ast_batch(source: &Path) -> String {
    ast_pool(Oracle::Current).request(source)
}

/// `oracle`'s `ast-batch` pool.
fn ast_pool(oracle: Oracle) -> &'static BatchPool {
    static CURRENT: OnceLock<BatchPool> = OnceLock::new();
    static LEGACY: OnceLock<BatchPool> = OnceLock::new();
    match oracle {
        Oracle::Current => &CURRENT,
        Oracle::Legacy => &LEGACY,
    }
    .get_or_init(|| BatchPool::new(oracle, "ast-batch"))
}

/// Run `source` through the shared `tokens-lexfilter-internal-batch` pool: the
/// parser-facing stream including the tokens FCS's public tokenizer drops
/// (block ends). Read it with [`parse_fcs_parser_stream`].
pub fn fcs_tokens_parser_stream_batch(source: &Path) -> String {
    parser_stream_pool(Oracle::Current).request(source)
}

/// [`fcs_tokens_parser_stream_batch`] at the `<LangVersion>` `lang_text` (a
/// token FCS reads, such as `4.6` or `preview`), which the request line
/// carries after a tab. The oracle is the one that grades `lang_text`
/// ([`Oracle::for_lang_text`]).
pub fn fcs_tokens_parser_stream_batch_at(source: &Path, lang_text: &str) -> String {
    parser_stream_pool(Oracle::for_lang_text(lang_text))
        .request_line(&format!("{}\t{lang_text}", source.display()))
}

/// The terminals FCS's parser reads for the file at `path`, whose text is
/// `source`, at `<LangVersion>` `lang_text`, by FsYacc's names
/// (`token_to_string`), `*_COMING_SOON` copies included: the shared
/// parser-stream pool's terminals request.
pub fn fcs_terminals_at(
    path: &Path,
    source: &str,
    lang_text: &str,
    symbols: &HashSet<String>,
) -> Vec<NormalisedToken> {
    let mut symbols: Vec<&str> = symbols.iter().map(String::as_str).collect();
    symbols.sort_unstable();
    assert!(
        symbols
            .iter()
            .all(|s| !s.is_empty() && !s.contains([';', '\t'])),
        "a symbol the terminals request cannot carry: {symbols:?}"
    );
    let request = if symbols.is_empty() {
        format!("{}\t{lang_text}\tterminals", path.display())
    } else {
        format!(
            "{}\t{lang_text}\tterminals\t{}",
            path.display(),
            symbols.join(";")
        )
    };
    let json = parser_stream_pool(Oracle::Current).request_line(&request);
    if json.contains("\"Error\"") && !json.contains("\"Tokens\"") {
        panic!(
            "fcs-dump has no terminal stream for {}: {json}",
            path.display()
        );
    }
    parse_fcs_dump(&json, source)
}

/// The conditional-compilation symbols FCS's `ParseFile`, and so the
/// `ast-batch` oracle, defines for the file at `path`: `INTERACTIVE` and
/// `EDITING` for a `.fsx` script, `COMPILED` and `EDITING` otherwise. A
/// stream graded against that oracle's tree or verdict is built under them.
pub fn fcs_parse_symbols(path: &Path) -> HashSet<String> {
    let script = path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("fsx"));
    let kind = if script { "INTERACTIVE" } else { "COMPILED" };
    [kind, "EDITING"].map(String::from).into()
}

/// Where the terminal stream FCS's parser reads for `source` at the default
/// language version, with `symbols` defined, first differs from the one
/// [`borzoi_cst::parser::fsyacc::terminals::terminals`] rebuilds from ours, by
/// name or by span, `*_COMING_SOON` and `*_IS_HERE` copies included:
/// `terminal@<i> ours <name> <start>..<end> fcs <name> <start>..<end>`
/// (`<end>` past a stream's last terminal), or `None` when the two are equal.
#[cfg(feature = "fsyacc-terminals")]
pub fn terminal_divergence(source: &str, symbols: &HashSet<String>) -> Option<String> {
    terminal_divergence_at(source, symbols).map(|(how, _)| how)
}

/// [`terminal_divergence`], with where the streams part as the index in our
/// filtered stream of the token our terminal there comes from
/// ([`borzoi_cst::parser::fsyacc::terminals::Terminal::filtered_index`]).
#[cfg(feature = "fsyacc-terminals")]
pub fn terminal_divergence_at(source: &str, symbols: &HashSet<String>) -> Option<(String, usize)> {
    let mut tmp = NamedTempFile::with_suffix(".fs").expect("create temp .fs file");
    tmp.write_all(source.as_bytes()).expect("write source");
    let lang = LanguageVersion::DEFAULT;
    let fcs = fcs_terminals_at(tmp.path(), source, &lang.to_string(), symbols);
    let ours = borzoi_cst::parser::fsyacc::terminals::terminals(source, symbols, lang);
    let at = ours
        .iter()
        .zip(&fcs)
        .position(|(o, f)| o.name != f.kind || o.span != (f.start..f.end));
    let at = match at {
        Some(at) => at,
        None if ours.len() == fcs.len() => return None,
        None => ours.len().min(fcs.len()),
    };
    let ours_here = ours
        .get(at)
        .map_or("<end>".to_string(), |t| format!("{} {:?}", t.name, t.span));
    let fcs_here = fcs.get(at).map_or("<end>".to_string(), |t| {
        format!("{} {:?}", t.kind, t.start..t.end)
    });
    // Where the two part, as the index in our filtered stream of the token
    // our terminal there comes from (the stream's length past our last one),
    // which lines up with `filtered_stream_divergence_index`.
    let ours_start = ours.get(at).or(ours.last()).map_or(0, |t| t.filtered_index);
    Some((
        format!("terminal@{at} ours {ours_here} fcs {fcs_here}"),
        ours_start,
    ))
}

/// [`fcs_ast_batch`] at the `<LangVersion>` `lang_text`, which the request
/// line carries after a tab. The oracle is the one that grades `lang_text`
/// ([`Oracle::for_lang_text`]); a legacy record is returned in the current
/// shapes ([`oracle::upgrade_legacy_record`]).
pub fn fcs_ast_batch_at(source: &Path, lang_text: &str) -> String {
    let oracle = Oracle::for_lang_text(lang_text);
    let json = ast_pool(oracle).request_line(&format!("{}\t{lang_text}", source.display()));
    match oracle {
        Oracle::Current => json,
        Oracle::Legacy => oracle::upgrade_legacy_record(&json),
    }
}

/// FCS's type-check diagnostics of `source` at the `<LangVersion>`
/// `lang_text`: the `file-batch` oracle's `check-diagnostics` record, from
/// the oracle that grades `lang_text` ([`Oracle::for_lang_text`]). The file
/// is checked as a script with the framework references of the runtime the
/// oracle runs on, so it may use the BCL and FSharp.Core.
pub fn fcs_check_diagnostics_at(source: &Path, lang_text: &str) -> String {
    let oracle = Oracle::for_lang_text(lang_text);
    let request = serde_json::json!({
        "kind": "check-diagnostics",
        "path": source.display().to_string(),
        "refs": [],
        "langversion": lang_text,
    });
    file_batch_pool(oracle).request_line(&request.to_string())
}

/// One check of `source` by FCS at the default language version, in the
/// currencies that hold no position: the current oracle's `file-batch`
/// `check-currencies` record. The file is checked as
/// [`fcs_check_diagnostics_at`] checks it.
pub fn fcs_check_currencies(source: &Path) -> String {
    file_batch_pool(Oracle::Current).request_line(&file_batch_request("check-currencies", source))
}

/// The `file-batch` request line for the kind `kind` of `source` at the
/// default language version, with no reference.
pub fn file_batch_request(kind: &str, source: &Path) -> String {
    serde_json::json!({
        "kind": kind,
        "path": source.display().to_string(),
        "refs": [],
        "langversion": LanguageVersion::DEFAULT.to_string(),
    })
    .to_string()
}

/// Runs `f` with a resident `file-batch` child of the current oracle that
/// gives each request `within` and one attempt, for a caller that must learn
/// soon that a request has no answer: a pool's child waits out the run's
/// whole child bound, twice. The child stands in a slot of the oracle's
/// `file-batch` pool ([`BatchPool::lend_slot`]), so `f` must not ask that
/// pool, which may have no other slot.
pub fn with_bounded_file_batch_child<T>(
    within: Duration,
    f: impl FnOnce(&mut BatchChild) -> T,
) -> T {
    file_batch_pool(Oracle::Current).lend_slot(within, f)
}

/// `oracle`'s `file-batch` pool.
fn file_batch_pool(oracle: Oracle) -> &'static BatchPool {
    static CURRENT: OnceLock<BatchPool> = OnceLock::new();
    static LEGACY: OnceLock<BatchPool> = OnceLock::new();
    match oracle {
        Oracle::Current => &CURRENT,
        Oracle::Legacy => &LEGACY,
    }
    .get_or_init(|| BatchPool::new(oracle, "file-batch"))
}

/// `oracle`'s `tokens-lexfilter-internal-batch` pool.
fn parser_stream_pool(oracle: Oracle) -> &'static BatchPool {
    static CURRENT: OnceLock<BatchPool> = OnceLock::new();
    static LEGACY: OnceLock<BatchPool> = OnceLock::new();
    match oracle {
        Oracle::Current => &CURRENT,
        Oracle::Legacy => &LEGACY,
    }
    .get_or_init(|| BatchPool::new(oracle, "tokens-lexfilter-internal-batch"))
}

/// Run `source` through the shared `tokens-raw-batch` pool. Drop-in for
/// one-shot `invoke_fcs_dump("tokens-raw", source)`.
pub fn fcs_tokens_raw_batch(source: &Path) -> String {
    static P: OnceLock<BatchPool> = OnceLock::new();
    P.get_or_init(|| BatchPool::new(Oracle::Current, "tokens-raw-batch"))
        .request(source)
}

/// The current oracle's project directory, `tools/fcs-dump`.
pub fn project_dir() -> PathBuf {
    Oracle::Current.project_dir()
}

/// Root of the F# corpus the differential tests walk, taken from the
/// `BORZOI_CORPUS` environment variable.
///
/// `nix develop` sets this to the pinned `fsharp-src` flake input — a
/// content-addressed checkout of the F# compiler in the Nix store (see
/// `flake.nix`). There is no on-disk fallback; run the corpus tests under
/// `nix develop`, or point `BORZOI_CORPUS` at a local F# checkout.
///
/// Panics if the variable is unset or does not resolve to a directory.
pub fn corpus_root() -> PathBuf {
    corpus_root_in("BORZOI_CORPUS", "fsharp-src")
}

/// Root of the second corpus, WoofWare.Myriad's sources with the files its
/// source generators write: the `myriad-src` flake input, which `nix develop`
/// points `BORZOI_MYRIAD_CORPUS` at.
///
/// Panics if the variable is unset or does not resolve to a directory.
pub fn myriad_corpus_root() -> PathBuf {
    corpus_root_in("BORZOI_MYRIAD_CORPUS", "myriad-src")
}

/// The directory the environment variable `var` names, which `nix develop`
/// sets to the flake input `input`.
fn corpus_root_in(var: &str, input: &str) -> PathBuf {
    let root = match std::env::var_os(var) {
        Some(p) => PathBuf::from(p),
        None => panic!(
            "{var} is not set. Run the corpus tests under `nix develop` (which \
             points it at the pinned `{input}` flake input), or set it to a \
             local checkout."
        ),
    };
    assert!(
        root.is_dir(),
        "F# corpus root {root:?} (from {var}) is not a directory."
    );
    root
}

/// Recursively collect F# source files under `root`.
///
/// The corpus can contain symlinks, so the walk follows symlinked directories
/// but records canonical directory targets to avoid cycles. Symlinked files are
/// included by the link path, matching the path the parser and oracle will read.
pub fn collect_fsharp_corpus_files(root: &Path) -> Result<Vec<PathBuf>, CorpusWalkError> {
    let mut out = Vec::new();
    let mut seen_dirs = HashSet::new();
    collect_fsharp_corpus_files_into(root, &mut out, &mut seen_dirs)?;
    out.sort();
    Ok(out)
}

#[derive(Debug)]
pub enum CorpusWalkError {
    CanonicalizeDir {
        path: PathBuf,
        source: std::io::Error,
    },
    ReadDir {
        path: PathBuf,
        source: std::io::Error,
    },
    ReadEntry {
        path: PathBuf,
        source: std::io::Error,
    },
    FileType {
        path: PathBuf,
        source: std::io::Error,
    },
    Metadata {
        path: PathBuf,
        source: std::io::Error,
    },
}

impl std::fmt::Display for CorpusWalkError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::CanonicalizeDir { path, source } => {
                write!(f, "canonicalize directory {}: {source}", path.display())
            }
            Self::ReadDir { path, source } => {
                write!(f, "read directory {}: {source}", path.display())
            }
            Self::ReadEntry { path, source } => {
                write!(f, "read directory entry in {}: {source}", path.display())
            }
            Self::FileType { path, source } => {
                write!(f, "read file type for {}: {source}", path.display())
            }
            Self::Metadata { path, source } => {
                write!(
                    f,
                    "read symlink target metadata for {}: {source}",
                    path.display()
                )
            }
        }
    }
}

impl std::error::Error for CorpusWalkError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::CanonicalizeDir { source, .. }
            | Self::ReadDir { source, .. }
            | Self::ReadEntry { source, .. }
            | Self::FileType { source, .. }
            | Self::Metadata { source, .. } => Some(source),
        }
    }
}

fn collect_fsharp_corpus_files_into(
    dir: &Path,
    out: &mut Vec<PathBuf>,
    seen_dirs: &mut HashSet<PathBuf>,
) -> Result<(), CorpusWalkError> {
    let canonical = dir
        .canonicalize()
        .map_err(|source| CorpusWalkError::CanonicalizeDir {
            path: dir.to_path_buf(),
            source,
        })?;
    if !seen_dirs.insert(canonical) {
        return Ok(());
    }

    let entries = std::fs::read_dir(dir).map_err(|source| CorpusWalkError::ReadDir {
        path: dir.to_path_buf(),
        source,
    })?;
    for entry in entries {
        let entry = entry.map_err(|source| CorpusWalkError::ReadEntry {
            path: dir.to_path_buf(),
            source,
        })?;
        let path = entry.path();
        let file_type = entry
            .file_type()
            .map_err(|source| CorpusWalkError::FileType {
                path: path.clone(),
                source,
            })?;

        if file_type.is_dir() {
            if is_skipped_corpus_dir(&path) {
                continue;
            }
            collect_fsharp_corpus_files_into(&path, out, seen_dirs)?;
            continue;
        }

        if file_type.is_symlink() {
            let metadata =
                std::fs::metadata(&path).map_err(|source| CorpusWalkError::Metadata {
                    path: path.clone(),
                    source,
                })?;
            if metadata.is_dir() {
                if is_skipped_corpus_dir(&path) {
                    continue;
                }
                collect_fsharp_corpus_files_into(&path, out, seen_dirs)?;
            } else if metadata.is_file() && is_fsharp_source_path(&path) {
                out.push(path);
            }
            continue;
        }

        if file_type.is_file() && is_fsharp_source_path(&path) {
            out.push(path);
        }
    }
    Ok(())
}

fn is_skipped_corpus_dir(path: &Path) -> bool {
    matches!(
        path.file_name().and_then(|s| s.to_str()),
        Some(".git" | "target" | "artifacts" | "bin" | "obj")
    )
}

fn is_fsharp_source_path(path: &Path) -> bool {
    path.extension()
        .and_then(|s| s.to_str())
        .is_some_and(|s| matches!(s.to_ascii_lowercase().as_str(), "fs" | "fsi" | "fsx"))
}

pub fn read_corpus_source(path: &Path) -> Result<String, CorpusSourceReadError> {
    let bytes = std::fs::read(path).map_err(|source| CorpusSourceReadError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    String::from_utf8(bytes).map_err(|source| CorpusSourceReadError::NonUtf8 {
        path: path.to_path_buf(),
        source,
    })
}

#[derive(Debug)]
pub enum CorpusSourceReadError {
    Io {
        path: PathBuf,
        source: std::io::Error,
    },
    NonUtf8 {
        path: PathBuf,
        source: std::string::FromUtf8Error,
    },
}

impl CorpusSourceReadError {
    pub fn is_non_utf8(&self) -> bool {
        matches!(self, Self::NonUtf8 { .. })
    }
}

impl std::fmt::Display for CorpusSourceReadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io { path, source } => {
                write!(f, "read corpus source {}: {source}", path.display())
            }
            Self::NonUtf8 { path, source } => {
                write!(
                    f,
                    "decode corpus source {} as UTF-8: {source}",
                    path.display()
                )
            }
        }
    }
}

impl std::error::Error for CorpusSourceReadError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io { source, .. } => Some(source),
            Self::NonUtf8 { source, .. } => Some(source),
        }
    }
}

// ============================================================================
// Normalised token type — the diff currency
// ============================================================================

/// Each side of the differential diff reduces to a list of these. `kind` is
/// an `FSharpTokenKind` variant name as it appears in FCS's enum (e.g.
/// `"Int32"`, `"OffsideLet"`); `start..end` is a half-open byte range into
/// the source.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NormalisedToken {
    pub kind: String,
    pub start: usize,
    pub end: usize,
}

// ============================================================================
// FCS dump JSON parsing
// ============================================================================

#[derive(Deserialize)]
struct FcsDump {
    #[serde(rename = "Tokens")]
    tokens: Vec<FcsToken>,
}

#[derive(Deserialize)]
struct FcsToken {
    #[serde(rename = "Kind")]
    kind: String,
    #[serde(rename = "Range")]
    range: FcsRange,
}

#[derive(Deserialize)]
struct FcsRange {
    #[serde(rename = "Start")]
    start: FcsPos,
    #[serde(rename = "End")]
    end: FcsPos,
}

#[derive(Deserialize)]
struct FcsPos {
    #[serde(rename = "Line")]
    line: u32,
    #[serde(rename = "Col")]
    col: u32,
}

/// Diagnostics slice of the `fcs-dump ast` payload: the `Diagnostics` array,
/// each entry carrying an `ErrorNumber` and a `Range`. Used by
/// [`assert_asts_match_with_diagnostic`] to pin a recoverable FCS diagnostic
/// (e.g. FS1161 "TABs are not allowed") by error number and byte span.
#[derive(Deserialize)]
struct FcsAstDiagnostics {
    #[serde(rename = "Diagnostics")]
    diagnostics: Vec<FcsAstDiagnostic>,
}

#[derive(Deserialize)]
struct FcsAstParseStatus {
    #[serde(rename = "ParseHadErrors")]
    parse_had_errors: bool,
}

#[derive(Deserialize)]
struct FcsAstDiagnostic {
    #[serde(rename = "ErrorNumber")]
    error_number: i64,
    #[serde(rename = "Message")]
    message: String,
    #[serde(rename = "Range")]
    range: FcsRange,
    /// `"Error"` / `"Warning"` — `FSharpDiagnosticSeverity.ToString()` from
    /// `fcs-dump`. Load-bearing for the offside oracle: the same FS0058 is an
    /// error at F# 8+ and a warning below, so the version-pinned diff must pin
    /// severity, not just span + message.
    #[serde(rename = "Severity")]
    severity: String,
}

/// Whether FCS's parse of an `ast-batch` record had errors, or `None` for a
/// record with no verdict (an `Error` record for a file FCS cannot parse).
pub fn fcs_parse_verdict(json: &str) -> Option<bool> {
    #[derive(Deserialize)]
    struct Status {
        #[serde(rename = "ParseHadErrors")]
        parse_had_errors: Option<bool>,
    }
    serde_json::from_str::<Status>(json)
        .expect("fcs-dump ast parse status shape")
        .parse_had_errors
}

pub fn fcs_parse_had_errors(json: &str) -> bool {
    let dump: FcsAstParseStatus =
        serde_json::from_str(json).expect("fcs-dump ast parse status shape");
    dump.parse_had_errors
}

/// How many of `fcs-dump ast`'s diagnostics are errors.
pub fn fcs_error_count(json: &str) -> usize {
    let dump: FcsAstDiagnostics =
        serde_json::from_str(json).expect("fcs-dump ast diagnostics shape");
    dump.diagnostics
        .iter()
        .filter(|d| d.severity == "Error")
        .count()
}

fn assert_fcs_parse_clean(json: &str, source: &str) {
    assert!(
        !fcs_parse_had_errors(json),
        "expected FCS to parse cleanly for {source:?}, but ParseHadErrors was true",
    );
}

fn assert_fcs_parse_rejected(json: &str, source: &str) {
    assert!(
        fcs_parse_had_errors(json),
        "expected FCS to report parse errors for {source:?}, but ParseHadErrors was false",
    );
}

/// Byte spans of every `fcs-dump ast` diagnostic whose `ErrorNumber` equals
/// `error_number`, in the order FCS reported them. FCS positions are 1-based
/// line / 0-based UTF-16 column, so each end is mapped through [`LineIndex`].
pub fn fcs_diagnostic_spans(
    json: &str,
    source: &str,
    error_number: i64,
) -> Vec<std::ops::Range<usize>> {
    let dump: FcsAstDiagnostics =
        serde_json::from_str(json).expect("fcs-dump ast diagnostics shape");
    let line_index = LineIndex::new(source);
    dump.diagnostics
        .into_iter()
        .filter(|d| d.error_number == error_number)
        .map(|d| {
            line_index.offset(d.range.start.line, d.range.start.col)
                ..line_index.offset(d.range.end.line, d.range.end.col)
        })
        .collect()
}

/// Like [`fcs_diagnostic_spans`], but paired with each diagnostic's full
/// message text — used to pin FS0058 message parity (the limiting-context
/// position FCS embeds) in addition to the span.
pub fn fcs_diagnostics(
    json: &str,
    source: &str,
    error_number: i64,
) -> Vec<(std::ops::Range<usize>, String)> {
    fcs_diagnostics_with_severity(json, source, error_number)
        .into_iter()
        .map(|(span, msg, _severity)| (span, msg))
        .collect()
}

/// Like [`fcs_diagnostics`], but also carries each diagnostic's severity string
/// (`"Error"` / `"Warning"`) — for oracles that must pin the error-vs-warning
/// split, e.g. an FS0058 that flips severity with the language version.
pub fn fcs_diagnostics_with_severity(
    json: &str,
    source: &str,
    error_number: i64,
) -> Vec<(std::ops::Range<usize>, String, String)> {
    let dump: FcsAstDiagnostics =
        serde_json::from_str(json).expect("fcs-dump ast diagnostics shape");
    let line_index = LineIndex::new(source);
    dump.diagnostics
        .into_iter()
        .filter(|d| d.error_number == error_number)
        .map(|d| {
            (
                line_index.offset(d.range.start.line, d.range.start.col)
                    ..line_index.offset(d.range.end.line, d.range.end.col),
                d.message,
                d.severity,
            )
        })
        .collect()
}

/// Every `fcs-dump ast` diagnostic as `(byte span, message, severity)`, in the
/// order FCS reported them — for an oracle that holds a fixture's *whole*
/// diagnostic set to FCS rather than one error number's.
pub fn fcs_all_diagnostics(
    json: &str,
    source: &str,
) -> Vec<(std::ops::Range<usize>, String, String)> {
    let dump: FcsAstDiagnostics =
        serde_json::from_str(json).expect("fcs-dump ast diagnostics shape");
    let line_index = LineIndex::new(source);
    dump.diagnostics
        .into_iter()
        .map(|d| {
            (
                line_index.offset(d.range.start.line, d.range.start.col)
                    ..line_index.offset(d.range.end.line, d.range.end.col),
                d.message,
                d.severity,
            )
        })
        .collect()
}

/// [`parse_fcs_dump`] for a `tokens-lexfilter-internal-batch` record: the
/// stream FCS's parser reads, put in the vocabulary our filter's output is
/// named in.
///
/// FCS's `LexFilter` replaces each `OBLOCKEND` with six `OBLOCKEND_COMING_SOON`
/// and one `OBLOCKEND_IS_HERE` at the same position, so the `_IS_HERE` token
/// is the block end, and is named as one (`OffsideBlockEnd`); the look-ahead
/// copies are dropped. It does the same to the `)`, `}`, `type` and `module`
/// tokens it swallows. Our filter drops those from its stream and records
/// where ([`borzoi_cst::lexfilter::filter_collect_swallowed`]), so their
/// `_IS_HERE` tokens are kept, to be compared with that record put back into
/// our stream ([`swallowed::with_swallowed`]). The stream's `EOF` is dropped.
/// `OAND_BANG` has no public kind; ours is named `OffsideAndBang`.
pub fn parse_fcs_parser_stream(json: &str, source: &str) -> Vec<NormalisedToken> {
    parse_fcs_dump(json, source)
        .into_iter()
        .filter_map(|mut t| {
            let kind = match t.kind.as_str() {
                k if k.ends_with("_COMING_SOON") => return None,
                "OBLOCKEND_IS_HERE" => "OffsideBlockEnd",
                "RPAREN_IS_HERE" | "RBRACE_IS_HERE" | "TYPE_IS_HERE" | "MODULE_IS_HERE" => {
                    return Some(t);
                }
                k if k.ends_with("_IS_HERE") => {
                    panic!("FCS's parser stream holds a {k}, which no swallow of ours stands for")
                }
                "EOF" => return None,
                "OAND_BANG" => "OffsideAndBang",
                _ => return Some(t),
            };
            t.kind = kind.to_string();
            Some(t)
        })
        .collect()
}

pub fn parse_fcs_dump(json: &str, source: &str) -> Vec<NormalisedToken> {
    let dump: FcsDump = serde_json::from_str(json).expect("fcs-dump JSON shape");
    let line_index = LineIndex::new(source);
    dump.tokens
        .into_iter()
        .map(|t| NormalisedToken {
            kind: t.kind,
            start: line_index.offset(t.range.start.line, t.range.start.col),
            end: line_index.offset(t.range.end.line, t.range.end.col),
        })
        .collect()
}

pub use borzoi_oracle_harness::fcs_position::LineIndex;

// ============================================================================
// Rust Token → FCS FSharpTokenKind name mapping (used by both raw &
// filtered diff harnesses — the filtered stream still contains the same
// raw tokens, plus virtual ones)
// ============================================================================

pub fn is_trivia(tok: &Token<'_>) -> bool {
    matches!(
        tok,
        Token::Whitespace | Token::Newline | Token::LineComment | Token::BlockComment
    )
}

pub fn rust_kind_name(tok: &Token<'_>) -> String {
    use Token::*;
    let s = match tok {
        // ---- keywords -------------------------------------------------------
        And => "And",
        As => "As",
        Assert => "Assert",
        Base => "Base",
        Begin => "Begin",
        Class => "Class",
        Do => "Do",
        Done => "Done",
        DownTo => "DownTo",
        Else => "Else",
        End => "End",
        Exception => "Exception",
        False => "False",
        Finally => "Finally",
        For => "For",
        Fun => "Fun",
        Function => "Function",
        If => "If",
        In => "In",
        Inherit => "Inherit",
        Lazy => "Lazy",
        Let => "Let",
        Match => "Match",
        Mod => "InfixMod",
        Module => "Module",
        Mutable => "Mutable",
        New => "New",
        Of => "Of",
        Open => "Open",
        Or => "Or",
        Private => "Private",
        Rec => "Rec",
        Sig => "Sig",
        Struct => "Struct",
        Then => "Then",
        To => "To",
        True => "True",
        Try => "Try",
        Type => "Type",
        Val => "Val",
        When => "When",
        While => "While",
        With => "With",
        Underscore => "Underscore",
        Abstract => "Abstract",
        Const => "Const",
        Default => "Default",
        Delegate => "Delegate",
        Downcast => "Downcast",
        Elif => "Elif",
        Extern => "Extern",
        Fixed => "Fixed",
        Global => "Global",
        Inline => "Inline",
        Interface => "Interface",
        Internal => "Internal",
        Member => "Member",
        Namespace => "Namespace",
        Null => "Null",
        Override => "Override",
        Public => "Public",
        // `return` lexes to `YIELD(false)` (see LexHelpers.fs:352), sharing the
        // Yield kind with `yield`. Likewise `use` shares Let with `let`.
        Return => "Yield",
        Static => "Static",
        Upcast => "Upcast",
        Use => "Let",
        Void => "Void",
        Yield => "Yield",
        DoBang => "DoBang",
        YieldBang => "YieldBang",
        ReturnBang => "YieldBang",
        MatchBang => "MatchBang",
        AndBang => "Binder",
        LetBang => "Binder",
        UseBang => "Binder",
        WhileBang => "WhileBang",

        // ---- identifiers ----------------------------------------------------
        Ident(_) | QuotedIdent(_) => "Identifier",
        KeywordString(_) => "KeywordString",

        // ---- numeric literals ----------------------------------------------
        Int(_) | MalformedNumeric(_) => "Int32",
        XInt(_) => "Int32",
        XIntSuffixed(s) | IntSuffixed(s) => return int_suffix_kind(s).into(),
        BigNum(_) => "BigNumber",
        Decimal(_) => "Decimal",
        Float32(_) | XIEEE32(_) => "Ieee32",
        Float64(_) | XIEEE64(_) => "Ieee64",
        IntDotDot(_) => "Int32DotDot",

        // ---- char & string -------------------------------------------------
        // Byte char literals (`'A'B`) lex.fsl-side become UINT8 (see
        // lex.fsl:526-585), which maps to `FSharpTokenKind.UInt8`
        // (ServiceLexing.fs:1555). Our Rust regex aggregates both forms
        // into `Char`; dispatch on the suffix.
        Char(s) => {
            if s.ends_with("'B") {
                "UInt8"
            } else {
                "Char"
            }
        }
        TripleString | VerbatimString | String => "String",
        // FCS surfaces all four `INTERP_STRING_*` tokens as
        // `FSharpTokenKind.String` (ServiceLexing.fs:1573-1577): the
        // public token API doesn't distinguish bare strings, interp
        // openers, interp parts, or interp ends.
        InterpString(_) => "String",

        // ---- punctuation ---------------------------------------------------
        LParen => "LeftParenthesis",
        RParen => "RightParenthesis",
        LBrack => "LeftBracket",
        RBrack => "RightBracket",
        LBrackBar => "LeftBracketBar",
        BarRBrack => "BarRightBracket",
        LBrackLess => "LeftBracketLess",
        GreaterRBrack => "GreaterRightBracket",
        LBrace => "LeftBrace",
        RBrace => "RightBrace",
        LBraceBar => "LeftBraceBar",
        BarRBrace => "BarRightBrace",
        Comma => "Comma",
        SemiSemi => "SemicolonSemicolon",
        Semi => "Semicolon",
        DotDotHat => "DotDotHat",
        DotDotDot => "DotDotDot",
        DotDot => "DotDot",
        Dot => "Dot",
        ColonColon => "ColonColon",
        ColonQMarkGreater => "ColonQuestionMarkGreater",
        ColonQMark => "ColonQuestionMark",
        ColonGreater => "ColonGreater",
        ColonEquals => "ColonEquals",
        Colon => "Colon",
        RArrow => "RightArrow",
        LArrow => "LeftArrow",
        Equals => "Equals",
        AmpAmp => "AmpersandAmpersand",
        Amp => "Ampersand",
        BarBar => "BarBar",
        Bar => "Bar",
        QMarkQMark => "QuestionMarkQuestionMark",
        QMark => "QuestionMark",
        Hash => "Hash",
        Dollar => "Dollar",
        Tilde => "PrefixOperator",
        // Standalone `'` (e.g. in type parameters `'T`) maps to FCS's
        // `QUOTE`, which `ServiceLexing.fs:1472` collapses into
        // `FSharpTokenKind.RightQuote` (the *same* kind it uses for the
        // closing `@>` of a quotation).
        Quote => "RightQuote",
        LQuote | LQuoteRaw => "LeftQuote",
        RQuote | RQuoteRaw => "RightQuote",
        // Single `<`/`>` (regardless of typar-vs-comparison bool). FCS's
        // public `FSharpTokenKind` flattens both `LESS true`/`LESS false`
        // and `GREATER true`/`GREATER false` to `Less`/`Greater` (the bool
        // is only on the internal LexFilter token type), so this mapping is
        // bool-agnostic.
        Less(_) => "Less",
        Greater(_) => "Greater",
        // Compound tokens: FCS emits them as-is in the raw (pre-LexFilter)
        // stream with dedicated kinds (ServiceLexing.fs:1536-1537); the
        // LexFilter splits them before the parser sees them. Map to the FCS
        // raw kind so the lexer_diff tests agree.
        RQuoteDot | RQuoteRawDot => "RightQuoteDot",
        RQuoteBarRBrace | RQuoteRawBarRBrace => "RQuoteBarRightBrace",
        LParenStarRParen => "LeftParenthesisStarRightParenthesis",
        FunkyOpName(_) => "FunkyOperatorName",

        Op(s) => return op_kind_name(s).into(),

        // ---- trivia --------------------------------------------------------
        // Caller filters these before reaching us; surface the bug if not.
        Whitespace | Newline | LineComment | BlockComment => {
            panic!("trivia token {tok:?} reached rust_kind_name; caller forgot to filter")
        }
    };
    s.into()
}

/// Pick the FCS `FSharpTokenKind` name for an `IntSuffixed`/`XIntSuffixed`
/// token from its trailing suffix (`y`, `uy`, `s`, `us`, `l`, `u`, `ul`, `n`,
/// `un`, `L`, `UL`, `uL`). Mirrors lex.fsl's `integer_size_suffix`.
///
/// `L` collapses to `UInt64` (not `Int64`) to match an apparent upstream bug
/// in ServiceLexing.fs:1556 — `INT64 _ -> FSharpTokenKind.UInt64`. Both signed
/// and unsigned 64-bit literals report the same kind through the public API;
/// the `FSharpTokenKind.Int64` case is effectively unreachable. We mirror the
/// bug so the differential test passes on real FCS output.
fn int_suffix_kind(text: &str) -> &'static str {
    // Longest suffix first to disambiguate `uL` vs `L`.
    const SUFFIXES: &[(&str, &str)] = &[
        ("UL", "UInt64"),
        ("uL", "UInt64"),
        ("ul", "UInt32"),
        ("un", "UNativeInt"),
        ("uy", "UInt8"),
        ("us", "UInt16"),
        ("L", "UInt64"), // FCS bug: INT64 maps to UInt64, see doc above.
        ("n", "NativeInt"),
        ("u", "UInt32"),
        ("l", "Int32"),
        ("s", "Int16"),
        ("y", "Int8"),
    ];
    for (suf, kind) in SUFFIXES {
        if text.ends_with(suf) {
            return kind;
        }
    }
    panic!("int suffix not recognised: {text:?}");
}

/// Map an operator's text to an `FSharpTokenKind` name following lex.fsl's
/// precedence-bucket rules (lines 970-986). `ignored_op_char = . | $ | ?`
/// can prefix the "significant" character.
///
/// Single-character `*`, `-`, `%` and the exact string `%%` are *carve-outs*
/// in lex.fsl: they produce dedicated `STAR` (839), `MINUS` (964),
/// `PERCENT_OP` (960/962) tokens rather than the precedence buckets. The
/// general-operator rules only kick in when these chars have extra op chars
/// attached (`**`, `*=`, `-->`, `%>`, `<=`, `>=` etc.). Single `<`/`>` are
/// also FCS carve-outs (`LESS`/`GREATER`), but on the Rust side they lex as
/// dedicated `Token::Less(bool)`/`Token::Greater(bool)` variants and never
/// reach this function.
///
/// **Total.** The lexer's `Op` regex over-munches `:`- and `.`-led runs into a
/// single token (`::!`, `:^`, `...`) that FCS would split and that has no single
/// kind. Rather than panic — which aborts the corpus sweep and drops the whole
/// file — such inputs return [`UNCLASSIFIED_OP`], a sentinel that can never equal
/// a real `FSharpTokenKind`, so the diff always records them as a divergence.
const UNCLASSIFIED_OP: &str = "<unclassified-op>";

fn op_kind_name(text: &str) -> &'static str {
    // Exact-text carve-outs (no leading ignored_op_chars, no trailing op_chars).
    match text {
        "*" => return "Star",
        "-" => return "Minus",
        "%" | "%%" => return "PercentOperator",
        _ => {}
    }

    // Strip leading purely-ignored op chars (`.`, `?`) to find the
    // bucket-defining character. `$` is NOT stripped: it is both an
    // `ignored_op_char` in FCS lex.fsl *and* an INFIX_COMPARE_OP head, so the
    // lexer classifies `$!` etc. as InfixCompareOperator, not PrefixOperator.
    let bytes = text.as_bytes();
    let mut i = 0;
    while i < bytes.len() && matches!(bytes[i], b'.' | b'?') {
        i += 1;
    }
    // If the whole text is ignored_op_chars, the lexer over-munched a `.`-led
    // run (e.g. `...`, which FCS splits into `DotDot`+`Dot`). No single FCS
    // kind applies — sentinel so the diff records a divergence (see doc above).
    if i >= bytes.len() {
        return UNCLASSIFIED_OP;
    }

    let head = bytes[i];
    // `**` followed by op_chars → INFIX_STAR_STAR_OP. Check 2-char prefix.
    if head == b'*' && bytes.get(i + 1) == Some(&b'*') {
        return "InfixStarStarOperator";
    }
    match head {
        b'*' | b'/' | b'%' => "InfixStarDivideModuloOperator",
        b'+' | b'-' => "PlusMinusOperator",
        b'@' | b'^' => "InfixAtHatOperator",
        b'=' | b'<' | b'$' | b'>' => "InfixCompareOperator",
        b'!' if bytes.get(i + 1) == Some(&b'=') => "InfixCompareOperator",
        b'&' => "InfixAmpersandOperator",
        b'|' => "InfixBarOperator",
        b'!' | b'~' => "PrefixOperator",
        // `:`-led runs the lexer over-munched (e.g. `::!`, `:^`); FCS splits
        // these (`ColonColon`/`Colon` + a following op token), so no single
        // kind applies — sentinel so the diff records a divergence.
        _ => UNCLASSIFIED_OP,
    }
}

// ============================================================================
// FilteredToken → FCS FSharpTokenKind name mapping
// ============================================================================

/// Map a `FilteredToken` to the kind name `parse_fcs_parser_stream` gives
/// FCS's token in the parser stream. Raw tokens delegate to
/// [`rust_kind_name`]; virtuals get the `Offside*` name. A raw `and!` (the
/// filter passes one through when no SeqBlock heads the stack) has no
/// `FSharpTokenKind`, so the oracle prints FCS's token name, `AND_BANG`.
pub fn filtered_kind_name(tok: &FilteredToken<'_>) -> String {
    match tok {
        FilteredToken::Raw(Token::AndBang) => "AND_BANG".into(),
        FilteredToken::Raw(t) => rust_kind_name(t),
        FilteredToken::Virtual(v) => virtual_kind_name(v).into(),
    }
}

fn virtual_kind_name(v: &Virtual) -> &'static str {
    match v {
        Virtual::Let => "OffsideLet",
        Virtual::Binder => "OffsideBinder",
        // `OAND_BANG` has no `FSharpTokenKind`; `parse_fcs_parser_stream`
        // gives FCS's this name.
        Virtual::AndBang => "OffsideAndBang",
        Virtual::BlockBegin => "OffsideBlockBegin",
        Virtual::BlockEnd => "OffsideBlockEnd",
        Virtual::DeclEnd => "OffsideDeclEnd",
        Virtual::BlockSep => "OffsideBlockSep",
        Virtual::Do => "OffsideDo",
        Virtual::DoBang => "OffsideDoBang",
        Virtual::Then => "OffsideThen",
        Virtual::Else => "OffsideElse",
        Virtual::Fun => "OffsideFun",
        Virtual::Function => "OffsideFunction",
        Virtual::Lazy => "OffsideLazy",
        Virtual::Assert => "OffsideAssert",
        Virtual::End => "OffsideEnd",
        Virtual::With => "OffsideWith",
        // FCS surfaces the rewritten `IN`→`JOIN_IN` token as
        // `FSharpTokenKind.JoinIn` (ServiceLexing.fs:1508), whose `ToString()`
        // is `"JoinIn"` — the name the `tokens-filtered` dump emits.
        Virtual::JoinIn => "JoinIn",
        Virtual::InterfaceMember => "OffsideInterfaceMember",
        Virtual::RightBlockEnd => "OffsideRightBlockEnd",
        Virtual::HighPrecedenceTyApp => "HighPrecedenceTypeApp",
        Virtual::HighPrecedenceParenApp => "HighPrecedenceParenthesisApp",
        Virtual::HighPrecedenceBrackApp => "HighPrecedenceBracketApp",
    }
}

// ============================================================================
// Divergence reporting
// ============================================================================

pub fn report_divergence(source: &str, rust: &[NormalisedToken], fcs: &[NormalisedToken]) -> ! {
    report_divergence_at("", source, rust, fcs)
}

/// [`report_divergence`], naming the `context` (e.g. the language version) the
/// two streams were produced under.
pub fn report_divergence_at(
    context: &str,
    source: &str,
    rust: &[NormalisedToken],
    fcs: &[NormalisedToken],
) -> ! {
    let mut msg = String::new();
    if context.is_empty() {
        msg.push_str("token streams diverge.\n\n");
    } else {
        msg.push_str(&format!("token streams diverge at {context}.\n\n"));
    }
    msg.push_str("source:\n");
    for line in source.lines() {
        msg.push_str("  ");
        msg.push_str(line);
        msg.push('\n');
    }
    msg.push('\n');

    let limit = rust.len().max(fcs.len());
    msg.push_str("idx  rust                            fcs\n");
    for i in 0..limit {
        let r = rust.get(i);
        let f = fcs.get(i);
        let same = r == f;
        msg.push_str(&format!(
            "{:>3}{}  {:<30}  {}\n",
            i,
            if same { " " } else { "*" },
            r.map_or("—".into(), fmt_token),
            f.map_or("—".into(), fmt_token),
        ));
    }
    panic!("{msg}");
}

pub fn fmt_token(t: &NormalisedToken) -> String {
    format!("{} [{}..{})", t.kind, t.start, t.end)
}

// ============================================================================
// AST differential assertions
// ============================================================================
//
// Shared by the `parser_diff_*` case groups (split out of the former
// monolithic `tests/parser_diff.rs`). Each writes `source` to a tempfile,
// dumps FCS's `ParsedInput`, normalises both sides, and `assert_eq!`s them.

/// Assert our parser and FCS agree on the normalised AST for `source`, and
/// that our parser reports no errors.
pub fn assert_asts_match(source: &str) {
    assert_asts_match_projecting(source);
}

/// [`assert_asts_match`], returning the normalised AST both sides agreed on,
/// for a caller that asserts a further property of the comparison currency
/// itself.
pub fn assert_asts_match_projecting(source: &str) -> normalised_ast::NormalisedRoot {
    let mut tmp = NamedTempFile::with_suffix(".fs").expect("create tempfile");
    tmp.write_all(source.as_bytes()).expect("write source");
    let path = tmp.path();

    let json = fcs_ast_batch(path);
    assert_fcs_parse_clean(&json, source);
    let fcs = normalised_ast::normalise_fcs_dump(&json);

    let parse = parse(source);
    assert!(
        parse.errors.is_empty(),
        "rust parser produced errors for {source:?}: {:?}",
        parse.errors,
    );
    let rust = normalised_ast::normalise_parse(&parse);

    assert_eq!(
        rust, fcs,
        "AST divergence for source {source:?}\n  rust: {rust:#?}\n  fcs:  {fcs:#?}",
    );
    rust
}

/// Assert our parser and FCS reach the same **verdict** on `source` (both clean
/// or both erroring) and, when both are clean, the same normalised AST.
///
/// Unlike [`assert_asts_match`], the caller does not have to know in advance
/// whether FCS accepts — FCS decides, and we must merely agree. That is what
/// makes it usable as the oracle for a *generated matrix* of sources spanning a
/// grammar production, where hand-classifying every cell is exactly the manual
/// labour the matrix exists to remove: a cell we wrongly reject and a cell we
/// wrongly accept both fail, and so does a cell we accept with the wrong tree.
///
/// Returns `true` if FCS accepted, so a caller can assert coverage (e.g. "this
/// matrix must contain at least one accepted and one rejected cell", pinning
/// that the matrix has not degenerated into all-reject and stopped testing
/// anything).
pub fn assert_parse_verdicts_match(source: &str) -> bool {
    let mut tmp = NamedTempFile::with_suffix(".fs").expect("create tempfile");
    tmp.write_all(source.as_bytes()).expect("write source");
    let json = fcs_ast_batch(tmp.path());
    let parse = parse(source);
    assert_verdicts_match_on(source, &json, &parse)
}

/// [`assert_parse_verdicts_match`], and where both reject, the recovered trees
/// graded as [`recovery::assert_recovered_trees_agree`] grades them (with no
/// floor on the units compared), from one FCS record and one parse of
/// `source`.
pub fn assert_parse_verdicts_and_recovery_match(source: &str) -> bool {
    let mut tmp = NamedTempFile::with_suffix(".fs").expect("create tempfile");
    tmp.write_all(source.as_bytes()).expect("write source");
    let json = fcs_ast_batch(tmp.path());
    let parse = parse(source);
    let fcs_accepts = assert_verdicts_match_on(source, &json, &parse);
    if !fcs_accepts {
        recovery::assert_graded_trees_agree(&parse, &json, source, 0);
    }
    fcs_accepts
}

/// The body of [`assert_parse_verdicts_match`], over FCS's `json` record of
/// `source` and our `parse` of it.
pub fn assert_verdicts_match_on(source: &str, json: &str, parse: &Parse) -> bool {
    let fcs_rejects = fcs_parse_had_errors(json);
    let we_reject = !parse.errors.is_empty();

    assert_eq!(
        we_reject,
        fcs_rejects,
        "parse-verdict divergence for {source:?}: we {}, FCS {}{}",
        if we_reject { "reject" } else { "accept" },
        if fcs_rejects { "rejects" } else { "accepts" },
        if we_reject {
            format!("\n  our errors: {:?}", parse.errors)
        } else {
            String::new()
        },
    );

    // A shared verdict of "reject" says nothing about the tree (FCS's recovery
    // AST is not modelled), so only compare structure when both accepted.
    if !fcs_rejects {
        let fcs = normalised_ast::normalise_fcs_dump(json);
        let rust = normalised_ast::normalise_parse(parse);
        assert_eq!(
            rust, fcs,
            "AST divergence for source {source:?}\n  rust: {rust:#?}\n  fcs:  {fcs:#?}",
        );
    }
    !fcs_rejects
}

/// Run `source` through a *one-shot* `fcs-dump ast` with
/// `BORZOI_FCS_LANGVERSION` set to `lang_text` (a canonical token such as
/// `"7.0"`), so FCS parses at that `<LangVersion>`. The batched child can't carry
/// a per-request version (it reads the env once at spawn), so this pays a fresh
/// process — fine for the handful of version-sensitive fixtures. The oracle is
/// the one that grades `lang_text` ([`Oracle::for_lang_text`]); a legacy record
/// is returned in the current shapes ([`oracle::upgrade_legacy_record`]).
fn fcs_ast_at_langversion(source: &Path, lang_text: &str) -> String {
    Oracle::for_lang_text(lang_text).ast_at(source, lang_text)
}

/// Like [`assert_asts_match`], but parses **both sides at `lang`** (FCS via
/// `BORZOI_FCS_LANGVERSION`, ours via [`parse_with_options`]). For a fixture
/// FCS parses cleanly at `lang` — no *errors*; warnings such as a below-strict
/// FS0058 are allowed — this pins that the modelled tree agrees at that version.
///
/// The load-bearing case is a below-`8.0` offside where FCS **warns but keeps**
/// the pushed context (nesting the following construct) rather than aborting the
/// push (leaving it a sibling): the severity gate and the push decision are the
/// same `strictIndentation` boolean, so the tree — not just the diagnostic —
/// depends on the version. `lang_text` is the canonical token FCS wants (e.g.
/// `"7.0"`); `lang` is the matching [`LanguageVersion`] for our parser.
pub fn assert_asts_match_at_langversion(source: &str, lang: LanguageVersion, lang_text: &str) {
    let mut tmp = NamedTempFile::with_suffix(".fs").expect("create tempfile");
    tmp.write_all(source.as_bytes()).expect("write source");
    let path = tmp.path();

    let json = fcs_ast_at_langversion(path, lang_text);
    assert_fcs_parse_clean(&json, source);
    let fcs = normalised_ast::normalise_fcs_dump(&json);

    let symbols = HashSet::new();
    let parse = parse_with_options(
        source,
        ParseOptions {
            file_kind: FileKind::Impl,
            symbols: &symbols,
            lang,
        },
    );
    assert!(
        parse.errors.is_empty(),
        "rust parser produced errors for {source:?} at {lang:?}: {:?}",
        parse.errors,
    );
    let rust = normalised_ast::normalise_parse(&parse);

    assert_eq!(
        rust, fcs,
        "AST divergence at {lang:?} for source {source:?}\n  rust: {rust:#?}\n  fcs:  {fcs:#?}",
    );
}

/// Like [`assert_asts_match`], but for a `source` FCS still emits an AST for
/// while reporting a *recoverable* diagnostic `FS<error_number>` — e.g. FS1161
/// "TABs are not allowed in F# code", which FCS errors on then treats the tab
/// as ordinary whitespace. Asserts:
///
///  * FCS reports at least one `FS<error_number>` diagnostic (the test would be
///    vacuous otherwise — guards against the fixture drifting to a clean parse);
///  * the normalised ASTs agree (the diagnostic is recoverable, so both sides
///    still produce the same tree);
///  * our parser emits an error at the **same byte span** as each such FCS
///    diagnostic. We don't carry FCS error numbers, so equal spans is the
///    strongest cross-check available — it pins that we flag the same bytes,
///    not merely that we flag *something*.
///
/// This is the diagnostic-comparing counterpart the plain AST diff can't be:
/// `assert_asts_match` only checks our error list is *empty*, so a recoverable
/// FCS error that leaves the tree intact (like FS1161) is otherwise invisible
/// to the differential suite.
pub fn assert_asts_match_with_diagnostic(source: &str, error_number: i64) {
    let mut tmp = NamedTempFile::with_suffix(".fs").expect("create tempfile");
    tmp.write_all(source.as_bytes()).expect("write source");
    let path = tmp.path();

    let json = fcs_ast_batch(path);
    assert_fcs_parse_rejected(&json, source);
    let fcs_spans = fcs_diagnostic_spans(&json, source, error_number);
    assert!(
        !fcs_spans.is_empty(),
        "expected FCS to report FS{error_number} for {source:?}, but it reported none",
    );

    let fcs = normalised_ast::normalise_fcs_dump(&json);
    let parse = parse(source);
    let rust = normalised_ast::normalise_parse(&parse);

    assert_eq!(
        rust, fcs,
        "AST divergence for source {source:?}\n  rust: {rust:#?}\n  fcs:  {fcs:#?}",
    );

    for span in &fcs_spans {
        assert!(
            parse.errors.iter().any(|e| &e.span == span),
            "our parser is missing a diagnostic at byte span {span:?} \
             (FCS reports FS{error_number} there) for {source:?}; our errors: {:?}",
            parse.errors,
        );
    }
}

/// Pin the §A offside FS0058 diagnostics *exactly* against FCS: the **set**
/// of `(byte span, message)` pairs our lex-filter flags as offside must equal
/// the set FCS reports FS0058 at. Unlike
/// [`assert_asts_match_with_diagnostic`] — which only checks our errors
/// *include* each FCS span — this also fails on an **extra** diagnostic FCS
/// doesn't emit, which is the failure mode of an over-eager `is_correct_indent`
/// call site (e.g. a `replaceCtxtIgnoreIndent` ported without the
/// ignore-indent exemption). Comparing the full message additionally pins the
/// limiting-context position FCS embeds ("… started at position (2:5) …"), so
/// a wrong `undentationLimit` position — not just a wrong column — diverges.
///
/// Compares sets, not multisets: FCS can report the same FS0058 twice at one
/// span (strict-refusal + recovery re-push both warn), and the duplication is
/// an emission-count artefact rather than behaviour worth pinning.
///
/// Deliberately does **not** compare trees — the fixtures this targets are
/// syntax errors whose recovery shapes may legitimately diverge. Only
/// meaningful for fixtures where every FCS FS0058 is the §A flavour; other
/// FS0058 flavours (not yet emitted by us) would fail as "missing".
pub fn assert_offside_spans_match(source: &str) {
    let mut tmp = NamedTempFile::with_suffix(".fs").expect("create tempfile");
    tmp.write_all(source.as_bytes()).expect("write source");
    let json = fcs_ast_batch(tmp.path());

    let fcs_diags: std::collections::BTreeSet<(usize, usize, String)> =
        fcs_diagnostics(&json, source, 58)
            .into_iter()
            .map(|(s, msg)| (s.start, s.end, msg))
            .collect();
    assert!(
        !fcs_diags.is_empty(),
        "expected FCS to report FS0058 for {source:?}, but it reported none",
    );

    let parse = parse(source);
    let ours: std::collections::BTreeSet<(usize, usize, String)> = parse
        .errors
        .iter()
        .chain(parse.warnings.iter())
        .filter(|e| e.message.contains("offside of context started at position"))
        .map(|e| (e.span.start, e.span.end, e.message.clone()))
        .collect();

    assert_eq!(
        ours, fcs_diags,
        "offside FS0058 diagnostics diverge for {source:?}\n  ours: {ours:?}\n  fcs:  {fcs_diags:?}\n  all our errors: {:?}",
        parse.errors,
    );
}

/// [`assert_offside_spans_match`] at a pinned language version on **both** sides
/// (FCS via `BORZOI_FCS_LANGVERSION`, ours via [`parse_with_options`]). The
/// FS0058 §A offside set (span + message) must agree at `lang`.
///
/// Unlike [`assert_asts_match_at_langversion`] this does *not* require a clean
/// parse or matching trees — it targets *incomplete* inputs (e.g. `match x
/// with\n`) where both sides also emit unrelated recovery errors (FS0010/FS3107)
/// and the recovery tree may legitimately diverge. It pins only the §A FS0058s,
/// so it is the below-8.0 **warning** counterpart of `assert_offside_spans_match`
/// (below 8.0 the offside FS0058 is a warning, not an error): our warnings are
/// searched alongside our errors, and the version-pinned FCS side reports the
/// same FS0058 as a warning.
pub fn assert_offside_spans_match_at_langversion(
    source: &str,
    lang: LanguageVersion,
    lang_text: &str,
) {
    let mut tmp = NamedTempFile::with_suffix(".fs").expect("create tempfile");
    tmp.write_all(source.as_bytes()).expect("write source");
    let json = fcs_ast_at_langversion(tmp.path(), lang_text);

    // (start, end, severity, message) — severity is load-bearing here: the whole
    // point of the version-pinned oracle is that FS0058 is a *warning* below
    // F# 8, so a bug that reported it as an error must fail this.
    let fcs_diags: std::collections::BTreeSet<(usize, usize, String, String)> =
        fcs_diagnostics_with_severity(&json, source, 58)
            .into_iter()
            .map(|(s, msg, sev)| (s.start, s.end, sev, msg))
            .collect();
    assert!(
        !fcs_diags.is_empty(),
        "expected FCS to report FS0058 for {source:?} at {lang:?}, but it reported none",
    );

    let symbols = HashSet::new();
    let parse = parse_with_options(
        source,
        ParseOptions {
            file_kind: FileKind::Impl,
            symbols: &symbols,
            lang,
        },
    );
    // Tag each of our offside FS0058s with the severity it landed at — an error
    // is in `parse.errors`, a warning in `parse.warnings` — so mislabelling
    // (error vs warning) diverges from FCS's serialized `Severity`.
    let tag = |severity: &'static str| {
        let iter = match severity {
            "Error" => parse.errors.iter(),
            _ => parse.warnings.iter(),
        };
        iter.filter(|e| e.message.contains("offside of context started at position"))
            .map(|e| {
                (
                    e.span.start,
                    e.span.end,
                    severity.to_string(),
                    e.message.clone(),
                )
            })
            .collect::<Vec<_>>()
    };
    let ours: std::collections::BTreeSet<(usize, usize, String, String)> =
        tag("Error").into_iter().chain(tag("Warning")).collect();

    assert_eq!(
        ours, fcs_diags,
        "offside FS0058 diagnostics diverge at {lang:?} for {source:?}\n  ours: {ours:?}\n  fcs:  {fcs_diags:?}\n  all our diags: errors={:?} warnings={:?}",
        parse.errors, parse.warnings,
    );
}

/// Signature-file (`.fsi`) counterpart of [`assert_asts_match`] (phase 10.11).
/// Writes the source to a **`.fsi`** tempfile so `fcs-dump` auto-selects
/// signature parsing (it keys off the extension), and runs our [`parse_sig`]
/// entry. Asserts the normalised `SigFile` ASTs agree and our parser reports no
/// errors.
pub fn assert_sig_asts_match(source: &str) {
    let mut tmp = NamedTempFile::with_suffix(".fsi").expect("create tempfile");
    tmp.write_all(source.as_bytes()).expect("write source");
    let path = tmp.path();

    let json = fcs_ast_batch(path);
    assert_fcs_parse_clean(&json, source);
    let fcs = normalised_ast::normalise_fcs_dump(&json);

    let parse = parse_sig(source);
    assert!(
        parse.errors.is_empty(),
        "rust parser produced errors for sig {source:?}: {:?}",
        parse.errors,
    );
    let rust = normalised_ast::normalise_parse(&parse);

    assert_eq!(
        rust, fcs,
        "sig AST divergence for source {source:?}\n  rust: {rust:#?}\n  fcs:  {fcs:#?}",
    );
}

/// Signature-file counterpart of [`assert_asts_match_allow_errors`] — for `.fsi`
/// inputs FCS treats as a parse error yet still emits an AST for (e.g. the
/// FS0222 decls-before-namespace recovery). Both sides must error and project
/// the same `SigFile` shape.
pub fn assert_sig_asts_match_allow_errors(source: &str) {
    let mut tmp = NamedTempFile::with_suffix(".fsi").expect("create tempfile");
    tmp.write_all(source.as_bytes()).expect("write source");
    let path = tmp.path();

    let json = fcs_ast_batch(path);
    assert_fcs_parse_rejected(&json, source);
    let fcs = normalised_ast::normalise_fcs_dump(&json);

    let parse = parse_sig(source);
    assert!(
        !parse.errors.is_empty(),
        "expected rust parser to emit at least one error for sig {source:?} (FCS does too); got empty",
    );
    let rust = normalised_ast::normalise_parse(&parse);

    assert_eq!(
        rust, fcs,
        "sig AST divergence for source {source:?}\n  rust: {rust:#?}\n  fcs:  {fcs:#?}",
    );
}

/// Signature-file variant for inputs where FCS reports parse errors but our
/// parser is currently clean. This keeps the acceptance gap explicit at the
/// call site while still pinning the recovery AST shape FCS emits.
pub fn assert_sig_asts_match_fcs_rejects_ours_accepts(source: &str) {
    let mut tmp = NamedTempFile::with_suffix(".fsi").expect("create tempfile");
    tmp.write_all(source.as_bytes()).expect("write source");
    let path = tmp.path();

    let json = fcs_ast_batch(path);
    assert_fcs_parse_rejected(&json, source);
    let fcs = normalised_ast::normalise_fcs_dump(&json);

    let parse = parse_sig(source);
    assert!(
        parse.errors.is_empty(),
        "expected rust parser to remain clean for known FCS-rejected sig recovery \
         fixture {source:?}; got {:?}",
        parse.errors,
    );
    let rust = normalised_ast::normalise_parse(&parse);

    assert_eq!(
        rust, fcs,
        "sig AST divergence for source {source:?}\n  rust: {rust:#?}\n  fcs:  {fcs:#?}",
    );
}

/// Like [`assert_asts_match`], but defines `defines` for conditional
/// compilation on both sides: FCS via `fcs-dump ast <file> SYM…`, ours via
/// `parse_with_symbols`. Asserts the active branch the symbols select parses
/// identically.
pub fn assert_asts_match_with_defines(source: &str, defines: &[&str]) {
    let mut tmp = NamedTempFile::with_suffix(".fs").expect("create tempfile");
    tmp.write_all(source.as_bytes()).expect("write source");
    let path = tmp.path();

    let json = invoke_fcs_dump_with_defines("ast", path, defines);
    assert_fcs_parse_clean(&json, source);
    let fcs = normalised_ast::normalise_fcs_dump(&json);

    let symbols: HashSet<String> = defines.iter().map(|s| s.to_string()).collect();
    let parse = parse_with_symbols(source, &symbols);
    assert!(
        parse.errors.is_empty(),
        "rust parser produced errors for {source:?} (defines {defines:?}): {:?}",
        parse.errors,
    );
    let rust = normalised_ast::normalise_parse(&parse);

    assert_eq!(
        rust, fcs,
        "AST divergence for source {source:?} (defines {defines:?})\n  rust: {rust:#?}\n  fcs:  {fcs:#?}",
    );
}

/// Variant of [`assert_asts_match`] for inputs that FCS treats as a parse
/// error *yet still emits an AST for* — e.g. `let f = 1 and g = 2`
/// (FS0576 at the `let`). The harness still asserts AST equivalence
/// against FCS but doesn't require our parser to have an empty error list,
/// since matching FCS's diagnostic behaviour is part of being correct.
/// Diagnostic *messages* are not compared (we don't try to reproduce
/// FCS's exact wording); both sides must simply have a non-empty error
/// list, so this stays a meaningful check rather than a no-op.
pub fn assert_asts_match_allow_errors(source: &str) {
    let mut tmp = NamedTempFile::with_suffix(".fs").expect("create tempfile");
    tmp.write_all(source.as_bytes()).expect("write source");
    let path = tmp.path();

    let json = fcs_ast_batch(path);
    assert_fcs_parse_rejected(&json, source);
    let fcs = normalised_ast::normalise_fcs_dump(&json);

    let parse = parse(source);
    assert!(
        !parse.errors.is_empty(),
        "expected rust parser to emit at least one error for {source:?} (FCS does too); got empty",
    );
    let rust = normalised_ast::normalise_parse(&parse);

    assert_eq!(
        rust, fcs,
        "AST divergence for source {source:?}\n  rust: {rust:#?}\n  fcs:  {fcs:#?}",
    );
}

/// Variant of [`assert_asts_match`] for inputs where FCS reports parse errors
/// but our parser is currently clean. This keeps the acceptance gap explicit at
/// the call site while still pinning the recovery AST shape FCS emits.
pub fn assert_asts_match_fcs_rejects_ours_accepts(source: &str) {
    let mut tmp = NamedTempFile::with_suffix(".fs").expect("create tempfile");
    tmp.write_all(source.as_bytes()).expect("write source");
    let path = tmp.path();

    let json = fcs_ast_batch(path);
    assert_fcs_parse_rejected(&json, source);
    let fcs = normalised_ast::normalise_fcs_dump(&json);

    let parse = parse(source);
    assert!(
        parse.errors.is_empty(),
        "expected rust parser to remain clean for known FCS-rejected recovery \
         fixture {source:?}; got {:?}",
        parse.errors,
    );
    let rust = normalised_ast::normalise_parse(&parse);

    assert_eq!(
        rust, fcs,
        "AST divergence for source {source:?}\n  rust: {rust:#?}\n  fcs:  {fcs:#?}",
    );
}

/// Variant of [`assert_asts_match`] for inputs FCS accepts but our parser
/// currently rejects. This keeps that rejection gap explicit while still
/// checking that the recovered AST shape matches FCS.
pub fn assert_asts_match_fcs_accepts_ours_rejects(source: &str) {
    let mut tmp = NamedTempFile::with_suffix(".fs").expect("create tempfile");
    tmp.write_all(source.as_bytes()).expect("write source");
    let path = tmp.path();

    let json = fcs_ast_batch(path);
    assert_fcs_parse_clean(&json, source);
    let fcs = normalised_ast::normalise_fcs_dump(&json);

    let parse = parse(source);
    assert!(
        !parse.errors.is_empty(),
        "expected rust parser to emit at least one error for known FCS-accepted \
         recovery fixture {source:?}; got empty",
    );
    let rust = normalised_ast::normalise_parse(&parse);

    assert_eq!(
        rust, fcs,
        "AST divergence for source {source:?}\n  rust: {rust:#?}\n  fcs:  {fcs:#?}",
    );
}

// ============================================================================
// Filtered token-stream differential assertion
// ============================================================================
//
// Used by the `lexfilter_diff` case groups. Writes `source` to a tempfile,
// drives `fcs-dump tokens-lexfilter-internal-batch`, runs our
// `lexfilter::filter`, normalises both sides, and diffs them.

/// One representative of every band of language versions across which FCS's
/// lexer and lex-filter make the same `SupportsFeature` decisions, with the
/// `<LangVersion>` token FCS reads for it.
///
/// Each gate is a monotone threshold, so the bands are the intervals between
/// consecutive thresholds, and checking one version per band checks them all.
/// The thresholds (`LanguageFeatures.fs`) are `RelaxWhitespace` (4.7),
/// `RelaxWhitespace2` (6.0), `StrictIndentation` and
/// `ExtendedStringInterpolation` (8.0), `NullnessChecking` (9.0),
/// `ErrorOnInvalidDeclsInTypeDefinitions` (10.0) and `PreprocessorElif` (11.0);
/// `preview` stands for every feature not yet released. A new lexer or
/// lex-filter gate at a version not listed here is invisible to the
/// differential until a band is added for it.
pub const LEXFILTER_VERSION_BANDS: &[(LanguageVersion, &str)] = &[
    (LanguageVersion::V4_6, "4.6"),
    (LanguageVersion::V4_7, "4.7"),
    (LanguageVersion::V6_0, "6.0"),
    (LanguageVersion::V8_0, "8.0"),
    (LanguageVersion::V9_0, "9.0"),
    (LanguageVersion::V10_0, "10.0"),
    (LanguageVersion::V11_0, "11.0"),
    (LanguageVersion::Preview, "preview"),
];

/// Assert our lex-filter output matches the token stream FCS's parser reads
/// for `source`, block ends (`OBLOCKEND`) and `OAND_BANG` included (see
/// [`parse_fcs_parser_stream`]), and with each token our filter drops at the
/// place, in the order and at the span of the `*_IS_HERE` FCS's parser reads
/// for it ([`swallowed::with_swallowed`]), at every [`LEXFILTER_VERSION_BANDS`]
/// version.
/// At each version the lex-filter's offside diagnostics (FS0058: span,
/// severity, message) must also match the FS0058s FCS's parse reports, which
/// is what grades the warning-only version gates (the undentation limits).
///
/// Every fixture runs at every band because a version gate is only exercised
/// by input that reaches it, and which inputs reach which gate is exactly what
/// a hand-picked per-gate fixture list gets wrong.
pub fn assert_filtered_streams_match(source: &str) {
    filtered_streams_match(source, ParserFs0058::None);
}

/// Whether FCS's *parser* (pars.fsy), as opposed to its lex-filter, reports an
/// FS0058 for a fixture. The two report under the same number and message, so
/// the lex-filter differential cannot tell them apart.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ParserFs0058 {
    None,
    /// `classDefnMembersAtLeastOne` (pars.fsy:1855): a member after an
    /// `interface … with` that has no members of its own. Our parser does not
    /// report it.
    EmptyInterfaceThenMember,
}

/// [`assert_filtered_streams_match`] for a fixture where FCS's parser adds an
/// FS0058 of the kind `parser`: the lex-filter's FS0058s must be a subset of
/// FCS's at every band, and FCS must still report one more at some band (so
/// the fixture is revisited once the parser models it).
pub fn assert_filtered_streams_match_with_parser_fs0058(source: &str, parser: ParserFs0058) {
    assert!(parser != ParserFs0058::None);
    filtered_streams_match(source, parser);
}

/// [`assert_filtered_streams_match`] at the bands at or above
/// [`oracle::ORACLE_SUPPORT_FLOOR`] only, for a fixture whose stream depends on
/// lex-filter or lexer behaviour the current compiler changed with no gate
/// (the closing `>` of a type application continuing a sequence block, say).
/// We follow that behaviour at every version, so below the floor our stream
/// is the legacy compiler's gates over the current compiler's ungated
/// filtering, which no compiler ever produced and no oracle grades (the
/// unclaimed residue of `docs/ast-versioning-plan.md`, D12). The fixture must
/// still diverge from the legacy oracle at some band below the floor, so one
/// that no longer needs the exemption is moved back to
/// [`assert_filtered_streams_match`].
pub fn assert_filtered_streams_match_from_floor(source: &str) {
    let mut tmp = NamedTempFile::with_suffix(".fs").expect("create temp .fs file");
    tmp.write_all(source.as_bytes()).expect("write source");
    let mut legacy_diverges = false;
    for &(lang, lang_text) in LEXFILTER_VERSION_BANDS {
        let (rust, fcs) = filtered_streams_at(tmp.path(), source, lang, lang_text);
        if lang < oracle::ORACLE_SUPPORT_FLOOR {
            legacy_diverges |= rust != fcs;
            continue;
        }
        if rust.0 != fcs.0 {
            report_divergence_at(
                &format!("<LangVersion> {lang_text}"),
                source,
                &rust.0,
                &fcs.0,
            );
        }
        assert_eq!(
            rust.1, fcs.1,
            "FS0058 diagnostics diverge at <LangVersion> {lang_text} for {source:?}",
        );
    }
    assert!(
        legacy_diverges,
        "{source:?} matches the legacy oracle at every band below the support floor: use \
         assert_filtered_streams_match",
    );
}

/// Offside diagnostics as `(start, end, severity, message)`, the shape both
/// sides of the lex-filter differential compare in.
type Offside = BTreeSet<(usize, usize, String, String)>;

/// One side's lex-filter stream and FS0058s, normalised for comparison.
type FilteredStream = (Vec<NormalisedToken>, Offside);

/// Our lex-filter's stream and FS0058s for `source` at `lang`, and FCS's at
/// `lang_text`, normalised for comparison.
fn filtered_streams_at(
    path: &Path,
    source: &str,
    lang: LanguageVersion,
    lang_text: &str,
) -> (
    (Vec<NormalisedToken>, Offside),
    (Vec<NormalisedToken>, Offside),
) {
    let (ours, fcs, _) = filtered_streams_with_origins(path, source, lang, lang_text);
    (ours, fcs)
}

/// [`filtered_streams_at`], with the index in our filtered stream each of
/// our normalised tokens comes from: its own, or for a dropped token put
/// back ([`swallowed::with_swallowed`]), the filtered token it comes before.
fn filtered_streams_with_origins(
    path: &Path,
    source: &str,
    lang: LanguageVersion,
    lang_text: &str,
) -> (FilteredStream, FilteredStream, Vec<usize>) {
    if let Err(failures) = swallowed::swallowed_partition(source, lang) {
        panic!("the swallowed tokens of {source:?} at {lang_text}:\n{failures}");
    }
    let fcs_json = fcs_tokens_parser_stream_batch_at(path, lang_text);
    let fcs_tokens = parse_fcs_parser_stream(&fcs_json, source);

    // The filter reads the token table the parser reads: the directive
    // driver's, in which a `#nowarn`/`#warnon` line, a `#line` and an
    // inactive `#if` region are trivia, as FCS's lexer skips them. The
    // filter consumes trivia internally (for offside line/column tracking)
    // and never emits it, so no trivia filter is needed on the output.
    let raw = lex_full_trivia_at(source, &HashSet::new(), lang).tokens;
    let (run, swallowed) = filter_collect_swallowed(&raw, lang);
    let rust_offside: Offside = run
        .diagnostics
        .iter()
        .map(|d| {
            let sev = match d.severity {
                OffsideSeverity::Error => "Error",
                OffsideSeverity::Warning => "Warning",
            };
            (d.span.start, d.span.end, sev.to_string(), d.message.clone())
        })
        .collect();
    // At an unterminated string or comment FCS's lexer hands its lex filter
    // the end of the file, so its stream holds nothing for that token; a
    // character FCS's lexer does not know is named as no token of FCS's is,
    // so the streams part there. The dropped ones are taken out after the
    // swallowed tokens are put back by index.
    const UNTERMINATED: &str = "<unterminated>";
    let rust_tokens: Vec<NormalisedToken> = run
        .tokens
        .into_items()
        .map(|(tok, span)| NormalisedToken {
            kind: match tok {
                Ok(tok) => filtered_kind_name(&tok),
                Err(LexError::UnterminatedString | LexError::UnterminatedComment) => {
                    UNTERMINATED.to_string()
                }
                Err(LexError::Unknown) => "<unknown character>".to_string(),
            },
            start: span.start,
            end: span.end,
        })
        .collect();
    // The origins of `with_swallowed`'s output, in its order.
    let filtered_len = rust_tokens.len();
    let mut origins = Vec::with_capacity(filtered_len + swallowed.len());
    let mut dropped = swallowed.iter().peekable();
    for i in 0..filtered_len {
        while dropped.next_if(|s| s.filtered_index <= i).is_some() {
            origins.push(i);
        }
        origins.push(i);
    }
    origins.extend(dropped.map(|_| filtered_len));
    let (rust_tokens, origins): (Vec<NormalisedToken>, Vec<usize>) =
        swallowed::with_swallowed(rust_tokens, &raw, &swallowed)
            .into_iter()
            .zip(origins)
            .filter(|(t, _)| t.kind != UNTERMINATED)
            .unzip();
    // Past our last token: the filtered stream's length.
    let mut origins = origins;
    origins.push(filtered_len);

    let fcs_offside: Offside =
        fcs_diagnostics_with_severity(&fcs_ast_batch_at(path, lang_text), source, 58)
            .into_iter()
            .map(|(s, msg, sev)| (s.start, s.end, sev, msg))
            .collect();
    (
        (rust_tokens, rust_offside),
        (fcs_tokens, fcs_offside),
        origins,
    )
}

/// Whether a terminal difference at our filtered index `terminal_at`, pinned
/// as `how` ([`terminal_divergence_at`]), is the lex filter's: its own stream
/// parts from FCS's at `stream_at` ([`filtered_stream_divergence_index`]) no
/// later, or, for a terminal FCS's lex filter chooses by looking at the next
/// token (an adjacent prefix operator or the operator it would otherwise be,
/// a sign folded into a literal, `|` before `null`), at that next token,
/// which the lexers can read differently (`-.#1`).
#[cfg(feature = "fsyacc-terminals")]
pub fn explained_by_the_lex_filter(how: &str, terminal_at: usize, stream_at: usize) -> bool {
    const BY_THE_NEXT_TOKEN: &[&str] = &[
        "ADJACENT_PREFIX_OP",
        "MINUS",
        "PLUS_MINUS_OP",
        "PERCENT_OP",
        "AMP",
        "AMP_AMP",
        "BAR",
        "BAR_JUST_BEFORE_NULL",
        "INT8",
        "INT16",
        "INT32",
        "INT64",
        "NATIVEINT",
        "IEEE32",
        "IEEE64",
        "DECIMAL",
        "BIGNUM",
    ];
    let names: Vec<&str> = how
        .split_whitespace()
        .collect::<Vec<_>>()
        .windows(2)
        .filter(|w| w[0] == "ours" || w[0] == "fcs")
        .map(|w| w[1])
        .collect();
    let by_the_next_token = names.iter().any(|n| BY_THE_NEXT_TOKEN.contains(n));
    stream_at <= terminal_at || (by_the_next_token && stream_at == terminal_at + 1)
}

/// Where our lex-filter stream for `source` first differs from FCS's at the
/// default language version, as the index in our filtered stream of the
/// token it parts at (the stream's length past our last token), or `None`
/// when the streams agree. [`terminal_divergence_at`] gives a terminal
/// difference the same way, so the two line up token for token.
pub fn filtered_stream_divergence_index(source: &str) -> Option<usize> {
    let mut tmp = NamedTempFile::with_suffix(".fs").expect("create temp .fs file");
    tmp.write_all(source.as_bytes()).expect("write source");
    let ((rust_tokens, _), (fcs_tokens, _), origins) = filtered_streams_with_origins(
        tmp.path(),
        source,
        LanguageVersion::DEFAULT,
        &LanguageVersion::DEFAULT.to_string(),
    );
    if rust_tokens == fcs_tokens {
        return None;
    }
    let at = rust_tokens
        .iter()
        .zip(&fcs_tokens)
        .position(|(r, f)| r != f)
        .unwrap_or(rust_tokens.len().min(fcs_tokens.len()));
    Some(origins[at.min(origins.len() - 1)])
}

/// How our lex-filter's output at [`LanguageVersion::DEFAULT`] first differs
/// from FCS's for `source`: `stream@<i>` at the first differing token, else
/// `fs0058` when the offside diagnostics differ, else `None`. The tokens the
/// filters swallow are left out, so this says nothing about those. For a sweep
/// that pins each divergent cell rather than stopping at the first, as
/// [`assert_filtered_streams_match`] does.
pub fn filtered_stream_divergence(source: &str) -> Option<String> {
    let mut tmp = NamedTempFile::with_suffix(".fs").expect("create temp .fs file");
    tmp.write_all(source.as_bytes()).expect("write source");
    let ((rust_tokens, rust_offside), (fcs_tokens, fcs_offside)) = filtered_streams_at(
        tmp.path(),
        source,
        LanguageVersion::DEFAULT,
        &LanguageVersion::DEFAULT.to_string(),
    );
    let passed = |tokens: Vec<NormalisedToken>| -> Vec<NormalisedToken> {
        tokens
            .into_iter()
            .filter(|t| !t.kind.ends_with("_IS_HERE"))
            .collect()
    };
    let (rust_tokens, fcs_tokens) = (passed(rust_tokens), passed(fcs_tokens));
    if rust_tokens != fcs_tokens {
        let at = rust_tokens
            .iter()
            .zip(&fcs_tokens)
            .position(|(r, f)| r != f)
            .unwrap_or(rust_tokens.len().min(fcs_tokens.len()));
        return Some(format!("stream@{at}"));
    }
    (rust_offside != fcs_offside).then(|| "fs0058".to_string())
}

fn filtered_streams_match(source: &str, parser: ParserFs0058) {
    let mut parser_only_seen = false;
    let mut tmp = NamedTempFile::with_suffix(".fs").expect("create temp .fs file");
    tmp.write_all(source.as_bytes()).expect("write source");

    for &(lang, lang_text) in LEXFILTER_VERSION_BANDS {
        let ((rust_tokens, rust_offside), (fcs_tokens, fcs_offside)) =
            filtered_streams_at(tmp.path(), source, lang, lang_text);

        if rust_tokens != fcs_tokens {
            report_divergence_at(
                &format!("<LangVersion> {lang_text}"),
                source,
                &rust_tokens,
                &fcs_tokens,
            );
        }

        if parser == ParserFs0058::None {
            assert_eq!(
                rust_offside, fcs_offside,
                "FS0058 diagnostics diverge at <LangVersion> {lang_text} for {source:?}",
            );
        } else {
            assert!(
                rust_offside.is_subset(&fcs_offside),
                "FS0058 diagnostics FCS lacks at <LangVersion> {lang_text} for {source:?}: {:?}",
                rust_offside.difference(&fcs_offside).collect::<Vec<_>>(),
            );
            parser_only_seen |= fcs_offside.len() > rust_offside.len();
        }
    }
    assert!(
        parser == ParserFs0058::None || parser_only_seen,
        "FCS reports no parser FS0058 for {source:?} at any band: use assert_filtered_streams_match",
    );
}
