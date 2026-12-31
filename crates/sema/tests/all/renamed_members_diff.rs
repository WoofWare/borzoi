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
    ensure_renamed_members_built, ensure_system_runtime_dll, fixture_file, fsharp_core_bytes,
    invoke_fcs_dump_with_refs, parse_fcs_uses, try_fcs_library_members,
};

/// Visit `entity` and what is in it. The types in a union are the compiler's,
/// one for each case, and F# doesn't list them.
fn walk<'a>(entity: &'a Entity, path: &[String], each: &mut impl FnMut(&[String], &'a Entity)) {
    let mut path = path.to_vec();
    path.push(entity.name.clone());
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
    /// The same members, by the names that the metadata has.
    compiled: Types,
    /// The names that it says it couldn't read.
    skipped: BTreeSet<(String, String)>,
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
                    let ty = TypeWriter::default().write(ty, Binding::Function);
                    out.compiled
                        .entry((path.clone(), name.clone()))
                        .or_default()
                        .insert(ty.clone());
                    out.types.entry(key).or_default().insert(ty);
                }
            }
        });
    }
    out
}

fn fsharps(dll: &Path, others: &[&Path]) -> Result<Types, String> {
    let anchor = fixture_file("renamed_members_anchor", "module Anchor\n");
    let mut out = Types::new();
    for m in try_fcs_library_members(&anchor, dll, others)? {
        if m.is_public && !m.is_extension && matches!(m.kind.as_str(), "property" | "literal") {
            out.entry((m.path.join("."), m.name))
                .or_default()
                .insert(m.ty);
        }
    }
    Ok(out)
}

#[test]
fn each_name_has_its_own_type() {
    let dll = ensure_renamed_members_built();
    let Read {
        types: ours,
        compiled,
        skipped,
    } = ours(dll);
    let mut fsharps = fsharps(dll, &[]).expect("F# reads the library");
    assert!(fsharps.len() >= 40, "only {} members", fsharps.len());

    let mut unread = BTreeSet::new();
    for name in skipped {
        if fsharps.remove(&name).is_some() {
            unread.insert(format!("{}.{}", name.0, name.1));
        }
    }
    // Two properties that compile to one, a property whose getter the compiler
    // left out of the one that it shares, and two literals of one compiled
    // name. The reader says that it can't read them.
    assert_eq!(
        unread.iter().map(String::as_str).collect::<Vec<_>>(),
        [
            "Ren.New.BothRead.B",
            "Ren.New.Inheriting.B",
            "Ren.New.Merged.Reads",
            "Ren.New.Merged.Writes",
            "Ren.New.MergedOther.Open",
            "Ren.New.MergedOther.Reads",
            "Ren.New.MergedOther.Writes",
            "Ren.New.SharedLiterals.One",
            "Ren.New.SharedLiterals.Two",
            "Ren.New.Taken.P",
        ]
    );
    // The sweep over packages looks for renames as `renames` does, so that must
    // find the ones here.
    let found: BTreeSet<String> = renames(&fsharps, &compiled)
        .into_iter()
        .map(|((path, name), _)| format!("{path}.{name}"))
        .collect();
    for name in [
        "Ren.New.Accessors.Forged",
        "Ren.New.Inheriting.A",
        "Ren.New.Record.OfRecord",
        "Ren.New.Swapped.Alpha",
        "Ren.New.Swapped.Second",
        "Ren.New.Union.StaticOfUnion",
        "Ren.New.Values.Dec",
        "Ren.New.Widget.Both",
    ] {
        assert!(found.contains(name), "{name}: {found:?}");
    }
    // F# reads a `CLIEvent` as a property, and the reader as an event.
    fsharps.remove(&("Ren.New.Events".into(), "Changed".into()));
    // `val` fields are properties to the reader and fields to F#.
    let ours: Types = ours
        .into_iter()
        .filter(|((path, name), _)| !(path == "Ren.New.Struct" && name == "X"))
        .collect();
    assert_eq!(ours, fsharps);
}

/// One use of a member.
struct Use {
    label: String,
    /// The last name of the use.
    name: TextRange,
    /// The use with what is in front of the name.
    whole: TextRange,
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
    ("Literals", &["Lit", "AliasLit"]),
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
    ("Merged", &["Reads", "Shared"]),
    ("MergedOther", &["Reads", "Shared", "Open"]),
    (
        "Inheriting",
        &["A", "B", "Shared", "Reads", "Alias", "Writes"],
    ),
    ("Record", &["OfRecord", "RecordAlias"]),
    ("Union", &["OfUnion", "UnionAlias"]),
    ("Struct", &["OfStruct", "StructAlias"]),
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

/// The uses that borzoi gives no answer for though F# does.
const DECLINED: &[&str] = &[
    // A static that a type inherits, renamed or not.
    "Derived.Prop",
    "Derived.Both",
    "Derived.Method",
    // Two literals of one compiled name, which the reader doesn't tell apart.
    "SharedLiterals.One",
    "SharedLiterals.Two",
    // Properties whose getter isn't in the one that they share a name with.
    "BothRead.B",
    "Taken.P",
    // `AutoAlias` reads it and `Auto` sets it, so the type has two properties
    // that F# calls `Auto`.
    "StaticAuto.Auto",
    "x.Auto",
    // Two properties that compile to one, in `Merged` and in `MergedOther`.
    // The one that shares with `Open` is private.
    "x.Reads",
    "x.Reads",
    "x.Open",
    // As `BothRead.B`. An inherited `B` is not the answer.
    "x.B",
    "One",
    "Two",
];

#[test]
fn each_use_goes_to_the_member_that_fsharp_names() {
    let dll = ensure_renamed_members_built();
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

    let program = program();
    let parsed = parse(&program.text);
    assert!(parsed.errors.is_empty(), "{:?}", parsed.errors);
    let recovery = SyntaxRecovery::of(&parsed);
    let file = ImplFile::cast(parsed.root).expect("an implementation file");
    let resolved = resolve_file(&file, &ProjectItems::default(), &env, &recovery);
    let inferred = infer_file(&file, &resolved, &env, &PrecedingTypes::default());

    let path = fixture_file("renamed_members", &program.text);
    let json = invoke_fcs_dump_with_refs("uses", &path, &[dll]);
    let theirs = parse_fcs_uses(&json, &program.text);

    let types = fsharps(dll, &[]).expect("F# reads the library");

    let (mut wrong, mut declined, mut agree) = (Vec::new(), Vec::new(), 0);
    for u in &program.uses {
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
            other => panic!("{}: {other:?}", u.label),
        };
        match (ours, fsharps) {
            (Some(ours), Some(fsharps)) if ours == fsharps => agree += 1,
            (None, Some(_)) => declined.push(u.label.as_str()),
            (None, None) => {}
            (Some(ours), fsharps) => {
                wrong.push(format!("{}: ours {ours}, F#'s {fsharps:?}", u.label));
            }
        }
    }
    assert!(
        wrong.is_empty(),
        "{} of {} uses:\n{}",
        wrong.len(),
        program.uses.len(),
        wrong.join("\n")
    );
    assert_eq!(declined, DECLINED);
    // The rest are names that F# doesn't have, most of them compiled ones.
    assert_eq!(agree, 47, "of {} uses", program.uses.len());
}

/// The members of `fsharps` that something renamed, going by names and types
/// alone and not by what the reader makes of them. `compiled` has the metadata's.
///
/// F# has a name that the metadata of the type or module doesn't, which has one
/// that F# doesn't. Or both have the name, with the type that F# gives to
/// another, which doesn't have its own type either.
fn renames<'a>(
    fsharps: &'a Types,
    compiled: &Types,
) -> Vec<((String, String), &'a BTreeSet<String>)> {
    fsharps
        .iter()
        .filter(|(name, theirs)| match compiled.get(name) {
            None => compiled
                .range((name.0.clone(), String::new())..)
                .take_while(|((path, _), _)| *path == name.0)
                .any(|(other, _)| !fsharps.contains_key(other)),
            Some(types) => {
                types != *theirs
                    && fsharps
                        .range((name.0.clone(), String::new())..)
                        .take_while(|((path, _), _)| *path == name.0)
                        .any(|(other, of_other)| {
                            of_other == types && compiled.get(other).is_some_and(|c| c != of_other)
                        })
            }
        })
        .map(|(name, theirs)| (name.clone(), theirs))
        .collect()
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
    let (mut libraries, mut agree, mut unnamed) = (0, 0, 0);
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
        let Ok(fsharps) = fsharps(dll, &others) else {
            unread += 1;
            continue;
        };
        libraries += 1;
        let ours = ours(dll);
        for (name, theirs) in renames(&fsharps, &ours.compiled) {
            let here = format!("{}: {}.{}", dll.display(), name.0, name.1);
            match ours.types.get(&name) {
                Some(ours) if ours == theirs => {
                    agree += 1;
                    eprintln!("agrees: {here}");
                }
                None if ours.skipped.contains(&name) => {
                    unnamed += 1;
                    eprintln!("unread: {here}");
                }
                ours => wrong.push(format!("{here}: ours {ours:?}, F#'s {theirs:?}")),
            }
        }
    }
    eprintln!(
        "{libraries} libraries ({unread} that F# can't read alone): {agree} renamed members agree, \
         and {unnamed} are said to be unread"
    );
    assert!(agree > 0, "no renamed member under {root:?}");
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
