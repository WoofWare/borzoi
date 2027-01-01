//! Explain why go-to-definition has no destination. Use [`classify`] for an
//! implementation file and [`classify_signature`] for a signature file. Include the
//! scope of the analysis in the explanation. A name that Borzoi can't find in a
//! single file might be declared in another file in the project.

use borzoi_cst::syntax::{SyntaxKind, SyntaxNode};
use borzoi_cst::syntax::{TextRange, TextSize};
use borzoi_sema::FcsRange as _;
use borzoi_sema::{DeferredReason, InferredFile, Resolution, ResolvedFile};

use super::served_resolution_with_range;
use crate::project_graph::BuildsElsewhere;
use crate::semantic::{
    DeclinedReferences, PerhapsOldBuild, ReferenceShortfall, ReferencesDeclined,
};

/// Why go-to-definition couldn't offer a location at this cursor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnavailableReason {
    /// We can't identify a definition for this name. It might come from an import or
    /// be hidden by something in scope, such as a custom operation in a computation
    /// expression.
    UnboundName,
    /// The cursor is on part of a qualified name such as `B` in `a.B`. We may need
    /// the type of `a` or information from another module or assembly.
    QualifiedAccess,
    /// We can't identify a single type. Another declaration might have the same name,
    /// or we may be unable to follow a type abbreviation or a qualified attribute
    /// name.
    ShadowableType,
    /// A missing or uncertain reference could change which declaration this name
    /// refers to. Use [`DefinitionUnavailable::in_env`] to explain what we know about
    /// the missing references.
    IncompleteAssemblies,
    /// The name before a dot is a library's type without the name after the dot.
    /// FSharp.Core may have the name too, and we read no FSharp.Core for the project.
    NoFsharpCore,
    /// A referenced project has no current DLL in the standard output directory.
    /// Building it may help if it writes output there.
    ReferencesNotBuilt,
    /// The server couldn't resolve the project's references.
    /// [`Analysis::WithoutReferences`] explains why.
    ReferencesUnresolved,
    /// While analysing one file, we found an `open` that might bring another
    /// declaration of this name into scope from a file or assembly we haven't read.
    OpenedOverUnread,
    /// None of the scopes or imports we checked defines this name.
    Unresolved,
    /// The resolver has no record for this identifier. This alone tells us nothing
    /// about whether the code is valid.
    UntrackedName,
}

/// How much of the project Borzoi could consult when looking up the name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Analysis {
    /// We looked up names in the project and its available references.
    Project,
    /// We could check other source files in the project, but we couldn't resolve its
    /// assembly references.
    WithoutReferences(DeclinedReferences),
    /// A referenced project's missing or outdated DLL might explain this failure.
    WithoutBuiltReferences,
    /// We couldn't read a reference, which might explain this failure too. If
    /// `not_built`, so might a referenced project's missing or outdated DLL.
    WithoutReadReferences { not_built: bool },
    /// We checked only this file because we couldn't find a project that compiles it.
    SingleFile,
    /// The project includes this signature file, but the server currently checks
    /// signatures in isolation.
    Signature,
}

/// Why navigation failed and what information was available during the search.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DefinitionUnavailable {
    pub reason: UnavailableReason,
    pub analysis: Analysis,
    /// The builds of referenced projects that we found and didn't read, where
    /// one of them might explain this failure ([`Self::beside`]).
    pub left_out: Vec<PerhapsOldBuild>,
}

impl DefinitionUnavailable {
    /// Adjust the explanation to reflect missing assemblies, unbuilt projects or
    /// analysis of a single file.
    pub fn in_env(self, shortfall: Option<ReferenceShortfall>) -> Self {
        let alone = matches!(self.analysis, Analysis::SingleFile | Analysis::Signature);
        let reason = match (self.reason, shortfall) {
            (UnavailableReason::IncompleteAssemblies, _) if alone => {
                UnavailableReason::OpenedOverUnread
            }
            (UnavailableReason::IncompleteAssemblies, Some(ReferenceShortfall::NotBuilt)) => {
                UnavailableReason::ReferencesNotBuilt
            }
            (UnavailableReason::IncompleteAssemblies, Some(ReferenceShortfall::Declined(_))) => {
                UnavailableReason::ReferencesUnresolved
            }
            (reason, _) => reason,
        };
        let analysis = match (self.analysis, shortfall) {
            (Analysis::Project, Some(ReferenceShortfall::Declined(declined))) => {
                Analysis::WithoutReferences(declined)
            }
            (Analysis::Project, Some(ReferenceShortfall::NotBuilt))
                if reason.an_unbuilt_reference_may_be_behind() =>
            {
                Analysis::WithoutBuiltReferences
            }
            // Under these, `IncompleteAssemblies` has its own sentence, and the
            // other reasons stand alone.
            (Analysis::Project, Some(ReferenceShortfall::Unread))
                if self.reason == UnavailableReason::NoFsharpCore =>
            {
                Analysis::WithoutReadReferences { not_built: false }
            }
            (Analysis::Project, Some(ReferenceShortfall::UnreadAndNotBuilt))
                if self.reason == UnavailableReason::NoFsharpCore =>
            {
                Analysis::WithoutReadReferences { not_built: true }
            }
            (analysis, _) => analysis,
        };
        DefinitionUnavailable {
            reason,
            analysis,
            left_out: self.left_out,
        }
    }

    /// Adjust the explanation to name `left_out`, the builds of referenced
    /// projects that we found and didn't read
    /// ([`SemanticState::perhaps_old_builds`](crate::semantic::SemanticState::perhaps_old_builds)),
    /// if one of them might be behind this failure.
    pub fn beside(mut self, left_out: Vec<PerhapsOldBuild>) -> Self {
        if self.reason == UnavailableReason::IncompleteAssemblies
            || self.reason.an_unbuilt_reference_may_be_behind()
        {
            self.left_out = left_out;
        }
        self
    }

    /// Explain the failure in Markdown under the heading **No definition available**.
    pub fn explain(&self) -> String {
        let mut body = format!("**No definition available**\n\n{}", self.reason.sentence());
        let note = match self.analysis {
            Analysis::Project => None,
            Analysis::WithoutReferences(declined) => Some(unresolved_references_note(declined)),
            Analysis::WithoutBuiltReferences => Some(UNBUILT_NOTE.to_string()),
            Analysis::WithoutReadReferences { not_built: false } => Some(UNREAD_NOTE.to_string()),
            Analysis::WithoutReadReferences { not_built: true } => {
                Some(format!("{UNREAD_NOTE}\n\n{UNBUILT_NOTE}"))
            }
            Analysis::SingleFile => Some(DEGRADED_NOTE.to_string()),
            Analysis::Signature => Some(SIGNATURE_NOTE.to_string()),
        };
        if let Some(note) = note {
            body.push_str("\n\n");
            body.push_str(&note);
        }
        for build in &self.left_out {
            body.push_str("\n\n");
            body.push_str(&left_out_note(build));
        }
        body
    }
}

/// The note for the build of a referenced project that we found and didn't read.
/// It names the project, what it says, and the build, so that it can be
/// understood without the server's log or the project itself.
fn left_out_note(build: &PerhapsOldBuild) -> String {
    let PerhapsOldBuild { project, sign, dll } = build;
    let says = match sign {
        BuildsElsewhere::OutputPath => "writes an `OutputPath` of its own",
        BuildsElsewhere::RuntimeIdentifier => {
            "has a `RuntimeIdentifier`, which gives its build a folder of its own"
        }
        BuildsElsewhere::PerhapsRuntimeIdentifier => {
            "may have a `RuntimeIdentifier`, which would give its build a folder of its own, and \
             the analyzer can't work out if it does"
        }
    };
    format!(
        "_The analyzer didn't read the build of a referenced project that it found, `{}`. The \
         project, `{}`, {says}. So that DLL may be an old one, and the analyzer doesn't look for \
         the current one in any other folder. This name may come from that project. Building it \
         again doesn't change this._",
        dll.display(),
        project.display()
    )
}

/// The note for a file of a project whose references were not resolved: why,
/// and what may clear it. Each sentence says what the analyzer read or could
/// not establish, never what state the project is in, which it does not know.
fn unresolved_references_note(declined: DeclinedReferences) -> String {
    let also = if declined.also_unread {
        " It also couldn't establish every reference the project's build has, or what each \
         contributes."
    } else {
        ""
    };
    format!(
        "_The analyzer didn't resolve this project's references, so it declines any name a \
         package, framework or project reference could declare: {}{also}_",
        declined_cause_sentence(declined.why)
    )
}

/// Why the analyzer did not resolve a project's references, and what may
/// clear it. Each sentence restates only the condition its decline site in
/// `resolve_reference_dlls` tests, and names no cause behind it, nor what a
/// restore would change: the site knows neither. A remedy is offered only
/// under a condition that makes it one.
fn declined_cause_sentence(why: ReferencesDeclined) -> &'static str {
    match why {
        ReferencesDeclined::NotRestored => {
            "it found no `obj/project.assets.json` beside the project to read them from. If the \
             project hasn't been restored, run `dotnet restore` on it."
        }
        ReferencesDeclined::RestoreIncomplete => {
            "it found no `obj/project.assets.json` beside the project to read them from, and its \
             own restore of the project didn't complete; it tries again on the next request. If \
             the project hasn't been restored, run `dotnet restore` on it."
        }
        ReferencesDeclined::AssetsUnresolvable => {
            "it couldn't resolve the project's references from `obj/project.assets.json`. If \
             the file is out of date, `dotnet restore` on the project rewrites it."
        }
        ReferencesDeclined::NoDotnetRoot => {
            "it couldn't tell which .NET installation builds the project, so it reads no \
             framework's assemblies. If `dotnet` isn't on the `PATH` the analyzer starts with, \
             set `DOTNET_ROOT` to the installation's directory."
        }
        ReferencesDeclined::UntrustedTargetFramework => {
            "it couldn't establish which target framework the build uses, so it reads no \
             framework's assemblies. This is a limit of the analyzer's reading of the project."
        }
        ReferencesDeclined::NoProjectDirectory => {
            "the project file's path has no parent directory, where it looks for restore output."
        }
    }
}

/// Where the analyzer looks for a referenced project's built output, as the
/// clause that opens both [`UnavailableReason::ReferencesNotBuilt`]'s
/// sentence and [`UNBUILT_NOTE`], so the two say it alike.
macro_rules! no_built_output_where_looked_for {
    () => {
        "A project this one references has no built output where the analyzer looks for it, \
         `bin/<configuration>/<target framework>/` beside that project, or one of its sources \
         has been saved with other contents since that output was built"
    };
}

/// That output written anywhere else is not found by that look, even once
/// built: the closing sentence of both [`UnavailableReason::ReferencesNotBuilt`]'s
/// sentence and [`UNBUILT_NOTE`].
macro_rules! output_elsewhere_is_not_found {
    () => {
        "A project that writes its output anywhere else (for example through `OutDir`, \
         `OutputPath`, `BaseOutputPath`, a `RuntimeIdentifier` folder, or the artifacts layout) \
         is not found there even once it is built."
    };
}

impl UnavailableReason {
    /// Whether an assembly the analyzer did not read could be behind this
    /// decline, so that building an unbuilt project reference may give the
    /// name an answer. Nobody has read the missing assembly, so this cannot
    /// say that it will.
    fn an_unbuilt_reference_may_be_behind(self) -> bool {
        match self {
            UnavailableReason::UnboundName
            | UnavailableReason::QualifiedAccess
            | UnavailableReason::ShadowableType
            | UnavailableReason::Unresolved => true,
            // The name after the dot may be one that the reference adds to
            // the type, as an extension.
            UnavailableReason::NoFsharpCore => true,
            // The analyzer recorded no resolution here, so nothing ties the
            // gap to an assembly: it covers a file's own module name, which no
            // build answers, and also a member access inference never reached
            // (`(s).Length`), which building may answer. Nothing recorded
            // tells the two apart, so neither gets the note.
            UnavailableReason::UntrackedName => false,
            // Its own sentence already says to build the references.
            UnavailableReason::ReferencesNotBuilt => false,
            // Only a project whose references were not resolved gets it, and
            // the note under it says why.
            UnavailableReason::ReferencesUnresolved => false,
            // `in_env` makes it `ReferencesNotBuilt` under this shortfall.
            UnavailableReason::IncompleteAssemblies => false,
            // Only a file analysed on its own gets it, and its own sentence
            // says what the analysis hasn't read.
            UnavailableReason::OpenedOverUnread => false,
        }
    }

    /// The one-sentence explanation of this reason (no header, no degraded
    /// note). Kept `&'static str` so it's trivially testable and allocation-free.
    fn sentence(self) -> &'static str {
        match self {
            UnavailableReason::UnboundName => {
                "The analyzer can't tell which definition, if any, this name refers to: it may \
                 come from an `open`, an `AutoOpen`, or a referenced assembly whose contents \
                 aren't resolved here, or be shadowed by a name one of them supplies."
            }
            UnavailableReason::QualifiedAccess => {
                "This is a qualified or member access (`a.B`) whose target needs the receiver's \
                 inferred type, or a module / assembly environment the analyzer hasn't resolved \
                 yet."
            }
            UnavailableReason::ShadowableType => {
                "The analyzer can't tell which type this name refers to, if any, so it declines to \
                 guess. Another type of this name may be in scope here (one a referenced assembly \
                 declares, one an opened module or namespace brings into scope, or another \
                 declaration in this file or its project), or the name may be written in a way \
                 the analyzer doesn't model."
            }
            UnavailableReason::IncompleteAssemblies => {
                "The analyzer hasn't read everything this project references: a referenced DLL \
                 or project couldn't be read, or it can't be sure which projects some project \
                 references, or what one of them contributes (this project's own references \
                 included). So any name that resolves into a referenced assembly, or that an \
                 `open` after its declaration could bring in again, could be shadowed by \
                 something it hasn't read — the analyzer declines all of them rather than \
                 guess. The server log names each DLL or project in doubt, and why."
            }
            UnavailableReason::NoFsharpCore => {
                "The analyzer could read no `FSharp.Core` for this project. It may have a module \
                 or a type of this name, which F# would try first. The compiler still has an \
                 `FSharp.Core`: from a reference that the analyzer doesn't read, or the copy that \
                 it comes with. If the project should get it from its package, check that the \
                 package folder holds the DLL, then delete `obj/project.assets.json` and restore: \
                 a restore alone can keep the old list of files."
            }
            UnavailableReason::ReferencesNotBuilt => concat!(
                no_built_output_where_looked_for!(),
                " (usually because it hasn't been built, or not since that edit), so any name that resolves into a \
                 referenced assembly, or that an `open` after its declaration could bring in \
                 again, could be shadowed by something that project declares — the analyzer \
                 declines all of them rather than guess. Build the referenced projects. ",
                output_elsewhere_is_not_found!()
            ),
            UnavailableReason::ReferencesUnresolved => {
                "The analyzer hasn't read this project's referenced assemblies, so any name that \
                 one of them could declare, or that an `open` after its declaration could bring \
                 in again, could be shadowed by something one of them declares — the analyzer \
                 declines all of them rather than guess."
            }
            UnavailableReason::OpenedOverUnread => {
                "An `open` after this name's declaration may bring in another of the same name \
                 from an assembly or file this analysis hasn't read, so the analyzer declines to \
                 guess which one it refers to."
            }
            UnavailableReason::Unresolved => {
                "This name resolves to nothing in any scope or import the analyzer models."
            }
            UnavailableReason::UntrackedName => {
                "The analyzer recorded no resolution for this identifier — a coverage gap rather \
                 than a definite error in your code."
            }
        }
    }
}

/// The note for a file of a project whose env lacks only the built output of
/// a project it references, after a reason a missing assembly may be behind.
/// It says where the output is looked for and that output written elsewhere
/// is not found, as [`UnavailableReason::ReferencesNotBuilt`] does, so that a
/// user whose reference is built to another directory is not only told to
/// build it.
const UNBUILT_NOTE: &str = concat!(
    "_",
    no_built_output_where_looked_for!(),
    ", so the analyzer hasn't read what that project declares. Building the referenced \
     projects may give this name an answer. ",
    output_elsewhere_is_not_found!(),
    "_"
);

/// The note for a file of a project whose env lacks a reference that couldn't
/// be read, after [`UnavailableReason::NoFsharpCore`], which says nothing of it.
const UNREAD_NOTE: &str = "_The analyzer also hasn't read everything this project references: a \
                           referenced DLL or project couldn't be read, or it can't be sure which \
                           projects some project references, or what one of them contributes (this \
                           project's own references included). One of them may be what gives this \
                           name its meaning. The server log names each DLL or project in doubt, \
                           and why._";

/// The note for a signature file of an evaluated project: its project is
/// fine, but the file is analysed on its own all the same.
const SIGNATURE_NOTE: &str = "_Analyzed without project context: signature files are not yet \
                              analyzed with their project, so cross-file and referenced-assembly \
                              symbols can't be resolved here._";

/// The note appended in single-file fallback: the file wasn't analysed as part
/// of a project, so anything cross-file or cross-assembly is out of reach
/// regardless of its own resolvability. What stands behind the fallback isn't
/// known here (no project owns the file, its project didn't evaluate or
/// doesn't compile it, or the project's files couldn't all be analysed), so the
/// note claims none of them; what declined a project's analysis is in the
/// message the server sends about that project (`project_deferral`).
const DEGRADED_NOTE: &str = "_Analyzed without project context, so cross-file and \
                             referenced-assembly symbols can't be resolved here. Either the \
                             analyzer found no project that evaluates and compiles this file, or \
                             it couldn't analyze the file's project as a whole, which the \
                             server's message about that project explains._";

/// Explain why navigation fails at `byte`. Return `None` if no explanation applies,
/// for example when there is a source location.
pub fn classify(
    file: &ResolvedFile,
    inferred: Option<&InferredFile>,
    root: &SyntaxNode,
    byte: usize,
    analysis: Analysis,
) -> Option<DefinitionUnavailable> {
    let reason = match effective_resolution(file, inferred, byte) {
        // Navigable: go-to-definition can answer (source-IO caveats aside).
        Some(
            Resolution::Local(_)
            | Resolution::Item(_)
            | Resolution::EarlierFileType { .. }
            | Resolution::Entity(_)
            | Resolution::Member { .. }
            | Resolution::UnionCase { .. },
        ) => return None,
        Some(Resolution::Deferred(DeferredReason::UnboundName)) => UnavailableReason::UnboundName,
        Some(Resolution::Deferred(DeferredReason::QualifiedAccess)) => {
            UnavailableReason::QualifiedAccess
        }
        Some(Resolution::Deferred(DeferredReason::ShadowableType)) => {
            UnavailableReason::ShadowableType
        }
        Some(Resolution::Deferred(DeferredReason::IncompleteAssemblies)) => {
            UnavailableReason::IncompleteAssemblies
        }
        Some(Resolution::Deferred(DeferredReason::NoFsharpCore)) => UnavailableReason::NoFsharpCore,
        Some(Resolution::Unresolved) => UnavailableReason::Unresolved,
        // No recorded occurrence: only an *identifier* under the cursor is worth
        // explaining (a coverage gap). Whitespace / keywords / punctuation get
        // nothing.
        None => {
            if identifier_token_range(root, byte).is_some() {
                UnavailableReason::UntrackedName
            } else {
                return None;
            }
        }
    };
    Some(DefinitionUnavailable {
        reason,
        analysis,
        left_out: Vec::new(),
    })
}

/// Like [`classify`] for a signature file. Also return the span to highlight.
pub fn classify_signature(
    root: &SyntaxNode,
    byte: usize,
    analysis: Analysis,
) -> Option<(DefinitionUnavailable, TextRange)> {
    let range = identifier_token_range(root, byte)?;
    let unavailable = DefinitionUnavailable {
        left_out: Vec::new(),
        reason: UnavailableReason::UntrackedName,
        analysis,
    };
    Some((unavailable, range))
}

/// The resolution the LSP would *act* on at `byte` — see
/// [`served_resolution_with_range`], shared so the explanation and the
/// navigation can never disagree about which verdict is in force.
fn effective_resolution(
    file: &ResolvedFile,
    inferred: Option<&InferredFile>,
    byte: usize,
) -> Option<Resolution> {
    served_resolution_with_range(file, inferred, byte).map(|(_, res)| res)
}

/// Use the range of the selected name, falling back to the identifier token when
/// needed.
pub fn explanation_range(
    file: &ResolvedFile,
    inferred: Option<&InferredFile>,
    root: &SyntaxNode,
    byte: usize,
) -> Option<TextRange> {
    served_resolution_with_range(file, inferred, byte)
        .map(|(range, _)| range)
        .or_else(|| identifier_token_range(root, byte))
}

/// The [`TextRange`] of an `IDENT_TOK` touching `byte`, if any. Containment is
/// inclusive at both ends (matching [`smallest_resolution_at`](super::smallest_resolution_at)'s rule), so a
/// cursor at a token boundary still finds an adjacent identifier.
fn identifier_token_range(root: &SyntaxNode, byte: usize) -> Option<TextRange> {
    let offset = TextSize::try_from(byte).ok()?;
    if offset > root.text_range().end() {
        return None;
    }
    root.token_at_offset(offset)
        .find(|token| token.kind() == SyntaxKind::IDENT_TOK)
        .map(|token| token.fcs_range())
}

impl DefinitionUnavailable {
    /// Return the explanation from [`Self::explain`] without the heading.
    pub fn explain_without_heading(&self) -> String {
        let body = self.explain();
        body.strip_prefix("**No definition available**\n\n")
            .expect("an explanation starts with its heading")
            .to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::handlers::smallest_resolution_at;
    use borzoi_cst::syntax::{AstNode, ImplFile};
    use borzoi_sema::{ProjectItems, SyntaxRecovery, resolve_file};
    use proptest::prelude::*;

    /// A build that we found and didn't read is told by its project, what the
    /// project says, and its path. Nobody is told that there's no build, or to
    /// build. It's told only where that project may be behind the failure.
    #[test]
    fn a_build_that_was_found_and_not_read_is_named() {
        for (sign, says) in [
            (
                BuildsElsewhere::OutputPath,
                "writes an `OutputPath` of its own",
            ),
            (
                BuildsElsewhere::RuntimeIdentifier,
                "has a `RuntimeIdentifier`",
            ),
            (
                BuildsElsewhere::PerhapsRuntimeIdentifier,
                "may have a `RuntimeIdentifier`",
            ),
        ] {
            let build = PerhapsOldBuild {
                project: "/w/Lib/Lib.fsproj".into(),
                sign,
                dll: "/w/Lib/bin/Debug/net10.0/Lib.dll".into(),
            };
            let explain = |reason, left_out| {
                let unavailable = DefinitionUnavailable {
                    reason,
                    analysis: Analysis::Project,
                    left_out: Vec::new(),
                };
                let unavailable = unavailable.in_env(Some(ReferenceShortfall::Unread));
                unavailable.beside(left_out).explain()
            };
            for (reason, told) in [
                (UnavailableReason::IncompleteAssemblies, true),
                (UnavailableReason::QualifiedAccess, true),
                (UnavailableReason::UntrackedName, false),
            ] {
                let text = explain(reason, vec![build.clone()]);
                let plain = explain(reason, Vec::new());
                assert_eq!(text != plain, told, "{text}");
                let note = text.strip_prefix(&plain).expect("the note comes last");
                for part in [
                    "`/w/Lib/Lib.fsproj`",
                    "`/w/Lib/bin/Debug/net10.0/Lib.dll`",
                    says,
                    "Building it again doesn't change this",
                ] {
                    assert_eq!(note.contains(part), told, "{part} in {note}");
                }
                for wrong in ["no built output", "Build the referenced projects"] {
                    assert!(!text.contains(wrong), "{wrong} in {text}");
                }
            }
        }
    }

    /// Parse `src` and resolve it as the handlers do a buffer analysed alone
    /// (against [`crate::handlers::single_file_env`]), returning the resolved file and its
    /// syntax root (owned, so it outlives the parse).
    fn resolve(src: &str) -> (ResolvedFile, SyntaxNode) {
        #[expect(
            clippy::disallowed_methods,
            reason = "a test's parse of its own fixture"
        )]
        let parse = borzoi_cst::parser::parse(src);
        let recovery = SyntaxRecovery::of(&parse);
        let file = ImplFile::cast(parse.root).expect("source parses as an impl file");
        let resolved = resolve_file(
            &file,
            &ProjectItems::default(),
            &crate::handlers::single_file_env(),
            &recovery,
        );
        (resolved, file.syntax().clone())
    }

    /// Every reason the classifier reports across all byte offsets of `src`
    /// (single-file / non-degraded), in offset order.
    fn reasons_in(src: &str) -> Vec<UnavailableReason> {
        let (file, root) = resolve(src);
        (0..=src.len())
            .filter_map(|byte| {
                classify(&file, None, &root, byte, Analysis::Project).map(|u| u.reason)
            })
            .collect()
    }

    // A spread of small F# sources exercising the taxonomy + offset edges. The
    // properties below hold for *every* one at *every* offset, so this doubles
    // as a fuzz corpus without a bespoke F# generator.
    const SNIPPETS: &[&str] = &[
        "let x = 1\nlet y = x\n",
        "module M\nlet f a = a + b\n",
        "module M\nlet g = System.Console.WriteLine\n",
        "let value = 42\nlet other = value\n",
        "module M\nlet rec loop n = loop (n - 1)\n",
        "namespace N\nmodule M =\n    let z = unknownName\n",
        "module M\ntype T = { A : int }\nlet t = { A = 1 }\n",
        "let _ = nowhere\n",
        "module M\nopen System\nlet c = Console\n",
        "let add a b = a + b\nlet r = add 1 2\n",
        "let sqrt = 1\nopen Microsoft.FSharp.Core.Operators\nlet root = sqrt 4.0\n",
    ];

    // ---- taxonomy mapping -------------------------------------------------

    proptest! {
        /// The classifier's output is exactly determined by the resolution at
        /// the cursor: navigable → no explanation; each `Deferred` reason → its
        /// twin; no occurrence → `UntrackedName` iff an identifier is there.
        /// Swept over all offsets (incl. past-the-end and mid-token), this also
        /// pins offset-robustness (no panics) and the boundary rule.
        #[test]
        fn classify_tracks_the_resolution_taxonomy(
            snippet in prop::sample::select(SNIPPETS),
            pick in any::<prop::sample::Index>(),
        ) {
            let (file, root) = resolve(snippet);
            let byte = pick.index(snippet.len() + 1);
            let got = classify(&file, None, &root, byte, Analysis::Project).map(|u| u.reason);
            let expected = match smallest_resolution_at(&file, byte) {
                Some(
                    Resolution::Local(_)
                    | Resolution::Item(_)
                    | Resolution::EarlierFileType { .. }
                    | Resolution::Entity(_)
                    | Resolution::Member { .. }
                    | Resolution::UnionCase { .. },
                ) => None,
                Some(Resolution::Deferred(DeferredReason::UnboundName)) => {
                    Some(UnavailableReason::UnboundName)
                }
                Some(Resolution::Deferred(DeferredReason::QualifiedAccess)) => {
                    Some(UnavailableReason::QualifiedAccess)
                }
                Some(Resolution::Deferred(DeferredReason::ShadowableType)) => {
                    Some(UnavailableReason::ShadowableType)
                }
                Some(Resolution::Deferred(DeferredReason::IncompleteAssemblies)) => {
                    Some(UnavailableReason::IncompleteAssemblies)
                }
                Some(Resolution::Deferred(DeferredReason::NoFsharpCore)) => {
                    Some(UnavailableReason::NoFsharpCore)
                }
                Some(Resolution::Unresolved) => Some(UnavailableReason::Unresolved),
                None => identifier_token_range(&root, byte)
                    .map(|_| UnavailableReason::UntrackedName),
            };
            prop_assert_eq!(got, expected);
        }

        /// [`Analysis`] is pure context: changing it changes only that field,
        /// never the reason or whether an explanation is given.
        #[test]
        fn degraded_flag_is_orthogonal_to_the_reason(
            snippet in prop::sample::select(SNIPPETS),
            pick in any::<prop::sample::Index>(),
        ) {
            let (file, root) = resolve(snippet);
            let byte = pick.index(snippet.len() + 1);
            let plain = classify(&file, None, &root, byte, Analysis::Project);
            let degraded = classify(&file, None, &root, byte, Analysis::SingleFile);
            prop_assert_eq!(plain.as_ref().map(|u| u.reason), degraded.as_ref().map(|u| u.reason));
            prop_assert_eq!(plain.is_some(), degraded.is_some());
            prop_assert_eq!(plain.as_ref().map(|u| u.analysis), plain.as_ref().map(|_| Analysis::Project));
            prop_assert_eq!(
                degraded.as_ref().map(|u| u.analysis),
                degraded.as_ref().map(|_| Analysis::SingleFile)
            );
        }

    }

    /// Agreement with the single-file go-to-definition handler, at every
    /// offset of every snippet: a position it can locate
    /// ([`ResolvedFile::resolved_def`] is `Some`) is never explained-away, and
    /// a `Deferred`/`Unresolved` position is always explained and never
    /// located. (`Entity`/`Member` can't arise under the handler's env, which
    /// holds no assembly, so the two outcomes partition cleanly.)
    #[test]
    fn agrees_with_single_file_definition() {
        for snippet in SNIPPETS {
            let (file, root) = resolve(snippet);
            for byte in 0..=snippet.len() {
                let Some(res) = smallest_resolution_at(&file, byte) else {
                    continue;
                };
                let locatable = file.resolved_def(res).is_some();
                let explained = classify(&file, None, &root, byte, Analysis::SingleFile).is_some();
                if locatable {
                    assert!(!explained, "byte {byte} of {snippet:?} is explained away");
                }
                if matches!(res, Resolution::Deferred(_) | Resolution::Unresolved) {
                    assert!(
                        explained && !locatable,
                        "byte {byte} of {snippet:?}: {res:?}"
                    );
                }
            }
        }
    }

    // ---- reachability of each surfaced reason -----------------------------

    #[test]
    fn unbound_name_is_reached_and_labelled() {
        // `b` in `a + b` is bound by nothing → Deferred(UnboundName).
        assert!(
            reasons_in("module M\nlet f a = a + b\n").contains(&UnavailableReason::UnboundName)
        );
    }

    #[test]
    fn qualified_access_is_reached_and_labelled() {
        // With no assemblies loaded, the tail of `System.Console.WriteLine`
        // defers as QualifiedAccess.
        assert!(
            reasons_in("module M\nlet g = System.Console.WriteLine\n")
                .contains(&UnavailableReason::QualifiedAccess)
        );
    }

    #[test]
    fn incomplete_assemblies_is_reached_and_labelled() {
        // The handler's env read no reference, so the `open` may bring in
        // another `sqrt` → Deferred(IncompleteAssemblies).
        assert!(
            reasons_in("let sqrt = 1\nopen Microsoft.FSharp.Core.Operators\nlet r = sqrt 4.0\n")
                .contains(&UnavailableReason::IncompleteAssemblies)
        );
    }

    #[test]
    fn untracked_name_is_reached_and_labelled() {
        // A record *field label* is an identifier the resolver records no
        // name-use for, so hovering it is a coverage gap, not a resolvable name.
        assert!(
            reasons_in("module M\ntype T = { A : int }\nlet t = { A = 1 }\n")
                .contains(&UnavailableReason::UntrackedName)
        );
    }

    #[test]
    fn navigable_names_are_never_explained() {
        // `x`'s binder and its use both navigate, so no offset of this file is
        // labelled with the navigable-name reasons we don't emit — every
        // explanation, if any, is for the trailing newline region (none).
        let reasons = reasons_in("let x = 1\nlet y = x\n");
        // The binder `x`, the use `x`, and `y` all resolve; the only names here
        // are those, so nothing is explained.
        assert!(
            !reasons.contains(&UnavailableReason::UnboundName),
            "resolvable names must not be reported unbound: {reasons:?}"
        );
    }

    // ---- rendering --------------------------------------------------------

    #[test]
    fn explain_has_header_reason_and_no_degraded_note_when_in_project() {
        let u = DefinitionUnavailable {
            left_out: Vec::new(),
            reason: UnavailableReason::UnboundName,
            analysis: Analysis::Project,
        };
        let body = u.explain();
        assert!(body.starts_with("**No definition available**"), "{body}");
        assert!(body.contains("AutoOpen"), "{body}");
        assert!(!body.contains("without project context"), "{body}");
    }

    #[test]
    fn explain_adds_the_degraded_note_in_single_file_mode() {
        let u = DefinitionUnavailable {
            left_out: Vec::new(),
            reason: UnavailableReason::UnboundName,
            analysis: Analysis::SingleFile,
        };
        assert!(u.explain().contains("without project context"));
    }

    #[test]
    fn a_signature_file_is_not_explained_as_out_of_its_project() {
        let u = DefinitionUnavailable {
            left_out: Vec::new(),
            reason: UnavailableReason::UnboundName,
            analysis: Analysis::Signature,
        };
        let body = u.explain();
        assert!(body.contains("signature files"), "{body}");
        assert!(!body.contains("didn't evaluate"), "{body}");
    }

    /// Every reason, each once: the match fails to compile on a variant this
    /// list lacks.
    const REASONS: [UnavailableReason; 10] = {
        let all = [
            UnavailableReason::UnboundName,
            UnavailableReason::QualifiedAccess,
            UnavailableReason::ShadowableType,
            UnavailableReason::IncompleteAssemblies,
            UnavailableReason::NoFsharpCore,
            UnavailableReason::ReferencesNotBuilt,
            UnavailableReason::ReferencesUnresolved,
            UnavailableReason::OpenedOverUnread,
            UnavailableReason::Unresolved,
            UnavailableReason::UntrackedName,
        ];
        match all[0] {
            UnavailableReason::UnboundName
            | UnavailableReason::QualifiedAccess
            | UnavailableReason::ShadowableType
            | UnavailableReason::IncompleteAssemblies
            | UnavailableReason::NoFsharpCore
            | UnavailableReason::ReferencesNotBuilt
            | UnavailableReason::ReferencesUnresolved
            | UnavailableReason::OpenedOverUnread
            | UnavailableReason::Unresolved
            | UnavailableReason::UntrackedName => all,
        }
    };

    /// Every declined resolution's shortfall, each once.
    fn declined_shortfalls() -> impl Iterator<Item = DeclinedReferences> {
        ReferencesDeclined::ALL.into_iter().flat_map(|why| {
            [false, true]
                .into_iter()
                .map(move |also_unread| DeclinedReferences { why, also_unread })
        })
    }

    /// The env's shortfall changes these explanations and no other: a file
    /// analysed alone blames the `open` after the declaration, an
    /// incomplete env that lacks only unbuilt project references says so, a
    /// reason a missing assembly may be behind notes that building may answer
    /// there, and a file of a project whose references were not resolved says
    /// why, whatever the reason.
    #[test]
    fn the_shortfall_changes_only_the_explanations_it_bears_on() {
        let analyses = [
            Analysis::Project,
            Analysis::WithoutBuiltReferences,
            Analysis::WithoutReadReferences { not_built: false },
            Analysis::WithoutReadReferences { not_built: true },
            Analysis::SingleFile,
            Analysis::Signature,
        ]
        .into_iter()
        .chain(declined_shortfalls().map(Analysis::WithoutReferences))
        .collect::<Vec<_>>();
        for reason in REASONS {
            for analysis in analyses.iter().copied() {
                for shortfall in [
                    None,
                    Some(ReferenceShortfall::Unread),
                    Some(ReferenceShortfall::NotBuilt),
                    Some(ReferenceShortfall::UnreadAndNotBuilt),
                ]
                .into_iter()
                .chain(declined_shortfalls().map(|d| Some(ReferenceShortfall::Declined(d))))
                {
                    let alone = matches!(analysis, Analysis::SingleFile | Analysis::Signature);
                    let want = match (reason, shortfall) {
                        (UnavailableReason::IncompleteAssemblies, _) if alone => {
                            UnavailableReason::OpenedOverUnread
                        }
                        (
                            UnavailableReason::IncompleteAssemblies,
                            Some(ReferenceShortfall::NotBuilt),
                        ) => UnavailableReason::ReferencesNotBuilt,
                        (
                            UnavailableReason::IncompleteAssemblies,
                            Some(ReferenceShortfall::Declined(_)),
                        ) => UnavailableReason::ReferencesUnresolved,
                        _ => reason,
                    };
                    let want_analysis = match (reason, analysis, shortfall) {
                        (_, Analysis::Project, Some(ReferenceShortfall::Declined(declined))) => {
                            Analysis::WithoutReferences(declined)
                        }
                        (
                            UnavailableReason::UnboundName
                            | UnavailableReason::QualifiedAccess
                            | UnavailableReason::ShadowableType
                            | UnavailableReason::NoFsharpCore
                            | UnavailableReason::Unresolved,
                            Analysis::Project,
                            Some(ReferenceShortfall::NotBuilt),
                        ) => Analysis::WithoutBuiltReferences,
                        (
                            UnavailableReason::NoFsharpCore,
                            Analysis::Project,
                            Some(ReferenceShortfall::Unread),
                        ) => Analysis::WithoutReadReferences { not_built: false },
                        (
                            UnavailableReason::NoFsharpCore,
                            Analysis::Project,
                            Some(ReferenceShortfall::UnreadAndNotBuilt),
                        ) => Analysis::WithoutReadReferences { not_built: true },
                        _ => analysis,
                    };
                    assert_eq!(
                        DefinitionUnavailable {
                            left_out: Vec::new(),
                            reason,
                            analysis
                        }
                        .in_env(shortfall),
                        DefinitionUnavailable {
                            left_out: Vec::new(),
                            reason: want,
                            analysis: want_analysis
                        },
                        "{reason:?} {analysis:?} {shortfall:?}"
                    );
                }
            }
        }
    }

    /// A file of a project whose references were not resolved says why,
    /// under every reason, each cause in its own words: a missing or
    /// unresolvable restore output says when to restore, and no cause claims
    /// more than its decline site tested.
    /// Where the graph walk also could not establish the project's references,
    /// it says that too.
    #[test]
    fn a_declined_resolution_is_explained_by_its_cause() {
        let mut notes = Vec::new();
        for declined in declined_shortfalls() {
            for reason in REASONS {
                let body = DefinitionUnavailable {
                    left_out: Vec::new(),
                    reason,
                    analysis: Analysis::WithoutReferences(declined),
                }
                .explain();
                assert!(body.contains(reason.sentence()), "{body}");
                assert!(
                    body.contains("didn't resolve this project's references"),
                    "{body}"
                );
                // What the graph walk doubts is an unestablished list, not a
                // read that failed: a conditional reference whose gate the
                // evaluator cannot decide may not be in the build at all.
                assert_eq!(
                    body.contains("couldn't establish every reference"),
                    declined.also_unread,
                    "{body}"
                );
                assert!(
                    !unresolved_references_note(declined).contains("couldn't be read"),
                    "{body}"
                );
                let restores = body.contains("`dotnet restore`");
                // A decline site knows what it tested now, not what a restore
                // would change (a framework gated on the assets file's
                // existence is one it does), so no note rules a restore out.
                assert!(!body.contains("restore won't"), "{body}");
                match declined.why {
                    // The analyzer's own reading of the project looks in one
                    // place, a build may write restore output elsewhere, and
                    // the on-demand restore reads its own: the note says what
                    // was not found there, not that the project has none, nor
                    // that nothing else is read.
                    ReferencesDeclined::NotRestored | ReferencesDeclined::RestoreIncomplete => {
                        assert!(restores, "{body}");
                        assert!(
                            body.contains("`obj/project.assets.json` beside the project"),
                            "{body}"
                        );
                        let note = unresolved_references_note(declined);
                        assert!(!note.contains("has no restore output"), "{note}");
                        assert!(!note.contains("only"), "{note}");
                    }
                    ReferencesDeclined::NoDotnetRoot
                    | ReferencesDeclined::UntrustedTargetFramework => {
                        assert!(!restores, "{body}");
                    }
                    // The assets resolver propagates only failures of the file
                    // itself (unreadable, malformed, no target for the
                    // framework, a package entry it lacks): a framework pack
                    // it cannot find is skipped, not an error, so installing
                    // one is no remedy here.
                    ReferencesDeclined::AssetsUnresolvable => {
                        assert!(restores, "{body}");
                        assert!(!body.contains("targeting pack"), "{body}");
                        // The site knows only that resolving from the file
                        // failed, for any of many errors (one is a valid file
                        // with several targets and no framework declared), so
                        // the note names none of them.
                        assert!(
                            !unresolved_references_note(declined).contains("parse"),
                            "{body}"
                        );
                    }
                    ReferencesDeclined::NoProjectDirectory => {}
                }
            }
            let note = unresolved_references_note(declined);
            // What the graph walk doubts can change with a restore (one may
            // seed a multi-target reference's framework), so the note claims
            // nothing about what is left after one.
            assert!(!note.contains("after"), "{note}");
            // The declines and the unread references are logged as `tracing`
            // events, which the default build (no `otel` feature) installs no
            // subscriber for: no log a user can read names them (#1584).
            assert!(!note.contains("log"), "{note}");
            notes.push(note);
        }
        for (i, a) in notes.iter().enumerate() {
            for b in &notes[i + 1..] {
                assert_ne!(a, b, "each cause is told in its own words");
            }
        }
    }

    /// In a project whose env lacks only unbuilt project references, every
    /// reason a missing assembly may be behind keeps its own sentence and is
    /// followed by a note that building the references may answer, hedged,
    /// since nobody has read the missing assembly. An unreadable reference's
    /// decline says so in its own sentence, with no second note; and an
    /// identifier the analyzer recorded nothing for gets none, as does a
    /// file analysed alone's decline over an `open`, whose own sentence says
    /// what the analysis hasn't read.
    #[test]
    fn a_decline_an_unbuilt_reference_may_be_behind_says_to_build_it() {
        for reason in REASONS {
            let body = DefinitionUnavailable {
                left_out: Vec::new(),
                reason,
                analysis: Analysis::Project,
            }
            .in_env(Some(ReferenceShortfall::NotBuilt))
            .explain();
            let note = body.contains(UNBUILT_NOTE);
            match reason {
                UnavailableReason::UnboundName
                | UnavailableReason::QualifiedAccess
                | UnavailableReason::ShadowableType
                | UnavailableReason::NoFsharpCore
                | UnavailableReason::Unresolved => {
                    assert_eq!(
                        body,
                        format!(
                            "**No definition available**\n\n{}\n\n{UNBUILT_NOTE}",
                            reason.sentence()
                        ),
                        "{reason:?}"
                    );
                    assert!(note);
                }
                UnavailableReason::IncompleteAssemblies | UnavailableReason::ReferencesNotBuilt => {
                    assert!(!note, "{reason:?}: {body}");
                    assert!(
                        body.ends_with(UnavailableReason::ReferencesNotBuilt.sentence()),
                        "{reason:?}: {body}"
                    );
                }
                UnavailableReason::OpenedOverUnread
                | UnavailableReason::UntrackedName
                | UnavailableReason::ReferencesUnresolved => {
                    assert!(!note, "{reason:?}: {body}");
                    assert!(!body.contains("uild"), "{reason:?}: {body}");
                }
            }
        }
        assert!(UNBUILT_NOTE.contains("no built output"));
        assert!(UNBUILT_NOTE.contains("saved with other contents since that output was built"));
        assert!(
            UnavailableReason::ReferencesNotBuilt
                .sentence()
                .contains("saved with other contents since that output was built")
        );
        assert!(UNBUILT_NOTE.contains("`bin/<configuration>/<target framework>/`"));
        assert!(UNBUILT_NOTE.contains("is not found there even once it is built"));
        assert!(UNBUILT_NOTE.contains("Building the referenced projects may"));
        assert!(!UNBUILT_NOTE.contains("will"));
        // Every other shortfall leaves a qualified access without the note.
        for shortfall in [
            None,
            Some(ReferenceShortfall::Unread),
            Some(ReferenceShortfall::UnreadAndNotBuilt),
        ] {
            let body = DefinitionUnavailable {
                left_out: Vec::new(),
                reason: UnavailableReason::QualifiedAccess,
                analysis: Analysis::Project,
            }
            .in_env(shortfall)
            .explain();
            assert!(!body.contains(UNBUILT_NOTE), "{shortfall:?}: {body}");
        }
    }

    /// The unbuilt explanation names the remedy and where the output is
    /// looked for, says that output written elsewhere is not found there, and
    /// does not say a reference could not be read, which is the other cause's
    /// text.
    #[test]
    fn the_unbuilt_explanation_says_to_build_and_not_that_a_read_failed() {
        let unbuilt = UnavailableReason::ReferencesNotBuilt.sentence();
        assert!(unbuilt.contains("no built output"), "{unbuilt}");
        assert!(
            unbuilt.contains("`bin/<configuration>/<target framework>/`"),
            "{unbuilt}"
        );
        for elsewhere in [
            "`OutDir`",
            "`OutputPath`",
            "`BaseOutputPath`",
            "`RuntimeIdentifier`",
            "artifacts layout",
        ] {
            assert!(unbuilt.contains(elsewhere), "{elsewhere}: {unbuilt}");
        }
        assert!(
            unbuilt.contains("Build the referenced projects"),
            "{unbuilt}"
        );
        assert!(!unbuilt.contains("couldn't be read"), "{unbuilt}");
        let unread = UnavailableReason::IncompleteAssemblies.sentence();
        assert!(unread.contains("couldn't be read"), "{unread}");
        // The log line it points at names a DLL, a project reference that
        // couldn't be read, or a project whose own references are in doubt
        // (the entry among them), so the sentence promises none alone.
        assert!(
            unread.contains("server log names each DLL or project in doubt, and why")
                && unread.contains("can't be sure which projects some project references")
                && unread.contains("this project's own references included"),
            "{unread}"
        );
    }

    /// Only an explanation of an env that some reference left incomplete
    /// points at the server log, where the reference is named
    /// (`semantic::report_reference_shortfall`, and the DLL lines beside it):
    /// in a project whose references were not resolved, there is no
    /// reference to name, so no reason, under no analysis, points there, and
    /// the note says why the references weren't resolved. (A reference that
    /// couldn't be read is one of a project whose references were.)
    #[test]
    fn a_project_whose_references_were_not_resolved_is_not_pointed_at_the_log() {
        let analyses = [
            Analysis::Project,
            Analysis::WithoutBuiltReferences,
            Analysis::SingleFile,
            Analysis::Signature,
        ];
        for reason in REASONS {
            for declined in declined_shortfalls() {
                for analysis in analyses {
                    let explained = DefinitionUnavailable {
                        left_out: Vec::new(),
                        reason,
                        analysis,
                    }
                    .in_env(Some(ReferenceShortfall::Declined(declined)));
                    let body = explained.explain();
                    assert!(
                        !body.contains("log"),
                        "{reason:?} {analysis:?} {declined:?}: {body}"
                    );
                    if analysis == Analysis::Project {
                        assert!(
                            body.ends_with(&unresolved_references_note(declined)),
                            "{reason:?} {declined:?}: {body}"
                        );
                    }
                }
            }
        }
        // Under the shortfalls whose references are named, the unread
        // reference's explanation keeps its pointer.
        for shortfall in [
            ReferenceShortfall::Unread,
            ReferenceShortfall::UnreadAndNotBuilt,
        ] {
            let body = DefinitionUnavailable {
                left_out: Vec::new(),
                reason: UnavailableReason::IncompleteAssemblies,
                analysis: Analysis::Project,
            }
            .in_env(Some(shortfall))
            .explain();
            assert!(body.contains("server log names"), "{shortfall:?}: {body}");
        }
    }

    /// A shadowable type's decline names every source a competing type may
    /// come from, and a way of writing the name the analyzer does not model,
    /// whatever the env is short of and however the file was analysed: sema
    /// records it for all of those, and neither the env's shortfall nor the
    /// analysis tells them apart.
    #[test]
    fn a_shadowable_type_names_every_possible_source_under_every_shortfall() {
        for shortfall in [
            None,
            Some(ReferenceShortfall::Unread),
            Some(ReferenceShortfall::NotBuilt),
            Some(ReferenceShortfall::UnreadAndNotBuilt),
        ]
        .into_iter()
        .chain(declined_shortfalls().map(|d| Some(ReferenceShortfall::Declined(d))))
        {
            for analysis in [Analysis::Project, Analysis::SingleFile, Analysis::Signature] {
                let body = DefinitionUnavailable {
                    left_out: Vec::new(),
                    reason: UnavailableReason::ShadowableType,
                    analysis,
                }
                .in_env(shortfall)
                .explain();
                for source in [
                    "a referenced assembly",
                    "an opened module or namespace",
                    "another declaration in this file or its project",
                    "written in a way the analyzer doesn't model",
                ] {
                    assert!(body.contains(source), "{shortfall:?} {analysis:?}: {body}");
                }
                assert!(
                    !body.contains("could be shadowed by an `open`"),
                    "{shortfall:?} {analysis:?}: {body}"
                );
            }
        }
    }

    #[test]
    fn every_reason_renders_a_distinct_nonempty_sentence() {
        let sentences: Vec<&str> = REASONS.iter().map(|r| r.sentence()).collect();
        for (i, a) in sentences.iter().enumerate() {
            assert!(!a.is_empty());
            for b in &sentences[i + 1..] {
                assert_ne!(a, b, "reason sentences must be distinct");
            }
        }
    }

    #[test]
    fn whitespace_and_keywords_are_not_explained() {
        // Column 3 of `let x = 1` is the space after `let` — no identifier
        // touches it, so there is nothing to explain.
        let (file, root) = resolve("let x = 1\n");
        assert!(classify(&file, None, &root, 3, Analysis::SingleFile).is_none());
    }

    #[test]
    fn past_end_offset_does_not_panic() {
        let (file, root) = resolve("let x = 1\n");
        // Far past the buffer: no token, no resolution, no explanation.
        assert!(classify(&file, None, &root, 10_000, Analysis::Project).is_none());
    }
}
