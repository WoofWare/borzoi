//! `[<AutoOpen>]` and `[<RequireQualifiedAccess>]` on a library's
//! declarations, where the library's signature file and its source file can
//! disagree about them (#2292). F# reads the signature, while the IL also has
//! the attributes that only the source file writes. The issue's program is the
//! two cells where a module's `[<AutoOpen>]` is only in the source file, or only
//! in the signature.
//!
//! The grid crosses:
//!
//! - what carries the attribute ([`Target`]): a module at the top of a
//!   namespace, inside a module, or sharing its name with a type; a class with
//!   a static member; an exception with one, or an exception abbreviation with
//!   and without; or a union, in a namespace, inside a module, or hidden by the
//!   signature;
//! - which file writes it ([`Written`]);
//! - whose attribute it is ([`Class`]): FSharp.Core's, or one that the library
//!   declares itself under the same full name, which F# ignores.
//!
//! The probe file has a declaration of its own for every name that the library
//! declares. It opens the library's namespace or module and uses the name, so
//! F#'s answer says whether the library's declaration came into scope.
//! Wherever we answer, F# must give the same answer. The manifest records
//! where we don't answer.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use crate::common::corpus_manifest::{check_manifest, regenerate};
use crate::common::use_grade::{FileBuilder, Site};
use crate::common::{
    ensure_fsharp_core_dll, ensure_signature_attrs_fixture_built, fixture_tree,
    invoke_fcs_dump_project_with_refs, parse_fcs_uses_project,
};
use crate::resolve_signatures::project;
use crate::unmodelled_contributor_grid::{agrees, env_of, fcs_at, render_fcs};
use borzoi_oracle_harness::manifest::Manifest;
use borzoi_sema::{Resolution, resolve_project_files};

/// The declaration that carries the attribute.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Target {
    /// `[<AutoOpen>]` on a module of the opened namespace.
    Module,
    /// `[<AutoOpen>]` on a module of the opened module.
    NestedModule,
    /// `[<AutoOpen>]` on a module that shares its name with a type.
    SuffixedModule,
    /// `[<AutoOpen>]` on a class with a static member.
    Class,
    /// `[<AutoOpen>]` on an exception with a static member.
    Exception,
    /// `[<AutoOpen>]` on an abbreviation of an exception with a static member,
    /// which it doesn't bring into scope.
    ExceptionAbbreviation,
    /// The same with a static member of its own, which it does bring in.
    ExceptionAbbreviationWithMember,
    /// `[<RequireQualifiedAccess>]` on a union of the opened namespace.
    Union,
    /// `[<RequireQualifiedAccess>]` on a union of the opened module.
    NestedUnion,
    /// `[<RequireQualifiedAccess>]` on a union whose signature doesn't say that
    /// it's a union, so no `open` brings its cases into scope.
    HiddenUnion,
}

impl Target {
    const ALL: [Target; 10] = [
        Target::Module,
        Target::NestedModule,
        Target::SuffixedModule,
        Target::Class,
        Target::Exception,
        Target::ExceptionAbbreviation,
        Target::ExceptionAbbreviationWithMember,
        Target::Union,
        Target::NestedUnion,
        Target::HiddenUnion,
    ];

    fn is_nested(self) -> bool {
        matches!(self, Target::NestedModule | Target::NestedUnion)
    }

    fn is_union(self) -> bool {
        matches!(
            self,
            Target::Union | Target::NestedUnion | Target::HiddenUnion
        )
    }
}

/// The file or files that write the attribute.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Written {
    Neither,
    Signature,
    Source,
    Both,
}

impl Written {
    const ALL: [Written; 4] = [
        Written::Neither,
        Written::Signature,
        Written::Source,
        Written::Both,
    ];

    fn in_signature(self) -> bool {
        matches!(self, Written::Signature | Written::Both)
    }

    fn in_source(self) -> bool {
        matches!(self, Written::Source | Written::Both)
    }
}

/// Whose attribute it is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Class {
    /// FSharp.Core's, named through an abbreviation from before the library's
    /// own was declared.
    FSharpCore,
    /// The library's own `Microsoft.FSharp.Core.AutoOpenAttribute` or
    /// `RequireQualifiedAccessAttribute`.
    SameName,
}

#[derive(Clone, Copy, Debug)]
struct Cell {
    index: usize,
    target: Target,
    written: Written,
    class: Class,
}

impl Cell {
    fn all() -> Vec<Cell> {
        let mut out = Vec::new();
        for target in Target::ALL {
            for written in Written::ALL {
                for class in [Class::FSharpCore, Class::SameName] {
                    if class == Class::SameName && written == Written::Neither {
                        continue;
                    }
                    out.push(Cell {
                        index: out.len(),
                        target,
                        written,
                        class,
                    });
                }
            }
        }
        out
    }

    /// A cell with an exception, for the abbreviations to name.
    fn an_exception() -> Cell {
        Cell::all()
            .into_iter()
            .find(|cell| cell.target == Target::Exception)
            .expect("a cell with an exception")
    }

    fn label(self) -> String {
        format!("{:?} / {:?} / {:?}", self.target, self.written, self.class)
    }

    fn attribute(self) -> &'static str {
        match (self.class, self.target.is_union()) {
            (Class::FSharpCore, false) => "[<SigAttrs.Real.AutoOpens>]",
            (Class::FSharpCore, true) => "[<SigAttrs.Real.Qualified>]",
            (Class::SameName, false) => "[<Microsoft.FSharp.Core.AutoOpenAttribute>]",
            (Class::SameName, true) => "[<Microsoft.FSharp.Core.RequireQualifiedAccessAttribute>]",
        }
    }

    /// Whether the `open` brings the library's name into scope, as F#'s rule
    /// has it. The test checks that F# agrees.
    fn library_wins(self) -> bool {
        let applies = self.written.in_signature() && self.class == Class::FSharpCore;
        !matches!(
            self.target,
            Target::HiddenUnion | Target::ExceptionAbbreviation
        ) && applies != self.target.is_union()
    }

    /// The library's text for this cell, in its signature file or in its
    /// source file.
    fn library(self, signature: bool) -> String {
        let n = self.index;
        let mut lines: Vec<String> = Vec::new();
        if self.target == Target::SuffixedModule {
            lines.push("type Holder = class end".to_string());
        }
        if match signature {
            true => self.written.in_signature(),
            false => self.written.in_source(),
        } {
            lines.push(self.attribute().to_string());
        }
        match self.target {
            Target::Module | Target::NestedModule | Target::SuffixedModule => {
                lines.push("module Holder =".to_string());
                lines.push(match signature {
                    true => format!("    val value{n}: string"),
                    false => format!("    let value{n} = \"library\""),
                });
                lines.push(format!("    type Type{n} = {{ Library{n}: int }}"));
            }
            Target::Class => {
                lines.push(match signature {
                    true => "type Holder =\n    new: unit -> Holder".to_string(),
                    false => "type Holder() =".to_string(),
                });
                lines.push(match signature {
                    true => format!("    static member value{n}: string"),
                    false => format!("    static member value{n} = \"library\""),
                });
            }
            Target::Exception => {
                lines.push("exception Holder of int with".to_string());
                lines.push(match signature {
                    true => format!("    static member value{n}: string"),
                    false => format!("    static member value{n} = \"library\""),
                });
            }
            Target::ExceptionAbbreviation | Target::ExceptionAbbreviationWithMember => {
                let abbreviated = Cell::an_exception().index;
                let has_member = self.target == Target::ExceptionAbbreviationWithMember;
                let with = if has_member { " with" } else { "" };
                lines.push(format!(
                    "exception Holder = SigAttrs.Cell{abbreviated}.Holder{with}"
                ));
                if has_member {
                    lines.push(match signature {
                        true => format!("    static member value{n}: string"),
                        false => format!("    static member value{n} = \"library\""),
                    });
                }
            }
            Target::HiddenUnion if signature => lines.push("type Holder".to_string()),
            Target::Union | Target::NestedUnion | Target::HiddenUnion => {
                lines.push("type Holder =".to_string());
                lines.push(format!("    | Case{n}"));
                lines.push(format!("    | Rest{n}"));
            }
        }
        let mut out = format!("namespace SigAttrs.Cell{n}\n");
        let indent = if self.target.is_nested() {
            out.push_str("module Outer =\n");
            "    "
        } else {
            ""
        };
        for line in lines {
            for line in line.lines() {
                let _ = writeln!(out, "{indent}{line}");
            }
        }
        out
    }

    /// Append the cell's uses to the probe file, whose head declares the names
    /// again.
    fn uses(self, file: &mut FileBuilder, sites: &mut Vec<Site>) {
        let n = self.index;
        let outer = if self.target.is_nested() {
            ".Outer"
        } else {
            ""
        };
        file.line(&format!("module Use{n} ="));
        file.line(&format!("    open SigAttrs.Cell{n}{outer}"));
        let mut probe = |line: String, name: String, what: &str| {
            file.probe(&line, &name, format!("{} / {what}", self.label()), sites);
        };
        if self.target.is_union() {
            probe(
                format!("    let made = Case{n}"),
                format!("Case{n}"),
                "expression",
            );
            probe(
                format!("    let matched x = match x with Case{n} -> 1 | _ -> 0"),
                format!("Case{n}"),
                "pattern",
            );
        } else {
            // An abbreviation without a member of its own could only bring in
            // the exception's.
            let member = match self.target {
                Target::ExceptionAbbreviation => Cell::an_exception().index,
                _ => n,
            };
            probe(
                format!("    let used = value{member}"),
                format!("value{member}"),
                "value",
            );
            if matches!(
                self.target,
                Target::Module | Target::NestedModule | Target::SuffixedModule
            ) {
                probe(
                    format!("    let typed (x: Type{n}) = ()"),
                    format!("Type{n}"),
                    "type",
                );
            }
        }
    }
}

/// The library's signature file and source file.
fn library() -> (String, String) {
    let text = |signature: bool| {
        let own = |name: &str| match signature {
            true => format!(
                "type {name}Attribute =\n    inherit System.Attribute\n    new: unit -> {name}Attribute\n"
            ),
            false => format!("type {name}Attribute() =\n    inherit System.Attribute()\n"),
        };
        let mut out = format!(
            "namespace SigAttrs.Real\n\
             type AutoOpens = Microsoft.FSharp.Core.AutoOpenAttribute\n\
             type Qualified = Microsoft.FSharp.Core.RequireQualifiedAccessAttribute\n\
             namespace Microsoft.FSharp.Core\n{}{}",
            own("AutoOpen"),
            own("RequireQualifiedAccess"),
        );
        for cell in Cell::all() {
            out.push_str(&cell.library(signature));
        }
        // Two abbreviations of one compiled name, and two generic ones, for the
        // comparison of the reader with F#.
        out.push_str(
            "namespace SigAttrs.Twice\n\
             [<SigAttrs.Real.AutoOpens; CompiledName(\"Same\")>]\n\
             type First = System.DateTime\n\
             [<CompiledName(\"Same\")>]\n\
             type Second = System.TimeSpan\n\
             [<SigAttrs.Real.AutoOpens; CompiledName(\"Pair\")>]\n\
             type Third<'a> = System.Collections.Generic.List<'a>\n\
             [<CompiledName(\"Pair\")>]\n\
             type Fourth<'a> = 'a[]\n",
        );
        out
    };
    (text(true), text(false))
}

/// The library, built.
pub(crate) fn fixture() -> &'static Path {
    let (signature, source) = library();
    ensure_signature_attrs_fixture_built(&signature, &source)
}

#[test]
fn an_open_goes_by_the_librarys_signature() {
    let fixture = fixture();

    let mut file = FileBuilder::new(0);
    let mut sites = Vec::new();
    file.line("module App");
    let cells = Cell::all();
    for cell in &cells {
        let n = cell.index;
        file.line(&format!("let value{n} = 1"));
        file.line(&format!("type Type{n} = {{ Own{n}: int }}"));
        file.line(&format!("type Union{n} = | Case{n} | Other{n}"));
    }
    let mut expected = Vec::new();
    for cell in &cells {
        cell.uses(&mut file, &mut sites);
        expected.resize(sites.len(), cell.library_wins());
    }

    let files = [("App.fs", file.text.as_str())];
    let (_, written) = fixture_tree("signature_attribute_grid", &files);
    let paths: Vec<PathBuf> = written.iter().map(|(p, _)| p.clone()).collect();
    let json = invoke_fcs_dump_project_with_refs(&[paths[0].as_path()], &[fixture]);
    let fcs = parse_fcs_uses_project(&json, &written);
    let fsharp_core = ensure_fsharp_core_dll();
    let env = env_of(&[fsharp_core.as_path(), fixture as &Path]);
    let proj = resolve_project_files(&project(&files), &env);

    let mut failures = Vec::new();
    let mut entries = Vec::new();
    for (site, library_wins) in sites.iter().zip(expected) {
        let theirs = fcs_at(&fcs[0], site.range);
        let rendered = render_fcs(theirs);
        if theirs.is_none() {
            failures.push(format!("{}: F# reports no use", site.label));
        }
        if theirs.is_some_and(|u| u.decl.is_none()) != library_wins {
            failures.push(format!(
                "{}: the library should be F#'s answer: {library_wins}, but F# says {rendered}",
                site.label
            ));
        }
        let ours = proj
            .file(0)
            .resolution_at(site.range)
            .filter(|r| !matches!(r, Resolution::Deferred(_) | Resolution::Unresolved));
        let verdict = match ours {
            None => "no answer",
            Some(res) => {
                if !theirs.is_some_and(|u| agrees(&env, &proj, &paths, 0, res, u)) {
                    failures.push(format!("{}: F# says {rendered}, ours {res:?}", site.label));
                }
                "answered"
            }
        };
        let whose = if library_wins { "library" } else { "file" };
        entries.push(format!("{} | {whose} | {verdict}", site.label));
    }
    let errors: Vec<_> = fcs.iter().flat_map(|f| &f.errors).collect();
    assert!(errors.is_empty(), "the probe file has errors: {errors:?}");
    assert!(
        failures.is_empty(),
        "{} of {} uses are wrong:\n{}",
        failures.len(),
        sites.len(),
        failures.join("\n")
    );
    check_manifest(
        "signature_attribute_grid",
        &Manifest::from_entries(entries).expect("manifest entries"),
        &regenerate("signature_attribute_grid::"),
    );
}
