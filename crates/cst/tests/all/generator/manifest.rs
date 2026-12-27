//! The manifest of a project's generated files (`borzoi_generate::Manifest`), held to
//! `docs/generator-manifest.md`.
//!
//! What is drawn is a manifest's meaning, which is written out as TOML here and must be
//! read back. Paths are held to a rule put another way, over every short text; and what is
//! made from itself to a search of the graph.

use std::collections::{BTreeMap, BTreeSet};
use std::os::unix::fs::MetadataExt as _;
use std::path::{Component, Path};

use borzoi_generate::{BadPath, Input, Malformed, Manifest, OutputPath, SourcePath};
use borzoi_oracle_harness::hostile::{Dimension, coverage, name};
use proptest::prelude::*;

const DOCUMENT: &str = include_str!("../../../../../docs/generator-manifest.md");

/// An output, as a manifest has it.
#[derive(Debug, Clone)]
struct Entry {
    file: String,
    generator: String,
    inputs: BTreeMap<String, String>,
    parameters: Option<String>,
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
        let (file, generator) = (quoted(&entry.file), quoted(&entry.generator));
        out += &format!("[[output]]\nfile = {file}\ngenerator = {generator}\n");
        if let Some(parameters) = &entry.parameters {
            out += &format!("parameters = {}\n", quoted(parameters));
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
    assert_eq!(output.generator.as_str(), "generators/remove-options.wasm");
    assert_eq!(output.parameters, "");
    let source = Input::Source(SourcePath::new("RecordFile.fs").unwrap());
    assert_eq!(
        output.inputs,
        BTreeMap::from([("source".to_owned(), source)])
    );
}

const DIRECTORIES: &[&str] = &["Generated", "src/gen", "a.b-c_d/0"];
const FILES: &[&str] = &[
    "A.fs",
    "B.fs",
    "sub/A.fs",
    "sub/deep-er/C.FS",
    "x.y.fs",
    "_1.fs",
];
/// Files that are not generated, some with names near the directories'.
const SOURCES: &[&str] = &[
    "RecordFile.fs",
    "../up/Shared.fs",
    "../../swagger gitea.json",
    "GeneratedNot/A.fs",
    "Generated.fs",
    "src/A.fs",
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
            let parameters = prop::option::of(prop::sample::select(vec!["", "a = 1\n", "\"\\é"]));
            let file = files[i].to_owned();
            let generator = prop::sample::select(vec!["g.wasm", "../tools/g h.wasm"]);
            (inputs, parameters, generator).prop_map(move |(inputs, parameters, generator)| Entry {
                file: file.clone(),
                generator: generator.to_owned(),
                inputs,
                parameters: parameters.map(str::to_owned),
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
            prop_assert_eq!(output.generator.as_str(), &entry.generator);
            prop_assert_eq!(&output.parameters, entry.parameters.as_deref().unwrap_or(""));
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
            before.insert(output.file.as_str());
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
    let mut taken = [0; 2];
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
            && ups == 0
            && !text.contains('é')
            && parts.iter().all(|part| !part.starts_with(['.', '-']));
        assert_eq!(
            OutputPath::directory(&text).is_ok(),
            is_directory,
            "{text:?}"
        );
        // The same text as the name of a file, and as that of a file's directory.
        for (file, is_file) in [
            (format!("{text}.fs"), is_directory),
            (format!("{text}.fs/a.fs"), false),
            (text.clone(), false),
        ] {
            assert_eq!(OutputPath::file(&file).is_ok(), is_file, "{file:?}");
        }
        taken[0] += usize::from(is_source);
        taken[1] += usize::from(is_directory);
    }
    assert!(taken[0] > 1000 && taken[1] > 50, "{taken:?}");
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
        ("parameters", "text", output.clone()),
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

/// A path of 1024 bytes is one, and a longer one is not.
#[test]
fn a_path_is_no_longer_than_macos_opens() {
    for (bytes, is_one) in [(1023, true), (1024, true), (1025, false), (100_001, false)] {
        // `a/a/…/aa…`, whose parts but the last are of one letter.
        let text = format!("{}{}", "a/".repeat(500), "a".repeat(bytes - 1000));
        assert_eq!(text.len(), bytes);
        assert_eq!(SourcePath::new(&text).is_ok(), is_one, "{bytes}");
        assert_eq!(OutputPath::directory(&text).is_ok(), is_one, "{bytes}");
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
            format!("{head}{}", output("../A.fs", "B.fs")),
            "file",
            BadPath::Start('.'),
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
        ("Sub/A.fs", "sub/B.fs", ["\"Sub\"", "\"sub\""]),
    ] {
        let text = format!("{head}{}{}", output(one, "B.fs"), output(other, "C.fs"));
        assert!(matches!(refused(&text, &says), Malformed::CaseAlone(..)));
    }
    // What is in the directory is an output, by its own spelling.
    for input in [
        "Gen/B.fs",
        "Gen/a.fs",
        "gen/A.fs",
        "Gen",
        "GEN",
        "Gen/x.json",
    ] {
        let text = format!("{head}{}", output("A.fs", input));
        let says = ["\"A.fs\"".to_owned(), format!("{input:?}")];
        let error = refused(&text, &[&says[0], &says[1]]);
        match error {
            Malformed::NoOutput { .. } => assert!(input.starts_with("Gen/")),
            Malformed::MayBeInside { .. } => assert!(!input.starts_with("Gen/")),
            other => panic!("{other:?}"),
        }
    }
    let text = format!("{head}[[output]]\nfile = \"A.fs\"\ngenerator = \"Gen/g.wasm\"\n");
    assert!(matches!(
        refused(&text, &["Gen/g.wasm"]),
        Malformed::NoOutput { .. }
    ));
    // Each of these is in `src/kit` to macOS, or is not known not to be.
    let kit = "version = 1\ndirectory = \"src/kit\"\n";
    for input in [
        "ſrc/kit/A.fs",
        "src/\u{212a}it/A.fs",
        "SRC/Kit",
        "śrc/kit/A.fs",
        "ß/ﬁt/A.fs",
    ] {
        let text = format!("{kit}{}", output("A.fs", input));
        let error = refused(&text, &["\"A.fs\""]);
        assert!(matches!(error, Malformed::MayBeInside { .. }), "{error:?}");
    }
    for input in [
        "src/kít.fs",
        "src/A.fs",
        "src/kits/A.fs",
        "ßrc",
        "ssrc/kit/A.fs",
        "日本/kit.fs",
        "é/kits",
    ] {
        let text = format!("{kit}{}", output("A.fs", input));
        assert!(Manifest::read(&text).is_ok(), "{input}");
    }
    // A generator is held to the same.
    let text = format!("{head}[[output]]\nfile = \"A.fs\"\ngenerator = \"gen/g.wasm\"\n");
    let error = refused(&text, &["gen/g.wasm"]);
    assert!(matches!(error, Malformed::MayBeInside { .. }), "{error:?}");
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

/// Whether an output, made from `B.fs` in what an input's path calls `other`, is taken to be
/// made from a file on disk, where the manifest's directory is `directory`.
fn is_from_disk(directory: &str, other: &str) -> Result<bool, Malformed> {
    let input = quoted(&format!("{other}/B.fs"));
    let text = format!(
        "version = 1\ndirectory = {}\n\
         [[output]]\nfile = \"A.fs\"\ngenerator = \"g.wasm\"\ninputs.a = {input}\n\
         [[output]]\nfile = \"B.fs\"\ngenerator = \"g.wasm\"\n",
        quoted(directory)
    );
    let manifest = Manifest::read(&text)?;
    let made = manifest
        .outputs()
        .iter()
        .find(|output| output.file.as_str() == "A.fs");
    Ok(matches!(made.unwrap().inputs["a"], Input::Source(_)))
}

/// A path that this system takes into the directory is never one to read from disk: over
/// every hostile name against its twin and the plain name, and every character of the basic
/// plane against each name of ASCII letters that one may be written for.
///
/// The system is asked, so on Linux, where no two of these are one, this says little.
#[test]
fn a_path_into_the_directory_is_never_read_from_disk() {
    let root = tempfile::tempdir().unwrap();
    let is_one = |directory: &str, other: &str| {
        let identity = |name: &str| {
            let metadata = std::fs::metadata(root.path().join(name)).ok()?;
            Some((metadata.dev(), metadata.ino()))
        };
        // One that is too long to make is no other's.
        let _ = std::fs::create_dir_all(root.path().join(directory));
        identity(directory).is_some() && identity(directory) == identity(other)
    };
    let mut aliases = 0;
    let mut check = |directory: &str, other: &str| {
        let is_one = is_one(directory, other);
        let read = is_from_disk(directory, other);
        assert!(!(is_one && read == Ok(true)), "{other:?} is {directory:?}");
        if directory == other {
            assert_eq!(read, Ok(false), "{directory:?}");
        }
        aliases += usize::from(is_one && directory != other);
        match read {
            Ok(true) => "a file on disk",
            Ok(false) => "an output",
            Err(_) => "refused",
        }
    };
    let excluded = [(
        Dimension::NonUtf8,
        "a manifest is text, which has no other bytes",
    )];
    let census = coverage::open(file!(), "manifest_names", &excluded);
    for (stem, ext) in [("Lib", ""), ("assets", ".d")] {
        let plain = format!("{stem}{ext}");
        census.reached(&BTreeSet::new(), check(&plain, &plain));
        for entry in name::alphabet().entries() {
            if !entry.value.varies(stem, ext) {
                continue;
            }
            let name = entry.value.render(stem, ext);
            let twin = entry.value.twin(stem, ext);
            let names = [Some(name), twin].into_iter().flatten();
            let names: Vec<String> = names.filter_map(|n| Some(n.to_str()?.to_owned())).collect();
            for other in &names {
                for directory in names.iter().chain([&plain]) {
                    if OutputPath::directory(directory).is_ok() {
                        let outcome = check(directory, other);
                        census.reached(&BTreeSet::from([entry.dimension]), outcome);
                    }
                }
            }
        }
    }
    let letters = ('a'..='z').map(String::from);
    let several = [
        "ff", "fi", "fl", "ffi", "ffl", "st", "ss", "ij", "dz", "lj", "nj",
    ];
    let names: Vec<String> = letters.chain(several.map(str::to_owned)).collect();
    for name in &names {
        std::fs::create_dir_all(root.path().join(name)).unwrap();
    }
    for c in ('\u{80}'..='\u{ffff}').map(String::from) {
        // Most are the name of nothing here, which takes one look.
        if root.path().join(&c).exists() {
            for name in &names {
                check(name, &c);
            }
        }
    }
    // A volume of macOS may tell a letter from its capital, and then has none of these.
    std::fs::create_dir(root.path().join("probe")).unwrap();
    if cfg!(target_os = "macos") && root.path().join("PROBE").exists() {
        assert!(aliases > 5, "{aliases}");
    }
    census.finish(
        "BORZOI_UPDATE_MANIFESTS=1 cargo test -p borzoi-cst --test all generator::manifest::",
    );
}
