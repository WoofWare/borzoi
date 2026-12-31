//! Doggerel reads the project's list of generated files from a TOML manifest.
//! See `docs/generator-manifest.md` for the file format.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt;

use borzoi_generator::{MAX_VALUE_DEPTH, Table, Value};
use serde::Deserialize;
use serde::de::IgnoredAny;
use toml::Spanned;
use toml::de::{DeTable, DeValue};

use crate::path::{BadPath, OutputDirectory, OutputName, PackageName, Source, SourcePath};

/// The manifest format version that Doggerel supports.
const VERSION: i64 = 1;

/// F# defines this symbol in every file it compiles.
const COMPILED: &str = "COMPILED";

/// A project's generated files and the instructions for generating each one.
///
/// Use [`Manifest::read`] to parse the manifest, then [`Manifest::outputs`] to
/// visit the files in dependency order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Manifest {
    directory: OutputDirectory,
    symbols: BTreeMap<String, bool>,
    outputs: Vec<Output>,
}

/// How to generate one F# file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Output {
    /// The file name within the [output directory](Manifest::directory).
    pub file: OutputName,
    /// Where to find the generator's WebAssembly module.
    pub generator: Source,
    /// Maps each name the generator may request to the corresponding input.
    pub inputs: BTreeMap<String, Input>,
    /// Values to pass unchanged to the generator. Empty by default.
    pub parameters: Table,
}

/// Where Doggerel gets the contents of a file that a generator can request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Input {
    /// Read this path relative to the manifest. The caller must check that
    /// the path doesn't resolve to a file inside the output directory.
    Source(SourcePath),
    /// Use the contents of another output from the same run, even if a
    /// previous version of that file exists on disk.
    Output(OutputName),
}

/// The first error that [`Manifest::read`] found in the manifest.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Malformed {
    /// The TOML parser's description of a syntax error, a missing or unknown
    /// key, or a value of the wrong type.
    Toml(String),
    /// Expected a TOML table for `symbols`, `inputs`, `parameters` or an entry in `output`.
    NoTable(&'static str),
    /// The manifest specifies a format version that Doggerel doesn't support.
    Version(i64),
    /// A path violates the rules for the given key.
    Path {
        /// The manifest key, such as `directory` or `inputs`.
        key: &'static str,
        /// The path from the manifest.
        text: String,
        /// The rule the path violates.
        why: BadPath,
    },
    /// This isn't a valid name for a NuGet package. See [`PackageName::new`].
    PackageName(String),
    /// A generator can't take this parameter.
    Parameter {
        /// The output whose generator would get the parameter.
        file: OutputName,
        /// The path to the parameter, such as `"types"[0]`.
        path: String,
        /// What is wrong with the parameter.
        why: &'static str,
    },
    /// The manifest sets `COMPILED`, which F# always defines.
    GivesCompiled,
    /// Two outputs have the same file name.
    Twice(OutputName),
    /// Two output names differ only in case, so they would refer to the
    /// same file on a case-insensitive filesystem.
    CaseAlone(OutputName, OutputName),
    /// An input names a file in the output directory that the manifest
    /// doesn't declare as an output.
    NoOutput {
        /// The output that needs the input.
        file: OutputName,
        /// The input path that doesn't match any declared output.
        path: SourcePath,
    },
    /// A generator's path places it inside the output directory.
    GeneratorInside {
        /// The output that uses this generator.
        file: OutputName,
        /// The path to the generator.
        path: SourcePath,
    },
    /// A dependency cycle. Each output uses the next as an input, and the
    /// last uses the first. A single entry means the output depends on itself.
    Cycle(Vec<OutputName>),
}

impl fmt::Display for Malformed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Malformed::Toml(error) => write!(f, "{}", error.trim_end()),
            Malformed::NoTable("output") => {
                write!(f, "each entry in `output` must be a TOML table")
            }
            Malformed::NoTable(key) => write!(f, "`{key}` must be a TOML table"),
            Malformed::Version(found) => write!(
                f,
                "the manifest uses version {found}, but Doggerel supports only version {VERSION}"
            ),
            Malformed::Path { key, text, why } => {
                write!(f, "invalid path {text:?} for `{key}` ({why})")
            }
            Malformed::PackageName(name) => write!(
                f,
                "invalid package name {name:?} (use ASCII letters, digits and `_`, with a single \
                 `.` or `-` between words, and at most 100 bytes)"
            ),
            Malformed::Parameter { file, path, why } => {
                write!(f, "the parameter {path} of {:?} {why}", file.as_str())
            }
            Malformed::GivesCompiled => write!(
                f,
                "remove `{COMPILED}` from `symbols` because F# always defines it"
            ),
            Malformed::Twice(file) => write!(f, "duplicate output name {:?}", file.as_str()),
            Malformed::CaseAlone(one, other) => write!(
                f,
                "output names {:?} and {:?} differ only in case",
                one.as_str(),
                other.as_str()
            ),
            Malformed::NoOutput { file, path } => write!(
                f,
                "{:?} uses {:?} as an input. This path is in the output directory, \
                 but the manifest declares no such output",
                file.as_str(),
                path.as_str()
            ),
            Malformed::GeneratorInside { file, path } => write!(
                f,
                "the generator of {:?} is {:?}. Move the generator outside the output directory",
                file.as_str(),
                path.as_str()
            ),
            Malformed::Cycle(files) => {
                write!(f, "circular dependency while generating ")?;
                for file in files {
                    write!(f, "{:?} from ", file.as_str())?;
                }
                write!(f, "{:?}", files[0].as_str())
            }
        }
    }
}

impl std::error::Error for Malformed {}

/// The format version, independent of any other keys in the manifest.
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
    /// [`check_tables`] reads these.
    #[serde(default, rename = "parameters")]
    _parameters: IgnoredAny,
}

/// Either the path to a generator or a table such as `{ package = "Some.Plugin" }`.
#[derive(Deserialize)]
#[serde(
    untagged,
    expecting = "expected a path, or a table that contains only the key `package`"
)]
enum WrittenGenerator {
    Path(String),
    Package(WrittenPackage),
}

// Serde can fill in a struct from an array, so a derived implementation would accept
// `generator = ["Some.Plugin"]`. Reading a map first rules that out.
#[derive(Deserialize)]
#[serde(try_from = "BTreeMap<String, String>")]
struct WrittenPackage(String);

impl TryFrom<BTreeMap<String, String>> for WrittenPackage {
    // `WrittenGenerator` replaces this with its own error message.
    type Error = &'static str;

    fn try_from(mut table: BTreeMap<String, String>) -> Result<Self, Self::Error> {
        match (table.remove("package"), table.is_empty()) {
            (Some(package), true) => Ok(WrittenPackage(package)),
            _ => Err("expected only the key `package`"),
        }
    }
}

/// Parses a path and includes the manifest key and the original text in any error.
fn parse_path<T>(
    key: &'static str,
    text: String,
    new: impl FnOnce(&str) -> Result<T, BadPath>,
) -> Result<T, Malformed> {
    new(&text).map_err(|why| Malformed::Path { key, text, why })
}

impl Manifest {
    /// Parses and validates a TOML manifest without accessing the filesystem.
    ///
    /// An input path that starts with the exact output directory and a
    /// slash must name a declared output. For example, if the directory is
    /// `Gen`, Doggerel treats `Gen/Types.fs` as a dependency on the generated
    /// file `Types.fs`. It treats `gen/Types.fs` as a source path.
    ///
    /// When opening a source file or generator, check that its path doesn't
    /// resolve inside the output directory. A symlink or a case-insensitive
    /// filesystem can make two different paths refer to the same file.
    ///
    /// # Errors
    ///
    /// Returns the first [`Malformed`] error, including errors in the TOML,
    /// invalid paths and cycles between outputs.
    pub fn read(text: &str) -> Result<Manifest, Malformed> {
        let toml = |error: toml::de::Error| Malformed::Toml(error.to_string());
        // Check the version before reporting unknown keys. A later version
        // of the format may allow keys we don't recognise.
        let Versioned { version } = toml::from_str(text).map_err(toml)?;
        if version != VERSION {
            return Err(Malformed::Version(version));
        }
        let mut parameters = check_tables(text)?.into_iter();
        let written: Written = toml::from_str(text).map_err(toml)?;
        let directory = parse_path("directory", written.directory, OutputDirectory::new)?;
        if written.symbols.contains_key(COMPILED) {
            return Err(Malformed::GivesCompiled);
        }
        // Collect all the output names before matching inputs against them.
        // An input can refer to an output declared later in the manifest.
        let mut outputs = BTreeMap::new();
        for output in written.output {
            let file = parse_path("file", output.file, OutputName::file)?;
            let generator = match output.generator {
                WrittenGenerator::Path(path) => {
                    Source::Path(parse_path("generator", path, SourcePath::new)?)
                }
                WrittenGenerator::Package(WrittenPackage(name)) => {
                    let package = PackageName::new(&name);
                    Source::Package(package.ok_or(Malformed::PackageName(name))?)
                }
            };
            let inputs = output.inputs.into_iter();
            let inputs = inputs
                .map(|(name, input)| Ok((name, parse_path("inputs", input, SourcePath::new)?)))
                .collect::<Result<BTreeMap<_, _>, Malformed>>()?;
            let parameters = parameters.next().expect("each output has parameters");
            let parameters = parameters.map_err(|error| Malformed::Parameter {
                file: file.clone(),
                path: error.path(),
                why: error.why,
            })?;
            let definition = (generator, inputs, parameters);
            if outputs.insert(file.clone(), definition).is_some() {
                return Err(Malformed::Twice(file));
            }
        }
        check_case_collisions(outputs.keys())?;

        let files: Vec<OutputName> = outputs.keys().cloned().collect();
        let mut resolved = BTreeMap::new();
        for (file, (generator, inputs, parameters)) in outputs {
            let no_output = |path: &SourcePath| Malformed::NoOutput {
                file: file.clone(),
                path: path.clone(),
            };
            if let Source::Path(path) = &generator
                && strip_output_directory(&directory, path).is_some()
            {
                let path = path.clone();
                return Err(Malformed::GeneratorInside { file, path });
            }
            let inputs = inputs.into_iter().map(|(name, input)| {
                let input = match strip_output_directory(&directory, &input) {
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
            resolved.insert(file, output);
        }
        Ok(Manifest {
            directory,
            symbols: written.symbols,
            outputs: order_by_dependency(resolved)?,
        })
    }

    /// The directory reserved for generated files, relative to the directory
    /// containing the manifest.
    pub fn directory(&self) -> &OutputDirectory {
        &self.directory
    }

    /// Maps each conditional compilation symbol in the manifest to `true` if
    /// defined or `false` if undefined. F# always defines `COMPILED`, so the
    /// map omits it. If a conditional directive tests any other missing
    /// symbol, Doggerel reports an error when it parses that input.
    pub fn symbols(&self) -> &BTreeMap<String, bool> {
        &self.symbols
    }

    /// Returns the outputs in dependency order. For example, if `Client.fs`
    /// uses `Types.fs` as an input and both are generated, `Types.fs` comes
    /// first regardless of where it appears in the manifest.
    pub fn outputs(&self) -> &[Output] {
        &self.outputs
    }
}

/// Checks that `symbols`, `inputs`, `parameters` and each `output` entry are TOML tables when
/// present. Returns the parameters of each output, in the order of the manifest.
fn check_tables(text: &str) -> Result<Vec<Result<Table, Unsupported>>, Malformed> {
    // Serde can fill in struct fields from an array in declaration order.
    // It can also treat a date as a table. Check the TOML types directly.
    // Read the parameters here too: Serde would see a date as a table with a special key, and
    // a project could use the same key.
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
        // The output list is optional. Serde rejects non-array values.
        return Ok(Vec::new());
    };
    let mut all_parameters = Vec::new();
    for output in outputs.iter() {
        let DeValue::Table(output) = output.get_ref() else {
            return Err(Malformed::NoTable("output"));
        };
        if !is_table(output, "inputs") {
            return Err(Malformed::NoTable("inputs"));
        }
        all_parameters.push(match output.get("parameters").map(Spanned::get_ref) {
            None => Ok(Table::new()),
            Some(DeValue::Table(table)) => parameter_table(table, 0),
            Some(_) => return Err(Malformed::NoTable("parameters")),
        });
    }
    Ok(all_parameters)
}

/// A parameter that a generator can't take.
struct Unsupported {
    /// The keys and indices that lead to the parameter, starting with the innermost one. Each caller
    /// adds its own as the error propagates, so that a valid parameter costs nothing.
    steps: Vec<Step>,
    why: &'static str,
}

enum Step {
    Key(String),
    Index(usize),
}

impl Unsupported {
    fn path(&self) -> String {
        let mut path = String::new();
        for step in self.steps.iter().rev() {
            match step {
                Step::Key(key) if path.is_empty() => path += &format!("{key:?}"),
                Step::Key(key) => path += &format!(".{key:?}"),
                Step::Index(i) => path += &format!("[{i}]"),
            }
        }
        path
    }

    fn inside(mut self, step: Step) -> Unsupported {
        self.steps.push(step);
        self
    }
}

/// Converts a TOML table that is part of a generator's parameters. Its values are inside `depth`
/// lists and tables, not counting `parameters` itself.
fn parameter_table(table: &DeTable<'_>, depth: usize) -> Result<Table, Unsupported> {
    let entries = table.iter().map(|(key, value)| {
        let key = key.get_ref().to_string();
        match parameter(value.get_ref(), depth) {
            Ok(value) => Ok((key, value)),
            Err(error) => Err(error.inside(Step::Key(key))),
        }
    });
    entries.collect()
}

fn parameter(value: &DeValue<'_>, depth: usize) -> Result<Value, Unsupported> {
    let steps = Vec::new();
    let refuse = |why| Err(Unsupported { steps, why });
    if depth > MAX_VALUE_DEPTH {
        return refuse("is inside too many lists and tables (the maximum is 64)");
    }
    Ok(match value {
        DeValue::String(text) => Value::Text(text.to_string()),
        DeValue::Boolean(value) => Value::Boolean(*value),
        DeValue::Integer(number) => match i64::from_str_radix(number.as_str(), number.radix()) {
            Ok(number) => Value::Integer(number),
            Err(_) => return refuse("doesn't fit in a signed 64-bit integer"),
        },
        DeValue::Array(items) => {
            let items = items.iter().enumerate().map(|(i, item)| {
                let item = parameter(item.get_ref(), depth + 1);
                item.map_err(|error| error.inside(Step::Index(i)))
            });
            Value::List(items.collect::<Result<_, _>>()?)
        }
        DeValue::Table(table) => Value::Table(parameter_table(table, depth + 1)?),
        DeValue::Float(_) => return refuse("is a floating-point number. Use a string instead"),
        DeValue::Datetime(_) => return refuse("is a date or time. Use a string instead"),
    })
}

/// Returns the part of `path` after the directory and a slash, or `None`
/// if the prefix doesn't match exactly.
fn strip_output_directory<'a>(
    directory: &OutputDirectory,
    path: &'a SourcePath,
) -> Option<&'a str> {
    let rest = path.as_str().strip_prefix(directory.as_str())?;
    rest.strip_prefix('/')
}

/// Rejects output names that would collide on a case-insensitive filesystem.
fn check_case_collisions<'a>(files: impl Iterator<Item = &'a OutputName>) -> Result<(), Malformed> {
    let mut seen: HashMap<String, &OutputName> = HashMap::new();
    for file in files {
        if let Some(first) = seen.insert(file.as_str().to_ascii_lowercase(), file) {
            return Err(Malformed::CaseAlone(first.clone(), file.clone()));
        }
    }
    Ok(())
}

/// Orders outputs by dependency, breaking ties by file name. Returns a cycle
/// if no such order exists.
fn order_by_dependency(
    mut outputs: BTreeMap<OutputName, Output>,
) -> Result<Vec<Output>, Malformed> {
    let dependencies = |output: &Output| {
        let files = output.inputs.values().filter_map(|input| match input {
            Input::Source(_) => None,
            Input::Output(file) => Some(file.clone()),
        });
        // Two input names can refer to the same output. Count it only once.
        files.collect::<BTreeSet<_>>()
    };
    // When we add a file to the order, each file that depends on it has
    // one fewer dependency left. A count of zero means it's ready to add.
    let mut remaining = BTreeMap::new();
    let mut dependents: BTreeMap<OutputName, Vec<OutputName>> = BTreeMap::new();
    for (file, output) in &outputs {
        let inputs = dependencies(output);
        remaining.insert(file.clone(), inputs.len());
        for input in inputs {
            dependents.entry(input).or_default().push(file.clone());
        }
    }
    let ready = remaining.iter().filter(|(_, count)| **count == 0);
    let mut ready: BTreeSet<OutputName> = ready.map(|(file, _)| file.clone()).collect();
    let mut ordered = Vec::new();
    while let Some(file) = ready.pop_first() {
        for next in dependents.remove(&file).unwrap_or_default() {
            let count = remaining.get_mut(&next).expect("every output has a count");
            *count -= 1;
            if *count == 0 {
                ready.insert(next);
            }
        }
        ordered.push(outputs.remove(&file).expect("each output is added once"));
    }
    // Each remaining output depends on at least one other remaining output
    // or on itself. Follow those dependencies until a file appears twice.
    // Only the part of the chain from its first occurrence forms a cycle.
    let Some((first, _)) = outputs.first_key_value() else {
        return Ok(ordered);
    };
    let mut chain = vec![first.clone()];
    loop {
        let last = chain.last().expect("the chain starts with an output");
        let mut inputs = dependencies(&outputs[last]).into_iter();
        let next = inputs.find(|input| outputs.contains_key(input));
        let next = next.expect("each remaining output has an unresolved dependency");
        if let Some(start) = chain.iter().position(|file| *file == next) {
            return Err(Malformed::Cycle(chain.split_off(start)));
        }
        chain.push(next);
    }
}
