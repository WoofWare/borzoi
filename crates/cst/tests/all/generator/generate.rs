//! Every output of a manifest (`borzoi_generate::generate`), over drawn projects whose
//! generators are the fixture's: each gives a file made from every input that it asks for.
//!
//! What an output must be is computed here by recursion from what it is made from
//! ([`Project::expected`]), with no manifest and no order, and by the fixture as a native
//! function.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::sync::LazyLock;

use borzoi_cst::language_version::LanguageVersion;
use borzoi_cst::parser::{FileKind, ParseOptions, parse_with_options};
use borzoi_generate::{Contents, Manifest, Source, Why, generate};
use borzoi_generator::{Language, MAX_INPUT_BYTES, MAX_LINE_BYTES, Refusal, Request, Value};
use borzoi_generator_fixture::{Plan, file_of};
use borzoi_print::print_impl_file;
use proptest::prelude::*;

use super::module::bytes_of;

pub static FIXTURE: LazyLock<Vec<u8>> = LazyLock::new(|| bytes_of("borzoi-generator-fixture"));

pub const FILES: [&str; 4] = ["A.fs", "B.fs", "sub-C.fs", "D.fs"];
pub const SOURCES: [(&str, &[u8]); 8] = [
    ("one.fs", b"module A\nlet x = 1\n"),
    ("../two.fsi", b"module B\nval x : int\n"),
    // A file that starts with a byte-order mark, and has the ends of lines of Windows.
    ("three.fs", b"\xef\xbb\xbfmodule C\r\nlet y = 2\r\n"),
    (
        "if.fs",
        b"module D\n#if FLAG\nlet z = 1\n#else\nlet z = \"\xc3\xa9\"\n#endif\n",
    ),
    // A file that has no tree, since it is not UTF-8, though its name is F#'s.
    ("latin.fs", b"module E\nlet x = \"\xe9\"\n"),
    // Files that are not F#, one of them not UTF-8.
    ("api.json", b"{ \"a\": 1 }\n"),
    ("../raw.bin", b"\xef\xbb\xbf\r\n\0\xff\r"),
    ("empty", b""),
];

/// Which of an input's two forms a generator asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Form {
    /// Only declared, and never asked for.
    Neither,
    Tree,
    Bytes,
    Both,
}

/// A project. Its output `FILES[i]` is made from the sources and the other outputs that
/// `made_from[i]` names, each of which its generator asks for by a name of its own.
#[derive(Debug, Clone)]
pub struct Project {
    pub made_from: Vec<BTreeMap<String, Form>>,
    /// How many the generator asks for at a time.
    rounds: usize,
    flag: bool,
}

/// A name that is not the file's.
fn name_of(path: &str) -> String {
    format!("input {path}")
}

impl Project {
    /// The path of each input that the generator of `FILES[i]` asks for, and whether it is for
    /// the file's tree or its bytes.
    fn asks(&self, i: usize) -> Vec<(&str, bool)> {
        let forms = self.made_from[i].iter().flat_map(|(path, form)| {
            let forms: &[bool] = match form {
                Form::Neither => &[],
                Form::Tree => &[true],
                Form::Bytes => &[false],
                Form::Both => &[true, false],
            };
            forms.iter().map(move |is_tree| (path.as_str(), *is_tree))
        });
        forms.collect()
    }

    fn plan(&self, i: usize) -> Plan {
        let asks = self.asks(i).into_iter().map(|(path, is_tree)| {
            let input = name_of(path);
            let language = Language::V9_0;
            if is_tree {
                Request::SyntaxTree { input, language }
            } else {
                Request::FileBytes { input }
            }
        });
        Plan {
            asks: asks.collect(),
            rounds: vec![self.rounds],
            again: false,
            nested: i,
            rest: Value::Boolean(false),
        }
    }

    /// The manifest, with its outputs listed from the `from`th on and then the others.
    pub fn manifest(&self, from: usize) -> String {
        let mut out = format!(
            "version = 1\ndirectory = \"Gen\"\nsymbols.FLAG = {}\n",
            self.flag
        );
        let count = self.made_from.len();
        for i in (0..count).map(|i| (i + from) % count) {
            let parameters = toml_of(&Value::Table(self.plan(i).parameters()));
            out += &format!(
                "[[output]]\nfile = {:?}\ngenerator = \"g.wasm\"\nparameters = {}\n[output.inputs]\n",
                FILES[i], parameters
            );
            for path in self.made_from[i].keys() {
                out += &format!("{:?} = {path:?}\n", name_of(path));
            }
        }
        out
    }

    /// The contents of the file that an output is made from as `path`.
    fn contents(&self, path: &str) -> Vec<u8> {
        match path.strip_prefix("Gen/") {
            Some(file) => {
                let i = FILES.iter().position(|f| *f == file).unwrap();
                self.expected(i).into_bytes()
            }
            None => {
                let source = SOURCES.iter().find(|(p, _)| *p == path);
                source.unwrap().1.to_vec()
            }
        }
    }

    /// The output `FILES[i]`.
    pub fn expected(&self, i: usize) -> String {
        let mut symbols = HashSet::from(["COMPILED".to_owned()]);
        symbols.extend(self.flag.then(|| "FLAG".to_owned()));
        let answers = self.asks(i).into_iter().map(|(path, is_tree)| {
            let contents = self.contents(path);
            if !is_tree {
                return contents;
            }
            let options = ParseOptions {
                file_kind: match path.ends_with(".fsi") {
                    true => FileKind::Sig,
                    false => FileKind::Impl,
                },
                symbols: &symbols,
                lang: LanguageVersion::V9_0,
            };
            let parse = parse_with_options(std::str::from_utf8(&contents).unwrap(), options);
            borzoi_syntax_wire::write(&parse).unwrap()
        });
        let answers: Vec<Vec<u8>> = answers.collect();
        let subject = self.plan(i).subject();
        let parts = std::iter::once(&subject).chain(&answers);
        print_impl_file(&file_of(parts.map(Vec::as_slice), i))
    }
}

pub fn project() -> impl Strategy<Value = Project> {
    let made_from = |i: usize| {
        let outputs = FILES[..i].iter().map(|file| format!("Gen/{file}"));
        let sources = SOURCES.iter().map(|(path, _)| (*path).to_owned());
        let all: Vec<String> = outputs.chain(sources).collect();
        let count = all.len();
        prop::sample::subsequence(all, 0..=count).prop_flat_map(|paths| {
            let forms = paths.into_iter().map(|path| {
                let is_fsharp = path.ends_with(".fs") || path.ends_with(".fsi");
                let forms = if is_fsharp && path != "latin.fs" {
                    vec![Form::Neither, Form::Tree, Form::Bytes, Form::Both]
                } else {
                    vec![Form::Neither, Form::Bytes]
                };
                (Just(path), prop::sample::select(forms))
            });
            let forms = forms.collect::<Vec<_>>();
            forms.prop_map(|forms| forms.into_iter().collect())
        })
    };
    let made_from =
        (1..=FILES.len()).prop_flat_map(move |count| (0..count).map(made_from).collect::<Vec<_>>());
    (made_from, 1..4_usize, any::<bool>()).prop_map(|(made_from, rounds, flag)| Project {
        made_from,
        rounds,
        flag,
    })
}

/// What a project's files hold, by their paths.
fn read_from<'a>(
    files: &'a BTreeMap<&str, Vec<u8>>,
) -> impl FnMut(&Source) -> Result<Vec<u8>, String> + 'a {
    |path| {
        let contents = files.get(&*path.to_string());
        contents.cloned().ok_or_else(|| format!("no {path}"))
    }
}

fn files() -> BTreeMap<&'static str, Vec<u8>> {
    let sources = SOURCES
        .iter()
        .map(|(path, contents)| (*path, contents.to_vec()));
    sources.chain([("g.wasm", FIXTURE.clone())]).collect()
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(96))]

    /// Every output is what its generator gives of the files it is made from, those that are
    /// generated being what is generated for them, whatever the order of the manifest.
    #[test]
    fn each_output_is_made_from_what_the_manifest_says(project in project(), from in 0..4_usize) {
        let text = project.manifest(from);
        let manifest = Manifest::read(&text).map_err(|e| TestCaseError::fail(format!("{e}:\n{text}")))?;
        // Each file is read once, and none that no output names.
        let files = files();
        let mut read = Vec::new();
        let mut from_files = read_from(&files);
        let contents = Contents::read(&manifest, |path| {
            read.push(path.to_string());
            from_files(path)
        });
        let named = project.made_from.iter().flat_map(BTreeMap::keys);
        let named = named.filter(|path| !path.starts_with("Gen/"));
        let named: BTreeSet<String> = named.cloned().chain(["g.wasm".to_owned()]).collect();
        prop_assert_eq!(read.len(), named.len());
        prop_assert_eq!(read.into_iter().collect::<BTreeSet<_>>(), named);

        let made = generate(&contents.unwrap()).expect("every output");
        let made: BTreeMap<&str, &String> = made.iter().map(|(file, text)| (file.as_str(), text)).collect();
        prop_assert_eq!(made.len(), project.made_from.len());
        for (i, file) in FILES.iter().enumerate().take(made.len()) {
            prop_assert_eq!(made[file], &project.expected(i), "{} of:\n{}", file, text);
            // As the format of an output is: lines end in a line feed alone, and the last too.
            let is_formatted = made[file].ends_with('\n') && !made[file].contains(['\r', '\u{feff}']);
            prop_assert!(is_formatted, "{:?}", made[file]);
        }
    }
}

/// Runs a manifest that is `outputs` after its head, over [`files`] and `more`, and gives
/// what each failure says.
fn failures(outputs: &str, more: &[(&'static str, &[u8])]) -> Vec<(String, Why)> {
    let text = format!("version = 1\ndirectory = \"Gen\"\n{outputs}");
    let manifest = Manifest::read(&text).unwrap_or_else(|e| panic!("{e}:\n{text}"));
    let mut files = files();
    files.extend(
        more.iter()
            .map(|(path, contents)| (*path, contents.to_vec())),
    );
    let contents = Contents::read(&manifest, read_from(&files)).expect("every file");
    let failures = generate(&contents).expect_err("a failure");
    failures
        .into_iter()
        .map(|failure| (failure.to_string(), failure.why))
        .collect()
}

/// Writes `value` as TOML, on one line. JSON strings are also TOML strings.
pub fn toml_of(value: &Value) -> String {
    let text = |text: &String| serde_json::to_string(text).unwrap();
    match value {
        Value::Text(value) => text(value),
        Value::Integer(value) => value.to_string(),
        Value::Boolean(value) => value.to_string(),
        Value::List(items) => {
            let items: Vec<String> = items.iter().map(toml_of).collect();
            format!("[{}]", items.join(", "))
        }
        Value::Table(table) => {
            let entry =
                |(key, value): (&String, &Value)| format!("{} = {}", text(key), toml_of(value));
            let entries: Vec<String> = table.iter().map(entry).collect();
            format!("{{ {} }}", entries.join(", "))
        }
    }
}

/// The generator that makes `asks`, one at a time.
pub fn asking(asks: Vec<Request>) -> Plan {
    Plan {
        asks,
        rounds: vec![1],
        again: false,
        nested: 0,
        rest: Value::Boolean(false),
    }
}

/// An output whose generator asks for the tree of each of `inputs`, by the names before their
/// paths.
pub fn output(file: &str, inputs: &[(&str, &str)]) -> String {
    let asks = inputs.iter().map(|(name, _)| Request::SyntaxTree {
        input: (*name).to_owned(),
        language: Language::V9_0,
    });
    output_of(file, inputs, &asking(asks.collect()))
}

/// An output of the generator `plan`.
pub fn output_of(file: &str, inputs: &[(&str, &str)], plan: &Plan) -> String {
    let parameters = toml_of(&Value::Table(plan.parameters()));
    let inputs = inputs
        .iter()
        .map(|(name, path)| format!("{name} = {path:?}\n"));
    format!(
        "[[output]]\nfile = {file:?}\ngenerator = \"g.wasm\"\nparameters = {}\n[output.inputs]\n{}",
        parameters,
        inputs.collect::<String>()
    )
}

/// A failure says which output, which generator, which file and where in it.
#[test]
fn a_failure_says_what_and_where() {
    let one = |outputs: &str, more: &[(&'static str, &[u8])], says: &str| {
        let mut all = failures(outputs, more);
        assert_eq!(all.len(), 1, "{all:?}");
        let (said, why) = all.remove(0);
        assert!(
            said.starts_with("A.fs is not generated by g.wasm: "),
            "{said}"
        );
        assert!(said.contains(says), "{said}, and not {says}");
        why
    };
    let why = one(
        &output("A.fs", &[("a", "bad.fs")]),
        &[("bad.fs", b"module A\n\nlet = 1\nlet y = 2\n")],
        "(it is bad.fs:3)",
    );
    assert!(
        matches!(
            why,
            Why::Refused {
                refusal: Refusal::Unparsed { .. },
                ..
            }
        ),
        "{why:?}"
    );
    // A directive that the host can't read, which also keeps the file from parsing.
    let file = b"module A\nlet x = 1 #light\n";
    let why = one(
        &output("A.fs", &[("a", "light.fs")]),
        &[("light.fs", file)],
        "has the directive `#light` at byte 19. doggerel can't read a file with that directive yet \
         (it is light.fs:2)",
    );
    let refusal = Refusal::SkippedDirective {
        input: "a".to_owned(),
        text: "#light".to_owned(),
        range: 19..25,
    };
    let about = Some("light.fs:2".to_owned());
    assert_eq!(why, Why::Refused { refusal, about });
    let line = format!("module A\n\n//{}\n", " ".repeat(MAX_LINE_BYTES));
    one(
        &output("A.fs", &[("a", "line.fs")]),
        &[("line.fs", line.as_bytes())],
        "line 3 of the input \"a\" is longer than 4194303 bytes (it is line.fs:3)",
    );
    // One of the preprocessor.
    one(
        &output("A.fs", &[("a", "bad.fs")]),
        &[("bad.fs", b"module A\n#endif\n")],
        "(it is bad.fs:2)",
    );
    let why = one(
        &output("A.fs", &[("a", "if.fs")]),
        &[],
        "asks whether FLAG is defined",
    );
    let Why::Refused { about, .. } = why else {
        panic!("{why:?}");
    };
    assert_eq!(about.as_deref(), Some("if.fs"));
    let why = one(
        &output("A.fs", &[("a", "x.json")]),
        &[("x.json", b"{}")],
        "the syntax tree of \"a\", which is not an F# file (it is x.json)",
    );
    let refusal = Refusal::NotFSharp("a".to_owned());
    let about = Some("x.json".to_owned());
    assert_eq!(why, Why::Refused { refusal, about });
    let why = one(
        &output("A.fs", &[("a", "x.fs")]),
        &[("x.fs", b"\xff")],
        "the syntax tree of \"a\", which is not UTF-8 (it is x.fs)",
    );
    let refusal = Refusal::NotUtf8("a".to_owned());
    let about = Some("x.fs".to_owned());
    assert_eq!(why, Why::Refused { refusal, about });
    let long = vec![b' '; MAX_INPUT_BYTES + 1];
    let input = "a".to_owned();
    let why = one(
        &output_of(
            "A.fs",
            &[("a", "x.json")],
            &asking(vec![Request::FileBytes { input }]),
        ),
        &[("x.json", &long)],
        "(it is x.json)",
    );
    let refusal = Refusal::TooLong("a".to_owned());
    let about = Some("x.json".to_owned());
    assert_eq!(why, Why::Refused { refusal, about });
    let why = one(
        "[[output]]\nfile = \"A.fs\"\ngenerator = \"g.wasm\"\n",
        &[("g.wasm", b"no")],
        "",
    );
    assert!(matches!(why, Why::NotAGenerator(_)), "{why:?}");
}

/// Every output that fails for a reason of its own is told, and one that only lacks another
/// is not; and there is no output if there is a failure.
#[test]
fn each_failure_is_told_once() {
    let outputs = [
        output("A.fs", &[("a", "bad.fs")]),
        output("B.fs", &[("a", "Gen/A.fs")]),
        output("C.fs", &[("a", "Gen/B.fs"), ("z", "x.json")]),
        output("D.fs", &[("a", "one.fs")]),
        output("E.fs", &[("a", "x.json")]),
        output("F.fs", &[("a", "Gen/A.fs")]).replace("\"g.wasm\"", "\"no.wasm\""),
    ];
    let bad: &[(&str, &[u8])] = &[
        ("bad.fs", b"let x = (1\n"),
        ("x.json", b"{}"),
        ("no.wasm", b"no"),
    ];
    let said = failures(&outputs.concat(), bad);
    let files: Vec<&str> = said
        .iter()
        .map(|(said, _)| said.split(' ').next().unwrap())
        .collect();
    assert_eq!(files, ["A.fs", "E.fs", "F.fs"], "{said:?}");
}

/// Every file that cannot be read is told, with the reader's error.
#[test]
fn each_file_that_cannot_be_read_is_told() {
    let outputs = output(
        "A.fs",
        &[("a", "no.fs"), ("b", "one.fs"), ("c", "../nor.fs")],
    );
    let text = format!("version = 1\ndirectory = \"Gen\"\n{outputs}");
    let manifest = Manifest::read(&text).unwrap();
    let files = files();
    let errors = Contents::read(&manifest, read_from(&files)).expect_err("two errors");
    let errors: Vec<_> = errors
        .iter()
        .map(|(path, error)| (path.to_string(), error.as_str()))
        .collect();
    assert_eq!(
        errors,
        [("../nor.fs", "no ../nor.fs"), ("no.fs", "no no.fs")]
            .map(|(path, error)| (path.to_owned(), error))
    );
}

/// An output as deep as the print wire takes is generated, whatever stack the caller has.
#[test]
fn a_deep_output_needs_no_stack_of_the_callers() {
    let plan = Plan {
        asks: Vec::new(),
        rounds: vec![1],
        again: false,
        // The declaration is a level, and so is the constant inside the others.
        nested: borzoi_print_wire::MAX_DEPTH - 2,
        rest: Value::Boolean(false),
    };
    let parameters = toml_of(&Value::Table(plan.parameters()));
    let text = format!(
        "version = 1\ndirectory = \"Gen\"\n\
         [[output]]\nfile = \"A.fs\"\ngenerator = \"g.wasm\"\nparameters = {parameters}\n"
    );
    let manifest = Manifest::read(&text).unwrap();
    let files = files();
    let contents = Contents::read(&manifest, read_from(&files)).unwrap();
    let made = std::thread::scope(|scope| {
        let small = std::thread::Builder::new().stack_size(256 << 10);
        small
            .spawn_scoped(scope, || generate(&contents))
            .unwrap()
            .join()
            .unwrap()
    });
    let made = made.expect("an output");
    let lazies = made.values().next().unwrap().matches("lazy").count();
    assert_eq!(lazies, plan.nested);
}
