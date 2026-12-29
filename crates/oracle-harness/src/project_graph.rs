//! Compare how the F# Compiler Service (FCS) checks a project with source
//! references and with compiled assemblies.
//!
//! Suppose `App` references `Lib`. An IDE can check `App` before anyone
//! builds `Lib.dll`. FCS checks the sources of `Lib` and reads its signature
//! from memory. Borzoi uses this behaviour as the reference for resolving
//! `<ProjectReference>` items.
//!
//! Use [`ProjectGraphFixture::materialise`] to write the sources to a temporary
//! directory, then build three requests.
//!
//! 1. Call [`ProjectGraphFixture::request`] for `App` with an empty DLL map
//!    to check both projects from source.
//! 2. Call [`ProjectGraphFixture::compile_request`] for `Lib` to build its DLL.
//! 3. Check `App` again, this time mapping `Lib` to the DLL in
//!    [`CompileResponse::output`].
//!
//! Start `fcs-dump uses-project-graph-batch` yourself. Send one JSON line
//! per request and read each reply with [`parse_response`]. Use the same
//! [`framework_references`] for all three requests. To inspect the signature
//! that `App` sees from the source reference, use [`GraphRequest::referenced_line`].
//!
//! # What the comparison establishes
//!
//! Do source references and DLL references give the same results?
//! The `source_references` tests in `borzoi-corpus-diff` check this property
//! for generated libraries, intermediate projects and consumers (D1(G, C)).
//! They compare the consumer's [file records](GraphResponse::files) and
//! [diagnostics](GraphResponse::diagnostics) from each whole-project check.
//!
//! The comparison assumes FCS checks and compiles consistently given the
//! same arguments. The tool constructs those arguments from the request.
//! A real MSBuild project might supply different arguments, and the test
//! only compares the results listed above.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;

use borzoi_spawn::BoundedCommand;
use serde_json::Value;

/// A project ID or assembly name that can also serve as a directory name.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct PlainName(String);

impl PlainName {
    /// Accept ASCII letters, digits, dots, underscores and hyphens.
    /// Reject an empty name, `.` and `..`.
    pub fn new(name: &str) -> Result<Self, String> {
        let plain = !name.is_empty()
            && name != "."
            && name != ".."
            && name
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'));
        if plain {
            Ok(PlainName(name.to_owned()))
        } else {
            Err(format!("{name:?} is not a plain name"))
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for PlainName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// The kind of output the project builds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    Library,
    Exe,
}

impl Target {
    fn as_str(self) -> &'static str {
        match self {
            Target::Library => "library",
            Target::Exe => "exe",
        }
    }
}

/// Numeric F# language version for both checking and compiling, such as
/// `10.0`. Aliases like `latest` could have different meanings in different
/// compilers.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct LangVersion {
    major: u8,
    minor: u8,
}

impl LangVersion {
    /// F# 10.0, the default for graph fixtures.
    pub const F10: LangVersion = LangVersion {
        major: 10,
        minor: 0,
    };

    pub fn new(major: u8, minor: u8) -> Self {
        LangVersion { major, minor }
    }
}

impl fmt::Display for LangVersion {
    /// `<major>.<minor>`, the spelling `fcs-dump` accepts and passes to
    /// `--langversion`.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}", self.major, self.minor)
    }
}

/// One dependency of a project. Order matters. If two assemblies declare
/// the same name, FCS prefers the later reference.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Reference {
    /// A compiled assembly, by absolute path.
    Dll(PathBuf),
    /// Another project in this request. FCS checks it from source.
    Project(PlainName),
}

/// One project to check or compile. Specify inputs as values and let
/// `fcs-dump` construct the compiler switches.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GraphProject {
    /// Other projects in this request refer to this project by ID.
    pub id: PlainName,
    /// The assembly name, which `fcs-dump` passes as `-o:<dir>/<name>.dll`.
    pub assembly_name: PlainName,
    pub target: Target,
    pub lang_version: LangVersion,
    /// One or more distinct absolute paths to `.fs` or `.fsi` files in
    /// compilation order. Use UTF-8 paths without `.` or `..` components,
    /// repeated separators or a trailing separator.
    pub sources: Vec<PathBuf>,
    /// Conditional compilation symbols. Use ASCII letters, digits and
    /// underscores, starting with a letter or underscore.
    pub defines: Vec<String>,
    /// References in resolution order. Include exactly one DLL named
    /// `FSharp.Core.dll`. See [`framework_references`].
    pub references: Vec<Reference>,
}

impl GraphProject {
    /// Check the project's inputs before resolving references to other projects.
    fn validate(&self) -> Result<(), String> {
        let id = &self.id;
        if self
            .assembly_name
            .as_str()
            .eq_ignore_ascii_case("FSharp.Core")
        {
            return Err(format!("{id}: a project may not be named FSharp.Core"));
        }
        let path_ok = |p: &Path| is_normal_absolute(p);
        if self.sources.is_empty() {
            return Err(format!("{id} has no sources"));
        }
        for s in &self.sources {
            let fs = s.extension().is_some_and(|e| e == "fs" || e == "fsi");
            if !path_ok(s) || !fs {
                return Err(format!(
                    "{id}: source {} is not an absolute .fs/.fsi",
                    s.display()
                ));
            }
            // fsc reads an argument that starts `/` with no other `/` as a
            // switch, so a source at the root has no spelling it reads.
            // Nor one whose third character is `:`, which fsc reads as a
            // short option (`/r:…`).
            if s.parent() == Some(Path::new("/"))
                || s.to_str().is_some_and(|t| t.chars().nth(2) == Some(':'))
            {
                return Err(format!(
                    "{id}: source {} has the shape of a switch",
                    s.display()
                ));
            }
        }
        if self.sources.iter().collect::<BTreeSet<_>>().len() != self.sources.len() {
            return Err(format!("{id}: a source is given twice"));
        }
        for d in &self.defines {
            let mut chars = d.chars();
            let symbol = chars
                .next()
                .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
                && chars.all(|c| c.is_ascii_alphanumeric() || c == '_');
            if !symbol {
                return Err(format!("{id}: define {d:?} is not a symbol"));
            }
        }
        let mut cores = 0;
        for (i, r) in self.references.iter().enumerate() {
            if self.references[..i].contains(r) {
                return Err(format!("{id}: reference {r:?} is given twice"));
            }
            if let Reference::Dll(p) = r {
                if !path_ok(p) {
                    return Err(format!(
                        "{id}: reference {} is not absolute UTF-8",
                        p.display()
                    ));
                }
                cores += usize::from(p.file_name().is_some_and(|n| n == "FSharp.Core.dll"));
            }
        }
        if cores != 1 {
            return Err(format!(
                "{id}: expected exactly one reference to FSharp.Core.dll"
            ));
        }
        self.check_assembly_names(|_| None)
    }

    /// Reject assembly names that collide with this project or with another
    /// reference, ignoring ASCII case. Use the file stem for a DLL and
    /// `assembly_of` for a project whose assembly name is known.
    fn check_assembly_names(
        &self,
        assembly_of: impl Fn(&PlainName) -> Option<String>,
    ) -> Result<(), String> {
        let mut seen = BTreeSet::from([self.assembly_name.as_str().to_ascii_lowercase()]);
        for r in &self.references {
            let name = match r {
                Reference::Dll(p) => p.file_stem().and_then(|s| s.to_str()).map(str::to_owned),
                Reference::Project(q) => assembly_of(q),
            };
            if let Some(name) = name
                && !seen.insert(name.to_ascii_lowercase())
            {
                return Err(format!(
                    "{}: two references, or a reference and the project, are assembly {name}",
                    self.id
                ));
            }
        }
        Ok(())
    }

    fn to_json(&self) -> Value {
        let path = |p: &Path| p.to_str().expect("validated UTF-8").to_owned();
        serde_json::json!({
            "id": self.id.as_str(),
            "assemblyName": self.assembly_name.as_str(),
            "target": self.target.as_str(),
            "langVersion": self.lang_version.to_string(),
            "sources": self.sources.iter().map(|s| path(s)).collect::<Vec<_>>(),
            "defines": self.defines,
            "references": self.references.iter().map(|r| match r {
                Reference::Dll(p) => serde_json::json!({ "dll": path(p) }),
                Reference::Project(q) => serde_json::json!({ "project": q.as_str() }),
            }).collect::<Vec<_>>(),
        })
    }

    fn referenced_project_ids(&self) -> impl Iterator<Item = &PlainName> {
        self.references.iter().filter_map(|r| match r {
            Reference::Project(q) => Some(q),
            Reference::Dll(_) => None,
        })
    }
}

/// A validated set of projects and the ID of the project to check.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GraphRequest {
    projects: Vec<GraphProject>,
    check: PlainName,
}

impl GraphRequest {
    /// Check each project's inputs and the links between projects.
    ///
    /// # Errors
    ///
    /// Returns an error for invalid inputs, duplicate IDs or assembly
    /// names, missing projects and reference cycles. The project named
    /// by `check` must be present. Assembly names must also be distinct
    /// from the names of referenced DLLs within each project.
    pub fn new(projects: Vec<GraphProject>, check: PlainName) -> Result<Self, String> {
        let mut ids = BTreeSet::new();
        let mut names = BTreeSet::new();
        for p in &projects {
            p.validate()?;
            if !ids.insert(&p.id) {
                return Err(format!("two projects have the id {}", p.id));
            }
            if !names.insert(p.assembly_name.as_str().to_ascii_lowercase()) {
                return Err(format!(
                    "two projects have the assembly name {}",
                    p.assembly_name
                ));
            }
        }
        for p in &projects {
            if let Some(q) = p.referenced_project_ids().find(|q| !ids.contains(q)) {
                return Err(format!("{} references unknown project {q}", p.id));
            }
            p.check_assembly_names(|q| {
                projects
                    .iter()
                    .find(|o| &o.id == q)
                    .map(|o| o.assembly_name.as_str().to_owned())
            })?;
        }
        if !ids.contains(&check) {
            return Err(format!("check names no project of the request: {check}"));
        }
        let edges: BTreeMap<&PlainName, Vec<&PlainName>> = projects
            .iter()
            .map(|p| (&p.id, p.referenced_project_ids().collect()))
            .collect();
        if let Some(id) = first_cycle(&edges) {
            return Err(format!("project reference cycle through {id}"));
        }
        Ok(GraphRequest { projects, check })
    }

    /// All projects in the order supplied to [`Self::new`].
    pub fn projects(&self) -> &[GraphProject] {
        &self.projects
    }

    /// ID of the project whose results FCS should report.
    pub fn check(&self) -> &PlainName {
        &self.check
    }

    /// Encode the `check` request as one JSON line. Expect a [`GraphResponse`].
    pub fn to_json_line(&self) -> String {
        let projects: Vec<Value> = self.projects.iter().map(GraphProject::to_json).collect();
        serde_json::json!({ "op": "check", "projects": projects, "check": self.check.as_str() })
            .to_string()
    }

    /// Ask what the checked project can see in `target` when FCS reads
    /// `target` from source. Returns one JSON line for the `referenced`
    /// operation. Expect a [`ReferencedResponse`].
    ///
    /// Returns an error unless the checked project lists `target` as a
    /// [`Reference::Project`].
    pub fn referenced_line(&self, target: &PlainName) -> Result<String, String> {
        let checked = self
            .projects
            .iter()
            .find(|p| p.id == self.check)
            .expect("`new` checked that the checked project is one of the request");
        if !checked.referenced_project_ids().any(|q| q == target) {
            return Err(format!(
                "{target} is no project reference of {}",
                self.check
            ));
        }
        let projects: Vec<Value> = self.projects.iter().map(GraphProject::to_json).collect();
        Ok(serde_json::json!({
            "op": "referenced",
            "projects": projects,
            "check": self.check.as_str(),
            "target": target.as_str(),
        })
        .to_string())
    }
}

/// Find a project that belongs to a reference cycle, if any.
fn first_cycle<'a>(edges: &BTreeMap<&'a PlainName, Vec<&'a PlainName>>) -> Option<&'a PlainName> {
    fn visit<'a>(
        id: &'a PlainName,
        edges: &BTreeMap<&'a PlainName, Vec<&'a PlainName>>,
        open: &mut BTreeSet<&'a PlainName>,
        done: &mut BTreeSet<&'a PlainName>,
    ) -> Option<&'a PlainName> {
        if done.contains(id) {
            return None;
        }
        if !open.insert(id) {
            return Some(id);
        }
        for q in edges.get(id).into_iter().flatten() {
            if let Some(c) = visit(q, edges, open, done) {
                return Some(c);
            }
        }
        open.remove(id);
        done.insert(id);
        None
    }
    let (mut open, mut done) = (BTreeSet::new(), BTreeSet::new());
    edges
        .keys()
        .find_map(|id| visit(id, edges, &mut open, &mut done))
}

/// Does this absolute UTF-8 path already have the form that `fcs-dump`
/// requires? Paths with `.`, `..`, repeated or trailing separators fail.
fn is_normal_absolute(p: &Path) -> bool {
    let Some(text) = p.to_str() else {
        return false;
    };
    let normal: PathBuf = p.components().collect();
    p.is_absolute()
        && p.components().all(|c| {
            !matches!(
                c,
                std::path::Component::CurDir | std::path::Component::ParentDir
            )
        })
        && normal.to_str() == Some(text)
}

/// A validated `compile` request. Send [`Self::as_line`] to `fcs-dump`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CompileRequest(String);

impl CompileRequest {
    pub fn as_line(&self) -> &str {
        &self.0
    }
}

/// Prepare a request to write `<out_dir>/<assembly>.dll`. All references
/// must be DLLs. Returns an error if the project is invalid or `out_dir`
/// isn't a normalised absolute UTF-8 path.
pub fn compile_request_line(
    project: &GraphProject,
    out_dir: &Path,
) -> Result<CompileRequest, String> {
    project.validate()?;
    if project.referenced_project_ids().next().is_some() {
        return Err(format!(
            "{}: a compiled project references DLLs only",
            project.id
        ));
    }
    let out = out_dir
        .to_str()
        .filter(|_| is_normal_absolute(out_dir))
        .ok_or_else(|| format!("{} is not a normal absolute UTF-8 path", out_dir.display()))?;
    Ok(CompileRequest(
        serde_json::json!({ "op": "compile", "project": project.to_json(), "outDir": out })
            .to_string(),
    ))
}

/// A referenced project's entry in a [`GraphResponse`].
#[derive(Clone, Debug, PartialEq, serde::Deserialize)]
pub struct ReferencedProject {
    #[serde(rename = "Id")]
    pub id: String,
    #[serde(rename = "AssemblyName")]
    pub assembly_name: String,
    /// Whole-project diagnostics from checking this dependency from source.
    #[serde(rename = "Diagnostics")]
    pub diagnostics: Vec<Value>,
}

impl ReferencedProject {
    /// Iterate over diagnostics with severity `Error`.
    pub fn errors(&self) -> impl Iterator<Item = &Value> {
        errors_of(&self.diagnostics)
    }
}

/// Result of checking a project and its source references.
#[derive(Clone, Debug, PartialEq, serde::Deserialize)]
pub struct GraphResponse {
    /// Each file's `Path`, `Diagnostics` and `Uses` from the whole-project check.
    #[serde(rename = "Files")]
    pub files: Vec<Value>,
    /// Diagnostics for the requested project as a whole.
    #[serde(rename = "Diagnostics")]
    pub diagnostics: Vec<Value>,
    /// All dependencies FCS checked from source, including indirect ones.
    #[serde(rename = "Referenced")]
    pub referenced: Vec<ReferencedProject>,
}

impl GraphResponse {
    /// Iterate over diagnostics with severity `Error`.
    pub fn errors(&self) -> impl Iterator<Item = &Value> {
        errors_of(&self.diagnostics)
    }
}

/// Result of asking FCS to build a DLL.
#[derive(Clone, Debug, PartialEq, serde::Deserialize)]
pub struct CompileResponse {
    #[serde(rename = "Diagnostics")]
    pub diagnostics: Vec<Value>,
    /// The DLL written by this request, or `None` if compilation failed.
    /// An earlier build's DLL may still exist on disk after a failure.
    #[serde(rename = "Output")]
    pub output: Option<PathBuf>,
}

impl CompileResponse {
    /// Iterate over diagnostics with severity `Error`.
    pub fn errors(&self) -> impl Iterator<Item = &Value> {
        errors_of(&self.diagnostics)
    }
}

/// The result of asking FCS what a project sees in a source reference.
/// See [`GraphRequest::referenced_line`].
#[derive(Clone, Debug, PartialEq, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub enum ReferencedResponse {
    Found(ReferencedFound),
    Refused(ReferencedRefusal),
}

/// The target project's assembly as seen by the project that references
/// it through its source files.
#[derive(Clone, Debug, PartialEq, serde::Deserialize)]
#[serde(rename_all = "PascalCase", deny_unknown_fields)]
pub struct ReferencedFound {
    /// Entities in the imported assembly, as reported by `assembly-entities`.
    pub entities: Vec<crate::assembly_entities::FcsEntity>,
    /// Members that FCS or the assembly metadata identifies as possible
    /// extensions.
    pub extension_members: Vec<crate::assembly_entities::FcsExtensionMember>,
    /// Errors raised while reading properties from FCS.
    pub read_errors: Vec<String>,
    /// The raw signature FCS made available to the referencing project.
    pub signature: RawSignature,
    /// Whole-project diagnostics for the target project.
    pub diagnostics: Vec<Value>,
}

impl ReferencedFound {
    /// Iterate over diagnostics with severity `Error`.
    pub fn errors(&self) -> impl Iterator<Item = &Value> {
        errors_of(&self.diagnostics)
    }
}

/// Why FCS couldn't give a reliable view of the source reference.
#[derive(Clone, Debug, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "PascalCase", deny_unknown_fields)]
pub struct ReferencedRefusal {
    pub cause: RefusalCause,
    /// Explanation from the oracle, including the project name when available.
    pub detail: String,
}

/// Why the oracle declined a `referenced` request. Each reason describes
/// how FCS handled the input. It says nothing about Borzoi's result.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Deserialize)]
pub enum RefusalCause {
    /// FCS reads the target or one of its dependencies from a DLL.
    /// Its source check passed but the assembly data is unavailable,
    /// as happens with a type provider.
    ReadsDll,
    /// The target or one of its dependencies failed its source check.
    /// With no assembly data, FCS may have fallen back to a DLL.
    MayReadDll,
    /// A source file may contain a line directive that changes the
    /// positions FCS reports. The compiler comparison also excludes it.
    LineDirective,
    /// FCS resolved an assembly missing from the request, so the
    /// signature may depend on inputs the test didn't supply.
    UnnamedReference,
}

impl RefusalCause {
    /// Every cause, in declaration order.
    pub const ALL: [RefusalCause; 4] = [
        RefusalCause::ReadsDll,
        RefusalCause::MayReadDll,
        RefusalCause::LineDirective,
        RefusalCause::UnnamedReference,
    ];
}

/// Uncompressed signature data and assembly attributes reported by
/// FCS through `IRawFSharpAssemblyData`.
#[derive(Clone, Debug, PartialEq, serde::Deserialize)]
#[serde(rename_all = "PascalCase", deny_unknown_fields)]
pub struct RawSignature {
    pub streams: Vec<SignatureStreams>,
    /// Assembly-level `InternalsVisibleTo` values.
    pub internals_visible_to: Vec<String>,
    /// Assembly-level `AutoOpen` paths.
    pub auto_opens: Vec<String>,
}

/// Hexadecimal signature streams for one F# compilation unit (CCU).
#[derive(Clone, Debug, PartialEq, serde::Deserialize)]
#[serde(rename_all = "PascalCase", deny_unknown_fields)]
pub struct SignatureStreams {
    pub ccu: String,
    pub primary: String,
    pub b: Option<String>,
}

impl SignatureStreams {
    /// Decode the primary stream. Returns an error for invalid hex.
    pub fn primary_bytes(&self) -> Result<Vec<u8>, String> {
        from_hex(&self.primary)
    }

    /// Decode the B stream if present. Returns an error for invalid hex.
    pub fn b_bytes(&self) -> Result<Option<Vec<u8>>, String> {
        self.b.as_deref().map(from_hex).transpose()
    }
}

fn from_hex(text: &str) -> Result<Vec<u8>, String> {
    if !text.len().is_multiple_of(2) {
        return Err("a hex stream of odd length".to_owned());
    }
    (0..text.len())
        .step_by(2)
        .map(|i| {
            text.get(i..i + 2)
                .and_then(|pair| u8::from_str_radix(pair, 16).ok())
                .ok_or_else(|| format!("not hex at {i}"))
        })
        .collect()
}

fn errors_of(diagnostics: &[Value]) -> impl Iterator<Item = &Value> {
    diagnostics.iter().filter(|d| d["Severity"] == "Error")
}

/// Why [`parse_response`] couldn't decode a reply as the requested type.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ResponseError {
    /// The oracle rejected the request and returned a `BatchError` message.
    Refused(String),
    /// The reply isn't valid JSON or doesn't match the expected format.
    Malformed(String),
}

/// Decode a single JSON reply as [`GraphResponse`], [`CompileResponse`]
/// or [`ReferencedResponse`], according to the operation you sent.
///
/// A [`ReferencedResponse::Refused`] is a valid result of checking a
/// source reference. [`ResponseError::Refused`] means the oracle rejected
/// the request itself.
pub fn parse_response<T: serde::de::DeserializeOwned>(line: &str) -> Result<T, ResponseError> {
    let value: Value = serde_json::from_str(line)
        .map_err(|e| ResponseError::Malformed(format!("unreadable response ({e}): {line}")))?;
    if let Some(message) = value.get("BatchError") {
        return match message.as_str() {
            Some(m) => Err(ResponseError::Refused(m.to_owned())),
            None => Err(ResponseError::Malformed(format!(
                "a non-string BatchError: {line}"
            ))),
        };
    }
    serde_json::from_value(value)
        .map_err(|e| ResponseError::Malformed(format!("unexpected response shape ({e}): {line}")))
}

/// Return `FSharp.Core.dll` from the newest installed .NET SDK followed
/// by the assemblies in the newest `Microsoft.NETCore.App.Ref` pack.
/// Use the same list when checking and compiling each fixture project.
///
/// # Panics
///
/// Panics if the harness can't find the SDK, `FSharp.Core.dll` or the
/// reference pack.
pub fn framework_references() -> &'static [PathBuf] {
    static REFS: OnceLock<Vec<PathBuf>> = OnceLock::new();
    REFS.get_or_init(|| {
        let mut cmd = Command::new("dotnet");
        cmd.arg("--list-sdks");
        let out = BoundedCommand::new(cmd)
            .run()
            .expect("run `dotnet --list-sdks`");
        let listing = String::from_utf8_lossy(&out.stdout).into_owned();
        // `<version> [<sdk dir>]`, newest last.
        let (version, sdk_dir) = listing
            .lines()
            .filter_map(|l| {
                let (v, rest) = l.split_once(' ')?;
                Some((
                    v.trim().to_owned(),
                    PathBuf::from(rest.trim().trim_matches(['[', ']'])),
                ))
            })
            .max_by_key(|(v, _)| release_precedence(v))
            .unwrap_or_else(|| panic!("no SDK in `dotnet --list-sdks`:\n{listing}"));
        let core = sdk_dir.join(&version).join("FSharp/FSharp.Core.dll");
        assert!(core.is_file(), "{} is missing", core.display());
        let packs = sdk_dir
            .parent()
            .expect("the SDK directory has a parent")
            .join("packs/Microsoft.NETCore.App.Ref");
        let newest = |dir: &Path, key: &dyn Fn(&str) -> Precedence| {
            std::fs::read_dir(dir)
                .unwrap_or_else(|e| panic!("read {}: {e}", dir.display()))
                .flatten()
                .map(|e| e.path())
                .filter(|p| p.is_dir())
                .max_by_key(|p| key(&p.file_name().unwrap_or_default().to_string_lossy()))
                .unwrap_or_else(|| panic!("nothing under {}", dir.display()))
        };
        let pack = newest(&packs, &release_precedence);
        let tfm_dir = newest(&pack.join("ref"), &|tfm| {
            (version_key(tfm), true, Vec::new())
        });
        let mut refs: Vec<PathBuf> = std::fs::read_dir(&tfm_dir)
            .unwrap_or_else(|e| panic!("read {}: {e}", tfm_dir.display()))
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|e| e == "dll"))
            .collect();
        refs.sort();
        refs.insert(0, core);
        refs
    })
}

/// What [`release_precedence`] orders versions by.
type Precedence = (Vec<u64>, bool, Vec<(bool, u64, String)>);

/// Sort versions by numeric release components, then put a release
/// above its prereleases. For example, `10.0.100` ranks above
/// `10.0.100-rc.2`, which ranks above `10.0.100-preview.7`.
fn release_precedence(version: &str) -> Precedence {
    match version.split_once('-') {
        // SemVer precedence for the prerelease: identifier by identifier, a
        // numeric one below an alphanumeric one, numerically among numbers.
        Some((release, prerelease)) => (
            version_key(release),
            false,
            prerelease
                .split('.')
                .map(|id| match id.parse::<u64>() {
                    Ok(n) => (false, n, String::new()),
                    Err(_) => (true, 0, id.to_owned()),
                })
                .collect(),
        ),
        None => (version_key(version), true, Vec::new()),
    }
}

/// The numeric value of each dot-separated segment of a version or TFM
/// (`net10.0` → `[10, 0]`), so `10.0.8` sorts after `9.0.10`.
fn version_key(name: &str) -> Vec<u64> {
    name.split('.')
        .map(|seg| {
            let digits: String = seg
                .chars()
                .skip_while(|c| !c.is_ascii_digit())
                .take_while(|c| c.is_ascii_digit())
                .collect();
            digits.parse().unwrap_or(0)
        })
        .collect()
}

/// One source file of a [`FixtureProject`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FixtureFile {
    /// A plain file name such as `Library.fs`. The fixture writes it
    /// directly inside the project directory.
    pub name: String,
    pub text: String,
}

/// One project of a [`ProjectGraphFixture`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FixtureProject {
    pub name: PlainName,
    pub assembly_name: PlainName,
    /// Source files in compilation order.
    pub files: Vec<FixtureFile>,
    /// Direct dependencies. The request also includes their transitive
    /// dependencies in the reference list.
    pub project_refs: Vec<PlainName>,
    pub defines: Vec<String>,
    pub target: Target,
    pub lang_version: LangVersion,
}

impl FixtureProject {
    /// Create an F# 10 library with `name` as both project ID and assembly
    /// name. It starts with no project references or defines.
    pub fn new(name: PlainName, files: Vec<FixtureFile>) -> Self {
        FixtureProject {
            assembly_name: name.clone(),
            name,
            files,
            project_refs: Vec::new(),
            defines: Vec::new(),
            target: Target::Library,
            lang_version: LangVersion::F10,
        }
    }
}

/// A temporary directory containing one subdirectory per F# project.
/// Keep this value alive while the compiler uses the source files.
#[derive(Debug)]
pub struct ProjectGraphFixture {
    _dir: tempfile::TempDir,
    root: PathBuf,
    projects: Vec<FixtureProject>,
}

impl ProjectGraphFixture {
    /// Write all projects into a fresh directory. Return an error for
    /// duplicate names, invalid file names, unknown dependencies, cycles
    /// or a failure to create the fixture.
    pub fn materialise(projects: Vec<FixtureProject>) -> Result<Self, String> {
        let names: BTreeSet<&PlainName> = projects.iter().map(|p| &p.name).collect();
        if names.len() != projects.len() {
            return Err("two projects share a name".to_owned());
        }
        for p in &projects {
            if let Some(q) = p.project_refs.iter().find(|q| !names.contains(q)) {
                return Err(format!("{} references unknown project {q}", p.name));
            }
            for f in &p.files {
                PlainName::new(&f.name)?;
            }
        }
        let edges: BTreeMap<&PlainName, Vec<&PlainName>> = projects
            .iter()
            .map(|p| (&p.name, p.project_refs.iter().collect()))
            .collect();
        if let Some(id) = first_cycle(&edges) {
            return Err(format!("project reference cycle through {id}"));
        }
        let dir = tempfile::Builder::new()
            .prefix("borzoi-project-graph-")
            .tempdir()
            .map_err(|e| format!("create the fixture directory: {e}"))?;
        // Canonical, so the paths handed to FCS are the ones it reports.
        let root = dir
            .path()
            .canonicalize()
            .map_err(|e| format!("canonicalise the fixture directory: {e}"))?;
        // Each directory and file is created afresh, never opened: on a
        // case-insensitive file system `Lib` and `lib` (or `A.fs` and `a.fs`)
        // are one path, and a second write would replace the first's text.
        for p in &projects {
            let pdir = root.join(p.name.as_str());
            std::fs::create_dir(&pdir).map_err(|e| format!("mkdir {}: {e}", pdir.display()))?;
            for f in &p.files {
                let path = pdir.join(&f.name);
                std::fs::File::create_new(&path)
                    .and_then(|mut file| std::io::Write::write_all(&mut file, f.text.as_bytes()))
                    .map_err(|e| format!("write {}: {e}", path.display()))?;
            }
        }
        Ok(ProjectGraphFixture {
            _dir: dir,
            root,
            projects,
        })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Look up a project. Panics if the fixture has no project with this name.
    pub fn project(&self, name: &PlainName) -> &FixtureProject {
        self.projects
            .iter()
            .find(|p| &p.name == name)
            .unwrap_or_else(|| panic!("no fixture project {name}"))
    }

    /// Path to the directory for this project.
    pub fn dir(&self, name: &PlainName) -> PathBuf {
        self.root.join(name.as_str())
    }

    /// Absolute paths of the project's sources in compilation order.
    pub fn paths(&self, name: &PlainName) -> Vec<PathBuf> {
        let dir = self.dir(name);
        self.project(name)
            .files
            .iter()
            .map(|f| dir.join(&f.name))
            .collect()
    }

    /// List all direct and indirect dependencies in build order, excluding
    /// `name` itself. For example, if `App` references `Middle` and `Middle`
    /// references `Lib`, the result for `App` is `[Lib, Middle]`.
    pub fn closure(&self, name: &PlainName) -> Vec<PlainName> {
        fn visit(
            fixture: &ProjectGraphFixture,
            name: &PlainName,
            seen: &mut BTreeSet<PlainName>,
            out: &mut Vec<PlainName>,
        ) {
            if !seen.insert(name.clone()) {
                return;
            }
            for r in &fixture.project(name).project_refs {
                visit(fixture, r, seen, out);
            }
            out.push(name.clone());
        }
        let (mut seen, mut out) = (BTreeSet::new(), Vec::new());
        visit(self, name, &mut seen, &mut out);
        out.pop();
        out
    }

    /// Describe one project for the oracle. List the framework assemblies
    /// first, then all project dependencies in build order.
    fn graph_project(
        &self,
        name: &PlainName,
        framework: &[PathBuf],
        from_dll: &BTreeMap<PlainName, PathBuf>,
    ) -> GraphProject {
        let p = self.project(name);
        let references = framework
            .iter()
            .cloned()
            .map(Reference::Dll)
            .chain(
                self.closure(name)
                    .into_iter()
                    .map(|q| match from_dll.get(&q) {
                        Some(dll) => Reference::Dll(dll.clone()),
                        None => Reference::Project(q),
                    }),
            )
            .collect();
        GraphProject {
            id: p.name.clone(),
            assembly_name: p.assembly_name.clone(),
            target: p.target,
            lang_version: p.lang_version,
            sources: self.paths(name),
            defines: p.defines.clone(),
            references,
        }
    }

    /// Prepare a request to check the project named by `check`. For each
    /// dependency, use its DLL if it appears in `from_dll`. Otherwise ask
    /// FCS to read its source files. Pass an empty map to check every
    /// project from source.
    ///
    /// Panics if the request is invalid. Use [`Self::try_request`] to
    /// handle invalid inputs.
    pub fn request(
        &self,
        check: &PlainName,
        framework: &[PathBuf],
        from_dll: &BTreeMap<PlainName, PathBuf>,
    ) -> GraphRequest {
        self.try_request(check, framework, from_dll)
            .expect("a fixture's request is well formed")
    }

    /// Like [`Self::request`], but report invalid requests as errors. For
    /// example, a project's assembly name could conflict with a framework
    /// assembly. The project named by `check` must exist in this fixture.
    pub fn try_request(
        &self,
        check: &PlainName,
        framework: &[PathBuf],
        from_dll: &BTreeMap<PlainName, PathBuf>,
    ) -> Result<GraphRequest, String> {
        let projects: Vec<GraphProject> = self
            .closure(check)
            .into_iter()
            .filter(|q| !from_dll.contains_key(q))
            .chain(std::iter::once(check.clone()))
            .map(|q| self.graph_project(&q, framework, from_dll))
            .collect();
        GraphRequest::new(projects, check.clone())
    }

    /// Prepare a request to compile `name` into `<root>/out/<name>/`.
    /// Supply a DLL for every dependency in [`Self::closure`].
    ///
    /// Panics if the request is invalid. Use [`Self::try_compile_request`]
    /// to handle missing DLLs and other invalid inputs.
    pub fn compile_request(
        &self,
        name: &PlainName,
        framework: &[PathBuf],
        compiled: &BTreeMap<PlainName, PathBuf>,
    ) -> CompileRequest {
        self.try_compile_request(name, framework, compiled)
            .expect("a fixture's compile request is well formed")
    }

    /// Like [`Self::compile_request`], but return an error if `compiled`
    /// lacks a dependency or the request is invalid. The named project
    /// must exist in this fixture.
    pub fn try_compile_request(
        &self,
        name: &PlainName,
        framework: &[PathBuf],
        compiled: &BTreeMap<PlainName, PathBuf>,
    ) -> Result<CompileRequest, String> {
        if let Some(q) = self
            .closure(name)
            .into_iter()
            .find(|q| !compiled.contains_key(q))
        {
            return Err(format!("{name} needs {q} compiled first"));
        }
        let project = self.graph_project(name, framework, compiled);
        compile_request_line(&project, &self.root.join("out").join(name.as_str()))
    }
}

/// A library that [`GraphCell::prepare`] compiles before the test checks
/// the project that uses it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RefLib {
    pub assembly_name: PlainName,
    /// Source files in compilation order.
    pub files: Vec<FixtureFile>,
}

/// One project to inspect through both a source reference and a compiled
/// DLL. Describe the project once, then use [`Self::prepare`] to produce
/// both requests with the same settings.
///
/// Give Borzoi the same [parse symbols](Self::parse_symbols), language
/// version, [source paths](PreparedCell::paths) and
/// [references](PreparedCell::references) for the comparison.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GraphCell {
    pub assembly_name: PlainName,
    pub target: Target,
    pub lang_version: LangVersion,
    pub defines: Vec<String>,
    /// Source files in compilation order.
    pub files: Vec<FixtureFile>,
    /// Libraries in reference order. They follow the framework assemblies.
    pub ref_libs: Vec<RefLib>,
}

/// Name reserved for the project that reads the source reference. Choose
/// other names for the project under test and its libraries.
pub const CELL_CONSUMER: &str = "ReferencedConsumer";

impl GraphCell {
    /// Create an F# 10 library with no defines or additional references.
    pub fn library(assembly_name: PlainName, files: Vec<FixtureFile>) -> Self {
        GraphCell {
            assembly_name,
            target: Target::Library,
            lang_version: LangVersion::F10,
            defines: Vec::new(),
            files,
            ref_libs: Vec::new(),
        }
    }

    /// The project's conditional compilation symbols plus `COMPILED`,
    /// which FCS defines for projects it checks outside script mode.
    pub fn parse_symbols(&self) -> Vec<String> {
        self.defines
            .iter()
            .cloned()
            .chain(std::iter::once("COMPILED".to_owned()))
            .collect()
    }

    /// Write the fixture to a temporary directory and compile the libraries
    /// in [`Self::ref_libs`] against `framework` (usually [`framework_references`]).
    /// For each call to `round_trip`, send the supplied JSON line to the
    /// oracle and return one response line.
    ///
    /// Returns an error if the fixture or requests are invalid, a library
    /// fails to compile or a reply can't be decoded.
    pub fn prepare(
        &self,
        framework: &[PathBuf],
        round_trip: &mut dyn FnMut(&str) -> String,
    ) -> Result<PreparedCell, String> {
        let consumer = PlainName::new(CELL_CONSUMER)?;
        let libs: Vec<PlainName> = self
            .ref_libs
            .iter()
            .map(|l| l.assembly_name.clone())
            .collect();
        if self.assembly_name == consumer || libs.contains(&consumer) {
            return Err(format!("{consumer} is the consumer's name"));
        }
        let mut projects: Vec<FixtureProject> = self
            .ref_libs
            .iter()
            .map(|l| FixtureProject {
                lang_version: self.lang_version,
                ..FixtureProject::new(l.assembly_name.clone(), l.files.clone())
            })
            .collect();
        projects.push(FixtureProject {
            project_refs: libs.clone(),
            defines: self.defines.clone(),
            target: self.target,
            lang_version: self.lang_version,
            ..FixtureProject::new(self.assembly_name.clone(), self.files.clone())
        });
        projects.push(FixtureProject {
            project_refs: vec![self.assembly_name.clone()],
            lang_version: self.lang_version,
            ..FixtureProject::new(
                consumer.clone(),
                vec![FixtureFile {
                    name: "Consumer.fs".to_owned(),
                    text: format!("module {CELL_CONSUMER}.Use\nlet x = 1\n"),
                }],
            )
        });
        let fixture = ProjectGraphFixture::materialise(projects)?;
        let mut compiled = BTreeMap::new();
        for lib in &libs {
            let line = fixture.try_compile_request(lib, framework, &compiled)?;
            let out: CompileResponse = parse_response(&round_trip(line.as_line()))
                .map_err(|e| format!("compile reference library {lib}: {e:?}"))?;
            let dll = out.output.ok_or_else(|| {
                format!(
                    "reference library {lib} does not compile: {:?}",
                    out.diagnostics
                )
            })?;
            compiled.insert(lib.clone(), dll);
        }
        // Validate both requests now so a test can handle a rejected
        // fixture before it starts comparing results.
        fixture.try_request(&consumer, framework, &compiled)?;
        fixture.try_compile_request(&self.assembly_name, framework, &compiled)?;
        Ok(PreparedCell {
            fixture,
            framework: framework.to_vec(),
            producer: self.assembly_name.clone(),
            consumer,
            compiled,
        })
    }
}

/// A [`GraphCell`] with source files on disk and its dependencies compiled.
/// Keep this value alive until the test finishes using the files.
#[derive(Debug)]
pub struct PreparedCell {
    fixture: ProjectGraphFixture,
    framework: Vec<PathBuf>,
    producer: PlainName,
    consumer: PlainName,
    /// Each reference library's DLL.
    compiled: BTreeMap<PlainName, PathBuf>,
}

impl PreparedCell {
    fn request(&self) -> GraphRequest {
        self.fixture
            .request(&self.consumer, &self.framework, &self.compiled)
    }

    /// The DLLs that FCS receives for the project under test, starting
    /// with the framework assemblies and continuing in reference order.
    pub fn references(&self) -> Vec<PathBuf> {
        let request = self.request();
        let producer = request
            .projects()
            .iter()
            .find(|p| p.id == self.producer)
            .expect("the producer is a project of the request");
        producer
            .references
            .iter()
            .map(|r| match r {
                Reference::Dll(p) => p.clone(),
                Reference::Project(q) => {
                    unreachable!("every reference library is compiled, not {q}")
                }
            })
            .collect()
    }

    /// The project's source paths in compilation order.
    pub fn paths(&self) -> Vec<PathBuf> {
        self.fixture.paths(&self.producer)
    }

    /// Ask FCS what the consumer sees when it references the project
    /// under test from source.
    pub fn referenced_line(&self) -> String {
        self.request()
            .referenced_line(&self.producer)
            .expect("the consumer references the producer")
    }

    /// Prepare a request to compile the project under test with the
    /// same settings used for the source check.
    pub fn compile_line(&self) -> CompileRequest {
        self.fixture
            .compile_request(&self.producer, &self.framework, &self.compiled)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn name(s: &str) -> PlainName {
        PlainName::new(s).expect("plain")
    }

    fn core() -> Vec<PathBuf> {
        vec![PathBuf::from("/sdk/FSharp/FSharp.Core.dll")]
    }

    fn project(id: &str, refs: &[&str]) -> GraphProject {
        GraphProject {
            id: name(id),
            assembly_name: name(id),
            target: Target::Library,
            lang_version: LangVersion::F10,
            sources: vec![PathBuf::from(format!("/src/{id}/{id}.fs"))],
            defines: vec!["A_DEFINE".to_owned()],
            references: core()
                .into_iter()
                .map(Reference::Dll)
                .chain(refs.iter().map(|r| Reference::Project(name(r))))
                .collect(),
        }
    }

    #[test]
    fn a_release_ranks_above_its_prereleases() {
        let mut versions = ["10.0.100-rc.2", "10.0.100", "9.0.300", "10.0.100-preview.7"];
        versions.sort_by_key(|v| release_precedence(v));
        assert_eq!(
            versions,
            ["9.0.300", "10.0.100-preview.7", "10.0.100-rc.2", "10.0.100"]
        );
        assert!(release_precedence("11.0.0-rc.1") > release_precedence("11.0.0-preview.7"));
        assert!(release_precedence("11.0.0-rc.10") > release_precedence("11.0.0-rc.2"));
        assert!(release_precedence("10.0.8") > release_precedence("9.0.10"));
    }

    #[test]
    fn plain_names_reject_paths_and_empty_names() {
        for ok in ["Ay", "My.Lib-2", "_x"] {
            assert!(PlainName::new(ok).is_ok(), "{ok}");
        }
        for bad in ["", ".", "..", "a/b", "a b", "ä"] {
            assert!(PlainName::new(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn a_request_is_one_line_of_typed_json() {
        let r = GraphRequest::new(
            vec![project("Ay", &[]), project("Bee", &["Ay"])],
            name("Bee"),
        )
        .expect("a graph");
        let line = r.to_json_line();
        assert!(!line.contains('\n'));
        let v: Value = serde_json::from_str(&line).expect("json");
        assert_eq!(v["op"], "check");
        assert_eq!(v["check"], "Bee");
        assert_eq!(
            v["projects"][1]["references"][1],
            serde_json::json!({ "project": "Ay" })
        );
        assert_eq!(v["projects"][1]["defines"], serde_json::json!(["A_DEFINE"]));
    }

    #[test]
    fn malformed_requests_are_refused() {
        let with = |f: &dyn Fn(&mut GraphProject)| {
            let mut p = project("Ay", &[]);
            f(&mut p);
            GraphRequest::new(vec![p], name("Ay"))
        };
        assert!(with(&|_| ()).is_ok());
        assert!(with(&|p| p.defines.push("A=B".to_owned())).is_err());
        assert!(with(&|p| p.sources.push(PathBuf::from("rel.fs"))).is_err());
        assert!(with(&|p| p.sources.push(p.sources[0].clone())).is_err());
        assert!(with(&|p| p.references.clear()).is_err());
        assert!(with(&|p| p.assembly_name = name("FSharp.Core")).is_err());
        assert!(with(&|p| p.references.push(Reference::Project(name("Nobody")))).is_err());
        assert!(GraphRequest::new(vec![project("Ay", &[])], name("Bee")).is_err());
        assert!(
            GraphRequest::new(vec![project("Ay", &[]), project("Ay", &[])], name("Ay")).is_err()
        );
    }

    /// Check for cycles independently of [`first_cycle`] by repeatedly
    /// removing nodes with no incoming edges (Kahn's algorithm).
    fn has_cycle_by_kahn(n: usize, edges: &[(usize, usize)]) -> bool {
        let mut alive: BTreeSet<usize> = (0..n).collect();
        while let Some(v) = alive.iter().copied().find(|&v| {
            !edges
                .iter()
                .any(|&(from, to)| from == v && alive.contains(&to))
        }) {
            alive.remove(&v);
        }
        !alive.is_empty()
    }

    proptest! {
        /// A cycle must cause an error. A self-reference may fail the
        /// assembly name check before cycle detection runs.
        #[test]
        fn cycle_detection_agrees_with_kahns_algorithm(
            n in 1usize..6,
            raw in proptest::collection::vec((0usize..6, 0usize..6), 0..10),
        ) {
            let mut edges: Vec<(usize, usize)> =
                raw.into_iter().map(|(a, b)| (a % n, b % n)).collect();
            edges.sort();
            edges.dedup();
            let names: Vec<String> = (0..n).map(|i| format!("p{i}")).collect();
            let projects: Vec<GraphProject> = (0..n)
                .map(|i| {
                    let refs: Vec<&str> = edges
                        .iter()
                        .filter(|&&(from, _)| from == i)
                        .map(|&(_, to)| names[to].as_str())
                        .collect();
                    project(&names[i], &refs)
                })
                .collect();
            let self_loop = edges.iter().any(|&(a, b)| a == b);
            let result = GraphRequest::new(projects, name("p0"));
            if has_cycle_by_kahn(n, &edges) {
                let refused_for_the_cycle = result.as_ref().is_err_and(|e| {
                    e.contains("cycle") || (self_loop && e.contains("reference and the project"))
                });
                prop_assert!(refused_for_the_cycle, "{result:?}");
            } else {
                prop_assert!(result.is_ok(), "an acyclic graph is accepted: {result:?}");
            }
        }
    }

    fn lib_mid_app() -> ProjectGraphFixture {
        let file = |n: &str| FixtureFile {
            name: format!("{n}.fs"),
            text: format!("module {n}\n"),
        };
        ProjectGraphFixture::materialise(vec![
            FixtureProject::new(name("Lib"), vec![file("Lib")]),
            FixtureProject {
                project_refs: vec![name("Lib")],
                ..FixtureProject::new(name("Mid"), vec![file("Mid")])
            },
            FixtureProject {
                project_refs: vec![name("Mid")],
                defines: vec!["APP".to_owned()],
                ..FixtureProject::new(name("App"), vec![file("App")])
            },
        ])
        .expect("a graph")
    }

    /// List all dependencies after the framework in build order.
    /// Use source references unless a DLL is supplied.
    #[test]
    fn requests_reference_the_closure_in_order() {
        let fixture = lib_mid_app();
        assert_eq!(fixture.closure(&name("App")), [name("Lib"), name("Mid")]);
        let source = fixture.request(&name("App"), &core(), &BTreeMap::new());
        let ids: Vec<&str> = source.projects().iter().map(|p| p.id.as_str()).collect();
        assert_eq!(ids, ["Lib", "Mid", "App"]);
        let app = &source.projects()[2];
        assert_eq!(
            app.references[1..],
            [
                Reference::Project(name("Lib")),
                Reference::Project(name("Mid"))
            ]
        );
        assert_eq!(app.defines, ["APP"]);
        assert_eq!(app.sources, [fixture.dir(&name("App")).join("App.fs")]);
        assert!(app.sources[0].is_file());

        let compiled: BTreeMap<PlainName, PathBuf> = [
            (name("Lib"), PathBuf::from("/out/Lib.dll")),
            (name("Mid"), PathBuf::from("/out/Mid.dll")),
        ]
        .into();
        let dll = fixture.request(&name("App"), &core(), &compiled);
        assert_eq!(dll.projects().len(), 1);
        assert_eq!(
            dll.projects()[0].references[1..],
            [
                Reference::Dll(PathBuf::from("/out/Lib.dll")),
                Reference::Dll(PathBuf::from("/out/Mid.dll"))
            ]
        );
        // A project whose dependency is not compiled yet has no compile
        // request, and says which.
        let unbuilt = fixture.try_compile_request(&name("Mid"), &core(), &BTreeMap::new());
        assert!(
            unbuilt.as_ref().is_err_and(|e| e.contains("Lib")),
            "{unbuilt:?}"
        );
        let line = fixture.compile_request(&name("Mid"), &core(), &compiled);
        let v: Value = serde_json::from_str(line.as_line()).expect("json");
        assert_eq!(v["op"], "compile");
        assert_eq!(
            v["project"]["references"][1],
            serde_json::json!({ "dll": "/out/Lib.dll" })
        );
    }

    /// Reject duplicate assembly names across DLLs, project references
    /// and the project itself.
    #[test]
    fn references_are_distinct_by_assembly_identity() {
        let mut bee = project("Bee", &["Ay"]);
        bee.references
            .insert(1, Reference::Dll(PathBuf::from("/disk/ay.dll")));
        assert!(GraphRequest::new(vec![project("Ay", &[]), bee], name("Bee")).is_err());
        let mut two = project("Ay", &[]);
        two.references
            .push(Reference::Dll(PathBuf::from("/a/X.dll")));
        two.references
            .push(Reference::Dll(PathBuf::from("/b/x.dll")));
        assert!(GraphRequest::new(vec![two], name("Ay")).is_err());
        let mut own = project("Ay", &[]);
        own.references
            .push(Reference::Dll(PathBuf::from("/disk/Ay.dll")));
        assert!(GraphRequest::new(vec![own.clone()], name("Ay")).is_err());
        assert!(compile_request_line(&own, Path::new("/out")).is_err());
    }

    /// Use absolute, normalised paths for sources, assembly references
    /// and the output directory.
    #[test]
    fn paths_must_be_in_normal_form() {
        for bad in [
            "/src/sub/../Lib.fs",
            "/src/./Lib.fs",
            "/src//Lib.fs",
            "src/Lib.fs",
        ] {
            let mut p = project("Ay", &[]);
            p.sources = vec![PathBuf::from(bad)];
            assert!(
                GraphRequest::new(vec![p], name("Ay")).is_err(),
                "source {bad}"
            );
            let mut p = project("Ay", &[]);
            p.references.push(Reference::Dll(PathBuf::from(
                bad.replace("Lib.fs", "X.dll"),
            )));
            assert!(GraphRequest::new(vec![p], name("Ay")).is_err(), "dll {bad}");
            let out = bad.replace("/Lib.fs", "");
            assert!(
                compile_request_line(&project("Ay", &[]), Path::new(&out)).is_err(),
                "out dir {out}"
            );
        }
        assert!(compile_request_line(&project("Ay", &[]), Path::new("/out/Ay")).is_ok());
        // A source at the root has the shape of a switch to fsc.
        let mut p = project("Ay", &[]);
        p.sources = vec![PathBuf::from("/Lib.fs")];
        assert!(GraphRequest::new(vec![p], name("Ay")).is_err(), "/Lib.fs");
        let mut p = project("Ay", &[]);
        p.sources = vec![PathBuf::from("/r:/Lib.fs")];
        assert!(
            GraphRequest::new(vec![p], name("Ay")).is_err(),
            "/r:/Lib.fs"
        );
    }

    /// On a case-insensitive filesystem, reject paths that differ only in
    /// case before they can overwrite one another.
    #[test]
    fn a_fixture_never_writes_one_path_twice() {
        let file = |n: &str, t: &str| FixtureFile {
            name: n.to_owned(),
            text: t.to_owned(),
        };
        let result = ProjectGraphFixture::materialise(vec![
            FixtureProject::new(name("Lib"), vec![file("Main.fs", "module A\n")]),
            FixtureProject::new(name("lib"), vec![file("Main.fs", "module B\n")]),
        ]);
        match result {
            Ok(f) => {
                let a = std::fs::read_to_string(f.dir(&name("Lib")).join("Main.fs"));
                assert_eq!(
                    a.expect("read"),
                    "module A\n",
                    "a case-sensitive file system"
                );
            }
            Err(e) => assert!(e.contains("mkdir"), "{e}"),
        }
    }

    /// All requests must agree on the settings in the cell. The DLLs
    /// the test passes to Borzoi must match those FCS receives.
    #[test]
    fn source_and_dll_requests_share_the_same_project_settings() {
        let file = |n: &str, t: &str| FixtureFile {
            name: n.to_owned(),
            text: t.to_owned(),
        };
        let cell = GraphCell {
            assembly_name: name("Prod"),
            target: Target::Exe,
            lang_version: LangVersion::new(9, 0),
            defines: vec!["FOO".to_owned()],
            files: vec![file("A.fs", "module A\n"), file("B.fs", "module B\n")],
            ref_libs: vec![RefLib {
                assembly_name: name("Dep"),
                files: vec![file("Dep.fs", "module Dep\n")],
            }],
        };
        assert_eq!(cell.parse_symbols(), ["FOO", "COMPILED"]);
        let mut asked = Vec::new();
        let prepared = cell
            .prepare(&core(), &mut |line| {
                asked.push(serde_json::from_str::<Value>(line).expect("json"));
                r#"{"Diagnostics":[],"Output":"/out/Dep.dll"}"#.to_owned()
            })
            .expect("prepared");
        assert_eq!(asked.len(), 1, "one compile per reference library");
        assert_eq!(asked[0]["op"], "compile");
        assert_eq!(asked[0]["project"]["langVersion"], "9.0");
        let referenced: Value = serde_json::from_str(&prepared.referenced_line()).expect("json");
        assert_eq!(referenced["op"], "referenced");
        assert_eq!(referenced["target"], "Prod");
        assert_eq!(referenced["check"], CELL_CONSUMER);
        let projects = referenced["projects"].as_array().expect("projects");
        let producer = projects
            .iter()
            .find(|p| p["id"] == "Prod")
            .expect("the producer");
        let consumer = projects
            .iter()
            .find(|p| p["id"] == CELL_CONSUMER)
            .expect("the consumer");
        assert_eq!(producer["assemblyName"], "Prod");
        assert_eq!(producer["target"], "exe");
        assert_eq!(producer["langVersion"], "9.0");
        assert_eq!(producer["defines"], serde_json::json!(["FOO"]));
        assert_eq!(consumer["langVersion"], "9.0");
        let compile: Value = serde_json::from_str(prepared.compile_line().as_line()).expect("json");
        assert_eq!(
            &compile["project"], producer,
            "check and compile read one project"
        );
        let dlls: Vec<Value> = prepared
            .references()
            .iter()
            .map(|p| serde_json::json!({ "dll": p.to_str().expect("utf-8") }))
            .collect();
        assert_eq!(producer["references"], Value::Array(dlls));
        assert_eq!(
            prepared.references().last(),
            Some(&PathBuf::from("/out/Dep.dll"))
        );
        let sources: Vec<String> = prepared
            .paths()
            .iter()
            .map(|p| p.to_str().expect("utf-8").to_owned())
            .collect();
        assert_eq!(producer["sources"], serde_json::json!(sources));
        let bad = GraphCell::library(name(CELL_CONSUMER), vec![file("A.fs", "module A\n")]);
        assert!(bad.prepare(&core(), &mut |_| unreachable!()).is_err());
        // A producer named like a framework assembly has no request.
        let framework = [core(), vec![PathBuf::from("/fw/System.Runtime.dll")]].concat();
        let clash = GraphCell::library(name("System.Runtime"), vec![file("A.fs", "module A\n")]);
        assert!(clash.prepare(&framework, &mut |_| unreachable!()).is_err());
    }

    #[test]
    fn a_fixture_refuses_a_cycle_or_an_unknown_reference() {
        let p = |n: &str, refs: &[&str]| FixtureProject {
            project_refs: refs.iter().map(|r| name(r)).collect(),
            ..FixtureProject::new(name(n), Vec::new())
        };
        assert!(ProjectGraphFixture::materialise(vec![p("A", &["B"]), p("B", &["A"])]).is_err());
        assert!(ProjectGraphFixture::materialise(vec![p("A", &["C"])]).is_err());
    }
}
