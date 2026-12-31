//! Check that `fcs-dump` handles malformed requests and changes to files
//! without affecting later requests in the same process.
//!
//! For example, a client might send an invalid JSON object followed by
//! a valid one. `fcs-dump` must send an error for the first line and
//! answer the second exactly as a fresh process would. Skipping the
//! first reply would pair every subsequent reply with the wrong request.
//!
//! The `fcs_dump_wire` tests exercise the JSON commands through the
//! ordinary driver. If the driver rejects the input or cannot represent
//! it as text, we also send the bytes directly to `fcs-dump`.
//!
//! The `fcs_dump_project` tests change files, names, paths and source
//! text. We check the answers against the files and a fresh process.
//! A reused process must refuse a fixture if a referenced DLL changed
//! at a path the process has already read. For commands that take a
//! path, we also check that a reference in one script cannot affect
//! the next file.
//!
//! The whole-project check runs both ignored tests.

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

/// How long to wait for a project check, even on a busy machine.
const ANSWER_TIMEOUT: Duration = Duration::from_secs(300);

/// How long to wait for a reply to one line of the JSON tests.
const WIRE_TIMEOUT: Duration = Duration::from_secs(60);

/// The command that regenerates both censuses' manifests.
const REGENERATE: &str = "BORZOI_UPDATE_MANIFESTS=1 cargo test -p borzoi-corpus-diff --test \
                          project_resolution fcs_dump_boundary:: -- --ignored";

/// Prepare the `fcs-dump` command for `op`.
fn command(op: &str) -> Command {
    fcs_dump_command(op).unwrap_or_else(|e| panic!("locate fcs-dump {op}: {e}"))
}

/// Run `op` in a reusable process. Make just one attempt per request
/// so a retry in another process can't hide a hang.
fn driver(op: &str) -> BatchChild {
    driver_within(op, ANSWER_TIMEOUT)
}

/// Like [`driver`], with a time limit for each request.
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

/// How long to wait for a process to exit after closing its input.
/// A forced exit can leave debugger pipes in `TMPDIR`.
const EXIT_GRACE: Duration = Duration::from_secs(30);

/// Send `request` to a new process so earlier requests can't affect
/// the result.
fn fresh_answer(op: &str, request: &str) -> Result<String, BatchFailure> {
    let mut child = driver(op);
    let answer = child.try_request(request);
    child.finish(EXIT_GRACE);
    answer
}

/// Return the `BatchError` message, or `None` for an ordinary reply.
///
/// # Panics
///
/// Panics if the reply is not a JSON object or if a refusal contains
/// anything other than one nonblank error message.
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

/// Send raw bytes to `fcs-dump` to test how it handles input that
/// the driver refuses or cannot express.
struct RawChild {
    child: Child,
    /// Queue of lines waiting to be written. Dropping the sender
    /// closes the queue.
    requests: Option<Sender<Vec<u8>>>,
    answers: Receiver<String>,
}

impl RawChild {
    fn spawn(op: &str) -> Self {
        let mut cmd = command(op);
        cmd.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit());
        let mut child = borzoi_spawn::spawn_serialised(cmd)
            .unwrap_or_else(|e| panic!("start fcs-dump {op}: {e}"));
        let mut stdin = child.stdin.take().expect("piped stdin");
        let stdout = child.stdout.take().expect("piped stdout");
        let (requests, lines) = mpsc::channel::<Vec<u8>>();
        // If the child stops reading, only the writer thread should
        // block. The thread waiting for an answer can still time out.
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

    /// Queue `bytes` followed by a line feed. If the write fails or
    /// blocks, [`Self::answer`] will report the missing reply.
    fn send(&mut self, bytes: &[u8]) {
        let requests = self.requests.as_ref().expect("a live child");
        let _ = requests.send([bytes, b"\n"].concat());
    }

    /// Wait for the next reply or report a timeout or a closed stream.
    fn answer(&self) -> Result<String, String> {
        match self.answers.recv_timeout(WIRE_TIMEOUT) {
            Ok(line) => Ok(line),
            Err(RecvTimeoutError::Timeout) => Err(format!("no answer within {WIRE_TIMEOUT:?}")),
            Err(RecvTimeoutError::Disconnected) => Err("the oracle closed its output".into()),
        }
    }

    /// Wait briefly for an unexpected extra reply.
    fn stray(&self) -> Option<String> {
        self.answers.recv_timeout(Duration::from_millis(200)).ok()
    }
}

impl Drop for RawChild {
    /// Close the input and allow the child [`EXIT_GRACE`] to exit
    /// before killing it.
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

/// Split the bytes into the lines `fcs-dump` will see after we append
/// a line feed. Treat CRLF as one line ending. A carriage return
/// anywhere else remains part of the line.
fn oracle_lines(bytes: &[u8]) -> Vec<Vec<u8>> {
    let terminated: Vec<u8> = [bytes, b"\n"].concat();
    let mut lines: Vec<Vec<u8>> = terminated
        .split(|b| *b == b'\n')
        .map(|line| line.strip_suffix(b"\r").unwrap_or(line).to_vec())
        .collect();
    // Discard the empty slice after the final line feed.
    lines.pop();
    lines
}

/// The driver must reject blank requests and requests containing
/// a carriage return or line feed.
fn driver_must_refuse(text: &str) -> bool {
    text.trim().is_empty() || text.contains(['\n', '\r'])
}

/// Return the default value of an optional field of the request `good`.
/// Omitting a field with that value should leave the reply unchanged.
fn default_of(field: &str, good: &Value) -> Option<Value> {
    match field {
        "refs" | "defines" => Some(json!([])),
        "langversion" => Some(Value::Null),
        "exclusiveRefs" => Some(json!(false)),
        // FCS names the assembly after the last source file unless it's
        // told the name.
        "assemblyName" => good["paths"]
            .as_array()?
            .last()?
            .as_str()
            .and_then(|p| Path::new(p).file_stem()?.to_str())
            .map(|stem| json!(stem)),
        _ => None,
    }
}

/// The reply we expect for one input line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Expect {
    /// An error for this line.
    Error,
    /// The same reply as for the original request.
    SameAnswer,
}

/// Decide how `fcs-dump` should respond to one line of a modified
/// request. For example, splitting the input across lines can leave
/// a complete, valid request on one of them. Omitting a field set to
/// its default also preserves the request. Expect a refusal for the
/// other changes, including non-JSON whitespace around the object.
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
            if default_of(field, good).as_ref() == good.get(field.as_str()) {
                Expect::SameAnswer
            } else {
                Expect::Error
            }
        }
        _ => Expect::Error,
    }
}

/// Check that the reply is the expected error or matches the original
/// request's reply exactly.
fn check_line(answer: &str, expect: Expect, good_answer: &str) -> Result<&'static str, String> {
    match (expect, refusal(answer)) {
        (Expect::Error, Some(_)) => Ok("error"),
        (Expect::SameAnswer, None) if answer == good_answer => Ok("same-answer"),
        (expect, _) => Err(format!("expected {expect:?}, got {}", answer.trim_end())),
    }
}

/// A good request of a project-check op for `files`, which names the
/// assembly as FCS would name it untold (after the last file), so that
/// leaving the name out keeps the answer.
fn project_check_request(files: &[String]) -> Value {
    let last = files.last().expect("a request checks a file");
    let stem = Path::new(last)
        .file_stem()
        .and_then(|s| s.to_str())
        .expect("a source file has a UTF-8 stem");
    json!({
        "paths": files, "refs": [], "defines": [], "langversion": null,
        "assemblyName": stem, "exclusiveRefs": false,
    })
}

/// A command, a function that builds a valid JSON request for the
/// given files, and the fields expected in a successful reply.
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
        good: project_check_request,
        payload: &["Files", "Diagnostics"],
    },
    JsonOp {
        name: "name-tables-batch",
        good: |files| json!({"paths": files, "refs": [], "defines": [], "langversion": null, "exclusiveRefs": false, "names": ["a"], "usesPerFile": 1}),
        payload: &[
            "Files",
            "Diagnostics",
            "References",
            "Lookups",
            "Names",
            "Entries",
        ],
    },
    JsonOp {
        name: "xmldoc-batch",
        good: project_check_request,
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

/// For each JSON command, change one valid request in each supported
/// way. Check how the driver and `fcs-dump` handle each line and
/// whether the next valid request still gets the right reply.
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

/// Try one modified request through the driver. If it can't send
/// the request, also test the bytes directly. Check the next valid
/// request in each process and return `<driver>:<oracle>`.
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
        Some(text) => match (driver_must_refuse(text), through_driver.try_request(text)) {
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
                check_next_valid_reply(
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
    check_next_valid_reply(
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
    check_next_valid_reply(raw.answer(), good_answer, "raw")?;
    if let Some(stray) = raw.stray() {
        return Err(format!("unexpected extra reply: {}", stray.trim_end()));
    }
    let oracle = if verdicts.len() == 1 {
        verdicts.into_iter().next().expect("one").to_owned()
    } else {
        "per-line".to_owned()
    };
    Ok(format!("{driver_verdict}:{oracle}"))
}

/// Check that the first valid request after malformed input gets
/// the same reply as it would in a new process.
fn check_next_valid_reply(
    answer: Result<String, String>,
    good_answer: &str,
    child: &str,
) -> Result<(), String> {
    match answer {
        Ok(answer) if answer == good_answer => Ok(()),
        Ok(answer) => Err(format!(
            "the {child} process gave a different reply from a fresh process \
             for the next valid request: {}",
            answer.trim_end()
        )),
        Err(why) => Err(format!(
            "the {child} process did not answer the next valid request: {why}"
        )),
    }
}

// ---------------------------------------------------------------------------
// The files of a project-check request.
// ---------------------------------------------------------------------------

/// The first file declares `A.a`, which the second file uses.
const A_FS: &[u8] = b"module A\nlet a : int = 1\n";
/// The second file uses both `A.a` and a type from the referenced DLL.
const LIB_FS: &[u8] =
    b"module Lib\nlet b = A.a + 1\nlet t = typeof<System.CommandLine.RootCommand>\n";
/// Rename `b` to `c` without changing the file size.
const LIB_FS_REWRITTEN: &[u8] =
    b"module Lib\nlet c = A.a + 1\nlet t = typeof<System.CommandLine.RootCommand>\n";
/// Rename `b` to `longer` to change the file size.
const LIB_FS_RESIZED: &[u8] =
    b"module Lib\nlet longer = A.a + 1\nlet t = typeof<System.CommandLine.RootCommand>\n";
/// The script references a nearby `Hostile.dll` and uses one of its
/// types. The answer tells us whether FCS read the DLL.
const SCRIPT_REFERENCING: &[u8] =
    b"#r \"Hostile.dll\"\nlet t = typeof<System.CommandLine.RootCommand>\n";
/// The second file in a pair with potentially confusable names.
const TWIN_FS: &[u8] = b"module Twin\nlet z = 0\n";
/// Commands that take one file path per line and check each file separately.
const PATH_OPS: &[&str] = &["attrs-batch", "uses-census-batch", "types-census-batch"];
/// The original script for [`Previous::Mutation`].
const PREVIOUS_FSX: &[u8] = b"let z = 1\n";
/// A follow-up request uses `RootCommand` without referencing its
/// assembly. If FCS finds the type, the earlier request affected
/// this one.
const USES_REFERENCE_FS: &[u8] = b"module Uses\nlet r = System.CommandLine.RootCommand(\"d\")\n";
/// Append a known type error after each source edit. If a line
/// directive changes where FCS reports the error, [`check_records`]
/// will detect that the location differs from the actual line.
const SENTINEL: &[u8] = b"\nmodule HostileSentinel =\n    let sentinel : int = \"\"\n";
/// Text identifying where we expect FS0001 in [`SENTINEL`].
const SENTINEL_LINE: &[u8] = b"let sentinel : int";

/// The name of the assembly the project references.
const REFERENCE_ASSEMBLY_NAME: &str = "System.CommandLine";

/// Read `System.CommandLine` from the SDK directory. The framework
/// references alone don't provide it.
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

/// Suffix shared by the metadata strings that we rename.
const RENAMED_FROM: &[u8] = b"RootCommand\0";
const RENAMED_TO: &[u8] = b"XootCommand\0";

/// Rename `RootCommand` without changing the assembly size. The
/// type used by [`LIB_FS`] should then be missing.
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

/// Append padding to [`renamed_assembly`] to change the file size too.
fn renamed_padded_assembly() -> Vec<u8> {
    let mut out = renamed_assembly();
    out.extend(std::iter::repeat_n(0, 4096));
    out
}

/// Build a file name from `stem` and `ext` without any unusual characters.
fn plain(stem: &str, ext: &str) -> Rendered {
    Name {
        parts: name::PLAIN,
        twin: None,
    }
    .render(stem, ext)
}

/// Return a path as a string for the JSON request.
///
/// # Panics
///
/// Panics for paths that aren't valid UTF-8. The tests exclude these
/// because the request format can't represent them.
fn text_of(path: impl AsRef<std::ffi::OsStr>) -> String {
    path.as_ref()
        .to_str()
        .unwrap_or_else(|| panic!("path is not valid UTF-8: {:?}", path.as_ref()))
        .to_owned()
}

/// One variation on the project, its references or the preceding request.
#[derive(Debug, Clone, Copy)]
enum Case {
    /// The unmodified project.
    Plain,
    /// Vary the file at the second source path, e.g. replace it with a FIFO.
    SourceState(State),
    /// Vary the file at the assembly path, e.g. replace it with a directory.
    ReferenceState(State),
    /// Change the second source file between requests.
    SourceChange(Change),
    /// Change the referenced DLL between requests.
    ReferenceChange(Change),
    /// Use an unusual name for the second source file.
    SourceName(&'static Entry<Name>),
    /// Add a file whose name could be confused with the second source's.
    SourceTwins(&'static Entry<Name>),
    /// Rewrite the second file, then try another spelling of its path.
    SourceSpelling(&'static Entry<Spelling>),
    /// Rewrite the DLL, then try another spelling of its path.
    ReferenceSpelling(&'static Entry<Spelling>),
    /// Edit the contents of the second source file between requests.
    SourceMutation(&'static Entry<Mutation>),
    /// Edit a script between requests. Scripts can use `#r` and `#load`.
    ScriptMutation(&'static Entry<Mutation>),
    /// Vary the file a script references with `#r`. In `file-batch`,
    /// FCS resolves script references itself.
    ScriptReferenceState(State),
    /// Ask a command that accepts a path to check [`USES_REFERENCE_FS`]
    /// after an unusual first request.
    Path(PathCase),
}

/// A command that takes a path and the first request to send it.
#[derive(Debug, Clone, Copy)]
struct PathCase {
    op: &'static str,
    previous: Previous,
}

/// The first request checks a script beside `Hostile.dll`.
#[derive(Debug, Clone, Copy)]
enum Previous {
    /// Vary what the script's `#r` finds at `Hostile.dll`.
    ReferenceState(State),
    /// Edit [`PREVIOUS_FSX`] and leave the assembly readable.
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

    /// Generate all variations on the project and its inputs.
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

/// The files and requests for one example.
struct World {
    fs: HostileFs,
    /// The command to run in both processes.
    op: &'static str,
    /// Optional first request for the reused process only.
    prime: Option<String>,
    /// The request to compare across both processes.
    request: String,
    /// Expected bytes for each source file. `None` means there is no
    /// source text to check, for example because the file is missing.
    texts: Vec<Option<Vec<u8>>>,
}

/// Build a JSON request with the given source and reference paths
/// and default values for the remaining fields.
fn project_request(paths: &[String], refs: &[String]) -> String {
    json!({"paths": paths, "refs": refs, "defines": [], "langversion": null, "exclusiveRefs": false})
        .to_string()
}

/// Return the file contents for this state, or `None` if there is
/// no source file to read.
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

/// Change files between requests and return the updated source contents.
type Mutate = Box<dyn FnOnce(&HostileFs) -> Result<Vec<Option<Vec<u8>>>, Unmakeable>>;

/// Set up the initial project and return any change to apply after
/// the first request.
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

/// Write the path of `dir/name` in the form specified by `entry`.
/// Relative paths start at the working directory shared by this
/// process and its children.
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

/// Return the last possible line number, starting at 1. Count LF,
/// CR and CRLF as one line ending each.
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

/// Read a simple alphanumeric module name from the first line,
/// ignoring any byte-order mark.
fn declared_module(text: &[u8]) -> Option<String> {
    let text = std::str::from_utf8(text).ok()?;
    let first = text.trim_start_matches('\u{feff}').lines().next()?;
    let name = first.strip_prefix("module ")?.trim();
    (!name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric())).then(|| name.to_owned())
}

/// Read an array of strings from the specified JSON field.
fn strings_of(request: &str, field: &str) -> Vec<String> {
    let request: Value = serde_json::from_str(request).expect("a request is JSON");
    request[field]
        .as_array()
        .unwrap_or_else(|| panic!("the request holds {field}: {request}"))
        .iter()
        .map(|v| v.as_str().expect("text").to_owned())
        .collect()
}

/// Compute the absolute path that .NET's `Path.GetFullPath` would
/// return on Unix. Resolve relative paths from the current directory
/// and preserve a trailing slash. For example, `/src/./A/../B/`
/// becomes `/src/B/`.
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

/// Check that each source file has a record at its full path, in
/// request order. Check the module name, the location of any error
/// from [`SENTINEL`] and that no range starts past the last line.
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

/// The result of running one case.
enum Verdict {
    /// The test ran and recorded this outcome.
    Reached(&'static str),
    /// This platform couldn't create the requested file or directory.
    Unmakeable(Unmakeable),
}

/// Compare the result from a reused process with that of a fresh
/// process. Check any successful answer against the fixture files.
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
        // We normally start with the unmodified project. When testing
        // a file that appears between requests, the first request must
        // fail because the file is still missing.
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
    // The fixture precondition of the project-check oracles (fcs-dump's
    // module doc): a reference that holds other bytes under a path the child
    // has read is refused, naming the path, rather than answered from what
    // FCS kept of the old bytes. The oracle keys what it has read by the
    // full path of what the request spells ([`full_path`]), so only a case
    // that rewrites the reference after the first request, and then spells a
    // path with the full path the first request's had, may meet it.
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
    let precondition_refusal =
        named_before
            .as_deref()
            .filter(|_| rewrites_reference)
            .map(|reference| {
                format!(
                    "reference {reference} holds other bytes than when this oracle last read it"
                )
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
        return Err(format!("expected a refusal, got {fresh}"));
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
    // Require the expected arrays even if both children replied
    // with identical JSON.
    let holds = |field: &str| -> Result<&Vec<Value>, String> {
        value[field]
            .as_array()
            .ok_or_else(|| format!("reply is missing the {field} array: {fresh}"))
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
    // For paths outside the fixture we can't predict the content.
    // Only compare the replies from the two processes.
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
        return Err(format!(
            "FCS reported errors in the unmodified project: {fresh}"
        ));
    }
    Ok(Verdict::Reached(outcome(if errors {
        "answered-with-errors"
    } else {
        "answered"
    })))
}

/// The follow-up file and the reply each command gives when asked
/// about it in a new process.
struct PathFixture {
    /// Keep the file alive until every case has run.
    _fs: HostileFs,
    /// Path of [`USES_REFERENCE_FS`].
    request: String,
    /// Expected replies in the order of [`PATH_OPS`].
    fresh: Vec<String>,
}

impl PathFixture {
    /// Run each command in a fresh process. It must report that the
    /// type is missing, so that we can detect a later request that
    /// accidentally reuses an assembly from the previous request.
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

    /// The result of running `op` on the file in a new process.
    fn fresh(&self, op: &str) -> &str {
        let i = PATH_OPS
            .iter()
            .position(|o| *o == op)
            .unwrap_or_else(|| panic!("{op} is no path op"));
        &self.fresh[i]
    }
}

/// Send the script first, then check the fixture file twice. Both
/// replies for the file must match the result from a new process.
/// The command must reject scripts with active `#r` or `#load` directives.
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

/// Return `true` for a refusal (`Ok` is false and `Error` gives a
/// reason) and `false` for a successful reply (`Ok` is true and
/// `Error` is empty). Reject any other combination.
fn path_answer_declines(line: &str) -> Result<bool, String> {
    let value: Value = serde_json::from_str(line).map_err(|e| format!("not JSON ({e}): {line}"))?;
    match (&value["Ok"], value["Error"].as_str()) {
        (Value::Bool(false), Some(error)) if !error.trim().is_empty() => Ok(true),
        (Value::Bool(true), Some("")) => Ok(false),
        _ => Err(format!("neither an answer nor a refusal: {line}")),
    }
}

/// Each worker reuses one process per command.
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

/// Number of workers that share the cases in round-robin order.
const RESIDENTS: usize = 3;

/// Check each project variation in both a reused and a fresh process.
///
/// To investigate a failure, set `BORZOI_HOSTILE_CASES` to part of a
/// case description. A filtered run fails at the end even if all the
/// selected cases pass. Unset the variable to run the full test.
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
    // Only a complete run may verify or update the manifest.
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
