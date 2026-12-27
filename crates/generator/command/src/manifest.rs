//! The manifest: `docs/generator-manifest.md`.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt;

use serde::Deserialize;
use toml::Spanned;
use toml::de::{DeTable, DeValue};

use crate::path::{BadPath, OutputPath, SourcePath};

/// The version of the format that this reads.
const VERSION: i64 = 1;

/// The symbol that F# defines in every file it compiles, so that a manifest does not.
const COMPILED: &str = "COMPILED";

/// What a project generates.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Manifest {
    directory: OutputPath,
    symbols: BTreeMap<String, bool>,
    outputs: Vec<Output>,
}

/// A file that is generated.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Output {
    /// Where it is, in the manifest's directory.
    pub file: OutputPath,
    /// The generator, a WebAssembly module.
    pub generator: SourcePath,
    /// Each file that the generator may ask for, by the name it has for it.
    pub inputs: BTreeMap<String, Input>,
    /// What the generator is told, which is its own to read.
    pub parameters: String,
}

/// A file that a generator may ask for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Input {
    /// One that is not generated.
    Source(SourcePath),
    /// Another output, by where it is in the manifest's directory.
    Output(OutputPath),
}

/// Why text is no manifest.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Malformed {
    /// It is no TOML, or not of the manifest's keys and their types: what is wrong, and
    /// where.
    Toml(String),
    /// The value of this key, or one of an array of them, is no table and has to be.
    NoTable(&'static str),
    /// It is of this version of the format, and not the one that is read here.
    Version(i64),
    /// This key holds this text, which is no path of its kind.
    Path {
        /// The key.
        key: &'static str,
        /// The text.
        text: String,
        /// What is wrong with it.
        why: BadPath,
    },
    /// It gives a value to `COMPILED`, which is defined in every file that is compiled.
    GivesCompiled,
    /// Two outputs are this one.
    Twice(OutputPath),
    /// Outputs are these, or in these directories, which are one path on a system that does
    /// not tell a small letter from a capital.
    CaseAlone(String, String),
    /// The output `file` is made from `path`, or by it, which is in the directory of the
    /// generated files and is no output.
    NoOutput {
        /// The output that is made.
        file: OutputPath,
        /// What it is made from or by.
        path: SourcePath,
    },
    /// The output `file` is made from `path`, or by it, which macOS may take to be in the
    /// directory of the generated files, though it is not written as they are.
    MayBeInside {
        /// The output that is made.
        file: OutputPath,
        /// What it is made from or by.
        path: SourcePath,
    },
    /// Each of these outputs is made from the next, and the last from the first.
    Cycle(Vec<OutputPath>),
}

impl fmt::Display for Malformed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Malformed::Toml(error) => write!(f, "{}", error.trim_end()),
            Malformed::NoTable(key) => write!(f, "`{key}` is no table"),
            Malformed::Version(found) => write!(
                f,
                "it is of version {found}, and this program reads version {VERSION}"
            ),
            Malformed::Path { key, text, why } => {
                write!(
                    f,
                    "`{key}` is {text:?}, which is no path of its kind: {why}"
                )
            }
            Malformed::GivesCompiled => write!(
                f,
                "it gives `{COMPILED}` a value, and F# defines that in every file it compiles"
            ),
            Malformed::Twice(file) => write!(f, "two outputs are {:?}", file.as_str()),
            Malformed::CaseAlone(one, other) => write!(
                f,
                "{one:?} and {other:?} are one path where the case of letters does not count"
            ),
            Malformed::NoOutput { file, path } => write!(
                f,
                "the output {:?} needs {:?}, which is in the directory of the generated files \
                 and is not one of them",
                file.as_str(),
                path.as_str()
            ),
            Malformed::MayBeInside { file, path } => write!(
                f,
                "the output {:?} needs {:?}, which some systems may take to be in the directory \
                 of the generated files; one that is there is written as the directory is",
                file.as_str(),
                path.as_str()
            ),
            Malformed::Cycle(files) => {
                write!(f, "an output is made from itself: ")?;
                for file in files {
                    write!(f, "{:?} from ", file.as_str())?;
                }
                write!(f, "{:?}", files[0].as_str())
            }
        }
    }
}

impl std::error::Error for Malformed {}

/// The key that says how the others are read, and so is read alone.
#[derive(Deserialize)]
struct Versioned {
    version: i64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Written {
    #[serde(rename = "version")]
    _version: i64,
    directory: String,
    #[serde(default)]
    symbols: BTreeMap<String, bool>,
    #[serde(default)]
    output: Vec<WrittenOutput>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WrittenOutput {
    file: String,
    generator: String,
    #[serde(default)]
    inputs: BTreeMap<String, String>,
    #[serde(default)]
    parameters: String,
}

/// `text`, which `key` holds, as the path that `new` makes.
fn path<T>(
    key: &'static str,
    text: String,
    new: impl FnOnce(&str) -> Result<T, BadPath>,
) -> Result<T, Malformed> {
    new(&text).map_err(|why| Malformed::Path { key, text, why })
}

impl Manifest {
    /// The manifest that `text` is.
    ///
    /// # Errors
    ///
    /// If it is none: the first reason met.
    pub fn read(text: &str) -> Result<Manifest, Malformed> {
        let toml = |error: toml::de::Error| Malformed::Toml(error.to_string());
        let Versioned { version } = toml::from_str(text).map_err(toml)?;
        if version != VERSION {
            return Err(Malformed::Version(version));
        }
        tables(text)?;
        let written: Written = toml::from_str(text).map_err(toml)?;
        let directory = path("directory", written.directory, OutputPath::directory)?;
        if written.symbols.contains_key(COMPILED) {
            return Err(Malformed::GivesCompiled);
        }
        let mut outputs = BTreeMap::new();
        for output in written.output {
            let file = path("file", output.file, OutputPath::file)?;
            let generator = path("generator", output.generator, SourcePath::new)?;
            let inputs = output.inputs.into_iter();
            let inputs = inputs
                .map(|(name, input)| Ok((name, path("inputs", input, SourcePath::new)?)))
                .collect::<Result<BTreeMap<_, _>, Malformed>>()?;
            let known = (generator, inputs, output.parameters);
            if outputs.insert(file.clone(), known).is_some() {
                return Err(Malformed::Twice(file));
            }
        }
        differ_by_more_than_case(outputs.keys())?;

        let files: Vec<OutputPath> = outputs.keys().cloned().collect();
        let mut made = BTreeMap::new();
        for (file, (generator, inputs, parameters)) in outputs {
            let no_output = |path: &SourcePath| Malformed::NoOutput {
                file: file.clone(),
                path: path.clone(),
            };
            let unclear = |path: &SourcePath| Malformed::MayBeInside {
                file: file.clone(),
                path: path.clone(),
            };
            match place(&directory, &generator) {
                Place::Outside => {}
                Place::Inside(_) => return Err(no_output(&generator)),
                Place::Unclear => return Err(unclear(&generator)),
            }
            let inputs = inputs.into_iter().map(|(name, input)| {
                let input = match place(&directory, &input) {
                    Place::Outside => Input::Source(input),
                    Place::Inside(text) => {
                        let is_it = |file: &&OutputPath| file.as_str() == text;
                        let output = files.iter().find(is_it);
                        Input::Output(output.ok_or_else(|| no_output(&input))?.clone())
                    }
                    Place::Unclear => return Err(unclear(&input)),
                };
                Ok((name, input))
            });
            let inputs = inputs.collect::<Result<_, _>>()?;
            let output = Output {
                file: file.clone(),
                generator,
                inputs,
                parameters,
            };
            made.insert(file, output);
        }
        Ok(Manifest {
            directory,
            symbols: written.symbols,
            outputs: in_order(made)?,
        })
    }

    /// Where every output is, relative to the manifest. Nothing else is in it.
    pub fn directory(&self) -> &OutputPath {
        &self.directory
    }

    /// Whether each conditional compilation symbol is defined. `COMPILED` is not here.
    pub fn symbols(&self) -> &BTreeMap<String, bool> {
        &self.symbols
    }

    /// What is generated, each after every output that it is made from.
    pub fn outputs(&self) -> &[Output] {
        &self.outputs
    }
}

/// Refuses the manifest `text` if it has something else where a manifest has tables. Serde
/// takes an array for one, by the order of the fields, and a date too.
fn tables(text: &str) -> Result<(), Malformed> {
    let manifest = DeTable::parse(text).map_err(|error| Malformed::Toml(error.to_string()))?;
    let is_table = |table: &DeTable<'_>, key| {
        let value = table.get(key).map(Spanned::get_ref);
        value.is_none_or(|value| matches!(value, DeValue::Table(_)))
    };
    let manifest = manifest.get_ref();
    if !is_table(manifest, "symbols") {
        return Err(Malformed::NoTable("symbols"));
    }
    let Some(DeValue::Array(outputs)) = manifest.get("output").map(Spanned::get_ref) else {
        // It is not there, or is of a kind that Serde refuses.
        return Ok(());
    };
    for output in outputs.iter() {
        let DeValue::Table(output) = output.get_ref() else {
            return Err(Malformed::NoTable("output"));
        };
        if !is_table(output, "inputs") {
            return Err(Malformed::NoTable("inputs"));
        }
    }
    Ok(())
}

/// Where a path that is read is.
#[derive(PartialEq, Eq)]
enum Place<'a> {
    /// Not in the directory of the generated files, by its text.
    Outside,
    /// In it, at this path.
    Inside(&'a str),
    /// In it, or it itself, on a system that takes some letters for others.
    Unclear,
}

fn place<'a>(directory: &OutputPath, path: &'a SourcePath) -> Place<'a> {
    let inside = path.as_str().strip_prefix(directory.as_str());
    if let Some(inside) = inside.and_then(|rest| rest.strip_prefix('/')) {
        return Place::Inside(inside);
    }
    // macOS takes a letter for its capital, and some that are not ASCII for one that is or for
    // two or three (`ß` for `ss`, `ﬃ` for `ffi`), but never an ASCII letter for another. So of
    // a name that is not all ASCII, what is has to be in the other, in order, and each of the
    // rest may stand for any three letters or fewer.
    let may_be = |(part, wanted): (&str, &str)| {
        if part.is_ascii() {
            return part.eq_ignore_ascii_case(wanted);
        }
        let (known, others): (Vec<char>, Vec<char>) = part.chars().partition(char::is_ascii);
        if known.len() + 3 * others.len() < wanted.len() {
            return false;
        }
        let mut wanted = wanted.chars();
        known
            .into_iter()
            .all(|c| wanted.any(|w| w.eq_ignore_ascii_case(&c)))
    };
    let parts: Vec<&str> = path.as_str().split('/').collect();
    let wanted: Vec<&str> = directory.as_str().split('/').collect();
    if parts.len() >= wanted.len() && parts.into_iter().zip(wanted).all(may_be) {
        Place::Unclear
    } else {
        Place::Outside
    }
}

/// Refuses two paths that are one on a system that ignores the case of letters, among the
/// `files`, and the directories that they are in.
fn differ_by_more_than_case<'a>(
    files: impl Iterator<Item = &'a OutputPath>,
) -> Result<(), Malformed> {
    let mut seen: HashMap<String, &str> = HashMap::new();
    for file in files {
        let file = file.as_str();
        let ends = file.match_indices('/').map(|(end, _)| end);
        for end in ends.chain([file.len()]) {
            let path = &file[..end];
            let first = *seen.entry(path.to_ascii_lowercase()).or_insert(path);
            if first != path {
                return Err(Malformed::CaseAlone(first.to_owned(), path.to_owned()));
            }
        }
    }
    Ok(())
}

/// `outputs`, each after every one that it is made from, and otherwise in the order of their
/// paths.
fn in_order(mut outputs: BTreeMap<OutputPath, Output>) -> Result<Vec<Output>, Malformed> {
    let needs = |output: &Output| {
        let needs = output.inputs.values().filter_map(|input| match input {
            Input::Source(_) => None,
            Input::Output(file) => Some(file.clone()),
        });
        needs.collect::<BTreeSet<_>>()
    };
    // How many outputs each still waits for, and what waits for each.
    let mut waits = BTreeMap::new();
    let mut waiting: BTreeMap<OutputPath, Vec<OutputPath>> = BTreeMap::new();
    for (file, output) in &outputs {
        let needs = needs(output);
        waits.insert(file.clone(), needs.len());
        for need in needs {
            waiting.entry(need).or_default().push(file.clone());
        }
    }
    let ready = waits.iter().filter(|(_, count)| **count == 0);
    let mut ready: BTreeSet<OutputPath> = ready.map(|(file, _)| file.clone()).collect();
    let mut ordered = Vec::new();
    while let Some(file) = ready.pop_first() {
        for next in waiting.remove(&file).unwrap_or_default() {
            let count = waits.get_mut(&next).expect("an output");
            *count -= 1;
            if *count == 0 {
                ready.insert(next);
            }
        }
        ordered.push(outputs.remove(&file).expect("made once"));
    }
    // Each that is left needs another that is left, so following them comes round.
    let Some((first, _)) = outputs.first_key_value() else {
        return Ok(ordered);
    };
    let mut chain = vec![first.clone()];
    loop {
        let last = chain.last().expect("one at least");
        let mut needs = needs(&outputs[last]).into_iter();
        let next = needs.find(|need| outputs.contains_key(need));
        let next = next.expect("it waits for one that is left");
        if let Some(start) = chain.iter().position(|file| *file == next) {
            return Err(Malformed::Cycle(chain.split_off(start)));
        }
        chain.push(next);
    }
}
