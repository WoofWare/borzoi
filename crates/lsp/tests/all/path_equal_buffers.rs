//! Two open documents whose URIs name one path (`A.fs` and `a.fs` on a
//! case-insensitive file system, `A.fs` and `%41.fs` anywhere) can hold
//! different texts: the client owns both buffers. Every project fold reads
//! the one opened first ([`borzoi::vfs::Vfs::text_of`]), while a request's
//! positions count in the buffer of the URI it names (#754).
//!
//! The property: for every request method the dispatcher answers on a
//! document, at every position of the later-opened buffer, the answer with
//! both buffers open is the answer the same request gets when only the later
//! buffer is open, which is then what every fold reads, or, where the two
//! buffers hold different texts, a decline (a `null` result, or
//! find-references refusing with `RequestFailed`). And a request
//! on the first-opened document answers as it does when that document is
//! open alone, so the guard costs it nothing.
//! The methods are the dispatcher's own list of synchronous document
//! methods ([`borzoi::batch::SHAREABLE`]) and `textDocument/definition`, each
//! sent a document and a position (and references its context), so the
//! property names no handler. Either spelling may be the one opened first,
//! and the texts are pairs of a few sources and of hostile source mutations
//! (`hostile::source`, the `path_equal_buffers_source` census) applied to one
//! of them, beside it and beside itself: one mutation of each kind in the
//! normal suite, and every mutation in the `deep_` twin, which CI's
//! `lsp-parser-corpus` sweep step runs.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::PathBuf;

use borzoi::batch::SHAREABLE;
use borzoi::inbox::Watch;
use borzoi::paths::{lexically_normalize, paths_equal};
use borzoi::position::LineIndex;
use borzoi::sdk_discovery::SdkDiscoveryEnv;
use borzoi::server::{Dispatch, State, handle_request};
use borzoi::uri::UriExt as _;
use borzoi_oracle_harness::hostile::{Dimension, coverage, source};
use borzoi_oracle_harness::panic_silence::silence_panics_here;
use lsp_server::{Request, RequestId};
use lsp_types::Uri;
use lsp_types::request::{
    Completion, DocumentDiagnosticRequest, DocumentSymbolRequest, GotoDefinition, HoverRequest,
    References, Request as _, SemanticTokensFullRequest,
};
use serde_json::{Value, json};

use crate::common::host_fs::HostPath as _;
use crate::common::{ensure_system_runtime_dll, minimal_assets_json, workspace};

/// What `A.fs` can hold, each moving `x` or the text's length, as the
/// coalescing world's versions do. The last gives member completion a
/// receiver (`x.`, a `System.String`) that the project's referenced
/// `System.Runtime` resolves.
const A_TEXTS: [&str; 3] = [
    "module A\n\nlet x = 1\n",
    "module A\n\n// moved\n\nlet x = 1.0\n",
    "module A\n\nlet x = \"hi\"\nlet w = x.Length\n",
];

const B_TEXT: &str = "module B\n\nlet y = A.x\n";

/// A project `P` compiling `A.fs` then `B.fs`, "restored" against a
/// framework pack holding the real `System.Runtime.dll`, as
/// [`crate::common::runtime_project_state_in`] lays one out.
struct World {
    _dir: tempfile::TempDir,
    project: PathBuf,
    dotnet_root: PathBuf,
}

impl World {
    fn new() -> World {
        let dir = tempfile::Builder::new()
            .prefix("path-equal-buffers")
            .tempdir()
            .expect("a temporary directory");
        let root = dir.path().host_canonicalize().expect("canonical root");
        let project = root.join("P");
        std::fs::create_dir_all(project.join("obj")).unwrap();
        let dotnet_root = root.join("dotnet");
        let pack = dotnet_root.join("packs/Microsoft.NETCore.App.Ref/10.0.0/ref/net10.0");
        std::fs::create_dir_all(&pack).unwrap();
        std::fs::copy(ensure_system_runtime_dll(), pack.join("System.Runtime.dll")).unwrap();
        let packages = root.join("pkgs");
        std::fs::create_dir_all(&packages).unwrap();
        std::fs::write(
            project.join("obj/project.assets.json"),
            minimal_assets_json(&packages),
        )
        .unwrap();
        std::fs::write(
            project.join("P.fsproj"),
            "<Project>\n  <ItemGroup>\n    <Compile Include=\"A.fs\" />\n    <Compile Include=\"B.fs\" />\n  </ItemGroup>\n</Project>\n",
        )
        .unwrap();
        std::fs::write(project.join("A.fs"), A_TEXTS[0]).unwrap();
        std::fs::write(project.join("B.fs"), B_TEXT).unwrap();
        World {
            _dir: dir,
            project,
            dotnet_root,
        }
    }

    fn path(&self, file: &str) -> PathBuf {
        self.project.join(file)
    }

    /// `A.fs`'s URI as the server spells its path.
    fn a(&self) -> Uri {
        Uri::from_file_path(self.path("A.fs")).unwrap()
    }

    /// `A.fs` under a second spelling path-equal to the first: by case on a
    /// case-insensitive platform, by an escaped letter elsewhere.
    fn alias(&self) -> Uri {
        let spelling = self.a().as_str().to_owned();
        let (dir, file) = spelling.rsplit_once('/').unwrap();
        assert_eq!(file, "A.fs");
        let alias = if cfg!(any(windows, target_os = "macos")) {
            format!("{dir}/a.fs")
        } else {
            format!("{dir}/%41.fs")
        };
        let alias: Uri = alias.parse().unwrap();
        let path = alias.to_file_path().expect("a file URI");
        assert!(
            paths_equal(
                &lexically_normalize(&path),
                &lexically_normalize(&self.path("A.fs"))
            ),
            "{} is path-equal to A.fs",
            path.display()
        );
        alias
    }

    /// A server with `buffers` open, in order.
    fn state(&self, buffers: &[(&Uri, &str)]) -> State {
        let mut state = crate::common::state();
        state.workspace = workspace(SdkDiscoveryEnv {
            dotnet_root: Some(self.dotnet_root.clone()),
            ..SdkDiscoveryEnv::default()
        });
        for (uri, text) in buffers {
            state.docs.insert((*uri).clone(), (*text).to_owned());
        }
        state
    }
}

/// The dispatcher's document methods: its synchronous list, less the one
/// that names no document, and go-to-definition.
fn document_methods() -> Vec<&'static str> {
    SHAREABLE
        .iter()
        .copied()
        .filter(|method| *method != "workspace/symbol")
        .chain([GotoDefinition::METHOD])
        .collect()
}

/// Whether `method` answers a request that names a document and no
/// position: then its answer is the whole document's, and the grid asks it
/// once per arrangement of buffers rather than at each position. Asked of
/// the dispatcher, whose parameter parsing refuses a request that lacks a
/// position its method needs.
fn whole_document(method: &str) -> bool {
    let world = World::new();
    let mut state = crate::common::state();
    match respond(&mut state, method, &world.a(), None) {
        Ok(Err(error)) => error.code != lsp_server::ErrorCode::InvalidParams as i32,
        Ok(Ok(_)) => true,
        Err(panic) => panic!("{method} with no position panicked: {panic}"),
    }
}

/// The positions of `text` the grid asks at, by the server's own line
/// model ([`borzoi::position::LineIndex`]): the position of every character
/// boundary and one column past each, and the line after the last.
/// `sampled`, for a hostile text (a hundred thousand lines, or one of tens of
/// thousands of blanks): of its first 6 lines and its last 2, each line's
/// start, middle, end and one column past it, and the line after the last.
/// A line's end is the position of the break that ends it (a `\r` or `\n`
/// begins every break the model knows) or of the text's end, so the model is
/// asked once per line: [`LineIndex::position`] scans its line, and asking
/// it of every boundary of a line of tens of thousands of blanks is
/// quadratic.
fn positions(text: &str, sampled: bool) -> Vec<(u32, u32)> {
    let index = LineIndex::new(text);
    let mut out = BTreeSet::new();
    if sampled {
        let mut ends = BTreeMap::<u32, u32>::new();
        let breaks = text
            .bytes()
            .enumerate()
            .filter(|(_, byte)| matches!(byte, b'\r' | b'\n'))
            .map(|(offset, _)| offset);
        for offset in breaks.chain([text.len()]) {
            let position = index.position(offset);
            let end = ends.entry(position.line).or_default();
            *end = (*end).max(position.character);
        }
        let lines = ends.len();
        for (i, (&line, &end)) in ends.iter().enumerate() {
            if i < 6 || i + 2 >= lines {
                for character in [0, end / 2, end, end + 1] {
                    out.insert((line, character));
                }
            }
        }
    } else {
        for offset in (0..=text.len()).filter(|&offset| text.is_char_boundary(offset)) {
            let position = index.position(offset);
            out.insert((position.line, position.character));
            out.insert((position.line, position.character + 1));
        }
    }
    let last = index.position(text.len()).line;
    out.insert((last + 1, 0));
    out.into_iter().collect()
}

/// A graded request's reply: its result, or find-references refusing to
/// list a symbol's uses ([`crate::common::is_references_refusal`]).
#[derive(Debug, Clone, PartialEq)]
enum Reply {
    Result(Value),
    Refused { message: String },
}

impl Reply {
    /// Whether the reply declines: a `null` result, or a refusal.
    fn declines(&self) -> bool {
        match self {
            Reply::Result(result) => result.is_null(),
            Reply::Refused { .. } => true,
        }
    }
}

/// What `state` answers to `method` on `uri` at `position` (a request with
/// no position when `None`): its reply, or `Err` saying why there is none,
/// the protocol error it replied with (other than find-references'
/// refusal), the panic its handler raised, or a result the method's result
/// type does not admit ([`result_type_admits`]). A graded request has a
/// result, `null` when it declines, and only a method whose result type
/// admits `null` can decline that way.
fn ask(
    state: &mut State,
    method: &str,
    uri: &Uri,
    position: Option<(u32, u32)>,
) -> Result<Reply, String> {
    let result = match respond(state, method, uri, position)? {
        Ok(result) => result,
        Err(error) if crate::common::is_references_refusal(method, error.code) => {
            return Ok(Reply::Refused {
                message: error.message,
            });
        }
        Err(error) => {
            return Err(format!(
                "{method} replied with error {}: {}",
                error.code, error.message
            ));
        }
    };
    if result_type_admits(method, &result) {
        Ok(Reply::Result(result))
    } else {
        Err(format!(
            "{method} replied with a result its type does not admit: {result}"
        ))
    }
}

/// Whether `result` deserialises as `method`'s result type in `lsp_types`.
///
/// # Panics
///
/// On a method of [`document_methods`] this does not name, so a method the
/// dispatcher gains is a failure here until it is.
fn result_type_admits(method: &str, result: &Value) -> bool {
    fn admits<R: lsp_types::request::Request>(result: &Value) -> bool {
        serde_json::from_value::<R::Result>(result.clone()).is_ok()
    }
    match method {
        HoverRequest::METHOD => admits::<HoverRequest>(result),
        Completion::METHOD => admits::<Completion>(result),
        DocumentSymbolRequest::METHOD => admits::<DocumentSymbolRequest>(result),
        References::METHOD => admits::<References>(result),
        SemanticTokensFullRequest::METHOD => admits::<SemanticTokensFullRequest>(result),
        DocumentDiagnosticRequest::METHOD => admits::<DocumentDiagnosticRequest>(result),
        GotoDefinition::METHOD => admits::<GotoDefinition>(result),
        other => panic!("{other}: the grid names no result type for it"),
    }
}

/// The reply `state` sends to `method` on `uri` at `position`, or `Err`
/// with the panic message when the handler panicked.
fn respond(
    state: &mut State,
    method: &str,
    uri: &Uri,
    position: Option<(u32, u32)>,
) -> Result<Result<Value, lsp_server::ResponseError>, String> {
    let mut params = json!({ "textDocument": { "uri": uri.as_str() } });
    if let Some((line, character)) = position {
        params["position"] = json!({ "line": line, "character": character });
    }
    // References needs a `context`, which no other method can be sent:
    // completion's `context` is another shape.
    if method == References::METHOD {
        params["context"] = json!({ "includeDeclaration": true });
    }
    state.begin_generation();
    let request = Request {
        id: RequestId::from(1),
        method: method.to_owned(),
        params,
    };
    let dispatched = {
        let _silence = silence_panics_here();
        catch_unwind(AssertUnwindSafe(|| {
            handle_request(state, request, &Watch::unwatched())
        }))
    };
    state.end_generation();
    let response = match dispatched {
        Ok(Ok(Dispatch::Reply(response, _))) => response,
        Ok(Ok(Dispatch::Defer { .. })) => panic!("{method} deferred in a world with no packages"),
        Ok(Ok(Dispatch::Sweep { .. })) => panic!("{method} started a sweep"),
        Ok(Err(_)) => panic!("an unwatched request was superseded"),
        Err(panic) => {
            let message = panic
                .downcast_ref::<String>()
                .cloned()
                .or_else(|| panic.downcast_ref::<&str>().map(|s| (*s).to_owned()))
                .unwrap_or_default();
            return Err(format!("{method} panicked: {message}"));
        }
    };
    Ok(response.response_result)
}

/// `answer` to `method` with each location URI that is one of `spellings`
/// written `<A>`: a `Location`'s `uri` in a references answer, and a
/// `Location`'s `uri` or a `LocationLink`'s `targetUri` in a definition
/// answer. Nothing else is touched, so any other difference (a hover's text,
/// a completion item's `data`, a diagnostic) compares as it is. Only for
/// buffers that agree: a location in either spelling then names the same
/// text. `answer` is one [`result_type_admits`] passed.
fn either_spelling(spellings: [&str; 2], method: &str, answer: &Value) -> Value {
    let mut answer = answer.clone();
    let respell = |location: &mut Value, field: &str| {
        // `get_mut`, not indexing, which would add a missing field.
        if let Some(slot) = location.get_mut(field)
            && slot.as_str().is_some_and(|uri| spellings.contains(&uri))
        {
            *slot = json!("<A>");
        }
    };
    match (method, &mut answer) {
        (References::METHOD, Value::Array(locations)) => {
            for location in locations {
                respell(location, "uri");
            }
        }
        (GotoDefinition::METHOD, Value::Array(targets)) => {
            for target in targets {
                let field = if target.get("targetUri").is_some() {
                    "targetUri"
                } else {
                    "uri"
                };
                respell(target, field);
            }
        }
        (GotoDefinition::METHOD, location @ Value::Object(_)) => respell(location, "uri"),
        _ => {}
    }
    answer
}

/// [`either_spelling`] writes `<A>` for a spelling of `A.fs` in a location's
/// URI field of a references or definition answer, and nowhere else.
#[test]
fn either_spelling_respells_only_location_uris() {
    let spellings = ["file:///w/A.fs", "file:///w/a.fs"];
    let same = |method: &str, one: Value, other: Value| {
        either_spelling(spellings, method, &one) == either_spelling(spellings, method, &other)
    };
    let range =
        json!({ "start": { "line": 0, "character": 0 }, "end": { "line": 0, "character": 1 } });
    let location = |uri: &str| json!({ "uri": uri, "range": range });
    let link = |uri: &str| json!({ "targetUri": uri, "targetRange": range, "targetSelectionRange": range });
    for (method, one, other) in [
        (
            References::METHOD,
            json!([location(spellings[0])]),
            json!([location(spellings[1])]),
        ),
        (
            GotoDefinition::METHOD,
            location(spellings[0]),
            location(spellings[1]),
        ),
        (
            GotoDefinition::METHOD,
            json!([location(spellings[0])]),
            json!([location(spellings[1])]),
        ),
        (
            GotoDefinition::METHOD,
            json!([link(spellings[0])]),
            json!([link(spellings[1])]),
        ),
    ] {
        assert!(
            same(method, one.clone(), other.clone()),
            "{method}: {one} ~ {other}"
        );
    }
    for (method, one, other) in [
        // Another document's location keeps its spelling.
        (
            References::METHOD,
            json!([location("file:///w/B.fs")]),
            json!([location("file:///w/b.fs")]),
        ),
        // A completion item's opaque data is not a location.
        (
            Completion::METHOD,
            json!([{ "label": "Length", "data": { "uri": spellings[0] } }]),
            json!([{ "label": "Length", "data": { "uri": spellings[1] } }]),
        ),
        // A hover's text showing either spelling is text.
        (
            HoverRequest::METHOD,
            json!({ "contents": { "kind": "markdown", "value": spellings[0] } }),
            json!({ "contents": { "kind": "markdown", "value": spellings[1] } }),
        ),
        // A `uri` field outside a references answer is not respelled.
        (
            DocumentDiagnosticRequest::METHOD,
            json!({ "kind": "full", "items": [{ "uri": spellings[0] }] }),
            json!({ "kind": "full", "items": [{ "uri": spellings[1] }] }),
        ),
    ] {
        assert!(
            !same(method, one.clone(), other.clone()),
            "{method}: {one} !~ {other}"
        );
    }
}

/// The command that regenerates the census's manifest.
const REGENERATE: &str =
    "BORZOI_UPDATE_MANIFESTS=1 cargo test -p borzoi --test all path_equal_buffers::";

/// What the two buffers hold: the first-opened's text and the later's, the
/// hostile dimensions drawn into them, and whether the grid samples their
/// positions ([`positions`]).
struct Pair {
    first: String,
    later: String,
    hostile: BTreeSet<Dimension>,
    sampled: bool,
}

/// Which hostile source mutations [`pairs`] draws.
#[derive(Clone, Copy)]
enum Draw {
    /// The first of each dimension whose result is UTF-8.
    OnePerDimension,
    /// Every one.
    Every,
}

/// Every pair of [`A_TEXTS`], each position of each; then each hostile
/// source mutation `draw` names applied to one of them, beside that text
/// (the buffers disagree) and beside itself (they agree), at sampled
/// positions. A mutation whose result is not UTF-8 is no buffer a client can
/// send, and is skipped; its dimension is reached by its other entries.
fn pairs(draw: Draw) -> Vec<Pair> {
    let mut out = Vec::new();
    for first in A_TEXTS {
        for later in A_TEXTS {
            out.push(Pair {
                first: first.to_owned(),
                later: later.to_owned(),
                hostile: BTreeSet::new(),
                sampled: false,
            });
        }
    }
    let mut drawn = BTreeSet::new();
    for (i, entry) in source::alphabet().entries().iter().enumerate() {
        if matches!(draw, Draw::OnePerDimension) && drawn.contains(&entry.dimension) {
            continue;
        }
        let text = A_TEXTS[i % A_TEXTS.len()];
        assert!(entry.value.varies(text), "{}", entry.why);
        let Ok(mutated) = String::from_utf8(entry.value.apply(text)) else {
            continue;
        };
        drawn.insert(entry.dimension);
        for first in [text.to_owned(), mutated.clone()] {
            out.push(Pair {
                first,
                later: mutated.clone(),
                hostile: BTreeSet::from([entry.dimension]),
                sampled: true,
            });
        }
    }
    out
}

/// What the grid tallies, so it can show it was not vacuous.
#[derive(Default)]
struct Tally {
    failures: Vec<String>,
    /// Answers with a result on the later buffer while both are open, by
    /// method.
    answered: BTreeMap<String, usize>,
    /// Declines on the later buffer where it alone has a result.
    declined: usize,
}

/// One buffer's one-buffer answers, by method and position.
type BufferAnswers = HashMap<(String, Option<(u32, u32)>), Result<Reply, String>>;

/// The answers with one buffer open, each asked once. A text recurs across
/// pairs and opening orders, and a server's answer to a request is a function
/// of its buffers and the disk, neither of which the grid moves. The first
/// request on a URI and text (and sampling) asks every request the grid makes
/// there of one server, which is then dropped: one server is resident at a
/// time, with the project's assembly environment it loads. Answers are held
/// by text, then URI and sampling, so each text is held once.
#[derive(Default)]
struct Alone {
    answers: HashMap<String, HashMap<(String, bool), BufferAnswers>>,
}

impl Alone {
    /// The answer to `method` at `position` on `uri` holding `text`, alone;
    /// `position` is one of [`positions`]`(text, sampled)`, or `None` for a
    /// [`whole_document`] method of `methods`.
    #[expect(
        clippy::too_many_arguments,
        reason = "a request (uri, text, method, position) plus what fills its server's answers"
    )]
    fn ask(
        &mut self,
        world: &World,
        methods: &[(&str, bool)],
        sampled: bool,
        uri: &Uri,
        text: &str,
        method: &str,
        position: Option<(u32, u32)>,
    ) -> Result<Reply, String> {
        if !self.answers.contains_key(text) {
            self.answers.insert(text.to_owned(), HashMap::new());
        }
        let by_buffer = self.answers.get_mut(text).expect("inserted above");
        let answers = by_buffer
            .entry((uri.as_str().to_owned(), sampled))
            .or_insert_with(|| {
                let mut server = world.state(&[(uri, text)]);
                let at = positions(text, sampled);
                let mut answers = BufferAnswers::new();
                for &(asked, whole) in methods {
                    let asked_at: Vec<Option<(u32, u32)>> = if whole {
                        vec![None]
                    } else {
                        at.iter().copied().map(Some).collect()
                    };
                    for p in asked_at {
                        answers.insert((asked.to_owned(), p), ask(&mut server, asked, uri, p));
                    }
                }
                answers
            });
        answers
            .get(&(method.to_owned(), position))
            .cloned()
            .unwrap_or_else(|| {
                panic!(
                    "no one-buffer answer was asked for {method} at {position:?} on {}",
                    uri.as_str()
                )
            })
    }
}

/// Hold one pair, with `first_uri` opened first and `later_uri` later, to
/// the property (module docs), asking each of `methods` (with whether it is
/// [`whole_document`]).
fn check(
    world: &World,
    methods: &[(&str, bool)],
    pair: &Pair,
    (first_uri, later_uri): (&Uri, &Uri),
    alone: &mut Alone,
    tally: &mut Tally,
) {
    let (first, later) = (pair.first.as_str(), pair.later.as_str());
    let mut both = world.state(&[(first_uri, first), (later_uri, later)]);
    let case = format!(
        "{} first holding {first:.60?}, {} later holding {later:.60?}",
        first_uri.as_str(),
        later_uri.as_str()
    );
    // Each text's positions, found once for every method that takes one.
    let later_positions: Vec<Option<(u32, u32)>> = positions(later, pair.sampled)
        .into_iter()
        .map(Some)
        .collect();
    let first_positions: Vec<Option<(u32, u32)>> = positions(first, pair.sampled)
        .into_iter()
        .map(Some)
        .collect();
    let asked_at = |at: &[Option<(u32, u32)>], whole: bool| -> Vec<Option<(u32, u32)>> {
        if whole { vec![None] } else { at.to_vec() }
    };
    for &(method, whole) in methods {
        for position in asked_at(&later_positions, whole) {
            let got = ask(&mut both, method, later_uri, position);
            let alone = alone.ask(
                world,
                methods,
                pair.sampled,
                later_uri,
                later,
                method,
                position,
            );
            let (got, alone) = match (got, alone) {
                (Ok(got), Ok(alone)) => (got, alone),
                (got, alone) => {
                    tally.failures.push(format!(
                        "{method} on the later buffer at {position:?}, {case}: no result\n  both open: {got:?}\n  alone:     {alone:?}"
                    ));
                    continue;
                }
            };
            let agrees = if first == later {
                // One text under either spelling: a location in `A.fs`
                // carries the spelling opened first, which differs between
                // the two worlds, and nothing declines.
                let spellings = [world.a(), world.alias()];
                let spellings = [spellings[0].as_str(), spellings[1].as_str()];
                match (&got, &alone) {
                    (Reply::Result(got), Reply::Result(alone)) => {
                        either_spelling(spellings, method, got)
                            == either_spelling(spellings, method, alone)
                    }
                    _ => got == alone,
                }
            } else if got.declines() {
                tally.declined += usize::from(!alone.declines());
                true
            } else {
                got == alone
            };
            if agrees {
                *tally.answered.entry(method.to_owned()).or_default() +=
                    usize::from(!got.declines());
            } else {
                tally.failures.push(format!(
                    "{method} on the later buffer at {position:?}, {case}:\n  both open: {got:?}\n  alone:     {alone:?}"
                ));
            }
        }
        for position in asked_at(&first_positions, whole) {
            let got = ask(&mut both, method, first_uri, position);
            let alone = alone.ask(
                world,
                methods,
                pair.sampled,
                first_uri,
                first,
                method,
                position,
            );
            if got.is_err() || alone.is_err() || got != alone {
                tally.failures.push(format!(
                    "{method} on the first buffer at {position:?}, {case}:\n  both open: {got:?}\n  alone:     {alone:?}"
                ));
            }
        }
    }
}

#[test]
fn a_request_on_a_shadowed_buffer_declines_or_answers_as_if_it_were_the_only_one() {
    run(Draw::OnePerDimension);
}

#[test]
#[ignore = "deep sweep; run with --ignored"]
fn deep_a_request_on_a_shadowed_buffer_declines_or_answers_as_if_it_were_the_only_one() {
    run(Draw::Every);
}

/// The grid over [`pairs`]`(draw)`, both opening orders of each.
fn run(draw: Draw) {
    let census = coverage::open(file!(), "path_equal_buffers_source", &[]);
    let world = World::new();
    let (a, alias) = (world.a(), world.alias());
    let methods: Vec<(&str, bool)> = document_methods()
        .into_iter()
        .map(|method| (method, whole_document(method)))
        .collect();
    // Not vacuous: some method takes a position.
    assert!(methods.iter().any(|(_, whole)| !whole), "{methods:?}");
    // Not vacuous: each spelling, opened alone, is served from the project's
    // fold, which a single-file fallback cannot stand in for: `x` in `A.fs`
    // is referenced from `B.fs`.
    for uri in [&a, &alias] {
        let mut server = world.state(&[(uri, A_TEXTS[0])]);
        let references = ask(&mut server, References::METHOD, uri, Some((2, 4)));
        assert!(
            references.as_ref().is_ok_and(
                |reply| matches!(reply, Reply::Result(locations) if locations
                .as_array()
                .into_iter()
                .flatten()
                .any(|location| location["uri"]
                    .as_str()
                    .is_some_and(|u| u.ends_with("/B.fs"))))
            ),
            "references to `x` from {} alone reach B.fs: {references:?}",
            uri.as_str()
        );
    }
    let mut alone = Alone::default();
    let mut tally = Tally::default();
    for pair in pairs(draw) {
        let before = tally.failures.len();
        // Either spelling may be opened first: the one the project's
        // `<Compile>` names, or the other.
        check(
            &world,
            &methods,
            &pair,
            (&a, &alias),
            &mut alone,
            &mut tally,
        );
        check(
            &world,
            &methods,
            &pair,
            (&alias, &a),
            &mut alone,
            &mut tally,
        );
        let outcome = if tally.failures.len() > before {
            "differs"
        } else if pair.first == pair.later {
            "answers as alone"
        } else {
            "declines or answers as alone"
        };
        census.reached(&pair.hostile, outcome);
    }
    let Tally {
        failures,
        answered,
        declined,
    } = tally;
    let mut by_method = BTreeMap::<&str, usize>::new();
    for failure in &failures {
        *by_method
            .entry(failure.split(' ').next().unwrap())
            .or_default() += 1;
    }
    assert!(
        failures.is_empty(),
        "{} of the answers differ ({by_method:?}), among them:\n{}",
        failures.len(),
        failures
            .iter()
            .step_by(failures.len().div_ceil(12).max(1))
            .cloned()
            .collect::<Vec<_>>()
            .join("\n")
    );
    // Not vacuous: every method answers on a later buffer, so its one-buffer
    // control has an answer to lose, and some request there declines that
    // has an answer alone.
    for &(method, _) in &methods {
        assert!(
            answered.get(method).is_some_and(|n| *n > 0),
            "{method} never answered on a later buffer: {answered:?}"
        );
    }
    assert!(declined > 0, "declined {declined}");
    census.finish(REGENERATE);
}
