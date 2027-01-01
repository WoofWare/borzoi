//! Whether anything outside a project may use one of its symbols.
//!
//! Find-references searches the project that it's asked in. A list of what it
//! finds there says that nothing else uses the symbol, so every other project
//! under the client's folders must be ruled out first, in one of two ways:
//!
//! - **The name isn't written there** (`Name`). Then F# lists no use in it.
//! - **It doesn't reach the symbol:** not through its project references, not
//!   through a package, and not by compiling the file that declares it.
//!
//! What can't be ruled out is a `Gap`. Scripts, C# and Visual Basic can be
//! ruled out only by the name, since we don't know what they reference.
//! `docs/cross-project-references-plan.md` has the reasons, and
//! `references_other_projects_diff` holds this to F#.
//!
//! What isn't covered:
//!
//! - projects outside the folders, which are the ones that the client opened the
//!   server with, and what [`crate::project_maps`] leaves out;
//! - files that a package's targets add to a build;
//! - a package that a project names and hasn't restored since;
//! - names in strings, such as those for reflection.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use borzoi_assembly::EntityKind;
use borzoi_cst::syntax::{AstNode, Expr, SyntaxKind, SyntaxNode, TextRange};
use borzoi_sema::{AssemblyEnv, Def, DefKind, Resolution};

use crate::inbox::{Superseded, Watch};
use crate::observed::Unobserved;
use crate::paths::PathKey;
use crate::project_maps::{FoundProjects, Known, ProjectMaps, RealNames, find_projects};
use crate::vfs::Vfs;
use crate::workspace::Workspace;

/// The symbol that was asked for.
pub(crate) struct Symbol<'a> {
    /// The project that was searched, or `None` if we know of none that compiles
    /// the file that it was asked in, and searched that file alone.
    pub(crate) project: Option<&'a Path>,
    /// The file that declares it, or `None` if a DLL does.
    pub(crate) declared_in: Option<&'a Path>,
    scope: Scope,
    name: Name,
}

/// What can use a symbol.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Scope {
    /// Only the file that declares it.
    File,
    /// The same, but C# can name it too: a function's parameter.
    FileAndCSharp,
    /// Only a project that compiles the file that declares it: it's `private`.
    Compilers,
    Anything,
}

/// What the cursor's project says that the symbol is.
pub(crate) struct Target<'a> {
    pub(crate) resolution: Resolution,
    /// The name as it's written at the cursor.
    pub(crate) written: &'a str,
    pub(crate) env: &'a AssemblyEnv,
}

/// Where the project declares the symbol.
pub(crate) struct Declaration<'a> {
    pub(crate) file: &'a Path,
    /// The file's tree, and the name's place in it.
    pub(crate) root: &'a SyntaxNode,
    pub(crate) range: TextRange,
    pub(crate) def: Option<&'a Def>,
}

impl<'a> Symbol<'a> {
    pub(crate) fn new(
        project: Option<&'a Path>,
        declaration: Option<&Declaration<'a>>,
        target: &Target<'_>,
    ) -> Symbol<'a> {
        let (scope, name) = match declaration {
            Some(declaration) => match declaration.def {
                Some(def) => (scope_of(declaration, def.kind), Name::of(def, target.env)),
                None => (Scope::Anything, Name::Unwritten),
            },
            None => (Scope::Anything, Name::of_a_dlls(target)),
        };
        Symbol {
            project,
            declared_in: declaration.map(|declaration| declaration.file),
            scope,
            name,
        }
    }
}

/// What can use the symbol that's declared there. Nothing outside the file can name
/// what's inside an expression, a class's own `let`, or a parameter of a function or
/// of a type. A parameter of a member can be named from anywhere, as in
/// `T.M(count = 1)`.
fn scope_of(declaration: &Declaration<'_>, kind: DefKind) -> Scope {
    if kind == DefKind::TypeParam {
        return Scope::File;
    }
    let Some(token) = declaration
        .root
        .token_at_offset(declaration.range.start())
        .right_biased()
    else {
        return Scope::Anything;
    };
    for node in token.parent_ancestors() {
        if Expr::can_cast(node.kind()) {
            return Scope::File;
        }
        match node.kind() {
            SyntaxKind::MEMBER_LET_BINDINGS => return Scope::File,
            SyntaxKind::LET_DECL if kind == DefKind::Parameter => return Scope::FileAndCSharp,
            SyntaxKind::MEMBER_DEFN => return Scope::Anything,
            _ => {}
        }
    }
    let mut before = token.prev_token();
    while let Some(trivia) = before.as_ref().filter(|token| token.kind().is_trivia()) {
        before = trivia.prev_token();
    }
    match before {
        Some(access) if access.text() == "private" => Scope::Compilers,
        _ => Scope::Anything,
    }
}

/// How a use of a symbol is written.
pub(crate) enum Name {
    /// Always with one of these words in F#.
    Written(Vec<String>),
    /// F# also lists uses that don't have the name, such as `Mid.Alias()` for a
    /// constructor of `C`, or we don't know which uses it lists.
    Unwritten,
}

impl Name {
    /// The name of what the project declares as `def`.
    fn of(def: &Def, env: &AssemblyEnv) -> Name {
        let spelling = def.spelling(env);
        let quoted = spelling
            .strip_prefix("``")
            .and_then(|s| s.strip_suffix("``"));
        let name = quoted.unwrap_or(&spelling);
        if def.kind == DefKind::TypeParam {
            return Name::Written(vec![name.trim_start_matches(['\'', '^']).to_owned()]);
        }
        if is_written_otherwise(name) {
            return Name::Unwritten;
        }
        match def.kind {
            DefKind::Value { .. } | DefKind::Parameter | DefKind::PatternLocal => {
                Name::Written(vec![name.to_owned()])
            }
            DefKind::Type => Name::of_a_type(name),
            DefKind::UnionCase => Name::of_a_case(name),
            DefKind::ExceptionCase
            | DefKind::ActivePattern
            | DefKind::ActivePatternCase
            | DefKind::EnumCase
            | DefKind::Member
            | DefKind::TypeParam => Name::Unwritten,
        }
    }

    /// The name of what a DLL declares.
    fn of_a_dlls(target: &Target<'_>) -> Name {
        let mut name = match target.resolution {
            Resolution::Entity(entity) => {
                let entity = target.env.entity(entity);
                let source = entity.source_name.as_deref().unwrap_or(&entity.name);
                let Name::Written(mut words) = Name::of_a_type(source) else {
                    unreachable!("a type's name is written");
                };
                // A module may have this in the DLL alone.
                let module = source.strip_suffix("Module");
                if entity.kind == EntityKind::Module
                    && let Some(module) = module.filter(|name| !name.is_empty())
                {
                    words.push(module.to_owned());
                }
                words.push(entity.name.clone());
                Name::Written(words)
            }
            Resolution::UnionCase { union, case } => {
                Name::of_a_case(target.env.union_case_name(union, case))
            }
            _ => Name::Unwritten,
        };
        if let Name::Written(words) = &mut name {
            words.push(target.written.trim_matches('`').to_owned());
        }
        name
    }

    fn of_a_type(name: &str) -> Name {
        let attribute = name
            .strip_suffix("Attribute")
            .filter(|rest| !rest.is_empty());
        let words = [Some(name), attribute].into_iter().flatten();
        Name::Written(words.map(str::to_owned).collect())
    }

    /// F# gives each case a property that says whether a value is of it.
    fn of_a_case(name: &str) -> Name {
        Name::Written(vec![name.to_owned(), format!("Is{name}")])
    }
}

/// Whether F# has a way to use something of this name without writing the name: an
/// operator, even if it's declared as `op_Addition`, an active pattern, or what a
/// literal such as `5Q` calls.
fn is_written_otherwise(name: &str) -> bool {
    name.starts_with("op_")
        || name.contains('|')
        || !name.contains(char::is_alphanumeric)
        || [
            "FromZero",
            "FromOne",
            "FromInt32",
            "FromInt64",
            "FromString",
        ]
        .contains(&name)
}

/// The places in the project's own files that the list has, with the declaration.
pub(crate) type Listed = HashMap<PathBuf, Vec<TextRange>>;

/// Something that may use a symbol, for all we can tell.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Gap {
    /// A project, a file or a folder.
    pub place: PathBuf,
    pub reason: Reason,
}

/// Why we can't rule something out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reason {
    /// It writes the name at these places, a file and a line each, and we don't
    /// check what the name means there.
    WritesName(Vec<(PathBuf, usize)>),
    /// It may reach the symbol, and a use needn't have the name.
    MayReach,
    /// We don't know which files it compiles.
    FilesUnknown,
    /// This file has a target that may add files to it.
    ChangesFiles(PathBuf),
    /// This file gives it an assembly attribute that may name the symbol.
    Attribute(PathBuf),
    /// This file of it, or this folder, can't be read.
    Unreadable(PathBuf),
}

impl Gap {
    /// One line on this gap, for the user.
    pub(crate) fn explain(&self) -> String {
        /// The most places that a line names.
        const PLACES: usize = 5;
        let place = self.place.display();
        match &self.reason {
            Reason::WritesName(places) => {
                let mut shown: Vec<String> = places
                    .iter()
                    .take(PLACES)
                    .map(|(file, line)| format!("{}:{line}", file.display()))
                    .collect();
                if let Some(rest @ 1..) = places.len().checked_sub(PLACES) {
                    shown.push(format!("{rest} more"));
                }
                format!(
                    "{place} has the name, and I don't check what it means there: {}",
                    shown.join(", ")
                )
            }
            Reason::MayReach => {
                format!("{place} may use it, and needn't write its name to do so")
            }
            Reason::FilesUnknown => {
                format!("I can't tell which files {place} compiles. Restoring it may help")
            }
            Reason::ChangesFiles(by) => {
                format!("{} may add files to {place} while it's built", by.display())
            }
            Reason::Attribute(by) => format!(
                "{} gives {place} an assembly attribute that may name it",
                by.display()
            ),
            Reason::Unreadable(file) => format!("{} can't be read", file.display()),
        }
    }
}

/// Everything under `folders` that may use `symbol` besides the places in
/// `listed`.
pub(crate) fn gaps(
    workspace: &mut Workspace,
    docs: &Vfs,
    folders: &[PathBuf],
    symbol: &Symbol<'_>,
    listed: &Listed,
    watch: &Watch,
) -> Result<Vec<Gap>, Superseded> {
    if folders.is_empty() {
        return Ok(Vec::new());
    }
    let mut texts = Texts {
        docs,
        words: match &symbol.name {
            Name::Written(words) => words,
            Name::Unwritten => &[],
        },
        names: RealNames::default(),
        listed: HashMap::new(),
        seen: HashMap::new(),
    };
    for (file, ranges) in listed {
        let key = texts.names.key(file);
        texts.listed.entry(key).or_default().extend(ranges);
    }
    for ranges in texts.listed.values_mut() {
        ranges.sort_unstable_by_key(|range| range.start());
    }
    let is_in_file = matches!(symbol.scope, Scope::File | Scope::FileAndCSharp);
    // Every build of the file finds the same uses of a local, unless `#if`
    // has it compile something else.
    if is_in_file
        && let Some(file) = symbol.declared_in
        && let Some(text) = docs.text_of(file)
        && (!text.contains("#if")
            || (matches!(symbol.name, Name::Written(_)) && texts.writes(file, &text).is_empty()))
    {
        if symbol.scope == Scope::File {
            return Ok(Vec::new());
        }
        let found = find_projects(folders, watch)?;
        return loose_files(&found, symbol, &mut texts, watch);
    }

    let maps = ProjectMaps::build(workspace, folders, watch)?;
    let mut gaps: Vec<Gap> = maps
        .found()
        .unread
        .iter()
        .map(|folder| Gap {
            place: folder.clone(),
            reason: Reason::Unreadable(folder.clone()),
        })
        .collect();
    let compilers = symbol.declared_in.map(|file| maps.compile(file));
    let mut installed = Installed::default();
    let mut routes = None;
    for project in maps.others(symbol.project) {
        watch.check()?;
        let is_compiler = || {
            compilers.as_ref().is_some_and(|compilers| {
                let unsure = compilers.unsure.iter().map(|(project, _)| project);
                let mut may = compilers.certain.iter().chain(unsure);
                may.any(|compiler| *compiler == project.path)
            })
        };
        let reason = if is_in_file {
            match (&project.files, &symbol.name, symbol.declared_in) {
                _ if !is_compiler() => continue,
                (None, ..) => Reason::FilesUnknown,
                (Some(_), Name::Written(_), Some(file)) => {
                    Reason::WritesName(texts.places(file).unwrap_or_default())
                }
                _ => Reason::MayReach,
            }
        } else if let Err(reason) = by_name(project, symbol, &mut texts, &mut installed) {
            let is_ruled_out = if symbol.scope == Scope::Compilers {
                !is_compiler()
            } else {
                routes
                    .get_or_insert_with(|| Routes::new(&maps, symbol, &mut installed))
                    .rule_out(project)
            };
            if is_ruled_out {
                continue;
            }
            reason
        } else {
            continue;
        };
        gaps.push(Gap {
            place: project.path.clone(),
            reason,
        });
    }
    gaps.extend(loose_files(maps.found(), symbol, &mut texts, watch)?);
    Ok(gaps)
}

/// Whether nothing that `project` compiles writes the symbol's name.
fn by_name(
    project: &Known,
    symbol: &Symbol<'_>,
    texts: &mut Texts<'_>,
    installed: &mut Installed,
) -> Result<(), Reason> {
    if matches!(symbol.name, Name::Unwritten) {
        return Err(Reason::MayReach);
    }
    let Some(files) = &project.files else {
        return Err(Reason::FilesUnknown);
    };
    let mut places = Vec::new();
    for file in files {
        places.extend(
            texts
                .places(file)
                .ok_or_else(|| Reason::Unreadable(file.clone()))?,
        );
    }
    if !places.is_empty() {
        return Err(Reason::WritesName(places));
    }
    // A package's targets aren't covered.
    if let Some(by) = (project.facts.change_files.iter()).find(|file| !installed.hold(file)) {
        return Err(Reason::ChangesFiles(by.clone()));
    }
    for by in &project.facts.attributes {
        if installed.hold(by) {
            continue;
        }
        let Ok(text) = Unobserved::WorkspaceSweep.read_to_string(by) else {
            return Err(Reason::Unreadable(by.clone()));
        };
        // What the attribute says may come from a property or another item, and a
        // task may make it.
        const ELEMENT: &str = "<AssemblyAttribute";
        let may_expand = text
            .split(ELEMENT)
            .skip(1)
            .filter_map(|rest| rest.split("</ItemGroup").next())
            .any(|item| item.contains(['$', '@', '%', '&']));
        let elements = text.matches(ELEMENT).count() + text.matches("</AssemblyAttribute").count();
        let is_made = text.matches("AssemblyAttribute").count() > elements;
        if may_expand || is_made || !occurrences(&text, texts.words).is_empty() {
            return Err(Reason::Attribute(by.clone()));
        }
    }
    Ok(())
}

/// What can lead a project to a symbol, whatever the project writes.
struct Routes<'a> {
    /// Each project that may have to do with the one that declares the symbol.
    involved: HashMap<&'a Path, &'a Path>,
    /// The DLLs in which the symbol is, or `None` if we don't know.
    dlls: Option<Vec<String>>,
}

impl<'a> Routes<'a> {
    fn new(maps: &'a ProjectMaps, symbol: &Symbol<'_>, installed: &mut Installed) -> Routes<'a> {
        let Some(file) = symbol.declared_in else {
            return Routes {
                involved: HashMap::new(),
                dlls: None,
            };
        };
        let involved = maps.involved(symbol.project, file, |project| {
            let mut items = project.facts.other_references.iter();
            items.any(|file| !installed.hold(file))
        });
        let mut dlls = Some(Vec::new());
        for project in maps.declaring(symbol.project, file) {
            dlls = dlls
                .zip(project.facts.outputs.as_ref())
                .map(|(mut dlls, more)| {
                    dlls.extend(more.iter().map(|name| format!("{name}.dll")));
                    dlls
                });
        }
        Routes { involved, dlls }
    }

    /// Whether `project` is certain not to reach the symbol.
    fn rule_out(&self, project: &Known) -> bool {
        !self.involved.contains_key(project.path.as_path())
            && self.dlls.as_ref().is_some_and(|dlls| {
                // No project that we know of compiles the file that declares it.
                dlls.is_empty() || packages_have_none_of(&project.path, dlls)
            })
    }
}

/// Whether the packages that `project` was last restored with, over all its
/// frameworks, are known and hold none of `dlls`.
fn packages_have_none_of(project: &Path, dlls: &[String]) -> bool {
    let assets = project.with_file_name("obj").join("project.assets.json");
    let Ok(text) = Unobserved::WorkspaceSweep.read(&assets) else {
        return false;
    };
    let Ok(assets) = serde_json::from_slice::<serde_json::Value>(&text) else {
        return false;
    };
    let Some(libraries) = assets.get("libraries").and_then(|l| l.as_object()) else {
        return false;
    };
    libraries.values().all(|library| {
        let is_project = library.get("type").is_some_and(|t| t == "project");
        let files = library.get("files").and_then(|files| files.as_array());
        is_project
            || files.is_some_and(|files| {
                files.iter().all(|file| {
                    let name = file.as_str().and_then(|file| file.rsplit('/').next());
                    name.is_some_and(|name| !dlls.iter().any(|dll| dll.eq_ignore_ascii_case(name)))
                })
            })
    })
}

/// The files that may use the symbol and that we know of no F# project for.
fn loose_files(
    found: &FoundProjects,
    symbol: &Symbol<'_>,
    texts: &mut Texts<'_>,
    watch: &Watch,
) -> Result<Vec<Gap>, Superseded> {
    let mut gaps = Vec::new();
    if symbol.scope == Scope::File {
        return Ok(gaps);
    }
    let compiled = symbol.declared_in.map_or(Some(Vec::new()), |file| {
        texts.text(file).and_then(|text| compiled_names(&text))
    });
    let mut loads = false;
    for file in &found.sources {
        watch.check()?;
        let language = Language::of(file);
        if language == Language::FSharp
            || (language == Language::Script && symbol.scope != Scope::Anything)
        {
            continue;
        }
        let gap = |reason| Gap {
            place: file.clone(),
            reason,
        };
        let Some(text) = texts.text(file) else {
            gaps.push(gap(Reason::Unreadable(file.clone())));
            continue;
        };
        loads |= language == Language::Script && text.contains("#load");
        let may = match (&symbol.name, language, &compiled) {
            // A script reaches nothing by itself.
            (Name::Unwritten, Language::Script, _) => text.contains("#r") || text.contains("#load"),
            (Name::Unwritten, ..) | (_, Language::CSharp | Language::VisualBasic, None) => true,
            _ => false,
        };
        if may {
            gaps.push(gap(Reason::MayReach));
            continue;
        }
        let Name::Written(words) = &symbol.name else {
            continue;
        };
        let words = words.iter().chain(compiled.iter().flatten());
        let found = match language {
            Language::FSharp | Language::Script => {
                let places = texts.writes(file, &text);
                if !places.is_empty() {
                    gaps.push(gap(Reason::WritesName(places)));
                }
                continue;
            }
            // A compiler gives a symbol other names, such as `NewCircle`.
            Language::CSharp => anywhere(&text, words.cloned()),
            // This one ignores case.
            Language::VisualBasic => {
                anywhere(&text.to_lowercase(), words.map(|word| word.to_lowercase()))
            }
        };
        if !found.is_empty() {
            gaps.push(gap(Reason::WritesName(lines(file, &text, found))));
        }
    }
    // A script may load any of these, and reference the symbol's DLL for it.
    if loads && matches!(symbol.name, Name::Written(_)) {
        let sources = found.sources.iter();
        for file in sources.filter(|file| Language::of(file) == Language::FSharp) {
            watch.check()?;
            let reason = match texts.places(file) {
                None => Reason::Unreadable(file.clone()),
                Some(places) if places.is_empty() => continue,
                Some(places) => Reason::WritesName(places),
            };
            gaps.push(Gap {
                place: file.clone(),
                reason,
            });
        }
    }
    Ok(gaps)
}

/// What a source file is written in, by its name.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Language {
    FSharp,
    Script,
    /// Razor too.
    CSharp,
    VisualBasic,
}

impl Language {
    fn of(file: &Path) -> Language {
        let extension = file.extension().unwrap_or_default().to_ascii_lowercase();
        match extension.to_str() {
            Some("fs" | "fsi") => Language::FSharp,
            Some("fsx" | "fsscript") => Language::Script,
            Some("vb" | "vbhtml") => Language::VisualBasic,
            _ => Language::CSharp,
        }
    }
}

/// The names that the attributes in `text`, an F# source, give to symbols for other
/// languages, or `None` if one isn't written out.
fn compiled_names(text: &str) -> Option<Vec<String>> {
    text.split("CompiledName")
        .skip(1)
        .map(|rest| {
            let rest = rest.strip_prefix("Attribute").unwrap_or(rest);
            let argument = rest.trim_start().strip_prefix('(')?.trim_start();
            let (name, _) = argument.strip_prefix('"')?.split_once('"')?;
            Some(name.to_owned())
        })
        .collect()
}

/// Where `text` has one of `words`, as a word or a part of one, in order.
fn anywhere(text: &str, words: impl Iterator<Item = String>) -> Vec<usize> {
    let mut found: Vec<usize> = words
        .flat_map(|word| {
            let places = text.match_indices(word.as_str());
            places.map(|(at, _)| at).collect::<Vec<_>>()
        })
        .collect();
    found.sort_unstable();
    found
}

/// The texts of files, and where they have the symbol's name.
struct Texts<'a> {
    docs: &'a Vfs,
    words: &'a [String],
    names: RealNames,
    /// [`Listed`], by where each file really is.
    listed: HashMap<PathKey, Vec<TextRange>>,
    seen: HashMap<PathBuf, Option<Vec<(PathBuf, usize)>>>,
}

impl Texts<'_> {
    fn text(&self, file: &Path) -> Option<Arc<str>> {
        self.docs.text_of(file)
    }

    /// The lines of `file` that have the name, apart from the places that the list
    /// has, or `None` if the file can't be read.
    fn places(&mut self, file: &Path) -> Option<Vec<(PathBuf, usize)>> {
        if let Some(places) = self.seen.get(file) {
            return places.clone();
        }
        let places = self.text(file).map(|text| self.writes(file, &text));
        self.seen.insert(file.to_owned(), places.clone());
        places
    }

    /// [`Self::places`] of a file with this text.
    fn writes(&mut self, file: &Path, text: &str) -> Vec<(PathBuf, usize)> {
        let found = occurrences(text, self.words);
        if found.is_empty() {
            return Vec::new();
        }
        let listed = self.listed.get(&self.names.key(file));
        let is_listed = |at: usize| {
            listed.is_some_and(|ranges| {
                let after = ranges.partition_point(|range| usize::from(range.start()) <= at);
                after > 0 && at < usize::from(ranges[after - 1].end())
            })
        };
        let rest = found.into_iter().filter(|at| !is_listed(*at)).collect();
        lines(file, text, rest)
    }
}

/// Where `text` has one of `words` as a word of F#'s, in order.
fn occurrences(text: &str, words: &[String]) -> Vec<usize> {
    let goes_on = |c: char| c.is_alphanumeric() || c == '_';
    let mut found: Vec<usize> = words
        .iter()
        .flat_map(|word| text.match_indices(word.as_str()))
        .filter(|(at, word)| {
            let before = text[..*at].chars().next_back();
            let after = text[at + word.len()..].chars().next();
            let (first, last) = (word.chars().next(), word.chars().next_back());
            // A word that starts or ends with anything else is in backticks.
            let joined_before = first.is_some_and(goes_on) && before.is_some_and(goes_on);
            let joined_after =
                last.is_some_and(goes_on) && after.is_some_and(|c| goes_on(c) || c == '\'');
            !joined_before && !joined_after
        })
        .map(|(at, _)| at)
        .collect();
    found.sort_unstable();
    found.dedup();
    found
}

/// The lines, from 1, of the bytes `places` of `text`, which are in order. Each is
/// there once.
fn lines(file: &Path, text: &str, places: Vec<usize>) -> Vec<(PathBuf, usize)> {
    let (mut line, mut read) = (1, 0);
    let mut lines: Vec<usize> = places
        .into_iter()
        .map(|at| {
            line += text.as_bytes()[read..at]
                .iter()
                .filter(|b| **b == b'\n')
                .count();
            read = at;
            line
        })
        .collect();
    lines.dedup();
    lines
        .into_iter()
        .map(|line| (file.to_owned(), line))
        .collect()
}

/// Which files are a package's or the .NET SDK's own, asked once for each folder.
/// What the SDK's do is the same for every project, and is accounted for. It can
/// still seem to be the project's, where its `Sdk` is a package that brings in the
/// real one.
#[derive(Default)]
struct Installed {
    folders: HashMap<PathBuf, bool>,
}

impl Installed {
    fn hold(&mut self, file: &Path) -> bool {
        let Some(folder) = file.parent() else {
            return false;
        };
        if let Some(known) = self.folders.get(folder) {
            return *known;
        }
        let has = |name: &str| Unobserved::WorkspaceSweep.is_file(folder.join(name));
        // NuGet leaves the first of these at the top of each package's folder. The
        // others are at the top of an SDK's.
        let holds = has(".nupkg.metadata")
            || (has("MSBuild.dll") && has("dotnet.dll"))
            || self.hold(folder);
        self.folders.insert(folder.to_owned(), holds);
        holds
    }
}
