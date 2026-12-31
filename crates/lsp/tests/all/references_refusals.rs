//! What the server sends for `textDocument/references`, beside what hover
//! says at the same cursor (#1474).
//!
//! A closed table of small files, each put in a closed set of situations
//! ([`Situation`]), asked at every cursor byte through the server's own
//! dispatch ([`handle_request`]), as a client asks: hover once, and
//! references with the declaration and without it. Each answer is put in a
//! class: hover describes a symbol, shows only an expression's type,
//! explains why there is no definition, or is silent; references is `null`,
//! `[]`, a list, refused with hover's reason, refused with one of the
//! handler's own reasons (named, never quoted), or refused otherwise. Runs of
//! bytes with the same three classes are one line of
//! `tests/manifests/references_refusals.txt`, which pins them exactly.
//!
//! A line names the relation between the answers, never hover's sentence,
//! so a rewording of hover's explanations moves nothing here.
//!
//! Wherever hover explains a cursor, the handler's own reason
//! ([`references::handle`]) is hover's explanation without its heading,
//! except where the cursor's file resolved alone still lists uses; those
//! cursors are counted.
//!
//! The workspaces are built over an explicit [`SdkDiscoveryEnv`] with no
//! .NET root, never the host's, so the manifest is the same on every
//! machine.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use borzoi::handlers::references::{self, UsesUnknown};
use borzoi::inbox::Watch;
use borzoi::position::offset_to_position;
use borzoi::sdk_discovery::SdkDiscoveryEnv;
use borzoi::server::{Dispatch, State, handle_request};
use borzoi::uri::UriExt as _;
use borzoi_oracle_harness::manifest::{Manifest, check};
use lsp_server::{Request, RequestId};
use lsp_types::request::{GotoDefinition, HoverRequest, References, Request as _};
use lsp_types::{
    PartialResultParams, ReferenceContext, ReferenceParams, TextDocumentIdentifier,
    TextDocumentPositionParams, Uri, WorkDoneProgressParams,
};
use serde_json::{Value, json};

use crate::common::host_fs::HostPath as _;
use crate::common::workspace;

/// The implementation text: an unused public value, a used one, an
/// unbound name, a referenced-assembly member and method, a call of an
/// undeclared type's method with a named argument, an operator between a
/// literal and an unbound name, and an equality as the argument of a local
/// function, whose left the single-file analysis cannot tell from a named
/// argument's label. No `open`, no record label and no module qualifier.
const IMPLEMENTATION: &str = "module Refusals
let e = \"h\".Length
let unusedPublic = 1
let used = 2
let u = used + 1
let n = nowhere
let w = System.Console.WriteLine \"x\"
let m = C.M(used = 2)
let c = 1+nowhere
let f (b: bool) = b
let x = true
let r = f (x = true)
";

/// What [`IMPLEMENTATION`] is followed by in [`Situation::UndecidedDefines`]:
/// a block under `#if FOO`, which an undecided `FOO` leaves the file's parse
/// undecided on. Only there, as a project that does not evaluate leaves its
/// defines unknown too.
const UNDECIDED_BLOCK: &str = "#if FOO\nlet foo = 0\n#endif\n";

/// The signature text, and its implementation.
const SIGNATURE: &str = "module Sig\ntype Inner = int\n";
const SIGNATURE_IMPLEMENTATION: &str = "module Sig\ntype Inner = int\n";

/// A project that evaluates, compiling `items` in order.
fn plain_project(items: &[&str]) -> String {
    let items: String = items
        .iter()
        .map(|item| format!("    <Compile Include=\"{item}\" />\n"))
        .collect();
    format!("<Project>\n  <ItemGroup>\n{items}  </ItemGroup>\n</Project>\n")
}

/// Where a file is asked from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Situation {
    /// No project owns the file.
    NoProject,
    /// A project that evaluates, under a workspace with no .NET root.
    NoDotnetRoot,
    /// A project that does not evaluate.
    NotEvaluating,
    /// A project compiling a signature file before its implementation, and
    /// the file after both.
    Signature,
    /// A project whose defines the evaluator doubts, so the file's `#if FOO`
    /// is undecided (`defines_verdict_handler_grid`'s `Evaluation` project).
    UndecidedDefines,
    /// The document was never opened.
    NotOpen,
    /// The document is open under a second URI, path-equal to one opened
    /// earlier with other text.
    Shadowed,
}

const SITUATIONS: [Situation; 7] = [
    Situation::NoProject,
    Situation::NoDotnetRoot,
    Situation::NotEvaluating,
    Situation::Signature,
    Situation::UndecidedDefines,
    Situation::NotOpen,
    Situation::Shadowed,
];

impl Situation {
    fn label(self) -> &'static str {
        match self {
            Situation::NoProject => "no project",
            Situation::NoDotnetRoot => "project with no .NET root",
            Situation::NotEvaluating => "project that does not evaluate",
            Situation::Signature => "project with a signature file",
            Situation::UndecidedDefines => "undecided #if symbols",
            Situation::NotOpen => "document not open",
            Situation::Shadowed => "shadowed buffer",
        }
    }

    /// The project file's text, if the situation has one.
    fn project(self) -> Option<String> {
        match self {
            Situation::NoProject => None,
            Situation::NoDotnetRoot | Situation::NotOpen | Situation::Shadowed => {
                Some(plain_project(&["Refusals.fs"]))
            }
            Situation::NotEvaluating => Some("<Project>".to_string()),
            Situation::Signature => Some(plain_project(&["Sig.fsi", "Sig.fs", "Refusals.fs"])),
            Situation::UndecidedDefines => Some(
                "<Project><PropertyGroup><Refused>$([System.String]::Copy('x'))</Refused>\
                 <DefineConstants Condition=\"'$(Refused)' == 'x'\">FOO</DefineConstants>\
                 </PropertyGroup><ItemGroup><Compile Include=\"Refusals.fs\" /></ItemGroup>\
                 </Project>"
                    .to_string(),
            ),
        }
    }

    /// The files asked in this situation: (file name, text).
    fn asked(self) -> Vec<(&'static str, String)> {
        match self {
            Situation::Signature => vec![
                ("Sig.fsi", SIGNATURE.to_string()),
                ("Refusals.fs", IMPLEMENTATION.to_string()),
            ],
            Situation::UndecidedDefines => {
                vec![("Refusals.fs", format!("{IMPLEMENTATION}{UNDECIDED_BLOCK}"))]
            }
            _ => vec![("Refusals.fs", IMPLEMENTATION.to_string())],
        }
    }
}

/// One situation laid out on disk, with a server over it.
struct World {
    _dir: tempfile::TempDir,
    dir: PathBuf,
    state: State,
}

impl World {
    fn new(situation: Situation) -> World {
        let tmp = tempfile::Builder::new()
            .prefix("references-refusals")
            .tempdir()
            .expect("a temporary directory");
        let dir = tmp.path().host_canonicalize().expect("canonical root");
        if let Some(project) = situation.project() {
            fs::write(dir.join("P.fsproj"), project).unwrap();
        }
        for (name, text) in situation.asked() {
            fs::write(dir.join(name), text).unwrap();
        }
        if situation == Situation::Signature {
            fs::write(dir.join("Sig.fs"), SIGNATURE_IMPLEMENTATION).unwrap();
        }
        let mut state = crate::common::state();
        // Bounded here: a project in or above the shared temporary directory
        // must not own the files.
        state.workspace = workspace(SdkDiscoveryEnv::default()).with_ownership_ceiling(&dir);
        let mut world = World {
            _dir: tmp,
            dir,
            state,
        };
        match situation {
            Situation::NotOpen => {}
            Situation::Shadowed => {
                // The path's own spelling, opened first with other text, then
                // the asked spelling.
                let first = world.uri("Refusals.fs");
                world
                    .state
                    .docs
                    .insert(first, format!("{IMPLEMENTATION}let shadow = 0\n"));
                let asked = world.asked_uri(situation, "Refusals.fs");
                world.state.docs.insert(asked, IMPLEMENTATION.to_string());
            }
            _ => {
                for (name, text) in situation.asked() {
                    let uri = world.asked_uri(situation, name);
                    world.state.docs.insert(uri, text);
                }
            }
        }
        world
    }

    fn uri(&self, name: &str) -> Uri {
        Uri::from_file_path(self.dir.join(name)).unwrap()
    }

    /// The URI a file is asked under: in [`Situation::Shadowed`], a second
    /// spelling path-equal to the path's own (an escaped letter, or the
    /// letter's case where the platform folds it).
    fn asked_uri(&self, situation: Situation, name: &str) -> Uri {
        let uri = self.uri(name);
        if situation != Situation::Shadowed {
            return uri;
        }
        let spelling = uri.as_str().to_owned();
        let (dir, file) = spelling.rsplit_once('/').unwrap();
        assert_eq!(file, "Refusals.fs");
        let alias = if cfg!(any(windows, target_os = "macos")) {
            format!("{dir}/refusals.fs")
        } else {
            format!("{dir}/%52efusals.fs")
        };
        alias.parse().unwrap()
    }
}

/// The reply the server sends to `method` with `params`.
fn respond(state: &mut State, method: &str, params: Value) -> Result<Value, (i32, String)> {
    state.begin_generation();
    let request = Request {
        id: RequestId::from(1),
        method: method.to_owned(),
        params,
    };
    let dispatched = handle_request(state, request, &Watch::unwatched());
    state.end_generation();
    let response = match dispatched {
        Ok(Dispatch::Reply(response, _)) => response,
        Ok(Dispatch::Defer { .. }) => panic!("{method} deferred in a world with no packages"),
        Ok(Dispatch::Sweep { .. }) => panic!("{method} started a sweep"),
        Err(_) => panic!("an unwatched request was superseded"),
    };
    response
        .response_result
        .map_err(|error| (error.code, error.message))
}

/// The heading hover puts before its explanation of why there is no
/// definition.
const EXPLANATION: &str = "**No definition available**";

/// What hover says at a cursor.
#[derive(Debug, Clone, PartialEq, Eq)]
enum HoverClass {
    /// A symbol: the description's code span names it, and the kind follows
    /// the dash.
    Describes,
    /// Only an expression's type: a code span follows the dash.
    TypeOnly,
    /// Why there is no definition, with the explanation's text after the
    /// heading.
    Explains(String),
    Silent,
}

impl HoverClass {
    fn of(reply: Result<Value, (i32, String)>) -> HoverClass {
        let value = reply.unwrap_or_else(|error| panic!("hover answered an error: {error:?}"));
        if value.is_null() {
            return HoverClass::Silent;
        }
        let text = value["contents"]["value"]
            .as_str()
            .unwrap_or_else(|| panic!("a hover is Markdown: {value}"));
        if let Some(rest) = text.strip_prefix(EXPLANATION) {
            return HoverClass::Explains(rest.trim_start().to_string());
        }
        let (_, after) = text
            .split_once(" \u{2014} ")
            .unwrap_or_else(|| panic!("a description has a dash: {text:?}"));
        if after.starts_with('`') {
            HoverClass::TypeOnly
        } else {
            HoverClass::Describes
        }
    }

    fn label(&self) -> &'static str {
        match self {
            HoverClass::Describes => "describes a symbol",
            HoverClass::TypeOnly => "shows only a type",
            HoverClass::Explains(_) => "explains",
            HoverClass::Silent => "silent",
        }
    }
}

/// What references answers at a cursor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ReferencesClass {
    Null,
    Empty,
    List,
    /// `RequestFailed`, its message ending with what hover explains there.
    RefusedWithHoversReason,
    /// `RequestFailed` with the message of one of the handler's own reasons.
    Refused(&'static str),
    /// `RequestFailed` otherwise.
    RefusedOtherwise,
}

/// The name a manifest line gives [`UsesUnknown::ThroughSignature`], whose
/// message names a file, and whether `message` is one.
fn through_a_signature(message: &str) -> Option<&'static str> {
    let any = UsesUnknown::ThroughSignature {
        signature: std::path::PathBuf::from("/F.fsi"),
    }
    .refusal();
    let (before, after) = any
        .split_once("/F.fsi")
        .expect("the message names the signature file");
    (message.starts_with(before) && message.ends_with(after)).then_some("through a signature")
}

/// The name a manifest line gives [`UsesUnknown::UnresolvedSpelling`], whose
/// message names a place, and whether `message` is one.
fn unresolved_spelling(message: &str) -> Option<&'static str> {
    let any = UsesUnknown::UnresolvedSpelling {
        document: "F".to_string(),
        line: 98765,
    }
    .refusal();
    let (before, after) = any
        .split_once("F:98765")
        .expect("the message names the place");
    (message.starts_with(before) && message.ends_with(after)).then_some("unresolved spelling")
}

/// The name a manifest line gives [`UsesUnknown::Abbreviated`], whose
/// message names a type, an abbreviation and a place, and whether `message`
/// is one.
fn abbreviated(message: &str) -> Option<&'static str> {
    let any = UsesUnknown::Abbreviated {
        type_name: "T".to_string(),
        abbreviation: "N".to_string(),
        document: "F".to_string(),
        line: 98765,
    }
    .refusal();
    let (before, after) = any
        .split_once("`T` is used in the abbreviation `N` in F:98765")
        .expect("the message names the type, the abbreviation and the place");
    (message.starts_with(before) && message.ends_with(after)).then_some("abbreviated")
}

/// The handler's own reasons, beside hover's, by the name a manifest line
/// gives them.
fn own_reasons() -> Vec<(&'static str, UsesUnknown)> {
    vec![
        ("no name", UsesUnknown::NoName),
        ("no text", UsesUnknown::NoText),
        ("undecided defines", UsesUnknown::UndecidedDefines),
        ("not analysed", UsesUnknown::NotAnalysed),
        ("possible label", UsesUnknown::PossibleLabel),
        ("unusual type name", UsesUnknown::UnusualTypeName),
    ]
}

impl ReferencesClass {
    fn of(reply: Result<Value, (i32, String)>, hover: &HoverClass) -> ReferencesClass {
        match reply {
            Ok(Value::Null) => ReferencesClass::Null,
            Ok(Value::Array(locations)) if locations.is_empty() => ReferencesClass::Empty,
            Ok(Value::Array(_)) => ReferencesClass::List,
            Ok(other) => panic!("references answered neither null nor a list: {other}"),
            Err((code, message)) => {
                assert_eq!(
                    code,
                    lsp_server::ErrorCode::RequestFailed as i32,
                    "references refused with another code: {message}"
                );
                match hover {
                    HoverClass::Explains(reason)
                        if message == format!("{}\n\n{reason}", references::UNIDENTIFIED) =>
                    {
                        ReferencesClass::RefusedWithHoversReason
                    }
                    _ => {
                        // A name hover does not explain is refused as one the
                        // analyzer could not identify only where hover shows
                        // an expression's type over a served deferral.
                        assert!(
                            !message.starts_with(references::UNIDENTIFIED)
                                || matches!(hover, HoverClass::TypeOnly),
                            "refused as an unidentified name beside {hover:?}: {message}"
                        );
                        own_reasons()
                            .into_iter()
                            .find(|(_, why)| why.refusal() == message)
                            .map(|(name, _)| name)
                            .or_else(|| through_a_signature(&message))
                            .or_else(|| unresolved_spelling(&message))
                            .or_else(|| abbreviated(&message))
                            .map_or(ReferencesClass::RefusedOtherwise, ReferencesClass::Refused)
                    }
                }
            }
        }
    }

    fn label(self) -> String {
        match self {
            ReferencesClass::Null => "null".to_string(),
            ReferencesClass::Empty => "[]".to_string(),
            ReferencesClass::List => "list".to_string(),
            ReferencesClass::RefusedWithHoversReason => "refused with hover's reason".to_string(),
            ReferencesClass::Refused(name) => format!("refused: {name}"),
            ReferencesClass::RefusedOtherwise => "refused otherwise".to_string(),
        }
    }
}

/// How the handler's own reason stands to hover's explanation at a cursor.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Reasoned {
    /// Hover explains nothing here.
    NotExplained,
    /// The reason's text is hover's explanation without its heading.
    Agrees,
    /// The cursor's file resolved alone lists uses.
    Listed,
    /// Anything else: what the handler answered.
    Disagrees(String),
}

/// The three answers at one cursor, and how the handler's reason stands to
/// hover's.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Answers {
    hover: HoverClass,
    /// Whether go-to-definition answers a location.
    definition: bool,
    with_declaration: ReferencesClass,
    without_declaration: ReferencesClass,
    reasoned: Reasoned,
}

impl Answers {
    fn ask(state: &mut State, uri: &Uri, text: &str, byte: usize) -> Answers {
        let position = offset_to_position(text, byte);
        let at = json!({
            "textDocument": { "uri": uri.as_str() },
            "position": { "line": position.line, "character": position.character },
        });
        let hover = HoverClass::of(respond(state, HoverRequest::METHOD, at.clone()));
        let definition = match respond(state, GotoDefinition::METHOD, at.clone()) {
            Ok(Value::Null) => false,
            Ok(Value::Array(locations)) => !locations.is_empty(),
            Ok(_) => true,
            Err(error) => panic!("definition answered an error: {error:?}"),
        };
        let mut references = |include_declaration: bool| {
            let mut params = at.clone();
            params["context"] = json!({ "includeDeclaration": include_declaration });
            ReferencesClass::of(respond(state, References::METHOD, params), &hover)
        };
        let with_declaration = references(true);
        let without_declaration = references(false);
        let reasoned = match &hover {
            HoverClass::Explains(explanation) => {
                let answer = references::handle(
                    state,
                    ReferenceParams {
                        text_document_position: TextDocumentPositionParams {
                            text_document: TextDocumentIdentifier { uri: uri.clone() },
                            position,
                        },
                        work_done_progress_params: WorkDoneProgressParams::default(),
                        partial_result_params: PartialResultParams::default(),
                        context: ReferenceContext {
                            include_declaration: true,
                        },
                    },
                );
                match answer {
                    Err(UsesUnknown::Symbol(unavailable))
                        if unavailable.explain_without_heading() == *explanation =>
                    {
                        Reasoned::Agrees
                    }
                    Ok(_) => Reasoned::Listed,
                    other => Reasoned::Disagrees(format!("{other:?}")),
                }
            }
            _ => Reasoned::NotExplained,
        };
        Answers {
            hover,
            definition,
            with_declaration,
            without_declaration,
            reasoned,
        }
    }

    /// The classes, as a manifest line shows them: hover's class, without
    /// its explanation's text.
    fn labels(&self) -> (&'static str, String, String) {
        (
            self.hover.label(),
            self.with_declaration.label(),
            self.without_declaration.label(),
        )
    }
}

/// `text[start..end]` as `line:column-line:column "text"`, each from 1. The
/// texts are ASCII, so a column is a byte.
fn place(text: &str, start: usize, end: usize) -> String {
    let point = |byte: usize| {
        let before = &text[..byte];
        let line = before.matches('\n').count() + 1;
        let column = byte - before.rfind('\n').map_or(0, |at| at + 1) + 1;
        format!("{line}:{column}")
    };
    format!("{}-{} {:?}", point(start), point(end), &text[start..end])
}

/// The answers at every cursor of every asked file of `situation`, as
/// manifest lines (a run of bytes with the same classes is one line), and
/// each cursor's answers.
fn situation_rows(situation: Situation) -> (Vec<String>, Vec<(String, usize, Answers)>) {
    let mut world = World::new(situation);
    let mut lines = Vec::new();
    let mut cursors = Vec::new();
    for (name, text) in situation.asked() {
        assert!(text.is_ascii(), "every byte is a cursor");
        let uri = world.asked_uri(situation, name);
        let answers: Vec<Answers> = (0..=text.len())
            .map(|byte| Answers::ask(&mut world.state, &uri, &text, byte))
            .collect();
        let mut start = 0;
        for byte in 1..=answers.len() {
            if byte == answers.len() || answers[byte].labels() != answers[start].labels() {
                let (hover, with, without) = answers[start].labels();
                lines.push(format!(
                    "{}, {name} at {}\thover: {hover}\twith declaration: {with}\twithout: {without}",
                    situation.label(),
                    place(&format!("{text} "), start, byte),
                ));
                start = byte;
            }
        }
        cursors.extend(
            answers
                .into_iter()
                .enumerate()
                .map(|(byte, answers)| (name.to_string(), byte, answers)),
        );
    }
    (lines, cursors)
}

/// The byte of `needle`'s first occurrence in [`IMPLEMENTATION`], plus
/// `offset`.
fn at(needle: &str, offset: usize) -> usize {
    IMPLEMENTATION
        .find(needle)
        .unwrap_or_else(|| panic!("{needle:?} is in the text"))
        + offset
}

/// Where there is no identifier and nothing recorded, or no document, the
/// server refuses with a sentence of its own; a cursor at the end of a name
/// is served the name.
#[test]
fn a_blank_and_an_unopened_document_are_refused() {
    let mut state = crate::common::state();
    let uri: Uri = "inmemory:///Blank.fs".parse().unwrap();
    state.docs.insert(uri.clone(), "let x = 1\n".to_string());
    let ask = |state: &mut State, uri: &Uri, character: u32| {
        respond(
            state,
            References::METHOD,
            json!({
                "textDocument": { "uri": uri.as_str() },
                "position": { "line": 0, "character": character },
                "context": { "includeDeclaration": true },
            }),
        )
    };
    let refused =
        |why: UsesUnknown| Err((lsp_server::ErrorCode::RequestFailed as i32, why.refusal()));
    // The space after `let`.
    assert_eq!(ask(&mut state, &uri, 3), refused(UsesUnknown::NoName));
    // The space before `=`: a name's range includes its end.
    assert!(
        matches!(ask(&mut state, &uri, 5), Ok(Value::Array(locations)) if !locations.is_empty())
    );
    let unopened: Uri = "inmemory:///Unopened.fs".parse().unwrap();
    assert_eq!(ask(&mut state, &unopened, 0), refused(UsesUnknown::NoText));
}

#[test]
fn references_beside_hover_at_every_cursor_of_every_situation() {
    let mut lines = Vec::new();
    let mut by_situation = Vec::new();
    for situation in SITUATIONS {
        let (rows, cursors) = situation_rows(situation);
        lines.extend(rows);
        by_situation.push((situation, cursors));
    }
    let answers = |situation: Situation, file: &str, byte: usize| -> &Answers {
        by_situation
            .iter()
            .find(|(s, _)| *s == situation)
            .and_then(|(_, cursors)| {
                cursors
                    .iter()
                    .find(|(name, b, _)| name == file && *b == byte)
                    .map(|(_, _, answers)| answers)
            })
            .unwrap_or_else(|| panic!("{situation:?} asked {file} at {byte}"))
    };

    // Wherever hover explains, the handler's reason is hover's explanation.
    let mut agreed = 0;
    let mut listed = 0;
    let mut disagreed = Vec::new();
    for (situation, cursors) in &by_situation {
        for (file, byte, answers) in cursors {
            match &answers.reasoned {
                Reasoned::NotExplained => {}
                Reasoned::Agrees => agreed += 1,
                Reasoned::Listed => listed += 1,
                Reasoned::Disagrees(answer) => disagreed.push(format!(
                    "{situation:?}, {file} at {byte}: hover explains {:?}, the handler {answer}",
                    answers.hover
                )),
            }
        }
    }
    assert!(disagreed.is_empty(), "{}", disagreed.join("\n"));
    assert!(agreed > 0, "no cursor where hover explains");
    // The single-file fallback lists at no cursor hover explains here; a
    // change that makes it list at one moves this count.
    assert_eq!(
        listed, 0,
        "cursors hover explains whose file alone lists uses"
    );

    // Not vacuous: the table reaches each shape it is about.
    let empty_beside = |situation: Situation, byte: usize, with: bool| {
        let answers = answers(situation, "Refusals.fs", byte);
        let class = if with {
            answers.with_declaration
        } else {
            answers.without_declaration
        };
        (class, answers.hover.clone())
    };
    // Wherever hover explains, references refuses with hover's reason, in
    // both declaration modes.
    let unrefused: Vec<String> = by_situation
        .iter()
        .flat_map(|(situation, cursors)| cursors.iter().map(move |c| (situation, c)))
        .filter(|(_, (_, _, a))| matches!(a.hover, HoverClass::Explains(_)))
        .filter(|(_, (_, _, a))| {
            [a.with_declaration, a.without_declaration]
                != [ReferencesClass::RefusedWithHoversReason; 2]
        })
        .map(|(situation, (file, byte, a))| format!("{situation:?}, {file} at {byte}: {a:?}"))
        .collect();
    assert!(unrefused.is_empty(), "{}", unrefused.join("\n"));
    // `Length` in no project: hover explains, and references refuses with
    // its reason (FCS binds `String.Length` there and has a use under the
    // cursor, so `[]` would be false).
    let length = empty_beside(Situation::NoProject, at("Length", 0), true);
    assert!(
        matches!(
            length,
            (
                ReferencesClass::RefusedWithHoversReason,
                HoverClass::Explains(_)
            )
        ),
        "{length:?}"
    );
    // A deferral (`nowhere`) and an unrecorded identifier (the named
    // argument `used` of `C.M`) are refused with hover's reason; whitespace,
    // and a byte where hover shows only a type (the literal `1` of
    // `unusedPublic`), are refused with their own.
    for (what, byte, expected) in [
        (
            "an unbound name",
            at("nowhere", 0),
            ReferencesClass::RefusedWithHoversReason,
        ),
        (
            "an unrecorded identifier",
            at("C.M(used", 4),
            ReferencesClass::RefusedWithHoversReason,
        ),
        (
            "whitespace",
            at("let e", 3),
            ReferencesClass::Refused("no name"),
        ),
        (
            "a byte where hover shows only a type",
            at("= 1\n", 2),
            ReferencesClass::Refused("no name"),
        ),
    ] {
        let (class, _) = empty_beside(Situation::NoProject, byte, true);
        assert_eq!(class, expected, "{what}");
    }
    assert!(
        matches!(
            answers(Situation::NoProject, "Refusals.fs", at("= 1\n", 2)).hover,
            HoverClass::TypeOnly
        ),
        "hover shows only the literal's type"
    );
    // Undecided `#if` symbols and an unused public value in the project that
    // does not evaluate, the last with the declaration left out; and
    // `Inner` in the signature file, which another file may name through
    // the signature, so it gets no list.
    let (undecided, _) = empty_beside(Situation::UndecidedDefines, at("let used", 4), true);
    assert_eq!(
        undecided,
        ReferencesClass::Refused("undecided defines"),
        "undecided #if symbols"
    );
    let (unused, _) = empty_beside(Situation::NotEvaluating, at("unusedPublic", 0), false);
    assert_eq!(unused, ReferencesClass::Empty, "unusedPublic");
    let inner = answers(
        Situation::Signature,
        "Sig.fsi",
        SIGNATURE.find("Inner").unwrap(),
    );
    assert_eq!(
        inner.without_declaration,
        ReferencesClass::Refused("through a signature"),
        "Inner"
    );
    // Every refusal is hover's reason or one of the handler's own.
    for (situation, cursors) in &by_situation {
        for (file, byte, a) in cursors {
            assert!(
                a.with_declaration != ReferencesClass::RefusedOtherwise
                    && a.without_declaration != ReferencesClass::RefusedOtherwise,
                "{situation:?}, {file} at {byte}: {a:?}"
            );
        }
    }
    // No answer is `null`, and none asked for with the declaration is `[]`.
    for (situation, cursors) in &by_situation {
        for (file, byte, a) in cursors {
            assert!(
                a.with_declaration != ReferencesClass::Null
                    && a.with_declaration != ReferencesClass::Empty
                    && a.without_declaration != ReferencesClass::Null,
                "{situation:?}, {file} at {byte}: {a:?}"
            );
        }
    }
    // The unopened and shadowed documents are refused.
    for situation in [Situation::NotOpen, Situation::Shadowed] {
        let classes: BTreeSet<_> = by_situation
            .iter()
            .filter(|(s, _)| *s == situation)
            .flat_map(|(_, cursors)| cursors.iter())
            .flat_map(|(_, _, a)| [a.with_declaration, a.without_declaration])
            .map(ReferencesClass::label)
            .collect();
        assert_eq!(
            classes,
            BTreeSet::from(["refused: no text".to_string()]),
            "{situation:?}"
        );
    }
    // And a list somewhere: a used value.
    assert_eq!(
        answers(Situation::NoProject, "Refusals.fs", at("let used", 4)).with_declaration,
        ReferencesClass::List
    );

    // A refusal says nothing is known that hover or go-to-definition knows.
    // Where its sentence says there is no symbol, no text or no decided code,
    // or gives hover's explanation of why there is no definition, hover is
    // silent, shows only an expression's type or explains, and definition
    // finds nothing. A possible label's sentence says only that
    // find-references can't tell, and hover and definition may know the name;
    // a target used through a signature is known, and its sentence says
    // only that those uses aren't followed.
    let mut contradicted = Vec::new();
    let mut unknown_beside = 0;
    let mut labels_known = 0;
    for (situation, cursors) in &by_situation {
        for (file, byte, a) in cursors {
            for class in [a.with_declaration, a.without_declaration] {
                match class {
                    ReferencesClass::Refused("possible label") => {
                        if a.definition && a.hover == HoverClass::Describes {
                            labels_known += 1;
                        }
                    }
                    ReferencesClass::Refused("through a signature") => {}
                    ReferencesClass::Refused(_) | ReferencesClass::RefusedWithHoversReason => {
                        unknown_beside += 1;
                        if a.definition || a.hover == HoverClass::Describes {
                            contradicted.push(format!("{situation:?}, {file} at {byte}: {a:?}"));
                        }
                    }
                    _ => {}
                }
            }
        }
    }
    assert!(contradicted.is_empty(), "{}", contradicted.join("\n"));
    assert!(unknown_beside > 0, "no refusal that says nothing is known");
    assert!(
        labels_known > 0,
        "no possible label that hover and definition know"
    );
    // `x` in `f (x = true)` in no project: hover describes it and definition
    // finds it, and references refuses it as a possible label.
    let x = answers(Situation::NoProject, "Refusals.fs", at("(x = true)", 1));
    assert_eq!(
        (x.hover.clone(), x.definition, x.with_declaration),
        (
            HoverClass::Describes,
            true,
            ReferencesClass::Refused("possible label")
        ),
        "x"
    );

    check(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/manifests/references_refusals.txt"),
        &Manifest::from_entries(lines).expect("each run is one distinct line"),
        "BORZOI_UPDATE_MANIFESTS=1 nix develop -c cargo test -p borzoi --test all \
         references_refusals::",
    );
}
