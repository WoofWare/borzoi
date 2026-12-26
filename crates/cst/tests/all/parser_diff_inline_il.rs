//! Differential test (`parser::parse` vs FCS): FSharp.Core's inline IL
//! `(# "instr" type (T) arg₀ … : retTy #)` in expression position, FCS's
//! `SynExpr.LibraryOnlyILAssembly(ilCode, typeArgs, args, retTy, _)`
//! (`pars.fsy` `inlineAssemblyExpr`). The type operand, the arguments and the
//! return type are compared; the instruction string is not, since FCS parses it
//! into IL instructions where our tree keeps the literal. FCS takes the
//! `type (T)` operand only when it compiles FSharp.Core, so the cases with one
//! ask it to.

use crate::common::{assert_asts_match, assert_asts_match_compiling_fslib};

/// The bare retype: no instruction, one argument, a return type.
#[test]
fn diff_inline_il_retype() {
    assert_asts_match("let inline retype (x: 'T) : 'U = (# \"\" x : 'U #)\n");
}

/// Several curried arguments, in source order.
#[test]
fn diff_inline_il_curried_args() {
    assert_asts_match("let inline add (x: int) (y: int) : int = (# \"add\" x y : int #)\n");
}

/// Arguments that are themselves applications and parenthesised.
#[test]
fn diff_inline_il_compound_args() {
    assert_asts_match("let inline f x y = (# \"ceq\" (g x) y.Length : bool #)\n");
}

/// No return type, and the unit return `: ()`, both FCS's empty `retTy`.
#[test]
fn diff_inline_il_without_return_type() {
    assert_asts_match("let inline pop x = (# \"pop\" x #)\n");
    assert_asts_match("let inline pop x = (# \"pop\" x : () #)\n");
}

/// No arguments.
#[test]
fn diff_inline_il_without_args() {
    assert_asts_match("let inline empty () = (# \"ldnull\" : 'T list #)\n");
}

/// Inline IL in a static-optimization branch, the shape of
/// `fslib-extra-pervasives.fs`'s `print`.
#[test]
fn diff_inline_il_in_static_optimization_branch() {
    assert_asts_match(concat!(
        "let inline print (value: 'T) =\n",
        "    anyToString value\n",
        "    when 'T : string = write((# \"\" value : string #))\n",
        "    when 'T : char   = write((# \"\" value : char #))\n",
    ));
}

/// The `type (T)` operand, as FSharp.Core writes it. In any other project a
/// `type` keyword closes the brackets and blocks open around it; here they stay
/// open, so the right-hand side goes on after it and the declarations after that
/// are where they should be.
#[test]
fn diff_inline_il_type_operand() {
    assert_asts_match_compiling_fslib(concat!(
        "module M\n",
        "let inline unboxPrim<'T> (x: obj) = (# \"unbox.any !0\" type ('T) x : 'T #)\n",
        "module N =\n",
        "    let inline get (arr: 'T array) (n: int) =\n",
        "        if n = 0 then\n",
        "            (# \"ldelem.any !0\" type ('T) arr n : 'T #)\n",
        "        else\n",
        "            (# \"ldelem.any !0\"\n",
        "                type ('T) arr (n - 1) : 'T #)\n",
        "    let token () =\n",
        "        let tok = (# \"ldtoken !0\" type('T) : System.RuntimeTypeHandle #)\n",
        "        tok\n",
        "    type T = int\n",
        "let last = 0\n",
    ));
}
