//! Which `Compile` items the next build generates: what the FsLexYacc
//! package's targets do, as far as it can be known without running them.
//!
//! The package runs `fslex` for each `FsLex` item and `fsyacc` for each `FsYacc`
//! item before the compiler. It writes `Lexer.fs` for `Lexer.fsl`, in the folder
//! that `$(FsLexOutputFolder)` names, and skips the grammars whose outputs are
//! there and no older. The project lists the generated file as an ordinary
//! `Compile` item. So where the file is missing or out of date, the compiler
//! reads something that isn't on disk.
//!
//! Which outputs MSBuild looks at is written on the project's own target, as it
//! depends on the package's version: up to 12.1.0 the `.fs` alone, and from
//! 12.1.1 the `.fsi` beside it too. We know those two rules ([`Rule`]).
//!
//! This only claims what it knows. Where the project has no such target, or one
//! with a rule of its own, or we can't tell its grammars or its folder, no item
//! is reported.

use std::path::{Path, PathBuf};

use roxmltree::Node;

use super::{State, item_full_path, item_key};
use crate::SourceToGenerate;
use crate::document::attribute;
use crate::observed::{self, EntryKind};
use crate::properties::escaping;

struct Tool {
    items: &'static str,
    folder: &'static str,
    target: &'static str,
}

const TOOLS: [Tool; 2] = [
    Tool {
        items: "FsLex",
        folder: "FsLexOutputFolder",
        target: "CallFsLex",
    },
    Tool {
        items: "FsYacc",
        folder: "FsYaccOutputFolder",
        target: "CallFsYacc",
    },
];

/// The outputs that decide whether MSBuild runs a tool for a grammar.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Rule {
    Source,
    SourceAndSignature,
}

impl Rule {
    fn extensions(self) -> &'static [&'static str] {
        match self {
            Rule::Source => &["fs"],
            Rule::SourceAndSignature => &["fs", "fsi"],
        }
    }

    /// The rule of `target`, if it is written as the package writes it.
    ///
    /// `BeforeTargets` is part of that: the package's targets had none before
    /// version 8, and an SDK project then doesn't run them.
    fn of(tool: &Tool, target: Node<'_, '_>) -> Option<Self> {
        let is = |name: &str, expected: &str| {
            attribute(target, name).is_some_and(|written| written.trim() == expected)
        };
        let Tool { items, folder, .. } = tool;
        let output = |extension: &str| format!("@({items}->'$({folder})%(Filename).{extension}')");
        let is_the_packages = is("Inputs", &format!("@({items})"))
            && is("Condition", &format!("'@({items})'!=''"))
            && is("BeforeTargets", "CoreCompile");
        [Rule::Source, Rule::SourceAndSignature]
            .into_iter()
            .find(|rule| {
                let outputs: Vec<String> = rule.extensions().iter().map(|e| output(e)).collect();
                is_the_packages && is("Outputs", &outputs.join(";"))
            })
    }
}

/// The rule of each of [`TOOLS`], from the last target of its name that the walk
/// has met, which is the one that MSBuild runs.
#[derive(Default)]
pub(super) struct Generators([Option<Rule>; TOOLS.len()]);

impl Generators {
    pub(super) fn note_target(&mut self, target: Node<'_, '_>) {
        let Some(name) = attribute(target, "Name") else {
            return;
        };
        for (tool, rule) in TOOLS.iter().zip(&mut self.0) {
            if escaping::unescape(&name).eq_ignore_ascii_case(tool.target) {
                *rule = Rule::of(tool, target);
            }
        }
    }
}

impl State<'_> {
    /// [`crate::ParsedProject::sources_to_generate`], at the end of the walk.
    /// Empty where the evaluation asks no file system.
    pub(super) fn sources_to_generate(&self) -> Vec<SourceToGenerate> {
        let mut found = Vec::new();
        if !self.follow_imports {
            return found;
        }
        let compiled = self.compile_items();
        for (tool, rule) in TOOLS.iter().zip(self.generators.0) {
            let Some(rule) = rule else { continue };
            let key = item_key(tool.items);
            if self.tainted_item_lists.contains(&key) {
                continue;
            }
            let Some(folder) = self.output_folder(tool) else {
                continue;
            };
            for grammar in self.evaluated_items.get(&key).into_iter().flatten() {
                let path = with_slashes(&grammar.identity);
                if grammar.holds_an_escape || !is_plain_path(&path) {
                    continue;
                }
                let grammar = item_full_path(&self.entry_project_dir.join(path));
                let Some(name) = grammar.file_name().and_then(|name| name.to_str()) else {
                    continue;
                };
                // What `%(Filename)` is: `.fsl` has none before its dot.
                let stem = name.rsplit_once('.').map_or(name, |(stem, _)| stem);
                let output = |extension: &str| {
                    let path = format!("{folder}{stem}.{extension}");
                    item_full_path(&self.entry_project_dir.join(path))
                };
                let source = output("fs");
                if !compiled
                    .iter()
                    .any(|item| self.may_be_one_file(item, &source))
                {
                    continue;
                }
                let stale = rule.extensions().iter().find_map(|extension| {
                    let file = output(extension);
                    let missing = self.is_older(&file, &grammar)? == Missing::Yes;
                    Some((file, missing))
                });
                if let Some((file, missing)) = stale {
                    found.push(SourceToGenerate {
                        file,
                        grammar: grammar.clone(),
                        missing,
                    });
                }
            }
        }
        found
    }

    /// The text that `tool` puts before each output's name, if we know which
    /// folder it leads to.
    fn output_folder(&self, tool: &Tool) -> Option<String> {
        let known = self.trust_of(tool.folder).is_certain_as_a_path()
            && (self.lookup.is_bound(tool.folder) || self.undefined_read_is_exact(tool.folder));
        let folder = known
            .then(|| self.lookup.get_ignoring_trust(tool.folder))?
            .map_or("", |held| held.as_escaped());
        let folder = with_slashes(folder);
        is_plain_path(&folder).then_some(folder)
    }

    /// Whether MSBuild takes `file` for out of date beside `grammar`, and if so
    /// whether that's because it isn't there. It isn't if its grammar isn't
    /// there: the build then fails, and there's nothing to say about the file.
    ///
    /// Nothing is claimed of a link: MSBuild goes by the link's own time.
    fn is_older(&self, file: &Path, grammar: &Path) -> Option<Missing> {
        if observed::link_kind(self.observer, grammar).ok()? != EntryKind::File {
            return None;
        }
        let written = observed::modified_at(self.observer, grammar).ok()?;
        match observed::link_kind(self.observer, file) {
            Err(_) => Some(Missing::Yes),
            Ok(EntryKind::File) => {
                let made = observed::modified_at(self.observer, file).ok()?;
                (ticks(written) > ticks(made)).then_some(Missing::No)
            }
            Ok(_) => None,
        }
    }

    /// Whether the file system may take two paths for one file. Some ignore case, as
    /// macOS's usually does, and then a project can compile `lexer.fs` where
    /// FsLex makes `Lexer.fs`. Where neither file is there, we can't ask, and say
    /// that it may.
    fn may_be_one_file(&self, a: &Path, b: &Path) -> bool {
        let any_case = |path: &Path| path.to_str().map(str::to_lowercase);
        if a == b {
            return true;
        }
        if any_case(a).is_none() || any_case(a) != any_case(b) {
            return false;
        }
        match (
            observed::identity(self.observer, a),
            observed::identity(self.observer, b),
        ) {
            (Ok(a), Ok(b)) => a == b,
            (Err(_), Err(_)) => true,
            (Ok(_), Err(_)) | (Err(_), Ok(_)) => false,
        }
    }

    /// The paths of the `Compile` items, in no particular order.
    fn compile_items(&self) -> Vec<PathBuf> {
        [
            &self.compile_first,
            &self.explicit_compile_before,
            &self.compile_before,
            &self.compile_main,
            &self.compile_after,
            &self.explicit_compile_after,
            &self.compile_last,
        ]
        .into_iter()
        .flatten()
        .map(|ordered| item_full_path(&ordered.item.include))
        .collect()
    }
}

/// Whether `text` holds nothing that MSBuild may read as other than part of one
/// path: an escape, a list, a wildcard or a reference.
fn is_plain_path(text: &str) -> bool {
    !text.contains(['%', ';', '*', '?', '$', '@'])
}

/// A path as the file system reads it, from one as MSBuild does: on Unix it
/// takes a `\` for a `/`.
fn with_slashes(path: &str) -> String {
    if cfg!(windows) {
        path.to_owned()
    } else {
        path.replace('\\', "/")
    }
}

/// A time in .NET's ticks of 100 ns, from one in nanoseconds: MSBuild takes two
/// files written within one tick for equally old.
fn ticks(nanoseconds: i128) -> i128 {
    nanoseconds.div_euclid(100)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Missing {
    Yes,
    No,
}
