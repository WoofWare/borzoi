//! `fcs-dump`'s resident ops under hostile input: the wire, and the files a
//! project-check request names.
//!
//! `fcs-dump`'s `…-batch` ops read one request per line and write one answer
//! line, matched by position, so a request read as none or as several moves
//! every later answer onto the wrong request. A resident child also outlives
//! the files it read, so an answer may come from what a file held before.
//! Two censuses hold the boundary:
//!
//! - **`fcs_dump_wire`** sends every [`hostile::wire::mutations`] entry of a
//!   good request to each op that reads JSON (`file-batch`,
//!   `uses-project-batch`, `xmldoc-batch`, `uses-project-graph-batch`). The
//!   driver ([`BatchChild::try_request`]) must refuse, sending nothing, what
//!   cannot be one request line; everything else it sends. The oracle must
//!   answer each line it reads with one answer, never crash or hang, and stay
//!   in step: the good request sent next gets exactly what a fresh child
//!   gives it. What each line must get is [`expected_for_line`].
//! - **`fcs_dump_project`** puts a small project (two sources and a
//!   referenced assembly) to `uses-project-batch` with each file-system state
//!   at a source's path and at the reference's, each change made to a source
//!   and to the reference between two requests, each hostile name for a
//!   source (alone, and beside its twin), each spelling of a source's path
//!   and of the reference's after a change the stamp does not show, and each
//!   source-text mutation; and, to `file-batch`, a script whose `#r` names
//!   a file in each state (FCS resolves a script's references itself). The
//!   resident child must answer the same request twice alike (a check it
//!   made around a refusal is no answer the second time), and exactly as a
//!   fresh child answers the same world, except that a reference rewritten
//!   under a path the child has read, and named again by that full path, is
//!   refused by the oracle's fixture precondition (fcs-dump's module doc);
//!   and a successful project answer must describe the files as they are,
//!   each record under its own source's path ([`check_records`]). The requests
//!   are fixture requests: a request whose inputs may change
//!   (`inputsMayChange`) is served only as a fresh child's first, so a warm
//!   child refuses it by design. The census also puts each path op
//!   ([`PATH_OPS`]) a hostile first request, a script whose `#r` names a
//!   file in each state or a script under each source-text mutation, and
//!   then a file that uses an assembly no request to it names: the child
//!   must answer that file, twice, as a fresh child answers it alone, and
//!   must decline a first request that names code by an active `#r` or
//!   `#load`, which its check does not read ([`run_path_case`]).
//!
//! Both are `#[ignore]`d because they drive FCS, as this crate's other FCS
//! tests are; the whole-project gate runs them.

use std::collections::BTreeSet;
use std::ffi::OsString;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Mutex;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};

use borzoi_corpus_diff::fcs_dump_command;
use borzoi_oracle_harness::hostile::fs::{Change, HostileFs, State, Unmakeable};
use borzoi_oracle_harness::hostile::name::{self, Name, Rendered};
use borzoi_oracle_harness::hostile::source::{self, Mutation};
use borzoi_oracle_harness::hostile::spelling::{self, Spelling};
use borzoi_oracle_harness::hostile::{Dimension, Entry, coverage, wire};
use borzoi_oracle_harness::{BatchChild, BatchFailure, project_graph};
use serde_json::{Value, json};

/// The bound on one answer. A tiny project checks in a second or two; this
/// bounds "never answers", on a loaded machine.
const ANSWER_TIMEOUT: Duration = Duration::from_secs(300);

/// The bound on one answer to a request line of the wire census, whose
/// project is checked once warm and every other line of which is refused
/// before any check: a line the oracle reads as no request waits this long.
const WIRE_TIMEOUT: Duration = Duration::from_secs(60);

/// The command that regenerates both censuses' manifests.
const REGENERATE: &str = "BORZOI_UPDATE_MANIFESTS=1 cargo test -p borzoi-corpus-diff --test \
                          project_resolution fcs_dump_boundary:: -- --ignored";

/// The `fcs-dump` command for `op`, located once per process.
fn command(op: &str) -> Command {
    fcs_dump_command(op).unwrap_or_else(|e| panic!("locate fcs-dump {op}: {e}"))
}

/// A resident `op` child behind the driver every harness uses, one attempt
/// per request: a retry would hide a hang behind a second child.
fn driver(op: &str) -> BatchChild {
    driver_within(op, ANSWER_TIMEOUT)
}

/// [`driver`], each answer bounded by `timeout`.
fn driver_within(op: &str, timeout: Duration) -> BatchChild {
    let built = command(op);
    let program = built.get_program().to_os_string();
    let args: Vec<OsString> = built.get_args().map(OsString::from).collect();
    BatchChild::with_factory(
        Box::new(move || {
            let mut cmd = Command::new(&program);
            cmd.args(&args);
            cmd
        }),
        format!("fcs-dump {op}"),
        timeout,
        1,
    )
}

/// How long a child whose input is closed may take to exit before it is
/// killed. A child that is killed leaves its runtime's debugger pipes in
/// `TMPDIR` ([`BatchChild::finish`]), and the project census starts one per
/// case.
const EXIT_GRACE: Duration = Duration::from_secs(30);

/// A fresh `op` child's answer to `request`: what no earlier request can
/// have influenced.
fn fresh_answer(op: &str, request: &str) -> Result<String, BatchFailure> {
    let mut child = driver(op);
    let answer = child.try_request(request);
    child.finish(EXIT_GRACE);
    answer
}

/// The message of a refusal (`{"BatchError": …}`), or `None` for an answer.
///
/// # Panics
///
/// If the line is not one JSON object: the oracle wrote something that is no
/// answer at all.
fn refusal(line: &str) -> Option<String> {
    let value: Value =
        serde_json::from_str(line).unwrap_or_else(|e| panic!("an answer is JSON ({e}): {line}"));
    let object = value
        .as_object()
        .unwrap_or_else(|| panic!("an answer is an object: {line}"));
    object.get("BatchError").map(|message| {
        assert_eq!(object.len(), 1, "a refusal holds only its message: {line}");
        let message = message
            .as_str()
            .unwrap_or_else(|| panic!("a refusal's message is text: {line}"));
        assert!(
            !message.trim().is_empty(),
            "a refusal names its reason: {line}"
        );
        message.to_owned()
    })
}

// ---------------------------------------------------------------------------
// The wire.
// ---------------------------------------------------------------------------

/// An `fcs-dump` child spoken to in raw bytes, for the lines no driver should
/// send: what the oracle does with them is the oracle's half of the contract.
struct RawChild {
    child: Child,
    /// The lines to write, taken by a thread that owns the child's input: a
    /// child that stops reading then blocks that thread, and the wait for
    /// its answer ([`RawChild::answer`]) still ends. `None` only while the
    /// child is dropped.
    requests: Option<Sender<Vec<u8>>>,
    answers: Receiver<String>,
}

impl RawChild {
    fn spawn(op: &str) -> Self {
        let mut cmd = command(op);
        cmd.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit());
        let mut child = borzoi_spawn::spawn_serialised(&mut cmd)
            .unwrap_or_else(|e| panic!("start fcs-dump {op}: {e}"));
        let mut stdin = child.stdin.take().expect("piped stdin");
        let stdout = child.stdout.take().expect("piped stdout");
        let (requests, lines) = mpsc::channel::<Vec<u8>>();
        std::thread::spawn(move || {
            for line in lines {
                if stdin.write_all(&line).and_then(|()| stdin.flush()).is_err() {
                    break;
                }
            }
        });
        let (tx, answers) = mpsc::channel();
        std::thread::spawn(move || {
            let mut reader = BufReader::new(stdout);
            loop {
                let mut line = String::new();
                match reader.read_line(&mut line) {
                    Ok(0) | Err(_) => break,
                    Ok(_) => {
                        if tx.send(line).is_err() {
                            break;
                        }
                    }
                }
            }
        });
        RawChild {
            child,
            requests: Some(requests),
            answers,
        }
    }

    /// Write `bytes` and a line feed. A write that fails or never ends shows
    /// as an answer that does not come.
    fn send(&mut self, bytes: &[u8]) {
        let requests = self.requests.as_ref().expect("a live child");
        let _ = requests.send([bytes, b"\n"].concat());
    }

    /// The next answer line.
    fn answer(&self) -> Result<String, String> {
        match self.answers.recv_timeout(WIRE_TIMEOUT) {
            Ok(line) => Ok(line),
            Err(RecvTimeoutError::Timeout) => Err(format!("no answer within {WIRE_TIMEOUT:?}")),
            Err(RecvTimeoutError::Disconnected) => Err("the oracle closed its output".into()),
        }
    }

    /// Whether an answer is waiting that no line asked for.
    fn stray(&self) -> Option<String> {
        self.answers.recv_timeout(Duration::from_millis(200)).ok()
    }
}

impl Drop for RawChild {
    /// Close the child's input and let it exit ([`EXIT_GRACE`]), killing it
    /// only if it does not.
    fn drop(&mut self) {
        drop(self.requests.take());
        let deadline = Instant::now() + EXIT_GRACE;
        while Instant::now() < deadline {
            if !matches!(self.child.try_wait(), Ok(None)) {
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// The lines the oracle reads from `bytes` and the line feed after them: a
/// line ends at a line feed, and a carriage return just before one is the
/// line end's. A carriage return anywhere else is part of the line (JSON
/// whitespace, between tokens).
fn oracle_lines(bytes: &[u8]) -> Vec<Vec<u8>> {
    let terminated: Vec<u8> = [bytes, b"\n"].concat();
    let mut lines: Vec<Vec<u8>> = terminated
        .split(|b| *b == b'\n')
        .map(|line| line.strip_suffix(b"\r").unwrap_or(line).to_vec())
        .collect();
    // What follows the last line feed is no line.
    lines.pop();
    lines
}

/// Whether the driver must refuse `text`: it is no request line, being blank
/// (as .NET's `String.Trim` sees blankness) or holding a line feed or a
/// carriage return (each a line end to some line reader).
fn not_one_line(text: &str) -> bool {
    text.trim().is_empty() || text.contains(['\n', '\r'])
}

/// The fields every op takes that may be left out, with the value leaving one
/// out means. A good request carries each at that value, so that leaving one
/// out is the same request.
fn default_of(field: &str) -> Option<Value> {
    match field {
        "refs" | "defines" => Some(json!([])),
        "langversion" => Some(Value::Null),
        "exclusiveRefs" => Some(json!(false)),
        _ => None,
    }
}

/// What a line the oracle reads must get.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Expect {
    /// A refusal on that line.
    Error,
    /// The good request's answer: the line is the good request, or differs
    /// from it only by leaving out a field at its default.
    SameAnswer,
}

/// What the oracle owes `line`, one of the lines of a mutation of
/// `dimension` derived from the request `good`.
///
/// Every dimension is refused except where the line is the good request
/// (one of the two requests a [`Dimension::MultiLine`] entry puts on one
/// line, or the request with a carriage return between its tokens, which is
/// JSON whitespace) or leaves out an optional field the good request holds
/// at its default ([`Dimension::MissingField`], [`default_of`]). In
/// particular a line with Unicode whitespace around the JSON is refused, not
/// trimmed: a reader that trims takes it for a request that a strict one
/// refuses.
fn expected_for_line(dimension: Dimension, line: &[u8], good: &Value) -> Expect {
    match dimension {
        Dimension::MultiLine
            if serde_json::from_slice::<Value>(line).ok().as_ref() == Some(good) =>
        {
            Expect::SameAnswer
        }
        Dimension::MissingField => {
            let mutated: Value = serde_json::from_slice(line).expect("a missing field is JSON");
            let missing: Vec<&String> = good
                .as_object()
                .expect("an object")
                .keys()
                .filter(|k| mutated.get(k.as_str()).is_none())
                .collect();
            assert_eq!(missing.len(), 1, "one field is left out: {mutated}");
            let field = missing[0];
            if default_of(field).as_ref() == good.get(field.as_str()) {
                Expect::SameAnswer
            } else {
                Expect::Error
            }
        }
        _ => Expect::Error,
    }
}

/// Hold `answer`, to the line it answered, to what the line is owed.
fn check_line(answer: &str, expect: Expect, good_answer: &str) -> Result<&'static str, String> {
    match (expect, refusal(answer)) {
        (Expect::Error, Some(_)) => Ok("error"),
        (Expect::SameAnswer, None) if answer == good_answer => Ok("same-answer"),
        (expect, _) => Err(format!("expected {expect:?}, got {}", answer.trim_end())),
    }
}

/// One op that reads a JSON request, its good request over `files`, and the
/// fields an answer to it holds.
struct JsonOp {
    name: &'static str,
    good: fn(&[String]) -> Value,
    payload: &'static [&'static str],
}

const JSON_OPS: &[JsonOp] = &[
    JsonOp {
        name: "file-batch",
        good: |files| json!({"kind": "uses", "path": files[0], "refs": [], "langversion": null}),
        payload: &["Uses"],
    },
    JsonOp {
        name: "uses-project-batch",
        good: |files| json!({"paths": files, "refs": [], "defines": [], "langversion": null, "exclusiveRefs": false}),
        payload: &["Files", "Diagnostics"],
    },
    JsonOp {
        name: "xmldoc-batch",
        good: |files| json!({"paths": files, "refs": [], "defines": [], "langversion": null, "exclusiveRefs": false}),
        payload: &["Files", "Diagnostics"],
    },
    JsonOp {
        name: "uses-project-graph-batch",
        good: |files| {
            json!({
                "op": "check",
                "projects": [{
                    "id": "a", "assemblyName": "A", "target": "library", "langVersion": "10.0",
                    "sources": files, "defines": [],
                    "references": project_graph::framework_references()
                        .iter()
                        .map(|dll| json!({"dll": dll}))
                        .collect::<Vec<_>>()
                }],
                "check": "a"
            })
        },
        payload: &["Files", "Diagnostics", "Referenced"],
    },
];

/// Send every wire mutation of each op's good request, through the driver and
/// straight to the oracle, and hold both to the contract in the module docs.
#[test]
#[ignore = "builds/runs FCS; use --ignored for oracle smoke"]
fn every_hostile_request_line_is_refused_on_its_line_and_the_oracle_stays_in_step() {
    let census = coverage::open(file!(), "fcs_dump_wire", &[]);
    let fs = HostileFs::new();
    let a = fs
        .place(
            "src",
            &plain("A", ".fs"),
            State::Regular,
            b"module A\nlet a : int = 1\n",
        )
        .expect("a plain source")
        .path;
    let lib = fs
        .place(
            "src",
            &plain("Lib", ".fs"),
            State::Regular,
            b"module Lib\nlet b = A.a + 1\n",
        )
        .expect("a plain source")
        .path;
    let files = vec![text_of(&a), text_of(&lib)];
    let mut failures = Vec::new();
    for op in JSON_OPS {
        let good = (op.good)(&files);
        let good_line = good.to_string();
        let good_answer = fresh_answer(op.name, &good_line)
            .unwrap_or_else(|e| panic!("{}: the good request: {e}", op.name));
        assert_eq!(
            refusal(&good_answer),
            None,
            "{}: the good request is answered",
            op.name
        );
        // Every later answer is held to this one, so it must be an answer.
        let answered: Value = serde_json::from_str(&good_answer).expect("an answer is JSON");
        for field in op.payload {
            assert!(
                answered.get(field).is_some_and(Value::is_array),
                "{}: the answer to the good request holds {field}: {good_answer}",
                op.name
            );
        }
        // Each child's first line is the good request: a reader may treat
        // the first bytes of its input apart (a byte order mark there is no
        // part of any line).
        let mut through_driver = driver_within(op.name, WIRE_TIMEOUT);
        let mut raw = RawChild::spawn(op.name);
        raw.send(good_line.as_bytes());
        for (child, answer) in [
            (
                "driver",
                through_driver
                    .try_request(&good_line)
                    .map_err(|e| e.to_string()),
            ),
            ("raw", raw.answer()),
        ] {
            assert_eq!(
                answer.as_deref(),
                Ok(good_answer.as_str()),
                "{}: the {child} child answers the good request as a fresh one does",
                op.name
            );
        }
        census.reached(&BTreeSet::new(), "same-answer");

        for entry in wire::mutations(&good).entries() {
            let label = format!(
                "{} {} ({}): {:?}",
                op.name,
                entry.dimension,
                entry.why,
                String::from_utf8_lossy(&entry.value)
            );
            match wire_case(
                &mut through_driver,
                &mut raw,
                entry,
                &good,
                &good_line,
                &good_answer,
            ) {
                Ok(outcome) => census.reached(&BTreeSet::from([entry.dimension]), &outcome),
                Err(why) => {
                    failures.push(format!("{label}: {why}"));
                    // A child out of step answers every later request wrongly.
                    through_driver = driver_within(op.name, WIRE_TIMEOUT);
                    raw = RawChild::spawn(op.name);
                    raw.send(good_line.as_bytes());
                    let _ = through_driver.try_request(&good_line);
                    let _ = raw.answer();
                }
            }
        }
        through_driver.finish(EXIT_GRACE);
    }
    assert!(
        failures.is_empty(),
        "{} hostile request lines broke the contract:\n  {}",
        failures.len(),
        failures.join("\n  ")
    );
    census.finish(REGENERATE);
}

/// One wire mutation through the driver and, where the driver refuses it or
/// cannot carry it, straight to the oracle; then the good request to each
/// child that saw it. The outcome is `<driver>:<oracle>`.
fn wire_case(
    through_driver: &mut BatchChild,
    raw: &mut RawChild,
    entry: &Entry<Vec<u8>>,
    good: &Value,
    good_line: &str,
    good_answer: &str,
) -> Result<String, String> {
    let lines = oracle_lines(&entry.value);
    let text = std::str::from_utf8(&entry.value).ok();
    let driver_verdict = match text {
        // A request that is not text is one the driver's API cannot hold.
        None => "unsendable",
        Some(text) => match (not_one_line(text), through_driver.try_request(text)) {
            (true, Err(BatchFailure::NotOneLine)) => "refused",
            (true, other) => {
                return Err(format!(
                    "the driver must refuse a request that is not one line, and got {other:?}"
                ));
            }
            (false, Ok(answer)) => {
                assert_eq!(lines.len(), 1, "one line");
                let expect = expected_for_line(entry.dimension, &lines[0], good);
                let verdict = check_line(&answer, expect, good_answer)
                    .map_err(|why| format!("through the driver: {why}"))?;
                after_good(
                    through_driver
                        .try_request(good_line)
                        .map_err(|e| e.to_string()),
                    good_answer,
                    "driver",
                )?;
                return Ok(format!("sent:{verdict}"));
            }
            (false, Err(e)) => return Err(format!("the driver failed: {e}")),
        },
    };
    // The driver sent nothing: its next request must find the child in step.
    after_good(
        through_driver
            .try_request(good_line)
            .map_err(|e| e.to_string()),
        good_answer,
        "driver",
    )?;
    raw.send(&entry.value);
    let mut verdicts = BTreeSet::new();
    for (i, line) in lines.iter().enumerate() {
        let answer = raw
            .answer()
            .map_err(|why| format!("line {i} of {}: {why}", lines.len()))?;
        let expect = expected_for_line(entry.dimension, line, good);
        verdicts.insert(
            check_line(&answer, expect, good_answer)
                .map_err(|why| format!("line {i} {:?}: {why}", String::from_utf8_lossy(line)))?,
        );
    }
    raw.send(good_line.as_bytes());
    after_good(raw.answer(), good_answer, "raw")?;
    if let Some(stray) = raw.stray() {
        return Err(format!("an answer no line asked for: {}", stray.trim_end()));
    }
    let oracle = if verdicts.len() == 1 {
        verdicts.into_iter().next().expect("one").to_owned()
    } else {
        "per-line".to_owned()
    };
    Ok(format!("{driver_verdict}:{oracle}"))
}

/// Hold the answer to the good request, sent after a hostile line, to a fresh
/// child's.
fn after_good(
    answer: Result<String, String>,
    good_answer: &str,
    child: &str,
) -> Result<(), String> {
    match answer {
        Ok(answer) if answer == good_answer => Ok(()),
        Ok(answer) => Err(format!(
            "the {child} child, asked the good request next, answered otherwise than a fresh \
             child: {}",
            answer.trim_end()
        )),
        Err(why) => Err(format!(
            "the {child} child, asked the good request next, did not answer: {why}"
        )),
    }
}

// ---------------------------------------------------------------------------
// The files of a project-check request.
// ---------------------------------------------------------------------------

/// The first source: what the second uses.
const A_FS: &[u8] = b"module A\nlet a : int = 1\n";
/// The second source, which uses the first and the reference.
const LIB_FS: &[u8] =
    b"module Lib\nlet b = A.a + 1\nlet t = typeof<System.CommandLine.RootCommand>\n";
/// [`LIB_FS`] rewritten to other bytes of the same length: another binding.
const LIB_FS_REWRITTEN: &[u8] =
    b"module Lib\nlet c = A.a + 1\nlet t = typeof<System.CommandLine.RootCommand>\n";
/// [`LIB_FS`] rewritten to bytes of another length.
const LIB_FS_RESIZED: &[u8] =
    b"module Lib\nlet longer = A.a + 1\nlet t = typeof<System.CommandLine.RootCommand>\n";
/// A script whose `#r` names `Hostile.dll` beside it, which
/// [`Case::ScriptReferenceState`] puts in each state, and which uses a type
/// of the assembly, so that an answer shows whether FCS read it.
const SCRIPT_REFERENCING: &[u8] =
    b"#r \"Hostile.dll\"\nlet t = typeof<System.CommandLine.RootCommand>\n";
/// A source beside a hostile name's twin.
const TWIN_FS: &[u8] = b"module Twin\nlet z = 0\n";
/// The ops that read one bare path per line and check that file alone.
const PATH_OPS: &[&str] = &["attrs-batch", "uses-census-batch", "types-census-batch"];
/// The script a [`Previous::Mutation`] mutates.
const PREVIOUS_FSX: &[u8] = b"let z = 1\n";
/// The file each path case asks about after its first request: it uses a
/// type of the [`reference_assembly`], which no request to a path op names,
/// so that an answer shows whether the check read the assembly.
const USES_REFERENCE_FS: &[u8] = b"module Uses\nlet r = System.CommandLine.RootCommand(\"d\")\n";
/// What follows each source mutation: a declaration FCS reports an error in.
/// Text before it that moves the positions FCS reports (a line directive)
/// moves the error out of the file's record or past its last line, which
/// [`check_records`] sees.
const SENTINEL: &[u8] = b"\nmodule HostileSentinel =\n    let sentinel : int = \"\"\n";
/// The declaration in [`SENTINEL`] FCS reports its error (FS0001) on.
const SENTINEL_LINE: &[u8] = b"let sentinel : int";

/// The name of the assembly the project references.
const REFERENCE_ASSEMBLY_NAME: &str = "System.CommandLine";

/// The assembly the project references: `System.CommandLine`, which no
/// framework reference holds, from the SDK's own directory.
fn reference_assembly() -> &'static [u8] {
    static BYTES: std::sync::OnceLock<Vec<u8>> = std::sync::OnceLock::new();
    BYTES.get_or_init(|| {
        let root = std::env::var_os("DOTNET_ROOT")
            .map(PathBuf::from)
            .expect("DOTNET_ROOT unset (run under `nix develop`)");
        let sdk = root.join("sdk");
        let mut found: Vec<PathBuf> = std::fs::read_dir(&sdk)
            .unwrap_or_else(|e| panic!("list {}: {e}", sdk.display()))
            .map(|e| e.expect("an entry").path().join("System.CommandLine.dll"))
            .filter(|p| p.is_file())
            .collect();
        found.sort();
        let dll = found
            .first()
            .unwrap_or_else(|| panic!("no System.CommandLine.dll under {}", sdk.display()));
        std::fs::read(dll).unwrap_or_else(|e| panic!("read {}: {e}", dll.display()))
    })
}

/// The suffix of every metadata string the renamed assembly changes.
const RENAMED_FROM: &[u8] = b"RootCommand\0";
const RENAMED_TO: &[u8] = b"XootCommand\0";

/// [`reference_assembly`] with `RootCommand` renamed, in the same number of
/// bytes: the type [`LIB_FS`] names is gone.
fn renamed_assembly() -> Vec<u8> {
    let original = reference_assembly();
    let mut out = Vec::with_capacity(original.len());
    let mut i = 0;
    let mut renamed = 0;
    while i < original.len() {
        if original[i..].starts_with(RENAMED_FROM) {
            out.extend(RENAMED_TO);
            i += RENAMED_FROM.len();
            renamed += 1;
        } else {
            out.push(original[i]);
            i += 1;
        }
    }
    assert!(renamed > 0, "the assembly names RootCommand");
    out
}

/// [`renamed_assembly`] with bytes after the image: another length.
fn renamed_padded_assembly() -> Vec<u8> {
    let mut out = renamed_assembly();
    out.extend(std::iter::repeat_n(0, 4096));
    out
}

/// The plain name `stem` `ext`.
fn plain(stem: &str, ext: &str) -> Rendered {
    Name {
        parts: name::PLAIN,
        twin: None,
    }
    .render(stem, ext)
}

/// A path as the request's JSON carries it.
///
/// # Panics
///
/// If it is not UTF-8: JSON holds no such path, and the census excludes the
/// names that make one.
fn text_of(path: impl AsRef<std::ffi::OsStr>) -> String {
    path.as_ref()
        .to_str()
        .unwrap_or_else(|| panic!("{:?} is no text", path.as_ref()))
        .to_owned()
}

/// One case of the project census, as data: which file is made hostile, and
/// how.
#[derive(Debug, Clone, Copy)]
enum Case {
    /// The project as it is.
    Plain,
    /// The second source in a state.
    SourceState(State),
    /// The reference in a state.
    ReferenceState(State),
    /// The second source changed after a first request.
    SourceChange(Change),
    /// The reference changed after a first request.
    ReferenceChange(Change),
    /// The second source under a hostile name.
    SourceName(&'static Entry<Name>),
    /// The second source under a hostile name, beside a source under the
    /// name's twin.
    SourceTwins(&'static Entry<Name>),
    /// The second source rewritten after a first request, then named by a
    /// hostile spelling.
    SourceSpelling(&'static Entry<Spelling>),
    /// The reference rewritten after a first request, then named by a hostile
    /// spelling.
    ReferenceSpelling(&'static Entry<Spelling>),
    /// The second source mutated after a first request.
    SourceMutation(&'static Entry<Mutation>),
    /// The second source a script (`.fsx`), mutated after a first request: a
    /// script reads `#r` and `#load` where a compiled source refuses them.
    ScriptMutation(&'static Entry<Mutation>),
    /// A script whose `#r` names a file in a state, checked by `file-batch`,
    /// which resolves a script's references itself (so FCS opens the file).
    ScriptReferenceState(State),
    /// A path op asked about [`USES_REFERENCE_FS`] after a hostile first
    /// request ([`run_path_case`]).
    Path(PathCase),
}

/// A path op, and the first request a child of it is asked.
#[derive(Debug, Clone, Copy)]
struct PathCase {
    op: &'static str,
    previous: Previous,
}

/// The first request of a [`PathCase`]: a script beside `Hostile.dll`.
#[derive(Debug, Clone, Copy)]
enum Previous {
    /// [`SCRIPT_REFERENCING`], whose `#r` names `Hostile.dll`, the assembly
    /// in a state.
    ReferenceState(State),
    /// [`PREVIOUS_FSX`] mutated, the assembly readable.
    Mutation(&'static Entry<Mutation>),
}

impl Case {
    fn hostile(&self) -> BTreeSet<Dimension> {
        let one = |d: Dimension| BTreeSet::from([d]);
        match self {
            Case::Plain => BTreeSet::new(),
            Case::SourceState(s) | Case::ReferenceState(s) | Case::ScriptReferenceState(s) => {
                one(s.dimension())
            }
            Case::SourceChange(c) | Case::ReferenceChange(c) => one(c.dimension()),
            Case::SourceName(e) | Case::SourceTwins(e) => one(e.dimension),
            Case::SourceSpelling(e) | Case::ReferenceSpelling(e) => one(e.dimension),
            Case::SourceMutation(e) | Case::ScriptMutation(e) => one(e.dimension),
            Case::Path(PathCase { previous, .. }) => match previous {
                Previous::ReferenceState(s) => one(s.dimension()),
                Previous::Mutation(e) => one(e.dimension),
            },
        }
    }

    /// Every case.
    fn all() -> Vec<Case> {
        let mut cases = vec![Case::Plain];
        cases.extend(State::ALL.iter().map(|s| Case::SourceState(*s)));
        cases.extend(State::ALL.iter().map(|s| Case::ReferenceState(*s)));
        cases.extend(State::ALL.iter().map(|s| Case::ScriptReferenceState(*s)));
        cases.extend(Change::ALL.iter().map(|c| Case::SourceChange(*c)));
        cases.extend(Change::ALL.iter().map(|c| Case::ReferenceChange(*c)));
        for entry in name::alphabet().entries() {
            // JSON holds no path that is not text.
            if entry.dimension == Dimension::NonUtf8 || !entry.value.varies("Lib", ".fs") {
                continue;
            }
            cases.push(Case::SourceName(entry));
            if entry.value.twin.is_some() {
                cases.push(Case::SourceTwins(entry));
            }
        }
        for entry in spelling::alphabet().entries() {
            cases.push(Case::SourceSpelling(entry));
            cases.push(Case::ReferenceSpelling(entry));
        }
        // A mutation that leaves the source as it was is no draw of its
        // dimension.
        let lib = std::str::from_utf8(LIB_FS).expect("text");
        let varying = || {
            source::alphabet()
                .entries()
                .iter()
                .filter(move |e| e.value.varies(lib))
        };
        cases.extend(varying().map(Case::SourceMutation));
        cases.extend(varying().map(Case::ScriptMutation));
        let previous_fsx = std::str::from_utf8(PREVIOUS_FSX).expect("text");
        for &op in PATH_OPS {
            let path = |previous| Case::Path(PathCase { op, previous });
            cases.extend(
                State::ALL
                    .iter()
                    .map(|s| path(Previous::ReferenceState(*s))),
            );
            cases.extend(
                source::alphabet()
                    .entries()
                    .iter()
                    .filter(|e| e.value.varies(previous_fsx))
                    .map(|e| path(Previous::Mutation(e))),
            );
        }
        cases
    }
}

/// What a case's request names, and what each source holds when the request
/// is answered.
struct World {
    fs: HostileFs,
    /// The op both children are asked through.
    op: &'static str,
    /// The request a resident child is asked first, if the case has one.
    prime: Option<String>,
    /// The request both children are asked.
    request: String,
    /// What each source of `request` holds, or `None` where it holds no text
    /// a source is read from (missing, a FIFO, a device, a directory): a
    /// successful answer then is wrong.
    texts: Vec<Option<Vec<u8>>>,
}

/// The request over `paths` and `refs`, every optional field at its default.
fn project_request(paths: &[String], refs: &[String]) -> String {
    json!({"paths": paths, "refs": refs, "defines": [], "langversion": null, "exclusiveRefs": false})
        .to_string()
}

/// The text a reader of `state`, made with `content`, finds.
fn text_in(state: State, content: &[u8]) -> Option<Vec<u8>> {
    match state {
        State::Regular
        | State::Symlink
        | State::SymlinkOutOfTree
        | State::Unreadable
        | State::ReadOnly => Some(content.to_vec()),
        State::Empty => Some(Vec::new()),
        State::CharDevice
        | State::Fifo
        | State::Socket
        | State::DanglingSymlink
        | State::SymlinkLoop
        | State::Directory
        | State::Missing => None,
    }
}

/// The change a case makes between its two requests, returning what each
/// source then holds.
type Mutate = Box<dyn FnOnce(&HostileFs) -> Result<Vec<Option<Vec<u8>>>, Unmakeable>>;

/// The project made plain except where `case` says, and the change the case
/// makes between its two requests: [`run_case`] applies it after the
/// resident child has answered the first.
fn build(case: Case) -> Result<(World, Option<Mutate>), Unmakeable> {
    let fs = HostileFs::new();
    let a = text_of(
        &fs.place("src", &plain("A", ".fs"), State::Regular, A_FS)?
            .path,
    );
    let place_lib = |state: State, content: &[u8]| -> Result<String, Unmakeable> {
        Ok(text_of(
            &fs.place("src", &plain("Lib", ".fs"), state, content)?.path,
        ))
    };
    let place_ref = |state: State, content: &[u8]| -> Result<String, Unmakeable> {
        Ok(text_of(
            &fs.place("refs", &plain("Ref", ".dll"), state, content)?
                .path,
        ))
    };
    let plain_texts = plain_texts_owned;
    let (prime, request, texts, change): (Option<String>, String, _, Option<Mutate>) = match case {
        Case::Plain => {
            let lib = place_lib(State::Regular, LIB_FS)?;
            let dll = place_ref(State::Regular, reference_assembly())?;
            (
                None,
                project_request(&[a, lib], &[dll]),
                plain_texts(),
                None,
            )
        }
        Case::SourceState(state) => {
            let lib = place_lib(state, LIB_FS)?;
            let dll = place_ref(State::Regular, reference_assembly())?;
            (
                None,
                project_request(&[a, lib], &[dll]),
                vec![Some(A_FS.to_vec()), text_in(state, LIB_FS)],
                None,
            )
        }
        Case::ReferenceState(state) => {
            let lib = place_lib(State::Regular, LIB_FS)?;
            let dll = place_ref(state, reference_assembly())?;
            (
                None,
                project_request(&[a, lib], &[dll]),
                plain_texts(),
                None,
            )
        }
        Case::SourceChange(change) => {
            let initial = if change == Change::Appears {
                State::Missing
            } else {
                State::Regular
            };
            let lib = place_lib(initial, LIB_FS)?;
            let dll = place_ref(State::Regular, reference_assembly())?;
            let request = project_request(&[a, lib.clone()], &[dll]);
            let (new, after): (&[u8], Option<Vec<u8>>) = match change {
                Change::SameStampRewrite | Change::SameStampReplace => {
                    (LIB_FS_REWRITTEN, Some(LIB_FS_REWRITTEN.to_vec()))
                }
                Change::SameStampResize => (LIB_FS_RESIZED, Some(LIB_FS_RESIZED.to_vec())),
                Change::Appears => (LIB_FS, Some(LIB_FS.to_vec())),
                Change::Disappears => (b"", None),
            };
            (
                Some(request.clone()),
                request,
                Vec::new(),
                Some(Box::new(move |fs: &HostileFs| {
                    fs.change(Path::new(&lib), change, new)?;
                    Ok(vec![Some(A_FS.to_vec()), after])
                })),
            )
        }
        Case::ReferenceChange(change) => {
            let lib = place_lib(State::Regular, LIB_FS)?;
            let initial = if change == Change::Appears {
                State::Missing
            } else {
                State::Regular
            };
            let dll = place_ref(initial, reference_assembly())?;
            let request = project_request(&[a, lib], std::slice::from_ref(&dll));
            let new = match change {
                Change::SameStampRewrite | Change::SameStampReplace => renamed_assembly(),
                Change::SameStampResize => renamed_padded_assembly(),
                Change::Appears => reference_assembly().to_vec(),
                Change::Disappears => Vec::new(),
            };
            (
                Some(request.clone()),
                request,
                Vec::new(),
                Some(Box::new(move |fs: &HostileFs| {
                    fs.change(Path::new(&dll), change, &new)?;
                    Ok(vec![Some(A_FS.to_vec()), Some(LIB_FS.to_vec())])
                })),
            )
        }
        Case::SourceName(entry) => {
            let lib = text_of(
                &fs.place(
                    "src",
                    &entry.value.render("Lib", ".fs"),
                    State::Regular,
                    LIB_FS,
                )?
                .path,
            );
            let dll = place_ref(State::Regular, reference_assembly())?;
            (
                None,
                project_request(&[a, lib], &[dll]),
                plain_texts(),
                None,
            )
        }
        Case::SourceTwins(entry) => {
            let hostile_name = entry.value.render("Lib", ".fs");
            let twin_name = entry.value.twin("Lib", ".fs").expect("a twinned name");
            fs.holds_apart(&hostile_name, &twin_name)?;
            let twin = text_of(&fs.place("src", &twin_name, State::Regular, TWIN_FS)?.path);
            let lib = text_of(&fs.place("src", &hostile_name, State::Regular, LIB_FS)?.path);
            let dll = place_ref(State::Regular, reference_assembly())?;
            (
                None,
                project_request(&[a, twin, lib], &[dll]),
                vec![
                    Some(A_FS.to_vec()),
                    Some(TWIN_FS.to_vec()),
                    Some(LIB_FS.to_vec()),
                ],
                None,
            )
        }
        Case::SourceSpelling(entry) => {
            let lib = place_lib(State::Regular, LIB_FS)?;
            let dll = place_ref(State::Regular, reference_assembly())?;
            spelling::prepare(&fs, "src");
            let spelt = spelt(&fs, entry, "src", "Lib.fs");
            let prime = project_request(&[a.clone(), lib.clone()], std::slice::from_ref(&dll));
            (
                Some(prime),
                project_request(&[a, spelt], &[dll]),
                Vec::new(),
                Some(Box::new(move |fs: &HostileFs| {
                    fs.change(Path::new(&lib), Change::SameStampRewrite, LIB_FS_REWRITTEN)?;
                    Ok(vec![Some(A_FS.to_vec()), Some(LIB_FS_REWRITTEN.to_vec())])
                })),
            )
        }
        Case::ReferenceSpelling(entry) => {
            let lib = place_lib(State::Regular, LIB_FS)?;
            let dll = place_ref(State::Regular, reference_assembly())?;
            spelling::prepare(&fs, "refs");
            let spelt = spelt(&fs, entry, "refs", "Ref.dll");
            let prime = project_request(&[a.clone(), lib.clone()], std::slice::from_ref(&dll));
            (
                Some(prime),
                project_request(&[a, lib], &[spelt]),
                Vec::new(),
                Some(Box::new(move |fs: &HostileFs| {
                    fs.change(
                        Path::new(&dll),
                        Change::SameStampRewrite,
                        &renamed_assembly(),
                    )?;
                    Ok(plain_texts_owned())
                })),
            )
        }
        Case::SourceMutation(entry) | Case::ScriptMutation(entry) => {
            let lib = match case {
                Case::ScriptMutation(_) => text_of(
                    &fs.place("src", &plain("Lib", ".fsx"), State::Regular, LIB_FS)?
                        .path,
                ),
                _ => place_lib(State::Regular, LIB_FS)?,
            };
            let dll = place_ref(State::Regular, reference_assembly())?;
            let request = project_request(&[a, lib.clone()], &[dll]);
            let mutated = [
                entry
                    .value
                    .apply(std::str::from_utf8(LIB_FS).expect("text")),
                SENTINEL.to_vec(),
            ]
            .concat();
            (
                Some(request.clone()),
                request,
                Vec::new(),
                Some(Box::new(move |_: &HostileFs| {
                    // The file is the fixture's own, in its own tree.
                    std::fs::write(&lib, &mutated).expect("write the mutated source");
                    Ok(vec![Some(A_FS.to_vec()), Some(mutated)])
                })),
            )
        }
        Case::ScriptReferenceState(state) => {
            fs.place(
                "src",
                &plain("Hostile", ".dll"),
                state,
                reference_assembly(),
            )?;
            let script = text_of(
                &fs.place(
                    "src",
                    &plain("Refs", ".fsx"),
                    State::Regular,
                    SCRIPT_REFERENCING,
                )?
                .path,
            );
            (
                None,
                json!({"kind": "uses", "path": script, "refs": []}).to_string(),
                Vec::new(),
                None,
            )
        }
        Case::Path(_) => unreachable!("run_path_case makes a path case's files"),
    };
    let op = match case {
        Case::ScriptReferenceState(_) => "file-batch",
        _ => "uses-project-batch",
    };
    Ok((
        World {
            fs,
            op,
            prime,
            request,
            texts,
        },
        change,
    ))
}

fn plain_texts_owned() -> Vec<Option<Vec<u8>>> {
    vec![Some(A_FS.to_vec()), Some(LIB_FS.to_vec())]
}

/// `entry`'s spelling of the file `name` in the directory `dir` of `fs`'s
/// tree. A relative spelling is written relative to the working directory
/// the children inherit (this process's), climbing to the root and down to
/// the tree, so that it names the file; every other one is written after the
/// tree's absolute path.
fn spelt(fs: &HostileFs, entry: &Entry<Spelling>, dir: &str, name: &str) -> String {
    let spelt = if entry.dimension == Dimension::Relative {
        let cwd = std::env::current_dir()
            .and_then(|d| d.canonicalize())
            .expect("the working directory");
        let climb = "../".repeat(cwd.components().count() - 1);
        let tree = fs.tree().strip_prefix("/").expect("an absolute tree");
        let mut out = OsString::from(format!("{climb}{}/", text_of(tree)));
        out.push(entry.value.relative(dir, name));
        out
    } else {
        entry.value.absolute(fs.tree(), dir, name)
    };
    text_of(spelt)
}

/// Every count of line ends a reader may see in `text`: a line feed, a
/// carriage return, and the two together each end one. One more than that is
/// the last line a range in the file can start on.
fn last_line(text: &[u8]) -> usize {
    let mut lines = 1;
    let mut i = 0;
    while i < text.len() {
        match text[i] {
            b'\n' => lines += 1,
            b'\r' => {
                lines += 1;
                if text.get(i + 1) == Some(&b'\n') {
                    i += 1;
                }
            }
            _ => {}
        }
        i += 1;
    }
    lines
}

/// The module a source declares on its first line, after any byte order
/// mark.
fn declared_module(text: &[u8]) -> Option<String> {
    let text = std::str::from_utf8(text).ok()?;
    let first = text.trim_start_matches('\u{feff}').lines().next()?;
    let name = first.strip_prefix("module ")?.trim();
    (!name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric())).then(|| name.to_owned())
}

/// The text of each entry of the array `field` of `request`.
fn strings_of(request: &str, field: &str) -> Vec<String> {
    let request: Value = serde_json::from_str(request).expect("a request is JSON");
    request[field]
        .as_array()
        .unwrap_or_else(|| panic!("the request holds {field}: {request}"))
        .iter()
        .map(|v| v.as_str().expect("text").to_owned())
        .collect()
}

/// What .NET's `Path.GetFullPath` makes of `path` on Unix, which is the name
/// a record gives its source and the oracle's fixture precondition gives a
/// reference: the path read against the working directory
/// (the children inherit this process's) unless it is rooted, each run of
/// separators one separator, each `.` segment gone, and each `..` segment
/// gone with the segment before it. A separator that ends the path stays.
fn full_path(path: &str) -> String {
    let rooted = if path.starts_with('/') {
        path.to_owned()
    } else {
        let cwd = std::env::current_dir().expect("the working directory");
        format!("{}/{path}", text_of(cwd))
    };
    let mut segments: Vec<&str> = Vec::new();
    for segment in rooted.split('/') {
        match segment {
            "" | "." => {}
            ".." => {
                segments.pop();
            }
            other => segments.push(other),
        }
    }
    let mut full = format!("/{}", segments.join("/"));
    if rooted.ends_with('/') && !segments.is_empty() {
        full.push('/');
    }
    full
}

/// Hold a successful answer to `request` to what the files hold: one record
/// per source, in the request's order and under the source's own path
/// ([`full_path`]: the consumers look a record up by it), each source's
/// record holding the definition of the module it declares and, where the
/// source ends in [`SENTINEL`], its error on the line it physically sits on,
/// and no range in a record starting past its file's last line.
fn check_records(answer: &Value, request: &str, texts: &[Option<Vec<u8>>]) -> Result<(), String> {
    let files = answer["Files"]
        .as_array()
        .ok_or_else(|| format!("no Files: {answer}"))?;
    let paths = strings_of(request, "paths");
    assert_eq!(paths.len(), texts.len(), "a text for each source");
    if files.len() != texts.len() {
        return Err(format!(
            "{} records for {} sources",
            files.len(),
            texts.len()
        ));
    }
    for (i, ((file, text), path)) in files.iter().zip(texts).zip(&paths).enumerate() {
        let Some(text) = text else {
            return Err(format!(
                "source {i} holds no text, and the oracle answered: {file}"
            ));
        };
        let named = full_path(path);
        if file["Path"].as_str() != Some(named.as_str()) {
            return Err(format!(
                "source {i} is {named}, and its record names {}",
                file["Path"]
            ));
        }
        let last = last_line(text);
        let (Some(uses), Some(diagnostics)) =
            (file["Uses"].as_array(), file["Diagnostics"].as_array())
        else {
            return Err(format!(
                "source {i}'s record holds no Uses or no Diagnostics: {file}"
            ));
        };
        for range in uses
            .iter()
            .chain(diagnostics.iter())
            .filter_map(|r| r.get("Range"))
            .filter(|r| !r.is_null())
        {
            if range["File"].as_str() != Some(named.as_str()) {
                return Err(format!(
                    "source {i} is {named}, and its record holds a range in another file: {range}"
                ));
            }
            let line = range["Start"]["Line"].as_u64().unwrap_or(0) as usize;
            if line > last {
                return Err(format!(
                    "source {i} has {last} lines, and its record holds a range on line {line}: \
                     {range}"
                ));
            }
        }
        let sentinel = text
            .windows(SENTINEL_LINE.len())
            .position(|w| w == SENTINEL_LINE);
        // A file FCS cannot parse (FS0010: bare carriage returns are no line
        // ends to its lexer) is not type-checked, so its sentinel reports
        // nothing; the range bound above still holds it.
        let unparsed = diagnostics
            .iter()
            .any(|d| d["Severity"] == "Error" && d["ErrorNumber"] == 10);
        if let (Some(at), false) = (sentinel, unparsed) {
            // The line the declaration physically sits on.
            let line = last_line(&text[..at]) as u64;
            let reported = diagnostics.iter().any(|d| {
                d["Severity"] == "Error"
                    && d["ErrorNumber"] == 1
                    && d["Range"]["Start"]["Line"].as_u64() == Some(line)
            });
            if !reported {
                return Err(format!(
                    "source {i} ends in a declaration FCS reports FS0001 in, on line {line}, and \
                     its record holds no such error there: {file}"
                ));
            }
        }
        if let Some(module) = declared_module(text) {
            let defined = uses.iter().any(|u| {
                u["IsFromDefinition"] == Value::Bool(true) && u["SymbolName"] == module.as_str()
            });
            if !defined {
                return Err(format!(
                    "source {i} declares module {module}, and its record does not define it: \
                     {file}"
                ));
            }
        }
    }
    Ok(())
}

/// What became of one case.
enum Verdict {
    /// Both children answered alike, with this outcome.
    Reached(&'static str),
    /// The platform could not make the world.
    Unmakeable(Unmakeable),
}

/// Run `case` against `resident` and a fresh child.
fn run_case(residents: &mut Residents, case: Case) -> Result<Verdict, String> {
    let (world, change) = match build(case) {
        Ok(built) => built,
        Err(refusal) => return Ok(Verdict::Unmakeable(refusal)),
    };
    let op = world.op;
    let resident = residents.of(op);
    let mut texts = world.texts;
    if let Some(prime) = &world.prime {
        let primed = resident
            .try_request(prime)
            .map_err(|e| format!("the resident child, asked the first request: {e}"))?;
        // The first request is of the plain project, so that the change is
        // made under a child that has read it; only a file that appears is
        // missing from it, and refused.
        let appears = matches!(
            case,
            Case::SourceChange(Change::Appears) | Case::ReferenceChange(Change::Appears)
        );
        match (refusal(&primed), appears) {
            (Some(_), true) => {}
            (None, false) => {
                let value: Value = serde_json::from_str(&primed).expect("an answer is JSON");
                check_records(&value, prime, &plain_texts_owned())
                    .map_err(|why| format!("the first request: {why}"))?;
            }
            (Some(why), false) => {
                return Err(format!(
                    "the first request, of the plain project, was refused: {why}"
                ));
            }
            (None, true) => {
                return Err(format!(
                    "the first request names a file that is not there yet, and was answered: {primed}"
                ));
            }
        }
    }
    if let Some(change) = change {
        match change(&world.fs) {
            Ok(after) => texts = after,
            Err(refusal) => return Ok(Verdict::Unmakeable(refusal)),
        }
    }
    let resident_answer = resident
        .try_request(&world.request)
        .map_err(|e| format!("the resident child: {e}"))?;
    // Asked again, a warm child answers as it did: a check it made around a
    // refusal must not be served the second time as an answer.
    let again = resident
        .try_request(&world.request)
        .map_err(|e| format!("the resident child, asked again: {e}"))?;
    if again != resident_answer {
        return Err(format!(
            "the resident child answered\n    {}\n  and, asked again,\n    {}",
            resident_answer.trim_end(),
            again.trim_end()
        ));
    }
    let fresh = fresh_answer(op, &world.request).map_err(|e| format!("a fresh child: {e}"))?;
    // The freshness of references (fcs-dump's module doc): once a reference
    // FCS has read holds other bytes, the child refuses that answer and every
    // later one, naming the path FCS read it by, the full path of the first
    // request's reference ([`full_path`]), however the request spells its
    // own. So a case that rewrites the reference after the first request
    // meets it, and its resident child is replaced after it.
    let rewrites_reference = matches!(
        case,
        Case::ReferenceChange(
            Change::SameStampReplace | Change::SameStampRewrite | Change::SameStampResize
        ) | Case::ReferenceSpelling(_)
    );
    // A reference the request spells as an absolute path (any other is
    // refused before it is read) with the full path of one the first request
    // named.
    let named_before = world.prime.as_deref().and_then(|prime| {
        let primed: Vec<String> = strings_of(prime, "refs")
            .iter()
            .map(|reference| full_path(reference))
            .collect();
        strings_of(&world.request, "refs")
            .iter()
            .filter(|reference| reference.starts_with('/'))
            .map(|reference| full_path(reference))
            .find(|reference| primed.contains(reference))
    });
    let primed_reference = world
        .prime
        .as_deref()
        .and_then(|prime| strings_of(prime, "refs").first().map(|r| full_path(r)));
    let precondition_refusal = primed_reference
        .as_deref()
        .filter(|_| rewrites_reference)
        .map(|reference| {
            format!("reference {reference} holds other bytes than when this oracle last read it")
        });
    match &precondition_refusal {
        // The precondition promises the refusal, whatever FCS would have
        // answered from the new bytes.
        Some(expected) => {
            if !refusal(&resident_answer).is_some_and(|why| why.starts_with(expected.as_str())) {
                return Err(format!(
                    "the reference was rewritten under a path the resident child had read, which \
                     it must refuse ({expected}), and it answered\n    {}",
                    resident_answer.trim_end()
                ));
            }
        }
        None => {
            if resident_answer != fresh {
                return Err(format!(
                    "the resident child answered\n    {}\n  and a fresh child\n    {}",
                    resident_answer.trim_end(),
                    fresh.trim_end()
                ));
            }
        }
    }
    // A child that has seen a reference change answers nothing more, so the
    // next case gets another.
    if precondition_refusal.is_some() {
        std::mem::replace(resident, driver(op)).finish(EXIT_GRACE);
    }
    // The fresh child's answer is held to the files below either way; the
    // outcome is the resident child's, which is the one the suites ask.
    let outcome = |of_fresh: &'static str| {
        if resident_answer == fresh {
            of_fresh
        } else {
            "refused-by-precondition"
        }
    };
    // What must be answered: the plain project, and a spelling that names the
    // source or the reference to the file system.
    let names_the_file = match case {
        Case::Plain => true,
        // A reference is an absolute path by the oracle's contract.
        Case::ReferenceSpelling(e) if e.dimension == Dimension::Relative => false,
        Case::SourceSpelling(e) | Case::ReferenceSpelling(e) => match e.value.means {
            spelling::Means::TheFile => true,
            spelling::Means::TheFileIfCaseIsIgnored => spelling::ignores_case(world.fs.tree()),
            _ => false,
        },
        _ => false,
    };
    // A script whose `#r` names a file FCS can read must be answered, from
    // that file.
    let reads_its_reference = matches!(
        case,
        Case::ScriptReferenceState(
            State::Regular | State::Symlink | State::SymlinkOutOfTree | State::ReadOnly
        )
    );
    // What must be refused: a reference that is no readable assembly or is
    // not spelt as an absolute path, a file gone, a source holding a line
    // directive (which moves what the check reports out of the text), and a
    // script that names code the check does not read (an active `#r` or
    // `#load`: one under `#if` is in no branch the build reads).
    let must_refuse = match case {
        Case::ReferenceState(s) => !matches!(
            s,
            State::Regular | State::Symlink | State::SymlinkOutOfTree | State::ReadOnly
        ),
        // A spelling of the reference that is not an absolute path, or that
        // names no assembly: neither the file to the file system nor, once
        // the oracle has made a full path of it, the path the first request
        // named. What is at a path outside the fixture is the machine's to
        // say.
        Case::ReferenceSpelling(e) => {
            e.dimension == Dimension::Relative
                || (e.value.means != spelling::Means::Outside
                    && !names_the_file
                    && named_before.is_none())
        }
        Case::SourceMutation(e) | Case::ScriptMutation(e)
            if e.dimension == Dimension::LineDirective =>
        {
            true
        }
        Case::SourceChange(Change::Disappears) | Case::ReferenceChange(Change::Disappears) => true,
        // A script's `#r` of a file an open would wait on or read without end:
        // FCS checks the script as fsc would only if it opens the file, which
        // it is refused. A `#r` of a file that is missing, empty, a
        // directory or unreadable is FCS's own FS0084, and is answered as fsc
        // answers it.
        Case::ScriptReferenceState(s) => {
            matches!(s, State::Fifo | State::Socket | State::CharDevice)
        }
        Case::ScriptMutation(e) => {
            e.dimension == Dimension::ScriptDirective
                && !e.value.apply("").windows(3).any(|w| w == b"#if")
        }
        _ => false,
    };
    if must_refuse && refusal(&fresh).is_none() {
        return Err(format!("answered what it must refuse: {fresh}"));
    }
    if let Some(why) = refusal(&fresh) {
        if names_the_file || reads_its_reference {
            return Err(format!(
                "refused a request whose files are all there: {why}"
            ));
        }
        return Ok(Verdict::Reached(outcome("refused")));
    }
    let value: Value = serde_json::from_str(&fresh).expect("an answer is JSON");
    // An answer holds what its op's answers hold: an object that holds
    // neither is no agreement between the two children.
    let holds = |field: &str| -> Result<&Vec<Value>, String> {
        value[field]
            .as_array()
            .ok_or_else(|| format!("an answer holds {field}: {fresh}"))
    };
    if op == "file-batch" {
        let uses = holds("Uses")?;
        if reads_its_reference
            && !uses
                .iter()
                .any(|u| u["Assembly"] == REFERENCE_ASSEMBLY_NAME)
        {
            return Err(format!(
                "the script uses a type of the assembly its `#r` names, and the answer holds no \
                 use from {REFERENCE_ASSEMBLY_NAME}: {fresh}"
            ));
        }
        return Ok(Verdict::Reached(outcome("answered")));
    }
    holds("Files")?;
    holds("Diagnostics")?;
    // A source spelling that leaves the fixture names a file of the
    // machine's, if any: what it holds is not the fixture's to say, and the
    // two children agreeing is all such an answer is held to.
    let outside = matches!(
        case,
        Case::SourceSpelling(e) if e.value.means == spelling::Means::Outside
    );
    if !outside {
        check_records(&value, &world.request, &texts)?;
    }
    let errors = value["Files"]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|f| f["Diagnostics"].as_array().cloned().unwrap_or_default())
        .chain(value["Diagnostics"].as_array().cloned().unwrap_or_default())
        .any(|d| d["Severity"] == "Error");
    if matches!(case, Case::Plain) && errors {
        return Err(format!("the plain project checks cleanly: {fresh}"));
    }
    Ok(Verdict::Reached(outcome(if errors {
        "answered-with-errors"
    } else {
        "answered"
    })))
}

/// The file every path case asks about after its first request, and each
/// path op's answer to it from a fresh child, which no earlier request can
/// have influenced.
struct PathFixture {
    /// Holds the file for as long as the census runs.
    _fs: HostileFs,
    /// The request: [`USES_REFERENCE_FS`]'s path.
    request: String,
    /// A fresh child's answer to `request`, by op, in [`PATH_OPS`]'s order.
    fresh: Vec<String>,
}

impl PathFixture {
    /// The file, and each op's fresh answer, which must check the file and
    /// find the type it uses unresolved: otherwise an answer that read the
    /// assembly a first request named would look like any other.
    fn new() -> Self {
        let fs = HostileFs::new();
        let placed = fs
            .place(
                "src",
                &plain("Uses", ".fs"),
                State::Regular,
                USES_REFERENCE_FS,
            )
            .expect("a plain source");
        let request = text_of(&placed.path);
        let fresh = PATH_OPS
            .iter()
            .map(|op| {
                let answer = fresh_answer(op, &request)
                    .unwrap_or_else(|e| panic!("{op}: a fresh child: {e}"));
                let value: Value = serde_json::from_str(&answer).expect("an answer is JSON");
                assert!(
                    value["Ok"] == Value::Bool(true) && value["Error"] == "",
                    "{op}: a fresh child checks the file: {answer}"
                );
                let unresolved = match *op {
                    "attrs-batch" => value["Errors"]
                        .as_array()
                        .is_some_and(|errors| errors.iter().any(|e| e["Code"] == 39)),
                    "uses-census-batch" => value["HasCheckErrors"] == Value::Bool(true),
                    "types-census-batch" => value["Exprs"].as_array().is_some_and(|exprs| {
                        !exprs.is_empty()
                            && exprs.iter().all(|e| {
                                e["Type"]
                                    .as_str()
                                    .is_some_and(|t| !t.starts_with(REFERENCE_ASSEMBLY_NAME))
                            })
                    }),
                    other => panic!("no reading of a {other} answer"),
                };
                assert!(
                    unresolved,
                    "{op}: a fresh child finds the type of {REFERENCE_ASSEMBLY_NAME} unresolved, \
                     since no request names the assembly: {answer}"
                );
                answer
            })
            .collect();
        PathFixture {
            _fs: fs,
            request,
            fresh,
        }
    }

    /// A fresh `op` child's answer to the request.
    fn fresh(&self, op: &str) -> &str {
        let i = PATH_OPS
            .iter()
            .position(|o| *o == op)
            .unwrap_or_else(|| panic!("{op} is no path op"));
        &self.fresh[i]
    }
}

/// Ask a new `case.op` child the case's first request, then the fixture's
/// request twice: both answers must be the fresh child's. The first request
/// is the child's first, which is where an oracle that keeps what one request
/// resolved for the next would take it from. A first request that names code
/// by an active `#r` or `#load` must be declined.
fn run_path_case(fixture: &PathFixture, case: PathCase) -> Result<Verdict, String> {
    let fs = HostileFs::new();
    let (state, script) = match case.previous {
        Previous::ReferenceState(state) => (state, SCRIPT_REFERENCING.to_vec()),
        Previous::Mutation(entry) => (
            State::Regular,
            entry
                .value
                .apply(std::str::from_utf8(PREVIOUS_FSX).expect("text")),
        ),
    };
    if let Err(refusal) = fs.place(
        "src",
        &plain("Hostile", ".dll"),
        state,
        reference_assembly(),
    ) {
        return Ok(Verdict::Unmakeable(refusal));
    }
    let previous = match fs.place("src", &plain("Previous", ".fsx"), State::Regular, &script) {
        Ok(placed) => text_of(&placed.path),
        Err(refusal) => return Ok(Verdict::Unmakeable(refusal)),
    };
    let mut child = driver(case.op);
    let mut ask = |what: &str, request: &str| {
        child
            .try_request(request)
            .map_err(|e| format!("the child, asked {what}: {e}"))
    };
    let answers = ask("the first request", &previous).and_then(|first| {
        Ok((
            first,
            ask("the request", &fixture.request)?,
            ask("the request again", &fixture.request)?,
        ))
    });
    child.finish(EXIT_GRACE);
    let (first, answer, again) = answers?;
    let fresh = fixture.fresh(case.op);
    if answer != fresh {
        return Err(format!(
            "after its first request, the child answered\n    {}\n  and a fresh child\n    {}",
            answer.trim_end(),
            fresh.trim_end()
        ));
    }
    if again != answer {
        return Err(format!(
            "the child answered\n    {}\n  and, asked again,\n    {}",
            answer.trim_end(),
            again.trim_end()
        ));
    }
    let declined = path_answer_declines(&first)?;
    // A script that names code by a `#r` or `#load` active in the check (which
    // defines `EDITING`, so the alphabet's `#if EDITING` reference is active
    // too) is checked against the SDK's references alone, which is not how
    // fsc compiles it: the op must decline it.
    let names_code = match case.previous {
        Previous::ReferenceState(_) => true,
        Previous::Mutation(e) => e.dimension == Dimension::ScriptDirective,
    };
    if names_code && !declined {
        return Err(format!(
            "the first request is a script that names code its check does not read, and was \
             answered: {first}"
        ));
    }
    Ok(Verdict::Reached(if declined {
        "after-a-declined-request"
    } else {
        "after-an-answered-request"
    }))
}

/// Whether `line`, a path op's answer, declines its path: `Ok` false with an
/// `Error` that names a reason. An answer is `Ok` true with an empty `Error`;
/// anything else is neither, and an error.
fn path_answer_declines(line: &str) -> Result<bool, String> {
    let value: Value = serde_json::from_str(line).map_err(|e| format!("not JSON ({e}): {line}"))?;
    match (&value["Ok"], value["Error"].as_str()) {
        (Value::Bool(false), Some(error)) if !error.trim().is_empty() => Ok(true),
        (Value::Bool(true), Some("")) => Ok(false),
        _ => Err(format!("neither an answer nor a refusal: {line}")),
    }
}

/// One worker's resident children, one per op the cases are put to.
struct Residents {
    project: BatchChild,
    file: BatchChild,
}

impl Residents {
    fn new() -> Self {
        Residents {
            project: driver("uses-project-batch"),
            file: driver("file-batch"),
        }
    }

    /// Let both children exit ([`EXIT_GRACE`]).
    fn finish(self) {
        self.project.finish(EXIT_GRACE);
        self.file.finish(EXIT_GRACE);
    }

    fn of(&mut self, op: &str) -> &mut BatchChild {
        match op {
            "uses-project-batch" => &mut self.project,
            "file-batch" => &mut self.file,
            other => panic!("no resident child for {other}"),
        }
    }
}

/// How many resident children share the cases, each taking every
/// `RESIDENTS`th case in order.
const RESIDENTS: usize = 3;

/// Every file-system state, change, name, spelling and source mutation of the
/// project, each answered by a resident child as a fresh one answers it.
#[test]
#[ignore = "builds/runs FCS; use --ignored for oracle smoke"]
fn every_hostile_project_is_answered_as_a_fresh_oracle_answers_it() {
    let census = coverage::open(
        file!(),
        "fcs_dump_project",
        &[(
            Dimension::NonUtf8,
            "a request is JSON, which holds no path that is not UTF-8",
        )],
    );
    // The changes and spellings must change the answer, or a stale answer
    // would pass for a fresh one.
    assert_ne!(
        renamed_assembly().len(),
        renamed_padded_assembly().len(),
        "the resize changes the length"
    );
    // `BORZOI_HOSTILE_CASES=<text>` keeps the cases whose description holds
    // the text, for iterating on one. Such a run is not the census, though it
    // may reach every dimension the census owes, and fails once it is done.
    let narrowed =
        std::env::var_os("BORZOI_HOSTILE_CASES").map(|f| f.to_string_lossy().into_owned());
    let mut cases = Case::all();
    let every = cases.len();
    if let Some(filter) = &narrowed {
        cases.retain(|c| format!("{c:?}").contains(filter));
    }
    let fixture = PathFixture::new();
    let failures = Mutex::new(Vec::new());
    std::thread::scope(|scope| {
        for worker in 0..RESIDENTS {
            let (cases, census, failures, fixture) = (&cases, &census, &failures, &fixture);
            scope.spawn(move || {
                let mut residents = Residents::new();
                for case in cases.iter().skip(worker).step_by(RESIDENTS) {
                    let verdict = match case {
                        Case::Path(path) => run_path_case(fixture, *path),
                        _ => run_case(&mut residents, *case),
                    };
                    match verdict {
                        Ok(Verdict::Reached(outcome)) => census.reached(&case.hostile(), outcome),
                        Ok(Verdict::Unmakeable(refusal)) => census.unmakeable(&refusal),
                        Err(why) => {
                            failures
                                .lock()
                                .unwrap_or_else(|p| p.into_inner())
                                .push(format!("{case:?}: {why}"));
                            // The next case gets a child no failure touched.
                            residents = Residents::new();
                        }
                    }
                }
                residents.finish();
            });
        }
    });
    let failures = failures.into_inner().unwrap_or_else(|p| p.into_inner());
    assert!(
        failures.is_empty(),
        "{} hostile projects broke the contract:\n  {}",
        failures.len(),
        failures.join("\n  ")
    );
    if let Some(filter) = narrowed {
        panic!(
            "BORZOI_HOSTILE_CASES={filter} ran {} of the census's {every} cases, and none failed; \
             unset it to run the census",
            cases.len()
        );
    }
    census.finish(REGENERATE);
}
