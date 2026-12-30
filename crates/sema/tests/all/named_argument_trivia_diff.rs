//! A comment or a line break between two tokens of a named argument changes no
//! answer of ours that it does not change of FCS's.
//!
//! `M(x = e)` names a parameter where `f (x = e)` compares, and both the
//! resolver and inference tell the two apart by the shape of the argument, an
//! `=` applied to a name. Trivia is no part of that shape: F# reads
//! `M(x (* c *) = e)` as it reads `M(x = e)`.
//!
//! Each case of [`CASES`] is one program with a region marked in it, and each
//! token boundary of the region is filled with each of [`FILLERS`] in turn. The
//! answers for the result, mapped back to the program as written, must then be
//! the program's own: every resolution, every attribute's, and every type,
//! binder, member and receiver inference publishes. Where FCS's own answers
//! change (a line break the offside rule minds, a space that ends a
//! high-precedence application), ours may too. The programs' own answers are
//! held to FCS by the groups that own them ([`super::resolve_named_args_diff`]
//! and the inference groups); here what each publishes of itself is held to FCS
//! for types and binders, so that a case cannot stand still at a wrong answer.

use std::collections::BTreeSet;

use borzoi_cst::parser::parse;
use borzoi_cst::syntax::{AstNode, ImplFile, SyntaxElement, TextRange};
use borzoi_oracle_harness::par_map::par_map;
use borzoi_sema::{
    FcsRange as _, PrecedingTypes, ProjectItems, SyntaxRecovery, infer_file, resolve_file,
};

use crate::common::{GradedDumps, fixture_file, full_bcl_env, invoke_fcs_dump, parse_fcs_uses};

/// What the calls of [`CASES`] apply. A callee's parameters are named like the
/// locals at the call, so that a label read as a value is committed to one.
const PRELUDE: &str = "module M\n\
                       type T(a: int) =\n    \
                           static member S(a: int, ?b: int) = a + defaultArg b 0\n    \
                           member _.I(a: int) = a\n\
                       type U =\n    | Case of bool\n    | Named of a: bool\n    \
                           | Both of a: int * b: bool\n\
                       exception Failed of a: int\n\
                       let g (c: bool) = c\n\
                       let h (c: bool) (d: bool) = c && d\n";

/// The programs, each a function after [`PRELUDE`] but for those that start
/// with `module`. What is between `«` and `»` is perturbed.
const CASES: &[&str] = &[
    // Methods of this file.
    "let run (a: int) = «T.S(a = a)»\n",
    "let run (a: int) (b: int option) = «T.S(a, ?b = b)»\n",
    "let run (a: int) (b: int option) = «T.S(a = a, ?b = b)»\n",
    "let run (a: int) = «(T(a = a)).I(a = a)»\n",
    "let run (a: int) = «(new T(a = a)).I(a)»\n",
    // Methods of a referenced assembly, whose calls inference types.
    "let run startIndex = «\"s\".Remove(startIndex = 0)»\n",
    "let run startIndex = «\"s\".Remove(startIndex, 1)»\n",
    "let run startIndex value = «\"s\".Insert(startIndex = 0, value = \"z\")»\n",
    "let run (s: string) value = «s.IndexOf(value = \"z\")»\n",
    "let run (s: string) value = «s.Contains((value = \"z\"))»\n",
    "let run count = «System.String('x', count = 1).Length»\n",
    "let run (s: string) = «s.PadLeft(totalWidth = s.Length)»\n",
    "let run value = «System.Convert.ToString(value = true)»\n",
    // Union cases and exceptions.
    "let run a = «Named (a = true)»\n",
    "let run a = «Named(a = true)»\n",
    "let run a = «Case (a = true)»\n",
    "let run a = «U.Named (a = true)»\n",
    "let run a b = «Both (a = 1, b = true)»\n",
    "let run a = «Both (1, a = 1)»\n",
    "let run a = «Failed (a = 1)»\n",
    "let run a = «Some (a = 1)»\n",
    // Equalities, which name nothing.
    "let run a = «g (a = 1)»\n",
    "let run a = «h true (a = 1)»\n",
    "let run a = «not (a = 1)»\n",
    "let run a = «g ((a) = 1)»\n",
    "let run a = «g (a = 1 = true)»\n",
    "let run a = «g (a <> 1)»\n",
    "let run (a: int) = «\"s\".Remove(a + 1)»\n",
    // A label that is also the name of a type an `open` brings in, whose
    // constructor the label is not.
    "module M\nopen System\ntype T() = static member S(Version: int) = 0\nlet run () = «T.S(Version = 1)»\n",
    // The names a computation expression's custom operation takes.
    "module M\ntype B() =\n    member _.Yield(x: int) = [ x ]\n    \
     «[<CustomOperation(\"skip\", MaintainsVariableSpace = true)>]»\n    \
     member _.Skip(xs: int list) = xs\nlet skip = 1\nlet run () = B() { yield 1; skip }\n",
    "module M\ntype B() =\n    member _.Yield(x: int) = [ x ]\n    \
     «[<CustomOperation(\"\", MaintainsVariableSpace = true)>]»\n    \
     member _.skip(xs: int list) = xs\nlet skip = 1\nlet run () = B() { yield 1; skip }\n",
];

/// What fills a boundary, besides what is there. A line break is followed by
/// enough space to stay right of everything open.
const FILLERS: [&str; 4] = [
    "(*c*)",
    " (*c*) ",
    "\n                                                ",
    " // c\n                                                ",
];

/// Everything we or FCS say of a program: a range and the answer, by kind.
type Answers = BTreeSet<((usize, usize), String)>;

fn span(range: TextRange) -> (usize, usize) {
    (range.start().into(), range.end().into())
}

/// Our answers for `source`, or `None` where it does not parse, with those
/// types and binders that are not FCS's.
fn ours(source: &str, dumps: Option<&GradedDumps>) -> Option<(Answers, Vec<String>)> {
    let parsed = parse(source);
    if !parsed.errors.is_empty() {
        return None;
    }
    let recovery = SyntaxRecovery::of(&parsed);
    let file = ImplFile::cast(parsed.root).expect("impl file");
    let env = full_bcl_env();
    let resolved = resolve_file(&file, &ProjectItems::default(), env, &recovery);
    let inferred = infer_file(&file, &resolved, env, &PrecedingTypes::default());
    let mut answers = Answers::new();
    for (&at, res) in resolved.resolutions() {
        answers.insert((span(at), format!("resolves to {res:?}")));
    }
    for (&at, res) in resolved.attribute_resolutions() {
        answers.insert((span(at), format!("attribute {res:?}")));
    }
    let mut wrong = Vec::new();
    for (&at, ty) in inferred.types() {
        let (at, ty) = (span(at), ty.render(env));
        if let Some(d) = dumps
            && !d.is_ungraded(at)
            && d.types.get(&at) != Some(&ty)
        {
            wrong.push(format!("type `{ty}`, FCS {:?}", d.types.get(&at)));
        }
        answers.insert((at, format!("type {ty}")));
    }
    for (&id, ty) in inferred.def_types() {
        let (at, ty) = (span(resolved.def(id).range), ty.render(env));
        if let Some(d) = dumps
            && !d.is_ungraded(at)
            && d.binders.get(&at) != Some(&ty)
        {
            wrong.push(format!("binder `{ty}`, FCS {:?}", d.binders.get(&at)));
        }
        answers.insert((at, format!("binder {ty}")));
    }
    for (&at, member) in inferred.member_resolutions() {
        answers.insert((span(at), format!("member {member:?}")));
    }
    for (at, ty) in inferred.receiver_types() {
        answers.insert((span(at), format!("receiver {}", ty.render(env))));
    }
    Some((answers, wrong))
}

/// FCS's answers for `source`: its uses, types, binders and errors.
fn theirs(source: &str) -> (Answers, GradedDumps) {
    let path = fixture_file("named_argument_trivia", source);
    let uses = parse_fcs_uses(&invoke_fcs_dump("uses", &path), source);
    let file = ImplFile::cast(parse(source).root);
    let dumps = GradedDumps::read(
        &invoke_fcs_dump("types", &path),
        &invoke_fcs_dump("binder-types", &path),
        source,
        file.as_ref(),
    )
    .expect("a graded file");
    let mut answers = Answers::new();
    for u in uses {
        answers.insert(((u.start, u.end), format!("use of {:?}", u.full_name)));
    }
    for (&at, ty) in &dumps.types {
        answers.insert((at, format!("type {ty}")));
    }
    for (&at, ty) in &dumps.binders {
        answers.insert((at, format!("binder {ty}")));
    }
    answers.insert(((0, 0), format!("{} errors", dumps.errors.len())));
    (answers, dumps)
}

/// `answers` for a source with `len` bytes inserted at `at`, as ranges of the
/// source without them.
fn without(answers: Answers, at: usize, len: usize) -> Answers {
    let start = |o: usize| if o >= at + len { o - len } else { o.min(at) };
    answers
        .into_iter()
        .map(|((s, e), says)| ((start(s), start(e)), says))
        .collect()
}

/// A case's program, and where each token of its region begins, but for the
/// first.
fn program(case: &str) -> (String, Vec<usize>) {
    let marked = if case.starts_with("module") {
        case.to_owned()
    } else {
        format!("{PRELUDE}{case}")
    };
    let open = marked.find('«').expect("a region");
    let source = marked.replacen(['«', '»'], "", 2);
    let close = marked.find('»').expect("a region's end") - '«'.len_utf8();
    let parsed = parse(&source);
    assert!(parsed.errors.is_empty(), "{:?}\n{source}", parsed.errors);
    let boundaries = parsed
        .root
        .descendants_with_tokens()
        .filter_map(|el| match el {
            SyntaxElement::Token(t) if !t.kind().is_trivia() => Some(span(t.fcs_range())),
            _ => None,
        })
        .filter(|&(s, e)| s < e && open < s && s < close)
        .map(|(s, _)| s)
        .collect();
    (source, boundaries)
}

#[test]
fn trivia_in_a_named_argument_changes_no_answer() {
    let programs: Vec<(String, Vec<usize>)> = CASES.iter().map(|case| program(case)).collect();
    let bases = par_map(programs.len(), |i| {
        let source = &programs[i].0;
        let (fcs, dumps) = theirs(source);
        let (answers, wrong) = ours(source, Some(&dumps)).expect("a case parses");
        assert!(wrong.is_empty(), "{wrong:?} in\n{source}");
        (answers, fcs)
    });
    let cells: Vec<(usize, usize, &str)> = programs
        .iter()
        .enumerate()
        .flat_map(|(i, (_, boundaries))| {
            boundaries
                .iter()
                .flat_map(move |&at| FILLERS.into_iter().map(move |filler| (i, at, filler)))
        })
        .collect();
    let mut failures = Vec::new();
    let mut same = vec![0; programs.len()];
    for (&(i, ..), verdict) in cells.iter().zip(par_map(cells.len(), |c| {
        let (i, at, filler) = cells[c];
        let mut source = programs[i].0.clone();
        source.insert_str(at, filler);
        let (our_base, fcs_base) = &bases[i];
        if without(theirs(&source).0, at, filler.len()) != *fcs_base {
            return None;
        }
        let Some((answers, _)) = ours(&source, None) else {
            return Some(Err(format!("we do not parse\n{source}")));
        };
        let answers = without(answers, at, filler.len());
        Some(if answers == *our_base {
            Ok(())
        } else {
            Err(format!(
                "lost {:?}, gained {:?} in\n{source}",
                our_base.difference(&answers).collect::<Vec<_>>(),
                answers.difference(our_base).collect::<Vec<_>>()
            ))
        })
    })) {
        match verdict {
            None => {}
            Some(Ok(())) => same[i] += 1,
            Some(Err(why)) => {
                same[i] += 1;
                failures.push(why);
            }
        }
    }
    println!(
        "{} programs, {} of them the same to FCS",
        cells.len(),
        same.iter().sum::<usize>()
    );
    assert!(
        failures.is_empty(),
        "{} failures, the first of them:\n{}",
        failures.len(),
        failures[..failures.len().min(12)].join("\n")
    );
    // Without it a case FCS reads otherwise at every boundary would hold
    // nothing.
    for (case, same) in CASES.iter().zip(same) {
        assert!(same >= 8, "FCS reads only {same} variants alike of\n{case}");
    }
}
