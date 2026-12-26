//! The lex filter's record of the tokens it drops
//! ([`borzoi_cst::lexfilter::filter_collect_swallowed`]): every `)`, `}`, `type`
//! and `module` missing from the filtered stream, at the place FCS's parser
//! reads its `*_COMING_SOON` copies.
//!
//! [`swallowed_partition`] is the property. Every significant raw token is
//! accounted for by the filtered stream or by the swallowed list, never by
//! both; no `)` or `}` is passed through; and each swallowed token sits
//! between the filtered tokens that surround it in the source, no token
//! before it, virtual or not, anchored after it. The filtered stream accounts for a raw token
//! when a token it passed through overlaps it, which covers the cases where
//! the two streams are not one-to-one:
//!
//! * one filtered token covers two raw ones: `else if` on one line is one
//!   `ELIF`;
//! * one raw token gives two filtered ones: a split `>>` or `|}` (each part
//!   overlaps the raw token);
//! * a virtual token replaces a raw one at its span: `OLET` for `let`,
//!   `OTHEN` for `then` and the like ([`relabels`]), an `ODECLEND` that
//!   stands for an `in` or a `done`, and an `OEND` that stands for the `end`
//!   of a type augmentation or an interface implementation.

use std::collections::HashSet;
use std::ops::Range;

use borzoi_cst::language_version::LanguageVersion;
use borzoi_cst::lexer::TokenKind;
use borzoi_cst::lexfilter::{
    Swallowed, SwallowedKind, Virtual, filter_collect, filter_collect_swallowed,
};
use borzoi_cst::tokens::{FilteredKind, RawKind, RawTokens, lex_full_trivia_at};

use super::NormalisedToken;

/// Whether `v` is a virtual token that replaces the raw token at its span,
/// rather than one inserted between raw tokens.
fn relabels(v: Virtual) -> bool {
    matches!(
        v,
        Virtual::Let
            | Virtual::Binder
            | Virtual::AndBang
            | Virtual::Do
            | Virtual::DoBang
            | Virtual::Then
            | Virtual::Else
            | Virtual::Fun
            | Virtual::Function
            | Virtual::Lazy
            | Virtual::Assert
            | Virtual::With
            | Virtual::JoinIn
            | Virtual::InterfaceMember
    )
}

fn overlaps(a: &Range<usize>, b: &Range<usize>) -> bool {
    a.start.max(b.start) < a.end.min(b.end)
}

/// The raw token kind each swallowed kind is.
fn token_of(kind: SwallowedKind) -> TokenKind {
    match kind {
        SwallowedKind::RParen => TokenKind::RParen,
        SwallowedKind::RBrace => TokenKind::RBrace,
        SwallowedKind::Type => TokenKind::Type,
        SwallowedKind::Module => TokenKind::Module,
    }
}

/// The token FCS's parser reads where its lex filter swallows a `kind`: the
/// `*_IS_HERE` after the six `*_COMING_SOON` copies.
pub fn is_here_name(kind: SwallowedKind) -> &'static str {
    match kind {
        SwallowedKind::RParen => "RPAREN_IS_HERE",
        SwallowedKind::RBrace => "RBRACE_IS_HERE",
        SwallowedKind::Type => "TYPE_IS_HERE",
        SwallowedKind::Module => "MODULE_IS_HERE",
    }
}

/// `tokens`, our filtered stream (one entry per filtered token, in order),
/// with each swallowed token put back where we record it was dropped, as the
/// `*_IS_HERE` FCS's parser reads there ([`is_here_name`]) at the dropped
/// token's span. [`super::parse_fcs_parser_stream`] keeps FCS's, so comparing
/// the two streams holds the kind, the order and the place of every dropped
/// token among the filtered ones, virtual tokens included.
pub fn with_swallowed(
    tokens: Vec<NormalisedToken>,
    raw: &RawTokens<'_>,
    swallowed: &[Swallowed],
) -> Vec<NormalisedToken> {
    let mut out = Vec::with_capacity(tokens.len() + swallowed.len());
    let mut dropped = swallowed.iter().peekable();
    for (i, token) in tokens.into_iter().enumerate() {
        while let Some(s) = dropped.next_if(|s| s.filtered_index <= i) {
            out.push(is_here(raw, s));
        }
        out.push(token);
    }
    out.extend(dropped.map(|s| is_here(raw, s)));
    out
}

fn is_here(raw: &RawTokens<'_>, s: &Swallowed) -> NormalisedToken {
    let span = raw.span(s.raw_index);
    NormalisedToken {
        kind: is_here_name(s.kind).to_string(),
        start: span.start,
        end: span.end,
    }
}

/// Where two streams of [`with_swallowed`]'s shape (ours and FCS's) first
/// part.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Parting {
    /// Only where a dropped token sits differs: without the dropped tokens
    /// the two agree through the filtered token at this index (counting
    /// filtered tokens only), and they part at index `at` with them.
    Dropped { filtered: usize, at: usize },
    /// The filtered streams themselves part at this index (counting filtered
    /// tokens only), which leaves the dropped tokens after it unchecked.
    Filtered(usize),
}

/// Where `ours` and `fcs`, filtered streams with their dropped tokens'
/// `*_IS_HERE` in place, first part, if they do.
pub fn parting(ours: &[NormalisedToken], fcs: &[NormalisedToken]) -> Option<Parting> {
    fn first_difference(a: &[&NormalisedToken], b: &[&NormalisedToken]) -> Option<usize> {
        a.iter()
            .zip(b)
            .position(|(x, y)| x != y)
            .or((a.len() != b.len()).then(|| a.len().min(b.len())))
    }
    fn is_here(t: &NormalisedToken) -> bool {
        t.kind.ends_with("_IS_HERE")
    }
    fn filtered(s: &[NormalisedToken]) -> Vec<&NormalisedToken> {
        s.iter().filter(|t| !is_here(t)).collect()
    }
    let at = first_difference(
        &ours.iter().collect::<Vec<_>>(),
        &fcs.iter().collect::<Vec<_>>(),
    )?;
    let before = ours[..at].iter().filter(|t| !is_here(t)).count();
    Some(match first_difference(&filtered(ours), &filtered(fcs)) {
        Some(filtered_at) if filtered_at <= before => Parting::Filtered(filtered_at),
        _ => Parting::Dropped {
            filtered: before,
            at,
        },
    })
}

/// The property of the module docs over `source` at `lang`: `Err` with
/// every token it fails on.
pub fn swallowed_partition(source: &str, lang: LanguageVersion) -> Result<(), String> {
    let raw = lex_full_trivia_at(source, &HashSet::new(), lang).tokens;
    let (run, swallowed_list) = filter_collect_swallowed(&raw, lang);
    let filtered = &run.tokens;
    let mut failures = Vec::new();
    // Recording what it drops does not change the stream the parser reads.
    let plain = filter_collect(&raw, lang).tokens;
    if (0..plain.len())
        .map(|i| (plain.kind(i), plain.span(i)))
        .ne((0..filtered.len()).map(|i| (filtered.kind(i), filtered.span(i))))
    {
        failures.push("recording the swallowed tokens changes the filtered stream".to_string());
    }

    let mut covered = vec![false; raw.len()];
    // Whether each filtered token stands for a raw one, rather than being
    // inserted between them.
    let mut stands = vec![false; filtered.len()];
    let mut r = 0;
    for (i, stands) in stands.iter_mut().enumerate() {
        let span = filtered.span(i);
        // The raw tokens are sorted; the filtered ones nearly so, as virtual
        // tokens can sit at an earlier token's span. Scan from the first raw
        // token that ends after the span starts.
        while r > 0 && raw.span(r - 1).end > span.start {
            r -= 1;
        }
        while r < raw.len() && raw.span(r).end <= span.start {
            r += 1;
        }
        for (j, covered) in covered.iter_mut().enumerate().skip(r) {
            let raw_span = raw.span(j);
            if raw_span.start >= span.end.max(span.start + 1) {
                break;
            }
            let accounts = match filtered.kind(i) {
                FilteredKind::Virtual(Virtual::DeclEnd) => {
                    raw_span == span
                        && matches!(raw.kind(j), RawKind::Lexed(TokenKind::In | TokenKind::Done))
                }
                FilteredKind::Virtual(Virtual::End) => {
                    raw_span == span && raw.kind(j) == RawKind::Lexed(TokenKind::End)
                }
                FilteredKind::Virtual(v) => relabels(v) && raw_span == span,
                _ => overlaps(&raw_span, &span),
            };
            *covered |= accounts;
            *stands |= accounts;
        }
    }

    let mut swallowed = vec![false; raw.len()];
    let mut last_index = 0;
    let mut last_raw = None;
    let mut scanned = 0;
    let mut latest: Option<(usize, usize)> = None;
    for s in &swallowed_list {
        if raw.kind(s.raw_index) != RawKind::Lexed(token_of(s.kind)) {
            failures.push(format!("{s:?} is a {:?}", raw.kind(s.raw_index)));
        }
        // Source order, which also tells two tokens dropped at one filtered
        // index apart, and holds that none is dropped twice.
        if last_raw.is_some_and(|last| s.raw_index <= last) {
            failures.push(format!("{s:?} is not after the one dropped before it"));
        }
        last_raw = Some(s.raw_index);
        swallowed[s.raw_index] = true;
        if s.filtered_index < last_index || s.filtered_index > filtered.len() {
            failures.push(format!("{s:?} is out of order"));
        }
        last_index = s.filtered_index;
        // The filtered tokens around it are on its sides: none before it is
        // anchored later in the source (a virtual token takes the span of a
        // token at or after where it is inserted, or of one before), and the
        // nearest token on each side that stands for a raw one, passed through
        // or relabelled, is on that side of it in the source.
        let at = raw.span(s.raw_index);
        // The swallowed list is in stream order, so the latest anchor before
        // each entry is a running maximum.
        while scanned < s.filtered_index.min(filtered.len()) {
            if latest
                .as_ref()
                .is_none_or(|&(_, start)| filtered.span(scanned).start > start)
            {
                latest = Some((scanned, filtered.span(scanned).start));
            }
            scanned += 1;
        }
        if let Some((before, start)) = latest
            && start > at.start
        {
            failures.push(format!(
                "{s:?} comes after {:?} at {:?}",
                filtered.kind(before),
                filtered.span(before)
            ));
        }
        if let Some(before) = (0..s.filtered_index).rev().find(|&i| stands[i])
            && filtered.span(before).start >= at.start
        {
            failures.push(format!("{s:?} comes after {:?}", filtered.span(before)));
        }
        if let Some(after) = (s.filtered_index..filtered.len()).find(|&i| stands[i])
            && filtered.span(after).start < at.end
        {
            failures.push(format!("{s:?} comes before {:?}", filtered.span(after)));
        }
    }

    // FCS's outer `GetToken` rewrites every `)` and `}` its filter returns,
    // so none is passed through.
    for i in 0..filtered.len() {
        if let FilteredKind::Token(TokenKind::RParen | TokenKind::RBrace) = filtered.kind(i) {
            failures.push(format!(
                "{:?} at {:?} is passed through",
                filtered.kind(i),
                filtered.span(i)
            ));
        }
    }

    for j in 0..raw.len() {
        let significant = match raw.kind(j) {
            RawKind::Lexed(kind) => !RawKind::Lexed(kind).is_trivia(),
            RawKind::UnterminatedString | RawKind::UnterminatedComment | RawKind::UnknownToken => {
                true
            }
            _ => false,
        };
        if !significant {
            continue;
        }
        match (covered[j], swallowed[j]) {
            (true, true) => failures.push(format!(
                "{:?} at {:?} is both in the filtered stream and swallowed",
                raw.kind(j),
                raw.span(j)
            )),
            (false, false) => failures.push(format!(
                "{:?} at {:?} is neither in the filtered stream nor swallowed",
                raw.kind(j),
                raw.span(j)
            )),
            _ => {}
        }
    }
    if failures.is_empty() {
        Ok(())
    } else {
        Err(failures.join("\n"))
    }
}
