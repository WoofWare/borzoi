//! A closed, FCS-graded table of **`Type.Name` patterns over referenced
//! types**: what the head and the whole path resolve to, and whether the
//! pattern under an applied head binds.
//!
//! FCS reads a dotted pattern head through `ResolvePatternLongIdentPrim`:
//! `tyconSearch` first, which tries every type of the head's name in scope
//! latest first and takes the first that has a union case or a field of the
//! last segment's name, and a module search only if that finds nothing. It
//! records the type at the head and the case or field over the whole path.
//!
//! Each [`Cell`] is one row:
//!
//! - the head's [`Kind`]: an enum, a class with a literal field, or an F#
//!   union (FSharp.Core's `Choice` and `Option`), with an error-level
//!   `[<Obsolete>]` on the enum and on its field, and fields that are no
//!   literal (an enum's `value__`, a `static readonly`);
//! - how the head is [`Reached`]: an explicit `open`, the enclosing
//!   namespace (and a child of it), an implicit open, or the root;
//! - what else supplies the same head ([`Rival`]): nothing, a project module
//!   (with a literal of the name, or with one where the enum lacks it), a
//!   project type with or without the name, or a second `open` of a
//!   namespace: a later one with or without it, or an earlier one with it;
//! - the [`Form`] of the pattern: nullary, or applied to a binder.
//!
//! The referenced types are the BCL's (`System.DayOfWeek`, `Int32`) and
//! FSharp.Core's, and those of a C# fixture written from [`fixture`]
//! (`tests/fixtures/enum_head_env`). Every site is held to
//! certain-implies-exact against FCS's record ([`wrong`]); an answer in a
//! referenced assembly is graded from `Graded::record_use` and
//! `Graded::resolution` with [`agrees`], since `use_grade`'s own verdict
//! reads every referenced target as a decline. Each site's FCS answer and
//! ours, with the full name each names and the guard that declined, is
//! pinned in `tests/manifests/enum_pattern_head_grid.txt`.

use crate::common::corpus_manifest::{check_manifest, regenerate};
use crate::common::use_grade::{FileBuilder, Graded, GradedProject, Site, grade_project_with_refs};
use crate::common::{
    ensure_enum_head_fixture_built, ensure_fsharp_core_dll, ensure_system_runtime_dll,
};
use crate::unmodelled_contributor_grid::{agrees, env_of};
use borzoi_cst::syntax::TextRange;
use borzoi_oracle_harness::manifest::Manifest;
use borzoi_sema::{AssemblyEnv, Resolution};
use std::collections::HashMap;

/// The fixture assembly's source. Its namespaces are the rows' reachings:
/// `EhOpen` is opened explicitly, `EhEnc` encloses the use, the
/// `Microsoft.FSharp.Core` types are implicitly opened, and the global ones
/// sit at the root. `EhOther` and `EhLack` are the second opens, with and
/// without the probed name.
///
/// Each [`Rival`] probes its own enum, `Hue{n}` for the rival's index `n`,
/// so a rival's project declaration of that name reaches no other row.
fn fixture() -> String {
    let mut open = String::new();
    let mut other = String::new();
    let mut lack = String::new();
    for (n, rival) in Rival::ALL.into_iter().enumerate() {
        open.push_str(&format!("    public enum Hue{n} {{ Red, Green }}\n"));
        match rival {
            Rival::LaterOpenWith | Rival::EarlierOpenWith => {
                other.push_str(&format!("    public enum Hue{n} {{ Red, Blue }}\n"));
            }
            Rival::LaterOpenWithout => {
                lack.push_str(&format!("    public enum Hue{n} {{ Blue, Pink }}\n"));
            }
            _ => {}
        }
    }
    format!(
        r#"using System;

namespace EhOpen
{{
{open}    public static class Limits {{ public const int Top = 7; public static readonly int Ro = 2; }}
    [Obsolete("e", true)] public enum Banned {{ A, B }}
    public enum Partly {{ [Obsolete("e", true)] A, B }}
}}

namespace EhOther
{{
{other}}}

namespace EhLack
{{
{lack}}}

namespace EhEnc
{{
    public enum Shade {{ Dark, Light }}
    public static class Bounds {{ public const int Low = 1; }}
}}

namespace Microsoft.FSharp.Core
{{
    public enum EhTint {{ Pale, Deep }}
    public static class EhLimit {{ public const int Mid = 4; }}
}}

public enum EhRootHue {{ Warm, Cool }}
public static class EhRootBounds {{ public const int High = 9; }}
"#
    )
}

/// What the head names.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Enum,
    /// An enum carrying an error-level `[<Obsolete>]`.
    ObsoleteEnum,
    /// An enum whose probed field carries an error-level `[<Obsolete>]`.
    ObsoleteField,
    /// The field beside [`Kind::ObsoleteField`]'s, which carries none.
    BesideObsoleteField,
    /// A field that is no literal: an enum's `value__`, or a class's
    /// `static readonly`.
    NonLiteral,
    /// A class with a literal field.
    Literal,
    /// An F# union.
    Union,
}

impl Kind {
    fn tag(self) -> &'static str {
        match self {
            Kind::Enum => "enum",
            Kind::ObsoleteEnum => "obsoleteEnum",
            Kind::ObsoleteField => "obsoleteField",
            Kind::BesideObsoleteField => "besideObsoleteField",
            Kind::NonLiteral => "nonLiteral",
            Kind::Literal => "literal",
            Kind::Union => "union",
        }
    }
}

/// How the head's type is in scope at the use.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Reached {
    /// `open` of its namespace.
    ExplicitOpen,
    /// The use sits in the type's namespace.
    Enclosing,
    /// The use sits in a child of the type's namespace, which FCS does not
    /// open (`ImplicitlyOpenOwnNamespace` opens the use's own path alone):
    /// these rows pin a head out of scope.
    EnclosingChild,
    /// One of F#'s implicitly opened namespaces. FCS opens FSharp.Core's own
    /// namespaces there (`AddCcuToTcEnv`), not another assembly's types in
    /// them, so the fixture's rows pin a head out of scope and the
    /// FSharp.Core unions are the ones an implicit open reaches.
    ImplicitOpen,
    /// The global namespace.
    Root,
}

impl Reached {
    fn tag(self) -> &'static str {
        match self {
            Reached::ExplicitOpen => "explicitOpen",
            Reached::Enclosing => "enclosing",
            Reached::EnclosingChild => "enclosingChild",
            Reached::ImplicitOpen => "implicitOpen",
            Reached::Root => "root",
        }
    }
}

/// What else supplies the head's name at the use.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Rival {
    None,
    /// A project module of the head's name, without the probed name.
    Module,
    /// A project module of the head's name with a literal of the probed name,
    /// which the enum has too: FCS's type search finds the enum first.
    ModuleWithLiteral,
    /// A project module of the head's name with a literal of the probed name
    /// (`Blue`), which the enum lacks: the module search decides.
    ModuleOnlyLiteral,
    /// A project union of the head's name with a case of the probed name.
    TypeWith,
    /// A project union of the head's name without one.
    TypeWithout,
    /// A later `open` of a namespace whose type of the head's name has the
    /// probed name (`EhOther`).
    LaterOpenWith,
    /// A later `open` of one whose type lacks it (`EhLack`).
    LaterOpenWithout,
    /// An earlier `open` of one whose type has it (`EhOther`).
    EarlierOpenWith,
}

impl Rival {
    fn tag(self) -> &'static str {
        match self {
            Rival::None => "none",
            Rival::Module => "module",
            Rival::ModuleWithLiteral => "moduleWithLiteral",
            Rival::ModuleOnlyLiteral => "moduleOnlyLiteral",
            Rival::TypeWith => "typeWith",
            Rival::TypeWithout => "typeWithout",
            Rival::LaterOpenWith => "laterOpenWith",
            Rival::LaterOpenWithout => "laterOpenWithout",
            Rival::EarlierOpenWith => "earlierOpenWith",
        }
    }

    const ALL: [Rival; 9] = [
        Rival::None,
        Rival::Module,
        Rival::ModuleWithLiteral,
        Rival::ModuleOnlyLiteral,
        Rival::TypeWith,
        Rival::TypeWithout,
        Rival::LaterOpenWith,
        Rival::LaterOpenWithout,
        Rival::EarlierOpenWith,
    ];
}

/// The pattern's shape.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Form {
    /// `Type.Name -> …`
    Nullary,
    /// `Type.Name x -> ignore x`
    Applied,
}

impl Form {
    const ALL: [Form; 2] = [Form::Nullary, Form::Applied];

    fn tag(self) -> &'static str {
        match self {
            Form::Nullary => "nullary",
            Form::Applied => "applied",
        }
    }
}

/// One row of the table.
struct Cell {
    kind: Kind,
    reached: Reached,
    rival: Rival,
    form: Form,
    /// The namespace the use sits in.
    namespace: &'static str,
    /// The `open`s before the use, in order.
    opens: &'static [&'static str],
    /// The probed path, `Type.Name`.
    path: String,
    /// A label distinguishing two rows of one kind and reaching.
    variant: &'static str,
}

impl Cell {
    fn label(&self) -> String {
        format!(
            "{}{}/{}/{}/{}",
            self.kind.tag(),
            self.variant,
            self.reached.tag(),
            self.rival.tag(),
            self.form.tag()
        )
    }

    /// Every row: each head with no rival in both forms, and an explicitly
    /// opened enum against every rival, [`Rival::None`] among them.
    fn all() -> Vec<Cell> {
        // (kind, reached, namespace, opens, path, variant)
        type Head = (
            Kind,
            Reached,
            &'static str,
            &'static [&'static str],
            &'static str,
            &'static str,
        );
        let heads: [Head; 18] = [
            (
                Kind::Enum,
                Reached::ExplicitOpen,
                "EhUse",
                &["System"],
                "DayOfWeek.Monday",
                "Bcl",
            ),
            (
                Kind::Enum,
                Reached::Enclosing,
                "EhEnc",
                &[],
                "Shade.Dark",
                "",
            ),
            (
                Kind::Enum,
                Reached::EnclosingChild,
                "EhEnc.Child",
                &[],
                "Shade.Dark",
                "",
            ),
            (
                Kind::Enum,
                Reached::ImplicitOpen,
                "EhUse",
                &[],
                "EhTint.Pale",
                "",
            ),
            (
                Kind::Enum,
                Reached::Root,
                "EhUse",
                &[],
                "EhRootHue.Warm",
                "",
            ),
            (
                Kind::ObsoleteEnum,
                Reached::ExplicitOpen,
                "EhUse",
                &["EhOpen"],
                "Banned.A",
                "",
            ),
            (
                Kind::ObsoleteField,
                Reached::ExplicitOpen,
                "EhUse",
                &["EhOpen"],
                "Partly.A",
                "",
            ),
            (
                Kind::BesideObsoleteField,
                Reached::ExplicitOpen,
                "EhUse",
                &["EhOpen"],
                "Partly.B",
                "",
            ),
            (
                Kind::Literal,
                Reached::ExplicitOpen,
                "EhUse",
                &["EhOpen"],
                "Limits.Top",
                "",
            ),
            (
                Kind::NonLiteral,
                Reached::ExplicitOpen,
                "EhUse",
                &["EhOpen"],
                "Limits.Ro",
                "Static",
            ),
            (
                Kind::NonLiteral,
                Reached::ExplicitOpen,
                "EhUse",
                &["EhOpen"],
                "Partly.value__",
                "Instance",
            ),
            (
                Kind::Literal,
                Reached::ExplicitOpen,
                "EhUse",
                &["System"],
                "Int32.MaxValue",
                "Bcl",
            ),
            (
                Kind::Literal,
                Reached::Enclosing,
                "EhEnc",
                &[],
                "Bounds.Low",
                "",
            ),
            (
                Kind::Literal,
                Reached::ImplicitOpen,
                "EhUse",
                &[],
                "EhLimit.Mid",
                "",
            ),
            (
                Kind::Literal,
                Reached::Root,
                "EhUse",
                &[],
                "EhRootBounds.High",
                "",
            ),
            (
                Kind::Union,
                Reached::ImplicitOpen,
                "EhUse",
                &[],
                "Choice.Choice1Of2",
                "Choice",
            ),
            (
                Kind::Union,
                Reached::ImplicitOpen,
                "EhUse",
                &[],
                "Option.None",
                "Option",
            ),
            (
                Kind::Union,
                Reached::ExplicitOpen,
                "EhUse",
                &["Microsoft.FSharp.Core"],
                "Choice.Choice1Of2",
                "Choice",
            ),
        ];
        let mut out = Vec::new();
        for (kind, reached, namespace, opens, path, variant) in heads {
            for form in Form::ALL {
                out.push(Cell {
                    kind,
                    reached,
                    rival: Rival::None,
                    form,
                    namespace,
                    opens,
                    path: path.to_string(),
                    variant,
                });
            }
        }
        for (n, rival) in Rival::ALL.into_iter().enumerate() {
            let opens: &'static [&'static str] = match rival {
                Rival::LaterOpenWith => &["EhOpen", "EhOther"],
                Rival::LaterOpenWithout => &["EhOpen", "EhLack"],
                Rival::EarlierOpenWith => &["EhOther", "EhOpen"],
                _ => &["EhOpen"],
            };
            for form in Form::ALL {
                out.push(Cell {
                    kind: Kind::Enum,
                    reached: Reached::ExplicitOpen,
                    rival,
                    form,
                    namespace: "EhUse",
                    opens,
                    path: match rival {
                        Rival::ModuleOnlyLiteral => format!("Hue{n}.Blue"),
                        _ => format!("Hue{n}.Red"),
                    },
                    variant: "",
                });
            }
        }
        out
    }

    /// The project declaration the rival writes inside the use's module, if
    /// any.
    fn rival_decl(&self) -> Option<String> {
        let (head, name) = self.path.split_once('.').expect("a dotted path");
        match self.rival {
            Rival::Module => Some(format!("module {head} =\n    let z = 1")),
            Rival::ModuleWithLiteral | Rival::ModuleOnlyLiteral => Some(format!(
                "module {head} =\n    [<Literal>]\n    let {name} = 3"
            )),
            Rival::TypeWith => Some(format!("type {head} =\n    | Red\n    | Blue")),
            Rival::TypeWithout => Some(format!("type {head} =\n    | Blue\n    | Pink")),
            _ => None,
        }
    }

    fn write(&self, i: usize, f: &mut FileBuilder, c: &mut Collected) {
        f.line(&format!("namespace {}", self.namespace));
        for open in self.opens {
            f.line(&format!("open {open}"));
        }
        f.line(&format!("module M{i} ="));
        let ind = "    ";
        if let Some(decl) = self.rival_decl() {
            for l in decl.lines() {
                f.line(&format!("{ind}{l}"));
            }
        }
        let label = self.label();
        let path = self.path.as_str();
        match self.form {
            Form::Nullary => {
                let line = format!("{ind}let p b = match b with {path} -> 0 | _ -> 1");
                c.path_sites(f, &line, path, &label);
                f.line(&line);
            }
            Form::Applied => {
                f.line(&format!("{ind}let x = 1"));
                let line = format!("{ind}let p b = match b with {path} x -> ignore x | _ -> ()");
                c.path_sites(f, &line, path, &label);
                c.binders
                    .push(word_site(f, &line, "x", 0, format!("{label}/binder")));
                c.sites
                    .push(word_site(f, &line, "x", 1, format!("{label}/use")));
                f.line(&line);
            }
        }
    }
}

/// Sites and binders collected while writing the cells.
#[derive(Default)]
struct Collected {
    sites: Vec<Site>,
    binders: Vec<Site>,
    /// The site of each path's last segment, to the site of the whole path:
    /// FCS records a referenced field over the whole path.
    whole_of: HashMap<String, String>,
}

impl Collected {
    /// A site for each segment of `path` in `line` (the next line `f`
    /// appends), `{label}/{n}`, and one for the whole path, `{label}/whole`.
    fn path_sites(&mut self, f: &FileBuilder, line: &str, path: &str, label: &str) {
        let base = f.text.len() + line.find(path).expect("path occurs in its line");
        let site = |from: usize, len: usize, label: String| Site {
            file: f.index,
            range: TextRange::new(
                u32::try_from(from).unwrap().into(),
                u32::try_from(from + len).unwrap().into(),
            ),
            label,
        };
        let segments: Vec<&str> = path.split('.').collect();
        let mut offset = 0;
        for (n, seg) in segments.iter().enumerate() {
            self.sites
                .push(site(base + offset, seg.len(), format!("{label}/{n}")));
            offset += seg.len() + 1;
        }
        let whole = format!("{label}/whole");
        self.whole_of
            .insert(format!("{label}/{}", segments.len() - 1), whole.clone());
        self.sites.push(site(base, path.len(), whole));
    }
}

/// The site of the `nth` whole-word occurrence of `word` in `line`, once
/// `line` is the next line `f` appends.
fn word_site(f: &FileBuilder, line: &str, word: &str, nth: usize, label: String) -> Site {
    let is_ident = |c: char| c.is_alphanumeric() || c == '_' || c == '\'';
    let at = line
        .match_indices(word)
        .filter(|&(i, _)| {
            !line[..i].chars().next_back().is_some_and(is_ident)
                && !line[i + word.len()..].chars().next().is_some_and(is_ident)
        })
        .nth(nth)
        .unwrap_or_else(|| panic!("{word:?} occurs {} times in {line:?}", nth + 1))
        .0;
    let start = f.text.len() + at;
    Site {
        file: f.index,
        range: TextRange::new(
            u32::try_from(start).unwrap().into(),
            u32::try_from(start + word.len()).unwrap().into(),
        ),
        label,
    }
}

/// FCS's diagnostics that judge a use rather than resolve it: an
/// error-level `[<Obsolete>]` (FS0101), a type mismatch (FS0001), and the
/// wrong number of arguments under a head it resolved (FS0019 and FS0725 for
/// a union case, FS3191 for a literal). With these alone at a site, FCS's
/// record there is its resolution.
fn record_is_resolution(g: &Graded) -> bool {
    g.errors
        .iter()
        .all(|&n| matches!(n, 1 | 19 | 101 | 725 | 3191))
}

/// The walk's answer at a site when it names a referenced assembly's
/// entity, member or union case.
fn assembly_answer(g: &Graded) -> Option<Resolution> {
    g.resolution.filter(|r| {
        matches!(
            r,
            Resolution::Entity(_) | Resolution::Member { .. } | Resolution::UnionCase { .. }
        )
    })
}

/// We commit a site to anything but FCS's resolution there. An answer in a
/// referenced assembly at a path's last segment, where FCS records nothing,
/// is graded against FCS's record over the whole path.
fn wrong(g: &Graded, whole: Option<&Graded>, env: &AssemblyEnv, graded: &GradedProject) -> bool {
    use crate::common::use_grade::OurVerdict;
    if let Some(res) = assembly_answer(g) {
        let reading = match (&g.record_use, whole) {
            (None, Some(whole)) => whole,
            _ => g,
        };
        return !(record_is_resolution(reading)
            && reading
                .record_use
                .as_ref()
                .is_some_and(|u| agrees(env, &graded.proj, &graded.paths, 0, res, u)));
    }
    match &g.ours {
        OurVerdict::Declined => false,
        OurVerdict::Committed(f, r) => !(record_is_resolution(g) && g.record == Some((*f, *r))),
    }
}

/// FCS's column: whether it resolves the site and to what.
fn fcs_column(g: &Graded) -> String {
    let Some(u) = g.record_use.as_ref() else {
        return "unrecorded".to_string();
    };
    let what = match (&u.decl, &u.full_name) {
        (Some(_), _) => "project".to_string(),
        (None, Some(name)) => format!("{} {name}", u.kind.as_deref().unwrap_or("?")),
        (None, None) => "?".to_string(),
    };
    if g.errors.is_empty() {
        what
    } else {
        format!("{what} errors {:?}", g.errors)
    }
}

/// Our column: what we commit, or the guard that declined at `range`, the
/// site's.
fn our_column(g: &Graded, env: &AssemblyEnv, graded: &GradedProject, range: TextRange) -> String {
    use crate::common::use_grade::OurVerdict;
    match (g.resolution, &g.ours) {
        (Some(Resolution::Entity(h)), _) => format!("entity {}", env.entity_full_name(h)),
        (Some(Resolution::Member { parent, idx }), _) => format!(
            "member {}.{}",
            env.entity_full_name(parent),
            env.member_display_name(parent, idx)
        ),
        (Some(Resolution::UnionCase { union, case }), _) => format!(
            "unioncase {}.{}",
            env.entity_full_name(union),
            env.union_case_name(union, case)
        ),
        (_, OurVerdict::Committed(..)) => "project".to_string(),
        (_, OurVerdict::Declined) => match graded.proj.file(0).decline_site(range) {
            Some(site) => format!("decline {}@{}", site.cause.label(), site.tier.label()),
            None => "decline".to_string(),
        },
    }
}

#[test]
fn enum_pattern_heads_agree_with_fcs() {
    let cells = Cell::all();
    let mut main = FileBuilder::new(0);
    let mut c = Collected::default();
    for (i, cell) in cells.iter().enumerate() {
        cell.write(i, &mut main, &mut c);
    }
    let fixture = ensure_enum_head_fixture_built(&fixture());
    let runtime = ensure_system_runtime_dll();
    let netstandard = runtime.parent().expect("ref dir").join("netstandard.dll");
    let fsharp_core = ensure_fsharp_core_dll();
    let env = env_of(&[&fsharp_core, &runtime, &netstandard, fixture]);
    let sources = vec![("main.fs", main.text)];
    let graded = grade_project_with_refs("ephg", &sources, &c.sites, &c.binders, &env, &[fixture]);
    let by_label: HashMap<&str, &Graded> =
        graded.sites.iter().map(|g| (g.label.as_str(), g)).collect();
    let ranges: HashMap<&str, TextRange> = c
        .sites
        .iter()
        .map(|s| (s.label.as_str(), s.range))
        .collect();
    let report = std::env::var_os("BORZOI_GRID_REPORT").is_some();
    let mut failures: Vec<String> = Vec::new();
    let mut entries: Vec<String> = Vec::new();
    for g in &graded.sites {
        let whole = c
            .whole_of
            .get(&g.label)
            .and_then(|w| by_label.get(w.as_str()).copied());
        let ours = our_column(g, &env, &graded, ranges[g.label.as_str()]);
        let fcs = fcs_column(g);
        if report {
            eprintln!("  {:<60} fcs {fcs} | ours {ours}", g.label);
        }
        if wrong(g, whole, &env, &graded) {
            failures.push(format!("[{}] FCS {fcs} | we gave {ours}", g.label));
        }
        entries.push(format!("{}\tfcs {fcs} | ours {ours}", g.label));
    }
    for b in &graded.binders {
        match (b.fcs_binds, b.walk_interns, b.walk_opaque) {
            (false, true, _) => failures.push(format!(
                "[{}] FCS abandons it; the walk interns it",
                b.label
            )),
            (false, false, false) => failures.push(format!(
                "[{}] FCS abandons it; the walk does not decline it",
                b.label
            )),
            _ => {}
        }
        let fcs = if b.fcs_binds { "binds" } else { "abandons" };
        let ours = if b.walk_interns {
            "interns"
        } else {
            "declines"
        };
        entries.push(format!("{}\tfcs {fcs} | ours {ours}", b.label));
    }
    failures.extend(graded.completeness_failures.iter().cloned());
    assert!(
        failures.is_empty(),
        "{} failure(s):\n{}",
        failures.len(),
        failures.join("\n")
    );
    let manifest = Manifest::from_entries(entries).expect("manifest entries");
    check_manifest(
        "enum_pattern_head_grid",
        &manifest,
        &regenerate("enum_pattern_head_grid::enum_pattern_heads_agree_with_fcs"),
    );
}
