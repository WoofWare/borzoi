//! Properties and literals of a library that `[<CompiledName>]` renames,
//! compared with F#.
//!
//! F# code goes on using the name in the source, which the compiled property
//! or field doesn't have. Two members can also swap names, so that each name is
//! in the metadata and is another member's. The tests therefore compare what
//! tells the members apart: their types.
//!
//! - [`each_name_has_its_own_type`] compares every property and literal of the
//!   library (`tests/fixtures/renamed_members_env`).
//! - [`each_use_goes_to_the_member_that_fsharp_names`] uses the names, F#'s and
//!   the compiled ones. Some of the types and modules hide an older one that has
//!   the same names, and one inherits from a type that has them.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use borzoi_assembly::{Access, Ecma335Assembly, EcmaView, Entity, EntityKind, Member};
use borzoi_cst::parser::parse;
use borzoi_cst::syntax::{AstNode, ImplFile, TextRange, TextSize};
use borzoi_sema::{
    AssemblyEnv, PrecedingTypes, ProjectItems, Resolution, SyntaxRecovery, infer_file, resolve_file,
};

use crate::common::type_writer::{Binding, TypeWriter};
use crate::common::{
    FcsLibraryMember, ensure_renamed_members_built, ensure_system_runtime_dll, fixture_file,
    fsharp_core_bytes, invoke_fcs_dump_with_refs, parse_fcs_uses, try_fcs_library_members,
    try_invoke_fcs_dump_with_refs,
};

/// Visit `entity` and what is in it. The types in a union are the compiler's,
/// one for each case, and F# doesn't list them.
fn walk<'a>(entity: &'a Entity, path: &[String], each: &mut impl FnMut(&[String], &'a Entity)) {
    let mut path = path.to_vec();
    // With the suffix that counts type parameters, so that `T` and `T<'a>` are
    // two.
    path.push(
        entity
            .metadata_name
            .as_ref()
            .unwrap_or(&entity.name)
            .clone(),
    );
    each(&path, entity);
    if entity.kind == EntityKind::Union {
        return;
    }
    for nested in &entity.nested_types {
        walk(nested, &path, each);
    }
}

/// The types of the public properties and literals, by the type or module and
/// the F# name. An indexer has the type of what it gives back.
type Types = BTreeMap<(String, String), BTreeSet<String>>;

/// What the reader has of a library.
#[derive(Default)]
struct Read {
    types: Types,
    /// The names that it says it couldn't read.
    skipped: BTreeSet<(String, String)>,
    /// The types whose members it doesn't give.
    withheld: BTreeSet<String>,
}

impl Read {
    fn is_unread(&self, name: &(String, String)) -> bool {
        self.withheld.contains(&name.0) || self.skipped.contains(name)
    }
}

fn ours(dll: &Path) -> Read {
    let bytes = std::fs::read(dll).expect("read the library");
    let view = Ecma335Assembly::parse(&bytes).expect("parse the library");
    let mut out = Read::default();
    for entity in &view
        .enumerate_type_defs()
        .expect("read the library's types")
    {
        walk(entity, &entity.namespace, &mut |path, e| {
            let path = path.join(".");
            if e.members_withheld {
                out.withheld.insert(path.clone());
            }
            for s in &e.skipped_members {
                out.skipped.insert((path.clone(), s.name.clone()));
            }
            for m in &e.members {
                let (name, source_name, ty, access) = match m {
                    // A record's or an exception's field, and an enum's case.
                    Member::Field(f) if e.kind == EntityKind::Module => {
                        (&f.name, &f.source_name, &f.ty, f.access)
                    }
                    Member::Property(p) => (&p.name, &p.source_name, &p.ty, p.access),
                    _ => continue,
                };
                if access == Access::Public {
                    let key = (path.clone(), source_name.as_ref().unwrap_or(name).clone());
                    out.types
                        .entry(key)
                        .or_default()
                        .insert(TypeWriter::default().write(ty, Binding::Function));
                }
            }
        });
    }
    out
}

/// F#'s public properties and literals.
fn fsharps_members(dll: &Path, others: &[&Path]) -> Result<Vec<FcsLibraryMember>, String> {
    let anchor = fixture_file("renamed_members_anchor", "module Anchor\n");
    let mut members = try_fcs_library_members(&anchor, dll, others)?;
    members.retain(|m| {
        m.is_public && !m.is_extension && matches!(m.kind.as_str(), "property" | "literal")
    });
    Ok(members)
}

fn key(m: &FcsLibraryMember) -> (String, String) {
    (m.path.join("."), m.name.clone())
}

fn types_of(members: &[FcsLibraryMember]) -> Types {
    let mut out = Types::new();
    for m in members {
        out.entry(key(m)).or_default().insert(m.ty.clone());
    }
    out
}

/// A row of the metadata tables (`fcs-dump`'s `metadata-members` kind).
#[derive(serde::Deserialize)]
#[serde(rename_all = "PascalCase")]
struct MetadataMember {
    path: Vec<String>,
    kind: String,
    name: String,
    accessors: Vec<String>,
}

/// The members of `fsharps` that have another name in the metadata of `dll`,
/// which .NET's own reader reads. F# gives a property's accessor for its
/// compiled name, and the tables have the property that the accessor is of.
fn renamed<'a>(dll: &Path, fsharps: &'a [FcsLibraryMember]) -> Vec<&'a FcsLibraryMember> {
    #[derive(serde::Deserialize)]
    #[serde(rename_all = "PascalCase")]
    struct Reply {
        members: Vec<MetadataMember>,
    }
    let anchor = fixture_file("renamed_members_anchor", "module Anchor\n");
    let reply = try_invoke_fcs_dump_with_refs("metadata-members", &anchor, &[dll])
        .expect("read the metadata tables");
    let reply: Reply = serde_json::from_str(&reply).expect("the shape of metadata-members");
    let mut properties: BTreeMap<(&[String], &str), BTreeSet<&str>> = BTreeMap::new();
    let mut events = BTreeSet::new();
    for m in &reply.members {
        match m.kind.as_str() {
            "property" => {
                for accessor in &m.accessors {
                    properties
                        .entry((&m.path, accessor))
                        .or_default()
                        .insert(&m.name);
                }
            }
            "event" => {
                events.insert((m.path.as_slice(), m.name.as_str()));
            }
            _ => {}
        }
    }
    fsharps
        .iter()
        .filter(|m| match m.kind.as_str() {
            "literal" => m.compiled_name != m.name,
            _ => match properties.get(&(m.path.as_slice(), m.compiled_name.as_str())) {
                Some(names) => names.iter().any(|name| *name != m.name),
                // F# reads a `CLIEvent` as a property. Any other accessor
                // without a property lost its own to another's.
                None => !events.contains(&(m.path.as_slice(), m.name.as_str())),
            },
        })
        .collect()
}

/// What the reader makes of each renamed member of a library: whether it has
/// F#'s type under F#'s name, or says that it couldn't read it. Anything else
/// is an error.
fn grade_renamed(
    dll: &Path,
    ours: &Read,
    fsharps: &[FcsLibraryMember],
) -> BTreeMap<(String, String), Result<&'static str, String>> {
    let types = types_of(fsharps);
    renamed(dll, fsharps)
        .into_iter()
        .map(|m| {
            let name = key(m);
            let theirs = &types[&name];
            let grade = match ours.types.get(&name) {
                Some(ours) if ours == theirs => Ok("agrees"),
                None if ours.is_unread(&name) => Ok("unread"),
                ours => Err(format!("ours {ours:?}, F#'s {theirs:?}")),
            };
            (name, grade)
        })
        .collect()
}

/// The library, and the reference assembly that the build makes of it, which
/// leaves out what other assemblies can't use.
fn dlls() -> [PathBuf; 2] {
    let dll = ensure_renamed_members_built();
    let project = dll
        .ancestors()
        .find(|dir| dir.join("Library.fs").exists())
        .expect("the project's folder");
    let reference = project.join("obj/Release/net10.0/ref/RenamedMembers.dll");
    [dll.to_path_buf(), reference]
}

/// The renamed members of the library, by names in `Ren`, that the reader says it
/// couldn't read, since they share a compiled name.
const UNREAD: [&str; 20] = [
    "New.BothRead.A",
    "New.BothRead.B",
    "New.Crowded.First",
    "New.Crowded.Second",
    "New.CrowdedOf`1.First",
    "New.CrowdedOf`1.Second",
    "New.Hiding.Reads",
    "New.Inheriting.A",
    "New.Inheriting.B",
    "New.Inheriting.Reads",
    "New.Merged.Reads",
    "New.Merged.Writes",
    "New.MergedOther.Reads",
    "New.MergedOther.Writes",
    "New.SameType.Reads",
    "New.SameType.Writes",
    "New.SharedLiterals.One",
    "New.SharedLiterals.Two",
    "New.Taken.P",
    "New.Taken.Q",
];

/// The other renamed members, which have F#'s type under F#'s name.
const AGREE: [&str; 32] = [
    "New.Accessors.Forged",
    "New.Accessors.Lying",
    "New.Counted.Prop",
    "New.Counted`1.LongTuple",
    "New.Counted`1.Prop",
    "New.Counted`1.Single",
    "New.Counted`1.StructTuple",
    "New.Record.OfRecord",
    "New.Record.StaticOfRecord",
    "New.StaticAuto.Auto",
    "New.Struct.OfStruct",
    "New.Struct.StaticOfStruct",
    "New.Swapped.Alpha",
    "New.Swapped.Beta",
    "New.Swapped.First",
    "New.Swapped.Second",
    "New.Union.OfUnion",
    "New.Union.StaticOfUnion",
    "New.Units.Nothing",
    "New.Values.Dec",
    "New.Values.Lit",
    "New.Values.Null",
    "New.Widget.Auto",
    "New.Widget.Both",
    "New.Widget.Indexed",
    "New.Widget.Instance",
    "New.Widget.InstanceBoth",
    "New.Widget.Prop",
    "New.Widget.Split",
    "New.Widget.Written",
    "Signed.Literals.Lit",
    "Signed.Signed.Prop",
];

#[test]
fn each_name_has_its_own_type() {
    for (dll, is_reference) in dlls().into_iter().zip([false, true]) {
        let ours = ours(&dll);
        let members = fsharps_members(&dll, &[]).expect("F# reads the library");
        let mut fsharps = types_of(&members);
        assert!(fsharps.len() >= 40, "only {} members", fsharps.len());

        // The sweep over packages finds the renamed members in the same way.
        let mut unread: Vec<String> = Vec::new();
        let mut agree: Vec<String> = Vec::new();
        for ((path, name), grade) in grade_renamed(&dll, &ours, &members) {
            let short = path.strip_prefix("Ren.").expect("a name in Ren");
            match grade.unwrap_or_else(|e| panic!("{short}.{name} in {}: {e}", dll.display())) {
                "agrees" => agree.push(format!("{short}.{name}")),
                _ => unread.push(format!("{short}.{name}")),
            }
        }
        // In a reference assembly, any renamed property may have shared with one
        // that isn't there.
        let mut unread_there = UNREAD.to_vec();
        let mut agree_there = AGREE.to_vec();
        if is_reference {
            let literals = [
                "New.Values.Dec",
                "New.Values.Lit",
                "New.Values.Null",
                "Signed.Literals.Lit",
            ];
            agree_there.retain(|name| literals.contains(name));
            unread_there.extend(AGREE.iter().filter(|name| !literals.contains(name)));
            unread_there.sort_unstable();
        }
        assert_eq!(unread, unread_there, "{}", dll.display());
        assert_eq!(agree, agree_there, "{}", dll.display());

        fsharps.retain(|name, _| !ours.is_unread(name));
        // The reader has a native integer for a property of `nativeptr<byte>`, as
        // the metadata does.
        for name in ["Pointer", "Settable"] {
            fsharps.remove(&("Ren.New.Pointers".into(), name.into()));
        }
        // F# reads a `CLIEvent` as a property, and the reader as an event.
        fsharps.remove(&("Ren.New.Events".into(), "Changed".into()));
        // `val` fields are properties to the reader and fields to F#.
        let ours: Types = ours
            .types
            .into_iter()
            .filter(|((path, name), _)| !(path == "Ren.New.Struct" && name == "X"))
            .filter(|((path, name), _)| path != "Ren.New.Pointers" || name == "Length")
            .collect();
        assert_eq!(ours, fsharps, "{}", dll.display());
    }
}

/// One use of a member.
struct Use {
    label: String,
    /// The last name of the use.
    name: TextRange,
    /// The use with what is in front of the name.
    whole: TextRange,
    /// The type or module that the name is looked up in, if it is written.
    of: Option<TextRange>,
}

/// The program that uses the members, and where.
struct Program {
    text: String,
    uses: Vec<Use>,
}

impl Program {
    fn add(&mut self, declaration: &str, prefix: &str, name: &str) {
        self.text.push_str(declaration);
        self.text.push_str(prefix);
        let start = u32::try_from(self.text.len()).expect("a short program");
        self.text.push_str(name);
        self.text.push('\n');
        let name_range = TextRange::at(TextSize::from(start), TextSize::of(name));
        self.uses.push(Use {
            label: format!("{prefix}{name}"),
            name: name_range,
            whole: TextRange::new(name_range.start() - TextSize::of(prefix), name_range.end()),
            of: prefix.strip_suffix('.').filter(|of| *of != "x").map(|of| {
                TextRange::at(name_range.start() - TextSize::of(prefix), TextSize::of(of))
            }),
        });
    }
}

const STATICS: &[(&str, &[&str])] = &[
    (
        "Widget",
        &[
            "Prop",
            "Alias",
            "Both",
            "BothAlias",
            "Method",
            "MethodAlias",
        ],
    ),
    (
        "Derived",
        &[
            "Prop",
            "Alias",
            "Both",
            "BothAlias",
            "Method",
            "MethodAlias",
        ],
    ),
    ("Swapped", &["Alpha", "Beta"]),
    ("Record", &["StaticOfRecord", "RecordStaticAlias"]),
    ("Union", &["StaticOfUnion", "UnionStaticAlias"]),
    ("Struct", &["StaticOfStruct", "StructStaticAlias"]),
    ("Signed", &["Prop", "Alias", "HiddenProp", "HiddenAlias"]),
    (
        "Values",
        &[
            "Lit",
            "AliasLit",
            "Dec",
            "AliasDec",
            "value",
            "AliasValue",
            "Kept",
        ],
    ),
    ("SharedLiterals", &["One", "Two", "AliasShared"]),
    ("BothRead", &["A", "B", "Shared"]),
    ("Taken", &["P", "Q"]),
    ("StaticAuto", &["Auto", "AutoAlias"]),
    ("Crowded", &CROWDED),
    ("CrowdedHeir", &CROWDED),
    ("Literals", &["Lit", "AliasLit"]),
];

/// Names in and around `Ren.New.Crowded`, whose members the reader withholds,
/// and its heir.
const CROWDED: [&str; 10] = [
    "Elsewhere",
    "First",
    "Second",
    "One",
    "get_Bar",
    "Bar",
    "Beside",
    "Call",
    "Stored",
    "OfHeir",
];

const INSTANCES: &[(&str, &[&str])] = &[
    (
        "Widget",
        &[
            "Instance",
            "InstanceAlias",
            "InstanceBoth",
            "InstanceBothAlias",
            "Auto",
            "AutoAlias",
            "Split",
            "SplitAlias",
            "Plain",
        ],
    ),
    ("Derived", &["Instance", "InstanceAlias", "Plain"]),
    ("Swapped", &["First", "Second"]),
    (
        "Accessors",
        &["Lying", "Claims", "Forged", "Alias", "Reads", "Writes", "B"],
    ),
    ("Methods", &["A", "B"]),
    ("Hiding", &["Reads", "Shared"]),
    ("Units", &["Nothing", "NothingAlias", "Both"]),
    ("Merged", &["Reads", "Shared"]),
    ("MergedOther", &["Reads", "Shared", "Open"]),
    (
        "Inheriting",
        &["A", "B", "Shared", "Reads", "Alias", "Writes"],
    ),
    ("Record", &["OfRecord", "RecordAlias"]),
    ("Union", &["OfUnion", "UnionAlias"]),
    ("Struct", &["OfStruct", "StructAlias"]),
    ("HidingPlain", &["Open"]),
    ("Pointers", &["Length"]),
    ("Crowded", &["Own"]),
    ("CrowdedHeir", &["Own"]),
];

fn program() -> Program {
    let mut p = Program {
        text: "module Use\nopen Ren.Old\nopen Ren.Signed\nopen Ren.New\n".into(),
        uses: Vec::new(),
    };
    let mut n = 0;
    let mut next = || {
        n += 1;
        n
    };
    for (of, names) in STATICS {
        for name in *names {
            p.add(&format!("let u{} () = ", next()), &format!("{of}."), name);
        }
    }
    for (of, names) in INSTANCES {
        for name in *names {
            p.add(&format!("let u{} (x: {of}) = ", next()), "x.", name);
        }
    }
    p.text
        .push_str("open Ren.Old.Values\nopen Ren.New.Values\n");
    for name in ["Lit", "AliasLit", "Dec", "AliasDec", "value", "AliasValue"] {
        p.add(&format!("let u{} () = ", next()), "", name);
    }
    p.text
        .push_str("open Ren.Old.SharedLiterals\nopen Ren.New.SharedLiterals\n");
    for name in ["One", "Two"] {
        p.add(&format!("let u{} () = ", next()), "", name);
    }
    p
}

/// A program that opens a type whose members are withheld, or one that inherits
/// from it. What it opens hides an older declaration of each name that it has.
fn program_of_opens() -> Program {
    let mut p = Program {
        text: "module Use\n".into(),
        uses: Vec::new(),
    };
    for of in ["Crowded", "CrowdedHeir", "CrowdedOfHeir"] {
        p.text.push_str(&format!("module Open{of} =\n"));
        for name in CROWDED {
            p.text.push_str(&format!("    let {name} = 4uy\n"));
        }
        p.text.push_str(&format!("    open type Ren.New.{of}\n"));
        for name in CROWDED {
            p.add(&format!("    let use{name} () = "), "", name);
        }
    }
    p
}

/// The uses that borzoi gives no answer for though F# does.
const DECLINED: &[&str] = &[
    // A static that a type inherits, renamed or not.
    "Derived.Prop",
    "Derived.Both",
    "Derived.Method",
    // Two literals of one compiled name, which the reader doesn't tell apart.
    "SharedLiterals.One",
    "SharedLiterals.Two",
    // Two properties of the type compile to one, so none of its members has an
    // answer. F# finds an older type's `Shared` past `BothRead`.
    "BothRead.A",
    "BothRead.B",
    "BothRead.Shared",
    "Taken.P",
    "Taken.Q",
    // `AutoAlias` reads it and `Auto` sets it, so the type has two properties
    // that F# calls `Auto`.
    "StaticAuto.Auto",
    // As `BothRead`, and a type that inherits from one. F# finds an older type's
    // `Elsewhere`.
    "Crowded.Elsewhere",
    "Crowded.First",
    "Crowded.Second",
    "Crowded.get_Bar",
    "Crowded.Beside",
    "Crowded.Call",
    "Crowded.Stored",
    "CrowdedHeir.Elsewhere",
    "CrowdedHeir.First",
    "CrowdedHeir.Second",
    "CrowdedHeir.get_Bar",
    "CrowdedHeir.Beside",
    "CrowdedHeir.Call",
    "CrowdedHeir.Stored",
    "CrowdedHeir.OfHeir",
    "x.Auto",
    // Of `Hiding`, `Merged`, `MergedOther` and `Inheriting`, as `BothRead`. An
    // inherited `B` isn't the answer.
    "x.Reads",
    "x.Reads",
    "x.Reads",
    "x.Open",
    "x.A",
    "x.B",
    "x.Reads",
    "x.Writes",
    // Of `HidingPlain`.
    "x.Open",
    // Of `Crowded` and its heir.
    "x.Own",
    "x.Own",
    "One",
    "Two",
];

/// How borzoi answers the uses of a program beside F#.
struct Answers {
    wrong: Vec<String>,
    /// The uses that F# binds and borzoi gives no answer for.
    declined: Vec<String>,
    agree: usize,
}

/// What borzoi and F# say of `program`, where borzoi has only those types and
/// modules of the libraries that `keep` lets through.
fn answers(program: &Program, dll: &Path, keep: fn(&Entity) -> bool) -> Answers {
    let system_runtime = ensure_system_runtime_dll();
    let netstandard = system_runtime.with_file_name("netstandard.dll");
    let bytes: Vec<Vec<u8>> = [system_runtime.as_path(), netstandard.as_path(), dll]
        .into_iter()
        .map(|path| std::fs::read(path).expect("read a library"))
        .collect();
    let views: Vec<Ecma335Assembly> = bytes
        .iter()
        .map(Vec::as_slice)
        .chain([fsharp_core_bytes()])
        .map(|bytes| Ecma335Assembly::parse(bytes).expect("parse a library"))
        .collect();
    let env = AssemblyEnv::from_views(&views).expect("read the libraries");
    let kept = || {
        let types = views
            .iter()
            .flat_map(|v| v.enumerate_type_defs().expect("read the types"));
        types.collect::<Vec<Entity>>()
    };
    let env = if kept().iter().all(keep) {
        env
    } else {
        AssemblyEnv::from_entities(kept().into_iter().filter(keep).collect())
    };

    let parsed = parse(&program.text);
    assert!(parsed.errors.is_empty(), "{:?}", parsed.errors);
    let recovery = SyntaxRecovery::of(&parsed);
    let file = ImplFile::cast(parsed.root).expect("an implementation file");
    let resolved = resolve_file(&file, &ProjectItems::default(), &env, &recovery);
    let inferred = infer_file(&file, &resolved, &env, &PrecedingTypes::default());

    let path = fixture_file("renamed_members", &program.text);
    let json = invoke_fcs_dump_with_refs("uses", &path, &[dll]);
    let theirs = parse_fcs_uses(&json, &program.text);

    let types = types_of(&fsharps_members(dll, &[]).expect("F# reads the library"));

    let (mut wrong, mut declined, mut agree) = (Vec::new(), Vec::new(), 0);
    for u in &program.uses {
        // F# can go to an older type of the name for the member.
        if let Some(of) = u.of
            && let Some(Resolution::Entity(ours)) = resolved.resolution_at(of)
        {
            let ours = env.entity_full_name(ours);
            let fsharps = theirs
                .iter()
                .find(|t| t.end == usize::from(of.end()))
                .and_then(|t| t.full_name.clone());
            if fsharps.as_ref().is_some_and(|full| *full != ours) {
                wrong.push(format!(
                    "the type of {}: ours {ours}, F#'s {fsharps:?}",
                    u.label
                ));
            }
        }
        // The name of what F# finds, with its type or module in front.
        let fsharps = theirs
            .iter()
            .find(|t| t.end == usize::from(u.name.end()) && !t.is_from_definition)
            .and_then(|t| t.full_name.clone())
            .filter(|full| full.ends_with(&program.text[u.name]));
        let ours = inferred
            .member_resolution_at(u.name)
            .or_else(|| resolved.resolution_at(u.name))
            .or_else(|| resolved.resolution_at(u.whole));
        let ours = match ours {
            Some(Resolution::Member { parent, idx }) => {
                let (of, name) = (
                    env.entity_full_name(parent),
                    env.member_display_name(parent, idx).to_string(),
                );
                let ty = match env.member_at(parent, idx) {
                    Member::Property(p) => Some(&p.ty),
                    Member::Field(f) => Some(&f.ty),
                    _ => None,
                };
                if let Some(ty) = ty {
                    let ours = TypeWriter::default().write(ty, Binding::Function);
                    let theirs = &types[&(of.clone(), name.clone())];
                    if !theirs.contains(&ours) {
                        wrong.push(format!("{}: ours is {ours}, F#'s {theirs:?}", u.label));
                    }
                }
                Some(format!("{of}.{name}"))
            }
            None | Some(Resolution::Deferred(_)) => None,
            Some(Resolution::Entity(handle)) => Some(env.entity_full_name(handle)),
            // One of the file's own.
            Some(Resolution::Local(_) | Resolution::Item(_)) => fsharps
                .clone()
                .filter(|full| full.starts_with("Use."))
                .or_else(|| Some("the file's own".to_string())),
            other => panic!("{}: {other:?}", u.label),
        };
        match (ours, fsharps) {
            (Some(ours), Some(fsharps)) if ours == fsharps => agree += 1,
            (None, Some(_)) => declined.push(u.label.clone()),
            (None, None) => {}
            (Some(ours), fsharps) => {
                wrong.push(format!("{}: ours {ours}, F#'s {fsharps:?}", u.label));
            }
        }
    }
    Answers {
        wrong,
        declined,
        agree,
    }
}

#[test]
fn each_use_goes_to_the_member_that_fsharp_names() {
    let program = program();
    for (dll, is_reference) in dlls().into_iter().zip([false, true]) {
        let Answers {
            wrong,
            declined,
            agree,
        } = answers(&program, &dll, |_| true);
        assert!(
            wrong.is_empty(),
            "{} of {} uses in {}:\n{}",
            wrong.len(),
            program.uses.len(),
            dll.display(),
            wrong.join("\n")
        );
        // The rest are names that F# doesn't have, most of them compiled ones.
        // In the reference assembly, no type with a renamed property has an
        // answer.
        if is_reference {
            assert_eq!(agree, 15, "of {} uses", program.uses.len());
        } else {
            assert_eq!(declined, DECLINED);
            assert_eq!(agree, 44, "of {} uses", program.uses.len());
        }
    }
}

#[test]
fn an_open_type_hides_older_names_where_members_are_withheld() {
    let program = program_of_opens();
    // Any module with a member that couldn't be read makes every `open type`
    // hide every name, so leave out the one that has some.
    let keep = |e: &Entity| e.name != "SharedLiterals";
    let answers = answers(&program, ensure_renamed_members_built(), keep);
    assert_eq!(answers.wrong, Vec::<String>::new());
    // F# goes to the type's own or to the older one, and borzoi can't tell.
    assert_eq!(answers.declined.len(), program.uses.len());
}

/// Set to a folder of packages (`~/.nuget/packages`) to compare the renamed
/// properties and literals of every F# library under it.
const PACKAGES: &str = "BORZOI_FSHARP_LIBRARIES_ROOT";

/// ```sh
/// BORZOI_FSHARP_LIBRARIES_ROOT=~/.nuget/packages nix develop -c \
///   cargo test -p borzoi-sema --test all renamed_members_diff:: \
///   -- --ignored --nocapture
/// ```
#[test]
#[ignore = "reads every F# library in a folder of packages; see BORZOI_FSHARP_LIBRARIES_ROOT"]
fn each_renamed_member_of_each_package_is_fsharps() {
    let root = std::env::var_os(PACKAGES)
        .unwrap_or_else(|| panic!("set {PACKAGES} to a folder of packages"));
    let mut all = Vec::new();
    find_dlls(Path::new(&root), &mut all);
    all.sort();
    // F# reads each library beside one of every other name, which is where its
    // dependencies are.
    let mut one_of_each: BTreeMap<_, &Path> = BTreeMap::new();
    for dll in &all {
        one_of_each.insert(dll.file_name().expect("a file name"), dll);
    }
    let mut libraries = 0;
    let mut grades: BTreeMap<&str, usize> = BTreeMap::new();
    let (mut wrong, mut unread) = (Vec::new(), 0);
    for dll in &all {
        let bytes = std::fs::read(dll).expect("read a library");
        match Ecma335Assembly::parse(&bytes).and_then(|v| v.fsharp_resources()) {
            Ok(resources) if resources.is_empty() => continue,
            Ok(_) => {}
            Err(e) => {
                wrong.push(format!("{}: borzoi can't read it: {e:?}", dll.display()));
                continue;
            }
        }
        let others: Vec<&Path> = one_of_each
            .iter()
            .filter(|(name, _)| Some(**name) != dll.file_name() && **name != "FSharp.Core.dll")
            .map(|(_, path)| *path)
            .collect();
        let Ok(fsharps) = fsharps_members(dll, &others) else {
            unread += 1;
            continue;
        };
        libraries += 1;
        for (name, grade) in grade_renamed(dll, &ours(dll), &fsharps) {
            let here = format!("{}: {}.{}", dll.display(), name.0, name.1);
            match grade {
                Ok(grade) => {
                    eprintln!("{grade}: {here}");
                    *grades.entry(grade).or_insert(0) += 1;
                }
                Err(e) => wrong.push(format!("{here}: {e}")),
            }
        }
    }
    eprintln!(
        "{libraries} libraries ({unread} that F# can't read alone): renamed members {grades:?}"
    );
    assert!(!grades.is_empty(), "no renamed member under {root:?}");
    assert!(
        wrong.is_empty(),
        "{} aren't F#'s:\n{}",
        wrong.len(),
        wrong.join("\n")
    );
}

fn find_dlls(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).expect("read a folder of packages") {
        let path = entry.expect("a folder entry").path();
        if path.is_dir() {
            find_dlls(&path, out);
        } else if path.extension().is_some_and(|e| e == "dll")
            && path.components().any(|c| c.as_os_str() == "lib")
        {
            out.push(path);
        }
    }
}
