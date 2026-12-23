//! A closed, FCS-graded table of **record field labels**: which field a label
//! in a record expression or pattern names.
//!
//! FCS looks a label up in the type the expression is known to have first
//! (`ResolveFieldPrim`, NameResolution.fs: the expected type's own field of
//! the name), and only where no such type is known in its record-label table,
//! whose head is the latest record declaring the label (`eFieldLabels`). So
//! a written return annotation, `(e : R)`, or a record's own explicit
//! constructor names the field even where a later record declares the same
//! label.
//!
//! Each [`Row`] writes a few declarations and one or more uses, each use's
//! label a [`Site`] with the declaration FCS is expected to name, or none
//! ([`Expect`]). The rows cross:
//!
//! - the form: construction, copy-and-update, a record pattern, a
//!   type-qualified label `R.F =`, a module-qualified one `M.F =`, a nested
//!   path `{ t with Inner.F = … }`, and a union case's named field
//!   `Case (field = p)`;
//! - where the type is known: a `let`'s, a method's or a property's return
//!   annotation, `(e : R)`, a class's explicit constructor (with `inherit`
//!   in the braces too), an unannotated `let`, an argument to a function
//!   taking `R`, a lambda's result, a computation expression's `return`,
//!   and each branch of an `if` and a `match`, a `let` body and a sequence
//!   under an annotation; and records under an annotation that are not its
//!   result (a `let` before it, a scrutinee, a sequence element, a field's
//!   value, a pattern), whose own type is inferred;
//! - the annotation's name as scope reads it: a nested module's record of
//!   the name, a generic record beside a non-generic one, an abbreviation;
//! - the records in play: sharing none, some or all of their labels (the
//!   position rows' records share all, so only a known type decides); the
//!   annotated record in the same file, an earlier file's fragment of the
//!   same namespace, an opened module, a module not opened, or a module with
//!   a signature; `[<RequireQualifiedAccess>]`; a `private` representation;
//!   a record with a spread, its own label and one the spread carries (which
//!   FCS declares at the spread's type);
//! - ill-typed uses, where the annotated record lacks the label: FCS
//!   reports the error and records no field there, though it still names
//!   the field of a label beside it that the record has.
//!
//! Two tests read the same table. [`record_labels_agree_with_fcs`] runs FCS
//! over it, holds the table's expectation to FCS's record at every site (a
//! check on the table), holds our answer to certain-implies-exact against
//! FCS, and pins both columns in `tests/manifests/record_label_use_grid.txt`.
//! [`record_labels_agree_with_the_table`] needs no .NET: it holds our answer
//! to the table alone. It is separate from `record_label_gen_diff`, which
//! grades `p.F` on a receiver of unknown type.

use crate::common::corpus_manifest::{check_manifest, regenerate};
use crate::common::use_grade::{FileBuilder, Graded, OurVerdict, Site, grade_in};
use borzoi_cst::parser::{parse, parse_sig};
use borzoi_cst::syntax::{AstNode, ImplFile, SigFile, TextRange};
use borzoi_oracle_harness::manifest::Manifest;
use borzoi_sema::{
    AssemblyEnv, ProjectFile, Resolution, SourceFile, SyntaxRecovery, qualified_names,
    resolve_project_files,
};
use std::collections::HashMap;
use std::path::PathBuf;

/// Which declaration FCS names at a use.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Expect {
    /// The declaration registered under this key ([`Table::decl`]).
    Decl(String),
    /// None: FCS records no project declaration there.
    Nothing,
}

/// The project's files, in Compile order: an earlier file, a module with
/// its signature, and the file of the uses.
const EARLIER: usize = 0;
const SIG: usize = 1;
const SIG_IMPL: usize = 2;
const MAIN: usize = 3;

/// The table under construction: the files, each declaration a use may name
/// by key, and each use with what FCS names there.
struct Table {
    files: [FileBuilder; 4],
    decls: HashMap<String, Site>,
    uses: Vec<(Site, Expect)>,
}

/// The `nth` whole-word occurrence of `word` in `line`, as a byte offset.
fn word_at(line: &str, word: &str, nth: usize) -> usize {
    let is_ident = |c: char| c.is_alphanumeric() || c == '_' || c == '\'';
    line.match_indices(word)
        .filter(|&(i, _)| {
            !line[..i].chars().next_back().is_some_and(is_ident)
                && !line[i + word.len()..].chars().next().is_some_and(is_ident)
        })
        .nth(nth)
        .unwrap_or_else(|| panic!("{word:?} occurs {} times in {line:?}", nth + 1))
        .0
}

impl Table {
    fn new() -> Self {
        Table {
            files: [
                FileBuilder::new(EARLIER),
                FileBuilder::new(SIG),
                FileBuilder::new(SIG_IMPL),
                FileBuilder::new(MAIN),
            ],
            decls: HashMap::new(),
            uses: Vec::new(),
        }
    }

    fn site(&self, file: usize, at: usize, len: usize, label: String) -> Site {
        let start = self.files[file].text.len() + at;
        Site {
            file,
            range: TextRange::new(
                u32::try_from(start).unwrap().into(),
                u32::try_from(start + len).unwrap().into(),
            ),
            label,
        }
    }

    /// Append `line` to `file`.
    fn line(&mut self, file: usize, line: &str) {
        self.files[file].line(line);
    }

    /// Append `line`, registering the first whole-word occurrence of each
    /// `(word, key)` in it as the declaration `key`.
    fn decl(&mut self, file: usize, line: &str, words: &[(&str, &str)]) {
        for &(word, key) in words {
            let site = self.site(file, word_at(line, word, 0), word.len(), key.to_string());
            assert!(
                self.decls.insert(key.to_string(), site).is_none(),
                "declaration {key} registered twice"
            );
        }
        self.line(file, line);
    }

    /// Append `line`, probing the `nth` whole-word occurrence of each
    /// `(label text, nth, site label, expect)` in it.
    fn uses(&mut self, file: usize, line: &str, probes: &[(&str, usize, &str, Expect)]) {
        for (text, nth, label, expect) in probes {
            let at = word_at(line, text, *nth);
            let site = self.site(file, at, text.len(), (*label).to_string());
            self.uses.push((site, expect.clone()));
        }
        self.line(file, line);
    }
}

fn decl(key: &str) -> Expect {
    Expect::Decl(key.to_string())
}

/// Write every row. Each row `i` declares its records under names suffixed
/// `{i}` in a module of its own, so no row's declarations reach another's.
fn table() -> Table {
    let mut t = Table::new();
    t.line(EARLIER, "namespace Ls");
    t.line(SIG, "namespace Ls");
    t.line(SIG_IMPL, "namespace Ls");
    t.line(MAIN, "namespace Ls");
    t.line(MAIN, "");

    // ---- Where the type is known. `R0` and the later `S0` declare the same
    // labels, so only a known type names `R0`'s; `T0` declares `H`, which
    // neither has.
    t.line(MAIN, "module Pos =");
    t.decl(MAIN, "    type T0 = { H: int; K: int }", &[("H", "T0.H")]);
    t.decl(
        MAIN,
        "    type R0 = { F: int; G: int }",
        &[("F", "R0.F"), ("G", "R0.G")],
    );
    t.decl(
        MAIN,
        "    type S0 = { F: int; G: int }",
        &[("F", "S0.F"), ("G", "S0.G")],
    );
    let rf = || decl("R0.F");
    let sf = || decl("S0.F");
    t.uses(
        MAIN,
        "    let letAnn : R0 = { F = 1; G = 2 }",
        &[
            ("F", 0, "pos/letAnnotation/F", rf()),
            ("G", 0, "pos/letAnnotation/G", decl("R0.G")),
        ],
    );
    t.uses(
        MAIN,
        "    let typed = ({ F = 1; G = 2 } : R0)",
        &[("F", 0, "pos/typedExpr/F", rf())],
    );
    t.uses(
        MAIN,
        "    let ifBranches (c: bool) : R0 = if c then { F = 1; G = 2 } else { F = 3; G = 4 }",
        &[
            ("F", 0, "pos/ifThen/F", rf()),
            ("F", 1, "pos/ifElse/F", rf()),
        ],
    );
    t.uses(
        MAIN,
        "    let matchBranches (n: int) : R0 = match n with 0 -> { F = 1; G = 2 } | _ -> { F = 3; G = 4 }",
        &[("F", 0, "pos/matchFirst/F", rf()), ("F", 1, "pos/matchLast/F", rf())],
    );
    t.line(
        MAIN,
        "    let someBranch (c: bool) (r: R0) : R0 = if c then r else { F = 3; G = 4 }",
    );
    t.line(MAIN, "    let letBody (n: int) : R0 =");
    t.line(MAIN, "        let y = n + 1");
    t.line(MAIN, "        ignore y");
    t.uses(
        MAIN,
        "        { F = y; G = 2 }",
        &[("F", 0, "pos/letBodySequence/F", rf())],
    );
    t.uses(
        MAIN,
        "    let parens : R0 = ({ F = 1; G = 2 })",
        &[("F", 0, "pos/parenthesised/F", rf())],
    );
    t.line(MAIN, "    type C0() =");
    t.uses(
        MAIN,
        "        member _.M() : R0 = { F = 1; G = 2 }",
        &[("F", 0, "pos/memberAnnotation/F", rf())],
    );
    t.uses(
        MAIN,
        "        member _.P : R0 = { F = 1; G = 2 }",
        &[("F", 0, "pos/propertyAnnotation/F", rf())],
    );
    t.uses(
        MAIN,
        "    let lambda : unit -> R0 = fun () -> { F = 1; G = 2 }",
        &[("F", 0, "pos/lambdaResult/F", rf())],
    );
    t.uses(
        MAIN,
        "    let unannotated = { F = 1; G = 2 }",
        &[("F", 0, "pos/unannotated/F", sf())],
    );
    t.line(MAIN, "    let take (r: R0) = r.G");
    t.uses(
        MAIN,
        "    let argument = take { F = 1; G = 2 }",
        &[("F", 0, "pos/argument/F", rf())],
    );
    t.uses(
        MAIN,
        "    let illTyped : R0 = { F = 1; H = 2 }",
        &[
            ("F", 0, "illTyped/annotatedLacksLabel/F", rf()),
            ("H", 0, "illTyped/annotatedLacksLabel/H", Expect::Nothing),
        ],
    );

    // ---- Records under an annotation that are not its result: their own
    // type is inferred, so the latest record of the labels names them.
    t.line(MAIN, "module NotResult =");
    t.decl(MAIN, "    type Rnr = { F: int; G: int }", &[("F", "Rnr.F")]);
    t.decl(MAIN, "    type Snr = { F: int; G: int }", &[("F", "Snr.F")]);
    t.decl(
        MAIN,
        "    type Wnr = { Box: Snr; G: int }",
        &[("Box", "Wnr.Box")],
    );
    t.line(MAIN, "    let innerLet : Rnr =");
    t.uses(
        MAIN,
        "        let t = { F = 1; G = 2 }",
        &[("F", 0, "notResult/innerLet/F", decl("Snr.F"))],
    );
    t.line(MAIN, "        { F = t.F; G = 2 }");
    t.uses(
        MAIN,
        "    let scrutinee : Rnr = match { F = 1; G = 2 } with s -> { F = s.F; G = 2 }",
        &[
            ("F", 0, "notResult/scrutinee/F", decl("Snr.F")),
            ("F", 1, "notResult/afterScrutinee/F", decl("Rnr.F")),
        ],
    );
    t.line(MAIN, "    let element : Rnr =");
    t.uses(
        MAIN,
        "        ignore { F = 1; G = 2 }",
        &[("F", 0, "notResult/sequenceElement/F", decl("Snr.F"))],
    );
    t.line(MAIN, "        { F = 3; G = 4 }");
    t.uses(
        MAIN,
        "    let nestedValue : Wnr = { Box = { F = 1; G = 2 }; G = 3 }",
        &[("F", 0, "notResult/fieldValue/F", decl("Snr.F"))],
    );
    t.uses(
        MAIN,
        "    let patternResult (r: Snr) : Rnr = match r with { F = x; G = y } -> { F = x; G = y }",
        &[
            ("F", 0, "notResult/patternUnderAnnotation/F", decl("Snr.F")),
            ("F", 1, "notResult/afterPattern/F", decl("Rnr.F")),
        ],
    );

    // ---- The annotation's name read in scope: a nested module's record of
    // the name, a generic record beside a non-generic one, an abbreviation.
    t.line(MAIN, "module Names =");
    t.decl(MAIN, "    type R2n = { F: int }", &[("F", "R2n.F")]);
    t.line(MAIN, "    module Inner =");
    t.decl(
        MAIN,
        "        type R2n = { F: int }",
        &[("F", "Inner.R2n.F")],
    );
    t.uses(
        MAIN,
        "        let shadowed : R2n = { F = 1 }",
        &[("F", 0, "name/nestedModuleShadow/F", decl("Inner.R2n.F"))],
    );
    t.uses(
        MAIN,
        "    let outer : R2n = { F = 1 }",
        &[("F", 0, "name/outerAfterNested/F", decl("R2n.F"))],
    );
    t.decl(MAIN, "    type P2 = { F: int }", &[("F", "P2.F")]);
    t.decl(MAIN, "    type P2<'a> = { F: 'a }", &[("F", "P2<'a>.F")]);
    t.uses(
        MAIN,
        "    let generic : P2<int> = { F = 1 }",
        &[("F", 0, "name/genericArity/F", decl("P2<'a>.F"))],
    );
    t.uses(
        MAIN,
        "    let nonGeneric : P2 = { F = 1 }",
        &[("F", 0, "name/nonGenericArity/F", decl("P2.F"))],
    );
    // An applied annotation whose argument FCS rejects (a name it cannot
    // resolve, a violated constraint) recovers to an error type as a whole,
    // so the label table names the latest record of the label.
    t.decl(MAIN, "    type B2<'a> = { F: 'a }", &[("F", "B2<'a>.F")]);
    t.decl(
        MAIN,
        "    type C2<'a when 'a : struct> = { F: 'a }",
        &[("F", "C2<'a>.F")],
    );
    t.decl(MAIN, "    type D2 = { F: int }", &[("F", "D2.F")]);
    t.uses(
        MAIN,
        "    let unresolvedArg : B2<Nope> = { F = 1 }",
        &[("F", 0, "illTyped/unresolvedTypeArgument/F", decl("D2.F"))],
    );
    t.uses(
        MAIN,
        "    let violatedConstraint : C2<string> = { F = \"\" }",
        &[("F", 0, "illTyped/violatedConstraint/F", decl("D2.F"))],
    );
    // A generic record written without its arguments: FCS names the latest
    // record of the label.
    t.decl(MAIN, "    type G2<'a> = { F: 'a }", &[("F", "G2<'a>.F")]);
    t.decl(MAIN, "    type H2 = { F: int }", &[("F", "H2.F")]);
    t.uses(
        MAIN,
        "    let unappliedGeneric : G2 = { F = 1 }",
        &[("F", 0, "name/unappliedGeneric/F", decl("H2.F"))],
    );
    t.decl(MAIN, "    type Q2 = { F: int }", &[("F", "Q2.F")]);
    t.line(MAIN, "    type A2 = Q2");
    t.decl(MAIN, "    type Z2 = { F: int }", &[("F", "Z2.F")]);
    t.uses(
        MAIN,
        "    let abbreviated : A2 = { F = 1 }",
        &[("F", 0, "name/abbreviation/F", decl("Q2.F"))],
    );

    // ---- An explicit constructor of a class with `val` fields, beside a
    // later record of the same labels.
    t.line(MAIN, "module Ctor =");
    t.line(MAIN, "    type K1 =");
    t.decl(MAIN, "        val F: int", &[("F", "K1.F")]);
    t.decl(MAIN, "        val G: int", &[("G", "K1.G")]);
    t.uses(
        MAIN,
        "        new (n: int) = { F = n; G = 2 }",
        &[("F", 0, "pos/explicitConstructor/F", decl("K1.F"))],
    );
    t.decl(MAIN, "    type S1 = { F: int; G: int }", &[("F", "S1.F")]);

    // ---- Forms, under a known type.
    t.line(MAIN, "module Forms =");
    t.decl(
        MAIN,
        "    type R2 = { F: int; G: int }",
        &[("F", "R2.F"), ("G", "R2.G")],
    );
    t.decl(MAIN, "    type S2 = { F: int; H: int }", &[("F", "S2.F")]);
    t.decl(
        MAIN,
        "    type T2 = { Inner: R2 }",
        &[("Inner", "T2.Inner")],
    );
    t.decl(
        MAIN,
        "    type U2 = Case2 of field: int * other: int",
        &[("field", "U2.field")],
    );
    t.line(MAIN, "    module Nested =");
    t.decl(MAIN, "        type N2 = { F: int }", &[("F", "N2.F")]);
    t.uses(
        MAIN,
        "    let copy (r: R2) : R2 = { r with F = 3 }",
        &[("F", 0, "form/copyAndUpdate/F", decl("R2.F"))],
    );
    t.uses(
        MAIN,
        "    let copyUnannotated (r: R2) = { r with G = 3 }",
        &[("G", 0, "form/copyAndUpdateParameterTyped/G", decl("R2.G"))],
    );
    t.uses(
        MAIN,
        "    let pattern (r: R2) = match r with { F = x } -> x",
        &[("F", 0, "form/pattern/F", decl("R2.F"))],
    );
    t.uses(
        MAIN,
        "    let patternUnannotated r = match r with { G = x } -> x",
        &[("G", 0, "form/patternUnannotated/G", decl("R2.G"))],
    );
    t.uses(
        MAIN,
        "    let typeQualified = { R2.F = 1; G = 2 }",
        &[("F", 0, "form/typeQualified/F", decl("R2.F"))],
    );
    t.uses(
        MAIN,
        "    let moduleQualified = { Nested.F = 1 }",
        &[("F", 0, "form/moduleQualified/F", decl("N2.F"))],
    );
    t.uses(
        MAIN,
        "    let nested (t: T2) : T2 = { t with Inner.F = 5 }",
        &[
            ("Inner", 0, "form/nestedPath/Inner", decl("T2.Inner")),
            ("F", 0, "form/nestedPath/F", decl("R2.F")),
        ],
    );
    t.uses(
        MAIN,
        "    let caseField (u: U2) = match u with Case2 (field = p) -> p",
        &[("field", 0, "form/caseField/field", decl("U2.field"))],
    );

    // ---- Records sharing none, some or all labels, each annotated with
    // the earlier one.
    t.line(MAIN, "module Sharing =");
    t.decl(MAIN, "    type A3 = { F: int }", &[("F", "A3.F")]);
    t.decl(MAIN, "    type B3 = { K: int }", &[("K", "B3.K")]);
    t.uses(
        MAIN,
        "    let none : A3 = { F = 1 }",
        &[("F", 0, "share/none/F", decl("A3.F"))],
    );
    t.decl(MAIN, "    type C3 = { P: int; Q: int }", &[("P", "C3.P")]);
    t.decl(MAIN, "    type D3 = { P: int; Q: int }", &[("P", "D3.P")]);
    t.uses(
        MAIN,
        "    let all : C3 = { P = 1; Q = 2 }",
        &[("P", 0, "share/all/P", decl("C3.P"))],
    );
    t.uses(
        MAIN,
        "    let allUnannotated = { P = 1; Q = 2 }",
        &[("P", 0, "share/allUnannotated/P", decl("D3.P"))],
    );

    // ---- Where the annotated record is declared.
    // An earlier file's fragment of the same namespace.
    t.decl(EARLIER, "type E4 = { F: int }", &[("F", "E4.F")]);
    // A module of the earlier file, opened or not, and one with a signature.
    t.line(EARLIER, "module Opened5 =");
    t.decl(EARLIER, "    type O5 = { F: int }", &[("F", "O5.F")]);
    t.line(EARLIER, "module Closed6 =");
    t.decl(EARLIER, "    type O6 = { F: int }", &[("F", "O6.F")]);
    t.line(SIG, "module Sig7 =");
    t.decl(SIG, "    type O7 = { F: int }", &[("F", "O7.F")]);
    t.line(SIG_IMPL, "module Sig7 =");
    t.decl(SIG_IMPL, "    type O7 = { F: int }", &[("F", "O7.Impl.F")]);
    t.line(MAIN, "module Places =");
    t.decl(MAIN, "    type Later = { F: int }", &[("F", "Later.F")]);
    t.uses(
        MAIN,
        "    let sameNamespace : E4 = { F = 1 }",
        &[("F", 0, "place/earlierFileSameNamespace/F", decl("E4.F"))],
    );
    t.line(MAIN, "    open Opened5");
    t.uses(
        MAIN,
        "    let opened : O5 = { F = 1 }",
        &[("F", 0, "place/opened/F", decl("O5.F"))],
    );
    t.uses(
        MAIN,
        "    let notOpened : Closed6.O6 = { F = 1 }",
        &[("F", 0, "place/notOpened/F", decl("O6.F"))],
    );
    t.uses(
        MAIN,
        "    let signatured : Sig7.O7 = { F = 1 }",
        &[("F", 0, "place/signatured/F", decl("O7.F"))],
    );

    // ---- Attributes, accessibility and spreads.
    t.line(MAIN, "module Kinds =");
    t.line(MAIN, "    [<RequireQualifiedAccess>]");
    t.decl(MAIN, "    type Q8 = { F: int }", &[("F", "Q8.F")]);
    t.uses(
        MAIN,
        "    let rqa : Q8 = { F = 1 }",
        &[("F", 0, "kind/requireQualifiedAccess/F", decl("Q8.F"))],
    );
    t.line(MAIN, "    module Hidden =");
    t.decl(
        MAIN,
        "        type P9 = private { F: int }",
        &[("F", "P9.F")],
    );
    t.uses(
        MAIN,
        "    let privateRepr : Hidden.P9 = { F = 1 }",
        &[("F", 0, "kind/privateRepresentation/F", Expect::Nothing)],
    );
    t.decl(MAIN, "    type Base10 = { F: int }", &[("F", "Base10.F")]);
    t.decl(
        MAIN,
        "    type Spread10 = { ...Base10; G: int }",
        // FCS declares a label the spread carries at the spread's type.
        &[("G", "Spread10.G"), ("Base10", "Spread10.F")],
    );
    t.uses(
        MAIN,
        "    let spread : Spread10 = { F = 1; G = 2 }",
        &[
            ("F", 0, "kind/spreadCarried/F", decl("Spread10.F")),
            ("G", 0, "kind/spreadOwn/G", decl("Spread10.G")),
        ],
    );
    t.line(MAIN, "    type B11() = class end");
    t.line(MAIN, "    type K11 =");
    t.line(MAIN, "        inherit B11");
    t.decl(MAIN, "        val F: int", &[("F", "K11.F")]);
    t.uses(
        MAIN,
        "        new (n: int) = { inherit B11(); F = n }",
        &[("F", 0, "kind/inheritInBraces/F", decl("K11.F"))],
    );
    t.decl(MAIN, "    type S11 = { F: int }", &[("F", "S11.F")]);
    t.decl(MAIN, "    type C12 = { F: int }", &[("F", "C12.F")]);
    t.decl(MAIN, "    type D12 = { F: int }", &[("F", "D12.F")]);
    t.uses(
        MAIN,
        "    let ce : Async<C12> = async { return { F = 1 } }",
        &[("F", 0, "kind/computationExpression/F", decl("C12.F"))],
    );
    t
}

/// Our answer at a site, as a declaration key of the table or nothing.
fn our_answer(def: Option<(usize, TextRange)>, decls: &HashMap<String, Site>) -> Option<String> {
    let (file, range) = def?;
    Some(
        decls
            .iter()
            .find(|(_, s)| s.file == file && s.range == range)
            .map_or_else(|| format!("({file}, {range:?})"), |(k, _)| k.clone()),
    )
}

fn sources(t: &Table) -> Vec<(&'static str, String)> {
    vec![
        ("earlier.fs", t.files[EARLIER].text.clone()),
        ("sigmod.fsi", t.files[SIG].text.clone()),
        ("sigmod.fs", t.files[SIG_IMPL].text.clone()),
        ("main.fs", t.files[MAIN].text.clone()),
    ]
}

/// FCS's record at a site, as a declaration key of the table or nothing.
fn fcs_answer(g: &Graded, decls: &HashMap<String, Site>) -> Option<String> {
    let (file, range) = g.record?;
    Some(
        decls
            .iter()
            .find(|(_, s)| s.file == file && s.range == range)
            .map_or_else(|| format!("({file}, {range:?})"), |(k, _)| k.clone()),
    )
}

/// FCS's accessibility diagnostics: FS0491, FS1092, FS1093, FS1094.
fn is_accessibility_error(number: i64) -> bool {
    matches!(number, 491 | 1092 | 1093 | 1094)
}

fn expected(e: &Expect) -> Option<String> {
    match e {
        Expect::Decl(k) => Some(k.clone()),
        Expect::Nothing => None,
    }
}

#[test]
fn record_labels_agree_with_fcs() {
    let t = table();
    let sites: Vec<Site> = t.uses.iter().map(|(s, _)| s.clone()).collect();
    let graded = grade_in("rlug", &sources(&t), &sites, &AssemblyEnv::default());
    let mut failures = Vec::new();
    let mut entries = Vec::new();
    for (g, (_, expect)) in graded.iter().zip(&t.uses) {
        // FCS records the field it resolved whatever else it reports about
        // the expression (a field left unassigned, FS0764), but recovers an
        // inaccessible one to its declaration, which names nothing.
        let fcs = if g.errors.iter().any(|&n| is_accessibility_error(n)) {
            None
        } else {
            fcs_answer(g, &t.decls)
        };
        if fcs != expected(expect) {
            failures.push(format!(
                "[{}] the table expects {:?}, FCS records {:?} (errors {:?})",
                g.label,
                expected(expect),
                fcs_answer(g, &t.decls),
                g.errors
            ));
        }
        let ours = match g.ours {
            OurVerdict::Committed(f, r) => Some((f, r)),
            OurVerdict::Declined => None,
        };
        let ours = our_answer(ours, &t.decls);
        if ours.is_some() && ours != fcs {
            failures.push(format!("[{}] FCS {fcs:?} | we gave {ours:?}", g.label));
        }
        let errors = if g.errors.is_empty() {
            String::new()
        } else {
            format!(" errors {:?}", g.errors)
        };
        entries.push(format!(
            "{}\tfcs {}{errors} | ours {}",
            g.label,
            fcs.as_deref().unwrap_or("nothing"),
            ours.as_deref().unwrap_or("decline")
        ));
    }
    assert!(
        failures.is_empty(),
        "{} failure(s):\n{}",
        failures.len(),
        failures.join("\n")
    );
    let manifest = Manifest::from_entries(entries).expect("manifest entries");
    check_manifest(
        "record_label_use_grid",
        &manifest,
        &regenerate("record_label_use_grid::record_labels_agree_with_fcs"),
    );
}

/// Our answer at every site of the table, with no FCS: the walk over the
/// same files, read as [`crate::common::use_grade`] reads it. Every answer
/// must be the table's, and the labels under a type written as a same-file
/// record or class declaring them must be answered.
#[test]
fn record_labels_agree_with_the_table() {
    let t = table();
    let srcs = sources(&t);
    let parsed: Vec<(SourceFile, SyntaxRecovery)> = srcs
        .iter()
        .map(|(name, src)| {
            if name.ends_with(".fsi") {
                let p = parse_sig(src);
                assert!(p.errors.is_empty(), "{name}: {:?}", p.errors);
                let recovery = SyntaxRecovery::of(&p);
                (
                    SourceFile::Sig(SigFile::cast(p.root).expect("sig")),
                    recovery,
                )
            } else {
                let p = parse(src);
                assert!(p.errors.is_empty(), "{name}: {:?}", p.errors);
                let recovery = SyntaxRecovery::of(&p);
                (
                    SourceFile::Impl(ImplFile::cast(p.root).expect("impl")),
                    recovery,
                )
            }
        })
        .collect();
    let paths: Vec<PathBuf> = srcs.iter().map(|(n, _)| PathBuf::from(n)).collect();
    let files: Vec<SourceFile> = parsed.iter().map(|(f, _)| f.clone()).collect();
    let qnofs = qualified_names(&files, &paths);
    let project: Vec<ProjectFile> = parsed
        .into_iter()
        .zip(qnofs)
        .map(|((file, recovery), qnof)| ProjectFile::new(file, qnof, recovery))
        .collect();
    let proj = resolve_project_files(&project, &AssemblyEnv::default());
    let mut failures = Vec::new();
    // Where the expression's type is written and is a same-file record or
    // class declaring the label, we answer.
    let must_commit = [
        "pos/letAnnotation/F",
        "pos/letAnnotation/G",
        "pos/typedExpr/F",
        "pos/ifThen/F",
        "pos/ifElse/F",
        "pos/matchFirst/F",
        "pos/matchLast/F",
        "pos/letBodySequence/F",
        "pos/parenthesised/F",
        "pos/memberAnnotation/F",
        "pos/propertyAnnotation/F",
        "pos/explicitConstructor/F",
        "form/copyAndUpdate/F",
        "share/none/F",
        "share/all/P",
        "name/nonGenericArity/F",
        "name/outerAfterNested/F",
        "notResult/afterPattern/F",
        "notResult/afterScrutinee/F",
        "kind/requireQualifiedAccess/F",
    ];
    for (site, expect) in &t.uses {
        let res = proj.file(site.file).resolution_at(site.range);
        let def = match res {
            Some(r @ (Resolution::Item(_) | Resolution::EarlierFileType { .. })) => {
                proj.item_def(r).map(|(f, d)| (f, d.range))
            }
            Some(r @ Resolution::Local(_)) => proj
                .file(site.file)
                .resolved_def(r)
                .map(|d| (site.file, d.range)),
            _ => None,
        };
        let ours = our_answer(def, &t.decls);
        if ours.is_none() && must_commit.contains(&site.label.as_str()) {
            failures.push(format!("[{}] we decline where we must answer", site.label));
        }
        if ours.is_some() && ours != expected(expect) {
            failures.push(format!(
                "[{}] the table expects {:?} | we gave {ours:?}",
                site.label,
                expected(expect)
            ));
        }
    }
    assert!(
        failures.is_empty(),
        "{} failure(s):\n{}",
        failures.len(),
        failures.join("\n")
    );
}
