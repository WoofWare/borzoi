//! Hand-written recursive-descent parser over the [`FilteredToken`] stream.
//!
//! Per `docs/parser-plan.md`, the parser writes the syntax table through
//! [`crate::syntax`]'s builder (wrapped to track the tree's height) and
//! exposes a typed AST in [`crate::syntax`]. Phase 2 grows the Phase 1 scaffold (empty file + lone int literal) one literal
//! form at a time; see the table in `docs/parser-plan.md` for the running
//! list of supported `SynConst` variants.
//!
//! This module owns the public entry points ([`parse`], [`parse_with_symbols`]),
//! the [`Parse`] result type, and the `Parser` state struct. The productions
//! themselves are a single `impl Parser` spread across thematic submodules
//! (each declares its own `impl<'src> Parser<'src>` block over the same struct):
//! `cursor` (token-stream/emission primitives), `decls` (module/`open`/`let`
//! structure), `pat` (patterns), `strings` (interpolated strings), `types`
//! (types), and the expression grammar — `expr` (entry/Pratt core +
//! predicates) plus its facets `expr_control` (`if`/`match`/`fun`/`function`),
//! `expr_op` (prefix/infix operators), `expr_app` (application), and
//! `expr_atom` (atomic forms). Methods are `pub(super)` so
//! the productions can call across submodules while staying private to the
//! crate. Numeric-literal and token classification helpers live in `numeric`
//! and `classify`.
//!
//! Full-fidelity strategy (plan D7): LexFilter drops trivia and inserts
//! zero-or-more `Virtual` tokens — but the tree must satisfy
//! `text(tree) == source` for LSP range fidelity. We therefore walk the
//! *raw* lexer stream in lockstep with the filtered stream:
//!
//! * Trivia raw tokens (whitespace, newlines, comments) are emitted at their
//!   source byte range with their natural kind.
//! * Non-trivia raw tokens are aligned with the corresponding filtered Raw
//!   token (same span) and emitted with the kind chosen by the production
//!   that consumed the filtered token. Raw tokens swallowed by LexFilter
//!   (not surfaced as filtered tokens at all) fall through to ERROR — they
//!   stay in the tree, just unparsed.
//! * Virtual filtered tokens get the *same source span* as the real token
//!   they were inserted at (see `Filter::insert_token`), so we must NOT
//!   read source bytes from that span — instead we emit a zero-width token
//!   so the lossless invariant holds.

use std::collections::HashSet;
use std::ops::{Range, RangeInclusive};

use crate::directives::{PreprocError, Preprocessed, TriviaToken};
use crate::language_version::{FcsEffect, LanguageFeature, LanguageVersion};
use crate::lexer::{LexError, Token, TokenKind};
#[cfg(test)]
use crate::lexfilter::filter_collect;
use crate::lexfilter::{
    ContextPush, FilteredToken, Layout, OffsideDiagnostic, OffsideSeverity, Virtual,
    filter_collect_as,
};
use crate::syntax::{SoleNode, SyntaxKind, SyntaxNode};
use crate::tokens::{FilteredKind, FilteredTokens, RawKind, RawTokens, lex_full_trivia_at};
use dual_keyword::{DualKeyword, KeywordForm};
use expr::decl_expr_keyword;
use filtered_cursor::FilteredCursor;

/// FCS's `parsAugmentationsIllegalOnDelegateType` (`FSComp.txt:545`) — a
/// delegate type definition (`type T = delegate of …`) admits no augmentation,
/// whether written as a trailing `with` block or as bare trailing members.
/// Shared by the type-defn ([`decls_type`]) and signature ([`decls_sig`])
/// productions.
const DELEGATE_AUGMENTATION_ERROR: &str =
    "Augmentations are not permitted on delegate type moduleDefns";

/// Phase 10.14: every `SynTypeDefnSigRepr` body form is now modelled — the
/// `SynTypeDefnSimpleRepr` reprs (abbreviation `type T = <ty>`, slice 1;
/// opaque/bodyless `type T`, slice 2a; record / union / enum, slice 2b), an
/// object-model body of `member`/`abstract`/`static member` / `val`-field /
/// `inherit` / `interface` signatures (slices 3a/3b), an explicit-kind body
/// (`class`/`struct`/`interface … end`, slice 3c), a bodyless `with`-augmentation
/// `type T with member …` (slice 4, outer-slot member sigs), a trailing
/// `with`/bare-member sig on a structural repr (`type R = {…} with member …`,
/// slice 6, also outer-slot), a `delegate of …` body (slice 7,
/// [`SyntaxKind::DELEGATE_REPR`]), and attributed member sigs (slice 8). This
/// diagnostic now fires only for a residual *member-sig kind* the member-block
/// loop does not model (an attributed `inherit`/`interface`, or a malformed body),
/// which is skipped so a nested spec is not leaked as a top-level decl. Shared by
/// the signature ([`decls_sig`]) and recovery ([`decls_recover`]) productions.
const TYPE_SIG_UNSUPPORTED_BODY_ERROR: &str = "this signature type-definition body form is not yet supported (later \
     phase-10.14 slice)";

/// FCS's FS3899 (`parsMissingSpreadSrcExpr`): a record or anonymous-record
/// expression's `...` with no expression after it.
const MISSING_SPREAD_SOURCE_EXPR: &str = "Missing spread source expression after '...'.";

/// FCS's FS3900 (`parsMissingSpreadSrcTy`): a record type's `...` with no type
/// after it.
const MISSING_SPREAD_SOURCE_TYPE: &str = "Missing spread source type after '...'.";

/// FCS's FS3902 (`parsSpreadNotSupported`): `...e` outside a record or
/// anonymous record's bindings. FCS drops the expression
/// (`ArbitraryAfterError`).
const SPREAD_NOT_SUPPORTED: &str = "Spreading is not supported in this construct.";

/// FCS's FS3903 (`parsSpreadNotSupportedBeforeWith`): `{ ...e with … }`, whose
/// `e` FCS keeps as the copy source.
const SPREAD_BEFORE_WITH: &str = "Spreading is not supported in this position. Use one of the forms \
     { ...expr1; A = expr2 } or { expr1 with A = expr2 } instead.";

/// FCS's FS0609 (`parsFieldBinding`): a brace body whose first `appExpr`,
/// followed by `=`, is not a long identifier (`seq { f x = b }`).
const FIELD_BINDING_FORM: &str = "Field bindings must have the form 'id = expr;'";

/// FCS's FS0010 at an object expression's extra `interface` that follows a
/// `with` block the lex filter has not closed (`{ new T() with X = 1
/// interface I }`).
const INTERFACE_AFTER_OPEN_WITH_BLOCK: &str =
    "unexpected keyword `interface` in object expression: the `with` block before it is not closed";

/// One item in an object-model type body (phases 9.7–9.9b). Distinguishes the
/// terminator shape: a `Member`/`ClassLet` has an offside `= <expr>` RHS block
/// (it leaves a RHS-close `OBLOCKEND`), whereas a `ValField` has no RHS block
/// (it leaves only an `OBLOCKSEP` before the next item).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ObjectModelItem {
    /// `[static] member …` (phases 9.7/9.9a) — a `MEMBER_DEFN`.
    Member,
    /// A class-local `let`/`let rec` (phase 9.8b) — a `MEMBER_LET_BINDINGS`.
    ClassLet,
    /// A `static let`/`static let rec` (phase 9.8c) — the same
    /// `MEMBER_LET_BINDINGS` as a [`ClassLet`](Self::ClassLet) with a leading
    /// `STATIC_TOK` (FCS's `STATIC classDefnBindings`, `pars.fsy:2009`). Same
    /// offside `= <expr>` RHS-block terminator shape as a `ClassLet`.
    StaticClassLet,
    /// A class-body `do <expr>` binding (phase 9.8d) — a `MEMBER_DO`. FCS's
    /// `do`-binding `classDefnBindings` arm (`SynMemberDefn.LetBindings([Do …])`).
    /// The reused [`Parser::parse_do_expr`] self-consumes the `do`'s offside block
    /// and trailing `ODECLEND`, so it takes the no-RHS-block terminator.
    Do,
    /// A class-body `static do <expr>` binding (phase 9.8d) — the same `MEMBER_DO`
    /// as a [`Do`](Self::Do) with a leading `STATIC_TOK` (FCS's `StaticDo`).
    StaticDo,
    /// `[static] val …` (phase 9.9b) — a `VAL_FIELD` (no `= <expr>` RHS).
    ValField,
    /// `[static] member val …` (phase 9.9c) — an `AUTO_PROPERTY`.
    AutoProperty,
    /// `new(args) = …` (phase 9.10b) — an explicit constructor, a `MEMBER_DEFN`
    /// whose head is the `new` keyword.
    NewCtor,
    /// `abstract [member] M : T` (phase 9.10c) — an abstract slot (`ABSTRACT_SLOT`,
    /// no `= <expr>` RHS).
    AbstractSlot,
    /// `inherit Base[(args)] [as base]` (phase 9.11a) — a base-class clause
    /// (`INHERIT_MEMBER`, no `= <expr>` RHS).
    Inherit,
    /// `interface I [with member …]` (phase 9.11b) — an interface implementation
    /// (`INTERFACE_IMPL`). The `with member …` block self-drains its own close
    /// virtuals (via the shared with-augment loop), so like a `val` field it
    /// takes the no-RHS-block terminator.
    Interface,
}

mod classify;
mod cursor;
mod decls;
mod decls_binding;
mod decls_member;
mod decls_recover;
mod decls_repr;
mod decls_sig;
mod decls_type;
mod dual_keyword;
mod escapes;
mod expr;
mod expr_app;
mod expr_atom;
mod expr_control;
mod expr_op;
mod feature_gates;
mod filtered_cursor;
#[cfg(feature = "fsyacc-reference")]
pub mod fsyacc;
mod leads_uppercase;
mod measure;
mod numeric;
mod pat;
mod sign_fold;
mod strings;
mod tree_builder;
mod types;
mod warn_directives;

use crate::syntax::Checkpoint;
use classify::{
    byte_interp_lit_kind, classify_op_text, ident_text_leads_uppercase, ident_token_text,
    int32_exponent_is_one, int32_exponent_is_zero, is_paren_operator_name, is_prefix_op_text,
    is_valid_prefix_operator_definition_name, is_valid_prefix_operator_use, op_text_is_at_hat,
    op_text_is_minus_expr_prefix, raw_after_lparen_starts_expr, raw_is_trivia, raw_significant,
    raw_starts_anon_recd_type, raw_starts_atomic_expr, raw_starts_atomic_pat,
    raw_starts_atomic_type, raw_starts_attribute_arg, raw_starts_const_payload,
    raw_starts_minus_expr, raw_starts_pat_element, raw_starts_postfix_app_head, raw_trivia_kind,
    token_is_folded_signed_literal, token_is_int32_exponent, trivia_kind,
};
use escapes::{
    ByteCharVerdict, MAX_BMP_CODE_UNIT, MAX_UNICODE_SCALAR, byte_string_wide_unit_count,
    classify_byte_char, long_unicode_escapes,
};
use numeric::{
    IntSuffixedError, classify_suffixed_int, float32_body_parses, validate_decimal_int,
    validate_xieee32, validate_xieee64, validate_xint_int32,
};
use pat::PatCtx;
use tree_builder::TreeBuilder;

/// Outcome of a parse. Holds the tree plus diagnostics partitioned by
/// severity; the tree is always present (errors become [`SyntaxKind::ERROR`]
/// tokens) so consumers don't need to plumb a [`Result`] through.
///
/// `errors` and `warnings` mirror FCS's two parse-time severities (an `errors`
/// entry corresponds to FCS's `ParseHadErrors`; `warnings` are diagnostics FCS
/// emits via `warning(...)` that leave `hadErrors` false). They are kept as
/// separate vectors rather than a severity field on [`ParseDiagnostic`] so the
/// `errors.is_empty()` error-parity checks in the differential test harness
/// read FCS's `ParseHadErrors` directly.
///
/// Each diagnostic carries a [`DiagnosticClass`]. The
/// [`Legality`](DiagnosticClass::Legality) ones are the language-version gates
/// that never move the tree: each is a feature error FCS reports at
/// [`Parse::lang`] over the tree it builds at every version. The rest, the
/// [`Recovery`](DiagnosticClass::Recovery) diagnostics, are held to FCS's
/// parse at that version like any other diagnostic, and
/// [`Parse::recovery_errors`] reads them alone.
///
/// `warnings` holds the warnings FCS shows for the file alone: a warning
/// whose number the file's own `#nowarn` / `#warnon` scopes turn off on its
/// start line is left out, as FCS's `AdjustSeverity` hides it. What a project
/// or the compiler's flags turn off (`NoWarn`, `--nowarn`), and the rule below
/// 10.0 that a script's `#nowarn` covers the whole script, are not applied.
#[derive(Debug, Clone)]
pub struct Parse {
    pub root: SyntaxNode,
    pub errors: Vec<ParseDiagnostic>,
    pub warnings: Vec<ParseDiagnostic>,
    /// The language version this tree was parsed against. The convenience
    /// entry points ([`parse`], [`parse_with_symbols`], …) default to
    /// [`LanguageVersion::Preview`] — every implemented feature on, i.e. the
    /// parser's historical "no version gating" behaviour — so existing callers
    /// are unaffected. [`parse_with_options`] threads a chosen version through.
    /// It drives the language-version gates (`docs/ast-versioning-plan.md`,
    /// the feature table), most of them diagnostics only, and the lexer's
    /// reading of a `$$"""` opener and the lex-filter's strict-indentation
    /// push decision and `relaxWhitespace2` pops — which **can** change the
    /// tree shape across the F# 8 and F# 6 boundaries;
    /// [`Parse::shape_depends_on_language_version`] reports whether it
    /// actually did for this source.
    pub lang: LanguageVersion,
    /// Whether this parse's tree shape depends on [`Parse::lang`]: the source
    /// holds a `$$"""` string, which the lexer reads differently below F# 8,
    /// or the lex-filter reached a decision point whose outcome differs across
    /// language versions (an offside version-gated context push — aborted at
    /// F# 8+, kept with a warning below — or a `relaxWhitespace2` pop that
    /// matters, F# 6).
    /// `false` **proves** the tree is identical under every
    /// [`LanguageVersion`] (see
    /// `crate::lexfilter::FilterRun::shape_depends_on_language_version` for
    /// the argument and for `true`'s over-approximation caveat — verify
    /// against parses at [`LanguageVersion::SHAPE_REPRESENTATIVES`] before
    /// paying a real cost for `true`), so a consumer that cannot pin the
    /// project's real language version may still trust an unflagged parse;
    /// diagnostics can still differ by version (FS0058 severity, `#elif`
    /// legality) — only the *shape* guarantee is claimed.
    pub shape_depends_on_language_version: bool,
    /// What the preprocessor reported during the lex this parse made: every
    /// error in stream order, and the active-branch `#line` directives.
    /// The same as [`crate::directives::preprocess`] of the source under the
    /// parse's symbols, so a consumer that reports lexer errors beside the
    /// parse's (the LSP's diagnostics) need not lex again. A function of the
    /// source and the symbols alone, never of [`Parse::lang`].
    pub preprocessor: Preprocessed,
}

impl Parse {
    /// The [`DiagnosticClass::Recovery`] entries of [`Parse::errors`]: every
    /// error but the legality gates, which leave the tree as FCS builds it.
    pub fn recovery_errors(&self) -> impl Iterator<Item = &ParseDiagnostic> {
        self.errors.iter().filter(|e| e.is_recovery())
    }

    /// The [`DiagnosticClass::Recovery`] entries of [`Parse::warnings`].
    pub fn recovery_warnings(&self) -> impl Iterator<Item = &ParseDiagnostic> {
        self.warnings.iter().filter(|e| e.is_recovery())
    }

    /// The tree read through the per-version facade `V`
    /// (`docs/ast-versioning-plan.md` D4): `V`'s root over [`Parse::root`],
    /// e.g. `parse.view::<syntax::v8::ParsedInput>()`.
    ///
    /// It is an error, not a panic or a silent projection, to read a parse
    /// through a facade that does not serve [`Parse::lang`] (`lang ∉
    /// V::VERSIONS`): the facade's exhaustiveness is a claim about its own
    /// version's syntax, and a tree parsed at another version can hold a
    /// construct the facade has no variant for without any diagnostic saying
    /// so. Parse at a version the facade serves instead.
    ///
    /// Under a facade that serves `lang`, a node outside its surface reads as
    /// an absent child (its cast is `None`), and an entry of [`Parse::errors`]
    /// whose [`gate`](field@ParseDiagnostic::gate) is the feature that
    /// introduced the node's kind lies over it. So a parse with no gate
    /// diagnostic reads totally.
    pub fn view<V: crate::syntax::Facade>(&self) -> Result<V, crate::syntax::ViewError> {
        if !V::VERSIONS.contains(&self.lang) {
            return Err(crate::syntax::ViewError {
                parsed: self.lang,
                facade: V::VERSIONS,
            });
        }
        Ok(V::cast(self.root.clone())
            .expect("a parse's root is an IMPL_FILE or SIG_FILE, which every facade casts"))
    }
}

/// The message of FCS's FS0597, reported on an application argument that
/// ends in an adjacent application (`g f(x)`). It is a parse error that keeps
/// the tree.
pub const SUCCESSIVE_ARGS_MESSAGE: &str = "Successive arguments should be separated by spaces or tupled, and arguments involving function or method applications should be parenthesized";

/// FCS's `atomicExpr` flag (the `bool` each `atomicExpr` production pairs
/// with its tree in `pars.fsy`): whether the expression ends in an adjacent
/// application. `atomicExpr HIGH_PRECEDENCE_PAREN_APP atomicExpr` sets it;
/// `atomicExpr DOT …`, `atomicExpr QMARK …` and `PREFIX_OP atomicExpr` pass
/// the receiver's on; every other production clears it. Its only reader is
/// `argExpr`, which reports [`SUCCESSIVE_ARGS_MESSAGE`] on an argument that
/// has it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[must_use]
enum EndsInAdjacentApp {
    Yes,
    No,
}

/// A problem the productions, the lexical scans, the directive driver or the
/// lex-filter found. `span` is a byte range into the input source. None of
/// them is a language-version gate, so each reaches [`Parse`] as a
/// [`DiagnosticClass::Recovery`] [`ParseDiagnostic`] ([`ParseError::recovery`]);
/// only the gates build any other ([`ParseDiagnostic::gate`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ParseError {
    pub(crate) message: String,
    pub(crate) span: Range<usize>,
}

impl ParseError {
    /// This problem as a [`DiagnosticClass::Recovery`] diagnostic.
    fn recovery(self) -> ParseDiagnostic {
        ParseDiagnostic {
            message: self.message,
            span: self.span,
            class: DiagnosticClass::Recovery,
            gate: None,
        }
    }
}

/// The FCS number of each warning a parse reports, which a file's `#nowarn`
/// can turn off. The set is closed: every warning the parser, its lexical
/// scans, the lex-filter and the warn directives report is one of these.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FcsWarning {
    /// FS0046, a reserved identifier (`lexhlpIdentifierReserved`).
    ReservedIdentifier,
    /// FS0058, an offside token below the strict indentation of 8.0.
    Offside,
    /// FS0203, a warn directive's argument that names no warning.
    InvalidWarningNumber,
    /// FS0236, a warn directive inside a nested module, below 10.0.
    DirectiveInModule,
    /// FS1157, a byte character above `'\127'B` written as a trigraph.
    ByteCharTrigraph,
    /// FS3876, a `#warnon` of a warning already on.
    RepeatedWarnon,
}

impl FcsWarning {
    /// The number FCS gives the warning, as a warn directive names it.
    fn fcs_number(self) -> i32 {
        match self {
            FcsWarning::ReservedIdentifier => 46,
            FcsWarning::Offside => 58,
            FcsWarning::InvalidWarningNumber => 203,
            FcsWarning::DirectiveInModule => 236,
            FcsWarning::ByteCharTrigraph => 1157,
            FcsWarning::RepeatedWarnon => 3876,
        }
    }
}

/// A warning a parse found, with the number the file's warn scopes read it
/// by. It reaches [`Parse::warnings`] only if they do not hide it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ParseWarning {
    pub(crate) number: FcsWarning,
    pub(crate) error: ParseError,
}

/// A diagnostic a parse reports: an entry of [`Parse::errors`] or
/// [`Parse::warnings`]. `span` is a byte range into the input source.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParseDiagnostic {
    pub message: String,
    pub span: Range<usize>,
    /// What the diagnostic says about the tree it sits on.
    pub class: DiagnosticClass,
    /// The feature, when this is a language-version gate: the parse's
    /// version is below `feature`'s, and the diagnostic sits over a construct
    /// that feature introduced (or, for a gate FCS reports elsewhere, the
    /// range its check is given). Set by the gate constructor whatever
    /// the class, so a [`DiagnosticClass::Recovery`] gate (one whose feature
    /// FCS handles by reshaping) names its feature too. `None` for every other
    /// diagnostic, including the offside diagnostics a version moves, which
    /// sit over no construct of a feature.
    ///
    /// `class` is [`DiagnosticClass::of_gate`] of it, so a `Legality { feature
    /// }` diagnostic always has `gate == Some(feature)`.
    pub gate: Option<LanguageFeature>,
}

impl ParseDiagnostic {
    /// The diagnostic a gate on `feature` reports at `span`, classed from the
    /// feature table by [`DiagnosticClass::of_gate`].
    pub(crate) fn gate(feature: LanguageFeature, message: String, span: Range<usize>) -> Self {
        ParseDiagnostic {
            message,
            span,
            class: DiagnosticClass::of_gate(feature),
            gate: Some(feature),
        }
    }

    /// Whether this is a [`DiagnosticClass::Recovery`] diagnostic.
    pub fn is_recovery(&self) -> bool {
        self.class == DiagnosticClass::Recovery
    }
}

/// What a parse diagnostic says about the tree it sits on
/// (`docs/ast-versioning-plan.md`, D9).
///
/// The split lets a consumer tell "this is the tree FCS builds, but the pinned
/// language version forbids a construct in it" from "this tree is a
/// recovery". [`Parse::errors`] less its `Legality` entries is what FCS's
/// parse reports at the same version, and no `Legality` diagnostic moves the
/// tree, so a reading that asks only whether the tree can be trusted reads the
/// [`Recovery`](Self::Recovery) diagnostics alone ([`Parse::recovery_errors`]),
/// and a version guess on the wrong side of a `Legality` gate cannot change
/// its answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DiagnosticClass {
    /// `feature` is newer than the parse's language version, and FCS builds
    /// the same tree at every version: below the feature's version it
    /// reports the feature error over that tree
    /// (`CheckLanguageFeatureAndRecover`), or it checks the feature only after
    /// parsing. The tree is the one a newer pin gives; only this diagnostic
    /// moves.
    Legality { feature: LanguageFeature },
    /// Everything else: a syntax error the parse recovered from, an offside
    /// diagnostic, and a gate on a feature FCS handles by reshaping its tree or
    /// by moving another diagnostic, so that its tree or its other diagnostics
    /// depend on the version.
    Recovery,
}

impl DiagnosticClass {
    /// The class of the diagnostic a gate on `feature` reports, read off the
    /// feature table's `fcs_effect` column: [`Legality`](Self::Legality)
    /// when every effect is [`FcsEffect::Diagnose`] (vacuously so for a feature
    /// only the type checker consults), and [`Recovery`](Self::Recovery) when
    /// any is [`FcsEffect::Reshape`] or [`FcsEffect::Severity`].
    pub fn of_gate(feature: LanguageFeature) -> Self {
        if feature
            .fcs_effects()
            .iter()
            .all(|&effect| effect == FcsEffect::Diagnose)
        {
            DiagnosticClass::Legality { feature }
        } else {
            DiagnosticClass::Recovery
        }
    }
}

type FilteredTok<'src> = (Result<FilteredToken<'src>, LexError>, Range<usize>);

/// Whether the parser reads an identifier whose text is `text` as starting
/// with an upper-case letter: its mirror of FCS's
/// `String.isLeadingIdentifierCharacterUpperCase`, which decides whether a
/// pattern's head names a constructor and whether a union case's or an
/// exception's name is legal (FS0053). `text` may be quoted in double
/// backticks. It is exact for every BMP character against FCS on a .NET
/// runtime at Unicode 16.0, the version of the .NET 10 runtime the FCS
/// oracle runs on; for a compiler on a runtime with another Unicode version,
/// a character whose general category changed between the two is not
/// claimed.
pub fn ident_leads_uppercase(text: &str) -> bool {
    ident_text_leads_uppercase(text)
}

/// Parse an F# source string with no preprocessor symbols defined — every
/// `#if <ident>` is false, so the active branch is the `#else` / post-`#endif`
/// code. Always returns a tree — see [`Parse`]. For project-aware parsing
/// (real `<DefineConstants>`), use [`parse_with_symbols`].
pub fn parse(source: &str) -> Parse {
    parse_with_symbols(source, &HashSet::new())
}

/// Parse an F# *signature* file (`.fsi`) — the `SIG_FILE` root holding
/// `SynModuleOrNamespaceSig`s (phase 10.11). Same lexer/lex-filter pipeline as
/// [`parse`]; only the top-level production differs (type-only specifications
/// instead of definitions). No preprocessor symbols defined — see [`parse`].
pub fn parse_sig(source: &str) -> Parse {
    parse_sig_with_symbols(source, &HashSet::new())
}

/// Parse an F# source string against a preprocessor symbol set. The tree
/// reflects only the **active** `#if` branches; directive lines and dead
/// (`#if`-eliminated) regions are kept as trivia tokens, so the tree stays
/// lossless (`text(tree) == source`) but its structural nodes are those of
/// the selected compilation.
pub fn parse_with_symbols(source: &str, symbols: &HashSet<String>) -> Parse {
    parse_inner(source, symbols, FileKind::Impl, LanguageVersion::Preview)
}

/// Signature-file counterpart of [`parse_with_symbols`] — emits the `SIG_FILE`
/// root (phase 10.11).
pub fn parse_sig_with_symbols(source: &str, symbols: &HashSet<String>) -> Parse {
    parse_inner(source, symbols, FileKind::Sig, LanguageVersion::Preview)
}

/// Selects the implementation- vs signature-file top-level production for a
/// parse. The lexer/lex-filter pipeline is identical; only the final entry
/// point (`parse_impl_file` vs `parse_sig_file`) differs.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum FileKind {
    /// Implementation file (`.fs`) — `parse_impl_file`.
    Impl,
    /// Signature file (`.fsi`) — `parse_sig_file`.
    Sig,
}

/// Everything a parse depends on besides the source text: the file kind, the
/// preprocessor symbol set, and the language version to gate against. The
/// single general entry point [`parse_with_options`] takes one of these; the
/// other `parse*` functions are convenience wrappers that fill it in (file kind
/// from which they are, no symbols, [`LanguageVersion::Preview`]).
///
/// Consolidating the axes here keeps the entry-point matrix from growing
/// combinatorially as parameters accrue (see `docs/ast-versioning-plan.md` D3).
#[derive(Clone, Copy)]
pub struct ParseOptions<'a> {
    /// Implementation- vs signature-file top-level production.
    pub file_kind: FileKind,
    /// Defined `#if` symbols (e.g. evaluated `<DefineConstants>`). Empty means
    /// every `#if <ident>` is false.
    pub symbols: &'a HashSet<String>,
    /// The language version to parse against. Drives the legality gate (today,
    /// only `#elif`); recorded on [`Parse::lang`].
    pub lang: LanguageVersion,
}

/// Parse with explicit [`ParseOptions`] — the general entry point that the
/// other `parse*` functions wrap. Use this to parse against a specific
/// [`LanguageVersion`] (e.g. an `.fsproj` `<LangVersion>` pin).
pub fn parse_with_options(source: &str, opts: ParseOptions<'_>) -> Parse {
    parse_inner(source, opts.symbols, opts.file_kind, opts.lang)
}

/// The two readings of an implementation file or script, from
/// [`readings`].
#[doc(hidden)]
pub struct Readings {
    /// Today's parse, which [`parse_with_options`] returns.
    pub recovering: Parse,
    /// The accepting reading's parse, when it is clean: it read the whole
    /// file with no production error, no lexer or directive error, no FS0058
    /// error, nothing FCS's nested-declaration check objects to at any
    /// version, and within the depth and height limits.
    pub accepting: Option<Parse>,
    /// Whether the accepting reading is wanted: the recovering one has a
    /// production error, and either refused a definition for want of a
    /// separator or reached a decision the lex filter's two layouts take
    /// differently.
    pub wanted: bool,
}

impl Readings {
    /// The accepting reading's parse when it wins: it is clean, and it was
    /// wanted. A file today's reading parses cleanly never wants it.
    pub fn win(&self) -> Option<&Parse> {
        self.accepting.as_ref().filter(|_| self.wanted)
    }
}

/// Both readings of the implementation file or script `source` at `lang`,
/// with no preprocessor symbols: today's ([`Reading::Recovering`]) and the
/// accepting one ([`Reading::Accepting`]), which reads by FCS's rules for a
/// definition after a definition (#557) and is graded against FCS. Nothing in
/// the product calls it.
#[doc(hidden)]
pub fn readings(source: &str, lang: LanguageVersion) -> Readings {
    #[cfg(feature = "accessor-trace")]
    return crate::syntax::accessor_trace::outside_audit(|| readings_of(source, lang));
    #[cfg(not(feature = "accessor-trace"))]
    readings_of(source, lang)
}

/// [`readings`]' work.
fn readings_of(source: &str, lang: LanguageVersion) -> Readings {
    let symbols = HashSet::new();
    let read = |reading| {
        let Lexed { raw_tokens, found } = lex_source(source, &symbols, lang);
        let outcome = read_tokens(
            source,
            raw_tokens,
            FileKind::Impl,
            lang,
            TREE_HEIGHT_STOP,
            reading,
        );
        (found, outcome)
    };
    let (found, recovering) = read(Reading::Recovering);
    let wanted = !recovering.parser.errors.is_empty()
        && (recovering.parser.refused_unseparated_definition || recovering.layouts_differ);
    let recovering = assemble(source, lang, found, recovering);
    let (found, accepting) = read(Reading::Accepting);
    let clean = found.directive_errors.is_empty()
        && found.lexical.errors.is_empty()
        && accepting.parser.errors.is_empty()
        && !accepting.parser.depth_limit_hit
        && !accepting.invalid_decl_in_type_defn
        && accepting
            .offside_diagnostics
            .iter()
            .all(|d| d.severity != OffsideSeverity::Error);
    Readings {
        recovering,
        accepting: clean.then(|| assemble(source, lang, found, accepting)),
        wanted,
    }
}

/// Which rules a parse reads a file by.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Reading {
    /// Today's, which every parse uses: the lex filter's
    /// [`Layout::Recovering`], and a declaration loop that refuses a
    /// declaration not after a separator or a directive.
    Recovering,
    /// FCS's for a definition after a definition (#557): the lex filter's
    /// [`Layout::Fcs`], and a declaration loop that lets a definition or a
    /// directive follow a definition or a directive at its body's top level
    /// with no separator (see [`decls::Boundary`]). Only [`readings`] uses it,
    /// and its tree counts only if it read the file without an error.
    Accepting,
}

/// Whether `source`'s tree and its [`DiagnosticClass::Recovery`] errors
/// are the same at every [`LanguageVersion`], [`LanguageVersion::MIN`] to
/// [`LanguageVersion::MAX`]: [`diagnostics_are_invariant_over`] the whole
/// ladder.
pub fn diagnostics_are_version_invariant(
    source: &str,
    symbols: &HashSet<String>,
    file_kind: FileKind,
) -> bool {
    diagnostics_are_invariant_over(
        source,
        symbols,
        file_kind,
        LanguageVersion::MIN..=LanguageVersion::MAX,
    )
}

/// Whether `source`'s tree and its [`DiagnosticClass::Recovery`] errors
/// are the same at every [`LanguageVersion`] in `versions`: whether a parse at
/// a guessed version in the range reads, legality gates aside, as a parse at
/// the real one would, wherever in the range the real one lies. A caller asks
/// it of the versions the compiler that checks the file may check at
/// (`borzoi_sema::SyntaxRecovery::of_guessed_version`): the whole ladder
/// ([`diagnostics_are_version_invariant`]) unless that compiler is known to
/// refuse every version below some floor.
///
/// The [`Legality`](DiagnosticClass::Legality) diagnostics are left out
/// because they are the one version-dependent output that cannot change what a
/// tree means: FCS builds the same tree on either side of such a gate. A
/// consumer that trusts a tree on the strength of its diagnostics reads only
/// the `Recovery` ones (`borzoi_sema::SyntaxRecovery`), so a guess on the
/// wrong side of a legality gate changes nothing it reads, and a file using a
/// newer construct faithfully gated at an older version stays invariant.
///
/// Warnings are left out too, and that consumer does not read them. Which
/// warnings a parse reports depends on the file's `#nowarn` / `#warnon`
/// scopes, which turn on two thresholds acting in opposite directions (9.0
/// reads an `FS`-prefixed number, so a scope can open; 10.0 honours a
/// `#warnon` in a nested module, so it can close), so a warning can be shown
/// at both ends of a range and hidden between them. No scope hides an error.
///
/// Deliberately a *function of the source* rather than a field on [`Parse`]:
/// answering it costs extra parses, and a field would charge every parse in
/// the workspace for a verdict almost none of them read.
///
/// Decided by **re-parsing at both ends of the range and comparing the
/// output**, deliberately rather than by asking each version-gated producer
/// whether it fired. Two review rounds each found a producer such an
/// enumeration had missed — a gate whose diagnostic is *suppressed* at the
/// parsed version emits nothing for the run to notice, and a depth-limited
/// parse collapses its errors to one whose span still moves — and an
/// enumeration that has to be complete to be sound is the wrong shape for a
/// claim consumers read as proof. Comparing outputs cannot miss a producer,
/// because it never names one.
///
/// Two points suffice for the errors because every version gate is a
/// monotone threshold: a feature becomes available at some version and stays
/// available. That is an argument rather than a mechanism, so it is checked by
/// a property over every version of every range from a numbered version up to
/// [`LanguageVersion::MAX`]
/// (`shape_sensitivity::unset_diagnostics_flag_proves_version_invariance`).
/// The tree needs no such argument: an unflagged
/// [`Parse::shape_depends_on_language_version`] proves it the same at every
/// version, and a flagged one is compared at the two ends and at the
/// [`LanguageVersion::SHAPE_REPRESENTATIVES`] of every band strictly between
/// theirs, whose diagnostics are compared too.
///
/// Costs two extra parses (three for a flagged source whose range meets three
/// bands), so a caller that does
/// not need the verdict should not ask: it is worth paying only where a
/// commitment rests on the diagnostics being the real build's, and the version
/// is a guess.
///
/// Every parse runs under [`catch_unwind`](std::panic::catch_unwind), and a
/// panic reads as version-*dependent*. The parser is not expected to panic —
/// `parser_panic_sweep` enumerates adversarial token soup at every version and
/// asserts it does not — but this function parses at versions the caller
/// never asked for, so a *future* invariant guard that fires only at one of
/// them would cost the caller a verdict it never requested. Containing it here
/// rather than at the call site is what makes the containment hold for every
/// caller: the LSP wraps its own parses (`borzoi::cst_panic_safe`), but
/// `borzoi_sema::SyntaxRecovery::of_guessed_version` calls straight in. A panic
/// is also exactly the reading this returns `false` for on its merits — it
/// proves nothing about the other versions, so the caller must retain no
/// diagnostics.
pub fn diagnostics_are_invariant_over(
    source: &str,
    symbols: &HashSet<String>,
    file_kind: FileKind,
    versions: RangeInclusive<LanguageVersion>,
) -> bool {
    let at = |lang| {
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            parse_inner(source, symbols, file_kind, lang)
        }))
        .ok()
    };
    let (Some(lo), Some(hi)) = (at(*versions.start()), at(*versions.end())) else {
        return false;
    };
    if !same_recovery_errors(&lo, &hi) {
        return false;
    }
    if !lo.shape_depends_on_language_version && !hi.shape_depends_on_language_version {
        return true;
    }
    // Bands are contiguous runs of versions, ascending as their
    // representatives do, so the bands strictly between the ends' are those
    // whose representative lies strictly between theirs.
    let [lo_band, hi_band] = [lo.lang, hi.lang].map(LanguageVersion::shape_representative);
    lo.root.structurally_eq(&hi.root)
        && LanguageVersion::SHAPE_REPRESENTATIVES
            .into_iter()
            .filter(|&band| lo_band < band && band < hi_band)
            .all(|lang| {
                at(lang).is_some_and(|mid| {
                    same_recovery_errors(&mid, &hi) && mid.root.structurally_eq(&hi.root)
                })
            })
}

/// Whether two parses report the same [`DiagnosticClass::Recovery`] errors.
fn same_recovery_errors(a: &Parse, b: &Parse) -> bool {
    a.recovery_errors().eq(b.recovery_errors())
}

/// Every context the lex filter pushes over the token stream a parse of
/// `source` under `symbols` and `lang` consumes (see
/// [`crate::lexfilter::context_pushes`]).
pub fn context_pushes(
    source: &str,
    symbols: &HashSet<String>,
    lang: LanguageVersion,
) -> Vec<ContextPush> {
    let lexed = lex_full_trivia_at(source, symbols, lang);
    crate::lexfilter::context_pushes(&lexed.tokens, lang)
}

fn parse_inner(
    source: &str,
    symbols: &HashSet<String>,
    file_kind: FileKind,
    lang: LanguageVersion,
) -> Parse {
    parse_inner_stopping_at(source, symbols, file_kind, lang, TREE_HEIGHT_STOP)
}

/// [`parse_inner`] with the tree height at which the parse first tries
/// stopping given explicitly. A low stop makes the depth limit latch early, at
/// whichever safe point comes first, which is how the parser's own tests reach
/// every production's handling of a latch.
///
/// The parse runs outside any `accessor_trace::audit`: a walk under audit
/// that parses must earn nothing from the views `view-reference` checks the
/// tree with, nor be charged for the accessors the parse's own scans call.
fn parse_inner_stopping_at(
    source: &str,
    symbols: &HashSet<String>,
    file_kind: FileKind,
    lang: LanguageVersion,
    initial_stop: usize,
) -> Parse {
    #[cfg(feature = "accessor-trace")]
    return crate::syntax::accessor_trace::outside_audit(|| {
        parse_tree(source, symbols, file_kind, lang, initial_stop)
    });
    #[cfg(not(feature = "accessor-trace"))]
    parse_tree(source, symbols, file_kind, lang, initial_stop)
}

/// [`parse_inner_stopping_at`]'s work, in three steps: lex the source once
/// ([`lex_source`]), read its tokens ([`read_tokens`]: the lex filter, the
/// sign fold and the parser), and assemble the [`Parse`] from the two
/// ([`assemble`]).
fn parse_tree(
    source: &str,
    symbols: &HashSet<String>,
    file_kind: FileKind,
    lang: LanguageVersion,
    initial_stop: usize,
) -> Parse {
    let Lexed { raw_tokens, found } = lex_source(source, symbols, lang);
    let reading = read_tokens(
        source,
        raw_tokens,
        file_kind,
        lang,
        initial_stop,
        Reading::Recovering,
    );
    assemble(source, lang, found, reading)
}

/// A source lexed once: its token table, and what the lexer and the
/// preprocessor found in it. [`read_tokens`] takes the table by value, so a
/// second reading of one lex reads a clone of it, at the `lang` the source
/// was lexed at (the lexer itself depends on the version).
struct Lexed<'src> {
    raw_tokens: RawTokens<'src>,
    found: LexFindings,
}

/// What lexing a source found, apart from its token table: the diagnostics
/// of the lexer and the preprocessor, and the spans later checks read off the
/// table.
struct LexFindings {
    /// The preprocessor errors that are not stream entries.
    directive_errors: Vec<ParseError>,
    /// The `#elif` directives FCS feature-checks.
    elif_directives: Vec<Range<usize>>,
    preprocessor: Preprocessed,
    /// [`lexical_diagnostics`]' errors and warnings.
    lexical: LexicalDiagnostics,
    /// Whether an extended interpolated string's opener (`$$"""`) makes the
    /// table depend on the language version.
    extended_openers_present: bool,
    extended_interpolation_errors: Vec<ParseDiagnostic>,
    /// The `#nowarn` / `#warnon` directives.
    warn_directive_spans: Vec<Range<usize>>,
    /// Every glued `(*)` the lexer read.
    #[cfg(feature = "walk-reference")]
    glued_stars: Vec<Range<usize>>,
}

/// The first step of [`parse_tree`]: lex `source` and collect the lexer's
/// and the directives' errors.
fn lex_source<'src>(
    source: &'src str,
    symbols: &HashSet<String>,
    lang: LanguageVersion,
) -> Lexed<'src> {
    // Non-`Lex` preprocessor errors — malformed directive lines (`#if *FOO*`),
    // orphan `#else`/`#elif`/`#endif`, bad chains, and `#if` unclosed at EOF —
    // are dropped from the raw stream but re-attached to `Parse::errors` by
    // [`assemble`].
    // Dropping them from the raw stream is load-bearing: their bytes are already
    // covered by the directive's trivia token (so keeping them would double-count
    // in the lossless drain), and a raw `Err` acts as a phantom stopper in the
    // productions' raw lookahead (which treats any `Err` as a hard stop).
    // Surfacing them in the error list mirrors FCS, which treats a malformed
    // directive as a compile error. The LSP's parser-diagnostics producer dedups
    // these against its lexer producer by `PreprocError::reporting_span`, so the
    // user still sees one squiggle, not two. Active lex failures
    // (`PreprocError::Lex`) are kept in the raw stream — they are genuine breaks
    // that surface as ERROR nodes.
    let lexed = lex_full_trivia_at(source, symbols, lang);
    let directive_errors: Vec<ParseError> = lexed
        .preproc_errors
        .iter()
        .map(|(e, span)| ParseError {
            message: e.diagnostic_message(),
            span: e.reporting_span(span.clone()),
        })
        .collect();
    // Every `#elif` directive FCS feature-checks (all branches/depths,
    // separator required); `langversion_diagnostics` turns them into errors
    // when `lang` predates 11.0.
    let elif_directives = lexed.elif_directives;
    let preprocessor = lexed.preprocessed;
    let raw_tokens = lexed.tokens;
    let extended_openers = extended_interpolation_openers(source, &raw_tokens);
    let extended_interpolation_errors = extended_interpolation_diagnostics(&extended_openers, lang);

    // Lexer-level diagnostics, scanned off the raw table before the parser
    // consumes it. [`assemble`] merges the errors into the parse's (and sorts
    // them into source order alongside the directive and production errors);
    // the reserved-identifier warnings leave `ParseHadErrors` false, so they
    // never affect the parse-error parity the differential harness checks.
    let lexical = lexical_diagnostics(source, &raw_tokens);

    // The `#nowarn` / `#warnon` directives, read off the raw table's kind
    // column: the tree emits each raw entry as one token, so these are the
    // tree's `WARN_DIRECTIVE` tokens, found without materialising a red node
    // per element of the file.
    let warn_directive_spans: Vec<Range<usize>> = (0..raw_tokens.len())
        .filter(|&i| raw_tokens.kind(i) == RawKind::WarnDirective)
        .map(|i| raw_tokens.span(i))
        .collect();

    // Every glued `(*)` the lexer read, for [`assemble`]'s check that the
    // tree's glued spelling is exactly these.
    #[cfg(feature = "walk-reference")]
    let glued_stars: Vec<Range<usize>> = (0..raw_tokens.len())
        .filter(|&i| raw_tokens.kind(i) == RawKind::Lexed(TokenKind::LParenStarRParen))
        .map(|i| raw_tokens.span(i))
        .collect();

    Lexed {
        raw_tokens,
        found: LexFindings {
            directive_errors,
            elif_directives,
            preprocessor,
            lexical,
            extended_openers_present: !extended_openers.is_empty(),
            extended_interpolation_errors,
            warn_directive_spans,
            #[cfg(feature = "walk-reference")]
            glued_stars,
        },
    }
}

/// One reading of a lexed source: the parser that read it, and what the lex
/// filter reported on the way.
struct ReadOutcome<'src> {
    parser: Parser<'src>,
    /// The lex filter's offside / indentation diagnostics (FS0058).
    offside_diagnostics: Vec<OffsideDiagnostic>,
    /// The lex filter's language-version gates, at the ranges FCS reports.
    filter_gates: Vec<ParseDiagnostic>,
    /// [`crate::lexfilter::FilterRun::shape_depends_on_language_version`].
    shape_depends_on_language_version: bool,
    /// [`crate::lexfilter::FilterRun::layouts_differ`].
    layouts_differ: bool,
    /// [`crate::lexfilter::FilterRun::invalid_decl_in_type_defn`].
    invalid_decl_in_type_defn: bool,
}

/// The second step of [`parse_tree`]: read `raw_tokens` through the lex
/// filter, the sign fold and the parser, by the rules of `reading`.
fn read_tokens<'src>(
    source: &'src str,
    raw_tokens: RawTokens<'src>,
    file_kind: FileKind,
    lang: LanguageVersion,
    initial_stop: usize,
    reading: Reading,
) -> ReadOutcome<'src> {
    // The active-branch real tokens are the substream LexFilter and the
    // productions consume. Directive / inactive-code trivia are not active
    // code, so they are dropped here; the parser still emits them from
    // `raw_tokens` for losslessness.
    let layout = match reading {
        Reading::Recovering => Layout::Recovering,
        Reading::Accepting => Layout::Fcs,
    };
    let filter_run = filter_collect_as(&raw_tokens, lang, layout);
    let mut filtered_tokens = filter_run.tokens;
    let offside_diagnostics: Vec<OffsideDiagnostic> = filter_run.diagnostics;
    // Fold an adjacent `+`/`-` into the following numeric literal, mirroring
    // FCS's token-layer sign fold (`LexFilter.fs:2694`). Done before the
    // parser runs so a signed literal is a single token in both expression
    // and pattern position. See `sign_fold`.
    let folded = sign_fold::fold_adjacent_signs(&raw_tokens, &mut filtered_tokens);
    // A lex-filter gate reports at FCS's lexbuf lexeme, which for a token the
    // filter handed over is that token's range; FCS folds a sign into a
    // literal before handing it over, so a literal the fold merged reports
    // with its sign.
    let filter_gates: Vec<ParseDiagnostic> = filter_run
        .gates
        .into_iter()
        .map(|(feature, span)| {
            let span = folded
                .binary_search_by_key(&span.end, |merged| merged.end)
                .ok()
                .map(|i| folded[i].clone())
                .filter(|merged| merged.start < span.start)
                .unwrap_or(span);
            ParseDiagnostic::gate(feature, feature.not_available_message(lang), span)
        })
        .collect();

    let mut parser = Parser::new(source, raw_tokens, filtered_tokens);
    parser.tree_height_stop = initial_stop;
    parser.reading = reading;
    // The parse stops once the tree would reach `tree_height_stop`, but that
    // measure can only count the ancestors already open, and only at a safe
    // point: a production that wraps finished children under a node it opens
    // afterwards (`start_node_at`, as a nested module does around its body)
    // adds levels the parse never saw coming, and a loop that grows the tree
    // without reaching a safe point is not stopped at all. So the finished
    // height is checked here, and an over-tall parse is redone once, stopping
    // lower by the excess. If that is still too tall, the file is given up
    // whole: a root holding the source as one `ERROR` token, with the depth
    // diagnostic. At most two parses, then; on real input never more than one.
    for round in 0.. {
        match file_kind {
            FileKind::Impl => parser.parse_impl_file(),
            FileKind::Sig => parser.parse_sig_file(),
        }
        let height = parser.builder.height_if_closed_now();
        if height <= MAX_TREE_HEIGHT {
            break;
        }
        if round == 0 {
            let stop = parser
                .tree_height_stop
                .saturating_sub(height - MAX_TREE_HEIGHT);
            parser = parser.restart(stop);
        } else {
            parser = parser.restart(0);
            parser.give_up_whole(file_kind);
            break;
        }
    }
    ReadOutcome {
        parser,
        offside_diagnostics,
        filter_gates,
        shape_depends_on_language_version: filter_run.shape_depends_on_language_version,
        layouts_differ: filter_run.layouts_differ,
        invalid_decl_in_type_defn: filter_run.invalid_decl_in_type_defn,
    }
}

/// The third step of [`parse_tree`]: the [`Parse`] of `source` from what
/// lexing found and what the reading built.
fn assemble(
    source: &str,
    lang: LanguageVersion,
    found: LexFindings,
    reading: ReadOutcome<'_>,
) -> Parse {
    let LexFindings {
        directive_errors,
        elif_directives,
        preprocessor,
        lexical,
        extended_openers_present,
        extended_interpolation_errors,
        warn_directive_spans,
        #[cfg(feature = "walk-reference")]
        glued_stars,
    } = found;
    let ReadOutcome {
        parser,
        offside_diagnostics,
        filter_gates,
        shape_depends_on_language_version,
        layouts_differ: _,
        invalid_decl_in_type_defn: _,
    } = reading;
    let shape_depends_on_language_version =
        shape_depends_on_language_version || extended_openers_present;
    // Language-version legality gate. The version never threads into the
    // preprocessor — the driver records the gated `#elif` spans, and we turn
    // them into diagnostics here — so the tree shape is identical regardless of
    // `lang`. Mirrors FCS, which gates `#elif` with `CheckLanguageFeatureAndRecover`:
    // it reports the feature error and recovers, leaving the parse unchanged.
    let langversion_errors = langversion_diagnostics(&elif_directives, lang);
    // If the depth guard fired (the recursion bound or the tree-height bound),
    // the parse stopped at the breach and drained the rest of the input to EOF;
    // the unwinding productions emitted a cascade of "expected closer" errors
    // against that EOF. Collapse the whole diagnostic set to the single depth
    // error — the file is pathologically nested and already an error; one
    // characterised diagnostic is the useful signal. (The tree stays lossless
    // regardless.)
    if parser.depth_limit_hit {
        let span = parser.depth_limit_span.clone().unwrap_or(0..source.len());
        let root = parser.builder.finish();
        // The depth error stands in for the whole recovered tree.
        #[cfg(feature = "view-reference")]
        assert_views_agree_with_the_tree(&root, source, false);
        return Parse {
            root,
            errors: vec![
                ParseError {
                    message: "nesting is too deep; parsing stopped here".to_string(),
                    span,
                }
                .recovery(),
            ],
            warnings: Vec::new(),
            lang,
            shape_depends_on_language_version,
            preprocessor,
        };
    }
    // Build the root now: the feature gates below walk it for constructs a
    // language feature introduced after `lang`.
    let root = parser.builder.finish();
    #[cfg(feature = "walk-reference")]
    assert_glued_stars_are_the_lexer_s(&root, &glued_stars);
    let gates = feature_gates::feature_gate_diagnostics(&root, lang);
    // Merge the directive errors (collected in source order by
    // [`lex_source`]), the FS1161
    // tab errors (scanned off the whitespace trivia), the `#elif` trivia gate,
    // the feature gates, the lex-filter's and the lexer's gates and the
    // `#nowarn` diagnostics with the productions' errors (emitted in parse
    // order), then re-sort by span start so the final list reads in source
    // order regardless of which producer found each problem. The gates class
    // their diagnostics; every other producer finds recovery diagnostics.
    let mut errors: Vec<ParseDiagnostic> = parser
        .errors
        .into_iter()
        .chain(directive_errors)
        .map(ParseError::recovery)
        .collect();
    errors.extend(lexical.errors);
    errors.extend(langversion_errors);
    errors.extend(gates);
    errors.extend(filter_gates);
    errors.extend(extended_interpolation_errors);
    let (warn_errors, warn_warnings, warn_scopes) =
        warn_directives::warn_directive_diagnostics(&root, source, &warn_directive_spans, lang);
    errors.extend(warn_errors);
    // Warnings come from the productions, the lexical scans, the warn
    // directives and the lex-filter's offside diagnostics.
    let mut warnings: Vec<ParseWarning> = parser.warnings;
    warnings.extend(lexical.warnings);
    warnings.extend(warn_warnings);
    // The lex-filter's offside / indentation diagnostics (FS0058), split by the
    // severity it resolved from `lang`.
    for diag in offside_diagnostics {
        let err = ParseError {
            message: diag.message,
            span: diag.span,
        };
        match diag.severity {
            OffsideSeverity::Error => errors.push(err.recovery()),
            OffsideSeverity::Warning => warnings.push(ParseWarning {
                number: FcsWarning::Offside,
                error: err,
            }),
        }
    }
    let mut warnings = warn_scopes.shown(warnings);
    let span_order = |a: &ParseDiagnostic, b: &ParseDiagnostic| {
        a.span
            .start
            .cmp(&b.span.start)
            .then(a.span.end.cmp(&b.span.end))
    };
    errors.sort_by(&span_order);
    warnings.sort_by(&span_order);
    #[cfg(feature = "view-reference")]
    assert_views_agree_with_the_tree(
        &root,
        source,
        errors.iter().all(|e| e.class != DiagnosticClass::Recovery),
    );
    Parse {
        root,
        errors,
        warnings,
        lang,
        shape_depends_on_language_version,
        preprocessor,
    }
}

/// Language-version legality diagnostics: report each construct not available
/// at `lang`. Never alters the tree (the spans come from a side-channel the
/// driver records), mirroring FCS's `CheckLanguageFeatureAndRecover`, which
/// reports the feature error and then parses the construct anyway.
///
/// The gated construct is `#elif` ([`LanguageFeature::PreprocessorElif`], F#
/// 11.0): `elif_directives` holds the span of every `#elif` FCS feature-checks —
/// separator required, dead arms and nested branches included — so this is a
/// faithful map of FCS's three check sites, not an approximation. The
/// tree-walk gates are `feature_gates`.
fn langversion_diagnostics(
    elif_directives: &[Range<usize>],
    lang: LanguageVersion,
) -> Vec<ParseDiagnostic> {
    let feature = LanguageFeature::PreprocessorElif;
    if lang.supports(feature) {
        return Vec::new();
    }
    elif_directives
        .iter()
        .map(|span| {
            ParseDiagnostic::gate(feature, feature.not_available_message(lang), span.clone())
        })
        .collect()
}

/// [`fcs_ident_range`](crate::syntax::fcs_ident_range) widens exactly the `*`
/// of a glued `(*)` the lexer read, as it claims: adjacency in the tree is the
/// only record of the glued spelling. Both directions: every `*` it widens sits
/// where the lexer read the glued token, and every glued token the parser
/// spelled as a parenthesised name (an `LPAREN_TOK` at its start) is widened.
/// A glued token recovery emitted some other way names nothing, so it must not
/// leave an `IDENT_TOK` inside its span.
#[cfg(feature = "walk-reference")]
fn assert_glued_stars_are_the_lexer_s(root: &SyntaxNode, glued_stars: &[Range<usize>]) {
    use crate::syntax::{SyntaxElement, TextRange, fcs_ident_range};
    let widened: Vec<Range<usize>> = root
        .descendants_with_tokens()
        .filter_map(SyntaxElement::into_token)
        .filter_map(|t| {
            let fcs = fcs_ident_range(&t);
            (fcs != t.text_range()).then(|| usize::from(fcs.start())..usize::from(fcs.end()))
        })
        .collect();
    for span in &widened {
        assert!(
            glued_stars.contains(span),
            "the `*` at {span:?} is widened over parentheses the lexer did not glue"
        );
    }
    for span in glued_stars {
        if widened.contains(span) {
            continue;
        }
        let range = TextRange::new(
            u32::try_from(span.start).expect("offset").into(),
            u32::try_from(span.end).expect("offset").into(),
        );
        let inside: Vec<_> = root
            .descendants_with_tokens()
            .filter_map(SyntaxElement::into_token)
            .filter(|t| range.contains_range(t.text_range()))
            .map(|t| t.kind())
            .collect();
        assert!(
            !inside.contains(&SyntaxKind::LPAREN_TOK) && !inside.contains(&SyntaxKind::IDENT_TOK),
            "the glued `(*)` at {span:?} is spelled {inside:?}, which is not widened"
        );
    }
}

/// The exhaustive child views (`tools/astgen/src/views.rs`) agree with the
/// tree and with their table. A node has a view exactly when the table lists
/// its kind. A viewed node's `view()` yields exactly its non-trivia children,
/// in order, each in the variant the table names for it (by kind, and as a
/// node or a token), when every child is one its view declares; and refuses
/// the first one that is not. And when the parse recovered from nothing
/// (`clean`), no viewed node holds an undeclared child, so the table covers
/// what the parser emits.
#[cfg(feature = "view-reference")]
fn assert_views_agree_with_the_tree(root: &SyntaxNode, source: &str, clean: bool) {
    use crate::syntax::{NodeOrToken, SyntaxElement, VIEWED, view_of};
    let at = |range: crate::syntax::TextRange| {
        let (start, end) = (usize::from(range.start()), usize::from(range.end()));
        format!("{start}..{end} ({:?})", &source[start..end])
    };
    for node in root.descendants() {
        let declared = VIEWED
            .iter()
            .find(|(kind, _)| *kind == node.kind())
            .map(|(_, declared)| *declared);
        let verdict = view_of(&node);
        let (declared, verdict) = match (declared, verdict) {
            (None, None) => continue,
            (Some(declared), Some(verdict)) => (declared, verdict),
            (declared, verdict) => panic!(
                "the `{:?}` at {}: the table lists its kind: {}, but a view reads it: {}",
                node.kind(),
                at(node.text_range()),
                declared.is_some(),
                verdict.is_some(),
            ),
        };
        let tag_of = |el: &SyntaxElement| {
            let is_token = matches!(el, NodeOrToken::Token(_));
            declared
                .iter()
                .find(|(kind, token, _)| *kind == el.kind() && *token == is_token)
                .map(|(_, _, tag)| *tag)
        };
        let children: Vec<SyntaxElement> = node
            .children_with_tokens()
            .filter(|el| !el.kind().is_trivia())
            .collect();
        let undeclared = children.iter().find(|el| tag_of(el).is_none());
        let agrees = match (&verdict, undeclared) {
            (Ok(yielded), None) => {
                let expected: Vec<(SyntaxElement, &str)> = children
                    .iter()
                    .map(|el| (el.clone(), tag_of(el).expect("declared")))
                    .collect();
                *yielded == expected
            }
            (Err(refused), Some(el)) => {
                refused.parent == node.kind()
                    && refused.kind == el.kind()
                    && refused.is_token == matches!(el, NodeOrToken::Token(_))
                    && refused.range == el.text_range()
            }
            (Ok(_), Some(_)) | (Err(_), None) => false,
        };
        assert!(
            agrees,
            "the `{:?}` at {}: its view says {verdict:?}, but its children are {:?} and the \
             first its view does not declare is {:?}",
            node.kind(),
            at(node.text_range()),
            children
                .iter()
                .map(|el| (el.kind(), tag_of(el)))
                .collect::<Vec<_>>(),
            undeclared,
        );
        if clean && let Some(el) = undeclared {
            panic!(
                "a parse that recovered from nothing holds a `{:?}` {} at {} under the \
                 `{:?}` at {}, which its view does not declare: declare it in \
                 `tools/astgen/src/views.rs` and regenerate",
                el.kind(),
                if matches!(el, NodeOrToken::Token(_)) {
                    "token"
                } else {
                    "node"
                },
                at(el.text_range()),
                node.kind(),
                at(node.text_range()),
            );
        }
    }
}

/// The span of every `$$"""` opener among `raw_tokens` (two `$` or more), in
/// source order, whichever way the lexer read it
/// ([`LanguageFeature::ExtendedStringInterpolation`]).
fn extended_interpolation_openers(source: &str, raw_tokens: &RawTokens<'_>) -> Vec<Range<usize>> {
    (0..raw_tokens.len())
        .filter(|&i| {
            matches!(
                raw_tokens.kind(i),
                RawKind::Lexed(
                    TokenKind::InterpExtendedBegin
                        | TokenKind::InterpExtendedBeginEnd
                        | TokenKind::InterpTripleBegin
                        | TokenKind::InterpTripleBeginEnd
                ) | RawKind::UnterminatedString
            )
        })
        .map(|i| raw_tokens.span(i))
        .filter(|span| {
            let text = &source.as_bytes()[span.clone()];
            let dollars = text.iter().take_while(|&&b| b == b'$').count();
            dollars >= 2 && text[dollars..].starts_with(b"\"\"\"")
        })
        .collect()
}

/// FCS's FS1251 (`lexExtendedStringInterpolationNotSupported`) on each
/// `$$"""` opener below [`LanguageFeature::ExtendedStringInterpolation`],
/// where its lexer reads the opener as a `$"""` one (`lex.fsl`): at the
/// lexeme, which runs to the string's first fill or its end, the token the
/// lexer then produced.
fn extended_interpolation_diagnostics(
    openers: &[Range<usize>],
    lang: LanguageVersion,
) -> Vec<ParseDiagnostic> {
    let feature = LanguageFeature::ExtendedStringInterpolation;
    if lang.supports(feature) {
        return Vec::new();
    }
    openers
        .iter()
        .map(|span| {
            ParseDiagnostic::gate(
                feature,
                "Extended string interpolation is not supported in this version of F#.".to_string(),
                span.clone(),
            )
        })
        .collect()
}

/// The lexer-level diagnostics a parse reports beside its tree: see
/// [`lexical_diagnostics`].
#[derive(Debug)]
pub struct LexicalDiagnostics {
    /// The errors, each a [`DiagnosticClass::Recovery`] diagnostic.
    pub(crate) errors: Vec<ParseDiagnostic>,
    /// The warnings, before the file's warn scopes hide any.
    pub(crate) warnings: Vec<ParseWarning>,
}

/// The lexer-level diagnostics a parse reports beside its tree, scanned off
/// the raw table: the FS1161 tab errors (`tab_diagnostics`), the FS1141
/// suffixed-identifier errors (`ident_suffix_diagnostics`), the errors over
/// FCS's offside-token words (`offside_keyword_diagnostics`), the FS3563
/// errors over a lone `~` (`lone_tilde_diagnostics`), the
/// operator-character errors (`operator_char_diagnostics`), the FS3909
/// misplaced-`#:` errors (`colon_directive_diagnostics`) and the FS1156
/// malformed numeric literals (`malformed_numeric_diagnostics`), and the FS0046
/// reserved-identifier warnings (`reserved_ident_diagnostics`).
pub fn lexical_diagnostics(source: &str, raw_tokens: &RawTokens<'_>) -> LexicalDiagnostics {
    let errors = [
        tab_diagnostics(source, raw_tokens),
        ident_suffix_diagnostics(raw_tokens),
        offside_keyword_diagnostics(raw_tokens),
        lone_tilde_diagnostics(raw_tokens),
        operator_char_diagnostics(raw_tokens),
        colon_directive_diagnostics(source, raw_tokens),
        malformed_numeric_diagnostics(raw_tokens),
    ]
    .into_iter()
    .flatten()
    .map(ParseError::recovery)
    .collect();
    let warnings = reserved_ident_diagnostics(raw_tokens)
        .into_iter()
        .map(|error| ParseWarning {
            number: FcsWarning::ReservedIdentifier,
            error,
        })
        .collect();
    LexicalDiagnostics { errors, warnings }
}

/// FS1156 over each [`Token::MalformedNumeric`]: FCS's lexer reports it for
/// every `(int | xint | float) ident_char+` lexeme it reads (`lex.fsl`), at
/// the lexeme, wherever the parser then puts the token.
fn malformed_numeric_diagnostics(raw_tokens: &RawTokens<'_>) -> Vec<ParseError> {
    (0..raw_tokens.len())
        .filter(|&i| raw_tokens.kind(i) == RawKind::Lexed(TokenKind::MalformedNumeric))
        .map(|i| ParseError {
            message: "This is not a valid numeric literal. Valid numeric literals include 1, \
                      0x1, 0o1, 0b1, 1l (int/int32), 1u (uint/uint32), 1L (int64), 1UL \
                      (uint64), 1s (int16), 1us (uint16), 1y (int8/sbyte), 1uy (uint8/byte), \
                      1.0 (float/double), 1.0f (float32/single), 1.0m (decimal), 1I (bigint)."
                .to_string(),
            span: raw_tokens.span(i),
        })
        .collect()
}

/// FS3909: a `#:` line (a [`Token::Whitespace`], as FCS lexes it) that does not
/// start at column 0. FCS's `"#:" anystring` rule matches anywhere and reports
/// the error over the whole lexeme (`shouldStartLine`, `lex.fsl`). Column 0 is
/// a line start of [`LineStarts`](crate::tokens::LineStarts): after an LF (a
/// CRLF ends in one, a lone CR starts no line), or past a file-start BOM.
fn colon_directive_diagnostics(source: &str, raw_tokens: &RawTokens<'_>) -> Vec<ParseError> {
    let mut out = Vec::new();
    if !source.contains("#:") {
        return out;
    }
    let lines = crate::tokens::LineStarts::new(source);
    let mut cursor = lines.cursor();
    for i in 0..raw_tokens.len() {
        if raw_tokens.kind(i) != RawKind::Lexed(TokenKind::Whitespace)
            || !raw_tokens.text(i).starts_with("#:")
        {
            continue;
        }
        let span = raw_tokens.span(i);
        if cursor.advance_to(span.start).col != 0 {
            out.push(ParseError {
                message: "#: directives must start at the beginning of a line".to_string(),
                span,
            });
        }
    }
    out
}

/// FS1161 "TABs are not allowed in F# code". FCS's lexer splits whitespace
/// into `truewhite = [' ']` and `offwhite = ['\t']`; a maximal run of tabs
/// consumed by the main token rule (`offwhite+`, `lex.fsl:705`) is a
/// recoverable error — FCS reports it against the tab run's range, then treats
/// the run as ordinary whitespace, so the tree is unchanged. One diagnostic per
/// maximal `\t` run mirrors `offwhite+`'s maximal munch: `let x =\t\t1` is one
/// error spanning both tabs, and a tab flanked by spaces (`truewhite`) flags
/// only the tab.
///
/// We flag tabs in code-position [`Token::Whitespace`] only — the whole token
/// is `truewhite`/`offwhite`, so every tab in it is `offwhite+`. Tabs inside
/// comments, strings, and char literals are part of those tokens (never a
/// `Whitespace` token), and `#if`-eliminated regions arrive as
/// [`TriviaToken::InactiveCode`] (FCS lexes them under `skip`, no diagnostic) —
/// so both are skipped for free.
///
/// **Directive lines are deliberately not diagnosed.** Whether a tab on a
/// `#…` line is `offwhite+` (→ FS1161) or `anywhite` (swallowed) depends on the
/// exact directive rule FCS matched: `#if`/`#else`/`#elif`/`#endif` and
/// `#nowarn`/`#warnon` carry an `anywhite*` prefix (`lex.fsl:1010` &c., so even
/// a leading tab is swallowed); `#line`/bare-`# N` begin at `#` with no prefix
/// (`:757`, so a leading tab *is* flagged); `#light`/`#indent` match
/// `"#light" anywhite* newline` / `(… ) anywhite+ "on"|"off"` (`:999-1006`);
/// and there are invalid-directive recovery rules (`anywhite* "#if" ident_char+`
/// &c.). Reproducing that grammar faithfully would mean re-implementing FCS's
/// directive lexer for inputs — tabs around directives — that essentially never
/// occur in real code. This LSP doesn't model that grammar (`lexfilter/mod.rs`),
/// so we decline to diagnose tabs on any line whose first non-blank byte is `#`
/// ([`whitespace_on_directive_line`]) rather than approximate it case by case.
/// The trade is deliberate: false negatives on (pathological) directive-line
/// tabs, never a false positive. Ordinary code — the case that matters — is
/// unaffected, since a code line's first non-blank byte isn't `#`.
fn tab_diagnostics(source: &str, raw_tokens: &RawTokens<'_>) -> Vec<ParseError> {
    let bytes = source.as_bytes();
    let mut out = Vec::new();
    // Most sources hold no tab at all, and one pass over the bytes says so for
    // a fraction of what testing every whitespace token costs.
    if !bytes.contains(&b'\t') {
        return out;
    }
    for i in 0..raw_tokens.len() {
        let span = raw_tokens.span(i);
        // The directive-line test scans back to the start of the line, so it
        // runs only for whitespace that holds a tab; run for every whitespace
        // token, it would make a long line quadratic.
        // A `#:` line is a whitespace token whose text FCS's `anystring`
        // swallows, tabs and all.
        if raw_tokens.kind(i) != RawKind::Lexed(TokenKind::Whitespace)
            || !bytes[span.clone()].contains(&b'\t')
            || bytes[span.start] == b'#'
            || whitespace_on_directive_line(bytes, span.start)
        {
            continue;
        }
        let mut i = span.start;
        while i < span.end {
            if bytes[i] != b'\t' {
                i += 1;
                continue;
            }
            let run_start = i;
            while i < span.end && bytes[i] == b'\t' {
                i += 1;
            }
            out.push(ParseError {
                message: "TABs are not allowed in F# code".to_string(),
                span: run_start..i,
            });
        }
    }
    out
}

/// FS0046 reserved-identifier warnings: a lexer-level diagnostic scanned off the
/// active-code identifier tokens. F#'s ML-compatibility reserved words (`break`,
/// `sealed`, `tailcall`, … — see [`crate::lexer::RESERVED_IDENTS`]) lex as plain
/// identifiers, but FCS's `KeywordOrIdentifierToken` emits a *warning* for each
/// occurrence before handing the parser an `IDENT`. This mirrors that: one
/// warning per reserved word used as an identifier, at its exact span.
///
/// Only real active-code tokens (`TriviaToken::Lexed`) are scanned — inactive
/// (`#if`-eliminated) regions never lex to `Token::Ident`, and backtick-quoted
/// `` ``break`` `` lexes as `Token::QuotedIdent`, so neither draws a warning,
/// matching FCS.
///
/// The warning's span mirrors FCS's `LexemeRange`, which covers the *whole*
/// matched lexeme, and a glued `!` or `#` is part of the identifier lexeme
/// (`break!`, `break#`; see [`Token::Ident`]). So:
/// * `break#` does not warn. FCS's `ident '#'` rule looks up the full
///   `break#`, which is not reserved, so only FS1141 fires.
/// * `break!` warns over the whole `break!`. FCS's `ident '!'` rule looks up
///   the identifier without its `!`, so FS0046 fires (named `break`) beside
///   FS1141, over the rule's `LexemeRange`.
/// * A space breaks the composite: `break #` / `break !` warn over just `break`.
fn reserved_ident_diagnostics(raw_tokens: &RawTokens<'_>) -> Vec<ParseError> {
    let mut out = Vec::new();
    for i in 0..raw_tokens.len() {
        // The kind test comes first: it is all most tokens need.
        if raw_tokens.kind(i) != RawKind::Lexed(TokenKind::Ident) {
            continue;
        }
        let lexeme = raw_tokens.text(i);
        let looked_up = lexeme.strip_suffix('!').unwrap_or(lexeme);
        if crate::lexer::is_reserved_ident(looked_up) {
            out.push(ParseError {
                message: format!("The identifier '{looked_up}' is reserved for future use by F#"),
                span: raw_tokens.span(i),
            });
        }
    }
    out
}

/// FS1141 "Identifiers followed by '…' are reserved for future use": FCS's
/// `ident '!'` and `ident '#'` rules (`lex.fsl`) report it over the identifier
/// lexeme with its suffix, then hand the parser that lexeme as an identifier.
/// The lexer folds the suffix into [`Token::Ident`] as FCS does, and the
/// identifier regex's body holds neither character, so an identifier token
/// ending in one is exactly such a lexeme. `let!` and `use!`, FCS's `BINDER`,
/// and the other fixed `!` keywords are tokens of their own.
fn ident_suffix_diagnostics(raw_tokens: &RawTokens<'_>) -> Vec<ParseError> {
    let mut out = Vec::new();
    for i in 0..raw_tokens.len() {
        if raw_tokens.kind(i) != RawKind::Lexed(TokenKind::Ident) {
            continue;
        }
        if let Some(suffix) = raw_tokens
            .text(i)
            .chars()
            .next_back()
            .filter(|c| matches!(c, '!' | '#'))
        {
            out.push(ParseError {
                message: format!("Identifiers followed by '{suffix}' are reserved for future use"),
                span: raw_tokens.span(i),
            });
        }
    }
    out
}

/// An error over each of FCS's `__token_*` words ([`Token::OffsideKeyword`]),
/// which FCS lexes as the offside or grammar token it names. FCS's grammar
/// accepts a few uses (`() __token_OBLOCKSEP 1` is `(); 1` by `seps`); we
/// reject every use on purpose, a divergence `docs/fcs-divergences.md`
/// records, so each is reported here, whatever the productions recover to.
fn offside_keyword_diagnostics(raw_tokens: &RawTokens<'_>) -> Vec<ParseError> {
    (0..raw_tokens.len())
        .filter(|&i| raw_tokens.kind(i) == RawKind::Lexed(TokenKind::OffsideKeyword))
        .map(|i| ParseError {
            message: format!(
                "'{}' is the compiler's own offside token and cannot be used in source",
                raw_tokens.text(i)
            ),
            span: raw_tokens.span(i),
        })
        .collect()
}

/// FS3563 over each [`Token::Tilde`], a `~` that is a whole operator run:
/// FCS's lexer reads it as `RESERVED` and reports `lexInvalidIdentifier`
/// over it (`lex.fsl`'s `"~"`). The productions report what they report
/// beside it: FCS's parser does too (FS0010) wherever its grammar takes no
/// `RESERVED`, which is everywhere but an atomic expression.
fn lone_tilde_diagnostics(raw_tokens: &RawTokens<'_>) -> Vec<ParseError> {
    (0..raw_tokens.len())
        .filter(|&i| raw_tokens.kind(i) == RawKind::Lexed(TokenKind::Tilde))
        .map(|i| ParseError {
            message: "This is not a valid identifier".to_string(),
            span: raw_tokens.span(i),
        })
        .collect()
}

/// FCS's `checkExprOp` (`lex.fsl:110`): an operator lexeme containing `:` or
/// `$` is an error ("'…' is not permitted as a character in operator names"),
/// reported once per offending character over the whole lexeme. The
/// fixed-spelling tokens that legitimately carry those characters (`::`, `:=`,
/// `:>`, `:?>`, a bare `$`) never lex as [`Token::Op`], so every `Op` is subject
/// to the check — except that the `>`-headed rule (`checkExprGreaterColonOp`,
/// `lex.fsl:983`) checks only `$`. That rule applies when the first character
/// past the leading `ignored_op_char`s is `>`; a `$` among those leading
/// characters makes the lexeme an error regardless of which rule claims it.
fn operator_char_diagnostics(raw_tokens: &RawTokens<'_>) -> Vec<ParseError> {
    let mut out = Vec::new();
    for i in 0..raw_tokens.len() {
        if raw_tokens.kind(i) != RawKind::Lexed(TokenKind::Op) {
            continue;
        }
        let (op, span) = (raw_tokens.text(i), raw_tokens.span(i));
        let greater_headed = op.trim_start_matches(['.', '?']).starts_with('>');
        for c in [':', '$'] {
            if op.contains(c) && !(c == ':' && greater_headed) {
                out.push(ParseError {
                    message: format!(
                        "'{c}' is not permitted as a character in operator names and is \
                         reserved for future use"
                    ),
                    span: span.clone(),
                });
            }
        }
    }
    out
}

/// Is the whitespace token at `ws_start` on a `#…` directive line — i.e. is the
/// first non-blank byte of its line a `#`? Such lines (`#if`, `#light`, `#line`,
/// `#nowarn`, the invalid forms, …) are not diagnosed for tabs; see
/// [`tab_diagnostics`] for why. Covers both a directive's leading indent and any
/// whitespace within it, since both share the line's `#` first-non-blank byte.
fn whitespace_on_directive_line(bytes: &[u8], ws_start: usize) -> bool {
    let line_start = bytes[..ws_start]
        .iter()
        .rposition(|&b| b == b'\n')
        .map_or(0, |p| p + 1);
    let first_non_blank = bytes[line_start..]
        .iter()
        .position(|&b| !matches!(b, b' ' | b'\t'))
        .map(|off| line_start + off);
    first_non_blank.is_some_and(|i| bytes[i] == b'#')
}

/// Style of an enclosing interpolated string, tracked so the nested-interp
/// check ([`Parser::check_interp_nesting`]) can mirror FCS's FS3373/FS3374
/// rules (`dotnet/fsharp/src/Compiler/lex.fsl:600-699`). Verbatim interp
/// (`$@"…"`) isn't implemented in the lexer yet; when it lands it folds into
/// `SingleOrVerbatim`, since FCS treats single and verbatim identically for
/// this check.
#[derive(Clone, Copy, PartialEq, Eq)]
enum InterpStyle {
    SingleOrVerbatim,
    Triple,
}

struct Parser<'src> {
    source: &'src str,
    /// Raw lexer stream — includes trivia. Advanced in lockstep with
    /// `filtered` so trivia and filter-swallowed tokens reach the
    /// tree.
    raw_tokens: RawTokens<'src>,
    raw_pos: usize,
    /// Trivia-free token stream as seen by the productions, with the cursor
    /// that walks it. The cursor is monotonic — we only index, never pop.
    filtered: FilteredCursor<'src>,
    /// `block_depth_prefix[i]`: `OBLOCKBEGIN`s minus `OBLOCKEND`s among the
    /// filtered tokens `0..i` ([`Self::block_balance`]).
    block_depth_prefix: Vec<i32>,
    /// High-water mark of source bytes already emitted into the tree.
    /// Used to clamp filtered-token text starts so FCS-faithful *overlapping*
    /// splits — `RQuoteBarRBrace` becomes `RQUOTE=[s,e-2)` + `BAR_RBRACE=
    /// [s+1,e)` (LexFilter.fs:2757 `UseShiftedLocation(..., 1, 0)`) — don't
    /// double-count the shared byte and break `text(tree) == source`.
    raw_consumed_end: usize,
    builder: TreeBuilder,
    errors: Vec<ParseError>,
    /// Whether the binding [`Self::parse_binding_with_modifiers`] finished
    /// last owns the `OBLOCKEND` at the cursor: its RHS opened an offside
    /// block after the `=` and closed it cleanly ([`Self::rhs_closed_cleanly`]).
    /// A failed head, no block, or leftovers own none. A binding nested in
    /// another's RHS finishes first, so after a `let` group this is its last
    /// binding's.
    last_binding_owns_close: bool,
    /// Whether the RHS [`Self::parse_let_equals_rhs`] parsed last opened a
    /// block and its gatherer stopped exactly at that block's `BlockEnd`,
    /// with nothing left for the recovery drain.
    rhs_closed_cleanly: bool,
    /// How many of [`Self::errors`] report a construct FCS's grammar recovers
    /// in place ([`Self::push_in_place_recovery_error`]): an unfinished
    /// operator, a guardless `when`, a pattern path ending in a dot, an
    /// expression `let` with nothing between its bindings and its body. FCS's
    /// parser reduces the first three without entering an error state, so they
    /// leave a binding as clean as FCS's for what follows it. It does enter
    /// one for the `let`. Where the lex filter gave that `let` a block, FCS
    /// keeps it, its body and the declarations after it; elsewhere (`e, let x
    /// = 1⏎ x`) FCS drops it, and we keep it and read on as if it were clean.
    in_place_recoveries: usize,
    /// Warning-severity diagnostics (FCS `warning(...)` cases that leave
    /// `hadErrors` false). Kept separate from `errors` — see [`Parse`].
    warnings: Vec<ParseWarning>,
    /// Stack of enclosing interpolated-string styles, one entry per fill we
    /// are currently parsing inside. Empty at top level. Read by
    /// [`Self::check_interp_nesting`] to emit FS3373/FS3374 when an interp
    /// opener appears inside another interp's fill.
    interp_nest: Vec<InterpStyle>,
    /// Span of the head `new` keyword of the object-expression brace currently
    /// being classified by [`Parser::parse_obj_or_computation_brace`], or `None`
    /// outside one. Set (and saved/restored for nesting) by that handler around
    /// its base-call `parse_expr`; read by [`Parser::parse_new_expr`] to tell
    /// whether *its* `new` is that brace's head — so only the head `new` can be
    /// recognised as the bare `{ new T }` object expression (FCS's `objExpr`
    /// alt `NEW atomType`), never a nested or trailing argless `new` (which FCS
    /// rejects).
    obj_brace_base_new: Option<Range<usize>>,
    /// Set by [`Parser::parse_new_expr`] when the head `new` of the
    /// object-expression brace being classified is the bare no-argument form
    /// (`{ new T }`): no constructor parens, no `with`/interface block, and the
    /// brace closes directly after the type. Read (and saved/restored for
    /// nesting) by [`Parser::parse_obj_or_computation_brace`] to route the brace
    /// to the `OBJ_EXPR` arm. Distinct from the parenthesised `{ new T() }`,
    /// which keeps its argument and stays a computation expression.
    obj_brace_base_no_arg: bool,
    /// Current recursion depth across the mutually-recursive expression / type /
    /// pattern productions, maintained by [`Parser::with_depth`] /
    /// [`Parser::with_depth_bool`] around the recursion chokepoints. Bounds the
    /// hand-written recursive descent so deeply-nested input emits a recovery
    /// error instead of overflowing the stack (a stack overflow *aborts* the
    /// process — it does not unwind, so the LSP's `catch_unwind` parser wrapper
    /// could not recover from it). See [`MAX_PARSE_DEPTH`].
    depth: u32,
    /// Latched once [`MAX_PARSE_DEPTH`] is breached or the tree reaches
    /// [`TREE_HEIGHT_STOP`]. While set, every guarded
    /// entry is a no-op: the breach drained the remaining input to EOF (so the
    /// productions' token loops terminate), and the unwinding parse must not do
    /// further work or re-trigger.
    depth_limit_hit: bool,
    /// Span of the token where the depth limit was breached, for the single
    /// collapsed diagnostic [`parse_inner`] emits. `None` until a breach.
    depth_limit_span: Option<Range<usize>>,
    /// The tree height at which the parse stops: [`TREE_HEIGHT_STOP`], or lower
    /// on a parse [`parse_inner`] redoes because its tree came out taller than
    /// [`MAX_TREE_HEIGHT`].
    tree_height_stop: usize,
    /// The rules this parse reads by.
    reading: Reading,
    /// Whether the declaration loop refused a definition or a directive for
    /// want of a separator before it.
    refused_unseparated_definition: bool,
}

/// Maximum nesting depth of the recursive-descent productions (expression /
/// type / pattern), counted at the recursion chokepoints. Past this the parser
/// stops descending and records one recovery error.
///
/// Calibration: the worst construct (nested `if`/`then`/`else`, the most stack
/// per level) overflows an 8 MiB stack at roughly 2000–4000 levels in a debug
/// build; the LSP runs the parser on a 32 MiB thread
/// (`borzoi::server::SERVER_STACK_BYTES`), and the tests on 8 MiB. 512 keeps
/// the deepest reachable parse to well under a quarter of 8 MiB (more in
/// release, where frames are smaller), while sitting far above any real source
/// — anything past ~128 levels already exceeds `serde_json`'s default depth, so
/// such files are absent from the FCS differential corpus entirely and this
/// bound introduces no comparison regression.
const MAX_PARSE_DEPTH: u32 = 512;

/// The tallest tree any parse returns: no root-to-leaf path holds more than
/// this many nodes.
///
/// The recursion bound (`MAX_PARSE_DEPTH`) does not bound the
/// tree: application chains (`f a a a`), left-associative operator chains,
/// postfix type applications (`int list list`) and the like are built in a
/// loop, one wrapping node per repeat, so they are as deep as they are long.
/// Any consumer walking the tree recursively needs stack in proportion to its
/// height, and a stack overflow aborts the process, which `catch_unwind`
/// cannot catch. The parser therefore also stops, with the depth-limit
/// diagnostic, once the tree it is building nears this height. (The tree
/// itself is a flat table, so freeing it never recurses.)
///
/// Calibration, in a debug build: `borzoi-sema`'s walks need about 8 MiB for
/// a tree of this height (an operator chain under four hundred nested modules). The
/// LSP answers requests on a thread of `borzoi_sema::WALK_STACK_BYTES`
/// (32 MiB), and sema's `walk_stack_bound` test holds the walks to half of
/// that over every repetition form of the grammar at this bound. The
/// tallest tree in the pinned F# corpus that parses cleanly is 259 nodes deep;
/// the tallest of all is 666, in a file the recursion guard already stops.
pub const MAX_TREE_HEIGHT: usize = 1024;

/// The tree height at which the parser first tries stopping (see
/// [`MAX_TREE_HEIGHT`]). It is measured as
/// [`TreeBuilder::height_if_closed_now`], which counts the open nodes the
/// unwinding productions go on to close; the margin covers the few nodes they
/// add on the way out. Nodes a production opens around children it has already
/// finished are not countable in advance, so [`parse_inner`] checks the
/// finished height and redoes a parse that came out too tall with a lower
/// stop. `tests/all/parser_tree_height.rs` checks the guarantee over the
/// grammar's repetition forms, alone and nested in modules.
const TREE_HEIGHT_STOP: usize = MAX_TREE_HEIGHT - 64;

#[cfg(test)]
mod tests;
