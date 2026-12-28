//! The manifest: `docs/generator-manifest.md`.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt;

use borzoi_generator::{Table, Value, fits};
use serde::Deserialize;
use serde::de::IgnoredAny;
use toml::Spanned;
use toml::de::{DeTable, DeValue};

use crate::path::{BadPath, OutputName, PackageName, Source, SourcePath};

/// The version of the format that this reads.
const VERSION: i64 = 1;

/// The symbol that F# defines in every file it compiles, so that a manifest does not.
const COMPILED: &str = "COMPILED";

/// What a project generates.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Manifest {
    directory: OutputName,
    symbols: BTreeMap<String, bool>,
    outputs: Vec<Output>,
}

/// A file that is generated.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Output {
    /// What it is called, in the manifest's directory.
    pub file: OutputName,
    /// The generator, a WebAssembly module.
    pub generator: Source,
    /// Each file that the generator may ask for, by the name it has for it.
    pub inputs: BTreeMap<String, Input>,
    /// What the generator is told, which is its own to read.
    pub parameters: Table,
}

/// A file that a generator may ask for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Input {
    /// One that is not written as an output's path is. Whether it leads into the directory of
    /// the outputs is for whoever opens it to see.
    Source(SourcePath),
    /// Another output, by its name.
    Output(OutputName),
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
    /// This parameter, by the keys and places that lead to it, is of a kind that a generator
    /// is not given: this.
    Parameter(String, &'static str),
    /// It gives a value to `COMPILED`, which is defined in every file that is compiled.
    GivesCompiled,
    /// Two outputs are this one.
    Twice(OutputName),
    /// Two outputs are these, which are one file on a system that does not tell a small letter
    /// from a capital.
    CaseAlone(OutputName, OutputName),
    /// The output `file` is made from `path`, which is written as in the directory of the
    /// generated files, and is no output.
    NoOutput {
        /// The output that is made.
        file: OutputName,
        /// What it is made from.
        path: SourcePath,
    },
    /// The generator of the output `file` is `path`, which is written as in the directory of
    /// the generated files. Nothing there is a generator.
    GeneratorInside {
        /// The output that is made.
        file: OutputName,
        /// What makes it.
        path: SourcePath,
    },
    /// Each of these outputs is made from the next, and the last from the first.
    Cycle(Vec<OutputName>),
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
            Malformed::Parameter(at, kind) => {
                write!(
                    f,
                    "the parameter {at} is {kind}, which no generator is given"
                )
            }
            Malformed::GivesCompiled => write!(
                f,
                "it gives `{COMPILED}` a value, and F# defines that in every file it compiles"
            ),
            Malformed::Twice(file) => write!(f, "two outputs are {:?}", file.as_str()),
            Malformed::CaseAlone(one, other) => write!(
                f,
                "{:?} and {:?} are one file where the case of letters does not count",
                one.as_str(),
                other.as_str()
            ),
            Malformed::NoOutput { file, path } => write!(
                f,
                "the output {:?} needs {:?}, which is in the directory of the generated files \
                 and is not one of them",
                file.as_str(),
                path.as_str()
            ),
            Malformed::GeneratorInside { file, path } => write!(
                f,
                "the generator of {:?} is {:?}, which is in the directory of the generated \
                 files; a generator is kept elsewhere",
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
    generator: WrittenGenerator,
    #[serde(default)]
    inputs: BTreeMap<String, String>,
    /// See [`tables`], which reads them.
    #[serde(default, rename = "parameters")]
    _parameters: IgnoredAny,
}

/// A path, or a table that names a package.
#[derive(Deserialize)]
#[serde(untagged, expecting = "a path, or a table with the key `package`")]
enum WrittenGenerator {
    Path(String),
    Package(WrittenPackage),
}

/// It is read as a map, since Serde takes an array for a table of known keys.
#[derive(Deserialize)]
#[serde(try_from = "BTreeMap<String, String>")]
struct WrittenPackage {
    package: String,
}

impl TryFrom<BTreeMap<String, String>> for WrittenPackage {
    type Error = &'static str;

    fn try_from(mut table: BTreeMap<String, String>) -> Result<Self, Self::Error> {
        match (table.remove("package"), table.is_empty()) {
            (Some(package), true) => Ok(WrittenPackage { package }),
            // Whoever reads this says what is taken.
            _ => Err("not a table with the key `package` alone"),
        }
    }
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
        let mut parameters = tables(text)?.into_iter();
        let written: Written = toml::from_str(text).map_err(toml)?;
        let directory = path("directory", written.directory, OutputName::directory)?;
        if written.symbols.contains_key(COMPILED) {
            return Err(Malformed::GivesCompiled);
        }
        let mut outputs = BTreeMap::new();
        for output in written.output {
            let file = path("file", output.file, OutputName::file)?;
            let generator = match output.generator {
                WrittenGenerator::Path(text) => {
                    Source::Path(path("generator", text, SourcePath::new)?)
                }
                WrittenGenerator::Package(WrittenPackage { package }) => {
                    Source::Package(path("package", package, PackageName::new)?)
                }
            };
            let inputs = output.inputs.into_iter();
            let inputs = inputs
                .map(|(name, input)| Ok((name, path("inputs", input, SourcePath::new)?)))
                .collect::<Result<BTreeMap<_, _>, Malformed>>()?;
            let parameters = parameters.next().expect("those of each output");
            let known = (generator, inputs, parameters);
            if outputs.insert(file.clone(), known).is_some() {
                return Err(Malformed::Twice(file));
            }
        }
        differ_by_more_than_case(outputs.keys())?;

        let files: Vec<OutputName> = outputs.keys().cloned().collect();
        let mut made = BTreeMap::new();
        for (file, (generator, inputs, parameters)) in outputs {
            let no_output = |path: &SourcePath| Malformed::NoOutput {
                file: file.clone(),
                path: path.clone(),
            };
            if let Source::Path(path) = &generator
                && inside(&directory, path).is_some()
            {
                let path = path.clone();
                return Err(Malformed::GeneratorInside { file, path });
            }
            let inputs = inputs.into_iter().map(|(name, input)| {
                let input = match inside(&directory, &input) {
                    None => Input::Source(input),
                    Some(text) => {
                        let output = files.iter().find(|file| file.as_str() == text);
                        Input::Output(output.ok_or_else(|| no_output(&input))?.clone())
                    }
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

    /// What the directory of every output is called, beside the manifest. Nothing else is in it.
    pub fn directory(&self) -> &OutputName {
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
///
/// Gives the parameters of each output, in order, which Serde would read as another value if
/// one of their keys is that by which its TOML says a date.
fn tables(text: &str) -> Result<Vec<Table>, Malformed> {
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
        return Ok(Vec::new());
    };
    let mut all = Vec::new();
    for output in outputs.iter() {
        let DeValue::Table(output) = output.get_ref() else {
            return Err(Malformed::NoTable("output"));
        };
        if !is_table(output, "inputs") {
            return Err(Malformed::NoTable("inputs"));
        }
        let parameters = match output.get("parameters").map(Spanned::get_ref) {
            None => Table::new(),
            Some(DeValue::Table(table)) => table_of(table, "")?,
            Some(_) => return Err(Malformed::NoTable("parameters")),
        };
        if !fits(&parameters) {
            let deep = format!("of {}", quoted(output, "file"));
            return Err(Malformed::Parameter(deep, "too many lists and tables deep"));
        }
        all.push(parameters);
    }
    Ok(all)
}

/// The text that `table` has at `key`, to say in an error.
fn quoted(table: &DeTable<'_>, key: &str) -> String {
    let value = table.get(key).map(Spanned::get_ref);
    format!("{:?}", value.and_then(DeValue::as_str).unwrap_or_default())
}

/// The table that `written` is, which is at `at`.
fn table_of(written: &DeTable<'_>, at: &str) -> Result<Table, Malformed> {
    let entries = written.iter().map(|(key, value)| {
        let key = key.get_ref();
        let value = value_of(value.get_ref(), &format!("{at}{key:?}"))?;
        Ok((key.to_string(), value))
    });
    entries.collect()
}

fn value_of(written: &DeValue<'_>, at: &str) -> Result<Value, Malformed> {
    let not_given = |kind| Err(Malformed::Parameter(at.to_owned(), kind));
    Ok(match written {
        DeValue::String(text) => Value::Text(text.to_string()),
        DeValue::Boolean(value) => Value::Boolean(*value),
        DeValue::Integer(number) => match i64::from_str_radix(number.as_str(), number.radix()) {
            Ok(number) => Value::Integer(number),
            Err(_) => return not_given("a number of more than 64 bits"),
        },
        DeValue::Array(items) => {
            let items = items.iter().enumerate();
            let items = items.map(|(i, item)| value_of(item.get_ref(), &format!("{at}[{i}]")));
            Value::List(items.collect::<Result<_, _>>()?)
        }
        DeValue::Table(table) => Value::Table(table_of(table, &format!("{at}."))?),
        DeValue::Float(_) => return not_given("a number with a point, or one that is no number"),
        DeValue::Datetime(_) => return not_given("a date or a time"),
    })
}

/// What is after `directory` in what `path` is written as being in it.
fn inside<'a>(directory: &OutputName, path: &'a SourcePath) -> Option<&'a str> {
    let rest = path.as_str().strip_prefix(directory.as_str())?;
    rest.strip_prefix('/')
}

/// Refuses two of `files` that are one on a system that ignores the case of letters.
fn differ_by_more_than_case<'a>(
    files: impl Iterator<Item = &'a OutputName>,
) -> Result<(), Malformed> {
    let mut seen: HashMap<String, &OutputName> = HashMap::new();
    for file in files {
        if let Some(first) = seen.insert(file.as_str().to_ascii_lowercase(), file) {
            return Err(Malformed::CaseAlone(first.clone(), file.clone()));
        }
    }
    Ok(())
}

/// `outputs`, each after every one that it is made from, and otherwise in the order of their
/// names.
fn in_order(mut outputs: BTreeMap<OutputName, Output>) -> Result<Vec<Output>, Malformed> {
    let needs = |output: &Output| {
        let needs = output.inputs.values().filter_map(|input| match input {
            Input::Source(_) => None,
            Input::Output(file) => Some(file.clone()),
        });
        needs.collect::<BTreeSet<_>>()
    };
    // How many outputs each still waits for, and what waits for each.
    let mut waits = BTreeMap::new();
    let mut waiting: BTreeMap<OutputName, Vec<OutputName>> = BTreeMap::new();
    for (file, output) in &outputs {
        let needs = needs(output);
        waits.insert(file.clone(), needs.len());
        for need in needs {
            waiting.entry(need).or_default().push(file.clone());
        }
    }
    let ready = waits.iter().filter(|(_, count)| **count == 0);
    let mut ready: BTreeSet<OutputName> = ready.map(|(file, _)| file.clone()).collect();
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
