//! The `///` documentation FCS attaches to a declaration in F# source — the
//! project-local counterpart of [`super::lookup`], which reads a referenced
//! assembly's `.xml`.
//!
//! # How FCS attaches a doc comment
//!
//! Attachment is decided in two halves, and both are reproduced here exactly
//! or not at all (`XmlDoc.fs`, `LexerStore.fs`, `lex.fsl`, `LexFilter.fs`,
//! `pars.fsy` in the F# compiler):
//!
//! 1. **Lexically** (`XmlDocCollector`). A `///` line comment — exactly three
//!    slashes; `////` is an ordinary comment — is saved as the text after the
//!    slashes, up to the end of the line. The lex filter calls `AddGrabPoint`
//!    after *every* token the lexer returns, so the lines saved since the
//!    previous token become a block keyed by the **start position of the next
//!    token**, whatever that token is. Whitespace, newlines, conditional
//!    directives and `#if`-dead regions are not tokens (the lexer runs with
//!    `skip = true`), so they neither end nor break a block; blank lines do not
//!    either. An ordinary comment (`//`, `////`, `(* … *)`) after some saved
//!    lines arms a *delayed* grab point at itself; if another `///` line then
//!    follows, the earlier lines are given to the comment's position — which no
//!    declaration ever grabs — and the block restarts. So in
//!    `/// a` `// c` `/// b` `let x`, `x` gets ` b` only, while in
//!    `/// a` `// c` `let x` it gets ` a`. A `(*)` inside a block comment is an
//!    immediate grab point (`lex.fsl`'s comment rule), which this module
//!    declines rather than re-lexing comment interiors.
//! 2. **Grammatically** (`grabXmlDoc` in the parser). A declaration takes the
//!    block keyed at *one particular token*: its first attribute list's `[<`
//!    when attributes precede the keyword, otherwise its leading token — `let`
//!    / `use`, `type`, `exception`, `val`, the member's first modifier or
//!    keyword, a union or enum case's `|`, or a bar-less first case's name. An
//!    `and` binding or type takes the block before `and` when there is one
//!    (even an all-blank one: the test is `HasComments`), and otherwise the
//!    block before its first token after `and`. A block keyed at a token no
//!    declaration grabs is dropped (FCS's FS3520 "XML comment is not placed on
//!    a valid language element").
//!
//! The lines are what FCS calls `UnprocessedLines`; [`elaborate`] is its
//! implicit-`<summary>` rule, and [`member_text`] the `<member>` element fsc
//! writes them into, which the shared renderer reads exactly as it reads an
//! entry of a referenced assembly's `.xml`.
//!
//! # What is not modelled
//!
//! Every declaration shape and trivia construct outside the list above is a
//! typed [`SourceDocDecline`], never a guess: a doc shown must be the doc FCS
//! attaches, and a neighbour's doc must never be shown. The differential
//! against FCS (`xml_doc_source_diff`) holds every committed answer to that.
//!
//! A doc is only as right as the resolution that chose its declaration. One
//! shape the differential found resolution getting wrong (#323) — a use
//! whose type arguments do not match the declaration's — is declined here
//! as well as by resolution ([`SourceDocDecline::ArityMismatch`]). The guard
//! checks an invariant of the occurrence itself — the type arguments it
//! supplies — rather than enumerate the declarations that could collide.

use borzoi_sema::FcsRange as _;
use std::collections::HashMap;

use borzoi_cst::syntax::NodeOrToken;
use borzoi_cst::syntax::TextRange;
use borzoi_cst::syntax::{SyntaxKind, SyntaxNode, SyntaxToken};
use borzoi_sema::{
    AssemblyEnv, Def, DefKind, ProjectFile, Resolution, ResolvedProject, SourceFile,
    signature_partners,
};

use super::depth::{BoundedParseError, parse_bounded};
use super::pairing::{self, Declarations, Pairing};
use super::tree::{DocElement, TooDeep};

/// What FCS attaches to one source declaration, or why we will not say.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SourceDoc {
    /// FCS attaches exactly these `UnprocessedLines` — the text after each
    /// `///`, in order. Empty when FCS attaches nothing; a non-empty block of
    /// blank lines is attached too (and elaborates to nothing).
    Attached(Vec<String>),
    /// We cannot establish what FCS attaches.
    Declined(SourceDocDecline),
}

/// A binder as the collector and signature pairing read it: how its name is
/// spelled, where it is, and what kind of binder it is. A sema [`Def`] gives
/// one against the env it was resolved against ([`Binder::of`]); pairing makes
/// one from a signature declaration's name token.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Binder {
    /// The name as the source spells it ([`Def::spelling`]).
    pub spelling: String,
    pub range: TextRange,
    pub kind: DefKind,
}

impl Binder {
    /// `def`, a definition resolved against `env`.
    pub fn of(def: &Def, env: &AssemblyEnv) -> Self {
        Binder {
            spelling: def.spelling(env).into_owned(),
            range: def.range,
            kind: def.kind,
        }
    }
}

/// Why [`SourceDoc`] could not establish a declaration's documentation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum SourceDocDecline {
    /// The definition's range does not land on a declaration we can find in
    /// the tree (a stale or synthetic [`Binder`]).
    NoDeclaration,
    /// A value binder inside a `let` binding but outside its head pattern.
    PatternBinder,
    /// A declaration shape whose grab token is not modelled.
    UnmodelledDeclaration(DeclShape),
    /// A `(*)` inside a block comment in the trivia before the grab token —
    /// an immediate grab point in FCS's comment lexer, whose interior rules
    /// (strings and characters inside comments) are not re-lexed here.
    BlockCommentGrabPoint,
    /// The `///` block holds an `<inheritdoc`, which FCS expands when it hands
    /// the symbol its doc (`SymbolHelpers`), resolving the reference it names or
    /// implies; the expansion is not modelled.
    InheritDoc,
    /// A `///` line ended by a lone carriage return, which FCS's comment lexer
    /// drops the line at (`singleLineComment`'s catch-all rule).
    LoneCarriageReturn,
    /// A `#line` directive in the trivia before the grab token: FCS re-keys
    /// every later position by it, which the differential cannot observe.
    LineDirective,
    /// A `#light` or `#indent` directive at the edge of the trivia before the
    /// grab token: FCS's lexer consumes it without a grab point, so a block
    /// continues across it, but the tree holds it as tokens.
    LexerDirective,
    /// The file did not parse cleanly, so the tree may not be the one FCS
    /// grabs from.
    ParseErrors,
    /// The declaration is in an implementation file a signature constrains,
    /// and FCS shows the signature's doc there (the implementation's is blank,
    /// or the use is in another file), but no single signature declaration
    /// pairs with it by container, kind and name — an overloaded member, two
    /// same-named declarations, or none.
    SignaturePairingAmbiguous,
    /// As [`Self::SignaturePairingAmbiguous`], for a declaration on a surface
    /// the pairing does not model (an active pattern, a declaration shape not
    /// keyed).
    SignatureSurfaceUnmodelled,
    /// The type declares another case of this name, an error FCS resolves to
    /// the first.
    SameNameDeclarations,
    /// A use of a type supplies a different number of type arguments than the
    /// type resolution chose declares, so FCS binds another type there — a
    /// source namesake or a referenced assembly's (`Action<int>` against a
    /// project's `type Action`). Resolution declines such a use in type
    /// position; this holds the line for the occurrences it reaches by name
    /// alone (#323).
    ArityMismatch,
    /// `T.M` where the type resolution chose declares no `M`: FCS looks `M`
    /// up in every same-named type (`NameResolution`'s arity-sorted tycon
    /// list), so it binds another `T` — one that declares `M`.
    MemberNotDeclared,
    /// A constructor call (`new T()`, `T()`, `inherit T()`, `[<T>]`): FCS
    /// binds the constructor overload resolution picks and shows its doc, not
    /// the type's.
    ConstructorCall,
    /// A qualified use (`T.M`, `T<a>.M`) of a member or case whose declaring
    /// type's arity differs from the type arguments the qualifier supplies:
    /// FCS resolves the qualifier among same-named types by arity first
    /// (#323), so it binds another type's `M`.
    QualifierArityMismatch,
    /// A type name, or a qualified member or case, in a position not
    /// classified (a nested-type path, a parenthesised qualifier).
    UnmodelledOccurrence,
}

/// A declaration shape [`SourceDocDecline::UnmodelledDeclaration`] names.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum DeclShape {
    /// A `let`-like binding under a node other than a `let` declaration,
    /// expression or class `let` (`let!`, a computation-expression binder…).
    BindingContainer,
    /// A type definition whose leading token is neither `type`, `and` nor an
    /// attribute list.
    TypeDefinition,
    /// A bar-less first union or enum case carrying attributes, which the
    /// grammar does not accept.
    AttributedBarlessCase,
}

/// The token a declaration grabs its documentation at.
#[derive(Debug, Clone, PartialEq, Eq)]
enum GrabRule {
    /// The block keyed at this token.
    At(SyntaxToken),
    /// An `and` binding or type: the block before `and` if there is one,
    /// otherwise the block before the first token after it.
    AndOrInner {
        and: SyntaxToken,
        inner: SyntaxToken,
    },
}

/// One file's tokens in order, so many declarations' documentation can be read
/// without re-walking the tree.
#[derive(Debug, Clone)]
pub struct SourceDocIndex {
    root: SyntaxNode,
    tokens: Vec<SyntaxToken>,
}

/// The doc FCS attaches for the `///` `lines` a declaration grabs, unless
/// they hold an `<inheritdoc`: FCS then expands it when it hands the symbol
/// its doc (`SymbolHelpers`), which is not modelled here.
fn attached(lines: Vec<String>) -> SourceDoc {
    if lines.iter().any(|l| l.contains("<inheritdoc")) {
        SourceDoc::Declined(SourceDocDecline::InheritDoc)
    } else {
        SourceDoc::Attached(lines)
    }
}

impl SourceDocIndex {
    pub fn new(root: &SyntaxNode) -> Self {
        let tokens = root
            .descendants_with_tokens()
            .filter_map(NodeOrToken::into_token)
            .collect();
        SourceDocIndex {
            root: root.clone(),
            tokens,
        }
    }

    /// The documentation FCS attaches to the declaration `def` names. `def`
    /// must be a binder of the file this index was built over.
    pub fn doc_for(&self, def: &Binder) -> SourceDoc {
        match self.grab_rule(def) {
            Ok(None) => SourceDoc::Attached(Vec::new()),
            Ok(Some(GrabRule::At(token))) => match self.block_before(&token) {
                Ok(lines) => attached(lines),
                Err(why) => SourceDoc::Declined(why),
            },
            Ok(Some(GrabRule::AndOrInner { and, inner })) => {
                match self.block_before(&and) {
                    // `HasComments`: any saved line, blank or not, wins.
                    Ok(lines) if !lines.is_empty() => attached(lines),
                    Ok(_) => match self.block_before(&inner) {
                        Ok(lines) => attached(lines),
                        Err(why) => SourceDoc::Declined(why),
                    },
                    Err(why) => SourceDoc::Declined(why),
                }
            }
            Err(why) => SourceDoc::Declined(why),
        }
    }

    /// The `///` lines FCS keys at `grab`: the trivia run between the previous
    /// real token and `grab`, folded through the collector's state machine.
    fn block_before(&self, grab: &SyntaxToken) -> Result<Vec<String>, SourceDocDecline> {
        let at = self.index_of(grab).ok_or(SourceDocDecline::NoDeclaration)?;
        let mut start = at;
        while start > 0 && !is_real(&self.tokens[start - 1]) {
            start -= 1;
        }
        // `#light` / `#indent`: real tokens in the tree, but consumed by FCS's
        // lexer with no grab point, so FCS's block may continue past it.
        if start > 0
            && let Some(directive) = self.tokens[start - 1]
                .parent_ancestors()
                .find(|n| n.kind() == SyntaxKind::HASH_DIRECTIVE_DECL)
            && directive
                .children_with_tokens()
                .filter_map(NodeOrToken::into_token)
                .any(|t| {
                    t.kind() == SyntaxKind::IDENT_TOK && matches!(t.text(), "light" | "indent")
                })
        {
            return Err(SourceDocDecline::LexerDirective);
        }
        let run = &self.tokens[start..at];
        let mut lines: Vec<String> = Vec::new();
        // A delayed grab point is armed (an ordinary comment followed some
        // saved lines); the next `///` line commits the saved lines elsewhere.
        let mut delayed = false;
        for (i, token) in run.iter().enumerate() {
            match token.kind() {
                SyntaxKind::LINE_COMMENT => {
                    if let Some(line) = doc_line_text(token.text()) {
                        let next = run.get(i + 1).or_else(|| self.tokens.get(at));
                        if next.is_some_and(|n| n.kind() == SyntaxKind::NEWLINE && n.text() == "\r")
                        {
                            return Err(SourceDocDecline::LoneCarriageReturn);
                        }
                        if delayed {
                            lines.clear();
                            delayed = false;
                        }
                        lines.push(line.to_string());
                    } else if !lines.is_empty() {
                        delayed = true;
                    }
                }
                SyntaxKind::BLOCK_COMMENT => {
                    if token.text().contains("(*)") {
                        return Err(SourceDocDecline::BlockCommentGrabPoint);
                    }
                    if !lines.is_empty() {
                        delayed = true;
                    }
                }
                SyntaxKind::HASH_LINE => return Err(SourceDocDecline::LineDirective),
                // Whitespace, newlines, the other directives, dead regions, and
                // the parser's zero-width virtual tokens: not lexer tokens (the
                // lexer consumes them under `skip = true`), so invisible to the
                // collector.
                _ => {}
            }
        }
        Ok(lines)
    }

    /// The type definition `def` names.
    fn type_defn_of(&self, def: &Binder) -> Option<SyntaxNode> {
        let element = covering(&self.root, def.range)?;
        ancestors(&element).find(|n| n.kind() == SyntaxKind::TYPE_DEFN)
    }

    /// Whether the type definition `def` names declares a member, union case
    /// or enum case named `name` — what FCS looks a `T.name` up in.
    fn type_declares(&self, def: &Binder, name: &str) -> bool {
        let Some(defn) = self.type_defn_of(def) else {
            return false;
        };
        let name = unticked(name);
        defn.descendants().any(|n| {
            let declared = match n.kind() {
                SyntaxKind::UNION_CASE | SyntaxKind::ENUM_CASE | SyntaxKind::AUTO_PROPERTY => n
                    .children_with_tokens()
                    .filter_map(NodeOrToken::into_token)
                    .find(|t| t.kind() == SyntaxKind::IDENT_TOK),
                SyntaxKind::MEMBER_DEFN | SyntaxKind::GET_SET_MEMBER => member_name_token(&n),
                _ => None,
            };
            declared.is_some_and(|t| unticked(t.text()) == name)
        })
    }

    /// `token`'s position in this file's token list, or `None` for a token of
    /// another tree.
    fn index_of(&self, token: &SyntaxToken) -> Option<usize> {
        let start = token.fcs_range().start();
        let from = self
            .tokens
            .partition_point(|t| t.fcs_range().start() < start);
        self.tokens[from..]
            .iter()
            .take_while(|t| t.fcs_range().start() == start)
            .position(|t| t == token)
            .map(|i| from + i)
    }

    /// Which token `def`'s declaration grabs at, or `None` for a binder FCS
    /// gives no documentation (parameters, pattern locals, type parameters).
    fn grab_rule(&self, def: &Binder) -> Result<Option<GrabRule>, SourceDocDecline> {
        let element = covering(&self.root, def.range).ok_or(SourceDocDecline::NoDeclaration)?;
        match def.kind {
            // An active-pattern case token's own symbol (`FSharpActivePatternCase`
            // at its defining occurrence) carries no doc: FCS reads it from the
            // recognizer's value, which a defining occurrence does not record.
            DefKind::Parameter
            | DefKind::PatternLocal
            | DefKind::TypeParam
            | DefKind::ActivePatternCase => Ok(None),
            DefKind::Value { .. } | DefKind::ActivePattern => binding_rule(&element, def.range),
            DefKind::Type => type_rule(&element, def.range).map(Some),
            DefKind::UnionCase | DefKind::EnumCase => case_rule(&element, def.range).map(Some),
            DefKind::ExceptionCase => exception_rule(&element, def.range).map(Some),
            DefKind::Member => member_rule(&element).map(Some),
        }
    }
}

/// The text after the `///` of an XML doc comment, or `None` for an ordinary
/// line comment (`//`, `////`, a shebang).
pub fn doc_line_text(comment: &str) -> Option<&str> {
    let rest = comment.strip_prefix("///")?;
    (!rest.starts_with('/')).then_some(rest)
}

/// A token the FCS lexer returns to the lex filter — one that takes the
/// pending block as a grab point. Trivia and the parser's zero-width virtual
/// tokens are not.
fn is_real(token: &SyntaxToken) -> bool {
    !token.kind().is_trivia() && !token.text().is_empty()
}

fn first_real_token(node: &SyntaxNode) -> Option<SyntaxToken> {
    node.descendants_with_tokens()
        .filter_map(NodeOrToken::into_token)
        .find(is_real)
}

pub(super) fn covering(
    root: &SyntaxNode,
    range: TextRange,
) -> Option<NodeOrToken<SyntaxNode, SyntaxToken>> {
    if !root.text_range().contains_range(range) {
        return None;
    }
    Some(root.covering_element(range))
}

pub(super) fn ancestors(
    element: &NodeOrToken<SyntaxNode, SyntaxToken>,
) -> impl Iterator<Item = SyntaxNode> + use<> {
    let start = match element {
        NodeOrToken::Node(n) => Some(n.clone()),
        NodeOrToken::Token(t) => t.parent(),
    };
    std::iter::successors(start, |n| n.parent())
}

/// The previous sibling element of `node` that is neither trivia nor a
/// zero-width virtual token.
fn previous_real_sibling(node: &SyntaxNode) -> Option<NodeOrToken<SyntaxNode, SyntaxToken>> {
    std::iter::successors(node.prev_sibling_or_token(), |e| e.prev_sibling_or_token()).find(|e| {
        match e {
            NodeOrToken::Token(t) => is_real(t),
            NodeOrToken::Node(n) => first_real_token(n).is_some(),
        }
    })
}

/// A `let` / `use` binder (value, function, active-pattern recognizer or case).
fn binding_rule(
    element: &NodeOrToken<SyntaxNode, SyntaxToken>,
    range: TextRange,
) -> Result<Option<GrabRule>, SourceDocDecline> {
    if is_self_identifier(element, range) {
        return Ok(None);
    }
    let binding = ancestors(element)
        .find(|n| matches!(n.kind(), SyntaxKind::BINDING | SyntaxKind::VAL_DECL))
        .ok_or(SourceDocDecline::NoDeclaration)?;
    if binding.kind() == SyntaxKind::VAL_DECL {
        return val_rule(&binding, range).map(Some);
    }
    if !in_head_pattern(&binding, range) {
        return Err(SourceDocDecline::PatternBinder);
    }
    let container = binding.parent().ok_or(SourceDocDecline::NoDeclaration)?;
    if !matches!(
        container.kind(),
        SyntaxKind::LET_DECL | SyntaxKind::LET_OR_USE_EXPR | SyntaxKind::MEMBER_LET_BINDINGS
    ) {
        return Err(SourceDocDecline::UnmodelledDeclaration(
            DeclShape::BindingContainer,
        ));
    }
    match previous_real_sibling(&binding) {
        Some(NodeOrToken::Token(t)) if t.kind() == SyntaxKind::AND_TOK => {
            let inner = first_real_token(&binding).ok_or(SourceDocDecline::NoDeclaration)?;
            Ok(Some(GrabRule::AndOrInner { and: t, inner }))
        }
        _ => {
            let first = first_real_token(&container).ok_or(SourceDocDecline::NoDeclaration)?;
            Ok(Some(GrabRule::At(first)))
        }
    }
}

/// Whether the value binder at `range` is a self identifier — the `x` of
/// `member x.M` or of `type T() as x` — which FCS binds as an undocumented
/// local.
pub(super) fn is_self_identifier(
    element: &NodeOrToken<SyntaxNode, SyntaxToken>,
    range: TextRange,
) -> bool {
    if let NodeOrToken::Token(t) = element
        && t.parent()
            .is_some_and(|p| p.kind() == SyntaxKind::IMPLICIT_CTOR)
        && std::iter::successors(t.prev_token(), |p| p.prev_token())
            .find(is_real)
            .is_some_and(|p| p.kind() == SyntaxKind::AS_TOK)
    {
        return true;
    }
    let Some(name) = ancestors(element).find(|n| n.kind() == SyntaxKind::LONG_IDENT) else {
        return false;
    };
    let in_member_head = name.parent().is_some_and(|pat| {
        pat.kind() == SyntaxKind::LONG_IDENT_PAT
            && pat.parent().is_some_and(|p| match p.kind() {
                SyntaxKind::GET_SET_MEMBER => true,
                SyntaxKind::BINDING => p
                    .parent()
                    .is_some_and(|m| m.kind() == SyntaxKind::MEMBER_DEFN),
                _ => false,
            })
    });
    let mut tokens = name
        .children_with_tokens()
        .filter_map(NodeOrToken::into_token)
        .filter(|t| !t.kind().is_trivia());
    in_member_head
        && tokens
            .next()
            .is_some_and(|t| t.kind() == SyntaxKind::IDENT_TOK && t.fcs_range() == range)
        && tokens
            .next()
            .is_some_and(|t| t.kind() == SyntaxKind::DOT_TOK)
}

/// A signature file's `val`: its first attribute or the `val` keyword.
fn val_rule(decl: &SyntaxNode, range: TextRange) -> Result<GrabRule, SourceDocDecline> {
    let names_it = decl
        .children()
        .filter(|n| n.kind() == SyntaxKind::VAL_SIG)
        .flat_map(|sig| {
            sig.children_with_tokens()
                .filter_map(NodeOrToken::into_token)
        })
        .any(|t| t.kind() == SyntaxKind::IDENT_TOK && t.fcs_range() == range);
    if !names_it {
        return Err(SourceDocDecline::NoDeclaration);
    }
    let first = first_real_token(decl).ok_or(SourceDocDecline::NoDeclaration)?;
    Ok(GrabRule::At(first))
}

/// Whether the value binder at `range` is bound by `binding`'s head pattern —
/// its name (`let x`, `let f x`, `let (+++) a b`, `let (|A|B|) x`) or any name
/// of a destructuring head (`let a, b`, `let (c, d) as e`, `let Some s`).
/// Every value a binding's head binds carries the binding's doc in FCS.
/// (Function parameters are [`DefKind::Parameter`] and never reach here.)
pub(super) fn in_head_pattern(binding: &SyntaxNode, range: TextRange) -> bool {
    binding
        .children()
        .find(|n| n.kind() != SyntaxKind::ATTRIBUTE_LIST)
        .is_some_and(|head| head.text_range().contains_range(range))
}

/// A `type` definition's name.
fn type_rule(
    element: &NodeOrToken<SyntaxNode, SyntaxToken>,
    range: TextRange,
) -> Result<GrabRule, SourceDocDecline> {
    let defn = ancestors(element)
        .find(|n| n.kind() == SyntaxKind::TYPE_DEFN)
        .ok_or(SourceDocDecline::NoDeclaration)?;
    let name = defn
        .children()
        .find(|n| n.kind() == SyntaxKind::LONG_IDENT)
        .ok_or(SourceDocDecline::NoDeclaration)?;
    if !name.text_range().contains_range(range) {
        return Err(SourceDocDecline::NoDeclaration);
    }
    let first = first_real_token(&defn).ok_or(SourceDocDecline::NoDeclaration)?;
    match first.kind() {
        SyntaxKind::AND_TOK => {
            let inner = defn
                .descendants_with_tokens()
                .filter_map(NodeOrToken::into_token)
                .filter(is_real)
                .nth(1)
                .ok_or(SourceDocDecline::NoDeclaration)?;
            Ok(GrabRule::AndOrInner { and: first, inner })
        }
        SyntaxKind::TYPE_TOK | SyntaxKind::LBRACK_LESS_TOK => Ok(GrabRule::At(first)),
        _ => Err(SourceDocDecline::UnmodelledDeclaration(
            DeclShape::TypeDefinition,
        )),
    }
}

/// A union or enum case: the `|` before it, or a bar-less first case's name.
fn case_rule(
    element: &NodeOrToken<SyntaxNode, SyntaxToken>,
    range: TextRange,
) -> Result<GrabRule, SourceDocDecline> {
    let case = ancestors(element)
        .find(|n| matches!(n.kind(), SyntaxKind::UNION_CASE | SyntaxKind::ENUM_CASE))
        .ok_or(SourceDocDecline::NoDeclaration)?;
    if !is_case_name(&case, range) {
        return Err(SourceDocDecline::NoDeclaration);
    }
    if let Some(repr) = case.parent() {
        let namesakes = repr
            .children()
            .filter(|n| n.kind() == case.kind())
            .filter(|other| ident_text(other) == ident_text(&case))
            .count();
        if namesakes > 1 {
            return Err(SourceDocDecline::SameNameDeclarations);
        }
    }
    match previous_real_sibling(&case) {
        Some(NodeOrToken::Token(bar)) if bar.kind() == SyntaxKind::BAR_TOK => Ok(GrabRule::At(bar)),
        None => {
            if case
                .children()
                .any(|n| n.kind() == SyntaxKind::ATTRIBUTE_LIST)
            {
                return Err(SourceDocDecline::UnmodelledDeclaration(
                    DeclShape::AttributedBarlessCase,
                ));
            }
            let first = first_real_token(&case).ok_or(SourceDocDecline::NoDeclaration)?;
            Ok(GrabRule::At(first))
        }
        Some(_) => Err(SourceDocDecline::NoDeclaration),
    }
}

fn is_case_name(case: &SyntaxNode, range: TextRange) -> bool {
    case.children_with_tokens()
        .filter_map(NodeOrToken::into_token)
        .any(|t| t.kind() == SyntaxKind::IDENT_TOK && t.fcs_range() == range)
}

/// The identifier `node` declares (its direct `IDENT_TOK` children, joined
/// with `.`), double backticks stripped: `` ``A`` `` and `A` are one name.
pub(super) fn ident_text(node: &SyntaxNode) -> String {
    node.children_with_tokens()
        .filter_map(NodeOrToken::into_token)
        .filter(|t| t.kind() == SyntaxKind::IDENT_TOK)
        .map(|t| unticked(t.text()))
        .collect::<Vec<_>>()
        .join(".")
}

/// `name` with surrounding double backticks stripped.
pub(super) fn unticked(name: &str) -> String {
    name.strip_prefix("``")
        .and_then(|t| t.strip_suffix("``"))
        .unwrap_or(name)
        .to_string()
}

/// An `exception` definition's constructor.
fn exception_rule(
    element: &NodeOrToken<SyntaxNode, SyntaxToken>,
    range: TextRange,
) -> Result<GrabRule, SourceDocDecline> {
    let defn = ancestors(element)
        .find(|n| n.kind() == SyntaxKind::EXCEPTION_DEFN)
        .ok_or(SourceDocDecline::NoDeclaration)?;
    let case = defn
        .children()
        .find(|n| n.kind() == SyntaxKind::UNION_CASE)
        .ok_or(SourceDocDecline::NoDeclaration)?;
    if !is_case_name(&case, range) {
        return Err(SourceDocDecline::NoDeclaration);
    }
    let first = first_real_token(&defn).ok_or(SourceDocDecline::NoDeclaration)?;
    Ok(GrabRule::At(first))
}

/// A member definition — a method, a property (with or without explicit
/// accessors), an auto-property — or a signature's member: its first
/// attribute or modifier or keyword.
fn member_rule(
    element: &NodeOrToken<SyntaxNode, SyntaxToken>,
) -> Result<GrabRule, SourceDocDecline> {
    let member = ancestors(element)
        .find(|n| {
            matches!(
                n.kind(),
                SyntaxKind::MEMBER_DEFN
                    | SyntaxKind::AUTO_PROPERTY
                    | SyntaxKind::GET_SET_MEMBER
                    | SyntaxKind::MEMBER_SIG
            )
        })
        .ok_or(SourceDocDecline::NoDeclaration)?;
    let first = first_real_token(&member).ok_or(SourceDocDecline::NoDeclaration)?;
    Ok(GrabRule::At(first))
}

/// The name a member definition (`MEMBER_DEFN`, `GET_SET_MEMBER`) declares:
/// the last identifier of its head path — not an attribute's, which comes
/// first in the tree. `None` for a constructor, whose head is `new`.
pub(super) fn member_name_token(member: &SyntaxNode) -> Option<SyntaxToken> {
    member
        .descendants()
        .find(|c| {
            c.kind() == SyntaxKind::LONG_IDENT
                && !c
                    .ancestors()
                    .take_while(|a| a != member)
                    .any(|a| a.kind() == SyntaxKind::ATTRIBUTE_LIST)
        })
        .and_then(|lid| {
            lid.children_with_tokens()
                .filter_map(NodeOrToken::into_token)
                .filter(|t| t.kind() == SyntaxKind::IDENT_TOK)
                .last()
        })
}

/// FCS's `XmlDoc.IsEmpty`: every line is blank (`String.IsNullOrWhiteSpace`,
/// whose whitespace set is Unicode `White_Space`, as [`char::is_whitespace`]).
pub fn is_blank(lines: &[String]) -> bool {
    lines.iter().all(|l| l.chars().all(char::is_whitespace))
}

/// FCS's `XmlDoc.GetElaboratedXmlLines`: drop leading lines that are empty
/// once leading **spaces** (only) are trimmed; if the first remaining line
/// then starts with `<`, the remaining lines are the XML verbatim; otherwise
/// they are XML-escaped and wrapped in an implicit `<summary>`.
pub fn elaborate(lines: &[String]) -> Vec<String> {
    let first = lines
        .iter()
        .position(|l| !l.trim_start_matches(' ').is_empty());
    let Some(first) = first else {
        return Vec::new();
    };
    let rest = &lines[first..];
    if rest[0].trim_start_matches(' ').starts_with('<') {
        return rest.to_vec();
    }
    let mut out = Vec::with_capacity(rest.len() + 2);
    out.push("<summary>".to_string());
    out.extend(rest.iter().map(|l| escape(l)));
    out.push("</summary>".to_string());
    out
}

/// `Internal.Utilities.XmlAdapters.escape`.
fn escape(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    for c in line.chars() {
        match c {
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            '&' => out.push_str("&amp;"),
            c => out.push(c),
        }
    }
    out
}

/// The `<member>` element fsc writes `elaborated` lines into
/// (`XmlDocFileWriter`: the open tag, the lines joined by newlines, the close
/// tag, each on its own line), so a source doc parses exactly as the entry a
/// built assembly's `.xml` would carry for it.
pub fn member_text(elaborated: &[String]) -> String {
    let mut text = String::from("<member>\n");
    for line in elaborated {
        text.push_str(line);
        text.push('\n');
    }
    text.push_str("</member>");
    text
}

/// What an occurrence of a type's name is, as far as which symbol FCS binds
/// there: the type itself, a qualifier of one of its members, or one of its
/// constructors. Each carries the type-argument count the occurrence supplies.
#[derive(Debug, Clone, PartialEq, Eq)]
enum TypeOccurrence {
    /// A type-position use (`x: T`, `T<a>`, `a T`, or an argument of another
    /// type's application, which is bare), or an augmentation head
    /// (`type T with`): FCS binds the type.
    Type { arity: usize },
    /// `T.M` / `T<a>.M` in an expression: FCS binds whichever same-named type
    /// declares `M`.
    Qualifier { arity: usize, member: String },
    /// `new T(…)`, `T(…)`, a first-class `T`, `inherit T(…)`, or an attribute
    /// `[<T>]`: FCS binds one of the type's constructors. (With type arguments,
    /// `new T<a>(…)`, the constructor's record spans the application and the
    /// name token is a [`TypeOccurrence::Type`].)
    Constructor { arity: usize },
}

/// Classify the occurrence of a type name at `at`, or `None` for a shape not
/// listed in [`TypeOccurrence`].
fn classify_type_occurrence(root: &SyntaxNode, at: TextRange) -> Option<TypeOccurrence> {
    if !root.text_range().contains_range(at) {
        return None;
    }
    let element = root.covering_element(at);
    let host = ancestors(&element).find(|n| {
        matches!(
            n.kind(),
            SyntaxKind::LONG_IDENT_TYPE
                | SyntaxKind::IDENT_EXPR
                | SyntaxKind::LONG_IDENT_EXPR
                | SyntaxKind::ATTRIBUTE
                | SyntaxKind::TYPE_DEFN
                | SyntaxKind::LONG_IDENT_PAT
        )
    })?;
    // The path the occurrence sits in, and whether it is the path's last
    // segment (`N.T` is the type `T`; the `T` of `T.M` qualifies `M`).
    let path = host
        .children()
        .find(|c| c.kind() == SyntaxKind::LONG_IDENT)
        .or_else(|| (host.kind() == SyntaxKind::IDENT_EXPR).then(|| host.clone()))?;
    let idents: Vec<SyntaxToken> = path
        .children_with_tokens()
        .filter_map(NodeOrToken::into_token)
        .filter(|t| t.kind() == SyntaxKind::IDENT_TOK)
        .collect();
    let position = idents
        .iter()
        .position(|t| t.fcs_range().end() == at.end())?;
    let last = position + 1 == idents.len();
    match host.kind() {
        SyntaxKind::TYPE_DEFN => {
            // Only an augmentation head names an existing type; a definition's
            // own name is its defining occurrence, handled before this.
            (last && host.children().any(|c| c.kind() == SyntaxKind::LONG_IDENT)).then(|| {
                TypeOccurrence::Type {
                    arity: type_arity(&host),
                }
            })
        }
        SyntaxKind::ATTRIBUTE => last.then_some(TypeOccurrence::Constructor { arity: 0 }),
        // A pattern `T.Case …`: the type qualifies the case.
        SyntaxKind::LONG_IDENT_PAT => (!last).then(|| TypeOccurrence::Qualifier {
            arity: 0,
            member: idents[position + 1].text().to_string(),
        }),
        SyntaxKind::LONG_IDENT_TYPE => {
            if !last {
                return None;
            }
            let parent = host.parent()?;
            let (applied, arity) = match parent.kind() {
                SyntaxKind::APP_TYPE => match applied_arity(&parent, &host) {
                    // The applied head carries the application's count.
                    Some(n) => (parent.clone(), n),
                    // Any other child is an argument: a bare use of its own.
                    None => (host.clone(), 0),
                },
                _ => (host.clone(), 0),
            };
            // `new T(…)`: the name is the constructor's. With type arguments
            // (`new T<a>(…)`) the constructor's record spans the application
            // and the name token is the type's.
            let constructed = applied == host
                && applied.parent().is_some_and(|p| {
                    matches!(p.kind(), SyntaxKind::NEW_EXPR | SyntaxKind::INHERIT_MEMBER)
                });
            Some(if constructed {
                TypeOccurrence::Constructor { arity }
            } else {
                TypeOccurrence::Type { arity }
            })
        }
        // An expression: `T`, `T(…)`, `T.M`, `T<a>`, `T<a>.M`.
        _ => {
            if !last {
                return Some(TypeOccurrence::Qualifier {
                    arity: 0,
                    member: idents[position + 1].text().to_string(),
                });
            }
            let parent = host.parent()?;
            if parent.kind() != SyntaxKind::TYPE_APP_EXPR {
                return Some(TypeOccurrence::Constructor { arity: 0 });
            }
            if parent.first_child().as_ref() != Some(&host) {
                return None;
            }
            let arity = parent.children().filter(|c| *c != host).count();
            match parent.parent() {
                Some(dot) if dot.kind() == SyntaxKind::DOT_GET_EXPR => {
                    let member = dot
                        .children()
                        .find(|c| c.kind() == SyntaxKind::LONG_IDENT)?
                        .children_with_tokens()
                        .filter_map(NodeOrToken::into_token)
                        .find(|t| t.kind() == SyntaxKind::IDENT_TOK)?
                        .text()
                        .to_string();
                    Some(TypeOccurrence::Qualifier { arity, member })
                }
                // `T<a>(…)`: as `new T<a>(…)`, the name token is the type's.
                _ => Some(TypeOccurrence::Type { arity }),
            }
        }
    }
}

/// The type-argument count `app` (an `APP_TYPE`) applies to `head`, when
/// `head` is the applied type: the first child of `T<a, b>`, the last of the
/// postfix `a T`. `None` when `head` is one of the arguments.
fn applied_arity(app: &SyntaxNode, head: &SyntaxNode) -> Option<usize> {
    let children: Vec<SyntaxNode> = app.children().collect();
    let angle = app
        .children_with_tokens()
        .any(|e| e.kind() == SyntaxKind::LESS_TOK);
    if angle {
        (children.first() == Some(head)).then(|| children.len() - 1)
    } else if children.last() == Some(head) && children.len() == 2 {
        // `a T`, including `(a * b) T`: one argument, a tuple type or not.
        // (The comma form `(a, b) T` does not parse here.)
        Some(1)
    } else {
        None
    }
}

/// How an occurrence of a member or case is qualified by its type.
enum Qualification {
    /// `M` / `Case` on its own.
    Bare,
    /// `T.M` / `N.T.M` (no type arguments) or `T<a, b>.M` (two).
    ByType { arity: usize },
}

/// How the occurrence at `at` — whose last segment is the member or case — is
/// qualified, or `None` for a shape not listed in [`Qualification`].
fn qualification(root: &SyntaxNode, at: TextRange) -> Option<Qualification> {
    if !root.text_range().contains_range(at) {
        return None;
    }
    let element = root.covering_element(at);
    // `T<a>.M`: a dotted access off a type application.
    if let Some(dot) = ancestors(&element).find(|n| n.kind() == SyntaxKind::DOT_GET_EXPR)
        && dot.text_range().end() == at.end()
        && let Some(app) = dot
            .first_child()
            .filter(|c| c.kind() == SyntaxKind::TYPE_APP_EXPR)
    {
        let head = app.first_child()?;
        return Some(Qualification::ByType {
            arity: app.children().filter(|c| *c != head).count(),
        });
    }
    let path = match &element {
        // A lone identifier outside any dotted path (`A`, a pattern head).
        NodeOrToken::Token(t) => match t.parent()? {
            lid if lid.kind() == SyntaxKind::LONG_IDENT => lid,
            _ => return Some(Qualification::Bare),
        },
        NodeOrToken::Node(n) if n.kind() == SyntaxKind::LONG_IDENT => n.clone(),
        NodeOrToken::Node(n) => n.children().find(|c| c.kind() == SyntaxKind::LONG_IDENT)?,
    };
    let segments = path
        .children_with_tokens()
        .filter_map(NodeOrToken::into_token)
        .filter(|t| t.kind() == SyntaxKind::IDENT_TOK)
        .count();
    Some(if segments > 1 {
        Qualification::ByType { arity: 0 }
    } else {
        Qualification::Bare
    })
}

/// The generic arity a `TYPE_DEFN` declares: its type-parameter declarations.
pub(super) fn type_arity(defn: &SyntaxNode) -> usize {
    defn.children()
        .filter(|n| n.kind() == SyntaxKind::TYPAR_DECLS)
        .flat_map(|decls| decls.children())
        .filter(|n| n.kind() == SyntaxKind::TYPAR_DECL)
        .count()
}

/// Why attached `///` lines yield no documentation tree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SourceRenderError {
    /// The lines are all blank: FCS's `XmlDoc.IsEmpty`, which tooling shows
    /// as no documentation.
    Blank,
    /// The elaborated text is not well-formed XML (FCS reports FS3390 for it
    /// under `--warnon:3390`); what tooling shows for it is not established.
    Malformed(String),
    /// The elaborated text nests deeper than the renderer's bound.
    TooDeep,
}

/// The `<member>` documentation tree of attached `///` lines, exactly as a
/// built assembly's `.xml` would carry it for the same declaration.
pub fn member_element(lines: &[String]) -> Result<DocElement, SourceRenderError> {
    if is_blank(lines) {
        return Err(SourceRenderError::Blank);
    }
    let text = member_text(&elaborate(lines));
    let doc = parse_bounded(&text).map_err(|e| match e {
        BoundedParseError::TooDeep => SourceRenderError::TooDeep,
        BoundedParseError::Xml(e) => SourceRenderError::Malformed(e.to_string()),
    })?;
    DocElement::from_roxmltree(doc.root_element()).map_err(|TooDeep| SourceRenderError::TooDeep)
}

/// The documentation of project-local resolutions across a project's files:
/// the per-file token indexes, built on demand, and the signature pairing that
/// decides whose doc FCS shows.
///
/// FCS keeps an implementation's and its signature's docs on two symbols. The
/// implementation's `Val` shows its own doc, or the signature's when its own is
/// blank; a use in another file binds the signature's `Val`, which shows the
/// signature's doc only. So a resolution into a signature file is answered from
/// the signature; one into its own (paired) implementation file from the
/// implementation when that doc is not blank, and otherwise from the signature
/// declaration FCS pairs it with (`xml_doc::pairing`); one from another file into
/// such an implementation from that signature declaration alone.
pub struct ProjectDocs<'a> {
    files: &'a [ProjectFile],
    resolved: &'a ResolvedProject,
    env: &'a AssemblyEnv,
    partners: Vec<Option<usize>>,
    indexes: HashMap<usize, SourceDocIndex>,
    declarations: HashMap<usize, Declarations>,
}

impl<'a> ProjectDocs<'a> {
    /// `resolved` must be a fold of (a prefix of) `files` against `env`.
    pub fn new(
        files: &'a [ProjectFile],
        resolved: &'a ResolvedProject,
        env: &'a AssemblyEnv,
    ) -> Self {
        ProjectDocs {
            files,
            resolved,
            env,
            partners: signature_partners(files),
            indexes: HashMap::new(),
            declarations: HashMap::new(),
        }
    }

    /// The documentation of what `res`, the occurrence at `at` in Compile-order
    /// file `from`, resolves to — `None` when it does not resolve to a binder
    /// of the project's own sources.
    pub fn doc(&mut self, from: usize, at: TextRange, res: Resolution) -> Option<SourceDoc> {
        let (file, def) = match res {
            Resolution::Local(id) => (from, self.resolved.file(from).def(id)),
            Resolution::Item(_) | Resolution::EarlierFileType { .. } => {
                self.resolved.item_def(res)?
            }
            Resolution::Entity(_)
            | Resolution::Member { .. }
            | Resolution::UnionCase { .. }
            | Resolution::Deferred(_)
            | Resolution::Unresolved => return None,
        };
        let def = &Binder::of(def, self.env);
        let project_file = self.files.get(file)?;
        if !project_file
            .recovery
            .clean_through(project_file.file.syntax())
        {
            return Some(SourceDoc::Declined(SourceDocDecline::ParseErrors));
        }
        let signature = match project_file.file {
            SourceFile::Impl(_) => self.partners.get(file).copied().flatten(),
            SourceFile::Sig(_) => None,
        };
        let index = self
            .indexes
            .entry(file)
            .or_insert_with(|| SourceDocIndex::new(project_file.file.syntax()));
        let at_definition = file == from && at == def.range;
        if matches!(
            def.kind,
            DefKind::Member | DefKind::UnionCase | DefKind::EnumCase
        ) && !at_definition
        {
            let declaring = index.type_defn_of(def).map(|d| type_arity(&d));
            match self
                .files
                .get(from)
                .and_then(|f| qualification(f.file.syntax(), at))
            {
                Some(Qualification::Bare) => {}
                Some(Qualification::ByType { arity }) if Some(arity) == declaring => {}
                Some(Qualification::ByType { .. }) => {
                    return Some(SourceDoc::Declined(
                        SourceDocDecline::QualifierArityMismatch,
                    ));
                }
                None => {
                    return Some(SourceDoc::Declined(SourceDocDecline::UnmodelledOccurrence));
                }
            }
        }
        if def.kind == DefKind::Type && !at_definition {
            let declared = index.type_defn_of(def).map(|d| type_arity(&d));
            let occurrence = self
                .files
                .get(from)
                .and_then(|f| classify_type_occurrence(f.file.syntax(), at));
            let decline = |why| Some(SourceDoc::Declined(why));
            match occurrence {
                None => return decline(SourceDocDecline::UnmodelledOccurrence),
                Some(
                    TypeOccurrence::Type { arity }
                    | TypeOccurrence::Qualifier { arity, .. }
                    | TypeOccurrence::Constructor { arity },
                ) if Some(arity) != declared => {
                    return decline(SourceDocDecline::ArityMismatch);
                }
                Some(TypeOccurrence::Type { .. }) => {}
                Some(TypeOccurrence::Qualifier { member, .. }) => {
                    if !index.type_declares(def, &member) {
                        return decline(SourceDocDecline::MemberNotDeclared);
                    }
                }
                // FCS binds a constructor here, not the type. Which one, and
                // with which doc, takes overload resolution (explicit `new`s,
                // augmentations, a struct's generated parameterless one) — and
                // a constructor's doc is almost always empty, so declining
                // shows what FCS would in nearly every case.
                Some(TypeOccurrence::Constructor { .. }) => {
                    return decline(SourceDocDecline::ConstructorCall);
                }
            }
        }
        let own = index.doc_for(def);
        let Some(signature) = signature else {
            return Some(own);
        };
        // The implementation's own doc, unless it is blank; a use in another
        // file binds the signature's symbol, whose doc is the signature's.
        if file == from && !matches!(&own, SourceDoc::Attached(lines) if is_blank(lines)) {
            return Some(own);
        }
        Some(match self.partner(file, signature, def) {
            Ok(Pairing::Paired(partner)) => self.doc_in(signature, &partner),
            Ok(Pairing::NoPartner) if file == from => own,
            Ok(Pairing::NoPartner | Pairing::Ambiguous) => {
                SourceDoc::Declined(SourceDocDecline::SignaturePairingAmbiguous)
            }
            Ok(Pairing::Unmodelled) => {
                SourceDoc::Declined(SourceDocDecline::SignatureSurfaceUnmodelled)
            }
            Err(why) => SourceDoc::Declined(why),
        })
    }

    /// Whom FCS pairs `def`, a binder of implementation file `file`, with in
    /// its signature, file `signature`.
    fn partner(
        &mut self,
        file: usize,
        signature: usize,
        def: &Binder,
    ) -> Result<Pairing, SourceDocDecline> {
        let sig_file = &self.files[signature];
        if !sig_file.recovery.clean_through(sig_file.file.syntax()) {
            return Err(SourceDocDecline::ParseErrors);
        }
        for f in [file, signature] {
            let root = self.files[f].file.syntax();
            self.declarations
                .entry(f)
                .or_insert_with(|| Declarations::new(root));
        }
        Ok(pairing::pair(
            self.files[file].file.syntax(),
            def,
            &self.declarations[&file],
            &self.declarations[&signature],
        ))
    }

    /// The doc of `def`, a binder of file `file`.
    fn doc_in(&mut self, file: usize, def: &Binder) -> SourceDoc {
        let root = self.files[file].file.syntax();
        self.indexes
            .entry(file)
            .or_insert_with(|| SourceDocIndex::new(root))
            .doc_for(def)
    }
}

#[cfg(test)]
mod tests {
    //! FCS-free properties of the collector and the elaboration. What FCS
    //! attaches is pinned by the `xml_doc_source_diff` differential; these
    //! pin what holds whatever FCS does — chiefly that a doc shown is made of
    //! the source's own `///` lines, never anything else.

    use super::*;
    use borzoi_cst::parser::parse;
    use borzoi_cst::syntax::{AstNode, ImplFile};
    use borzoi_sema::{AssemblyEnv, ProjectItems, SyntaxRecovery, resolve_file};
    use proptest::prelude::*;

    /// Every binder the walk interned in `src`, one per definition site,
    /// with the doc we would attach to it. (A binder need not carry a
    /// resolution at its own range: a static member does not.)
    fn docs_of(src: &str) -> Vec<(String, SourceDoc)> {
        #[expect(
            clippy::disallowed_methods,
            reason = "a test's parse of its own fixture"
        )]
        let parse = parse(src);
        let recovery = SyntaxRecovery::of(&parse);
        let file = ImplFile::cast(parse.root).expect("impl root");
        let env = AssemblyEnv::default();
        let resolved = resolve_file(&file, &ProjectItems::default(), &env, &recovery);
        let index = SourceDocIndex::new(file.syntax());
        let mut defs: Vec<&Def> = resolved.defs().collect();
        defs.sort_by_key(|d| d.range.start());
        defs.dedup_by_key(|d| d.range);
        defs.into_iter()
            .map(|d| {
                let binder = Binder::of(d, &env);
                (binder.spelling.clone(), index.doc_for(&binder))
            })
            .collect()
    }

    fn doc_of(src: &str, name: &str) -> SourceDoc {
        docs_of(src)
            .into_iter()
            .find(|(n, _)| n == name)
            .unwrap_or_else(|| panic!("no definition of {name}"))
            .1
    }

    fn attached(lines: &[&str]) -> SourceDoc {
        SourceDoc::Attached(lines.iter().map(|l| l.to_string()).collect())
    }

    #[test]
    fn three_slashes_exactly_make_a_doc_line() {
        assert_eq!(doc_line_text("/// a"), Some(" a"));
        assert_eq!(doc_line_text("///"), Some(""));
        assert_eq!(doc_line_text("///<summary>"), Some("<summary>"));
        assert_eq!(doc_line_text("//// a"), None);
        assert_eq!(doc_line_text("// a"), None);
        assert_eq!(doc_line_text("#!/usr/bin/env"), None);
        // A slash past the fourth position is text.
        assert_eq!(doc_line_text("/// <summary/>"), Some(" <summary/>"));
    }

    /// The text after a doc comment's slashes, read apart from
    /// [`doc_line_text`]: the comment opens with exactly three `/` bytes.
    fn model_doc_line_text(comment: &str) -> Option<&str> {
        let slashes = comment.bytes().take_while(|&b| b == b'/').count();
        (slashes == 3).then(|| &comment[3..])
    }

    /// Every string of up to `n` characters over `alphabet`.
    fn strings_over(alphabet: &[char], n: usize) -> Vec<String> {
        let mut all = vec![String::new()];
        let mut last = vec![String::new()];
        for _ in 0..n {
            last = last
                .iter()
                .flat_map(|s| alphabet.iter().map(move |c| format!("{s}{c}")))
                .collect();
            all.extend(last.iter().cloned());
        }
        all
    }

    #[test]
    fn doc_line_text_takes_exactly_three_slashes_on_every_short_comment() {
        for comment in strings_over(&['/', ' ', 'a', '<'], 6) {
            assert_eq!(
                doc_line_text(&comment),
                model_doc_line_text(&comment),
                "{comment:?}"
            );
        }
    }

    #[test]
    fn elaboration_wraps_text_and_passes_xml_through() {
        let lines = |ls: &[&str]| ls.iter().map(|l| l.to_string()).collect::<Vec<_>>();
        assert_eq!(
            elaborate(&lines(&[" a < b", " c"])),
            lines(&["<summary>", " a &lt; b", " c", "</summary>"])
        );
        assert_eq!(
            elaborate(&lines(&["", "  ", " <summary>x</summary>", "y"])),
            lines(&[" <summary>x</summary>", "y"])
        );
        assert_eq!(elaborate(&lines(&["", "   "])), Vec::<String>::new());
        // Only spaces are trimmed: a tab-led line is text.
        assert_eq!(
            elaborate(&lines(&["\t<b/>"])),
            lines(&["<summary>", "\t&lt;b/&gt;", "</summary>"])
        );
        // Leading blank lines are dropped before text is wrapped too.
        assert_eq!(
            elaborate(&lines(&["", "  ", " a"])),
            lines(&["<summary>", " a", "</summary>"])
        );
        // Each of XML's five special characters is escaped.
        assert_eq!(
            elaborate(&lines(&[" a & \"b\" 'c' <d>"])),
            lines(&[
                "<summary>",
                " a &amp; &quot;b&quot; &apos;c&apos; &lt;d&gt;",
                "</summary>"
            ])
        );
        // Any other character, a multi-byte one included, is kept whole.
        assert_eq!(
            elaborate(&lines(&[" λ < é"])),
            lines(&["<summary>", " λ &lt; é", "</summary>"])
        );
    }

    /// FCS's elaboration read apart from [`elaborate`]: skip the lines that
    /// are spaces only; XML verbatim when the first kept line opens with `<`
    /// after its spaces, else each line escaped inside `<summary>`.
    fn model_elaborate(lines: &[String]) -> Vec<String> {
        let kept: Vec<String> = lines
            .iter()
            .skip_while(|l| l.chars().all(|c| c == ' '))
            .cloned()
            .collect();
        let Some(first) = kept.first() else {
            return Vec::new();
        };
        if first.trim_start_matches(' ').starts_with('<') {
            return kept;
        }
        let escaped = kept.iter().map(|l| {
            l.replace('&', "&amp;")
                .replace('<', "&lt;")
                .replace('>', "&gt;")
                .replace('"', "&quot;")
                .replace('\'', "&apos;")
        });
        std::iter::once("<summary>".to_string())
            .chain(escaped)
            .chain(std::iter::once("</summary>".to_string()))
            .collect()
    }

    #[test]
    fn elaboration_agrees_with_fcs_on_every_short_list_of_short_lines() {
        let alphabet = [' ', '\t', 'a', 'λ', '<', '>', '&', '"', '\''];
        let short = strings_over(&alphabet, 2);
        let mut lists: Vec<Vec<String>> = vec![Vec::new()];
        lists.extend(short.iter().map(|l| vec![l.clone()]));
        for a in &short {
            for b in &short {
                lists.push(vec![a.clone(), b.clone()]);
            }
        }
        for lines in lists {
            assert_eq!(elaborate(&lines), model_elaborate(&lines), "{lines:?}");
        }
    }

    #[test]
    fn the_collector_follows_fcs_on_comments_between_doc_lines() {
        assert_eq!(
            doc_of("module M\n/// a\n// c\n/// b\nlet v = 1\n", "v"),
            attached(&[" b"])
        );
        assert_eq!(
            doc_of("module M\n/// a\n(* c *)\nlet v = 1\n", "v"),
            attached(&[" a"])
        );
        assert_eq!(doc_of("module M\nlet v = 1\n", "v"), attached(&[]));
        // A block comment arms the break as a line comment does; the block
        // after the break keeps every line, and a comment after it with no
        // doc line following breaks nothing.
        assert_eq!(
            doc_of(
                "module M\n/// a\n(* c *)\n/// b\n/// c\n// trailing\nlet v = 1\n",
                "v"
            ),
            attached(&[" b", " c"])
        );
        // A second break is taken as the first was.
        assert_eq!(
            doc_of(
                "module M\n/// a\n// c\n/// b\n// c\n/// e\nlet v = 1\n",
                "v"
            ),
            attached(&[" e"])
        );
        // A line ended by `\r\n` is a doc line as one ended by `\n` is.
        assert_eq!(
            doc_of("module M\r\n/// a\r\nlet v = 1\r\n", "v"),
            attached(&[" a"])
        );
    }

    #[test]
    fn unmodelled_trivia_declines() {
        for comment in ["(* x (*) y *)", "(* x(*)y *)"] {
            assert_eq!(
                doc_of(&format!("module M\n/// a\n{comment}\nlet v = 1\n"), "v"),
                SourceDoc::Declined(SourceDocDecline::BlockCommentGrabPoint),
                "{comment}"
            );
        }
        // An `<inheritdoc` element, however it is written.
        for line in [
            "/// <inheritdoc/>",
            "///<inheritdoc/>",
            "/// <inheritdoc cref=\"T:M.T\"/>",
        ] {
            assert_eq!(
                doc_of(&format!("module M\n{line}\nlet v = 1\n"), "v"),
                SourceDoc::Declined(SourceDocDecline::InheritDoc),
                "{line}"
            );
        }
        assert_eq!(
            doc_of("module M\n/// a\rlet v = 1\n", "v"),
            SourceDoc::Declined(SourceDocDecline::LoneCarriageReturn)
        );
        assert_eq!(
            doc_of("module M\n/// a\n# 3 \"x.fs\"\nlet v = 1\n", "v"),
            SourceDoc::Declined(SourceDocDecline::LineDirective)
        );
        for directive in ["#light \"on\"", "#indent \"on\""] {
            assert_eq!(
                doc_of(&format!("module M\n/// a\n{directive}\nlet v = 1\n"), "v"),
                SourceDoc::Declined(SourceDocDecline::LexerDirective),
                "{directive}"
            );
        }
        // Another directive is a token like any other: the block after it is
        // the declaration's.
        assert_eq!(
            doc_of("module M\n#r \"x.dll\"\n/// a\nlet v = 1\n", "v"),
            attached(&[" a"])
        );
    }

    #[test]
    fn a_block_at_the_start_of_the_file_is_collected() {
        assert_eq!(doc_of("/// top\nlet v = 1\n", "v"), attached(&[" top"]));
    }

    #[test]
    fn self_identifiers_and_parameters_carry_no_doc() {
        let src = "module M\ntype T() as self =\n    /// m\n    member x.M (p: int) = p\n";
        assert_eq!(doc_of(src, "self"), attached(&[]));
        assert_eq!(doc_of(src, "x"), attached(&[]));
        assert_eq!(doc_of(src, "p"), attached(&[]));
        // A parameter takes no doc even from a doc line right before it.
        let src = "module M\ntype T() =\n    member _.M (\n        /// q\n        p: int) = p\n";
        assert_eq!(doc_of(src, "p"), attached(&[]));
        // The receiver of a property with explicit accessors.
        let src = "module M\ntype K() =\n    /// m\n    member x.P with get () = 1 and set (v: int) = ()\n";
        assert_eq!(doc_of(src, "x"), attached(&[]));
    }

    /// A line or lines of trivia before a declaration.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum Trivia {
        /// `/// d<i>`, its text numbered by its position `i`.
        Doc,
        /// `///`, an empty doc line.
        EmptyDoc,
        /// `/// d<i>` ended by a lone carriage return, then a space and the
        /// line's ending, so what follows starts a line of its own. (Text
        /// right after the carriage return is on the comment's line to the
        /// parser, which may then build the declaration another way: that is
        /// the grab rules' question, not the collector's.)
        DocLoneCr,
        /// `///<inheritdoc/>`, with no space after the slashes.
        InheritDoc,
        /// `/// <inheritdoc cref="T:M.T"/>`.
        InheritDocCref,
        /// `//// four`, an ordinary comment.
        FourSlashes,
        /// `// c`.
        LineComment,
        /// `(* c *)`.
        BlockComment,
        /// `(*(*)*)`, a block comment holding a grab point.
        BlockGrab,
        /// An empty line.
        Blank,
        /// A line of spaces.
        Spaces,
        /// `# 3 "x.fs"`.
        LineDirective,
        /// `#light "on"`.
        Light,
        /// `#indent "on"`.
        Indent,
        /// `#r "x.dll"`, a directive that is a token like any other.
        Reference,
        /// `#if X`, a doc line and an ordinary comment, `#endif`: a dead
        /// region.
        DeadRegion,
        /// `#if !X`, `/// d<i>`, `#endif`: a doc line in a live region.
        LiveDoc,
    }

    const TRIVIA: &[Trivia] = &[
        Trivia::Doc,
        Trivia::EmptyDoc,
        Trivia::DocLoneCr,
        Trivia::InheritDoc,
        Trivia::InheritDocCref,
        Trivia::FourSlashes,
        Trivia::LineComment,
        Trivia::BlockComment,
        Trivia::BlockGrab,
        Trivia::Blank,
        Trivia::Spaces,
        Trivia::LineDirective,
        Trivia::Light,
        Trivia::Indent,
        Trivia::Reference,
        Trivia::DeadRegion,
        Trivia::LiveDoc,
    ];

    /// The trivia the collector's state machine turns on: doc lines with
    /// text and without, and ordinary comments of each kind.
    const STATE_TRIVIA: &[Trivia] = &[
        Trivia::Doc,
        Trivia::EmptyDoc,
        Trivia::FourSlashes,
        Trivia::LineComment,
        Trivia::BlockComment,
    ];

    /// The declarations a block is grabbed by: each source line, and the
    /// name whose doc is read.
    const DECLARATIONS: &[(&str, &str)] = &[
        ("let v = 1", "v"),
        ("type T = int", "T"),
        ("exception E of string", "E"),
        ("[<System.Obsolete>]\nlet w = 1", "w"),
    ];

    /// The source of `trivia` before `declaration`, after a `module M`
    /// header or at the start of the file, every line ended by `eol`.
    fn trivia_source(trivia: &[Trivia], declaration: &str, header: bool, eol: &str) -> String {
        let mut src = if header {
            format!("module M{eol}")
        } else {
            String::new()
        };
        for (i, t) in trivia.iter().enumerate() {
            let lines: Vec<String> = match t {
                Trivia::Doc => vec![format!("/// d{i}")],
                Trivia::EmptyDoc => vec!["///".into()],
                Trivia::DocLoneCr => vec![format!("/// d{i}\r ")],
                Trivia::InheritDoc => vec!["///<inheritdoc/>".into()],
                Trivia::InheritDocCref => vec!["/// <inheritdoc cref=\"T:M.T\"/>".into()],
                Trivia::FourSlashes => vec!["//// four".into()],
                Trivia::LineComment => vec!["// c".into()],
                Trivia::BlockComment => vec!["(* c *)".into()],
                Trivia::BlockGrab => vec!["(*(*)*)".into()],
                Trivia::Blank => vec![String::new()],
                Trivia::Spaces => vec!["   ".into()],
                Trivia::LineDirective => vec!["# 3 \"x.fs\"".into()],
                Trivia::Light => vec!["#light \"on\"".into()],
                Trivia::Indent => vec!["#indent \"on\"".into()],
                Trivia::Reference => vec!["#r \"x.dll\"".into()],
                Trivia::DeadRegion => {
                    vec![
                        "#if X".into(),
                        "/// dead".into(),
                        "// c".into(),
                        "#endif".into(),
                    ]
                }
                Trivia::LiveDoc => vec!["#if !X".into(), format!("/// d{i}"), "#endif".into()],
            };
            for line in lines {
                src.push_str(&line);
                src.push_str(eol);
            }
        }
        src.push_str(&declaration.replace('\n', eol));
        src.push_str(eol);
        src
    }

    /// What FCS's collector attaches for `trivia` before a declaration's grab
    /// token, read off the module docs apart from the token walk: a doc line
    /// is saved; an ordinary or block comment after saved lines arms a
    /// delayed break, which the next doc line takes, giving the saved lines
    /// away; the declines are the first unmodelled construct met. A
    /// directive that is a token ends the run: only the trivia after the last
    /// one count, and when that last one is a `#light`/`#indent` (which FCS's
    /// lexer consumes without a grab point) the collector declines first of
    /// all.
    fn model_collect(trivia: &[Trivia]) -> SourceDoc {
        let decline = |why| SourceDoc::Declined(why);
        let token = trivia
            .iter()
            .rposition(|t| matches!(t, Trivia::Light | Trivia::Indent | Trivia::Reference));
        if token.is_some_and(|i| trivia[i] != Trivia::Reference) {
            return decline(SourceDocDecline::LexerDirective);
        }
        let mut lines: Vec<String> = Vec::new();
        let mut delayed = false;
        for (i, t) in trivia.iter().enumerate().skip(token.map_or(0, |i| i + 1)) {
            let line = match t {
                Trivia::Doc | Trivia::LiveDoc => format!(" d{i}"),
                Trivia::EmptyDoc => String::new(),
                Trivia::InheritDoc => "<inheritdoc/>".to_string(),
                Trivia::InheritDocCref => " <inheritdoc cref=\"T:M.T\"/>".to_string(),
                Trivia::DocLoneCr => return decline(SourceDocDecline::LoneCarriageReturn),
                Trivia::BlockGrab => return decline(SourceDocDecline::BlockCommentGrabPoint),
                Trivia::LineDirective => return decline(SourceDocDecline::LineDirective),
                Trivia::FourSlashes | Trivia::LineComment | Trivia::BlockComment => {
                    delayed |= !lines.is_empty();
                    continue;
                }
                Trivia::Blank | Trivia::Spaces | Trivia::DeadRegion => continue,
                Trivia::Light | Trivia::Indent | Trivia::Reference => {
                    unreachable!("the run starts after the last directive token")
                }
            };
            if delayed {
                lines.clear();
                delayed = false;
            }
            lines.push(line);
        }
        if lines.iter().any(|l| l.contains("<inheritdoc")) {
            decline(SourceDocDecline::InheritDoc)
        } else {
            SourceDoc::Attached(lines)
        }
    }

    /// Where the trivia sits: before which declaration (and the name whose
    /// doc is read), after a `module M` header or at the start of the file,
    /// and with which line ending.
    type Form = (&'static str, &'static str, bool, &'static str);

    /// Every [`Form`]: each declaration, with a header and without, with
    /// each line ending.
    fn forms() -> Vec<Form> {
        let mut forms = Vec::new();
        for &(declaration, name) in DECLARATIONS {
            for header in [true, false] {
                for eol in ["\n", "\r\n"] {
                    forms.push((declaration, name, header, eol));
                }
            }
        }
        forms
    }

    /// The collector's answer for `trivia` in `form`, held to
    /// [`model_collect`].
    fn check_collects(trivia: &[Trivia], (declaration, name, header, eol): Form) {
        let src = trivia_source(trivia, declaration, header, eol);
        assert_eq!(
            doc_of(&src, name),
            model_collect(trivia),
            "{trivia:?}\n{src:?}"
        );
    }

    /// Every sequence of up to `n` of `alphabet`.
    fn sequences(alphabet: &[Trivia], n: usize) -> Vec<Vec<Trivia>> {
        let mut all = vec![Vec::new()];
        let mut last = vec![Vec::new()];
        for _ in 0..n {
            last = last
                .iter()
                .flat_map(|s: &Vec<Trivia>| {
                    alphabet.iter().map(move |t| {
                        let mut s = s.clone();
                        s.push(*t);
                        s
                    })
                })
                .collect();
            all.extend(last.iter().cloned());
        }
        all
    }

    /// Every sequence of up to four doc lines, with text and without, and
    /// ordinary comments of each kind: long enough for a block, a break taken
    /// by a second block, and a break armed after it (the fixtures of
    /// `the_collector_follows_fcs_on_comments_between_doc_lines` take a
    /// second break). The state machine reads only the
    /// trivia, so one form serves.
    #[test]
    fn the_collector_agrees_with_the_model_on_every_short_comment_sequence() {
        let form = forms()[0];
        for trivia in sequences(STATE_TRIVIA, 4) {
            check_collects(&trivia, form);
        }
    }

    /// No trivia, and each kind of trivia alone, in every form.
    #[test]
    fn the_collector_agrees_with_the_model_on_every_trivia_in_every_form() {
        for trivia in sequences(TRIVIA, 1) {
            for form in forms() {
                check_collects(&trivia, form);
            }
        }
    }

    /// Every pair of trivia of every kind, the declines and directives
    /// among them, with each line ending; the declaration and header turn
    /// with the pair.
    #[test]
    fn the_collector_agrees_with_the_model_on_every_pair_of_trivia() {
        let forms = forms();
        for (i, trivia) in sequences(TRIVIA, 2).iter().enumerate() {
            for eol in ["\n", "\r\n"] {
                let (declaration, name, header, _) = forms[i % forms.len()];
                check_collects(trivia, (declaration, name, header, eol));
            }
        }
    }

    proptest! {
        /// Longer runs of trivia of every kind, in any form.
        #[test]
        fn the_collector_agrees_with_the_model_on_long_trivia(
            trivia in proptest::collection::vec(proptest::sample::select(TRIVIA), 0..10),
            form in proptest::sample::select(forms()),
        ) {
            check_collects(&trivia, form);
        }
    }

    /// Source lines for the panic-freedom / provenance property: declarations,
    /// doc and ordinary comments, directives, and fragments that do not parse.
    const LINES: &[&str] = &[
        "/// doc",
        "///",
        "/// <summary>s</summary>",
        "//// four",
        "// c",
        "(* b *)",
        "(* (*) *)",
        "#if X",
        "#else",
        "#endif",
        "let v = 1",
        "let f x = x",
        "let rec g x = h x",
        "and h x = g x",
        "and",
        "type T = int",
        "type U =",
        "    | A",
        "    | B of int",
        "    C",
        "and Q = string",
        "exception E of string",
        "[<System.Obsolete>]",
        "let (|P|_|) x = Some x",
        "let a, b = 1, 2",
        "type K() as self =",
        "    member x.M = 1",
        "    static member S = 1",
        "    let y = 1",
        "let o () =",
        "    let z = 1",
        "    z",
        "  ) = (",
        "\t",
        "",
    ];

    proptest! {
        /// Whatever the source — well-formed or not — every attached line is
        /// the text of one of the source's own `///` comments, and the lines of
        /// one doc are distinct comments in source order: a doc is never made
        /// of anything else.
        #[test]
        fn attached_lines_are_the_sources_own_doc_comments(
            lines in proptest::collection::vec(proptest::sample::select(LINES), 0..24),
            crlf in any::<bool>(),
        ) {
            let src = format!("module M\n{}\n", lines.join(if crlf { "\r\n" } else { "\n" }));
            #[expect(clippy::disallowed_methods, reason = "a test's parse of its own fixture")]
            let parse = parse(&src);
            let comments: Vec<(usize, String)> = parse
                .root
                .tokens_where(|k| k == SyntaxKind::LINE_COMMENT)
                .filter_map(|t| {
                    model_doc_line_text(t.text())
                        .map(|l| (usize::from(t.fcs_range().start()), l.to_string()))
                })
                .collect();
            for (name, doc) in docs_of(&src) {
                let SourceDoc::Attached(attached) = doc else { continue };
                // Some increasing run of doc comments spells exactly these lines.
                let mut from = 0;
                for line in &attached {
                    let found = comments[from..].iter().position(|(_, c)| c == line);
                    prop_assert!(found.is_some(), "{name}: {line:?} is no doc comment of\n{src}");
                    from += found.unwrap() + 1;
                }
            }
        }
    }
}
