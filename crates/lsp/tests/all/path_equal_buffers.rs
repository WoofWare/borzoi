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
//! buffers hold different texts, a decline (a `null` result). And a request
//! on the first-opened document answers as it does when that document is
//! open alone, so the guard costs it nothing.
//! The methods are the dispatcher's own list of synchronous document
//! methods ([`borzoi::batch::SHAREABLE`]) and `textDocument/definition`, each
//! sent a document and a position (and references its context), so the
//! property names no handler. Either spelling may be the one opened first,
//! and the texts are pairs of a few sources and of each hostile source
//! mutation (`hostile::source`, the `path_equal_buffers_source` census)
//! applied to one of them, beside it and beside itself.

use std::collections::{BTreeMap, BTreeSet};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::PathBuf;

use borzoi::batch::SHAREABLE;
use borzoi::inbox::Watch;
use borzoi::paths::{lexically_normalize, paths_equal};
use borzoi::server::{Dispatch, State, handle_request};
use borzoi::uri::UriExt as _;
use borzoi_oracle_harness::hostile::{Dimension, coverage, source};
use borzoi_oracle_harness::panic_silence::silence_panics_here;
use lsp_server::{Request, RequestId};
use lsp_types::Uri;
use lsp_types::request::{GotoDefinition, References, Request as _};
use serde_json::{Value, json};

use crate::common::host_fs::HostPath as _;

/// What `A.fs` can hold, each moving `x` or the text's length, as the
/// coalescing world's versions do.
const A_TEXTS: [&str; 3] = [
    "module A\n\nlet x = 1\n",
    "module A\n\n// moved\n\nlet x = 1.0\n",
    "module A\n\nlet x = [ 1 ]\nlet w = x.Length\n",
];

const B_TEXT: &str = "module B\n\nlet y = A.x\n";

struct World {
    _dir: tempfile::TempDir,
    project: PathBuf,
}

impl World {
    fn new() -> World {
        let dir = tempfile::Builder::new()
            .prefix("path-equal-buffers")
            .tempdir()
            .expect("a temporary directory");
        let root = dir.path().host_canonicalize().expect("canonical root");
        let project = root.join("P");
        std::fs::create_dir_all(&project).unwrap();
        std::fs::write(
            project.join("P.fsproj"),
            "<Project>\n  <ItemGroup>\n    <Compile Include=\"A.fs\" />\n    <Compile Include=\"B.fs\" />\n  </ItemGroup>\n</Project>\n",
        )
        .unwrap();
        std::fs::write(project.join("A.fs"), A_TEXTS[0]).unwrap();
        std::fs::write(project.join("B.fs"), B_TEXT).unwrap();
        World { _dir: dir, project }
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
        let mut state = State::new();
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

/// The positions of `text` the grid asks at: each line's characters, one
/// past its end, and the line after the last. `sampled`, for a hostile text
/// (a hundred thousand lines, or one of tens of thousands of blanks): the
/// first lines and the last, at each line's start, its middle, its end and
/// one past it, and a few lines a reader splitting at other line ends than
/// `\n` counts.
fn positions(text: &str, sampled: bool) -> Vec<(u32, u32)> {
    let lines: Vec<usize> = text.split('\n').map(|line| line.chars().count()).collect();
    let mut out = BTreeSet::new();
    let n = lines.len();
    let chosen: BTreeSet<usize> = if sampled {
        (0..8).chain(n.saturating_sub(2)..=n).collect()
    } else {
        (0..=n).collect()
    };
    for line in chosen {
        let characters: Vec<usize> = match lines.get(line) {
            Some(&len) if sampled => vec![0, 1, len / 2, len, len + 1],
            Some(&len) => (0..=len + 1).collect(),
            None => vec![0, 3],
        };
        for character in characters {
            out.insert((line as u32, character as u32));
        }
    }
    out.into_iter().collect()
}

/// What `state` answers to `method` on `uri` at `(line, character)`; `Err`
/// with the panic message when the handler panicked.
fn ask(
    state: &mut State,
    method: &str,
    uri: &Uri,
    (line, character): (u32, u32),
) -> Result<Value, String> {
    let mut params = json!({
        "textDocument": { "uri": uri.as_str() },
        "position": { "line": line, "character": character },
    });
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
            return Err(panic
                .downcast_ref::<String>()
                .cloned()
                .or_else(|| panic.downcast_ref::<&str>().map(|s| (*s).to_owned()))
                .unwrap_or_default());
        }
    };
    Ok(match response.response_result {
        Ok(result) => result,
        Err(error) => {
            assert!(
                ![
                    lsp_server::ErrorCode::MethodNotFound as i32,
                    lsp_server::ErrorCode::InvalidParams as i32,
                ]
                .contains(&error.code),
                "{method} is a method the dispatcher answers, with these parameters: {}",
                error.message
            );
            json!({ "error": error.code, "message": error.message })
        }
    })
}

/// `answer` with every spelling of `A.fs`'s URI written `<A>`. Only for
/// buffers that agree: a location in either spelling then names the same
/// text.
fn either_spelling(world: &World, answer: &Value) -> Value {
    let answer = answer
        .to_string()
        .replace(world.a().as_str(), "<A>")
        .replace(world.alias().as_str(), "<A>");
    serde_json::from_str(&answer).unwrap()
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

/// Every pair of [`A_TEXTS`], each position of each; then each hostile
/// source mutation applied to one of them, beside that text (the buffers
/// disagree) and beside itself (they agree), at sampled positions. A
/// mutation whose result is not UTF-8 is no buffer a client can send, and is
/// skipped; its dimension is reached by its other entries.
fn pairs() -> Vec<Pair> {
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
    for (i, entry) in source::alphabet().entries().iter().enumerate() {
        let text = A_TEXTS[i % A_TEXTS.len()];
        assert!(entry.value.varies(text), "{}", entry.why);
        let Ok(mutated) = String::from_utf8(entry.value.apply(text)) else {
            continue;
        };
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
    /// Answers with a result on the later buffer while both are open.
    answered: usize,
    /// Declines on the later buffer where it alone has a result.
    declined: usize,
}

/// Hold one pair, with `first_uri` opened first and `later_uri` later, to
/// the property (module docs).
fn check(world: &World, pair: &Pair, first_uri: &Uri, later_uri: &Uri, tally: &mut Tally) {
    let (first, later) = (pair.first.as_str(), pair.later.as_str());
    let mut both = world.state(&[(first_uri, first), (later_uri, later)]);
    let mut later_alone = world.state(&[(later_uri, later)]);
    let mut first_alone = world.state(&[(first_uri, first)]);
    let case = format!(
        "{} first holding {first:.60?}, {} later holding {later:.60?}",
        first_uri.as_str(),
        later_uri.as_str()
    );
    for method in document_methods() {
        for position in positions(later, pair.sampled) {
            let got = ask(&mut both, method, later_uri, position);
            let alone = ask(&mut later_alone, method, later_uri, position);
            let (Ok(got), Ok(alone)) = (got, alone) else {
                tally.failures.push(format!(
                    "{method} on the later buffer at {position:?}, {case}: a handler panicked"
                ));
                continue;
            };
            let agrees = if first == later {
                // One text under either spelling: a location in `A.fs`
                // carries the spelling opened first, which differs between
                // the two worlds, and nothing declines.
                either_spelling(world, &got) == either_spelling(world, &alone)
            } else if got.is_null() {
                tally.declined += usize::from(!alone.is_null());
                true
            } else {
                got == alone
            };
            if agrees {
                tally.answered += usize::from(!got.is_null());
            } else {
                tally.failures.push(format!(
                    "{method} on the later buffer at {position:?}, {case}:\n  both open: {got:?}\n  alone:     {alone:?}"
                ));
            }
        }
        for position in positions(first, pair.sampled) {
            let got = ask(&mut both, method, first_uri, position);
            let alone = ask(&mut first_alone, method, first_uri, position);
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
    let census = coverage::open(file!(), "path_equal_buffers_source", &[]);
    let world = World::new();
    let (a, alias) = (world.a(), world.alias());
    let mut tally = Tally::default();
    for pair in pairs() {
        let before = tally.failures.len();
        // Either spelling may be opened first: the one the project's
        // `<Compile>` names, or the other.
        check(&world, &pair, &a, &alias, &mut tally);
        check(&world, &pair, &alias, &a, &mut tally);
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
    // Not vacuous: a later buffer still gets answers, and some request
    // there declines that has an answer alone.
    assert!(
        answered > 0 && declined > 0,
        "answered {answered}, declined {declined}"
    );
    census.finish(REGENERATE);
}
