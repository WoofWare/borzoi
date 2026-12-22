//! Which texts the oracle's `check-currencies` refuses, and that it answers
//! every other text of the table here, each within a bound.
//!
//! FCS's conversion of a typed tree (`FSharpExprConvert`, `Exprs.fs`) does
//! not finish for a use of a member of this class: an instance member, not an
//! extension, that compiles as a static method and has two or more
//! parameters in one group. `ConvModuleValueOrMemberUseLinear` reads such a
//! use's arguments with the object among them and the member's parameter
//! groups without it, takes the object for a first group given too few
//! values, rewrites the use and starts again on a use of the same shape. The
//! members of the class are those of a union with a null case
//! (`UseNullAsTrueValue`) that no dispatch slot makes an instance method, and
//! those marked `CompilationRepresentation(Static)`. A union with a null case
//! whose equality the compiler makes declares one that the compiler also
//! uses, `Equals(T, IEqualityComparer)`, so a walk of such a text's typed
//! tree never ends (#1589).
//!
//! Nor does it finish for a use of a member of a second class: a static
//! member or a constructor, no extension, dispatch slot or slot's
//! implementation, stated to compile as an instance method
//! (`CompilationRepresentation(Instance)`, which wins over `Static` where
//! both are stated). `takesInstanceArg` takes such a member to take an
//! object, and the same rewriting follows, whatever its parameters; a call
//! of one with no parameter, and a base constructor under `inherit`, end the
//! oracle's process instead (#1713). A constructor takes an object only
//! where it is not called plainly (under `inherit`, as an object
//! expression's base, from another constructor), so a text that only calls
//! one plainly is refused though FCS converts it.
//!
//! `check-currencies` therefore refuses, before it reads any body, a text
//! that *declares* a member of either class
//! (`membersCompiledStaticWithAGroupOfTwo` and `membersStaticStatedInstance`
//! in `tools/fcs-dump`), with an error of the class's own wording
//! ([`Class`]) that names the members; and it answers every other text of
//! the table here. The table holds that claim, cell by cell:
//!
//! * the union table: the attribute or not, by how equality and comparison
//!   are provided, by the shape of the cases;
//! * the member table: an instance or static member by its host type (a
//!   union with a null case or without, a record, a struct record, a class),
//!   the compiled form it is given, its parameters, and how the text uses it;
//! * a list of texts that are neither: among them a self-call, an intrinsic
//!   augmentation, both forms stated at once, constructors stated in either
//!   form and used every way, a module's function stated in either form, and
//!   extension members stated `Instance`, the last two and constructors
//!   stated `Static` answered.
//!
//! What each cell must get is derived from how its text is built
//! ([`Expected`]), and the oracle reads FCS's symbols of the text, so the two
//! are independent. Every request has a short bound ([`bound`]), on a child
//! that stands in a slot of the oracle's pool while the table runs: a text
//! the oracle neither refuses nor can walk fails its cell by name when the
//! bound passes, where a pool's child would be waited for until the run's
//! child bound, twice. Each answer is read by the check-level comparison's
//! own decoder ([`Record`]).
//!
//! The refusal is wider than the fault. A text that declares such a member
//! and puts no body through a use of it converts whole, and is refused all
//! the same (#1702): FCS reports no symbol use for some uses (a builder's
//! `Bind` called by `let!`), so the uses a text holds cannot be read without
//! the conversion. Those cells are marked (`converts` of
//! [`Expected::Refused`]), counted ([`CONVERTIBLE_AND_REFUSED`]), and each is
//! shown to convert by the oracle's `types` kind, which walks the same tree
//! and refuses nothing. That a body of every other refused cell uses the
//! member is how the cell is built, and is not checked: the walk that would
//! show it does not return.
//!
//! Outside the claim, a text `check-currencies` does not refuse and gives no
//! answer, so that no cell here is one: a text that *uses* a member of either
//! class declared elsewhere, as `(Some 1).Equals(Some 2, comparer)` uses
//! FSharp.Core's (#1703). The oracle's other kinds that walk a typed tree
//! refuse neither class (#1704). A text that quotes a use of a static member
//! of the second class (`<@ T.M(1) @>`), or uses one in a
//! `[<ReflectedDefinition>]` body, gets no answer either, and is refused by
//! nothing here: FCS translates a quotation, and such a body, while it checks
//! the text, with the same rewriting, so the oracle's process ends inside the
//! check, before the declarations the refusal reads are reached.

use std::collections::BTreeSet;
use std::path::Path;
use std::time::{Duration, Instant};

use borzoi_oracle_harness::{BatchChild, BatchFailure, default_timeout};
use serde::Deserialize;
use serde_json::Value;

use super::check_level::{Record, RejectedRecord, SourceKind, check};
use super::panic_message;
use crate::common::{catch_unwind_silent, file_batch_request, with_bounded_file_batch_child};

/// What a cell's text must get from `check-currencies`.
#[derive(Debug, PartialEq, Eq)]
enum Expected {
    /// A check with no error.
    Clean,
    /// A check with these error codes.
    Rejected(BTreeSet<i64>),
    /// The refusal.
    Refused {
        /// Which of the oracle's two refusals.
        class: Class,
        /// The documentation signature of each member of the class the text
        /// declares, in the order FCS's implementation file holds them: the
        /// compiler's own before the text's.
        members: Vec<String>,
        /// Whether FCS converts the text's typed tree whole, as no body of
        /// it uses such a member: the refusal is then wider than the fault.
        converts: bool,
    },
}

/// What a cell's text got.
#[derive(Debug, PartialEq, Eq)]
enum Outcome {
    Clean,
    Rejected(BTreeSet<i64>),
    /// The oracle's error, in its words.
    Refused(String),
}

/// A class of member FCS cannot convert a use of, which `check-currencies`
/// refuses a text for declaring.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Class {
    /// An instance member, no extension, that compiles as a static method
    /// and has two or more parameters in one group
    /// (`membersCompiledStaticWithAGroupOfTwo`).
    StaticWithAGroupOfTwo,
    /// A static member or a constructor, no extension, stated to compile as
    /// an instance method (`membersStaticStatedInstance`).
    StaticStatedInstance,
}

impl Class {
    /// The words of the oracle's refusal before the members it names.
    fn refusal(self) -> &'static str {
        match self {
            Class::StaticWithAGroupOfTwo => {
                "check-currencies: the text declares a member FCS cannot convert a use of \
                 (an instance member that compiles as a static method and has two or more \
                 parameters in one group), so its typed tree is not read: "
            }
            Class::StaticStatedInstance => {
                "check-currencies: the text declares a member FCS cannot convert a use of \
                 (a static member or a constructor stated to compile as an instance method), so \
                 its typed tree is not read: "
            }
        }
    }
}

impl Expected {
    fn rejected(codes: &[i64]) -> Expected {
        Expected::Rejected(codes.iter().copied().collect())
    }

    /// The refusal for `members` of the class of an instance member with a
    /// group of two, of a text some body of which uses one.
    fn refused(members: &[&str]) -> Expected {
        Expected::refused_as(Class::StaticWithAGroupOfTwo, members, false)
    }

    /// The refusal for `members` of the class of an instance member with a
    /// group of two, of a text no body of which uses one.
    fn refused_though_convertible(members: &[&str]) -> Expected {
        Expected::refused_as(Class::StaticWithAGroupOfTwo, members, true)
    }

    /// The refusal for `members` of `class`.
    fn refused_as(class: Class, members: &[&str], converts: bool) -> Expected {
        Expected::Refused {
            class,
            members: members.iter().map(|member| (*member).to_owned()).collect(),
            converts,
        }
    }

    /// The outcome that meets the expectation: for a refusal, the error that
    /// names exactly the members, in order.
    fn outcome(&self) -> Outcome {
        match self {
            Expected::Clean => Outcome::Clean,
            Expected::Rejected(codes) => Outcome::Rejected(codes.clone()),
            Expected::Refused { class, members, .. } => {
                Outcome::Refused(format!("{}{}", class.refusal(), members.join(", ")))
            }
        }
    }
}

/// One text of the table.
struct Cell {
    name: String,
    kind: SourceKind,
    text: String,
    expected: Expected,
}

/// The attribute that gives a union a null case.
const NULL_CASE: &str =
    "[<CompilationRepresentation(CompilationRepresentationFlags.UseNullAsTrueValue)>]\n";
/// The attribute that compiles an instance member as a static method.
const STATIC_FORM: &str = "[<CompilationRepresentation(CompilationRepresentationFlags.Static)>]\n";
/// The attribute that compiles an instance member as an instance method.
const INSTANCE_FORM: &str =
    "[<CompilationRepresentation(CompilationRepresentationFlags.Instance)>]\n";

/// How a union's equality and comparison are provided.
struct Equality {
    name: &'static str,
    attribute: &'static str,
    members: &'static str,
    /// Whether the compiler makes the union's equality, and with it the
    /// `Equals(T, IEqualityComparer)` that `Equals(obj, IEqualityComparer)`
    /// calls.
    compiler_made: bool,
    /// Whether the attribute is `ReferenceEquality`, which a struct may not
    /// have (FS0376).
    reference: bool,
}

const EQUALITIES: [Equality; 7] = [
    Equality {
        name: "nothing stated",
        attribute: "",
        members: "",
        compiler_made: true,
        reference: false,
    },
    Equality {
        name: "structural, stated",
        attribute: "[<StructuralEquality; StructuralComparison>]\n",
        members: "",
        compiler_made: true,
        reference: false,
    },
    Equality {
        name: "no comparison",
        attribute: "[<NoComparison>]\n",
        members: "",
        compiler_made: true,
        reference: false,
    },
    Equality {
        name: "no equality",
        attribute: "[<NoEquality; NoComparison>]\n",
        members: "",
        compiler_made: false,
        reference: false,
    },
    Equality {
        name: "reference",
        attribute: "[<ReferenceEquality>]\n",
        members: "",
        compiler_made: false,
        reference: true,
    },
    Equality {
        name: "custom equality",
        attribute: "[<CustomEquality; NoComparison>]\n",
        members: "    override _.Equals(_: obj) = false\n    override _.GetHashCode() = 0\n",
        compiler_made: false,
        reference: false,
    },
    Equality {
        name: "custom equality and comparison",
        attribute: "[<CustomEquality; CustomComparison>]\n",
        members: "    override _.Equals(_: obj) = false\n    override _.GetHashCode() = 0\n    \
                  interface System.IComparable with\n        member _.CompareTo(_: obj) = 0\n",
        compiler_made: false,
        reference: false,
    },
];

/// The cases of a union.
struct Shape {
    name: &'static str,
    attribute: &'static str,
    head: &'static str,
    cases: &'static str,
    /// Whether F# lets the union have a null case: exactly one case with no
    /// field and at least one with a field (FS1196 otherwise).
    takes_null_case: bool,
    is_struct: bool,
    /// The union and a value of it in a documentation signature.
    doc_type: &'static str,
    doc_value: &'static str,
}

const SHAPES: [Shape; 8] = [
    Shape {
        name: "one case without a field, one with",
        attribute: "",
        head: "DU",
        cases: "    | A\n    | B of string\n",
        takes_null_case: true,
        is_struct: false,
        doc_type: "Checked.DU",
        doc_value: "Checked.DU",
    },
    Shape {
        name: "one case without a field, two with",
        attribute: "",
        head: "DU",
        cases: "    | A\n    | B of string\n    | C of int * int\n",
        takes_null_case: true,
        is_struct: false,
        doc_type: "Checked.DU",
        doc_value: "Checked.DU",
    },
    Shape {
        name: "generic",
        attribute: "",
        head: "DU<'T>",
        cases: "    | A\n    | B of 'T\n",
        takes_null_case: true,
        is_struct: false,
        doc_type: "Checked.DU`1",
        doc_value: "Checked.DU{`0}",
    },
    Shape {
        name: "struct",
        attribute: "[<Struct>]\n",
        head: "DU",
        cases: "    | A\n    | B of string\n",
        takes_null_case: true,
        is_struct: true,
        doc_type: "Checked.DU",
        doc_value: "Checked.DU",
    },
    Shape {
        name: "two cases without a field, one with",
        attribute: "",
        head: "DU",
        cases: "    | A\n    | B\n    | C of string\n",
        takes_null_case: false,
        is_struct: false,
        doc_type: "Checked.DU",
        doc_value: "Checked.DU",
    },
    Shape {
        name: "no case with a field",
        attribute: "",
        head: "DU",
        cases: "    | A\n    | B\n",
        takes_null_case: false,
        is_struct: false,
        doc_type: "Checked.DU",
        doc_value: "Checked.DU",
    },
    Shape {
        name: "no case without a field",
        attribute: "",
        head: "DU",
        cases: "    | B of string\n    | C of int\n",
        takes_null_case: false,
        is_struct: false,
        doc_type: "Checked.DU",
        doc_value: "Checked.DU",
    },
    Shape {
        name: "one case",
        attribute: "",
        head: "DU",
        cases: "    | B of string\n",
        takes_null_case: false,
        is_struct: false,
        doc_type: "Checked.DU",
        doc_value: "Checked.DU",
    },
];

/// The union table's cell.
fn union_cell(null_case: bool, equality: &Equality, shape: &Shape, kind: SourceKind) -> Cell {
    let expected = if null_case && !shape.takes_null_case {
        Expected::rejected(&[1196])
    } else if shape.is_struct && equality.reference {
        Expected::rejected(&[376])
    } else if null_case && equality.compiler_made {
        Expected::refused(&[&format!(
            "M:{}.Equals({},System.Collections.IEqualityComparer)",
            shape.doc_type, shape.doc_value
        )])
    } else {
        Expected::Clean
    };
    Cell {
        name: format!(
            "union, {}, equality {}, {}, as {kind:?}",
            if null_case {
                "a null case"
            } else {
                "no null case"
            },
            equality.name,
            shape.name
        ),
        kind,
        text: format!(
            "{}{}{}type {} =\n{}{}",
            if null_case { NULL_CASE } else { "" },
            equality.attribute,
            shape.attribute,
            shape.head,
            shape.cases,
            equality.members
        ),
        expected,
    }
}

/// The union table: every combination as a file, and one row of it (a null
/// case and nothing stated of equality, every shape) as a script too. The
/// other rows are held as files alone, so the table does not say how a script
/// of theirs is answered.
fn union_cells() -> Vec<Cell> {
    let mut cells = Vec::new();
    for null_case in [true, false] {
        for equality in &EQUALITIES {
            for shape in &SHAPES {
                cells.push(union_cell(null_case, equality, shape, SourceKind::File));
            }
        }
    }
    for shape in &SHAPES {
        cells.push(union_cell(true, &EQUALITIES[0], shape, SourceKind::Script));
    }
    cells
}

/// A type a member is declared on. None has an equality the compiler makes,
/// so the member under test is the only one of either class it could declare.
struct Host {
    name: &'static str,
    /// The type's declaration, its members to follow at an indent of four.
    declaration: &'static str,
    /// An expression of the type.
    value: &'static str,
    /// Whether the type is a union with a null case, whose instance members
    /// compile as static methods unless stated otherwise.
    null_case: bool,
    /// Whether the type is a struct, so that [`Host::value`] is no place a
    /// setter can write to (FS0257).
    is_struct: bool,
}

const HOSTS: [Host; 5] = [
    Host {
        name: "a union with a null case",
        declaration: "[<CompilationRepresentation(CompilationRepresentationFlags.UseNullAsTrueValue)>]\n\
                      [<NoEquality; NoComparison>]\ntype T =\n    | A\n    | B of string\n",
        value: "(B \"x\")",
        null_case: true,
        is_struct: false,
    },
    Host {
        name: "a union",
        declaration: "[<NoEquality; NoComparison>]\ntype T =\n    | A\n    | B of string\n",
        value: "(B \"x\")",
        null_case: false,
        is_struct: false,
    },
    Host {
        name: "a record",
        declaration: "[<NoEquality; NoComparison>]\ntype T =\n    { F: int }\n",
        value: "{ F = 1 }",
        null_case: false,
        is_struct: false,
    },
    Host {
        name: "a struct record",
        declaration: "[<Struct; NoEquality; NoComparison>]\ntype T =\n    { F: int }\n",
        value: "{ F = 1 }",
        null_case: false,
        is_struct: true,
    },
    Host {
        name: "a class",
        declaration: "type T() =\n",
        value: "(T())",
        null_case: false,
        is_struct: false,
    },
];

/// The compiled form a member's declaration states.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Form {
    Unstated,
    Static,
    Instance,
}

impl Form {
    const ALL: [Form; 3] = [Form::Unstated, Form::Static, Form::Instance];

    fn attribute(self) -> &'static str {
        match self {
            Form::Unstated => "",
            Form::Static => STATIC_FORM,
            Form::Instance => INSTANCE_FORM,
        }
    }
}

/// Whether a [`Member`] is an instance or a static member, and its
/// documentation signature where a form would put it in a refused class.
#[derive(Clone, Copy, Debug)]
enum Receiver {
    /// An instance member, with its documentation signature if one of its
    /// parameter groups has two or more parameters.
    Instance { wide: Option<&'static str> },
    /// A static member, with its documentation signature.
    Static { signature: &'static str },
}

/// A member of a [`Host`].
struct Member {
    name: &'static str,
    declaration: &'static str,
    /// A use that calls it, `{r}` standing for a value of the host.
    call: &'static str,
    receiver: Receiver,
    /// Whether [`Member::call`] writes to the value it is called on.
    writes: bool,
    /// Whether it is a method named `M`, which a text can also take as a
    /// function and name in `nameof`.
    is_method: bool,
}

const MEMBERS: [Member; 16] = [
    Member {
        name: "no parameter",
        declaration: "member this.M() = 1",
        call: "{r}.M()",
        receiver: Receiver::Instance { wide: None },
        writes: false,
        is_method: false,
    },
    Member {
        name: "one parameter",
        declaration: "member this.M(x: int) = x",
        call: "{r}.M(1)",
        receiver: Receiver::Instance { wide: None },
        writes: false,
        is_method: true,
    },
    Member {
        name: "two parameters",
        declaration: "member this.M(x: int, y: int) = x + y",
        call: "{r}.M(1, 2)",
        receiver: Receiver::Instance {
            wide: Some("M:Checked.T.M(System.Int32,System.Int32)"),
        },
        writes: false,
        is_method: true,
    },
    Member {
        name: "three parameters",
        declaration: "member this.M(x: int, y: int, z: int) = x + y + z",
        call: "{r}.M(1, 2, 3)",
        receiver: Receiver::Instance {
            wide: Some("M:Checked.T.M(System.Int32,System.Int32,System.Int32)"),
        },
        writes: false,
        is_method: false,
    },
    Member {
        name: "two groups of one parameter",
        declaration: "member this.M (x: int) (y: int) = x + y",
        call: "{r}.M 1 2",
        receiver: Receiver::Instance { wide: None },
        writes: false,
        is_method: true,
    },
    Member {
        name: "one parameter that is a pair",
        declaration: "member this.M(p: int * int) = fst p",
        call: "{r}.M((1, 2))",
        receiver: Receiver::Instance { wide: None },
        writes: false,
        is_method: false,
    },
    Member {
        name: "a property",
        declaration: "member this.P = 1",
        call: "{r}.P",
        receiver: Receiver::Instance { wide: None },
        writes: false,
        is_method: false,
    },
    Member {
        name: "an indexer of two",
        declaration: "member this.Item with get (i: int, j: int) = i + j",
        call: "{r}.[1, 2]",
        receiver: Receiver::Instance {
            wide: Some("P:Checked.T.Item(System.Int32,System.Int32)"),
        },
        writes: false,
        is_method: false,
    },
    Member {
        name: "an indexer's setter",
        declaration: "member this.Item with set (i: int) (v: int) = ignore (i + v)",
        call: "{r}.[1] <- 2",
        receiver: Receiver::Instance {
            wide: Some("P:Checked.T.Item(System.Int32,System.Int32)"),
        },
        writes: true,
        is_method: false,
    },
    Member {
        name: "a static member of no parameter",
        declaration: "static member M() = 1",
        call: "T.M()",
        receiver: Receiver::Static {
            signature: "M:Checked.T.M",
        },
        writes: false,
        is_method: false,
    },
    Member {
        name: "a static member of one parameter",
        declaration: "static member M(x: int) = x",
        call: "T.M(1)",
        receiver: Receiver::Static {
            signature: "M:Checked.T.M(System.Int32)",
        },
        writes: false,
        is_method: true,
    },
    Member {
        name: "a static member of two parameters",
        declaration: "static member M(x: int, y: int) = x + y",
        call: "T.M(1, 2)",
        receiver: Receiver::Static {
            signature: "M:Checked.T.M(System.Int32,System.Int32)",
        },
        writes: false,
        is_method: true,
    },
    Member {
        name: "a static member of two groups of one parameter",
        declaration: "static member M (x: int) (y: int) = x + y",
        call: "T.M 1 2",
        receiver: Receiver::Static {
            signature: "M:Checked.T.M(System.Int32,System.Int32)",
        },
        writes: false,
        is_method: true,
    },
    Member {
        name: "a static property",
        declaration: "static member P = 1",
        call: "T.P",
        receiver: Receiver::Static {
            signature: "P:Checked.T.P",
        },
        writes: false,
        is_method: false,
    },
    Member {
        name: "a static property's setter",
        declaration: "static member P with set (v: int) = ignore v",
        call: "T.P <- 2",
        receiver: Receiver::Static {
            signature: "P:Checked.T.P(System.Int32)",
        },
        writes: false,
        is_method: false,
    },
    Member {
        name: "an operator",
        declaration: "static member (+) (a: T, b: T) = a",
        call: "{r} + {r}",
        receiver: Receiver::Static {
            signature: "M:Checked.T.op_Addition(Checked.T,Checked.T)",
        },
        writes: false,
        is_method: false,
    },
];

/// How a text uses the member it declares.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Use {
    /// It does not.
    Unused,
    Called,
    /// Taken as a function, with no argument.
    FirstClass,
    /// Named in `nameof`, which reads no member.
    NameOf,
}

impl Use {
    /// Whether a body of the text holds a use of the member for FCS to
    /// convert.
    fn is_in_a_body(self) -> bool {
        match self {
            Use::Unused | Use::NameOf => false,
            Use::Called | Use::FirstClass => true,
        }
    }
}

/// What a member's cell must get, by where the member sits and how it is used.
fn member_expected(host: &Host, form: Form, member: &Member, used: Use) -> Expected {
    if host.is_struct && member.writes && used == Use::Called {
        return Expected::rejected(&[257]);
    }
    match member.receiver {
        Receiver::Instance { wide } => {
            let compiles_static = match form {
                Form::Unstated => host.null_case,
                Form::Static => true,
                Form::Instance => false,
            };
            match wide {
                Some(signature) if compiles_static && used.is_in_a_body() => {
                    Expected::refused(&[signature])
                }
                Some(signature) if compiles_static => {
                    Expected::refused_though_convertible(&[signature])
                }
                _ => Expected::Clean,
            }
        }
        Receiver::Static { signature } => match form {
            Form::Instance => Expected::refused_as(
                Class::StaticStatedInstance,
                &[signature],
                !used.is_in_a_body(),
            ),
            Form::Unstated | Form::Static => Expected::Clean,
        },
    }
}

/// The member table: every host, form and member, by each use the member
/// has.
fn member_cells() -> Vec<Cell> {
    let mut cells = Vec::new();
    for host in &HOSTS {
        for form in Form::ALL {
            for member in &MEMBERS {
                let uses: &[Use] = if member.is_method {
                    &[Use::Unused, Use::Called, Use::FirstClass, Use::NameOf]
                } else {
                    &[Use::Unused, Use::Called]
                };
                let owner = match member.receiver {
                    Receiver::Instance { .. } => host.value,
                    Receiver::Static { .. } => "T",
                };
                for &used in uses {
                    let use_text = match used {
                        Use::Unused => String::new(),
                        Use::Called => {
                            format!("let r = {}\n", member.call.replace("{r}", host.value))
                        }
                        Use::FirstClass => format!("let f = {owner}.M\n"),
                        Use::NameOf => match member.receiver {
                            Receiver::Instance { .. } => {
                                "let n = nameof (Unchecked.defaultof<T>.M)\n".to_owned()
                            }
                            Receiver::Static { .. } => "let n = nameof T.M\n".to_owned(),
                        },
                    };
                    cells.push(Cell {
                        name: format!(
                            "member, on {}, form {form:?}, {}, {used:?}",
                            host.name, member.name
                        ),
                        kind: SourceKind::File,
                        text: format!(
                            "{}    {}{}{}\n{use_text}",
                            host.declaration,
                            form.attribute(),
                            if form == Form::Unstated { "" } else { "    " },
                            member.declaration
                        ),
                        expected: member_expected(host, form, member, used),
                    });
                }
            }
        }
    }
    cells
}

/// The texts that are neither table's: the other routes by which a body
/// comes to use a member, members with more than one parameter group, the
/// members of the class's neighbours, and where a declaration sits.
fn other_cells() -> Vec<Cell> {
    /// A union with a null case and no equality, its members to follow.
    const HOST: &str = "[<CompilationRepresentation(CompilationRepresentationFlags.UseNullAsTrueValue)>]\n\
                        [<NoEquality; NoComparison>]\ntype T =\n    | A\n    | B of string\n";
    const COMPARER: &str = "LanguagePrimitives.GenericEqualityComparer";
    const M2: &str = "M:Checked.T.M(System.Int32,System.Int32)";
    const EQUALS: &str = "M:Checked.DU.Equals(Checked.DU,System.Collections.IEqualityComparer)";
    let file = |name: &str, text: String, expected: Expected| Cell {
        name: name.to_owned(),
        kind: SourceKind::File,
        text,
        expected,
    };
    vec![
        file(
            "a null-case union's compiler-made equality, called",
            format!(
                "{NULL_CASE}type DU =\n    | A\n    | B of string\n\
                 let r = (B \"x\").Equals(B \"y\", {COMPARER})\n"
            ),
            Expected::refused(&[EQUALS]),
        ),
        file(
            "a union's compiler-made equality, called",
            format!(
                "type DU =\n    | A\n    | B of string\nlet r = (B \"x\").Equals(B \"y\", {COMPARER})\n"
            ),
            Expected::Clean,
        ),
        file(
            "a record's compiler-made equality, called",
            format!("type R = {{ F: int }}\nlet r = {{ F = 1 }}.Equals({{ F = 2 }}, {COMPARER})\n"),
            Expected::Clean,
        ),
        file(
            "a null-case union with compiler-made equality, private in a nested module",
            "module Outer =\n    module Inner =\n        \
             [<CompilationRepresentation(CompilationRepresentationFlags.UseNullAsTrueValue)>]\n        \
             type private DU =\n            | A\n            | B of string\n"
                .to_owned(),
            Expected::refused(&[
                "M:Checked.Outer.Inner.DU.Equals(Checked.Outer.Inner.DU,System.Collections.IEqualityComparer)",
            ]),
        ),
        file(
            "a null-case union with compiler-made equality and a member of two parameters",
            format!(
                "{NULL_CASE}type DU =\n    | A\n    | B of string\n    \
                 member this.M(x: int, y: int) = x + y\n"
            ),
            Expected::refused(&[EQUALS, "M:Checked.DU.M(System.Int32,System.Int32)"]),
        ),
        file(
            "a struct union with a null case, a member of two parameters, called",
            format!(
                "{NULL_CASE}[<Struct; NoEquality; NoComparison>]\ntype T =\n    | A\n    | B of string\n    \
                 member this.M(x: int, y: int) = x + y\nlet r = (B \"x\").M(1, 2)\n"
            ),
            Expected::refused(&[M2]),
        ),
        file(
            "a class's member in static form, called",
            format!(
                "type C() =\n    {STATIC_FORM}    member this.M(x: int, y: int) = x + y\n\
                 let r = C().M(1, 2)\n"
            ),
            Expected::refused(&["M:Checked.C.M(System.Int32,System.Int32)"]),
        ),
        file(
            "a class's member in static form, unused",
            format!("type C() =\n    {STATIC_FORM}    member this.M(x: int, y: int) = x + y\n"),
            Expected::refused_though_convertible(&["M:Checked.C.M(System.Int32,System.Int32)"]),
        ),
        file(
            "a second group of two parameters, called",
            format!("{HOST}    member this.M (x: int) (y: int, z: int) = x + y + z\nlet r = (B \"x\").M 1 (2, 3)\n"),
            Expected::refused(&["M:Checked.T.M(System.Int32,System.Int32,System.Int32)"]),
        ),
        file(
            "a second group of two parameters, unused",
            format!("{HOST}    member this.M (x: int) (y: int, z: int) = x + y + z\n"),
            Expected::refused_though_convertible(&[
                "M:Checked.T.M(System.Int32,System.Int32,System.Int32)",
            ]),
        ),
        file(
            "a second group of two parameters after a pair, called with a pair written out",
            format!(
                "{HOST}    member this.M (p: int * int) (y: int, z: int) = fst p + y + z\n\
                 let r = (B \"x\").M (1, 2) (3, 4)\n"
            ),
            Expected::refused(&[
                "M:Checked.T.M(System.Tuple{System.Int32,System.Int32},System.Int32,System.Int32)",
            ]),
        ),
        file(
            "a first group of two parameters and a second of one, called",
            format!("{HOST}    member this.M (x: int, y: int) (z: int) = x + y + z\nlet r = (B \"x\").M (1, 2) 3\n"),
            Expected::refused(&["M:Checked.T.M(System.Int32,System.Int32,System.Int32)"]),
        ),
        file(
            "three groups of one parameter, called",
            format!("{HOST}    member this.M (x: int) (y: int) (z: int) = x + y + z\nlet r = (B \"x\").M 1 2 3\n"),
            Expected::Clean,
        ),
        file(
            "two groups of one parameter, given one",
            format!("{HOST}    member this.M (x: int) (y: int) = x + y\nlet f = (B \"x\").M 1\n"),
            Expected::Clean,
        ),
        file(
            "a member that calls itself",
            format!("{HOST}    member this.M(x: int, y: int) : int = this.M(y, x)\n"),
            Expected::refused(&[M2]),
        ),
        file(
            "a member called in a quotation",
            format!("{HOST}    member this.M(x: int, y: int) = x + y\nlet q = <@ (B \"x\").M(1, 2) @>\n"),
            Expected::refused(&[M2]),
        ),
        file(
            "a member called in a lambda",
            format!("{HOST}    member this.M(x: int, y: int) = x + y\nlet f () = fun () -> (B \"x\").M(1, 2)\n"),
            Expected::refused(&[M2]),
        ),
        file(
            "a builder's Bind, called by let!",
            format!(
                "{HOST}    member this.Bind(x: int, f: int -> int) = f x\n    \
                 member this.Return(x: int) = x\nlet b = B \"x\"\nlet r = b {{ let! x = 1 in return x }}\n"
            ),
            Expected::refused(&[
                "M:Checked.T.Bind(System.Int32,Microsoft.FSharp.Core.FSharpFunc{System.Int32,System.Int32})",
            ]),
        ),
        file(
            "a builder's Bind, unused",
            format!(
                "{HOST}    member this.Bind(x: int, f: int -> int) = f x\n    \
                 member this.Return(x: int) = x\n"
            ),
            Expected::refused_though_convertible(&[
                "M:Checked.T.Bind(System.Int32,Microsoft.FSharp.Core.FSharpFunc{System.Int32,System.Int32})",
            ]),
        ),
        file(
            "a GetSlice, called by a slice",
            format!(
                "{HOST}    member this.GetSlice(a: int option, b: int option) = 1\nlet r = (B \"x\").[1..2]\n"
            ),
            Expected::refused(&[
                "M:Checked.T.GetSlice(Microsoft.FSharp.Core.FSharpOption{System.Int32},Microsoft.FSharp.Core.FSharpOption{System.Int32})",
            ]),
        ),
        file(
            "an indexer with a getter of one and a setter, the setter used",
            format!(
                "{HOST}    member this.Item\n        with get (i: int) = i\n        \
                 and set (i: int) (v: int) = ignore (i + v)\n(B \"x\").[1] <- 2\n"
            ),
            Expected::refused(&["P:Checked.T.Item(System.Int32,System.Int32)"]),
        ),
        file(
            "an indexer with a getter of one and a setter, the getter used",
            format!(
                "{HOST}    member this.Item\n        with get (i: int) = i\n        \
                 and set (i: int) (v: int) = ignore (i + v)\nlet r = (B \"x\").[1]\n"
            ),
            Expected::refused_though_convertible(&["P:Checked.T.Item(System.Int32,System.Int32)"]),
        ),
        file(
            "a property's setter, used",
            format!("{HOST}    member this.P with set (v: int) = ignore v\n(B \"x\").P <- 2\n"),
            Expected::Clean,
        ),
        file(
            "an extension member of two parameters, called",
            format!(
                "{HOST}module E =\n    type T with\n        member this.X(x: int, y: int) = x + y\n\
                 open E\nlet r = (B \"x\").X(1, 2)\n"
            ),
            Expected::Clean,
        ),
        file(
            "an interface's member of two parameters, implemented and called",
            format!(
                "type I =\n    abstract M: int * int -> int\n{HOST}    interface I with\n        \
                 member this.M(x: int, y: int) = x + y\nlet r = ((B \"x\") :> I).M(1, 2)\n"
            ),
            Expected::Clean,
        ),
        file(
            "an override, called",
            format!("{HOST}    override this.ToString() = \"t\"\nlet r = (B \"x\").ToString()\n"),
            Expected::Clean,
        ),
        file(
            "an operator, called",
            format!("{HOST}    static member (+) (a: T, b: T) = a\nlet r = (B \"x\") + (B \"x\")\n"),
            Expected::Clean,
        ),
        file(
            "a static member stated Instance that calls itself",
            format!(
                "type T() =\n    {INSTANCE_FORM}    \
                 static member M(x: int, y: int) : int = if x = 0 then y else T.M(0, x)\n"
            ),
            Expected::refused_as(Class::StaticStatedInstance, &[M2], false),
        ),
        file(
            "a static member stated Instance in an intrinsic augmentation, called",
            format!(
                "[<NoEquality; NoComparison>]\ntype T =\n    | A\n    | B of string\n\
                 type T with\n    {INSTANCE_FORM}    static member M(x: int, y: int) = x + y\n\
                 let r = T.M(1, 2)\n"
            ),
            Expected::refused_as(Class::StaticStatedInstance, &[M2], false),
        ),
        file(
            "a static member stated Instance in an intrinsic augmentation, unused",
            format!(
                "[<NoEquality; NoComparison>]\ntype T =\n    | A\n    | B of string\n\
                 type T with\n    {INSTANCE_FORM}    static member M(x: int, y: int) = x + y\n"
            ),
            Expected::refused_as(Class::StaticStatedInstance, &[M2], true),
        ),
        file(
            "a static member stated both Static and Instance, called",
            "type T() =\n    \
             [<CompilationRepresentation(CompilationRepresentationFlags.Static ||| CompilationRepresentationFlags.Instance)>]\n    \
             static member M(x: int, y: int) = x + y\nlet r = T.M(1, 2)\n"
                .to_owned(),
            Expected::refused_as(Class::StaticStatedInstance, &[M2], false),
        ),
        file(
            "a static member stated Instance in a nested module",
            format!(
                "module Outer =\n    type T() =\n        {INSTANCE_FORM}        \
                 static member M(x: int) = x\n    let r = T.M(1)\n"
            ),
            Expected::refused_as(
                Class::StaticStatedInstance,
                &["M:Checked.Outer.T.M(System.Int32)"],
                false,
            ),
        ),
        file(
            "a static member stated Instance beside an instance member compiled static with a group of two",
            format!(
                "type T() =\n    {INSTANCE_FORM}    static member M(x: int) = x\n    \
                 {STATIC_FORM}    member this.N(x: int, y: int) = x + y\n"
            ),
            Expected::refused_though_convertible(&["M:Checked.T.N(System.Int32,System.Int32)"]),
        ),
        file(
            "a constructor stated Instance, inherited from",
            format!(
                "type T(x: int) =\n    {INSTANCE_FORM}    new() = T(1)\n    member this.X = x\n\
                 type U() =\n    inherit T()\n"
            ),
            Expected::refused_as(Class::StaticStatedInstance, &["M:Checked.T.#ctor"], false),
        ),
        file(
            "a constructor stated Instance, called by another",
            format!(
                "type T(x: int) =\n    {INSTANCE_FORM}    new(x: int, y: int) = T(x + y)\n    \
                 new() = T(1, 2)\n    member this.X = x\n"
            ),
            Expected::refused_as(
                Class::StaticStatedInstance,
                &["M:Checked.T.#ctor(System.Int32,System.Int32)"],
                false,
            ),
        ),
        file(
            "a constructor stated Instance, an object expression's base",
            format!(
                "type T(x: int) =\n    {INSTANCE_FORM}    new() = T(1)\n    member this.X = x\n\
                 let o = {{ new T() with override this.ToString() = \"t\" }}\n"
            ),
            Expected::refused_as(Class::StaticStatedInstance, &["M:Checked.T.#ctor"], false),
        ),
        file(
            "a primary constructor stated Instance, inherited from",
            "type T [<CompilationRepresentation(CompilationRepresentationFlags.Instance)>] (x: int) =\n    \
             member this.X = x\n\
             type U() =\n    inherit T(1)\n"
                .to_owned(),
            Expected::refused_as(
                Class::StaticStatedInstance,
                &["M:Checked.T.#ctor(System.Int32)"],
                false,
            ),
        ),
        file(
            "a constructor stated Instance, called",
            format!(
                "type T(x: int) =\n    {INSTANCE_FORM}    new() = T(1)\n    member this.X = x\n\
                 let r = T().X\n"
            ),
            Expected::refused_as(Class::StaticStatedInstance, &["M:Checked.T.#ctor"], true),
        ),
        file(
            "a constructor stated Instance, called in a quotation",
            format!(
                "type T(x: int) =\n    {INSTANCE_FORM}    new() = T(1)\n    member this.X = x\n\
                 let q = <@ T() @>\n"
            ),
            Expected::refused_as(Class::StaticStatedInstance, &["M:Checked.T.#ctor"], true),
        ),
        file(
            "a constructor stated Static, inherited from and called by another",
            format!(
                "type T(x: int) =\n    {STATIC_FORM}    new(x: int, y: int) = T(x + y)\n    \
                 new() = T(1, 2)\n    member this.X = x\n\
                 type U() =\n    inherit T(1, 2)\n"
            ),
            Expected::Clean,
        ),
        file(
            "a constructor stated Static, called",
            format!(
                "type T(x: int) =\n    {STATIC_FORM}    new() = T(1)\n    member this.X = x\n\
                 let r = T().X\n"
            ),
            Expected::Clean,
        ),
        file(
            "an extension static member stated Instance, called",
            format!(
                "{HOST}module E =\n    type T with\n        {INSTANCE_FORM}        \
                 static member X(x: int, y: int) = x + y\nopen E\nlet r = T.X(1, 2)\n"
            ),
            Expected::Clean,
        ),
        file(
            "an extension instance member stated Instance, called",
            format!(
                "{HOST}module E =\n    type T with\n        {INSTANCE_FORM}        \
                 member this.X(x: int, y: int) = x + y\nopen E\nlet r = (B \"x\").X(1, 2)\n"
            ),
            Expected::Clean,
        ),
        file(
            "a module's function stated Instance, called",
            format!("{INSTANCE_FORM}let f (x: int) (y: int) = x + y\nlet r = f 1 2\n"),
            Expected::Clean,
        ),
        file(
            "another assembly's compiler-made equality that is no member of the class, called",
            format!(
                "let r = (ValueSome 1).Equals(ValueSome 2, {COMPARER})\nlet s = [ 1 ].Equals([ 2 ], {COMPARER})\n"
            ),
            Expected::Clean,
        ),
    ]
}

/// How many cells are refused though FCS converts their text whole: an
/// instance member of the first class that is declared and unused in each
/// form that compiles static (six host and form pairs by four members), one
/// named only in `nameof` (the six pairs); a static member stated `Instance`
/// that is declared and unused (five hosts by seven members), one named only
/// in `nameof` (five hosts by three methods); and eight of [`other_cells`],
/// two of them a constructor stated `Instance` that is only called plainly,
/// the second in a quotation.
const CONVERTIBLE_AND_REFUSED: usize = 88;

/// How long one request of the table may take: a quarter of the run's child
/// bound, 30 s unless `BORZOI_CHILD_TIMEOUT_SECS` says otherwise. A text is
/// a few lines and its answer takes a resident child well under a second;
/// the first request also starts the child and FCS.
fn bound() -> Duration {
    default_timeout() / 4
}

/// The name of the file a text of `kind` is checked as, which names the
/// module its declarations are in: `Checked`, as the signatures here say.
fn file_name(kind: SourceKind) -> &'static str {
    match kind {
        SourceKind::File => "Checked.fs",
        SourceKind::Script => "Checked.fsx",
    }
}

/// The answer of `child` to the `kind` request for the file at `path`.
///
/// # Panics
///
/// Panics, naming `cell`, if the child gives none within its bound.
fn ask(child: &mut BatchChild, kind: &str, path: &Path, cell: &Cell) -> String {
    match child.try_request(&file_batch_request(kind, path)) {
        Ok(answer) => answer,
        Err(BatchFailure::Wedged { after }) => panic!(
            "{}: the oracle's `{kind}` gave no answer within {after:?}, so it neither refused the \
             text nor could walk its typed tree: FCS's conversion of a use of a member the text \
             declares does not finish (#1589).\n{}",
            cell.name, cell.text
        ),
        Err(why) => panic!("{}: the oracle's `{kind}` failed: {why}", cell.name),
    }
}

/// The oracle's answer when a `file-batch` kind fails: its error alone.
#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "PascalCase")]
struct Failure {
    batch_error: String,
}

/// The `check-currencies` answer line `answer` as an outcome: the oracle's
/// error, or a record as the check-level comparison's own decoder reads it
/// ([`Record`]), which holds every field to its type and knows no other.
///
/// # Panics
///
/// Panics if it is neither.
fn outcome(answer: &str) -> Outcome {
    if let Ok(Failure { batch_error }) = serde_json::from_str(answer) {
        return Outcome::Refused(batch_error);
    }
    match serde_json::from_str(answer) {
        Ok(Record::Rejected(RejectedRecord { errors })) => {
            Outcome::Rejected(errors.into_iter().collect())
        }
        Ok(Record::Clean(_)) => Outcome::Clean,
        Err(e) => panic!("no check-currencies answer ({e}): {answer}"),
    }
}

/// What is wrong with what `cell` got, if anything.
fn grade(child: &mut BatchChild, directory: &Path, cell: &Cell) -> Option<String> {
    let path = directory.join(file_name(cell.kind));
    std::fs::write(&path, &cell.text).expect("write the cell's text");
    let got = outcome(&ask(child, "check-currencies", &path, cell));
    if got != cell.expected.outcome() {
        return Some(format!(
            "{}: got {got:?}, and the text is built to get {:?}\n{}",
            cell.name,
            cell.expected.outcome(),
            cell.text
        ));
    }
    if !matches!(cell.expected, Expected::Refused { converts: true, .. }) {
        return None;
    }
    // `types` walks every body of the same tree and refuses nothing, so its
    // answer shows that FCS converts the text whole.
    let types: Value = serde_json::from_str(&ask(child, "types", &path, cell))
        .unwrap_or_else(|e| panic!("{}: the oracle's `types` answer is no JSON: {e}", cell.name));
    let whole = types["Errors"].as_array().is_some_and(Vec::is_empty)
        && types["Unconverted"].as_array().is_some_and(Vec::is_empty)
        && types["Exprs"]
            .as_array()
            .is_some_and(|exprs| !exprs.is_empty());
    (!whole).then(|| {
        let shown: String = types.to_string().chars().take(400).collect();
        format!(
            "{}: the cell is built as one FCS converts whole, and `types` does not show it: {shown}",
            cell.name
        )
    })
}

#[test]
fn check_currencies_refuses_a_declared_member_compiled_static_with_a_group_of_two_and_answers_the_rest_of_the_table()
 {
    let cells: Vec<Cell> = union_cells()
        .into_iter()
        .chain(member_cells())
        .chain(other_cells())
        .collect();
    let convertible = cells
        .iter()
        .filter(|cell| matches!(cell.expected, Expected::Refused { converts: true, .. }))
        .count();
    assert_eq!(
        convertible, CONVERTIBLE_AND_REFUSED,
        "the cells refused though FCS converts their text"
    );
    for wanted in [
        Outcome::Clean,
        Outcome::Rejected([1196].into()),
        Outcome::Rejected([376].into()),
    ] {
        assert!(
            cells.iter().any(|cell| cell.expected.outcome() == wanted),
            "no cell is built to get {wanted:?}"
        );
    }

    let directory = tempfile::tempdir().expect("a temporary directory");
    let wrong: Vec<String> = with_bounded_file_batch_child(bound(), |child| {
        let started = Instant::now();
        let wrong = cells
            .iter()
            .filter_map(|cell| grade(child, directory.path(), cell))
            .collect();
        eprintln!(
            "check_refusal: {} cells, {} requests, {:?}",
            cells.len(),
            cells.len() + convertible,
            started.elapsed()
        );
        wrong
    });
    assert!(
        wrong.is_empty(),
        "{} of {} cells:\n{}",
        wrong.len(),
        cells.len(),
        wrong.join("\n")
    );

    // The refusal as the check-level comparison meets it, through the pool:
    // no check, and a panic that quotes the oracle. Asked last, with the
    // slot given back, so that an oracle that does not refuse has failed
    // above, within the bound.
    let refused = &cells[0];
    let Outcome::Refused(message) = refused.expected.outcome() else {
        panic!("the first cell is built to be refused")
    };
    let panic = catch_unwind_silent(|| check(&refused.text, refused.kind))
        .expect_err("a refused text has no check");
    assert!(
        panic_message(&*panic).contains(&message),
        "the panic does not quote the refusal: {}",
        panic_message(&*panic)
    );
}
