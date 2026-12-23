//! The binding check needs no more stack than printing the pattern it
//! checks.
//!
//! A pattern's holder ([`LinearPat`], [`Params`], [`LetBang`]) checks, as it
//! is built, what the pattern binds: no name twice, and the same names on an
//! or-pattern's two sides. A [`Binding`] of a pattern counts the names that
//! may bind, to refuse a `CompiledName` on several values. A program that
//! builds a tree goes on to print it, and the printer recurses over a pattern,
//! so the stack a tree needs is the printer's unless a constructor needs more.
//! A holder that refuses hands its parts back, so the measured walk drops no
//! nest.
//!
//! For every position of a pattern that holds a pattern ([`Shape`]), the case
//! is that position nested in itself one level deeper than the printer
//! survives on [`PROBE_STACK_BYTES`]. Each holder ([`Site`]) must take that
//! pattern on the same stack. Each run is in a child copy of this binary
//! ([`stack_probe`]), since an overflow aborts the process.
//!
//! How much stack a walk needs a level depends on how the binary was built,
//! and the printer's frames shrink more under optimisation than a walk's
//! that carries less. The claim is of both builds: run the group with
//! `--release` as well after a change to a walk over a pattern.
//!
//! A check that stopped near the top would survive any stack, so the innermost
//! pattern is `(x, x)` and the holder must refuse it, as binding a name twice,
//! wherever the check reads that position. The printer prints the same nest
//! around `(x, y)`. A binding's pattern is a [`LinearPat`], which takes no
//! `(x, x)`, so a binding's nest binds nothing but `(X, X)` at its bottom
//! ([`Beside::Bare`]). A [`LinearPat`] takes that, as an upper-case name binds
//! only if nothing resolves it, but it may bind `X` twice, so a binding of it
//! marked `CompiledName` must be refused. A list ([`ModuleDecls`]) reads
//! every name its pattern `let`s spell, for one starting `op_`, so its nest
//! binds `op_Addition` innermost, in `(op_Addition, 1)` ([`Beside::Op`]), and it must refuse it at
//! every position. At an or-pattern's two positions the other side is
//! `op_Addition` too, at every level, so there the answer does not show that
//! the list's check reaches the bottom.

use borzoi_oracle_harness::par_map::par_map;
use borzoi_oracle_harness::stack_probe::{self, Outcome};
use borzoi_print::names::{Ident, LongIdent, VarName};
use borzoi_print::print_impl_file;
use borzoi_print::tree::{
    AliasPat, AndBang, AsAlias, Attribute, AttributeArgs, Binding, BindingHead, Const, DeclRefusal,
    Expr, ExprArg, ImplFile, InBuilder, LetBindings, ModuleBindings, ModuleDecl, ModuleDecls,
    PatRefusal, Type,
};
use borzoi_print::vec::{Vec1, Vec2};
use borzoi_print::version::{Available, DefaultVersion};

type Pat = borzoi_print::tree::Pat<DefaultVersion>;
type LinearPat = borzoi_print::tree::LinearPat<DefaultVersion>;
type Params = borzoi_print::tree::Params<DefaultVersion>;
type LetBang = borzoi_print::tree::LetBang<DefaultVersion, InBuilder>;

/// The stack each measured walk runs on.
const PROBE_STACK_BYTES: usize = 1 << 20;

/// The stack a child builds its case on: enough for any walk over a nest the
/// printer nearly survives on [`PROBE_STACK_BYTES`], and for dropping it.
const SETUP_STACK_BYTES: usize = 256 << 20;

/// The printer must survive a nest this deep on [`PROBE_STACK_BYTES`], or the
/// depth the cases run at says nothing about a deep pattern.
const PRINTER_FLOOR: usize = 256;

/// The printer must overflow [`PROBE_STACK_BYTES`] by a nest this deep, which
/// bounds the size of a case.
const PRINTER_CEILING: usize = 1 << 16;

/// The child entry's full test path, for [`stack_probe::run_case`].
const CHILD: &str = "stack_bound::probe_child";

/// The variable that hands a child its case.
const CASE_VAR: &str = "BORZOI_PRINT_STACK_BOUND_CASE";

/// A position of a pattern that holds a pattern.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Shape {
    CtorLastArg,
    CtorEarlierArg,
    TupleItem,
    AndsItem,
    ListItem,
    ArrayItem,
    ConsHead,
    ConsTail,
    Typed,
    AsPat,
    AsAlias,
    OrLeft,
    OrRight,
    RecordField,
}

const SHAPES: &[Shape] = &[
    Shape::CtorLastArg,
    Shape::CtorEarlierArg,
    Shape::TupleItem,
    Shape::AndsItem,
    Shape::ListItem,
    Shape::ArrayItem,
    Shape::ConsHead,
    Shape::ConsTail,
    Shape::Typed,
    Shape::AsPat,
    Shape::AsAlias,
    Shape::OrLeft,
    Shape::OrRight,
    Shape::RecordField,
];

/// The positions of `pat` that hold a pattern. The match names every
/// variant, so a new one does not compile until its positions are here, and
/// [`the_shapes_are_every_position_of_every_variant`] holds [`SHAPES`] to
/// them.
fn positions(pat: &Pat) -> &'static [Shape] {
    match pat {
        Pat::Wildcard | Pat::Name(_) | Pat::Const(_) | Pat::Null | Pat::IsInst(_) => &[],
        Pat::Ctor { .. } => &[Shape::CtorLastArg, Shape::CtorEarlierArg],
        Pat::Tuple(_) => &[Shape::TupleItem],
        Pat::Ands(_) => &[Shape::AndsItem],
        Pat::List(_) => &[Shape::ListItem],
        Pat::Array(_) => &[Shape::ArrayItem],
        Pat::Cons { .. } => &[Shape::ConsHead, Shape::ConsTail],
        Pat::Typed { .. } => &[Shape::Typed],
        Pat::As { .. } => &[Shape::AsPat, Shape::AsAlias],
        Pat::Or(..) => &[Shape::OrLeft, Shape::OrRight],
        Pat::Record(_) => &[Shape::RecordField],
    }
}

fn id(s: &str) -> Ident {
    Ident::new(s).expect("an identifier")
}

fn var(s: &str) -> Pat {
    Pat::Name(LongIdent::single(id(s)))
}

/// `(<first>, <second>)`: the innermost pattern of a nest.
fn pair(first: &str, second: &str) -> Pat {
    Pat::Tuple(Vec2::new(var(first), var(second), Vec::new()))
}

/// `(x, <second>)`: the innermost pattern of a nest beside names.
fn leaf(second: &str) -> Pat {
    pair("x", second)
}

/// What a nest holds beside the pattern it nests.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Beside {
    /// An alias of its own at each level, and at an or-pattern's other side
    /// `(x, y)`, which the printed nest binds, so that the two sides bind the
    /// same names. The side beside `(x, x)` binds no name twice, so a holder's
    /// refusal of that nest is of its innermost pattern.
    Named,
    /// Nothing that binds: the alias and an or-pattern's other side are `_`.
    Bare,
    /// The alias is `_`, and an or-pattern's other side `op_Addition`, the
    /// name the innermost pattern binds, so that the two sides bind the same.
    Op,
}

impl Shape {
    /// `inner` at this position of a pattern that binds nothing else, but
    /// for what `beside` puts beside it at `level`.
    fn around(self, inner: Pat, level: usize, beside: Beside) -> Pat {
        let boxed = |p: Pat| Box::new(p);
        let side = || match beside {
            Beside::Named => leaf("y"),
            Beside::Bare => Pat::Wildcard,
            Beside::Op => var(OP),
        };
        match self {
            Shape::CtorLastArg => Pat::Ctor {
                name: LongIdent::single(id("Some")),
                exprs: Vec::new(),
                last: boxed(inner),
            },
            // The last argument is a constant: it binds nothing, and F# reads
            // the whole as an expression, as it must for the level around it.
            Shape::CtorEarlierArg => Pat::Ctor {
                name: LongIdent::single(id("A")),
                exprs: vec![ExprArg::new(inner).expect("an expression")],
                last: boxed(Pat::Const(Const::Int32(1))),
            },
            Shape::TupleItem => Pat::Tuple(Vec2::new(Pat::Wildcard, inner, Vec::new())),
            Shape::AndsItem => Pat::Ands(Vec2::new(Pat::Wildcard, inner, Vec::new())),
            Shape::ListItem => Pat::List(vec![inner]),
            Shape::ArrayItem => Pat::Array(vec![inner]),
            Shape::ConsHead => Pat::Cons {
                head: boxed(inner),
                tail: boxed(Pat::Wildcard),
            },
            Shape::ConsTail => Pat::Cons {
                head: boxed(Pat::Wildcard),
                tail: boxed(inner),
            },
            Shape::Typed => Pat::Typed {
                pat: boxed(inner),
                ty: Type::Name(LongIdent::single(id("int"))),
            },
            Shape::AsPat => Pat::As {
                pat: boxed(inner),
                alias: match beside {
                    Beside::Named => {
                        AsAlias::Var(VarName::new(id(&format!("a{level}"))).expect("a variable"))
                    }
                    Beside::Bare | Beside::Op => {
                        AsAlias::Pat(AliasPat::new(Available, Pat::Wildcard).expect("no variable"))
                    }
                },
            },
            Shape::AsAlias => Pat::As {
                pat: boxed(Pat::Wildcard),
                alias: AsAlias::Pat(AliasPat::new(Available, inner).expect("no variable")),
            },
            Shape::OrLeft => Pat::Or(boxed(inner), boxed(side())),
            Shape::OrRight => Pat::Or(boxed(side()), boxed(inner)),
            Shape::RecordField => {
                Pat::Record(Vec1::new((LongIdent::single(id("F")), inner), Vec::new()))
            }
        }
    }

    /// `leaf` under `depth` levels of this position, with `beside` beside it.
    fn nest(self, leaf: Pat, depth: usize, beside: Beside) -> Pat {
        (0..depth).fold(leaf, |inner, level| self.around(inner, level, beside))
    }

    /// Whether the binding check reads this position. An argument of a
    /// constructor before its last is an active pattern's, an expression, which
    /// binds nothing.
    fn is_checked(self) -> bool {
        self != Shape::CtorEarlierArg
    }
}

/// A pattern of the variant after `pat`'s, the first variant's after no
/// pattern, and `None` after the last. The match names every variant, so a
/// new one does not compile until it is in the chain. The chain is an
/// inventory of the variants that [`SHAPES`] is not written from.
fn variant_after(pat: Option<&Pat>) -> Option<Pat> {
    let two = || Vec2::new(Pat::Wildcard, Pat::Wildcard, Vec::new());
    let boxed = || Box::new(Pat::Wildcard);
    let int = || Type::Name(LongIdent::single(id("int")));
    Some(match pat {
        None => Pat::Wildcard,
        Some(Pat::Wildcard) => var("x"),
        Some(Pat::Name(_)) => Pat::Ctor {
            name: LongIdent::single(id("Some")),
            exprs: Vec::new(),
            last: Box::new(Pat::Wildcard),
        },
        Some(Pat::Ctor { .. }) => Pat::Const(Const::Unit),
        Some(Pat::Const(_)) => Pat::Null,
        Some(Pat::Null) => Pat::Tuple(two()),
        Some(Pat::Tuple(_)) => Pat::List(Vec::new()),
        Some(Pat::List(_)) => Pat::Array(Vec::new()),
        Some(Pat::Array(_)) => Pat::Cons {
            head: boxed(),
            tail: boxed(),
        },
        Some(Pat::Cons { .. }) => Pat::Typed {
            pat: boxed(),
            ty: int(),
        },
        Some(Pat::Typed { .. }) => Pat::As {
            pat: boxed(),
            alias: AsAlias::Var(VarName::new(id("a")).expect("a variable")),
        },
        Some(Pat::As { .. }) => Pat::Or(boxed(), boxed()),
        Some(Pat::Or(..)) => Pat::Ands(two()),
        Some(Pat::Ands(_)) => Pat::Record(Vec1::new(
            (LongIdent::single(id("F")), Pat::Wildcard),
            Vec::new(),
        )),
        Some(Pat::Record(_)) => Pat::IsInst(int()),
        Some(Pat::IsInst(_)) => return None,
    })
}

#[test]
fn the_shapes_are_every_position_of_every_variant() {
    let mut inventory: Vec<Shape> = Vec::new();
    let mut variants = Vec::new();
    let mut pat = variant_after(None);
    while let Some(specimen) = pat {
        let variant = std::mem::discriminant(&specimen);
        assert!(
            !variants.contains(&variant),
            "the chain repeats {specimen:?}"
        );
        variants.push(variant);
        inventory.extend(positions(&specimen));
        pat = variant_after(Some(&specimen));
    }
    let by_name = |shapes: &[Shape]| {
        let mut names: Vec<String> = shapes.iter().map(|shape| format!("{shape:?}")).collect();
        names.sort();
        names
    };
    assert_eq!(by_name(SHAPES), by_name(&inventory));
    for &shape in SHAPES {
        for beside in [Beside::Named, Beside::Bare] {
            let around = positions(&shape.around(Pat::Const(Const::Unit), 0, beside));
            assert!(around.contains(&shape), "{shape:?} is not among {around:?}");
        }
    }
}

/// A holder whose constructor runs the binding check, and where in it the
/// pattern goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Site {
    Linear,
    FirstParam,
    LaterParam,
    LetBang,
    AndBang,
    /// A module's `let` of the pattern, marked `CompiledName`.
    Binding,
    /// A module's `let` of the pattern, in a list ([`ModuleDecls`]), whose
    /// innermost name is `op_Addition`.
    Decls,
}

const SITES: &[Site] = &[
    Site::Linear,
    Site::FirstParam,
    Site::LaterParam,
    Site::LetBang,
    Site::AndBang,
    Site::Binding,
    Site::Decls,
];

impl Site {
    /// What this site's nest holds beside the pattern it nests.
    fn beside(self) -> Beside {
        match self {
            Site::Linear | Site::FirstParam | Site::LaterParam | Site::LetBang | Site::AndBang => {
                Beside::Named
            }
            Site::Binding => Beside::Bare,
            Site::Decls => Beside::Op,
        }
    }

    /// The innermost pattern of this site's nest.
    fn leaf(self) -> Pat {
        match self.beside() {
            Beside::Named => leaf("x"),
            Beside::Bare => pair("X", "X"),
            Beside::Op => Pat::Tuple(Vec2::new(var(OP), Pat::Const(Const::Int32(1)), Vec::new())),
        }
    }

    /// How this site must answer a nest of `shape`.
    fn expected(self, shape: Shape) -> &'static str {
        match (self, shape.is_checked()) {
            // The list reads every name a pattern spells, its expressions'
            // too.
            (Site::Decls, _) => OP_PREFIXED,
            (_, false) => ADMITTED,
            (Site::Binding, true) => RENAMES_SEVERAL,
            (_, true) => REFUSED,
        }
    }
}

/// What a child runs on the probe stack.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Walk {
    /// Print a file whose one binding's head is the pattern.
    Print,
    /// Build the site's holder of the pattern.
    Build(Site),
}

/// How a holder answered.
const REFUSED: &str = "refused: a name bound twice";
const SIDES_DIFFER: &str = "refused: an or-pattern's sides bind different names";
const RENAMES_SEVERAL: &str = "refused: `CompiledName` on several values";
const OP_PREFIXED: &str = "refused: a value named `op_`";

/// The name [`Site::Decls`]' nest binds innermost.
const OP: &str = "op_Addition";
const ADMITTED: &str = "admitted";
/// What the printer reports.
const PRINTED: &str = "printed";

/// How `built` answered, and `built` itself, for the caller to drop on its own
/// stack: dropping a nest recurses as deep as it is.
fn held<T: Send + 'static, E: Send + 'static>(
    built: Result<T, (PatRefusal, E)>,
) -> (&'static str, Box<dyn Send>) {
    let verdict = match &built {
        Ok(_) => ADMITTED,
        Err((PatRefusal::BoundTwice, _)) => REFUSED,
        Err((PatRefusal::SidesBindDifferently, _)) => SIDES_DIFFER,
    };
    (verdict, Box::new(built))
}

fn y() -> Expr<DefaultVersion> {
    Expr::Name(LongIdent::single(id("y")))
}

/// `[<CompiledName("f")>]`.
fn compiled_name() -> Attribute<DefaultVersion> {
    Attribute {
        name: LongIdent::single(id("CompiledName")),
        args: AttributeArgs::Value(Expr::Const(Const::String("f".to_owned()))),
    }
}

/// Child entry: run one walk over one nest on [`PROBE_STACK_BYTES`], and
/// report how it answered.
///
/// The case arrives as `<walk> <shape> <depth>`, the first two as indices
/// (`0` for the printer, else one more than the site's in [`SITES`]). The nest
/// is built, and what the walk returns dropped, on [`SETUP_STACK_BYTES`]: the
/// measured thread runs the walk alone.
#[test]
#[ignore = "child-process entry for stack_bound"]
fn probe_child() {
    let Some(spec) = stack_probe::requested_case(CASE_VAR) else {
        return;
    };
    let fields: Vec<usize> = spec
        .split(' ')
        .map(|field| field.parse().expect("a number"))
        .collect();
    let [walk, shape, depth] = fields[..] else {
        panic!("three fields: {spec:?}")
    };
    let walk = match walk {
        0 => Walk::Print,
        site => Walk::Build(SITES[site - 1]),
    };
    let shape = SHAPES[shape];
    let facts = stack_probe::on_stack(SETUP_STACK_BYTES, move || match walk {
        Walk::Print => {
            let pat = shape.nest(leaf("y"), depth, Beside::Named);
            let head = BindingHead::Pattern(LinearPat::new(pat).expect("a pattern F# takes"));
            let binding =
                Binding::new(Vec::new(), false, head, y()).expect("a binding with no attribute");
            let bindings = ModuleBindings::new(LetBindings::NonRec(Box::new(binding)))
                .expect("one pattern binding");
            let file: ImplFile<DefaultVersion> = ImplFile::AnonModule(
                ModuleDecls::new(vec![ModuleDecl::Let(bindings)]).expect("one declaration"),
            );
            let (text, _file) =
                stack_probe::on_stack(PROBE_STACK_BYTES, move || (print_impl_file(&file), file));
            assert!(text.matches('(').count() > depth, "a parenthesis per level");
            PRINTED
        }
        Walk::Build(site) => {
            let pat = shape.nest(site.leaf(), depth, site.beside());
            // A binding's pattern is a `LinearPat`, built here, so that the
            // walk measured is the binding's own.
            let (pat, head) = match site {
                Site::Binding | Site::Decls => {
                    let linear = LinearPat::new(pat).expect("a pattern of no name counted twice");
                    (Pat::Wildcard, Some(BindingHead::Pattern(linear)))
                }
                _ => (pat, None),
            };
            let (verdict, _built) = stack_probe::on_stack(PROBE_STACK_BYTES, move || match site {
                Site::Linear => held(LinearPat::new(pat)),
                Site::FirstParam => held(Params::new(Vec1::new(pat, Vec::new()))),
                Site::LaterParam => held(Params::new(Vec1::new(Pat::Wildcard, vec![pat]))),
                Site::LetBang => held(LetBang::new(Available, pat, y(), Vec::new())),
                Site::AndBang => {
                    let and = AndBang {
                        gate: Available,
                        pat,
                        value: y(),
                    };
                    held(LetBang::new(Available, Pat::Wildcard, y(), vec![and]))
                }
                Site::Binding => {
                    let head = head.expect("the binding's head");
                    let built = Binding::new(vec![compiled_name()], false, head, y());
                    let verdict = match &built {
                        Ok(_) => ADMITTED,
                        Err((DeclRefusal::RenamesSeveralValues, _)) => RENAMES_SEVERAL,
                        Err((other, _)) => panic!("refused for {other:?}"),
                    };
                    let built: Box<dyn Send> = Box::new(built);
                    (verdict, built)
                }
                Site::Decls => {
                    let head = head.expect("the binding's head");
                    let binding = Binding::new(Vec::new(), false, head, y()).expect("no attribute");
                    let bindings = ModuleBindings::new(LetBindings::NonRec(Box::new(binding)))
                        .expect("one pattern binding");
                    // `push` hands a refused declaration back, to be dropped
                    // off the measured stack.
                    let mut list = ModuleDecls::default();
                    let built = list.push(ModuleDecl::Let(bindings));
                    let verdict = match &built {
                        Ok(()) => ADMITTED,
                        Err((DeclRefusal::UnmodelledName(_), _)) => OP_PREFIXED,
                        Err((other, _)) => panic!("refused for {other:?}"),
                    };
                    let built: Box<dyn Send> = Box::new((built, list));
                    (verdict, built)
                }
            });
            verdict
        }
    });
    stack_probe::report(facts);
}

/// Run `walk` over `depth` levels of the shape at `shape` in [`SHAPES`], in a
/// child.
fn run(walk: Walk, shape: usize, depth: usize) -> Outcome {
    let walk = match walk {
        Walk::Print => 0,
        Walk::Build(site) => {
            1 + SITES
                .iter()
                .position(|s| *s == site)
                .expect("a site in SITES")
        }
    };
    stack_probe::run_case(CHILD, CASE_VAR, &format!("{walk} {shape} {depth}"))
}

/// The deepest nest of the shape at `shape` in [`SHAPES`] that the printer
/// survives on [`PROBE_STACK_BYTES`]. The stack the printer needs grows with
/// the depth, so the search gallops out to a depth it overflows at and bisects.
fn printer_limit(shape: usize) -> usize {
    let prints = |depth: usize| match run(Walk::Print, shape, depth) {
        Outcome::Survived(facts) => {
            assert_eq!(facts, PRINTED);
            true
        }
        Outcome::Overflowed => false,
    };
    assert!(
        prints(PRINTER_FLOOR),
        "the printer overflowed {PROBE_STACK_BYTES} bytes on {:?} nested {PRINTER_FLOOR} deep",
        SHAPES[shape]
    );
    let (mut survived, mut overflowed) = (PRINTER_FLOOR, 2 * PRINTER_FLOOR);
    while prints(overflowed) {
        survived = overflowed;
        overflowed *= 2;
        assert!(
            overflowed <= PRINTER_CEILING,
            "the printer survived {:?} nested {survived} deep on {PROBE_STACK_BYTES} bytes: \
             shrink PROBE_STACK_BYTES, so that the cases stay small",
            SHAPES[shape]
        );
    }
    while overflowed - survived > 1 {
        let mid = survived + (overflowed - survived) / 2;
        if prints(mid) {
            survived = mid;
        } else {
            overflowed = mid;
        }
    }
    survived
}

#[test]
fn a_holder_takes_a_pattern_too_deep_to_print() {
    let runs = par_map(SHAPES.len(), |shape| {
        let depth = printer_limit(shape) + 1;
        let outcomes: Vec<Outcome> = SITES
            .iter()
            .map(|&site| run(Walk::Build(site), shape, depth))
            .collect();
        (depth, outcomes)
    });
    let mut failures = Vec::new();
    for (shape, (depth, outcomes)) in SHAPES.iter().zip(runs) {
        for (site, outcome) in SITES.iter().zip(outcomes) {
            let expected = site.expected(*shape);
            match outcome {
                Outcome::Overflowed => failures.push(format!(
                    "{site:?} overflowed on {shape:?} nested {depth} deep"
                )),
                Outcome::Survived(verdict) if verdict != expected => failures.push(format!(
                    "{site:?} {verdict} {shape:?} nested {depth} deep around {:?}, where it \
                     must have {expected} it",
                    site.leaf()
                )),
                Outcome::Survived(_) => {}
            }
        }
    }
    assert!(
        failures.is_empty(),
        "on {PROBE_STACK_BYTES} bytes of stack, at the first depth the printer overflows \
         them:\n{}",
        failures.join("\n")
    );
}
