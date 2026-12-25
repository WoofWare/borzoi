//! What inference publishes from inside a form FCS may not check the inside
//! of, against FCS: every kind of answer, types, binders, member resolutions
//! and receivers.
//!
//! FCS relates a few forms to the type expected of them before it checks their
//! parts: a lambda, an applied union case, a tuple, an `if` without an `else`
//! and a `while`. Where the relation fails it reports the form and checks
//! nothing inside it, so it has no type, no binder and no member there.
//! Inference often does not know the expected type (once the faithful prefix
//! has ended, or where a value it does not type fixed it), and then it cannot
//! tell which FCS did, so it must say nothing of what is inside.
//!
//! # The grid
//!
//! One function per cell of [`PLACES`] (what is expected, and how inference
//! comes to know it or not) × [`FORMS`] × [`INSIDES`] × whether the prefix has
//! ended before the function's body reaches it.
//!
//! # What is asserted
//!
//! - **Certain implies exact, for every kind of answer.** A type or binder is
//!   FCS's at the same range. A member resolution is the member FCS records
//!   a use of there. A receiver is recorded only where FCS looked a member up:
//!   it records a use of the member after the dot. An answer where FCS has
//!   nothing is a wrong answer.
//! - **Must publish.** Where the place expects nothing, or a type that fits the
//!   form ([`Form::fits`]), the member inside is resolved and its receiver
//!   recorded, before the prefix ends and after; but in a statement only
//!   before, since once the prefix has ended inference does not know what a
//!   statement's first branch fixes. Without it, saying nothing anywhere would
//!   pass.

use std::collections::HashMap;

use borzoi_cst::parser::parse;
use borzoi_cst::syntax::{AstNode, ImplFile};
use borzoi_oracle_harness::par_map::par_map;
use borzoi_sema::{
    PrecedingTypes, ProjectItems, Resolution, SyntaxRecovery, infer_file, resolve_file,
};

use crate::common::{GradedDumps, fixture_file, full_bcl_env, invoke_fcs_dump, parse_fcs_uses};

/// What the cells use. Inference does not type an `undecided` value.
const HEADER: &str = "module Inside\n\
                      let mono (c: bool) = 1\n\
                      let both (x: 'a) (y: 'a) = x\n\
                      let onString (f: string -> int) = f \"s\"\n\
                      let comparable (x: System.IComparable) = 1\n\
                      type D = A of int | B\n\
                      type E = C of int\n\
                      let undecided = List.head [ 1 ]\n\
                      let undecidedFun = List.head [ mono ]\n\
                      let undecidedCase = List.head [ B ]\n";

/// The type a place expects.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Expects {
    /// None: the form's own.
    Nothing,
    /// A function from `bool`.
    Function,
    /// `D`.
    Case,
    /// An option.
    Option,
    /// A tuple of two.
    Pair,
    Unit,
    /// Another inference knows, to which a form may convert.
    Convertible,
    /// Another, or one inference does not know.
    Other,
    /// Of a form alone: FCS checks nothing inside it, whatever is expected.
    Never,
}

/// Where a form stands, `{F}`, and what is expected of it there.
const PLACES: [(&str, Expects); 31] = [
    ("let v = {F}", Expects::Nothing),
    ("let v = ({F}, 1)", Expects::Nothing),
    ("let v = (if b then 1 else {F})", Expects::Convertible),
    ("let v = (if b then \"q\" else {F})", Expects::Convertible),
    ("let v = (if b then box 1 else {F})", Expects::Convertible),
    ("let v = (if b then mono else {F})", Expects::Function),
    ("let v = (if b then B else {F})", Expects::Case),
    ("let v = (if b then (1, 2) else {F})", Expects::Pair),
    // Not an `if`: one with no `else` at its end is declined whole.
    (
        "let v = (match b with true -> () | false -> {F})",
        Expects::Unit,
    ),
    ("(if b then 1 else {F})", Expects::Other),
    ("(if b then box 1 else {F})", Expects::Other),
    ("(if b then mono else {F})", Expects::Function),
    ("(if b then B else {F})", Expects::Case),
    ("(if b then (1, 2) else {F})", Expects::Pair),
    ("(if b then () else {F})", Expects::Unit),
    ("{F}", Expects::Other),
    ("let v = both undecided ({F})", Expects::Other),
    ("let v = both undecidedFun ({F})", Expects::Other),
    ("let v = both undecidedCase ({F})", Expects::Other),
    ("(if b then undecided else {F})", Expects::Other),
    ("let v = both q ({F})", Expects::Other),
    ("let v = q ({F})", Expects::Other),
    ("let v = (if b then C 1 else {F})", Expects::Other),
    ("let v = (if b then Some 1 else {F})", Expects::Option),
    // A pattern's own type, where a node and a binder are recorded.
    ("let ((m, n), o) = ({F}, 1)", Expects::Pair),
    ("let ((), n) = ({F}, 1)", Expects::Other),
    ("let v = (if b then [ 1 ] else {F})", Expects::Other),
    ("let v = mono ({F})", Expects::Other),
    ("let v = comparable ({F})", Expects::Other),
    ("let v = \"s\".IndexOf({F})", Expects::Other),
    ("let v = 1 + {F}", Expects::Other),
];

/// A form, `{I}` standing for what is inside.
struct Form {
    text: &'static str,
    /// The expected type it fits, besides none.
    fits: Expects,
    /// Whether it is a tuple with the member straight in an element.
    tuple: bool,
}

const fn form(text: &'static str, fits: Expects) -> Form {
    Form {
        text,
        fits,
        tuple: false,
    }
}

const fn tuple(text: &'static str, fits: Expects) -> Form {
    Form {
        tuple: true,
        ..form(text, fits)
    }
}

const FORMS: [Form; 24] = [
    form("(fun z -> {I})", Expects::Function),
    form("(fun _ -> {I})", Expects::Function),
    form("(fun (z: string) -> {I})", Expects::Other),
    form("(fun () -> {I})", Expects::Other),
    form("(fun (y, z) -> {I})", Expects::Other),
    form("(fun z z -> {I})", Expects::Other),
    form("(fun y z -> {I})", Expects::Other),
    form("A ({I})", Expects::Case),
    form("Some ({I})", Expects::Option),
    tuple("(1, {I})", Expects::Pair),
    tuple("({I}, 1, 2)", Expects::Other),
    form("(1, (fun z -> {I}))", Expects::Other),
    form("(1, A ({I}))", Expects::Other),
    form("(if c then ignore ({I}))", Expects::Unit),
    form("(while c do ignore ({I}))", Expects::Unit),
    // A lambda whose domain is known, and whose parameter may not fit it.
    form("onString (fun z -> {I})", Expects::Other),
    form("onString (fun (z: int) -> {I})", Expects::Never),
    form("onString (fun (y, z) -> {I})", Expects::Never),
    form("(\"s\" |> (fun z -> {I}))", Expects::Other),
    form(
        "(let (w: string, x) = ((fun z -> {I}), 1) in 2)",
        Expects::Never,
    ),
    // Forms whose parts FCS checks whatever is expected.
    form("(let w = {I} in 2)", Expects::Other),
    form("({I}; 2)", Expects::Other),
    form("mono ({I})", Expects::Other),
    form("\"q\".PadLeft({I})", Expects::Other),
];

impl Form {
    /// Whether what is inside must be published where `expects` is expected.
    ///
    /// An `if` without an `else` and a `while` are not typed where nothing is
    /// expected of them, and a `while` ends the prefix.
    fn must_publish(&self, expects: Expects) -> bool {
        match expects {
            Expects::Nothing => !matches!(self.fits, Expects::Unit | Expects::Never),
            // A tuple has its elements checked, whatever they are.
            Expects::Convertible => self.tuple,
            Expects::Other => false,
            _ => self.fits == expects,
        }
    }
}

/// What is inside, holding one member access: `"s".Length`, on its own or on a
/// local.
const INSIDES: [&str; 2] = ["\"s\".Length", "(let k = \"s\" in k.Length)"];

/// What comes first: nothing, or a construct inference does not model, which
/// ends the faithful prefix; the last fixes `q` to `bool -> int`, unseen.
const BEFORE: [&str; 3] = ["", "    let k0 = [ 1 ]\n", "    let k0 = [ q; mono ]\n"];

/// One function of the grid: its text after its name, and whether the member
/// inside must be published.
struct Program {
    text: String,
    must_publish: bool,
}

fn grid() -> Vec<Program> {
    let mut programs = Vec::new();
    for before in BEFORE {
        for (place, expects) in PLACES {
            for form in &FORMS {
                for inside in INSIDES {
                    let form_text = form.text.replace("{I}", inside);
                    let body = place.replace("{F}", &form_text);
                    // A statement is checked against a type of its own, which
                    // its first branch fixes by a decision.
                    let known = place.starts_with("let") || before.is_empty();
                    programs.push(Program {
                        text: format!("p q (b: bool) (c: bool) =\n{before}    {body}\n    b\n"),
                        must_publish: known && form.must_publish(expects),
                    });
                }
            }
        }
    }
    programs
}

/// Programs with more than one form, or whose answer from inside is a type
/// outside it: `p`, which an argument check inside would fix.
const FOUND: [&str; 5] = [
    "(b: bool) =\n    let x = if b then box 1 else A 1\n    if b then 1 else A \"s\".Length\n",
    "(b: bool) =\n    (if b then 1 else (1, 2))\n    (if b then 1 else fun x -> \"s\".Length)\n    b\n",
    "p =\n    let v = both undecided (fun z -> mono p)\n    p\n",
    "p =\n    let v = both undecided (A (mono p))\n    p\n",
    "p (b: bool) =\n    (if b then undecided else (1, mono p))\n    p\n",
];

/// How many functions a file holds.
const PER_FILE: usize = 40;

/// A kind of answer inference publishes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Kind {
    /// An expression's type.
    Type,
    /// A binder's type.
    Binder,
    /// The member an access resolves to, as `Type.Member`.
    Member,
    /// The type of a member access's receiver, at the dot.
    Receiver,
}

/// One answer inference published.
#[derive(Debug, Clone)]
pub(crate) struct Answer {
    pub(crate) kind: Kind,
    /// Where: the half-open byte range it is keyed by.
    pub(crate) at: (usize, usize),
    pub(crate) says: String,
    /// What FCS has there, where that is something else.
    pub(crate) wrong: Option<String>,
}

/// Every answer inference publishes for `source`, each held to FCS, and FCS's
/// types.
pub(crate) fn answers(source: &str) -> (Vec<Answer>, GradedDumps) {
    let parsed = parse(source);
    assert!(
        parsed.errors.is_empty(),
        "the program does not parse: {:?}\n{source}",
        parsed.errors
    );
    let recovery = SyntaxRecovery::of(&parsed);
    let file = ImplFile::cast(parsed.root).expect("impl file");
    let env = full_bcl_env();
    let resolved = resolve_file(&file, &ProjectItems::default(), env, &recovery);
    let inferred = infer_file(&file, &resolved, env, &PrecedingTypes::default());
    let path = fixture_file("infer_inside", source);
    let types = invoke_fcs_dump("types", &path);
    let binders = invoke_fcs_dump("binder-types", &path);
    let uses = parse_fcs_uses(&invoke_fcs_dump("uses", &path), source);
    let dumps = GradedDumps::read(&types, &binders, source, Some(&file)).expect("a graded file");
    // FCS records a use of a member over the whole access, so it is told by
    // where the member's name ends.
    let mut member_use: HashMap<usize, Vec<String>> = HashMap::new();
    for u in uses.iter().filter(|u| !u.is_from_definition) {
        let name = u.full_name.clone().unwrap_or_default();
        member_use.entry(u.end).or_default().push(name);
    }

    let mut answers = Vec::new();
    let mut say = |kind, at, says: String, right: bool, theirs: String| {
        answers.push(Answer {
            kind,
            at,
            says,
            wrong: (!right).then_some(theirs),
        });
    };
    for (range, ty) in inferred.types() {
        let at = (usize::from(range.start()), usize::from(range.end()));
        if !dumps.is_ungraded(at) {
            let (ours, theirs) = (ty.render(env), dumps.types.get(&at));
            let right = theirs == Some(&ours);
            say(Kind::Type, at, ours, right, format!("{theirs:?}"));
        }
    }
    for (&id, ty) in inferred.def_types() {
        let range = resolved.def(id).range;
        let at = (usize::from(range.start()), usize::from(range.end()));
        if !dumps.is_ungraded(at) {
            let (ours, theirs) = (ty.render(env), dumps.binders.get(&at));
            let right = theirs == Some(&ours) && !dumps.hides_constraint(at, &ours);
            say(Kind::Binder, at, ours, right, format!("{theirs:?}"));
        }
    }
    for (range, resolution) in inferred.member_resolutions() {
        let Resolution::Member { parent, idx } = *resolution else {
            panic!("a member resolution is a member: {resolution:?}");
        };
        let at = (usize::from(range.start()), usize::from(range.end()));
        let name = env.member_display_name(parent, idx);
        let ours = format!("{}.{name}", env.entity(parent).name);
        let theirs = member_use.get(&at.1);
        let right = theirs.is_some_and(|t| t.iter().any(|t| t.ends_with(&format!(".{ours}"))));
        say(Kind::Member, at, ours, right, format!("{theirs:?}"));
    }
    for (dot, ty) in inferred.receiver_types() {
        let at = (usize::from(dot.start()), usize::from(dot.end()));
        let length = source[at.1..]
            .find(|c: char| !c.is_alphanumeric())
            .expect("something follows a member's name");
        let theirs = member_use.get(&(at.1 + length));
        say(
            Kind::Receiver,
            at,
            ty.render(env),
            theirs.is_some(),
            format!("{theirs:?}"),
        );
    }
    answers.sort_by(|a, b| (a.at, a.kind).cmp(&(b.at, b.kind)));
    (answers, dumps)
}

/// Grade `programs`, one file of them: what is wrong, and how many answers of
/// each kind were right.
fn grade(programs: &[Program]) -> (Vec<String>, [usize; 4]) {
    let mut source = HEADER.to_owned();
    let mut starts = Vec::with_capacity(programs.len());
    for (i, program) in programs.iter().enumerate() {
        starts.push(source.len());
        source.push_str(&format!("let f{i} {}", program.text));
    }
    let program_at = |at: usize| starts.partition_point(|&s| s <= at).checked_sub(1);
    let mut failures = Vec::new();
    let mut right = [0; 4];
    let mut published = vec![[false; 2]; programs.len()];
    for answer in answers(&source).0 {
        let program = program_at(answer.at.0);
        match &answer.wrong {
            None => right[answer.kind as usize] += 1,
            Some(theirs) => failures.push(format!(
                "{:?} `{}`, where FCS has {theirs}, in\n{}",
                answer.kind,
                answer.says,
                program.map_or("the header", |i| &programs[i].text)
            )),
        }
        if let Some(i) = program {
            published[i][0] |= answer.kind == Kind::Member && answer.says == "String.Length";
            published[i][1] |= answer.kind == Kind::Receiver && answer.says == "System.String";
        }
    }
    for (program, published) in programs.iter().zip(published) {
        if program.must_publish && published != [true; 2] {
            failures.push(format!(
                "member and receiver published: {published:?}, in\n{}",
                program.text
            ));
        }
    }
    (failures, right)
}

/// Grade `programs` in files of [`PER_FILE`], and return how many answers of
/// each kind were right.
fn grade_all(programs: &[Program]) -> [usize; 4] {
    let files: Vec<&[Program]> = programs.chunks(PER_FILE).collect();
    let mut failures = Vec::new();
    let mut right = [0; 4];
    for (failed, ok) in par_map(files.len(), |i| grade(files[i])) {
        failures.extend(failed);
        for (total, file) in right.iter_mut().zip(ok) {
            *total += file;
        }
    }
    assert!(
        failures.is_empty(),
        "{} failures, the first of them:\n{}",
        failures.len(),
        failures[..failures.len().min(12)].join("\n")
    );
    right
}

#[test]
fn nothing_is_published_from_inside_a_form_fcs_may_not_check() {
    let programs = grid();
    let right = grade_all(&programs);
    println!(
        "{} programs; right types, binders, members and receivers: {right:?}",
        programs.len()
    );
    assert!(right.iter().all(|&n| n > 0), "{right:?}");
}

#[test]
fn the_programs_that_reached_a_wrong_answer_do_not() {
    let programs: Vec<Program> = FOUND
        .iter()
        .map(|&text| Program {
            text: text.to_owned(),
            must_publish: false,
        })
        .collect();
    grade_all(&programs);
}
