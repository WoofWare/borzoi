//! Every layer of deeply nested input must survive lex-filtering on a 1 MiB
//! stack. The filter swallows some closers, so each shape supplies the tokens
//! expected on entry and exit. Lambdas and conditionals leave deep stacks
//! to unwind either at EOF or at the next offside binding.

use FilteredToken::{Raw, Virtual as V};
use borzoi_cst::lexer::{Token, lex};
use borzoi_cst::lexfilter::{FilteredToken, Virtual, filter};

const DEEP: usize = 6000;

fn check_layers(
    depth: usize,
    open: (&str, &[FilteredToken<'static>]),
    body: (&str, &[FilteredToken<'static>]),
    close: (&str, &[FilteredToken<'static>]),
    unwind: &[FilteredToken<'static>],
) {
    let mut src = format!(
        "let x = {}{}{}",
        open.0.repeat(depth),
        body.0,
        close.0.repeat(depth)
    );
    let check = |input: &str, tail: &[FilteredToken<'_>]| {
        let mut stream = filter(input, lex(input)).map(|(tok, _)| tok.expect("lex error"));
        let mut expect = |tokens: &[FilteredToken<'_>]| {
            for token in tokens {
                assert_eq!(stream.next().as_ref(), Some(token));
            }
        };
        expect(&[
            V(Virtual::Let),
            Raw(Token::Ident("x")),
            Raw(Token::Equals),
            V(Virtual::BlockBegin),
        ]);
        for _ in 0..depth {
            expect(open.1);
        }
        expect(body.1);
        for _ in 0..depth {
            expect(close.1);
        }
        for _ in 0..depth {
            expect(unwind);
        }
        expect(&[V(Virtual::BlockEnd), V(Virtual::DeclEnd)]);
        expect(tail);
        assert_eq!(stream.next(), None);
    };
    std::thread::scope(|scope| {
        std::thread::Builder::new()
            .stack_size(1024 * 1024)
            .spawn_scoped(scope, || {
                if !unwind.is_empty() {
                    check(&src, &[]);
                }
                src.push_str("\nlet tail = sentinel\n");
                check(
                    &src,
                    &[
                        V(Virtual::BlockSep),
                        V(Virtual::Let),
                        Raw(Token::Ident("tail")),
                        Raw(Token::Equals),
                        V(Virtual::BlockBegin),
                        Raw(Token::Ident("sentinel")),
                        V(Virtual::BlockEnd),
                        V(Virtual::DeclEnd),
                    ],
                );
            })
            .expect("spawn lex-filter thread")
            .join()
            .expect("lex-filter failed on a 1 MiB stack");
    });
}

const ZERO: (&str, &[FilteredToken<'static>]) = ("0", &[Raw(Token::Int("0"))]);

#[test]
fn deep_parens_do_not_overflow_lexfilter() {
    for depth in [DEEP, 60_000] {
        check_layers(depth, ("(", &[Raw(Token::LParen)]), ZERO, (")", &[]), &[]);
    }
}

#[test]
fn deep_brackets_do_not_overflow_lexfilter() {
    check_layers(
        DEEP,
        ("[", &[Raw(Token::LBrack)]),
        ZERO,
        ("]", &[Raw(Token::RBrack)]),
        &[],
    );
}

#[test]
fn deep_arrays_do_not_overflow_lexfilter() {
    check_layers(
        DEEP,
        ("[| ", &[Raw(Token::LBrackBar)]),
        ZERO,
        (" |]", &[Raw(Token::BarRBrack)]),
        &[],
    );
}

#[test]
fn deep_computation_exprs_do_not_overflow_lexfilter() {
    check_layers(
        DEEP,
        ("seq { ", &[Raw(Token::Ident("seq")), Raw(Token::LBrace)]),
        ("yield 0", &[Raw(Token::Yield), Raw(Token::Int("0"))]),
        (" }", &[]),
        &[],
    );
}

#[test]
fn deep_lambdas_do_not_overflow_lexfilter() {
    check_layers(
        DEEP,
        (
            "fun a -> ",
            &[V(Virtual::Fun), Raw(Token::Ident("a")), Raw(Token::RArrow)],
        ),
        ZERO,
        ("", &[]),
        &[V(Virtual::RightBlockEnd), V(Virtual::End)],
    );
}

#[test]
fn deep_if_then_else_do_not_overflow_lexfilter() {
    check_layers(
        DEEP,
        (
            "if true then ",
            &[
                Raw(Token::If),
                Raw(Token::True),
                V(Virtual::Then),
                V(Virtual::BlockBegin),
            ],
        ),
        ZERO,
        (
            " else 0",
            &[
                V(Virtual::BlockEnd),
                V(Virtual::Else),
                V(Virtual::BlockBegin),
                Raw(Token::Int("0")),
            ],
        ),
        &[V(Virtual::BlockEnd)],
    );
}
