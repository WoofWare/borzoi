//! Whether another project of the solution may have a use of a symbol.
//!
//! Find-references searches the cursor's project, or the cursor's file where we know
//! of no project for it. The list that it then gives promises this: **no other project
//! in the solution has a use.** (`solution.rs` says which solution.) That's a
//! promise on the files that those projects compile, and not on what reaches what. There
//! are three ways to be sure (`Proof`), and each kind of symbol has one:
//!
//! - **It can't leave its file.** Nothing outside can name what's inside an
//!   expression, for instance.
//! - **Its name is written nowhere else.** This holds for the kinds whose every use
//!   has the name, in F#. A record type isn't among them: F# counts `{ r with A = 1 }`
//!   as a use of it.
//! - **There's no other project.** This is the only one for a kind that F# can use
//!   without its name, and for all that a DLL declares.
//!
//! What stands in the way is a [`Gap`]. An F# project's files are the `Compile` items of
//! its evaluation, for each framework that it targets. A C# project's are all that are
//! below its folder, since .NET compiles those by itself, and the items that it writes.
//! If we aren't sure of the items, or a build may compile more, that's a gap. A kind of symbol that turns out to have
//! another way to be used belongs with the last of the three.
//! `references_other_files_diff` holds this to F#.
//!
//! What the promise leaves out:
//!
//! - scripts, and projects that no solution in question lists;
//! - files that a package's targets add during a build, and what a source generator
//!   writes;
//! - a build that's made to hide what it compiles, as by a source file in `OtherFlags`;
//! - files of other kinds, such as XAML, and names in strings.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use borzoi_cst::syntax::{
    AstNode, Expr, SyntaxKind, SyntaxNode, SyntaxToken, TextRange, TypeDefn, TypeDefnRepr,
};
use borzoi_msbuild::{ItemKind, ParsedProject, PropertyRead, ResolvedItem};
use borzoi_sema::{AssemblyEnv, Def, DefKind};

use crate::inbox::{Superseded, Watch};
use crate::observed::Unobserved;
use crate::paths::PathKey;
use crate::solution::{self, Texts, has_extension, real_key};
use crate::vfs::Vfs;
use crate::workspace::{Workspace, source_files};

/// How we can be sure that no other file has a use of a symbol.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Proof {
    /// F# has no way to name it outside its file.
    InFile {
        /// How its uses there are written, unless they can be without a name.
        words: Option<Vec<String>>,
        /// Whether C# may name it all the same.
        csharp: bool,
    },
    /// Every use has one of these words.
    NameNowhere { words: Vec<String> },
    /// A use needn't have a name that we know.
    NothingElse,
}

/// Which of the three a list rests on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ListedBecause {
    StaysInFile,
    NameIsNowhere,
    NothingElseIsThere,
}

impl ListedBecause {
    /// Its name in a trace.
    pub(crate) fn id(self) -> &'static str {
        match self {
            ListedBecause::StaysInFile => "stays-in-file",
            ListedBecause::NameIsNowhere => "name-is-nowhere",
            ListedBecause::NothingElseIsThere => "nothing-else-is-there",
        }
    }
}

impl Proof {
    pub(crate) fn because(&self) -> ListedBecause {
        match self {
            Proof::InFile { .. } => ListedBecause::StaysInFile,
            Proof::NameNowhere { .. } => ListedBecause::NameIsNowhere,
            Proof::NothingElse => ListedBecause::NothingElseIsThere,
        }
    }

    /// For what the searched files declare as `def` at `range` of a tree.
    pub(crate) fn of(
        (root, range, def): (&SyntaxNode, TextRange, &Def),
        env: &AssemblyEnv,
    ) -> Proof {
        let spelling = def.spelling(env);
        let words = words_of(def.kind, without_quotes(&spelling));
        match reach(root, range, def.kind) {
            Reach::File => Proof::InFile {
                words,
                csharp: false,
            },
            Reach::FileAndCSharp => Proof::InFile {
                words,
                csharp: true,
            },
            Reach::Anywhere => match (def.kind, words) {
                (DefKind::Type, _) if may_be_record(root, range) => Proof::NothingElse,
                (
                    DefKind::Value { .. }
                    | DefKind::PatternLocal
                    | DefKind::Type
                    | DefKind::UnionCase,
                    Some(words),
                ) => Proof::NameNowhere { words },
                _ => Proof::NothingElse,
            },
        }
    }
}

fn without_quotes(name: &str) -> &str {
    let quoted = name.strip_prefix("``").and_then(|s| s.strip_suffix("``"));
    quoted.unwrap_or(name)
}

/// Whether the type that's declared at `range` is a record, or is one in another build.
fn may_be_record(root: &SyntaxNode, range: TextRange) -> bool {
    let token = root.token_at_offset(range.start()).right_biased();
    let defn = token.and_then(|token| token.parent_ancestors().find_map(TypeDefn::cast));
    defn.is_none_or(|defn| {
        matches!(defn.repr(), Some(TypeDefnRepr::Record(_)))
            || has_if(&defn.syntax().text().to_string())
    })
}

/// The words of which F# writes one wherever it uses this, or `None` if it needn't.
fn words_of(kind: DefKind, name: &str) -> Option<Vec<String>> {
    if kind == DefKind::TypeParam {
        return Some(vec![name.trim_start_matches(['\'', '^']).to_owned()]);
    }
    // An operator, even one that's declared as `op_Addition`; an active pattern; and
    // what a literal such as `5Q` calls.
    let is_written_otherwise = name.starts_with("op_")
        || name.contains('|')
        || !name.contains(char::is_alphanumeric)
        || [
            "FromZero",
            "FromOne",
            "FromInt32",
            "FromInt64",
            "FromString",
        ]
        .contains(&name);
    if is_written_otherwise {
        return None;
    }
    let mut words = vec![name.to_owned()];
    match kind {
        DefKind::Value { .. } | DefKind::Parameter | DefKind::PatternLocal => {}
        DefKind::Type => {
            let attribute = name.strip_suffix("Attribute");
            words.extend(attribute.filter(|rest| !rest.is_empty()).map(str::to_owned));
        }
        // F# gives each case a property that says whether a value is of it.
        DefKind::UnionCase => words.push(format!("Is{name}")),
        DefKind::ExceptionCase
        | DefKind::ActivePattern
        | DefKind::ActivePatternCase
        | DefKind::EnumCase
        | DefKind::Member
        | DefKind::TypeParam => return None,
    }
    Some(words)
}

/// From where a symbol can be named.
enum Reach {
    File,
    FileAndCSharp,
    Anywhere,
}

/// From where what's declared at `range` can be named. C# sees a function's parameter
/// by its name, also if it's a lambda's that the function is made of, and it sees what
/// is private to a class or a module if the library lets it see what's internal.
fn reach(root: &SyntaxNode, range: TextRange, kind: DefKind) -> Reach {
    if kind == DefKind::TypeParam {
        return Reach::File;
    }
    let Some(token) = root.token_at_offset(range.start()).right_biased() else {
        return Reach::Anywhere;
    };
    for node in token.parent_ancestors() {
        match node.kind() {
            kind if Expr::can_cast(kind) => {
                // What's in a lambda's body is in another expression first.
                return match Expr::cast(node) {
                    Some(Expr::Fun(_) | Expr::MatchLambda(_)) => Reach::FileAndCSharp,
                    _ => Reach::File,
                };
            }
            SyntaxKind::MEMBER_LET_BINDINGS => return Reach::FileAndCSharp,
            SyntaxKind::LET_DECL if kind == DefKind::Parameter => return Reach::FileAndCSharp,
            // A module's `private` is private to the module, which is in one file.
            SyntaxKind::LET_DECL if is_private(&token) => return Reach::FileAndCSharp,
            SyntaxKind::LET_DECL | SyntaxKind::MEMBER_DEFN => return Reach::Anywhere,
            _ => {}
        }
    }
    Reach::Anywhere
}

/// Whether the word before `token` is `private`.
fn is_private(token: &SyntaxToken) -> bool {
    let mut before = token.prev_token();
    while let Some(trivia) = before.as_ref().filter(|token| token.kind().is_trivia()) {
        before = trivia.prev_token();
    }
    before.is_some_and(|token| token.text() == "private")
}

/// A file or a folder for which we can't be sure that it has no use of a symbol.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Gap {
    pub place: PathBuf,
    pub reason: Reason,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reason {
    /// It has the name on these lines, and we don't check what that means there.
    HasTheName(Vec<usize>),
    /// A use needn't have the name, or not one that we know.
    MayUse,
    /// It's another project, which may compile the searched files in another way.
    OtherProject,
    /// It's a searched file that has an `#if`, and another build may have more in it.
    HasIf,
    /// It's a project of neither F# nor C#, and we don't look into those.
    OtherLanguage,
    /// No solution in question lists this project, or we know of no project for the file.
    NoSolution,
    /// We can't be sure of the files that this project compiles.
    UnsureOfFiles,
    /// It gives something another name for C#, or lets C# use it without one, as
    /// `new T { 1 }` uses an extension method `Add`. We don't check what.
    OtherNamesForCSharp,
    /// It may have a build compile more than the project's `Compile` items.
    AddsFiles,
    /// It can't be read, or isn't text.
    Unreadable,
}

impl Reason {
    /// The same for a program to read.
    pub fn id(&self) -> &'static str {
        match self {
            Reason::HasTheName(_) => "has-the-name",
            Reason::MayUse => "may-use",
            Reason::OtherProject => "other-project",
            Reason::HasIf => "has-if",
            Reason::OtherLanguage => "other-language",
            Reason::NoSolution => "no-solution",
            Reason::UnsureOfFiles => "unsure-of-files",
            Reason::OtherNamesForCSharp => "other-names-for-csharp",
            Reason::AddsFiles => "adds-files",
            Reason::Unreadable => "unreadable",
        }
    }

    /// The lines that it's about, if it's about some.
    pub fn lines(&self) -> &[usize] {
        match self {
            Reason::HasTheName(lines) => lines,
            _ => &[],
        }
    }
}

impl Gap {
    /// One line on this gap, for the user.
    pub(crate) fn explain(&self) -> String {
        /// The most lines that it names.
        const LINES: usize = 5;
        let place = self.place.display();
        match &self.reason {
            Reason::HasTheName(lines) => {
                let shown = lines.iter().take(LINES).map(usize::to_string);
                let mut shown: Vec<String> = shown.collect();
                if let Some(rest @ 1..) = lines.len().checked_sub(LINES) {
                    shown.push(format!("and {rest} more"));
                }
                let line = if lines.len() == 1 { "line" } else { "lines" };
                format!("{place} has the name, on {line} {}", shown.join(", "))
            }
            Reason::MayUse => format!("{place} may use it without its name"),
            Reason::OtherProject => format!("{place} may use it without its name"),
            Reason::HasIf => format!("{place} has an `#if`, and another build may have more in it"),
            Reason::OtherLanguage => format!("{place} isn't F# or C#, and I don't search it"),
            Reason::NoSolution => format!(
                "{place} is in no solution that I found, so I don't know what else may use it. \
                 The initialization option `solution` can name one"
            ),
            Reason::UnsureOfFiles => format!("{place} may compile files that I don't know of"),
            Reason::OtherNamesForCSharp => format!(
                "{place} has a CompiledName or an Extension, so C# may use it without its name"
            ),
            Reason::AddsFiles => format!("{place} may add files while it's built"),
            Reason::Unreadable => format!("{place} can't be read"),
        }
    }
}

/// The files that find-references searched.
pub(crate) struct Searched<'a> {
    pub(crate) paths: &'a [PathBuf],
    pub(crate) texts: &'a [Arc<str>],
    pub(crate) roots: &'a [&'a SyntaxNode],
    /// The places that are the symbol's: an index into the others, and a range.
    pub(crate) places: &'a [(usize, TextRange)],
    /// The project that compiles them, if we know of one.
    pub(crate) project: Option<&'a Path>,
}

/// Where to look for other projects.
pub(crate) struct Scope<'a> {
    pub(crate) docs: &'a Vfs,
    pub(crate) workspace: &'a mut Workspace,
    /// What the client opened.
    pub(crate) folders: &'a [PathBuf],
    /// The solution that the host names.
    pub(crate) solution: Option<&'a Path>,
}

/// Everything in the solution that stands in the way of `proof`.
pub(crate) fn gaps(
    scope: Scope<'_>,
    proof: &Proof,
    searched: &Searched<'_>,
    declared_in: Option<(usize, TextRange)>,
    watch: &Watch,
) -> Result<Vec<Gap>, Superseded> {
    let mut gaps = Vec::new();
    // Another build of the file finds the same there, unless an `#if` changes it.
    if let (Proof::InFile { words, .. }, Some((file, _))) = (proof, declared_in)
        && has_if(&searched.texts[file])
    {
        let is_settled = words
            .as_ref()
            .is_some_and(|words| searched.unlisted(file, words, declared_in).is_empty());
        if !is_settled {
            gaps.push(Gap {
                place: searched.paths[file].clone(),
                reason: Reason::HasIf,
            });
        }
    }
    if matches!(proof, Proof::InFile { csharp: false, .. }) {
        return Ok(gaps);
    }

    let texts = Texts::new(scope.docs);
    let files = Files::of(scope, &texts, searched, watch)?;
    let own: HashMap<PathKey, usize> = (searched.paths.iter().enumerate())
        .map(|(index, path)| (real_key(path), index))
        .collect();
    let mut look = Look {
        texts: &texts,
        searched,
        own: &own,
        files: &files,
        gaps,
        watch,
    };
    look.gaps.extend(files.csharp_gaps.iter().cloned());
    if !matches!(proof, Proof::InFile { .. }) {
        look.gaps.extend(files.gaps.iter().cloned());
    }
    match proof {
        Proof::InFile { words, .. } => look.at_csharp(words.as_deref())?,
        Proof::NameNowhere { words } => {
            for file in &files.fsharp {
                watch.check()?;
                let lines = match own.get(&file.key) {
                    Some(index) => {
                        let is_shared = files.shared.contains(&file.key);
                        let text = &searched.texts[*index];
                        if !is_shared && !has_if(text) {
                            continue;
                        }
                        lines(text, &searched.unlisted(*index, words, declared_in))
                    }
                    None => match look.text(file) {
                        Some(text) => lines(&text, &occurrences(&text, words)),
                        None => continue,
                    },
                };
                if !lines.is_empty() {
                    look.add(file, Reason::HasTheName(lines));
                }
            }
            look.at_csharp(Some(words))?;
        }
        Proof::NothingElse => {
            for project in &files.others {
                look.gaps.push(Gap {
                    place: project.clone(),
                    reason: Reason::OtherProject,
                });
            }
            for file in &files.fsharp {
                match own.get(&file.key) {
                    Some(index) if has_if(&searched.texts[*index]) => {
                        look.add(file, Reason::HasIf);
                    }
                    Some(_) => {}
                    // The project has it for another framework.
                    None if !files.shared.contains(&file.key) => look.add(file, Reason::MayUse),
                    None => {}
                }
            }
        }
    }
    let mut gaps = look.gaps;
    gaps.sort_by(|a, b| (&a.place, a.reason.id()).cmp(&(&b.place, b.reason.id())));
    gaps.dedup();
    Ok(gaps)
}

impl Searched<'_> {
    /// Where the file at `index` has one of `words` and no use that we found. Where it
    /// has no `#if`, every build reads its comments as comments, so those don't count.
    fn unlisted(
        &self,
        index: usize,
        words: &[String],
        declared_in: Option<(usize, TextRange)>,
    ) -> Vec<usize> {
        let text = &self.texts[index];
        let mut listed: Vec<TextRange> = (self.places.iter().chain(&declared_in))
            .filter(|(file, _)| *file == index)
            .map(|(_, range)| *range)
            .collect();
        listed.sort_unstable_by_key(|range| range.start());
        let is_listed = |at: usize| {
            let after = listed.partition_point(|range| usize::from(range.start()) <= at);
            after > 0 && at < usize::from(listed[after - 1].end())
        };
        let comments_count = has_if(text);
        let is_comment = |at: usize| {
            let at = u32::try_from(at).expect("a source is under 4 GB").into();
            let token = self.roots[index].token_at_offset(at).right_biased();
            token.is_some_and(|token| token.kind().is_trivia())
        };
        let mut found = occurrences(text, words);
        found.retain(|at| !is_listed(*at) && (comments_count || !is_comment(*at)));
        found
    }
}

/// The gaps that are found as the files are looked at.
struct Look<'a> {
    texts: &'a Texts<'a>,
    searched: &'a Searched<'a>,
    /// Where each searched file is in [`Searched`].
    own: &'a HashMap<PathKey, usize>,
    files: &'a Files,
    gaps: Vec<Gap>,
    watch: &'a Watch,
}

impl Look<'_> {
    fn add(&mut self, file: &Source, reason: Reason) {
        self.gaps.push(Gap {
            place: file.path.clone(),
            reason,
        });
    }

    /// The text of `file`. If there's none, that's a gap.
    fn text(&mut self, file: &Source) -> Option<Arc<str>> {
        let text = self.texts.of(&file.path);
        if text.is_none() {
            self.add(file, Reason::Unreadable);
        }
        text
    }

    /// The files of C# that may use something of which every use has
    /// one of `words`, or something that we don't know how C# would name.
    fn at_csharp(&mut self, words: Option<&[String]>) -> Result<(), Superseded> {
        let files = self.files;
        if files.csharp.is_empty() {
            return Ok(());
        }
        let attributes = [
            "CompiledName",
            "CompiledNameAttribute",
            "Extension",
            "ExtensionAttribute",
        ]
        .map(str::to_owned);
        // The cursor's file may be in no project.
        for (path, text) in self.searched.paths.iter().zip(self.searched.texts) {
            if !occurrences(text, &attributes).is_empty() {
                self.gaps.push(Gap {
                    place: path.clone(),
                    reason: Reason::OtherNamesForCSharp,
                });
            }
        }
        for file in &files.fsharp {
            self.watch.check()?;
            if self.own.contains_key(&file.key) {
                continue;
            }
            let text = self.text(file);
            if text.is_some_and(|text| !occurrences(&text, &attributes).is_empty()) {
                self.add(file, Reason::OtherNamesForCSharp);
            }
        }
        // C# has no way to write a name with a space in it, for instance. (A backtick can
        // be before the number of a type's parameters, and a dot between two names.)
        let is_writable = |word: &String| {
            let mut ascii = word.chars().filter(char::is_ascii);
            ascii.all(|c| c.is_ascii_alphanumeric() || ['_', '`', '.'].contains(&c))
        };
        if words.is_some_and(|words| !words.iter().all(is_writable)) {
            return Ok(());
        }
        let is_plain = |word: &String| word.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
        let words = words.filter(|words| words.iter().all(is_plain));
        for file in &files.csharp {
            self.watch.check()?;
            let Some(text) = self.text(file) else {
                continue;
            };
            let Some(words) = words else {
                self.add(file, Reason::MayUse);
                continue;
            };
            // A compiler gives a symbol other names, such as `NewCircle`.
            let plain = in_plain_letters(&text);
            let found = lines(&plain, &anywhere(&plain, words));
            if !found.is_empty() {
                self.add(file, Reason::HasTheName(found));
            }
        }
        Ok(())
    }
}

/// What the solution's projects compile.
#[derive(Default)]
struct Files {
    fsharp: Vec<Source>,
    /// Razor too.
    csharp: Vec<Source>,
    /// The files that a project besides the cursor's compiles.
    shared: HashSet<PathKey>,
    /// Every project but the cursor's.
    others: Vec<PathBuf>,
    /// What we can't be sure of, and only F# can use the symbol there.
    gaps: Vec<Gap>,
    /// The same, where C# or another language may too.
    csharp_gaps: Vec<Gap>,
}

/// One file, however many projects compile it.
struct Source {
    path: PathBuf,
    /// Where it really is.
    key: PathKey,
}

impl Files {
    fn of(
        scope: Scope<'_>,
        texts: &Texts<'_>,
        searched: &Searched<'_>,
        watch: &Watch,
    ) -> Result<Files, Superseded> {
        let Scope {
            docs: _,
            workspace,
            folders,
            solution,
        } = scope;
        let mut files = Files::default();
        let gap = |place: &Path, reason| Gap {
            place: place.to_owned(),
            reason,
        };
        let listed = solution::listed(texts, solution, searched.project, folders);
        let listed = listed.unwrap_or_else(|| {
            let place = searched.project.unwrap_or(&searched.paths[0]);
            files.gaps.push(gap(place, Reason::NoSolution));
            solution::Listed::default()
        });
        for unread in &listed.unread {
            files.csharp_gaps.push(gap(unread, Reason::Unreadable));
        }
        let own = searched.project.map(Path::to_owned);
        let mut projects = HashSet::new();
        let mut sources = HashSet::new();
        for (index, project) in own.iter().chain(&listed.projects).enumerate() {
            watch.check()?;
            if !projects.insert(real_key(project)) {
                continue;
            }
            let is_own = index == 0 && own.is_some();
            if !is_own {
                files.others.push(project.clone());
            }
            let is_csharp = has_extension(project, "csproj");
            if !is_csharp && !has_extension(project, "fsproj") {
                files.csharp_gaps.push(gap(project, Reason::OtherLanguage));
                continue;
            }
            let mut compiled = Vec::new();
            let mut unsure = Vec::new();
            let every = workspace.every_build(project, &mut |parsed| {
                let items = match is_csharp {
                    true => csharp_items(parsed),
                    false => source_files(parsed),
                };
                match items {
                    Some(items) => compiled.extend(items),
                    None => unsure.push(gap(project, Reason::UnsureOfFiles)),
                }
                let more = may_add_files(texts, parsed, is_csharp);
                unsure.extend(more.iter().map(|place| gap(place, Reason::AddsFiles)));
            });
            if !every {
                let reason = match texts.of(project) {
                    Some(_) => Reason::UnsureOfFiles,
                    None => Reason::Unreadable,
                };
                unsure.push(gap(project, reason));
            }
            if is_csharp {
                let folder = project.parent().unwrap_or(project);
                let (found, unread) = csharp_below(folder);
                compiled.extend(found);
                unsure.extend(unread.iter().map(|folder| gap(folder, Reason::Unreadable)));
                files.csharp_gaps.extend(unsure);
            } else {
                files.gaps.extend(unsure);
            }
            for path in compiled {
                let key = real_key(&path);
                if !is_own {
                    files.shared.insert(key.clone());
                }
                if sources.insert(key.clone()) {
                    let list = match is_csharp {
                        true => &mut files.csharp,
                        false => &mut files.fsharp,
                    };
                    list.push(Source { path, key });
                }
            }
        }
        Ok(files)
    }
}

/// The names of the items that F#'s and C#'s compilers are given, in lower case.
const COMPILE: &[&str] = &["compile", "compilebefore", "compileafter"];

/// The files outside the SDK that write an item with one of these names.
fn writers<'a>(
    parsed: &'a ParsedProject,
    names: &'static [&'static str],
) -> impl Iterator<Item = &'a PathBuf> {
    // The evaluator gives a computed or an escaped name as it's written.
    let is_one = |item: &str| names.contains(&item.trim()) || item.contains(['$', '%']);
    let items = parsed.foreign_definitions.items.iter();
    (items.filter(move |(item, _)| is_one(item))).flat_map(|(_, files)| files.iter())
}

/// The `Compile` items that a C# project writes, and some of those below its folder.
/// `None` if we can't be sure of the first.
fn csharp_items(parsed: &ParsedProject) -> Option<Vec<PathBuf>> {
    // We're seldom sure of what the SDK's own `**/*.cs` leaves out.
    let writes_any = writers(parsed, COMPILE).next().is_some();
    if (parsed.items_uncertain && writes_any)
        || parsed.hidden_content.is_some()
        || parsed.rejection.is_some()
    {
        return None;
    }
    let is_compiled = |item: &&ResolvedItem| item.kind != ItemKind::ProjectReference;
    let items = parsed.items.iter().filter(is_compiled);
    Some(items.map(|item| item.include.clone()).collect())
}

/// The files that may have a build compile more than the project's `Compile` items.
fn may_add_files(texts: &Texts<'_>, parsed: &ParsedProject, is_csharp: bool) -> Vec<PathBuf> {
    let packages = match parsed.property("NuGetPackageRoot") {
        PropertyRead::Value(root) => Some(PathBuf::from(root)),
        _ => None,
    };
    let is_packages = |file: &Path| packages.as_ref().is_some_and(|root| file.starts_with(root));
    let has = |file: &Path, is_it: fn(&str) -> bool| {
        let text = texts.of(file);
        text.is_none_or(|text| is_it(&text.to_ascii_lowercase()))
    };
    // A build makes a source of each of these.
    let mut more: Vec<PathBuf> = writers(parsed, &["assemblyattribute"]).cloned().collect();
    if is_csharp {
        more.extend(writers(parsed, &["using"]).cloned());
        // Those aren't `Compile` items, and can be from anywhere.
        let all = parsed.foreign_definitions.items.values().flatten();
        let has_razor = |text: &str| text.contains(".razor") || text.contains(".cshtml");
        more.extend(
            all.filter(|file| !is_packages(file) && has(file, has_razor))
                .cloned(),
        );
    }
    // What a package's targets add isn't covered.
    let has_target = |text: &str| {
        let mut after = text.split("<target").skip(1);
        after.any(|rest| rest.starts_with(char::is_whitespace))
    };
    more.extend(
        writers(parsed, COMPILE)
            .filter(|file| !is_packages(file) && has(file, has_target))
            .cloned(),
    );
    more.sort();
    more.dedup();
    more
}

/// Every file of C# or Razor in `folder` and below, but for the folders with a dot that
/// .NET passes over too, and the folders that we can't read. It goes into linked folders
/// as .NET does, and into each once.
fn csharp_below(folder: &Path) -> (Vec<PathBuf>, Vec<PathBuf>) {
    let disk = Unobserved::WorkspaceSweep;
    let (mut found, mut unread) = (Vec::new(), Vec::new());
    let mut seen = HashSet::new();
    let mut pending = vec![folder.to_owned()];
    while let Some(folder) = pending.pop() {
        if !seen.insert(real_key(&folder)) {
            continue;
        }
        let Ok(entries) = disk.read_dir(&folder) else {
            unread.push(folder);
            continue;
        };
        for entry in entries {
            let Ok(entry) = entry else {
                unread.push(folder.clone());
                continue;
            };
            let path = entry.path();
            let is_folder = match entry.file_type() {
                Ok(kind) if !kind.is_symlink() => kind.is_dir(),
                _ => disk.metadata(&path).is_ok_and(|target| target.is_dir()),
            };
            let is_source = ["cs", "razor", "cshtml"]
                .iter()
                .any(|name| has_extension(&path, name));
            if is_folder && !entry.file_name().to_string_lossy().starts_with('.') {
                pending.push(path);
            } else if !is_folder && is_source {
                found.push(path);
            }
        }
    }
    (found, unread)
}

/// Whether another build may read `text`, a source of F#'s, in another way.
fn has_if(text: &str) -> bool {
    text.contains("#if")
}

/// Where `text`, a source of F#'s, has one of `words` as a word, in order. Next to
/// anything outside ASCII it counts as one, so as not to need F#'s table of letters.
/// It can be right after bytes, as in `f "abc"Blimit`.
fn occurrences(text: &str, words: &[String]) -> Vec<usize> {
    let goes_on = |c: char| c.is_ascii_alphanumeric() || c == '_';
    let mut found: Vec<usize> = words
        .iter()
        .flat_map(|word| text.match_indices(word.as_str()))
        .filter(|(at, word)| {
            let before = text[..*at].chars().next_back();
            let after = text[at + word.len()..].chars().next();
            // A word that starts or ends with anything else is in backticks.
            let after_bytes = ["\"B", "'B"].iter().any(|end| text[..*at].ends_with(end));
            let joined_before =
                word.starts_with(goes_on) && before.is_some_and(goes_on) && !after_bytes;
            let joined_after =
                word.ends_with(goes_on) && after.is_some_and(|c| goes_on(c) || c == '\'');
            !joined_before && !joined_after
        })
        .map(|(at, _)| at)
        .collect();
    found.sort_unstable();
    found.dedup();
    found
}

/// Where `text` has one of `words`, as a word or a part of one, in order.
fn anywhere(text: &str, words: &[String]) -> Vec<usize> {
    let mut found: Vec<usize> = words
        .iter()
        .flat_map(|word| text.match_indices(word.as_str()).map(|(at, _)| at))
        .collect();
    found.sort_unstable();
    found
}

/// `text`, a source of C#'s, with `\u0041` for `A` read as that, and without anything
/// outside ASCII, since C# ignores some of it in a name. It has the same lines.
fn in_plain_letters(text: &str) -> String {
    let mut plain = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('\\') {
        plain.push_str(&rest[..at]);
        rest = &rest[at + 1..];
        let digits = match rest.as_bytes().first() {
            Some(b'u') => 4,
            Some(b'U') => 8,
            _ => 0,
        };
        let code = rest.get(1..1 + digits).filter(|_| digits > 0);
        let letter = code
            .and_then(|code| u32::from_str_radix(code, 16).ok())
            .and_then(char::from_u32)
            .filter(|letter| !letter.is_ascii_control());
        match letter {
            Some(letter) => {
                plain.push(letter);
                rest = &rest[1 + digits..];
            }
            None => plain.push('\\'),
        }
    }
    plain.push_str(rest);
    plain.retain(|c| c.is_ascii());
    plain
}

/// The lines, from 1, of the bytes `places` of `text`, which are in order. Each is
/// there once. A lone `\r` ends a line too, as it does for a client.
fn lines(text: &str, places: &[usize]) -> Vec<usize> {
    let (mut line, mut read) = (1, 0);
    let mut lines: Vec<usize> = places
        .iter()
        .map(|&at| {
            let between = text[read..at].replace("\r\n", "\n");
            line += between.matches(['\r', '\n']).count();
            read = at;
            line
        })
        .collect();
    lines.dedup();
    lines
}
