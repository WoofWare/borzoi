//! Check that validating a pattern needs no more stack than printing it.
//!
//! For each way to nest a pattern, find the first depth at which the printer
//! overflows a small stack. Each constructor must finish its checks at that
//! depth on the same size stack. Run each attempt in a child process because
//! a stack overflow aborts the process.
//!
//! How do we know the check reached the innermost pattern? We give the
//! printer `(x, y)` and the constructor `(x, x)`. Wherever the pattern can
//! bind names, the constructor must reject the duplicate `x`.
//!
//! [`Binding::new`] takes a [`LinearPat`], which already rejects `(x, x)`.
//! Use `(X, X)` instead. An uppercase name might refer to an existing value,
//! so [`LinearPat`] accepts it. If both occurrences introduce bindings, the
//! `CompiledName` attribute would rename two values. The binding constructor
//! must reject that possibility.
//!
//! Optimisation affects the stack space each operation uses. After changing
//! how we traverse patterns, run these tests with and without `--release`.

use borzoi_oracle_harness::par_map::par_map;
use borzoi_oracle_harness::stack_probe::{self, Outcome};
use borzoi_print::names::{EntityRef, Ident, LongIdent, ValueRef, VarName};
use borzoi_print::print_impl_file;
use borzoi_print::tree::{
    AliasPat, AndBang, AsAlias, Attribute, Binding, BindingHead, Const, ConstructorArgs,
    DeclRefusal, Expr, ExprArg, FileContents, ImplFile, InBuilder, LetBindings, ModuleBindings,
    ModuleDecl, ModuleDecls, ParamGroup, PatRefusal, Type,
};
use borzoi_print::vec::{Vec1, Vec2};
use borzoi_print::version::{Available, DefaultVersion};

type Pat = borzoi_print::tree::Pat<DefaultVersion>;
type LinearPat = borzoi_print::tree::LinearPat<DefaultVersion>;
type Params = borzoi_print::tree::Params<DefaultVersion>;
type MemberParams = borzoi_print::tree::MemberParams<DefaultVersion>;
type GetterIndex = borzoi_print::tree::GetterIndex<DefaultVersion>;
type SetterParams = borzoi_print::tree::SetterParams<DefaultVersion>;
type LetBang = borzoi_print::tree::LetBang<DefaultVersion, InBuilder>;

/// The stack each measured walk runs on.
const PROBE_STACK_BYTES: usize = 1 << 20;

/// Use a separate, larger stack to build and drop the test pattern.
const SETUP_STACK_BYTES: usize = 256 << 20;

/// Require the printer to handle at least this many levels. Otherwise
/// we may be testing only shallow patterns.
const PRINTER_FLOOR: usize = 256;

/// Stop the search here to keep each test case small.
const PRINTER_CEILING: usize = 1 << 16;

/// The child entry's full test path, for [`stack_probe::run_case`].
const CHILD: &str = "stack_bound::probe_child";

/// Environment variable that tells the child which case to run.
const CASE_VAR: &str = "BORZOI_PRINT_STACK_BOUND_CASE";

/// A place where a pattern can contain another pattern, such as the
/// head or tail of `a :: b`.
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

/// List the places where `pat` can contain a nested pattern. Matching
/// every variant makes the compiler flag a missing case when we add one.
/// [`shapes_cover_all_nested_pattern_positions`] checks [`SHAPES`] against this list.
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
    Pat::Name(ValueRef::single(id(s)))
}

/// Build the pair `(first, second)` at the centre of the pattern.
fn pair(first: &str, second: &str) -> Pat {
    Pat::Tuple(Vec2::new(var(first), var(second), Vec::new()))
}

/// Build `(x, second)` for the tests that use lowercase names.
fn leaf(second: &str) -> Pat {
    pair("x", second)
}

/// What to put next to the nested pattern at each level.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Beside {
    /// Use a fresh alias at each level. In an or-pattern, use `(x, y)`
    /// on the other side so that both sides bind the same names when
    /// we print the pattern. Only the innermost `(x, x)` binds a name twice.
    Named,
    /// Use `_` for aliases and for the other side of an or-pattern.
    Bare,
}

impl Shape {
    /// Wrap `inner` in one more level of this pattern.
    fn wrap_once(self, inner: Pat, level: usize, beside: Beside) -> Pat {
        let boxed = |p: Pat| Box::new(p);
        let side = || match beside {
            Beside::Named => leaf("y"),
            Beside::Bare => Pat::Wildcard,
        };
        match self {
            Shape::CtorLastArg => Pat::Ctor {
                name: ValueRef::single(id("Some")),
                exprs: Vec::new(),
                last: boxed(inner),
            },
            // The last argument is a constant: it binds nothing, and F# reads
            // the whole as an expression, as it must for the level around it.
            Shape::CtorEarlierArg => Pat::Ctor {
                name: ValueRef::single(id("A")),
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
                ty: Type::Name(EntityRef::single(id("int"))),
            },
            Shape::AsPat => Pat::As {
                pat: boxed(inner),
                alias: match beside {
                    Beside::Named => {
                        AsAlias::Var(VarName::new(id(&format!("a{level}"))).expect("a variable"))
                    }
                    Beside::Bare => {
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

    /// Wrap `leaf` in `depth` copies of this pattern.
    fn nest(self, leaf: Pat, depth: usize, beside: Beside) -> Pat {
        (0..depth).fold(leaf, |inner, level| self.wrap_once(inner, level, beside))
    }

    /// Does this position bind names? In an active pattern, all arguments
    /// before the last are expressions and can't introduce bindings.
    fn is_checked(self) -> bool {
        self != Shape::CtorEarlierArg
    }
}

/// Return a sample of the next variant of [`Pat`]. Pass `None` to get
/// the first. The last variant has no successor.
///
/// The exhaustive match gives us a list of variants independent of
/// [`SHAPES`].
fn variant_after(pat: Option<&Pat>) -> Option<Pat> {
    let two = || Vec2::new(Pat::Wildcard, Pat::Wildcard, Vec::new());
    let boxed = || Box::new(Pat::Wildcard);
    let int = || Type::Name(EntityRef::single(id("int")));
    Some(match pat {
        None => Pat::Wildcard,
        Some(Pat::Wildcard) => var("x"),
        Some(Pat::Name(_)) => Pat::Ctor {
            name: ValueRef::single(id("Some")),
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
fn shapes_cover_all_nested_pattern_positions() {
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
            let around = positions(&shape.wrap_once(Pat::Const(Const::Unit), 0, beside));
            assert!(around.contains(&shape), "{shape:?} is not among {around:?}");
        }
    }
}

/// A constructor that checks bindings and the position of the pattern
/// we pass to it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Site {
    Linear,
    FirstParam,
    LaterParam,
    /// An argument of a member's first group.
    MemberArg,
    /// An argument of a member's later group.
    LaterMemberArg,
    /// An argument in a getter's index.
    GetterIndex,
    /// The value in a setter that has an index.
    SetterValue,
    LetBang,
    AndBang,
    /// A module-level `let` binding with a `CompiledName` attribute.
    Binding,
}

const SITES: &[Site] = &[
    Site::Linear,
    Site::FirstParam,
    Site::LaterParam,
    Site::MemberArg,
    Site::LaterMemberArg,
    Site::GetterIndex,
    Site::SetterValue,
    Site::LetBang,
    Site::AndBang,
    Site::Binding,
];

impl Site {
    /// Choose the surrounding pattern so that only the innermost pair
    /// can cause a duplicate binding.
    fn surrounding_pattern(self) -> Beside {
        match self {
            Site::Linear
            | Site::FirstParam
            | Site::LaterParam
            | Site::MemberArg
            | Site::LaterMemberArg
            | Site::GetterIndex
            | Site::SetterValue
            | Site::LetBang
            | Site::AndBang => Beside::Named,
            Site::Binding => Beside::Bare,
        }
    }

    /// The pair that this constructor must inspect.
    fn leaf(self) -> Pat {
        match self.surrounding_pattern() {
            Beside::Named => leaf("x"),
            Beside::Bare => pair("X", "X"),
        }
    }

    /// The result we expect from this constructor for the given shape.
    fn expected(self, shape: Shape) -> &'static str {
        match (self, shape.is_checked()) {
            (_, false) => ADMITTED,
            (Site::Binding, true) => RENAMES_SEVERAL,
            (_, true) => REFUSED,
        }
    }
}

/// Operation to run on the small stack.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Walk {
    /// Print a file with a single pattern binding.
    Print,
    /// Pass the pattern to the constructor at this site.
    Build(Site),
}

/// The constructor detected the duplicate binding.
const REFUSED: &str = "refused: a name bound twice";
const SIDES_DIFFER: &str = "refused: an or-pattern's sides bind different names";
const RENAMES_SEVERAL: &str = "refused: `CompiledName` on several values";
const ADMITTED: &str = "admitted";
/// What the printer reports.
const PRINTED: &str = "printed";

/// Return the verdict and keep the result alive. Dropping a nested
/// pattern uses stack space, so the caller drops it on the larger stack.
fn keep_result_for_drop<T: Send + 'static, E: Send + 'static>(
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
    Expr::Name(ValueRef::single(id("y")))
}

/// `(_, pat)`, a group of a member's parameters.
fn two_args(pat: Pat) -> ParamGroup<DefaultVersion> {
    ParamGroup::Args(Vec1::new(Pat::Wildcard, vec![pat]))
}

/// `[<CompiledName("f")>]`.
fn compiled_name() -> Attribute<DefaultVersion> {
    Attribute {
        name: EntityRef::single(id("CompiledName")),
        args: ConstructorArgs::Value(Expr::Const(Const::String("f".to_owned()))),
    }
}

/// Run one case on a small stack in a child process. Report the result
/// to the parent.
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
    // A zero selects the printer. Positive numbers index SITES
    // starting at one. The shape index starts at zero.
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
            let file: ImplFile<DefaultVersion> = ImplFile::from(FileContents::AnonModule(
                ModuleDecls::new(vec![ModuleDecl::Let(bindings)]).expect("one declaration"),
            ));
            let (text, _file) =
                stack_probe::on_stack(PROBE_STACK_BYTES, move || (print_impl_file(&file), file));
            assert!(text.matches('(').count() > depth, "a parenthesis per level");
            PRINTED
        }
        Walk::Build(site) => {
            let pat = shape.nest(site.leaf(), depth, site.surrounding_pattern());
            // Build the LinearPat on the larger stack so that we
            // measure only the binding constructor.
            let (pat, head) = match site {
                Site::Binding => {
                    let linear = LinearPat::new(pat).expect("a pattern of no name counted twice");
                    (Pat::Wildcard, Some(BindingHead::Pattern(linear)))
                }
                _ => (pat, None),
            };
            let (verdict, _built) = stack_probe::on_stack(PROBE_STACK_BYTES, move || match site {
                Site::Linear => keep_result_for_drop(LinearPat::new(pat)),
                Site::FirstParam => keep_result_for_drop(Params::new(Vec1::new(pat, Vec::new()))),
                Site::LaterParam => {
                    keep_result_for_drop(Params::new(Vec1::new(Pat::Wildcard, vec![pat])))
                }
                Site::MemberArg => keep_result_for_drop(MemberParams::new(vec![two_args(pat)])),
                Site::LaterMemberArg => {
                    keep_result_for_drop(MemberParams::new(vec![ParamGroup::Unit, two_args(pat)]))
                }
                Site::GetterIndex => {
                    keep_result_for_drop(GetterIndex::new(vec![Pat::Wildcard, pat]))
                }
                Site::SetterValue => {
                    keep_result_for_drop(SetterParams::new(vec![Pat::Wildcard], pat))
                }
                Site::LetBang => {
                    keep_result_for_drop(LetBang::new(Available, pat, y(), Vec::new()))
                }
                Site::AndBang => {
                    let and = AndBang {
                        gate: Available,
                        pat,
                        value: y(),
                    };
                    keep_result_for_drop(LetBang::new(Available, Pat::Wildcard, y(), vec![and]))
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
            });
            verdict
        }
    });
    stack_probe::report(facts);
}

/// Run `walk` in a child process with `depth` layers of `SHAPES[shape]`.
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

/// Find the deepest pattern of this shape we can print on the probe stack.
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
    // Double the depth until the printer overflows, then bisect.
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
fn binding_checks_finish_one_level_beyond_the_printers_limit() {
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
