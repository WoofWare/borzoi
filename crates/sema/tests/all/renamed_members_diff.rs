//! Properties and literals of a library that `[<CompiledName>]` renames,
//! compared with F#.
//!
//! ```fsharp
//! type T() =
//!     [<CompiledName("Shared")>]
//!     static member First = 1
//!
//!     [<CompiledName("Shared")>]
//!     static member Second = "s"
//! ```
//!
//! The compiled property is `Shared`, and F# code uses `First` and `Second`.
//! What the metadata says of it can be of either. So borzoi gives no answer for
//! a renamed member, under its F# name or its compiled one, and mustn't take an
//! older or an inherited member of the name instead.
//!
//! Each test writes a library that crosses the ways to define such a member,
//! and uses every name of it, in its DLL and in its reference assembly. `First`
//! is `O` there, `Second` is `P` and `Shared` is `S`. An older type or module
//! has these names too. So has it `Q`, which the newer one has as well, renamed
//! nowhere, and `R`, which it doesn't: borzoi has to answer for both.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;
use std::path::Path;

use borzoi_assembly::{Ecma335Assembly, Member, Obsolete, Primitive, TypeRef};
use borzoi_cst::parser::parse;
use borzoi_cst::syntax::{AstNode, ImplFile, TextRange, TextSize};
use borzoi_sema::{
    AssemblyEnv, PrecedingTypes, ProjectItems, Resolution, SyntaxRecovery, infer_file, resolve_file,
};

use crate::common::use_grade::error_diagnostics;
use crate::common::{
    build_with_reference_assembly, ensure_system_runtime_dll, fixture_file, fsharp_core_bytes,
    invoke_fcs_dump_project_with_refs, parse_fcs_uses_project,
};

/// The type of a member here.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Ty {
    Int,
    Text,
    Decimal,
    Char,
    Byte,
}

impl Ty {
    fn name(self) -> &'static str {
        match self {
            Ty::Int => "int",
            Ty::Text => "string",
            Ty::Decimal => "decimal",
            Ty::Char => "char",
            Ty::Byte => "byte",
        }
    }

    fn value(self) -> &'static str {
        match self {
            Ty::Int => "1",
            Ty::Text => "\"s\"",
            Ty::Decimal => "1.5M",
            Ty::Char => "'q'",
            Ty::Byte => "4uy",
        }
    }

    fn matches(self, ty: &TypeRef) -> bool {
        match self {
            Ty::Int => *ty == TypeRef::Primitive(Primitive::I4),
            Ty::Text => *ty == TypeRef::Primitive(Primitive::String),
            Ty::Char => *ty == TypeRef::Primitive(Primitive::Char),
            Ty::Byte => *ty == TypeRef::Primitive(Primitive::U1),
            Ty::Decimal => {
                matches!(ty, TypeRef::Named { name, .. } if name == "Decimal")
            }
        }
    }
}

/// What a library declares under one F# name.
#[derive(Clone, Copy, Debug)]
struct Declared {
    ty: Ty,
    renamed: bool,
    /// Whether it is `[<Obsolete("old")>]`.
    obsolete: bool,
}

/// A library being written, and what it declares, by the full F# name.
#[derive(Default)]
struct Library {
    old: String,
    new: String,
    declared: BTreeMap<String, Declared>,
}

impl Library {
    fn declare(&mut self, of: &str, name: &str, declared: Declared) {
        self.declared.insert(format!("{of}.{name}"), declared);
    }

    /// The members of an older type or module, which nothing renames.
    fn declare_older(&mut self, of: &str, names: &[&str]) {
        for name in names {
            let ty = Ty::Byte;
            self.declare(
                of,
                name,
                Declared {
                    ty,
                    renamed: false,
                    obsolete: false,
                },
            );
        }
    }

    fn source(&self) -> String {
        format!("namespace Old\n{}\nnamespace New\n{}", self.old, self.new)
    }
}

/// How the two members of a type or module share names.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Names {
    /// `O` compiles to `S`. `P` isn't renamed.
    Alone,
    /// Both compile to `S`.
    BothRenamed,
    /// `O` compiles to `S`, and the other is called `S`.
    OneRenamed,
    /// `O` compiles to `P`, and `P` to `O`.
    Swapped,
    /// As `Alone`, and the first member is called `get_Z`.
    LikeAccessor,
    /// `O` compiles to `get_X`, and the second is `X`, which isn't renamed.
    ToAccessor,
    /// `V` compiles to `V`, so nothing is renamed, and the second is `W`, which
    /// an extension property of the library compiles to.
    Itself,
}

impl Names {
    /// The F# name of the first member.
    fn first(self) -> &'static str {
        match self {
            Names::LikeAccessor => "get_Z",
            Names::Itself => "V",
            _ => "O",
        }
    }

    /// Every name that a type or module of this kind, an older one or its base
    /// may have.
    fn used(self) -> Vec<&'static str> {
        let own: &[&str] = match self {
            Names::LikeAccessor => &["get_Z"],
            Names::ToAccessor => &["X"],
            Names::Itself => &["V", "W"],
            _ => &[],
        };
        [&ALL, own].concat()
    }

    /// The F# name of the second member, and what each compiles to if it is
    /// renamed.
    fn of(self) -> (&'static str, &'static str, Option<&'static str>) {
        match self {
            Names::Alone | Names::LikeAccessor => ("P", "S", None),
            Names::BothRenamed => ("P", "S", Some("S")),
            Names::OneRenamed => ("S", "S", None),
            Names::Swapped => ("P", "P", Some("O")),
            Names::ToAccessor => ("X", "get_X", None),
            Names::Itself => ("W", "V", None),
        }
    }
}

const ACCESSES: [&str; 3] = ["", "private ", "internal "];
const ALL: [&str; 5] = ["O", "P", "S", "Q", "R"];

fn attributes(names: &[Option<String>]) -> String {
    let names: Vec<&str> = names.iter().flatten().map(String::as_str).collect();
    if names.is_empty() {
        return String::new();
    }
    format!("    [<{}>]\n", names.join("; "))
}

fn compiled_name(name: Option<&str>) -> Option<String> {
    name.map(|name| format!("CompiledName(\"{name}\")"))
}

/// `source` as the contents of a module.
fn indented(source: &str) -> String {
    source.lines().map(|l| format!("    {l}\n")).collect()
}

/// What a type of the grid is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Owner {
    /// With a base type that has the names too, if the members are of
    /// instances.
    Class,
    Generic,
    Measured,
    Struct,
    Record,
    Union,
    /// A class in a module. It writes the compiled names as sums of strings, and
    /// has `U` for `S`: a compiled name counts in the whole library.
    InModule,
    /// It inherits the members from a `Class`.
    Heir,
    /// It inherits them from a `Generic`.
    HeirOfGeneric,
}

/// A type of the grid: its name, and how to write it as a type.
struct Type {
    owner: Owner,
    is_static: bool,
    name: String,
    written: String,
    /// The names that the program uses.
    used: Vec<&'static str>,
    /// The members that F# code can use here, with their accessors and types.
    visible: Vec<(&'static str, Accessors, Ty)>,
}

impl Owner {
    /// Whether it inherits from `Old.Base`, if its members are of instances.
    fn has_base(self) -> bool {
        match self {
            Owner::Class
            | Owner::Generic
            | Owner::InModule
            | Owner::Heir
            | Owner::HeirOfGeneric => true,
            Owner::Measured | Owner::Struct | Owner::Record | Owner::Union => false,
        }
    }
}

/// What a use does with a property.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Way {
    Read,
    Assign,
}

/// The accessors of a property.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Accessors {
    Get,
    Set,
    Both,
}

impl Way {
    fn describe(self) -> &'static str {
        match self {
            Way::Read => "read",
            Way::Assign => "assign",
        }
    }
}

impl Type {
    /// Whether a use by path, or on an instance, finds only what the type itself
    /// has. F# doesn't go to an older type once the path writes type arguments.
    fn is_alone(&self) -> bool {
        if self.is_static {
            self.written.contains('<')
        } else {
            !self.owner.has_base()
        }
    }

    /// Whether F# code can use a member of the name here.
    fn has(&self, name: &str) -> bool {
        self.visible.iter().any(|(own, ..)| *own == name)
    }

    /// The ways to use `name` that F# accepts, with what follows it in each. An
    /// older or an inherited member can only be read.
    fn ways_to_use(&self, name: &str) -> Vec<(Way, String)> {
        let read = (Way::Read, String::new());
        match self.visible.iter().find(|(own, ..)| *own == name) {
            None => vec![read],
            Some(&(_, accessors, ty)) => {
                let assign = (Way::Assign, format!(" <- {}", ty.value()));
                match accessors {
                    Accessors::Get => vec![read],
                    Accessors::Set => vec![assign],
                    Accessors::Both => vec![read, assign],
                }
            }
        }
    }
}

fn property(name: &str, is_static: bool, access: &str, accessors: Accessors, ty: Ty) -> String {
    let (get, set) = (
        format!("get () : {} = {}", ty.name(), ty.value()),
        format!("set (_: {}) = ()", ty.name()),
    );
    let with = match accessors {
        Accessors::Get => get,
        Accessors::Set => set,
        Accessors::Both => format!("{get}\n        and {set}"),
    };
    let (modifier, receiver) = if is_static {
        ("static ", "")
    } else {
        ("", "_.")
    };
    format!("    {modifier}member {access}{receiver}{name}\n        with {with}\n")
}

/// The library of properties, and its types.
fn properties() -> (Library, Vec<Type>) {
    use Accessors::{Both, Get, Set};
    let (mut library, mut types) = (Library::default(), Vec::new());
    library.old.push_str("type Base() =\n");
    let of_base = ["O", "P", "S", "U", "R", "get_Z", "X", "V", "W"];
    for name in of_base {
        writeln!(library.old, "    member _.{name} = 4uy").unwrap();
    }
    library.declare_older("Old.Base", &of_base);

    library.new.push_str(
        "module Extensions =\n    type System.String with\n        \
         [<CompiledName(\"W\")>]\n        member s.Shout = s\n",
    );

    let mut shapes = Vec::new();
    for names in [
        Names::Alone,
        Names::BothRenamed,
        Names::OneRenamed,
        Names::Swapped,
        Names::LikeAccessor,
        Names::ToAccessor,
        Names::Itself,
    ] {
        for access in ACCESSES {
            for first in [Get, Set, Both] {
                for second in [Get, Set, Both] {
                    for is_static in [false, true] {
                        for ty in [Ty::Int, Ty::Text] {
                            for reversed in [false, true] {
                                // The two share nothing, so what the second
                                // is doesn't matter to the first.
                                // Everyone can read `V`, to be sure that it
                                // has an answer.
                                if names == Names::Itself && (!access.is_empty() || first == Set) {
                                    continue;
                                }
                                if matches!(
                                    names,
                                    Names::Alone
                                        | Names::LikeAccessor
                                        | Names::ToAccessor
                                        | Names::Itself
                                ) && (second != Get || ty != Ty::Int || reversed)
                                {
                                    continue;
                                }
                                let shape = (names, access, first, second, is_static, ty, reversed);
                                shapes.push((Owner::Class, shape));
                                // The kind of owner decides nothing else, so
                                // the others take one of each pair.
                                if access != "internal "
                                    && second != Set
                                    && reversed != (ty == Ty::Int)
                                {
                                    for owner in [
                                        Owner::Generic,
                                        Owner::Measured,
                                        Owner::Struct,
                                        Owner::Record,
                                        Owner::Union,
                                        Owner::InModule,
                                    ] {
                                        shapes.push((owner, shape));
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    for (i, (owner, (names, access, first, second, is_static, ty, reversed))) in
        shapes.into_iter().enumerate()
    {
        let own = |name: &'static str| match (owner, name) {
            (Owner::InModule, "S") => "U",
            _ => name,
        };
        let (second_name, first_compiled, second_compiled) = names.of();
        let (second_name, first_compiled) = (own(second_name), own(first_compiled));
        let second_compiled = second_compiled.map(own);
        let mut members = [
            attributes(&[
                compiled_name(Some(first_compiled)),
                Some("System.Obsolete(\"old\")".to_string()),
            ]) + &property(names.first(), is_static, access, first, ty),
            attributes(&[compiled_name(second_compiled)])
                + &property(second_name, is_static, "", second, Ty::Text),
        ];
        if reversed {
            members.reverse();
        }
        let (modifier, receiver) = if is_static {
            ("static ", "")
        } else {
            ("", "_.")
        };
        let members = format!(
            "{}    {modifier}member {receiver}Q = 'q'\n    \
             {modifier}member {receiver}get_R() = 'r'\n",
            members.concat()
        );
        let name = format!("T{i}");
        let members = match owner {
            Owner::InModule => members.replace("CompiledName(\"", "CompiledName(\"\" + \""),
            _ => members,
        };
        let base = if is_static {
            ""
        } else {
            "    inherit Old.Base()\n"
        };
        let (head, parameter, argument) = match owner {
            Owner::Class | Owner::InModule => (format!("() =\n{base}"), "", ""),
            Owner::Generic => (format!("<'a>() =\n{base}"), "<'a>", "<int>"),
            Owner::Measured => (
                "<[<Measure>] 'u>() =\n".to_string(),
                "<[<Measure>] 'u>",
                "<1>",
            ),
            Owner::Struct => (" =\n    val Field: int\n".to_string(), "", ""),
            Owner::Record => (" =\n    { Field: int }\n".to_string(), "", ""),
            Owner::Union => (" =\n    | One\n    | Other\n".to_string(), "", ""),
            Owner::Heir | Owner::HeirOfGeneric => unreachable!("written below"),
        };
        if owner == Owner::Struct {
            library.new.push_str("[<Struct>]\n");
        }
        let source = format!("type {name}{head}{members}");
        let name = if owner == Owner::InModule {
            write!(library.new, "module N{i} =\n{}", indented(&source)).unwrap();
            format!("N{i}.{name}")
        } else {
            library.new.push_str(&source);
            name
        };
        let of = format!("New.{name}");
        library.declare(
            &of,
            names.first(),
            Declared {
                ty,
                renamed: names != Names::Itself,
                obsolete: true,
            },
        );
        library.declare(
            &of,
            second_name,
            Declared {
                ty: Ty::Text,
                renamed: second_compiled.is_some(),
                obsolete: false,
            },
        );
        library.declare(
            &of,
            "Q",
            Declared {
                ty: Ty::Char,
                renamed: false,
                obsolete: false,
            },
        );
        let used: Vec<&str> = names.used().into_iter().map(own).collect();
        let mut visible = vec![(second_name, second, Ty::Text), ("Q", Get, Ty::Char)];
        if access.is_empty() {
            visible.push((names.first(), first, ty));
        }
        let mut older = |name: &str, parameter: &str| {
            let (module, name) = name.split_once('.').unwrap_or(("", name));
            let mut source = format!("type {name}{parameter}() =\n");
            for member in &used {
                writeln!(source, "    static member {member} = 4uy").unwrap();
            }
            if !module.is_empty() {
                source = format!("module {module} =\n{}", indented(&source));
            }
            library.old.push_str(&source);
        };
        older(&name, parameter);
        library.declare_older(&format!("Old.{name}"), &used);
        let heir = match owner {
            Owner::Class => Some(Owner::Heir),
            Owner::Generic => Some(Owner::HeirOfGeneric),
            _ => None,
        };
        if let Some(owner) = heir {
            let name = format!("H{i}");
            writeln!(library.new, "type {name}() =\n    inherit T{i}{argument}()").unwrap();
            writeln!(library.old, "type {name}() =").unwrap();
            for member in &used {
                writeln!(library.old, "    static member {member} = 4uy").unwrap();
            }
            library.declare_older(&format!("Old.{name}"), &used);
            types.push(Type {
                owner,
                is_static,
                written: name.clone(),
                name,
                used: used.clone(),
                visible: visible.clone(),
            });
        }
        types.push(Type {
            owner,
            is_static,
            written: format!("{name}{argument}"),
            name,
            used,
            visible,
        });
    }
    (library, types)
}

/// The library of literals, and its modules.
fn literals() -> (Library, Vec<String>) {
    let (mut library, mut modules) = (Library::default(), Vec::new());
    let literal = |name: &str, compiled: Option<&str>, access: &str, ty: Ty| {
        attributes(&[Some("Literal".to_string()), compiled_name(compiled)])
            + &format!("    let {access}{name}: {} = {}\n", ty.name(), ty.value())
    };
    for names in [Names::Alone, Names::BothRenamed] {
        for access in ACCESSES {
            for ty in [Ty::Int, Ty::Text, Ty::Decimal] {
                for reversed in [false, true] {
                    // The other is a literal, or an ordinary value.
                    for is_value in [false, true] {
                        // The compiler can't write two fields of one name and
                        // type (FS2014).
                        if names == Names::BothRenamed && !is_value && ty == Ty::Text {
                            continue;
                        }
                        let name = format!("M{}", modules.len());
                        let of = format!("New.{name}");
                        let (_, first_compiled, second_compiled) = names.of();
                        let second_compiled = if is_value {
                            second_compiled.map(|_| "Z")
                        } else {
                            second_compiled
                        };
                        let mut members = [
                            literal("O", Some(first_compiled), access, ty),
                            if is_value {
                                attributes(&[compiled_name(second_compiled)])
                                    + "    let P = \"s\"\n"
                            } else {
                                literal("P", second_compiled, "", Ty::Text)
                            },
                        ];
                        if reversed {
                            members.reverse();
                        }
                        write!(
                            library.new,
                            "module {name} =\n{}{}",
                            members.concat(),
                            literal("Q", None, "", Ty::Char)
                        )
                        .unwrap();
                        library.declare(
                            &of,
                            "O",
                            Declared {
                                ty,
                                renamed: true,
                                obsolete: false,
                            },
                        );
                        library.declare(
                            &of,
                            "P",
                            Declared {
                                ty: Ty::Text,
                                // Only a property or literal gets no answer.
                                renamed: second_compiled.is_some() && !is_value,
                                obsolete: false,
                            },
                        );
                        library.declare(
                            &of,
                            "Q",
                            Declared {
                                ty: Ty::Char,
                                renamed: false,
                                obsolete: false,
                            },
                        );
                        writeln!(library.old, "module {name} =").unwrap();
                        for member in ALL {
                            library.old.push_str(&literal(member, None, "", Ty::Byte));
                        }
                        library.declare_older(&format!("Old.{name}"), &ALL);
                        modules.push(name);
                    }
                }
            }
        }
    }
    (library, modules)
}

/// One use of a name.
struct Use {
    /// The kind of use, which the counts are by.
    kind: String,
    name: TextRange,
    /// The use with what is in front of the name.
    whole: TextRange,
    /// Whether F# accepts it.
    is_valid: bool,
}

/// A name of a module or type in front of another name, or of a type that is
/// written as one.
struct Qualifier {
    name: TextRange,
    /// Where the name ends with its type arguments, which is where F# can say
    /// that it ends.
    end: TextSize,
}

/// The program that uses the members, and where.
#[derive(Default)]
struct Program {
    text: String,
    uses: Vec<Use>,
    qualifiers: Vec<Qualifier>,
}

impl Program {
    fn end(&self) -> TextSize {
        TextSize::from(u32::try_from(self.text.len()).expect("a short program"))
    }

    /// Write `path`, a module or a type, each part of which is a [`Qualifier`].
    fn write_path(&mut self, path: &str) {
        for (i, part) in path.split('.').enumerate() {
            if i > 0 {
                self.text.push('.');
            }
            let start = self.end();
            let name = part.split('<').next().expect("a name");
            self.text.push_str(part);
            self.qualifiers.push(Qualifier {
                name: TextRange::at(start, TextSize::of(name)),
                end: self.end(),
            });
        }
    }

    /// Add a declaration that uses `name`, which F# accepts.
    fn add(&mut self, kind: &str, declaration: &str, of: Option<&str>, name: &str, rest: &str) {
        self.text.push_str(declaration);
        let start = self.end();
        if let Some(of) = of {
            self.write_path(of);
            self.text.push('.');
        }
        let name = {
            let start = self.end();
            self.text.push_str(name);
            TextRange::new(start, self.end())
        };
        self.text.push_str(rest);
        self.text.push('\n');
        self.uses.push(Use {
            kind: kind.to_string(),
            name,
            whole: TextRange::new(start, name.end()),
            is_valid: true,
        });
    }
}

/// The uses of `Q` and `R`, by kind: how many borzoi answers, and how many there
/// are.
type Counts = BTreeMap<String, (usize, usize)>;

/// Compare borzoi's answers for `program` with F#'s. Returns the wrong ones and
/// the counts for `Q` and `R`.
fn grade(program: &Program, dll: &Path, library: &Library) -> (Vec<String>, Counts) {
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
    let text = &program.text;
    let parsed = parse(text);
    assert!(parsed.errors.is_empty(), "{:?}", parsed.errors);
    let recovery = SyntaxRecovery::of(&parsed);
    let file = ImplFile::cast(parsed.root).expect("an implementation file");
    let resolved = resolve_file(&file, &ProjectItems::default(), &env, &recovery);
    let inferred = infer_file(&file, &resolved, &env, &PrecedingTypes::default());

    let path = fixture_file("renamed_members", text);
    let json = invoke_fcs_dump_project_with_refs(&[&path], &[dll]);
    let source = [(path, text.clone())];
    // What F# finds, by where the name ends: a member's full name, or `None`
    // for something of the file's own. At a module that two namespaces have, it
    // names both.
    let mut theirs: BTreeMap<usize, BTreeSet<Option<String>>> = BTreeMap::new();
    let [checked] = parse_fcs_uses_project(&json, &source)
        .try_into()
        .expect("the one file");
    for u in checked.uses {
        let full = u.full_name.filter(|_| u.decl.is_none());
        theirs.entry(u.end).or_default().insert(full);
    }

    let line_of = |at: usize| text[..at].matches('\n').count();
    let rejected: BTreeMap<usize, i64> = error_diagnostics(&json, &source)
        .into_iter()
        .map(|(_, start, _, number)| (line_of(start), number))
        .collect();
    let (mut wrong, mut counts) = (Vec::new(), Counts::new());
    // The program is one that F# accepts, but for the lines that say otherwise.
    let expected: BTreeSet<usize> = (program.uses.iter())
        .filter(|u| !u.is_valid)
        .map(|u| line_of(u.name.start().into()))
        .collect();
    let lines: Vec<&str> = text.lines().collect();
    for (line, number) in &rejected {
        if !expected.contains(line) {
            wrong.push(format!("F# rejects `{}`: FS{number:04}", lines[*line]));
        }
    }
    for line in &expected {
        if !rejected.contains_key(line) {
            wrong.push(format!("F# accepts `{}`", lines[*line]));
        }
    }
    // F# can go to an older type or module of the name for the member.
    let mut answered = 0;
    for q in &program.qualifiers {
        let ours = match resolved.resolution_at(q.name) {
            None | Some(Resolution::Deferred(_) | Resolution::Unresolved) => continue,
            Some(Resolution::Entity(handle)) => env.entity_full_name(handle),
            Some(other) => format!("{other:?}"),
        };
        answered += 1;
        let fsharps = [q.name.end(), q.end]
            .into_iter()
            .find_map(|end| theirs.get(&usize::from(end)));
        if fsharps.is_none_or(|all| !all.contains(&Some(ours.clone()))) {
            let line = text[..usize::from(q.name.start())].matches('\n').count();
            let line = text.lines().nth(line).expect("the line");
            wrong.push(format!(
                "`{}` in `{line}`: `{ours}`, F#'s {fsharps:?}",
                &text[q.name]
            ));
        }
    }
    // The rest are mostly in front of a renamed name.
    assert!(
        answered * 3 > program.qualifiers.len(),
        "only {answered} of {} qualifiers have an answer",
        program.qualifiers.len()
    );
    for u in &program.uses {
        let label = || {
            let line = text[..usize::from(u.name.start())].matches('\n').count();
            let line = text.lines().nth(line).expect("the line");
            format!("{}: `{}` in `{line}`", u.kind, &text[u.name])
        };
        let fsharps = theirs.get(&usize::from(u.name.end()));
        let ours = inferred
            .member_resolution_at(u.name)
            .or_else(|| resolved.resolution_at(u.name))
            .or_else(|| resolved.resolution_at(u.whole));
        let is_answered = match ours {
            None | Some(Resolution::Deferred(_) | Resolution::Unresolved) => false,
            Some(Resolution::Member { parent, idx }) => {
                let member = env.member_at(parent, idx);
                let found = format!(
                    "{}.{}",
                    env.entity_full_name(parent),
                    env.member_display_name(parent, idx)
                );
                let (ty, obsolete): (_, Option<&Obsolete>) = match member {
                    Member::Property(p) => (&p.ty, p.obsolete.as_ref()),
                    Member::Field(f) => (&f.ty, f.obsolete.as_ref()),
                    Member::Method(m) => (&m.signature.return_type, m.obsolete.as_ref()),
                    Member::Event(_) => panic!("{}: an event", label()),
                };
                if fsharps != Some(&BTreeSet::from([Some(found.clone())])) {
                    wrong.push(format!("{}: `{found}`, F#'s {fsharps:?}", label()));
                } else {
                    match library.declared.get(&found) {
                        Some(d)
                            if !d.renamed
                                && d.ty.matches(ty)
                                && d.obsolete == obsolete.is_some() => {}
                        d => wrong.push(format!(
                            "{}: `{found}` with {ty:?}, {obsolete:?}, but it is {d:?}",
                            label()
                        )),
                    }
                }
                true
            }
            Some(Resolution::Local(_) | Resolution::Item(_)) => {
                if fsharps != Some(&BTreeSet::from([None])) {
                    wrong.push(format!("{}: the file's own, F#'s {fsharps:?}", label()));
                }
                true
            }
            Some(other) => panic!("{}: {other:?}", label()),
        };
        let counted = match &text[u.name] {
            // Nothing renames these either.
            "V" | "W" | "X" => Some("Q"),
            name => Some(name).filter(|name| ["Q", "R"].contains(name)),
        };
        if let Some(name) = counted {
            let count = counts.entry(format!("{} {name}", u.kind)).or_default();
            count.0 += usize::from(is_answered);
            count.1 += 1;
        }
    }
    (wrong, counts)
}

/// `unanswered` is the kinds of use for which borzoi never answers for `Q` or
/// `R`. It answers for every other one.
fn assert_right(
    (wrong, counts): (Vec<String>, Counts),
    unanswered: &[&str],
    dll: &Path,
    uses: usize,
) {
    let some: Vec<&str> = wrong.iter().map(String::as_str).take(60).collect();
    assert!(
        wrong.is_empty(),
        "{} wrong of {uses} uses of {}:\n{}",
        wrong.len(),
        dll.display(),
        some.join("\n")
    );
    let none: Vec<&str> = counts
        .iter()
        .filter(|(kind, (answered, all))| {
            assert!(*answered == 0 || answered == all, "{counts:#?}");
            *answered == 0 && !kind.starts_with("assign instance of ")
        })
        .map(|(kind, _)| kind.as_str())
        .collect();
    assert_eq!(none, unanswered, "{}", dll.display());
}

/// These have no answer in a library where nothing is renamed either: a member
/// of a generic type, one of a type in a module that an older namespace has too,
/// unless the type is opened, a static that a type inherits, and any name after
/// an `open` of a module of which the reader leaves out a member. Nor has any
/// property of an instance that is assigned to.
const UNANSWERED_PROPERTIES: [&str; 30] = [
    "assign by the whole path of Generic Q",
    "assign by the whole path of HeirOfGeneric Q",
    "assign by the whole path of Measured Q",
    "assign opened Generic Q",
    "assign opened Measured Q",
    "assign static of Generic Q",
    "assign static of Heir Q",
    "assign static of HeirOfGeneric Q",
    "assign static of InModule Q",
    "assign static of Measured Q",
    "read by the whole path of Generic Q",
    "read by the whole path of HeirOfGeneric Q",
    "read by the whole path of Measured Q",
    "read instance of Generic Q",
    "read instance of Generic R",
    "read instance of HeirOfGeneric Q",
    "read instance of HeirOfGeneric R",
    "read instance of InModule Q",
    "read instance of InModule R",
    "read instance of Measured Q",
    "read opened Generic Q",
    "read opened Generic R",
    "read opened Measured Q",
    "read opened Measured R",
    "read static of Generic Q",
    "read static of Heir Q",
    "read static of HeirOfGeneric Q",
    "read static of InModule Q",
    "read static of InModule R",
    "read static of Measured Q",
];
const UNANSWERED_LITERALS: [&str; 4] = ["opened Q", "opened R", "pattern Q", "pattern R"];

#[test]
fn a_renamed_property_gets_no_answer() {
    let (library, types) = properties();
    let mut program = Program::default();
    program.text.push_str("module Use\nopen Old\nopen New\n");
    for (i, ty) in types.iter().enumerate() {
        for &name in &ty.used {
            // Of a type with a generic base type, borzoi takes the first name
            // of such a path for the type whatever it lacks, renamed or not.
            if ty.is_static && ty.owner == Owner::HeirOfGeneric && name == "R" {
                continue;
            }
            // F# finds nothing older or inherited there, and rejects a name
            // that the type lacks. With `R`, that has nothing to do with a
            // rename.
            let is_alone = ty.is_alone();
            if is_alone && name == "R" {
                continue;
            }
            for (access, rest) in ty.ways_to_use(name) {
                let (kind, owner) = (access.describe(), ty.owner);
                let suffix = format!("{i}{name}{access:?}");
                if ty.is_static {
                    let kind = format!("{kind} static of {owner:?}");
                    let head = format!("let u{suffix} () = ");
                    program.add(&kind, &head, Some(&ty.written), name, &rest);
                    program.uses.last_mut().expect("a use").is_valid = !is_alone || ty.has(name);
                    // By its whole path, nothing older is in the way.
                    if ![Owner::Class, Owner::Heir].contains(&owner) && ty.has(name) {
                        let kind = format!("{} by the whole path of {owner:?}", access.describe());
                        let path = format!("New.{}", ty.written);
                        let head = format!("let w{suffix} () = ");
                        program.add(&kind, &head, Some(&path), name, &rest);
                    }
                } else {
                    // F# sets a property of a struct only where it can change.
                    let (open, close) = match (owner, access) {
                        (Owner::Struct, Way::Assign) => ("byref<", ">"),
                        _ => ("", ""),
                    };
                    write!(program.text, "let u{suffix} (x: {open}").unwrap();
                    program.write_path(&ty.written);
                    let kind = format!("{kind} instance of {owner:?}");
                    program.add(&kind, &format!("{close}) = x."), None, name, &rest);
                    program.uses.last_mut().expect("a use").is_valid = !is_alone || ty.has(name);
                }
            }
        }
    }
    for ty in types.iter().filter(|ty| ty.is_static) {
        writeln!(program.text, "module Open{} =", ty.name.replace('.', "_")).unwrap();
        for name in &ty.used {
            writeln!(program.text, "    let {name} = 4uy").unwrap();
        }
        program.text.push_str("    open type New.");
        program.write_path(&ty.written);
        program.text.push('\n');
        for &name in &ty.used {
            let ways = match ty.owner {
                // This doesn't open what the type inherits, so the name is still
                // the module's own.
                Owner::Heir | Owner::HeirOfGeneric => vec![(Way::Read, String::new())],
                _ => ty.ways_to_use(name),
            };
            for (access, rest) in ways {
                let kind = format!("{} opened {:?}", access.describe(), ty.owner);
                let head = format!("    let use{name}{access:?} () = ");
                program.add(&kind, &head, None, name, &rest);
            }
        }
    }
    let dlls = build_with_reference_assembly(
        "renamed_properties_env",
        "RenamedProperties",
        &library.source(),
    );
    for dll in dlls {
        let graded = grade(&program, &dll, &library);
        assert_right(graded, &UNANSWERED_PROPERTIES, &dll, program.uses.len());
    }
}

#[test]
fn a_renamed_literal_gets_no_answer() {
    let (library, modules) = literals();
    let mut program = Program::default();
    program.text.push_str("module Use\nopen Old\nopen New\n");
    for module in &modules {
        for name in ALL {
            program.add(
                "in a module",
                &format!("let u{module}{name} () = "),
                Some(module),
                name,
                "",
            );
        }
        writeln!(program.text, "module Open{module} =").unwrap();
        program.text.push_str("    open Old.");
        program.write_path(module);
        program.text.push_str("\n    open New.");
        program.write_path(module);
        program.text.push('\n');
        for name in ALL {
            program.add(
                "opened",
                &format!("    let use{name} () = "),
                None,
                name,
                "",
            );
            program.add(
                "pattern",
                &format!("    let match{name} v = match v with "),
                None,
                name,
                " -> 1 | _ -> 2",
            );
        }
    }
    let dlls =
        build_with_reference_assembly("renamed_literals_env", "RenamedLiterals", &library.source());
    for dll in dlls {
        let graded = grade(&program, &dll, &library);
        assert_right(graded, &UNANSWERED_LITERALS, &dll, program.uses.len());
    }
}
