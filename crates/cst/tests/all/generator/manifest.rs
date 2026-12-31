//! The manifest of a project's generated files (`borzoi_generate::Manifest`), held to
//! `docs/generator-manifest.md`.
//!
//! What is drawn is a manifest's meaning, which is written out as TOML here and must be
//! read back. Paths are held to a rule put another way, over every short text; and what is
//! made from itself to a search of the graph.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Component, Path};

use borzoi_generate::{
    BadPath, Input, Malformed, Manifest, OutputDirectory, OutputName, PackageName, Source,
    SourcePath,
};
use borzoi_generator::{Table, Value};
use proptest::prelude::*;

use super::any_value;
use super::generate::toml_of;

const DOCUMENT: &str = include_str!("../../../../../docs/generator-manifest.md");

/// An output, as a manifest has it.
#[derive(Debug, Clone)]
struct Entry {
    file: String,
    generator: Source,
    inputs: BTreeMap<String, String>,
    parameters: Option<Table>,
}

/// `text` as a TOML string. JSON's escapes are TOML's.
fn quoted(text: &str) -> String {
    serde_json::to_string(text).unwrap()
}

fn written(directory: &str, symbols: &BTreeMap<String, bool>, entries: &[Entry]) -> String {
    let mut out = format!(
        "version = 1\ndirectory = {}\n[symbols]\n",
        quoted(directory)
    );
    for (name, value) in symbols {
        out += &format!("{} = {value}\n", quoted(name));
    }
    for entry in entries {
        let file = quoted(&entry.file);
        let generator = match &entry.generator {
            Source::Path(path) => quoted(path.as_str()),
            Source::Package(name) => format!("{{ package = {} }}", quoted(name.as_str())),
        };
        out += &format!("[[output]]\nfile = {file}\ngenerator = {generator}\n");
        if let Some(parameters) = &entry.parameters {
            let parameters = toml_of(&Value::Table(parameters.clone()));
            out += &format!("parameters = {parameters}\n");
        }
        out += "[output.inputs]\n";
        for (name, input) in &entry.inputs {
            out += &format!("{} = {}\n", quoted(name), quoted(input));
        }
    }
    out
}

/// The document's own example is a manifest, and says what the document says.
#[test]
fn the_documents_example_is_read() {
    let start = DOCUMENT.find("```toml\n").expect("an example") + "```toml\n".len();
    let end = start + DOCUMENT[start..].find("```").expect("its end");
    let manifest = Manifest::read(&DOCUMENT[start..end]).unwrap();
    assert_eq!(manifest.directory().as_str(), "Generated");
    let symbols = BTreeMap::from([("DEBUG".to_owned(), false)]);
    assert_eq!(manifest.symbols(), &symbols);
    let [output] = manifest.outputs() else {
        panic!("one output");
    };
    assert_eq!(output.file.as_str(), "Record.fs");
    let generator = SourcePath::new("generators/remove-options.wasm").unwrap();
    assert_eq!(output.generator, Source::Path(generator));
    assert_eq!(output.parameters, Table::new());
    let source = Input::Source(SourcePath::new("RecordFile.fs").unwrap());
    assert_eq!(
        output.inputs,
        BTreeMap::from([("source".to_owned(), source)])
    );
}

/// The document's example of an input that is not F# is read as it says.
#[test]
fn the_documents_example_of_an_input_that_is_not_fsharp_is_read() {
    let (_, example) = DOCUMENT
        .split_once("## An input that is not F#\n")
        .expect("the section");
    let (_, example) = example.split_once("```toml\n").expect("an example");
    let (example, _) = example.split_once("```").expect("its end");
    let text = format!("version = 1\ndirectory = \"Generated\"\n{example}");
    let manifest = Manifest::read(&text).unwrap();
    let inputs = &manifest.outputs()[0].inputs;
    let schema = Input::Source(SourcePath::new("api.json").unwrap());
    assert_eq!(inputs, &BTreeMap::from([("schema".to_owned(), schema)]));
}

const DIRECTORIES: &[&str] = &[
    "Generated",
    "src",
    "a.b-c_d",
    "_",
    "obj/Generated",
    "obj/a.b-c_d/_",
    "src2/src2",
];
const FILES: &[&str] = &[
    "A.fs",
    "B.fs",
    "sub-A.fs",
    "deep-er.C.FS",
    "x.y.fs",
    "_1.fs",
];
/// Files that are not generated, some with names near the directories'. None of these is in one of
/// `DIRECTORIES`, but some are in a directory that leads to one.
const SOURCES: &[&str] = &[
    "RecordFile.fs",
    "../up/Shared.fs",
    "../../swagger gitea.json",
    "GeneratedNot/A.fs",
    "Generated.fs",
    "src2/A.fs",
    "obj/A.fs",
    "obj/Generated.fs",
    "obj/GeneratedNot/A.fs",
    "obj/a.b-c_d/A.fs",
    "é/名.fs",
    "..a/...",
];

/// The outputs of a manifest in `directory`, each made from any others, some of them itself,
/// if `cyclic`, and if not from ones before it.
fn entries(directory: &'static str, cyclic: bool) -> impl Strategy<Value = Vec<Entry>> {
    let files = prop::sample::subsequence(FILES, 0..=FILES.len()).prop_shuffle();
    files.prop_flat_map(move |files| {
        let entry = |i: usize| {
            let others = if cyclic {
                files.clone()
            } else {
                files[..i].to_vec()
            };
            let others = others.into_iter().map(|file| format!("{directory}/{file}"));
            let sources = SOURCES.iter().map(|&source| source.to_owned());
            let inputs = prop::sample::select(others.chain(sources).collect::<Vec<_>>());
            let names = prop::sample::select(vec![
                "source",
                "",
                "a b",
                "é.\"q\"",
                "$__toml_private_datetime",
            ]);
            let inputs = prop::collection::btree_map(names.prop_map(str::to_owned), inputs, 0..4);
            let parameters = prop::collection::btree_map("[a-z.é]{0,2}", any_value(), 0..3);
            let parameters = prop::option::of(parameters);
            let file = files[i].to_owned();
            let path = |path| Source::Path(SourcePath::new(path).unwrap());
            let package = |name| Source::Package(PackageName::new(name).unwrap());
            let generator = prop::sample::select(vec![
                path("g.wasm"),
                path("../tools/g h.wasm"),
                package("Some.Plugin-2_x"),
            ]);
            (inputs, parameters, generator).prop_map(move |(inputs, parameters, generator)| Entry {
                file: file.clone(),
                generator,
                inputs,
                parameters,
            })
        };
        (0..files.len()).map(entry).collect::<Vec<_>>()
    })
}

fn in_a_directory(cyclic: bool) -> impl Strategy<Value = (&'static str, Vec<Entry>)> {
    prop::sample::select(DIRECTORIES)
        .prop_flat_map(move |directory| (Just(directory), entries(directory, cyclic)))
}

/// The outputs that `entry` is made from.
fn needs<'a>(directory: &str, entry: &'a Entry) -> Vec<&'a str> {
    let inputs = entry.inputs.values();
    let inside = inputs.filter_map(|input| input.strip_prefix(directory)?.strip_prefix('/'));
    inside.collect()
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(512))]

    /// A manifest is read as what was written, each output after those that it is made from,
    /// and as one value however its outputs are listed.
    #[test]
    fn what_is_written_is_read(
        (directory, entries) in in_a_directory(false),
        symbols in prop::collection::btree_map("[A-Z_]{1,3}", any::<bool>(), 0..3),
        by in 0..6_usize,
    ) {
        let text = written(directory, &symbols, &entries);
        let manifest = Manifest::read(&text).map_err(|e| TestCaseError::fail(format!("{e}: {text}")))?;
        prop_assert_eq!(manifest.directory().as_str(), directory);
        prop_assert_eq!(manifest.symbols(), &symbols);
        prop_assert_eq!(manifest.outputs().len(), entries.len());
        let mut before = BTreeSet::new();
        for output in manifest.outputs() {
            let is_it = |entry: &&Entry| entry.file == output.file.as_str();
            let entry = entries.iter().find(is_it).expect("one that was written");
            prop_assert_eq!(&output.generator, &entry.generator);
            let parameters = entry.parameters.clone().unwrap_or_default();
            prop_assert_eq!(&output.parameters, &parameters);
            let made_from = output.inputs.iter().map(|(name, input)| {
                let input = match input {
                    Input::Source(path) => {
                        assert!(!path.as_str().starts_with(&format!("{directory}/")));
                        path.as_str().to_owned()
                    }
                    Input::Output(file) => format!("{directory}/{file}"),
                };
                (name.clone(), input)
            });
            prop_assert_eq!(&made_from.collect::<BTreeMap<_, _>>(), &entry.inputs);
            for need in needs(directory, entry) {
                prop_assert!(before.contains(need), "{need} of:\n{text}");
            }
            prop_assert!(before.insert(output.file.as_str()), "{} twice", output.file);
        }
        let mut relisted = entries.clone();
        relisted.rotate_left(by % entries.len().max(1));
        if by % 2 == 1 {
            relisted.reverse();
        }
        prop_assert_eq!(&Manifest::read(&written(directory, &symbols, &relisted)), &Ok(manifest));
    }

    /// What is refused as made from itself is, by the outputs it names; and what is not
    /// refused is not.
    #[test]
    fn an_output_made_from_itself_is_refused((directory, entries) in in_a_directory(true)) {
        let made_from: BTreeMap<&str, Vec<&str>> =
            entries.iter().map(|entry| (entry.file.as_str(), needs(directory, entry))).collect();
        // Everything that each is made from, however far.
        let reaches_itself = made_from.keys().any(|start| {
            let mut seen = BTreeSet::new();
            let mut next = made_from[start].clone();
            while let Some(file) = next.pop() {
                if seen.insert(file) {
                    next.extend(&made_from[file]);
                }
            }
            seen.contains(start)
        });
        match Manifest::read(&written(directory, &BTreeMap::new(), &entries)) {
            Ok(_) => prop_assert!(!reaches_itself),
            Err(Malformed::Cycle(files)) => {
                prop_assert!(!files.is_empty());
                for (i, file) in files.iter().enumerate() {
                    let next = files[(i + 1) % files.len()].as_str();
                    prop_assert!(made_from[file.as_str()].contains(&next), "{files:?}");
                }
            }
            Err(other) => prop_assert!(false, "{other}"),
        }
    }
}

/// Every text of up to five of the characters that a rule about paths is about.
fn short_texts() -> Vec<String> {
    let mut all = vec![String::new()];
    let mut last = all.clone();
    for _ in 0..5 {
        let longer = last
            .iter()
            .flat_map(|text| ['a', '.', '/', '\\', '-', 'é', '\n'].map(|c| format!("{text}{c}")));
        last = longer.collect();
        all.extend(last.iter().cloned());
    }
    all
}

/// Paths. A text is a path of its kind where the document says so, put as the standard
/// library reads one: it is what its components are, written again.
#[test]
fn a_text_is_a_path_as_the_document_says() {
    let mut taken = [0; 3];
    for text in short_texts() {
        let components: Vec<_> = Path::new(&text).components().collect();
        let parts: Vec<_> = components
            .iter()
            .map(|c| c.as_os_str().to_str().unwrap())
            .collect();
        let is_plain = parts.join("/") == text && !text.is_empty();
        let ups = components
            .iter()
            .take_while(|c| **c == Component::ParentDir)
            .count();
        let names = |c: &Component| matches!(c, Component::Normal(_));
        let is_source = is_plain
            && ups < components.len()
            && components[ups..].iter().all(names)
            && !text.contains(['\\', '\n']);
        assert_eq!(SourcePath::new(&text).is_ok(), is_source, "{text:?}");
        let is_directory = is_source
            && !text.contains('é')
            && parts.iter().all(|part| !part.starts_with(['.', '-']));
        let is_name = is_directory && parts.len() == 1;
        assert_eq!(
            OutputDirectory::new(&text).is_ok(),
            is_directory,
            "{text:?}"
        );
        // The same text as the name of a file, and as that of a directory it is in.
        for (file, is_file) in [
            (format!("{text}.fs"), is_name),
            (format!("{text}/a.fs"), false),
            (text.clone(), false),
        ] {
            assert_eq!(OutputName::file(&file).is_ok(), is_file, "{file:?}");
        }
        taken[0] += usize::from(is_source);
        taken[1] += usize::from(is_name);
        taken[2] += usize::from(is_directory && !is_name);
    }
    assert!(
        taken[0] > 1000 && taken[1] > 20 && taken[2] > 20,
        "{taken:?}"
    );
}

/// Checks `PackageName::new` on every short text, and on names around the maximum length.
#[test]
fn package_names_follow_the_document() {
    let mut accepted = 0;
    for text in short_texts() {
        let is_name = text.starts_with('a')
            && text.ends_with('a')
            && text.chars().all(|c| matches!(c, 'a' | '.' | '-'))
            && !["..", ".-", "-.", "--"]
                .iter()
                .any(|two| text.contains(two));
        assert_eq!(PackageName::new(&text).is_some(), is_name, "{text:?}");
        accepted += usize::from(is_name);
    }
    assert!(accepted > 10, "{accepted}");
    assert!(PackageName::new("Az_9.x").is_some());
    assert!(PackageName::new("é").is_none());
    for (bytes, is_name) in [(100, true), (101, false)] {
        assert_eq!(PackageName::new(&"a".repeat(bytes)).is_some(), is_name);
    }
}

/// `generator` is either a string or a table whose only key is `package`.
#[test]
fn a_generator_is_a_path_or_a_package() {
    let read = |generator: &str| {
        let text = format!(
            "version = 1\ndirectory = \"G\"\n[[output]]\nfile = \"A.fs\"\ngenerator = {generator}\n"
        );
        Manifest::read(&text).map_err(|error| error.to_string())
    };
    assert!(read("{ package = \"A.B\" }").is_ok());
    for generator in [
        "{}",
        "{ package = 1 }",
        "{ package = \"A\", version = \"1\" }",
        "{ path = \"g.wasm\" }",
        "[]",
        "[\"A\"]",
        "1",
        "2026-12-30",
    ] {
        let error = read(generator).unwrap_err();
        let says = "expected a path, or a table that contains only the key `package`";
        assert!(error.contains(says), "{generator}: {error}");
    }
    let error = read("{ package = \"A..B\" }").unwrap_err();
    assert!(error.contains("invalid package name \"A..B\""), "{error}");
}

/// The value of each key is of the key's own kind, and one of any other is refused.
#[test]
fn a_value_of_another_kind_is_refused() {
    let kinds = [
        ("text", "\"A.fs\""),
        ("number", "1"),
        ("number", "1.0"),
        ("bool", "true"),
        ("date", "2026-12-27"),
        ("date", "2026-12-27T00:00:00Z"),
        ("date", "00:00:00"),
        ("array", "[]"),
        ("array", "[1]"),
        ("array", "[\"A.fs\"]"),
        ("array", "[[\"A.fs\", \"g.wasm\", {}, \"\"]]"),
        ("array", "[2026-12-27]"),
        ("table", "{ a = \"B.fs\" }"),
        ("table", "{}"),
    ];
    let head = "version = 1\ndirectory = \"G\"\n";
    let output = format!("{head}[[output]]\nfile = \"A.fs\"\ngenerator = \"g.wasm\"\n");
    let without = |key: &str| {
        let lines = output.lines().filter(|line| !line.starts_with(key));
        lines.map(|line| format!("{line}\n")).collect::<String>()
    };
    for (key, wanted, before) in [
        ("directory", "text", "version = 1\n".to_owned()),
        ("symbols", "table", head.to_owned()),
        ("symbols.A", "bool", head.to_owned()),
        ("output", "array", head.to_owned()),
        ("file", "text", without("file")),
        ("generator", "text", without("generator")),
        ("inputs", "table", output.clone()),
        ("inputs.a", "text", output.clone()),
        ("parameters", "table", output.clone()),
    ] {
        for (kind, value) in kinds {
            // An array is of outputs, and a symbol's value is no text.
            let is_wanted = match key {
                "output" => value == "[]",
                "symbols" => value == "{}",
                _ => kind == wanted,
            };
            let read = Manifest::read(&format!("{before}{key} = {value}\n"));
            assert_eq!(read.is_ok(), is_wanted, "{key} = {value}: {read:?}");
        }
    }
}

/// Generators can't take some of the values that TOML has. The error gives the path to the value.
#[test]
fn unsupported_parameters_are_refused() {
    let read = |parameters: &str| {
        let text = format!(
            "version = 1\ndirectory = \"G\"\n[[output]]\nfile = \"A.fs\"\ngenerator = \"g\"\n\
             [output.parameters]\n{parameters}\n"
        );
        Manifest::read(&text).map(|manifest| manifest.outputs()[0].parameters.clone())
    };
    for (written, at) in [
        ("a = 1.0", "\"a\" of \"A.fs\" is a floating-point number"),
        ("a = inf", "\"a\" of \"A.fs\" is a floating-point number"),
        (
            "a.b = [1, 2026-12-28]",
            "\"a\".\"b\"[1] of \"A.fs\" is a date",
        ),
        ("a = 00:00:00", "\"a\" of \"A.fs\" is a date or time"),
        (
            "a = 9223372036854775808",
            "\"a\" of \"A.fs\" doesn't fit in a signed 64-bit integer",
        ),
    ] {
        let error = read(written).unwrap_err();
        assert!(matches!(error, Malformed::Parameter { .. }), "{error:?}");
        assert!(error.to_string().contains(at), "{error}");
    }
    // The error is about the right output.
    let second = "\n[[output]]\nfile = \"B.fs\"\ngenerator = \"g\"\nparameters = { a = 1.0 }";
    let error = read(&format!("a = 1{second}")).unwrap_err().to_string();
    assert!(error.contains("\"a\" of \"B.fs\""), "{error}");
    // Copying the path to each item, rather than only when there's an error, would make this slow.
    let (key, items) = ("k".repeat(1_000_000), "1, ".repeat(200_000));
    assert!(read(&format!("{key} = [{items}]")).is_ok());
    let numbers = "a = -9223372036854775808\nb = 0x1F\nc = 1_000";
    let expected = [("a", i64::MIN), ("b", 31), ("c", 1000)];
    let expected = expected.map(|(key, n)| (key.to_owned(), Value::Integer(n)));
    assert_eq!(read(numbers), Ok(expected.into()));
    // `a` in each of these is inside no lists or tables, and `true` is inside `n`.
    let lists = |n| format!("a = {}true{}", "[".repeat(n), "]".repeat(n));
    let tables = |n| format!("a = {}true{}", "{ a = ".repeat(n), " }".repeat(n));
    let dotted = |n| format!("a{} = true", ".a".repeat(n));
    let headers = |n| format!("[output.parameters.a{}]\na = true", ".a".repeat(n - 1));
    let mixed = |n| format!("a = {}true{}", "[{ a = ".repeat(n / 2), " }]".repeat(n / 2));
    let ways: [&dyn Fn(usize) -> String; 5] = [&lists, &tables, &dotted, &headers, &mixed];
    for (i, nested) in ways.into_iter().enumerate() {
        assert!(read(&nested(64)).is_ok(), "{i}: {:?}", read(&nested(64)));
        for depth in [66, 1000, 100_000] {
            assert!(read(&nested(depth)).is_err(), "{i} {depth}");
        }
    }
    let error = read(&lists(65)).unwrap_err().to_string();
    assert!(
        error.contains("is inside too many lists and tables"),
        "{error}"
    );
}

/// A path of 1024 bytes is taken, and a name of 255, and no longer one. A directory is held to both.
#[test]
fn a_path_is_of_a_bounded_length() {
    for (bytes, is_one) in [(1023, true), (1024, true), (1025, false), (100_001, false)] {
        // `a/a/…/aa…`, whose parts but the last are of one letter.
        let text = format!("{}{}", "a/".repeat(500), "a".repeat(bytes - 1000));
        assert_eq!(text.len(), bytes);
        assert_eq!(SourcePath::new(&text).is_ok(), is_one, "{bytes}");
        let bad = (!is_one).then_some(BadPath::Long(if bytes > 1255 { 255 } else { 1024 }));
        assert_eq!(OutputDirectory::new(&text).err(), bad, "{bytes}");
    }
    for (bytes, is_one) in [(254, true), (255, true), (256, false), (100_001, false)] {
        let directory = "a".repeat(bytes);
        for directory in [&directory, &format!("a/{directory}/a")] {
            let bad = (!is_one).then_some(BadPath::Long(255));
            assert_eq!(OutputDirectory::new(directory).err(), bad, "{bytes}");
        }
        let file = format!("{}.fs", "a".repeat(bytes - 3));
        assert_eq!(OutputName::file(&file).is_ok(), is_one, "{bytes}");
    }
}

/// Each way to be no manifest is refused for that, in words that name what is wrong.
#[test]
fn what_is_no_manifest_is_refused() {
    let head = "version = 1\ndirectory = \"Gen\"\n";
    let output = |file: &str, input: &str| {
        format!("[[output]]\nfile = \"{file}\"\ngenerator = \"g.wasm\"\ninputs.a = \"{input}\"\n")
    };
    let refused = |text: &str, says: &[&str]| {
        let error = Manifest::read(text).expect_err(text);
        let said = error.to_string();
        for say in says {
            assert!(said.contains(say), "{said} of:\n{text}");
        }
        error
    };
    // The version is looked at before any key that a later one may have.
    let later = refused("version = 2\nnew = []\n", &["version 2", "version 1"]);
    assert_eq!(later, Malformed::Version(2));
    for (text, says) in [
        ("", "version"),
        ("version = \"1\"\ndirectory = \"Gen\"\n", "version"),
        ("version = 1\n", "directory"),
        ("version = 1\ndirectory = \"Gen\"\nversion = 1\n", "version"),
        (
            "version = 1\ndirectory = \"Gen\"\ndirectry = 1\n",
            "directry",
        ),
        ("version = 1\ndirectory = \"Gen\"\nsymbols.A = 1\n", "A = 1"),
        (
            "version = 1\ndirectory = \"Gen\"\n[[output]]\nfile = \"A.fs\"\n",
            "generator",
        ),
        (
            "version = 1\ndirectory = \"Gen\"\n[[output]]\nfile = \"A.fs\"\ngenerator = \"g\"\nsymbols = {}\n",
            "symbols",
        ),
    ] {
        assert!(
            matches!(refused(text, &[says]), Malformed::Toml(_)),
            "{text}"
        );
    }
    for value in [true, false] {
        let text = format!("{head}symbols.COMPILED = {value}\n");
        assert_eq!(refused(&text, &["COMPILED"]), Malformed::GivesCompiled);
    }
    for (text, key, why) in [
        (
            "version = 1\ndirectory = \"../Gen\"\n".to_owned(),
            "directory",
            BadPath::Start('.'),
        ),
        (
            format!("{head}{}", output(".A.fs", "B.fs")),
            "file",
            BadPath::Start('.'),
        ),
        (
            "version = 1\ndirectory = \"src/.git\"\n".to_owned(),
            "directory",
            BadPath::Start('.'),
        ),
        (
            "version = 1\ndirectory = \"src/Gen/\"\n".to_owned(),
            "directory",
            BadPath::EmptyPart,
        ),
        (
            "version = 1\ndirectory = \"/src/Gen\"\n".to_owned(),
            "directory",
            BadPath::EmptyPart,
        ),
        (
            format!("{head}{}", output("sub/A.fs", "B.fs")),
            "file",
            BadPath::Character('/'),
        ),
        (
            format!("{head}{}", output("A.fsi", "B.fs")),
            "file",
            BadPath::Extension,
        ),
        (
            format!("{head}{}", output("A.fs", "/B.fs")),
            "inputs",
            BadPath::EmptyPart,
        ),
        (
            format!("{head}{}", output("A.fs", "b/../B.fs")),
            "inputs",
            BadPath::Dots,
        ),
        (
            format!("{head}[[output]]\nfile = \"A.fs\"\ngenerator = 'a\\g'\n"),
            "generator",
            BadPath::Character('\\'),
        ),
    ] {
        let error = refused(&text, &[key]);
        assert!(
            matches!(&error, Malformed::Path { key: k, why: w, .. } if (*k, w) == (key, &why)),
            "{error:?}"
        );
    }
    let twice = format!("{head}{}{}", output("A.fs", "B.fs"), output("A.fs", "C.fs"));
    assert!(matches!(refused(&twice, &["A.fs"]), Malformed::Twice(_)));
    for (one, other, says) in [
        ("A.fs", "a.fs", ["\"A.fs\"", "\"a.fs\""]),
        ("Sub.fs", "sub.FS", ["\"Sub.fs\"", "\"sub.FS\""]),
    ] {
        let text = format!("{head}{}{}", output(one, "B.fs"), output(other, "C.fs"));
        assert!(matches!(refused(&text, &says), Malformed::CaseAlone(..)));
    }
    for directory in ["Gen", "obj/Gen"] {
        let head = format!("version = 1\ndirectory = {directory:?}\n");
        // What is written as in the directory is an output, or is refused.
        for name in ["B.fs", "a.fs", "x.json", "Gen/A.fs"] {
            let input = format!("{directory}/{name}");
            let text = format!("{head}{}", output("A.fs", &input));
            let says = ["\"A.fs\"".to_owned(), format!("{input:?}")];
            let error = refused(&text, &[&says[0], &says[1]]);
            assert!(matches!(error, Malformed::NoOutput { .. }), "{error:?}");
        }
        // Where anything else leads is not said here.
        for input in [
            &format!("{}/A.fs", directory.to_lowercase()),
            &format!("{}/A.fs", directory.to_uppercase()),
            directory,
            &format!("{directory}.fs"),
            &format!("{directory}2/A.fs"),
            &format!("../P/{directory}/A.fs"),
            &format!("other/{directory}/A.fs"),
            "日本語/A.fs",
        ] {
            let manifest = Manifest::read(&format!("{head}{}", output("A.fs", input))).unwrap();
            let source = Input::Source(SourcePath::new(input).unwrap());
            assert_eq!(manifest.outputs()[0].inputs["a"], source);
        }
        // Nothing there is a generator, whether or not it is an output.
        for name in ["g.wasm", "A.fs"] {
            let generator = format!("{directory}/{name}");
            let text = format!("{head}[[output]]\nfile = \"A.fs\"\ngenerator = {generator:?}\n");
            let says = format!("the generator of \"A.fs\" is {generator:?}");
            let error = refused(&text, &[&says]);
            assert!(
                matches!(error, Malformed::GeneratorInside { .. }),
                "{error:?}"
            );
        }
    }
    let round = [
        ("A.fs", "Gen/B.fs"),
        ("B.fs", "Gen/C.fs"),
        ("C.fs", "Gen/B.fs"),
    ];
    let round = round.map(|(file, input)| output(file, input)).concat();
    refused(
        &format!("{head}{round}"),
        &["\"B.fs\" from \"C.fs\" from \"B.fs\""],
    );
}
