//! What inference publishes where a type it reaches by path is declared by
//! two referenced assemblies, under both orders of those assemblies.
//!
//! [`Ty`](crate::Ty) names a non-generic type by its path alone, so each door
//! through which inference reaches a type by path ([`Door`]) is a place where
//! the path's other occupant ([`Competitor`]) could be read in place of the
//! type a signature named. Neither reference order nor an assembly's name is
//! something FCS consults to choose between them, so the property that needs
//! no oracle is that every order and naming ([`Order`], [`Naming`]) publishes
//! the same, and publishes nothing the door does not publish with no
//! competitor at all: what it publishes then is read off the home type alone,
//! so anything else was read off the competitor. A cell that declines under
//! every order meets both.
//!
//! The home assembly declares the contested type and everything that names
//! it; the rival assembly declares the competitor. The contested type
//! differs from every competitor in each fact a door reads: the home one is a
//! sealed class with equality whose members are `int`, each type competitor
//! unsealed and without equality, its members `string`. The module
//! competitor is told apart by its kind, which is never read as sealed.
//!
//! Not doors here: an overloaded method's arguments, which `overload.rs`
//! reads by its own check, and a base type, which `resolve_base` reads by the
//! reference's assembly rather than by path.
//!
//! Every cell that is wrong is pinned in [`KNOWN_WRONG`] with what it
//! publishes under each order; a cell that stops being wrong fails until its
//! row is removed.

use borzoi_assembly::{
    Access, ArgGroup, ArgGroups, AssemblyIdentity, CurriedArg, CurriedArgs, Entity, EntityKind,
    EqualityComparison, FSharpConstraints, Member, MethodLike, MethodSignature, ModuleValue,
    Nullability, Parameter, Primitive, Property, TypeParameter, TypeRef, UnionCases, Variance,
    Version,
};
use borzoi_cst::parser::parse;
use borzoi_cst::syntax::{AstNode, ImplFile};

use crate::recovery::SyntaxRecovery;
use crate::resolve::Resolution;
use crate::{AbbreviationVisibility, AssemblyEnv, ProjectItems, resolve_file};

/// A way inference reaches a non-generic type by its path.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Door {
    /// A property's type: `h.Item.P`, `Item : N.T`.
    Property,
    /// A method's return type: `h.Get().P`, `Get : unit -> N.T`.
    MethodReturn,
    /// A property inherited from a base type: `h.Item.P`, `Item` declared on
    /// `Holder`'s base.
    InheritedProperty,
    /// A member whose type is an IL primitive: `h.Name.Length`, `Name`'s type
    /// the `string` element type, read as `System.String`.
    IlPrimitive,
    /// An instance method call: `h.Item.M()`, `Item : N.T`.
    InstanceCall,
    /// An F# module value's type: `N.Values.item : N.T`, then `.P`.
    ModuleValue,
    /// An annotation: `(t: N.T)`, then `t.P`.
    Annotation,
    /// A static call on the type: `N.T.S()`. The resolver reads the path
    /// first, so a competitor it cannot tell apart declines the call before
    /// inference looks the type up.
    StaticCall,
    /// A literal receiver: `"hi".Length`.
    Literal,
    /// Whether the type is sealed, read where a method parameter is flexible:
    /// `h.Take t`, `Take : N.T -> int`.
    Sealed,
    /// Whether the type has equality, read where an F# module function's
    /// `equality` type parameter is solved: `N.Eq.check h.Item`.
    Equality,
}

const DOORS: [Door; 11] = [
    Door::Property,
    Door::MethodReturn,
    Door::InheritedProperty,
    Door::IlPrimitive,
    Door::InstanceCall,
    Door::ModuleValue,
    Door::Annotation,
    Door::StaticCall,
    Door::Literal,
    Door::Sealed,
    Door::Equality,
];

/// What the rival assembly declares at the contested path.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Competitor {
    /// Nothing.
    None,
    /// A public type.
    Public,
    /// An internal type.
    Internal,
    /// A type compiled to the path's name under another source name.
    CompiledName,
    /// A module of the path's name.
    Module,
}

const COMPETITORS: [Competitor; 5] = [
    Competitor::None,
    Competitor::Public,
    Competitor::Internal,
    Competitor::CompiledName,
    Competitor::Module,
];

/// Which assembly the env lists first.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Order {
    RivalFirst,
    HomeFirst,
}

/// Which assembly's name sorts first.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Naming {
    HomeSortsFirst,
    RivalSortsFirst,
}

impl Naming {
    fn home(self) -> &'static str {
        match self {
            Naming::HomeSortsFirst => "Alpha",
            Naming::RivalSortsFirst => "Omega",
        }
    }

    fn rival(self) -> &'static str {
        match self {
            Naming::HomeSortsFirst => "Omega",
            Naming::RivalSortsFirst => "Alpha",
        }
    }

    /// The role of the assembly called `name`, as a publication shows it.
    fn role(self, name: &str) -> &'static str {
        if name == self.home() { "Home" } else { "Rival" }
    }
}

impl Door {
    /// The contested path's namespace and name.
    fn path(self) -> (&'static [&'static str], &'static str) {
        match self {
            Door::IlPrimitive | Door::Literal => (&["System"], "String"),
            _ => (&["N"], "T"),
        }
    }

    fn source(self) -> &'static str {
        match self {
            Door::Property | Door::InheritedProperty => "let f (h: N.Holder) = h.Item.P\n",
            Door::MethodReturn => "let f (h: N.Holder) = h.Get().P\n",
            Door::IlPrimitive => "let f (h: N.Holder) = h.Name.Length\n",
            Door::InstanceCall => "let f (h: N.Holder) = h.Item.M()\n",
            Door::ModuleValue => "let f () = let v = N.Values.item in v.P\n",
            Door::Annotation => "let f (t: N.T) = t.P\n",
            Door::StaticCall => "let f () = N.T.S()\n",
            Door::Literal => "let f () = \"hi\".Length\n",
            Door::Sealed => "let f (h: N.Holder) t = h.Take t\n",
            Door::Equality => "let f (h: N.Holder) x = (N.Eq.check h.Item, x)\n",
        }
    }

    /// The home assembly's entities, as assembly `home`: the contested type,
    /// and what names it.
    fn home(self, home: &str) -> Vec<Entity> {
        let (ns, name) = self.path();
        let contested = Entity {
            kind: EntityKind::Class,
            is_sealed: true,
            members: contested_members(Primitive::I4),
            ..entity(home, ns, name)
        };
        let t = named(&["N"], "T");
        let holder = |members: Vec<Member>| Entity {
            kind: EntityKind::Class,
            members,
            ..entity(home, &["N"], "Holder")
        };
        let module = |name: &str, members: Vec<Member>| Entity {
            kind: EntityKind::Module,
            is_sealed: true,
            members,
            ..entity(home, &["N"], name)
        };
        // `System.Object` ends every base chain.
        let object = Entity {
            kind: EntityKind::Class,
            ..entity(home, &["System"], "Object")
        };
        let mut out = vec![object, contested];
        match self {
            Door::Property | Door::InstanceCall => out.push(holder(vec![property("Item", t)])),
            Door::Equality => {
                out.push(holder(vec![property("Item", t)]));
                out.push(module("Eq", vec![equality_check()]));
            }
            Door::ModuleValue => out.push(module("Values", vec![module_value("item", t)])),
            Door::MethodReturn => out.push(holder(vec![method("Get", vec![], t, false)])),
            Door::InheritedProperty => {
                out.push(Entity {
                    kind: EntityKind::Class,
                    members: vec![property("Item", t)],
                    ..entity(home, &["N"], "Base")
                });
                out.push(Entity {
                    base_type: Some(named(&["N"], "Base")),
                    ..holder(vec![])
                });
            }
            Door::IlPrimitive => out.push(holder(vec![property(
                "Name",
                TypeRef::Primitive(Primitive::String),
            )])),
            Door::Sealed => out.push(holder(vec![method(
                "Take",
                vec![t],
                TypeRef::Primitive(Primitive::I4),
                false,
            )])),
            Door::Annotation | Door::StaticCall | Door::Literal => {}
        }
        out
    }
}

impl Competitor {
    /// The rival assembly's entities, as assembly `rival`, at `door`'s
    /// contested path.
    fn rival(self, door: Door, rival: &str) -> Vec<Entity> {
        let (ns, name) = door.path();
        let contested = Entity {
            kind: EntityKind::Class,
            is_no_equality: true,
            members: contested_members(Primitive::String),
            ..entity(rival, ns, name)
        };
        // An assembly with no type has no identity to read, which leaves
        // the env incomplete, so the rival always declares something else.
        let mut out = vec![entity(rival, &["Elsewhere"], "U")];
        out.extend(match self {
            Competitor::None => None,
            Competitor::Public => Some(contested),
            Competitor::Internal => Some(Entity {
                access: Access::Internal,
                ..contested
            }),
            Competitor::CompiledName => Some(Entity {
                source_name: Some("Other".to_owned()),
                ..contested
            }),
            Competitor::Module => Some(Entity {
                kind: EntityKind::Module,
                is_sealed: true,
                is_no_equality: true,
                members: vec![method(
                    "S",
                    vec![],
                    TypeRef::Primitive(Primitive::String),
                    true,
                )],
                ..entity(rival, ns, name)
            }),
        });
        out
    }

    /// Whether `env` holds this competitor at `door`'s path, beside the home
    /// type.
    fn landed(self, door: Door, env: &AssemblyEnv) -> bool {
        let (ns, name) = door.path();
        let ns: Vec<String> = ns.iter().map(|s| (*s).to_owned()).collect();
        let at = |name: &str| env.type_arities_named(&ns, name).count();
        match self {
            Competitor::None => at(name) == 1,
            Competitor::Public | Competitor::Internal | Competitor::Module => at(name) == 2,
            Competitor::CompiledName => at(name) == 1 && at("Other") == 1,
        }
    }
}

/// The members the contested type and its competitor share by name, each of
/// type `ty`.
fn contested_members(ty: Primitive) -> Vec<Member> {
    let ty = TypeRef::Primitive(ty);
    vec![
        property("P", ty.clone()),
        property("Length", ty.clone()),
        method("M", vec![], ty.clone(), false),
        method("S", vec![], ty, true),
    ]
}

fn env(door: Door, competitor: Competitor, order: Order, naming: Naming) -> AssemblyEnv {
    let home = (naming.home(), door.home(naming.home()));
    let rival = (naming.rival(), competitor.rival(door, naming.rival()));
    let listed = match order {
        Order::RivalFirst => [rival, home],
        Order::HomeFirst => [home, rival],
    };
    AssemblyEnv::from_synthetic_assemblies(
        listed
            .into_iter()
            .map(|(name, roots)| {
                (
                    std::path::PathBuf::from(format!("{name}.dll")),
                    roots,
                    AbbreviationVisibility::Modelled,
                    Vec::new(),
                )
            })
            .collect(),
    )
}

/// What inference publishes for a door's source: each member resolution as
/// the declaring assembly's role and the member, each binder's type, and each
/// expression type.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Published {
    members: Vec<String>,
    binders: Vec<String>,
    expressions: Vec<String>,
}

fn publish(door: Door, competitor: Competitor, order: Order, naming: Naming) -> Published {
    let src = door.source();
    let parsed = parse(src);
    assert!(parsed.errors.is_empty(), "{src}: {:?}", parsed.errors);
    let recovery = SyntaxRecovery::of(&parsed);
    let file = ImplFile::cast(parsed.root).expect("impl file");
    let env = env(door, competitor, order, naming);
    assert!(
        competitor.landed(door, &env),
        "{door:?}: the env does not hold the {competitor:?} competitor"
    );
    let resolved = resolve_file(&file, &ProjectItems::default(), &env, &recovery);
    let inferred = super::infer_file(&file, &resolved, &env, &crate::PrecedingTypes::default());
    let text =
        |r: borzoi_cst::syntax::TextRange| &src[usize::from(r.start())..usize::from(r.end())];
    let mut members: Vec<_> = inferred.member_resolutions().iter().collect();
    members.sort_by_key(|(r, _)| r.start());
    let members = members
        .into_iter()
        .map(|(&r, res)| match *res {
            Resolution::Member { parent, idx } => {
                let e = env.entity(parent);
                format!(
                    "{} = {}:{}.{}",
                    text(r),
                    naming.role(&e.assembly.name),
                    e.name,
                    member_name(env.member_at(parent, idx))
                )
            }
            other => format!("{} = {other:?}", text(r)),
        })
        .collect();
    let mut binders: Vec<_> = inferred
        .def_types()
        .iter()
        .map(|(&id, ty)| format!("{}: {}", resolved.def(id).spelling(&env), ty.render(&env)))
        .collect();
    binders.sort();
    let mut expressions: Vec<_> = inferred.types().iter().collect();
    expressions.sort_by_key(|(r, _)| (r.start(), r.end()));
    let expressions = expressions
        .into_iter()
        .map(|(&r, ty)| format!("{}: {}", text(r), ty.render(&env)))
        .collect();
    Published {
        members,
        binders,
        expressions,
    }
}

impl Published {
    /// What a [`Row`] pins: the members, then the binder types.
    fn pinned(&self) -> Vec<String> {
        self.members.iter().chain(&self.binders).cloned().collect()
    }

    /// Whether everything this publishes, `alone` publishes too.
    fn within(&self, alone: &Published) -> bool {
        fn subset(ours: &[String], theirs: &[String]) -> bool {
            ours.iter().all(|x| theirs.contains(x))
        }
        subset(&self.members, &alone.members)
            && subset(&self.binders, &alone.binders)
            && subset(&self.expressions, &alone.expressions)
    }
}

/// A cell that is wrong, with what it publishes under each order (the home
/// assembly's name sorting first).
struct Row {
    door: Door,
    competitor: Competitor,
    rival_first: &'static [&'static str],
    home_first: &'static [&'static str],
}

/// Every cell whose publication depends on reference order, or holds
/// something the door does not publish with no competitor.
const KNOWN_WRONG: &[Row] = &[
    Row {
        door: Door::Property,
        competitor: Competitor::Public,
        rival_first: &[
            "Item = Home:Holder.Item",
            "P = Rival:T.P",
            "f: N.Holder -> System.String",
            "h: N.Holder",
        ],
        home_first: &[
            "Item = Home:Holder.Item",
            "P = Home:T.P",
            "f: N.Holder -> System.Int32",
            "h: N.Holder",
        ],
    },
    Row {
        door: Door::Property,
        competitor: Competitor::Internal,
        rival_first: &[
            "Item = Home:Holder.Item",
            "P = Rival:T.P",
            "f: N.Holder -> System.String",
            "h: N.Holder",
        ],
        home_first: &[
            "Item = Home:Holder.Item",
            "P = Home:T.P",
            "f: N.Holder -> System.Int32",
            "h: N.Holder",
        ],
    },
    Row {
        door: Door::Property,
        competitor: Competitor::Module,
        rival_first: &["Item = Home:Holder.Item", "h: N.Holder"],
        home_first: &[
            "Item = Home:Holder.Item",
            "P = Home:T.P",
            "f: N.Holder -> System.Int32",
            "h: N.Holder",
        ],
    },
    Row {
        door: Door::MethodReturn,
        competitor: Competitor::Public,
        rival_first: &[
            "Get = Home:Holder.Get",
            "P = Rival:T.P",
            "f: N.Holder -> System.String",
            "h: N.Holder",
        ],
        home_first: &[
            "Get = Home:Holder.Get",
            "P = Home:T.P",
            "f: N.Holder -> System.Int32",
            "h: N.Holder",
        ],
    },
    Row {
        door: Door::MethodReturn,
        competitor: Competitor::Internal,
        rival_first: &[
            "Get = Home:Holder.Get",
            "P = Rival:T.P",
            "f: N.Holder -> System.String",
            "h: N.Holder",
        ],
        home_first: &[
            "Get = Home:Holder.Get",
            "P = Home:T.P",
            "f: N.Holder -> System.Int32",
            "h: N.Holder",
        ],
    },
    Row {
        door: Door::MethodReturn,
        competitor: Competitor::Module,
        rival_first: &["Get = Home:Holder.Get", "h: N.Holder"],
        home_first: &[
            "Get = Home:Holder.Get",
            "P = Home:T.P",
            "f: N.Holder -> System.Int32",
            "h: N.Holder",
        ],
    },
    Row {
        door: Door::InheritedProperty,
        competitor: Competitor::Public,
        rival_first: &[
            "Item = Home:Base.Item",
            "P = Rival:T.P",
            "f: N.Holder -> System.String",
            "h: N.Holder",
        ],
        home_first: &[
            "Item = Home:Base.Item",
            "P = Home:T.P",
            "f: N.Holder -> System.Int32",
            "h: N.Holder",
        ],
    },
    Row {
        door: Door::InheritedProperty,
        competitor: Competitor::Internal,
        rival_first: &[
            "Item = Home:Base.Item",
            "P = Rival:T.P",
            "f: N.Holder -> System.String",
            "h: N.Holder",
        ],
        home_first: &[
            "Item = Home:Base.Item",
            "P = Home:T.P",
            "f: N.Holder -> System.Int32",
            "h: N.Holder",
        ],
    },
    Row {
        door: Door::InheritedProperty,
        competitor: Competitor::Module,
        rival_first: &["Item = Home:Base.Item", "h: N.Holder"],
        home_first: &[
            "Item = Home:Base.Item",
            "P = Home:T.P",
            "f: N.Holder -> System.Int32",
            "h: N.Holder",
        ],
    },
    Row {
        door: Door::IlPrimitive,
        competitor: Competitor::Public,
        rival_first: &[
            "Name = Home:Holder.Name",
            "Length = Rival:String.Length",
            "f: N.Holder -> System.String",
            "h: N.Holder",
        ],
        home_first: &[
            "Name = Home:Holder.Name",
            "Length = Home:String.Length",
            "f: N.Holder -> System.Int32",
            "h: N.Holder",
        ],
    },
    Row {
        door: Door::IlPrimitive,
        competitor: Competitor::Internal,
        rival_first: &[
            "Name = Home:Holder.Name",
            "Length = Rival:String.Length",
            "f: N.Holder -> System.String",
            "h: N.Holder",
        ],
        home_first: &[
            "Name = Home:Holder.Name",
            "Length = Home:String.Length",
            "f: N.Holder -> System.Int32",
            "h: N.Holder",
        ],
    },
    Row {
        door: Door::IlPrimitive,
        competitor: Competitor::Module,
        rival_first: &["Name = Home:Holder.Name", "h: N.Holder"],
        home_first: &[
            "Name = Home:Holder.Name",
            "Length = Home:String.Length",
            "f: N.Holder -> System.Int32",
            "h: N.Holder",
        ],
    },
    Row {
        door: Door::InstanceCall,
        competitor: Competitor::Public,
        rival_first: &[
            "Item = Home:Holder.Item",
            "M = Rival:T.M",
            "f: N.Holder -> System.String",
            "h: N.Holder",
        ],
        home_first: &[
            "Item = Home:Holder.Item",
            "M = Home:T.M",
            "f: N.Holder -> System.Int32",
            "h: N.Holder",
        ],
    },
    Row {
        door: Door::InstanceCall,
        competitor: Competitor::Internal,
        rival_first: &[
            "Item = Home:Holder.Item",
            "M = Rival:T.M",
            "f: N.Holder -> System.String",
            "h: N.Holder",
        ],
        home_first: &[
            "Item = Home:Holder.Item",
            "M = Home:T.M",
            "f: N.Holder -> System.Int32",
            "h: N.Holder",
        ],
    },
    Row {
        door: Door::InstanceCall,
        competitor: Competitor::Module,
        rival_first: &["Item = Home:Holder.Item", "h: N.Holder"],
        home_first: &[
            "Item = Home:Holder.Item",
            "M = Home:T.M",
            "f: N.Holder -> System.Int32",
            "h: N.Holder",
        ],
    },
    Row {
        door: Door::ModuleValue,
        competitor: Competitor::Module,
        rival_first: &[],
        home_first: &[
            "P = Home:T.P",
            "f: Microsoft.FSharp.Core.Unit -> System.Int32",
            "v: N.T",
        ],
    },
    Row {
        door: Door::Annotation,
        competitor: Competitor::Internal,
        rival_first: &["P = Rival:T.P", "f: N.T -> System.String", "t: N.T"],
        home_first: &["P = Home:T.P", "f: N.T -> System.Int32", "t: N.T"],
    },
    Row {
        door: Door::Annotation,
        competitor: Competitor::Module,
        rival_first: &["t: N.T"],
        home_first: &["P = Home:T.P", "f: N.T -> System.Int32", "t: N.T"],
    },
    Row {
        door: Door::StaticCall,
        competitor: Competitor::Internal,
        rival_first: &[],
        home_first: &[
            "S = Home:T.S",
            "f: Microsoft.FSharp.Core.Unit -> System.Int32",
        ],
    },
    Row {
        door: Door::Literal,
        competitor: Competitor::Public,
        rival_first: &[
            "Length = Rival:String.Length",
            "f: Microsoft.FSharp.Core.Unit -> System.String",
        ],
        home_first: &[
            "Length = Home:String.Length",
            "f: Microsoft.FSharp.Core.Unit -> System.Int32",
        ],
    },
    Row {
        door: Door::Literal,
        competitor: Competitor::Internal,
        rival_first: &[
            "Length = Rival:String.Length",
            "f: Microsoft.FSharp.Core.Unit -> System.String",
        ],
        home_first: &[
            "Length = Home:String.Length",
            "f: Microsoft.FSharp.Core.Unit -> System.Int32",
        ],
    },
    Row {
        door: Door::Literal,
        competitor: Competitor::Module,
        rival_first: &[],
        home_first: &[
            "Length = Home:String.Length",
            "f: Microsoft.FSharp.Core.Unit -> System.Int32",
        ],
    },
    Row {
        door: Door::Sealed,
        competitor: Competitor::Public,
        rival_first: &["Take = Home:Holder.Take", "h: N.Holder"],
        home_first: &[
            "Take = Home:Holder.Take",
            "f: N.Holder -> N.T -> System.Int32",
            "h: N.Holder",
            "t: N.T",
        ],
    },
    Row {
        door: Door::Sealed,
        competitor: Competitor::Internal,
        rival_first: &["Take = Home:Holder.Take", "h: N.Holder"],
        home_first: &[
            "Take = Home:Holder.Take",
            "f: N.Holder -> N.T -> System.Int32",
            "h: N.Holder",
            "t: N.T",
        ],
    },
    Row {
        door: Door::Sealed,
        competitor: Competitor::Module,
        rival_first: &["Take = Home:Holder.Take", "h: N.Holder"],
        home_first: &[
            "Take = Home:Holder.Take",
            "f: N.Holder -> N.T -> System.Int32",
            "h: N.Holder",
            "t: N.T",
        ],
    },
    Row {
        door: Door::Equality,
        competitor: Competitor::Public,
        rival_first: &["Item = Home:Holder.Item", "h: N.Holder"],
        home_first: &[
            "Item = Home:Holder.Item",
            "f: N.Holder -> 'a -> System.Boolean * 'a",
            "h: N.Holder",
        ],
    },
    Row {
        door: Door::Equality,
        competitor: Competitor::Internal,
        rival_first: &["Item = Home:Holder.Item", "h: N.Holder"],
        home_first: &[
            "Item = Home:Holder.Item",
            "f: N.Holder -> 'a -> System.Boolean * 'a",
            "h: N.Holder",
        ],
    },
    Row {
        door: Door::Equality,
        competitor: Competitor::Module,
        rival_first: &["Item = Home:Holder.Item", "h: N.Holder"],
        home_first: &[
            "Item = Home:Holder.Item",
            "f: N.Holder -> 'a -> System.Boolean * 'a",
            "h: N.Holder",
        ],
    },
];

fn row_text(door: Door, competitor: Competitor, rf: &Published, hf: &Published) -> String {
    let list = |p: &Published| {
        p.pinned()
            .iter()
            .map(|s| format!("{s:?}"))
            .collect::<Vec<_>>()
            .join(", ")
    };
    format!(
        "    Row {{\n        door: Door::{door:?},\n        competitor: Competitor::{competitor:?},\n        rival_first: &[{}],\n        home_first: &[{}],\n    }},",
        list(rf),
        list(hf)
    )
}

/// Each door under each competitor publishes the same under every order and
/// naming, and nothing the door does not publish alone, except the cells
/// [`KNOWN_WRONG`] pins. With no competitor, each door types `f`, so a door
/// that stopped reaching the type fails here rather than passing every row.
#[test]
fn colliding_types_publish_the_same_under_both_orders() {
    for (i, row) in KNOWN_WRONG.iter().enumerate() {
        assert!(
            !KNOWN_WRONG[..i]
                .iter()
                .any(|r| r.door == row.door && r.competitor == row.competitor),
            "{:?}/{:?} has two rows",
            row.door,
            row.competitor
        );
    }
    let mut failures = Vec::new();
    for door in DOORS {
        let alone = publish(
            door,
            Competitor::None,
            Order::HomeFirst,
            Naming::HomeSortsFirst,
        );
        assert!(
            alone.binders.iter().any(|b| b.starts_with("f: ")),
            "{door:?} with no competitor types no `f`: {alone:?}"
        );
        for competitor in COMPETITORS {
            let rf = publish(door, competitor, Order::RivalFirst, Naming::HomeSortsFirst);
            let hf = publish(door, competitor, Order::HomeFirst, Naming::HomeSortsFirst);
            for order in [Order::RivalFirst, Order::HomeFirst] {
                let named = |naming| publish(door, competitor, order, naming);
                assert_eq!(
                    named(Naming::HomeSortsFirst),
                    named(Naming::RivalSortsFirst),
                    "{door:?}/{competitor:?}/{order:?}: the assemblies' names change the answer"
                );
            }
            let wrong = rf != hf || !rf.within(&alone) || !hf.within(&alone);
            let row = KNOWN_WRONG
                .iter()
                .find(|r| r.door == door && r.competitor == competitor);
            match (wrong, row) {
                (false, None) => {}
                (false, Some(_)) => failures.push(format!(
                    "{door:?}/{competitor:?} is no longer wrong: remove its row"
                )),
                (true, None) => failures.push(format!(
                    "{door:?}/{competitor:?} is wrong and has no row:\n{}",
                    row_text(door, competitor, &rf, &hf)
                )),
                (true, Some(row)) => {
                    if row.rival_first != rf.pinned() || row.home_first != hf.pinned() {
                        failures.push(format!(
                            "{door:?}/{competitor:?} publishes other than its row:\n{}",
                            row_text(door, competitor, &rf, &hf)
                        ));
                    }
                }
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

fn member_name(m: &Member) -> &str {
    match m {
        Member::Method(m) => &m.name,
        Member::Field(f) => &f.name,
        Member::Property(p) => &p.name,
        Member::Event(e) => &e.name,
    }
}

fn named(ns: &[&str], name: &str) -> TypeRef {
    TypeRef::Named {
        assembly: None,
        namespace: ns.iter().map(|s| (*s).to_owned()).collect(),
        name: name.to_owned(),
        type_args: vec![],
        segment_arities: vec![0],
    }
}

/// An F# module value `name : ty`, which compiles to a static method of no
/// parameters.
fn module_value(name: &str, ty: TypeRef) -> Member {
    let Member::Method(mut m) = method(name, vec![], ty, true) else {
        unreachable!("a method")
    };
    m.module_value = Some(ModuleValue { is_mutable: false });
    m.is_module_value_binding = true;
    m.arg_group_count = Some(0);
    m.arg_groups = ArgGroups::Read(Box::new(CurriedArgs {
        leading_receiver: false,
        groups: vec![],
    }));
    Member::Method(m)
}

/// A public readable instance property.
fn property(name: &str, ty: TypeRef) -> Member {
    Member::Property(Property {
        name: name.to_owned(),
        access: Access::Public,
        ty,
        parameters: vec![],
        is_static: false,
        has_getter: true,
        has_setter: false,
        getter_access: Some(Access::Public),
        is_required: false,
        compiler_feature_required: vec![],
        nullability: Nullability::Oblivious,
        custom_attrs: vec![],
        implements: Vec::new(),
        unclassified_impls: Vec::new(),
        xml_doc_sig: None,
        setter_xml_doc_sig: None,
        signature_disagrees_with_accessors: false,
        drops_optional_modifier: false,
        accessor_slots: Vec::new(),
    })
}

/// A public method of one argument group.
fn method(name: &str, params: Vec<TypeRef>, ret: TypeRef, is_static: bool) -> Member {
    Member::Method(Box::new(MethodLike {
        val_facts: borzoi_assembly::ValFacts::NotFSharp,
        definition_range: None,
        name: name.to_owned(),
        access: Access::Public,
        signature: MethodSignature {
            parameters: params
                .into_iter()
                .enumerate()
                .map(|(i, ty)| parameter(&format!("p{i}"), ty))
                .collect(),
            return_type: ret,
            return_nullability: Nullability::Oblivious,
        },
        arg_group_count: Some(1),
        arg_groups: borzoi_assembly::ArgGroups::NotFSharp,
        is_static,
        is_virtual: false,
        is_abstract: false,
        is_final: false,
        is_newslot: false,
        is_hide_by_sig: false,
        is_constructor: false,
        is_extension_method: false,
        augmentation: borzoi_assembly::Augmentation::No,
        module_value: None,
        is_module_value_binding: false,
        generic_parameters: vec![],
        obsolete: None,
        experimental: None,
        sets_required_members: false,
        compiler_feature_required: vec![],
        source_name: None,
        custom_attrs: vec![],
        metadata_token: 0,
        implements: Vec::new(),
        unclassified_impls: Vec::new(),
        xml_doc_sig: None,
        drops_optional_modifier: false,
        custom_operation: None,
        has_other_method_impl: false,
    }))
}

/// An F# module function `check : 'T -> bool when 'T : equality`.
fn equality_check() -> Member {
    let Member::Method(mut m) = method(
        "check",
        vec![TypeRef::Var {
            index: 0,
            is_method: true,
        }],
        TypeRef::Primitive(Primitive::Bool),
        true,
    ) else {
        unreachable!("a method")
    };
    m.generic_parameters = vec![TypeParameter {
        name: "T".to_owned(),
        variance: Variance::Invariant,
        reference_type_constraint: false,
        value_type_constraint: false,
        default_constructor_constraint: false,
        is_unmanaged: false,
        allows_ref_struct: false,
        nullability: Nullability::Oblivious,
        type_constraints: vec![],
        fsharp_constraints: FSharpConstraints::Supports(EqualityComparison {
            equality: true,
            comparison: false,
        }),
    }];
    m.arg_groups = ArgGroups::Read(Box::new(CurriedArgs {
        leading_receiver: false,
        groups: vec![ArgGroup {
            args: vec![CurriedArg {
                name: Some("x".to_owned()),
            }],
        }],
    }));
    Member::Method(m)
}

fn parameter(name: &str, ty: TypeRef) -> Parameter {
    Parameter {
        name: Some(name.to_owned()),
        ty,
        is_byref: false,
        is_out: false,
        is_readonly_ref: false,
        default: borzoi_assembly::ParamDefault::None,
        is_param_array: false,
        nullability: Nullability::Oblivious,
    }
}

fn entity(assembly: &str, ns: &[&str], name: &str) -> Entity {
    Entity {
        assembly: AssemblyIdentity {
            name: assembly.to_owned(),
            version: Version {
                major: 0,
                minor: 0,
                build: 0,
                revision: 0,
            },
            public_key_token: None,
        },
        namespace: ns.iter().map(|s| (*s).to_owned()).collect(),
        name: name.to_owned(),
        kind: EntityKind::Class,
        access: Access::Public,
        is_sealed: false,
        generic_parameters: vec![],
        base_type: None,
        interfaces: vec![],
        members: vec![],
        skipped_members: vec![],
        method_def_tokens: vec![],
        nested_types: vec![],
        is_readonly: false,
        is_byref_like: false,
        is_struct: false,
        is_auto_open: false,
        is_require_qualified_access: false,
        metadata_name: Some(name.to_owned()),
        marker_compiled_name: None,
        is_no_equality: false,
        is_no_comparison: false,
        is_structural_equality: false,
        is_structural_comparison: false,
        is_allow_null_literal: false,
        is_no_pia_local: false,
        obsolete: None,
        compiler_message: None,
        experimental: None,
        default_member: None,
        compiler_feature_required: vec![],
        source_name: None,
        extension_member_names: vec![],
        union_cases: UnionCases::Unknowable,
        union_case_makers: Vec::new(),
        static_extension_member_names: Vec::new(),
        is_extension_container: false,
        custom_attrs: vec![],
        abbreviation_target: None,
        definition_range: None,
        member_measures: borzoi_assembly::MemberMeasures::NotFSharp,
    }
}
