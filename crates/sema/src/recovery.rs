//! Track where the parser had to recover from invalid input. A declaration can
//! still look complete if the parser skipped unexpected text beside it. Keep
//! the recovery spans with the tree so inference knows when to withhold an
//! answer.

use crate::FcsRange as _;
use std::sync::Arc;

use std::collections::HashSet;

use borzoi_cst::language_version::LanguageVersion;
use borzoi_cst::parser::{FileKind, Parse};
use borzoi_cst::syntax::{SyntaxKind, SyntaxNode, SyntaxToken};
use borzoi_cst::syntax::{TextRange, TextSize};

/// What the parser reported about recovery in one file. Build this from the
/// same parse as your [`crate::ProjectFile`].
///
/// An empty list of reported errors tells inference that the parser didn't have
/// to recover. If you lost the error list, use [`Self::Unretained`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SyntaxRecovery {
    /// Recovery errors for this parse. An empty list means there were none.
    Reported(Arc<[TextRange]>),
    /// The caller didn't keep the recovery errors. No declaration is known to
    /// be intact.
    Unretained {
        /// Whether the parse recovered anywhere, which every reading of one
        /// parse agrees on ([`Self::parse_recovered`]).
        recovered: bool,
    },
}

impl SyntaxRecovery {
    /// Whether the parse recovered anywhere. Every reading of one parse says
    /// the same, so resolution may read this and stay the same under any of
    /// them.
    pub fn parse_recovered(&self) -> bool {
        match self {
            SyntaxRecovery::Reported(errors) => !errors.is_empty(),
            SyntaxRecovery::Unretained { recovered } => *recovered,
        }
    }

    /// [`Self::Unretained`] for `parse`.
    pub fn unretained(parse: &Parse) -> Self {
        SyntaxRecovery::Unretained {
            recovered: parse.recovery_errors().next().is_some(),
        }
    }

    /// Collect recovery errors from the parse that produced your tree. Warnings
    /// and [language-version
    /// errors](borzoi_cst::parser::DiagnosticClass::Legality) don't count,
    /// since the parser still understood the construct.
    pub fn of(parse: &Parse) -> Self {
        SyntaxRecovery::Reported(
            parse
                .recovery_errors()
                .map(|e| {
                    // `TextRange::new` panics on an inverted span, and this runs
                    // inside a language server on whatever the user is halfway
                    // through typing — so the range is *normalised* rather than
                    // trusted. Only the start is read, so an inverted or
                    // saturated span still lands in the right declaration.
                    let start = TextSize::new(u32::try_from(e.span.start).unwrap_or(u32::MAX));
                    let end = TextSize::new(u32::try_from(e.span.end).unwrap_or(u32::MAX));
                    TextRange::new(start.min(end), start.max(end))
                })
                .collect::<Vec<_>>()
                .into(),
        )
    }

    /// Use this if you had to guess the project's F# language version. For
    /// example, strict indentation can change the syntax tree at F# 8 even when
    /// your chosen version reports no errors.
    ///
    /// Pass the same source, conditional compilation symbols and file kind that
    /// produced `parse`. Set `compiler_floor` to the oldest language version
    /// the compiler accepts. Use [`LanguageVersion::MIN`] if you don't know, or
    /// if the compiler's version check is disabled.
    ///
    /// This can reparse the file. It keeps the reported errors only if the tree
    /// and recovery diagnostics are stable from the earlier of the guess and
    /// the compiler floor through [`LanguageVersion::MAX`]. Otherwise it
    /// returns [`Self::Unretained`].
    pub fn of_guessed_version(
        parse: &Parse,
        source: &str,
        symbols: &HashSet<String>,
        file_kind: FileKind,
        compiler_floor: LanguageVersion,
    ) -> Self {
        let versions = parse.lang.min(compiler_floor)..=LanguageVersion::MAX;
        if borzoi_cst::parser::diagnostics_are_invariant_over(source, symbols, file_kind, versions)
        {
            SyntaxRecovery::of(parse)
        } else {
            SyntaxRecovery::unretained(parse)
        }
    }

    /// Use this when you only need name resolution. This skips the extra checks
    /// for a guessed language version and leaves recovery information
    /// unavailable for later inference.
    pub fn without_inference(parse: &Parse) -> Self {
        SyntaxRecovery::unretained(parse)
    }

    /// Was the entire file up to the end of `node` free of parser recovery? Use
    /// this when earlier errors could affect the node. For example, an extra
    /// `)` in a function header can make a local `let` look like a new
    /// top-level declaration.
    pub fn clean_through(&self, node: &SyntaxNode) -> bool {
        match self {
            SyntaxRecovery::Unretained { .. } => false,
            SyntaxRecovery::Reported(spans) => {
                let end = node.text_range().end();
                spans.iter().all(|span| span.start() >= end)
            }
        }
    }

    /// Return the dot in an unfinished member access such as `s.` if that dot
    /// caused the first recovery in the file. Completion can still ask for the
    /// type of `s` in this case. Returns `None` for any other first error, or
    /// if there are no recorded errors.
    pub fn first_is_trailing_dot(&self, root: &SyntaxNode) -> Option<SyntaxToken> {
        let SyntaxRecovery::Reported(spans) = self else {
            return None;
        };
        let first = spans.iter().min_by_key(|s| (s.start(), s.end()))?;
        let dot = match root.token_at_offset(first.start()) {
            borzoi_cst::syntax::TokenAtOffset::None => return None,
            borzoi_cst::syntax::TokenAtOffset::Single(t) => t,
            borzoi_cst::syntax::TokenAtOffset::Between(_, right) => right,
        };
        let path = dot.parent()?;
        let is_trailing_dot = dot.kind() == SyntaxKind::DOT_TOK
            && dot.fcs_range() == *first
            && path.kind() == SyntaxKind::LONG_IDENT
            && path.last_token().is_some_and(|last| last == dot)
            && path.parent().is_some_and(|access| {
                matches!(
                    access.kind(),
                    SyntaxKind::LONG_IDENT_EXPR | SyntaxKind::DOT_GET_EXPR
                )
            });
        is_trailing_dot.then_some(dot)
    }

    /// Can we use `node` as written? This accepts nodes in intact declarations
    /// and nodes ending before an unfinished member access such as `s.` when
    /// that dot caused the first recovery.
    pub fn node_is_intact(&self, node: &SyntaxNode) -> bool {
        if self.declaration_is_intact(node) {
            return true;
        }
        let Some(root) = node.ancestors().last() else {
            return false;
        };
        self.first_is_trailing_dot(&root)
            .is_some_and(|dot| node.text_range().end() <= dot.fcs_range().start())
    }

    /// Was the file free of parser recovery before this byte offset? Returns
    /// `false` if recovery information is unavailable.
    pub fn clean_before(&self, offset: TextSize) -> bool {
        match self {
            SyntaxRecovery::Unretained { .. } => false,
            SyntaxRecovery::Reported(spans) => spans.iter().all(|span| span.start() >= offset),
        }
    }

    /// Did the parser read the enclosing declaration without recovery? This
    /// checks for skipped text beside the declaration too. Returns `false` if
    /// recovery information is unavailable.
    pub fn declaration_is_intact(&self, node: &SyntaxNode) -> bool {
        let spans = match self {
            SyntaxRecovery::Unretained { .. } => return false,
            // The overwhelmingly common case, and the reason this is affordable
            // to ask per annotation node: a file that parsed clean answers
            // without touching the tree at all.
            SyntaxRecovery::Reported(spans) if spans.is_empty() => return true,
            SyntaxRecovery::Reported(spans) => spans,
        };
        let extent = declaration_extent(node);
        // An error is *this* declaration's when it starts anywhere in the
        // extent — **closed** at the top, because the boundary offset is
        // genuinely ambiguous and the ambiguity resolves towards declining.
        //
        // Recovery does not always flush junk as loose tokens. It can also
        // hoist it into a fresh sibling *node*, which stops the extent dead at
        // exactly the offset the error is reported at:
        //
        // ```text
        // let v : System.String( = failwith ""
        //   LET_DECL@9..30            // `let v : System.String`
        //   ERROR@30..30 ""
        //   EXPR_DECL@30..45          // `( = failwith ""` — the junk, as a node
        // ```
        //
        // with the error at `30..31`. Read half-open, that error belongs to the
        // `EXPR_DECL` and the binding looks intact; read closed, the binding
        // declines, which is what FCS's FS0010 says it should. The same offset
        // also carries an end-of-file diagnostic when the junk runs to the end
        // of the source.
        //
        // The price is the mirror case — a following declaration whose *own*
        // first token errors also condemns its predecessor. That is a decline,
        // never a commitment, and it is narrow: an error at a declaration's
        // opening offset is overwhelmingly this same hoisted-junk shape rather
        // than an independent failure.
        !spans
            .iter()
            .any(|s| extent.start() <= s.start() && s.start() <= extent.end())
    }
}

impl SyntaxRecovery {
    /// The text of the file rooted at `root` that a recovery may have
    /// mis-parsed or dropped: for each reported error, the declaration it sits
    /// in (or the one before it, for junk flushed out between declarations),
    /// from the start of the declaration before *that* (recovery can hoist a
    /// declaration's junk into a fresh sibling node, which then holds the
    /// error) to the end of its recovery extent. `None` for a clean parse; the
    /// whole file for a reading that kept no spans.
    ///
    /// The regions come back sorted, disjoint and non-adjacent. Linear in the
    /// file, however many errors there are: spans are taken in order against
    /// one pass over the tokens, an error whose declaration is the previous
    /// error's only extends that region, and the walk back from flushed junk
    /// to the declaration before it stops at the previous region.
    pub(crate) fn damaged_regions(&self, root: &SyntaxNode) -> Option<Vec<TextRange>> {
        let spans = match self {
            SyntaxRecovery::Unretained { .. } => return Some(vec![root.text_range()]),
            SyntaxRecovery::Reported(spans) if spans.is_empty() => return None,
            SyntaxRecovery::Reported(spans) => spans,
        };
        let mut sorted: Vec<TextRange> = spans.to_vec();
        sorted.sort_by_key(|s| (s.start(), s.end()));
        let mut regions: Vec<TextRange> = Vec::new();
        let mut last_decl: Option<SyntaxNode> = None;
        let mut tokens = root
            .descendants_with_tokens()
            .filter_map(|el| el.into_token())
            .peekable();
        let mut previous: Option<SyntaxToken> = None;
        for span in sorted {
            // The token at the span's start: the first that reaches past it,
            // or a zero-width one exactly there (the error marker itself).
            while let Some(t) = tokens.peek() {
                let r = t.fcs_range();
                if r.end() < span.start() || (r.end() == span.start() && !r.is_empty()) {
                    previous = tokens.next();
                } else {
                    break;
                }
            }
            let token = tokens.peek().cloned().or_else(|| previous.clone());
            let covered = regions.last().map_or(TextSize::from(0), |r| r.end());
            let region = match damaged_declaration(token, covered) {
                Damaged::Declaration(decl) if last_decl.as_ref() == Some(&decl) => {
                    TextRange::new(span.start(), span.end())
                }
                Damaged::Declaration(decl) => {
                    let start = decl
                        .prev_sibling()
                        .map_or(decl.text_range().start(), |p| p.text_range().start());
                    let end = declaration_extent(&decl).end().max(span.end());
                    last_decl = Some(decl);
                    TextRange::new(start, end)
                }
                Damaged::From(start) => TextRange::new(start.min(span.start()), span.end()),
            };
            regions.push(region);
        }
        // A region can begin before the one found for an earlier error (it
        // starts at its declaration's predecessor), so sort and merge.
        regions.sort_by_key(|r| r.start());
        let mut merged: Vec<TextRange> = Vec::with_capacity(regions.len());
        for region in regions {
            match merged.last_mut() {
                Some(last) if region.start() <= last.end() => *last = last.cover(region),
                _ => merged.push(region),
            }
        }
        Some(merged)
    }
}

/// Where the damage an error span reports begins ([`damaged_declaration`]).
enum Damaged {
    /// In this declaration, from the one before it.
    Declaration(SyntaxNode),
    /// At this offset: no declaration to blame, or the previous region
    /// already covers the declaration before flushed junk.
    From(TextSize),
}

/// The declaration an error damages, given the token at its start: the one
/// the token sits in, or, for junk flushed out between declarations, the one
/// before it. The walk back over junk stops at `covered`, the end of the
/// regions already found, so it never re-crosses text an earlier error
/// accounted for.
fn damaged_declaration(token: Option<SyntaxToken>, covered: TextSize) -> Damaged {
    let Some(token) = token else {
        return Damaged::From(TextSize::from(0));
    };
    let Some(parent) = token.parent() else {
        return Damaged::From(TextSize::from(0));
    };
    if !holds_a_declaration_list(parent.kind()) {
        return Damaged::Declaration(enclosing_declaration(&parent));
    }
    let mut element = token.prev_sibling_or_token();
    while let Some(el) = element {
        if el.text_range().start() < covered {
            return Damaged::From(covered);
        }
        match el {
            borzoi_cst::syntax::NodeOrToken::Node(node) => return Damaged::Declaration(node),
            borzoi_cst::syntax::NodeOrToken::Token(t) => element = t.prev_sibling_or_token(),
        }
    }
    Damaged::From(parent.text_range().start())
}

/// The text a recovery inside `node`'s enclosing declaration can occupy: the
/// declaration's own range, extended forward over the loose tokens that follow
/// it up to the next sibling **node**.
///
/// The extension is what makes the check work at all. Tree construction here is
/// append-only — a finished node is never grown retroactively — so text the
/// parser gives up on after a declaration has closed cannot become part of it.
/// It lands as flat sibling tokens instead:
///
/// ```text
/// LET_DECL@0..60                 // `let v : …KeyValuePair<int, string>`
///   …
/// ERROR@60..61 "."               // the junk, a sibling
/// ERROR@62..63 "="
/// EXPR_DECL@64..75               // recovery restarts here
/// ```
///
/// so the extent is `0..64` and the errors at `60..61` and `62..63` fall in it.
///
/// The enclosing declaration is found by climbing to the last ancestor before a
/// declaration-*list* container. That is coarse in one direction on purpose: a
/// binding nested inside an expression is judged with its whole top-level
/// declaration, and `skip_stray_type_continuation`
/// (`borzoi_cst`'s `parser/decls_recover.rs`) can flush an entire malformed
/// `and`-continuation as one flat token run behind a perfectly clean preceding
/// declaration, which this then blames on that declaration. Both cost
/// coverage; neither can make a decline into a commitment.
fn declaration_extent(node: &SyntaxNode) -> TextRange {
    let decl = enclosing_declaration(node);
    let mut end = decl.text_range().end();
    let mut next = decl.next_sibling_or_token();
    while let Some(sibling) = next {
        match sibling {
            borzoi_cst::syntax::NodeOrToken::Node(_) => break,
            borzoi_cst::syntax::NodeOrToken::Token(t) => {
                end = t.fcs_range().end();
                next = t.next_sibling_or_token();
            }
        }
    }
    TextRange::new(decl.text_range().start(), end)
}

/// The declaration `node` sits in: the highest ancestor that is still a
/// *member* of a declaration list rather than the list itself.
///
/// Falls back to the file root when no container is found, which is the
/// conservative direction — a whole-file extent declines more, never less.
fn enclosing_declaration(node: &SyntaxNode) -> SyntaxNode {
    let mut current = node.clone();
    while let Some(parent) = current.parent() {
        if holds_a_declaration_list(parent.kind()) {
            return current;
        }
        current = parent;
    }
    current
}

/// Whether a node of this kind holds a *list* of declarations or members, each
/// of which is separately trustworthy.
///
/// Anything absent from this set merely makes the extent coarser (the climb
/// continues past it), so a kind added to the grammar later costs coverage
/// rather than soundness.
fn holds_a_declaration_list(kind: SyntaxKind) -> bool {
    matches!(
        kind,
        SyntaxKind::IMPL_FILE
            | SyntaxKind::SIG_FILE
            | SyntaxKind::MODULE_OR_NAMESPACE
            | SyntaxKind::NESTED_MODULE_DECL
            | SyntaxKind::TYPE_DEFNS
            | SyntaxKind::OBJECT_MODEL_REPR
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use borzoi_cst::parser::parse;
    use borzoi_cst::syntax::AstNode;
    use borzoi_cst::syntax::ImplFile;

    /// The `Type` node of the first annotation in `source`.
    fn annotation(root: &SyntaxNode) -> SyntaxNode {
        root.descendants_where(|k| k == SyntaxKind::BINDING_RETURN_INFO)
            .next()
            .expect("the source annotates a binding")
            .children()
            .next()
            .expect("the annotation slot holds a type")
    }

    /// The headline case: junk flushed *outside* the declaration still condemns
    /// it. Without the forward extension this returns `true` and the annotation
    /// commits.
    #[test]
    fn junk_beside_a_declaration_condemns_it() {
        let source = "module M\nlet v : System.String. = failwith \"\"\n";
        let parsed = parse(source);
        assert!(
            !parsed.errors.is_empty(),
            "the spelling must not parse clean"
        );
        let root = ImplFile::cast(parsed.root.clone()).expect("impl file");
        let recovery = SyntaxRecovery::of(&parse(source));
        assert!(!recovery.declaration_is_intact(&annotation(root.syntax())));
    }

    /// A clean declaration beside a broken one keeps its own verdict — the
    /// check is per-declaration, not per-file, which is what lets the feature
    /// survive an editor mid-keystroke.
    #[test]
    fn a_neighbouring_declaration_is_judged_separately() {
        let source = "module M\nlet a : System.String = failwith \"\"\nlet b : System.String. = failwith \"\"\n";
        let parsed = parse(source);
        assert!(
            !parsed.errors.is_empty(),
            "the spelling must not parse clean"
        );
        let recovery = SyntaxRecovery::of(&parsed);
        let root = ImplFile::cast(parsed.root.clone()).expect("impl file");
        let slots: Vec<_> = root
            .syntax()
            .descendants_where(|k| k == SyntaxKind::BINDING_RETURN_INFO)
            .map(|n| n.children().next().expect("a type"))
            .collect();
        assert_eq!(slots.len(), 2, "one annotation per binding");
        assert!(
            recovery.declaration_is_intact(&slots[0]),
            "`a` parsed cleanly and must keep its annotation"
        );
        assert!(
            !recovery.declaration_is_intact(&slots[1]),
            "`b` did not parse cleanly"
        );
    }

    /// A clean file proves itself, and does so without consulting the tree.
    #[test]
    fn a_clean_parse_is_intact() {
        let parsed = parse("module M\nlet v : System.String = failwith \"\"\n");
        assert!(parsed.errors.is_empty());
        let root = ImplFile::cast(parsed.root.clone()).expect("impl file");
        assert!(SyntaxRecovery::of(&parsed).declaration_is_intact(&annotation(root.syntax())));
    }

    /// `Unretained` proves nothing, so it condemns a declaration that in fact
    /// parsed perfectly. This is the safe direction and the reason the variant
    /// exists.
    #[test]
    fn unretained_condemns_even_a_clean_declaration() {
        let parsed = parse("module M\nlet v : System.String = failwith \"\"\n");
        assert!(parsed.errors.is_empty());
        let root = ImplFile::cast(parsed.root.clone()).expect("impl file");
        assert!(
            !SyntaxRecovery::Unretained { recovered: false }
                .declaration_is_intact(&annotation(root.syntax()))
        );
    }

    /// A member's annotation is judged against its own member, not the whole
    /// type: `OBJECT_MODEL_REPR` is a declaration list.
    #[test]
    fn a_member_is_judged_separately_from_its_sibling() {
        let source = "module M\ntype T =\n  member this.A : System.String = failwith \"\"\n  member this.B : System.String. = failwith \"\"\n";
        let parsed = parse(source);
        assert!(
            !parsed.errors.is_empty(),
            "the spelling must not parse clean"
        );
        let recovery = SyntaxRecovery::of(&parsed);
        let root = ImplFile::cast(parsed.root.clone()).expect("impl file");
        let slots: Vec<_> = root
            .syntax()
            .descendants_where(|k| k == SyntaxKind::BINDING_RETURN_INFO)
            .map(|n| n.children().next().expect("a type"))
            .collect();
        assert_eq!(slots.len(), 2, "one annotation per member");
        assert!(recovery.declaration_is_intact(&slots[0]));
        assert!(!recovery.declaration_is_intact(&slots[1]));
    }

    fn parse_at(source: &str, lang: borzoi_cst::language_version::LanguageVersion) -> Parse {
        borzoi_cst::parser::parse_with_options(
            source,
            borzoi_cst::parser::ParseOptions {
                file_kind: FileKind::Impl,
                symbols: &HashSet::new(),
                lang,
            },
        )
    }

    /// A legality error is no recovery: attributes after `module` are an
    /// error at F# 5 over the tree F# 6 builds, so the declarations under them
    /// keep their annotations. A gate whose feature FCS parses differently
    /// below its version is a recovery like any other: below F# 9 a nullness
    /// annotation condemns its declaration.
    #[test]
    fn only_recovery_errors_condemn_a_declaration() {
        use borzoi_cst::language_version::LanguageVersion;
        use borzoi_cst::parser::DiagnosticClass;

        let legal = parse_at(
            "module [<AutoOpen>] M\nlet v : System.String = failwith \"\"\n",
            LanguageVersion::V5_0,
        );
        assert!(
            matches!(
                legal.errors.as_slice(),
                [e] if matches!(e.class, DiagnosticClass::Legality { .. })
            ),
            "one legality error: {:?}",
            legal.errors
        );
        let root = ImplFile::cast(legal.root.clone()).expect("impl file");
        assert!(SyntaxRecovery::of(&legal).declaration_is_intact(&annotation(root.syntax())));

        let reshaped = parse_at(
            "module M\nlet v : System.String | null = null\n",
            LanguageVersion::V8_0,
        );
        assert!(
            !reshaped.errors.is_empty() && reshaped.errors.iter().all(|e| e.is_recovery()),
            "recovery errors only: {:?}",
            reshaped.errors
        );
        let root = ImplFile::cast(reshaped.root.clone()).expect("impl file");
        assert!(!SyntaxRecovery::of(&reshaped).declaration_is_intact(&annotation(root.syntax())));
    }
}
