//! Grading a recovered tree against FCS's, when at least one side reported a
//! parse error.
//!
//! Two parsers that both reject a file need not recover the same way: where
//! the damage is, each may legitimately build a different placeholder. So the
//! comparison is not whole-tree equality but a relation over **units**, the
//! pieces of a file that can be damaged independently:
//!
//! * each module/namespace header ([`UnitShape::ImplModule`] /
//!   [`UnitShape::SigModule`], body declarations elided),
//! * each module-level declaration, recursively through nested modules; a
//!   nested module is a unit for its *header* (its body elided), and every
//!   body declaration is a unit of its own.
//!
//! Every unit is keyed by where it sits ([`UnitKey`]): the chain of enclosing
//! modules, its start offset, and its kind. Both sides key by the FCS-faithful
//! ranges the range audit already proves on clean files.
//!
//! **Damage** ([`Damage`]) is the union of both sides' error spans, each one
//! widened back to the end of the last significant token before it. The widening
//! is because both parsers habitually report an error at the token *after* the
//! damage (FCS's "unexpected keyword `let`" sits on the next declaration's
//! `let`), so a unit that ends where an error begins is damaged too. Spans are
//! closed intervals for the same reason.
//!
//! A unit is **damaged** when its range touches the damage on *either* side
//! (the two parsers often disagree about where a broken declaration ends).
//! The relation [`Relation::OutsideDamage`] holds when
//!
//! * the two sides' undamaged units are the *same set of keys* and every pair
//!   is shape-equal, and
//! * every unit whose *start* is undamaged starts on both sides (the boundary
//!   check, which catches the remains of an abandoned construct parsed as
//!   declarations of their own: each sits next to one of our errors, so the
//!   unit is damaged, but where it begins is not).
//!
//! It is symmetric on purpose. FCS ⊆ ours alone would let our parser invent an
//! extra clean-looking declaration out of a damaged one (which name resolution
//! would then believe); ours ⊆ FCS alone would let it drop a declaration FCS
//! kept. The one exemption is past FCS's reach ([`fcs_reach`]): FCS drops the
//! rest of a module after an error it cannot resynchronise from, so one of our
//! units starting there, on its module's offside column, has nothing to be
//! compared with. It is counted (`beyond-fcs`), not graded.
//!
//! [`Relation::Exact`] is the stronger whole-tree equality the clean-file
//! differential uses, recovery placeholders included.
//!
//! A unit whose shape one side's normaliser does not model is *not compared*
//! (there is nothing to compare it with), but it is counted: a verdict carries
//! how many undamaged units were compared out of how many there were, and the
//! manifest pins both numbers. A mutation that hides a declaration by growing
//! the damage, or by making it unmodelled, therefore moves a pinned line even
//! when the relation itself still holds.
//!
//! `docs/parser-recovery-oracle.md` describes the gates built on this and what
//! they still find divergent.

use std::collections::{BTreeMap, HashSet};
use std::ops::Range;

use borzoi_cst::directives::{Directive, recognise_directive};
use borzoi_cst::lexfilter::{ContextPush, Opener, PushedContext};
use borzoi_cst::parser::Parse;
use borzoi_cst::syntax::{
    AstNode, ImplFile, MemberDefn, ModuleDecl, ModuleOrNamespace, ObjExpr, SigDecl, SigFile,
    SyntaxKind, SyntaxNode,
};
use serde::Deserialize;
use serde_json::Value;

use super::LineIndex;
use super::catch_unwind_silent;
use super::normalised_ast::{
    NormalisedDecl, NormalisedMember, NormalisedModule, NormalisedRoot, NormalisedSigDecl,
    NormalisedSigModule, NormalisedTypeRepr, fcs_impl_decl_unit, fcs_impl_module_header,
    fcs_sig_decl_unit, fcs_sig_module_header, impl_decl_unit, impl_module_header,
    normalise_fcs_dump, normalise_parse, sig_decl_unit, sig_module_header,
};
use super::range_audit::{
    fcs_byte_range, fcs_impl_decl_range, fcs_sig_decl_range, first_significant_token_from,
    impl_decl_ast_range, impl_decl_kind, impl_decl_unclosed_begin, is_light_hash_directive,
    node_source_range, sig_decl_ast_range, sig_decl_kind,
};

/// One step of a unit's enclosing-module chain.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Scope {
    /// The `n`th top-level module/namespace of the file.
    Module(usize),
    /// The nested module starting at this byte offset.
    Nested(usize),
}

/// Where a unit sits: its enclosing modules, its start offset (a top-level
/// module header's is its ordinal instead), and its FCS case name.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct UnitKey {
    pub scope: Vec<Scope>,
    pub start: usize,
    pub kind: String,
}

impl std::fmt::Display for UnitKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        for s in &self.scope {
            match s {
                Scope::Module(i) => write!(f, "module[{i}]/")?,
                Scope::Nested(at) => write!(f, "nested@{at}/")?,
            }
        }
        write!(f, "{}@{}", self.kind, self.start)
    }
}

/// A unit's normalised shape.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UnitShape {
    ImplModule(NormalisedModule),
    SigModule(NormalisedSigModule),
    Decl(NormalisedDecl),
    SigDecl(NormalisedSigDecl),
}

/// One comparison unit. `shape` is `Err` (the normaliser's panic message) when
/// that side's normaliser does not model the construct.
#[derive(Debug, Clone)]
pub struct Unit {
    pub key: UnitKey,
    pub range: Range<usize>,
    /// Where the unclosed `begin` starts, for one of our declarations that
    /// opens with one and whose key starts at the body, as FCS ranges `BEGIN
    /// typedSequentialExpr recover` (see `range_audit`'s
    /// `unclosed_begin_body_start`). The `begin` is still the unit's first
    /// token, for [`Layout::is_aligned`]. `None` for every other unit, FCS's
    /// included.
    pub unclosed_begin: Option<usize>,
    pub shape: Result<UnitShape, String>,
}

impl Unit {
    /// Where the unit's own first significant token is searched from: its
    /// key's start, or its unclosed `begin` ([`Self::unclosed_begin`]).
    pub fn first_token_from(&self) -> usize {
        self.unclosed_begin.unwrap_or(self.key.start)
    }
}

fn project<T>(f: impl FnOnce() -> T) -> Result<T, String> {
    catch_unwind_silent(f).map_err(|payload| {
        payload
            .downcast_ref::<String>()
            .cloned()
            .or_else(|| payload.downcast_ref::<&str>().map(|s| s.to_string()))
            .unwrap_or_else(|| "<non-string panic>".to_string())
    })
}

// ---------------------------------------------------------------------------
// Our side
// ---------------------------------------------------------------------------

/// Every unit of our tree, in source order.
pub fn our_units(parse: &Parse) -> Vec<Unit> {
    let mut out = Vec::new();
    match parse.root.kind() {
        SyntaxKind::IMPL_FILE => {
            let file = ImplFile::cast(parse.root.clone()).expect("kind already checked");
            for (i, module) in file.modules().enumerate() {
                let decls: Vec<ModuleDecl> = module
                    .decls()
                    .filter(|d| !is_light_hash_directive(d.syntax()))
                    .collect();
                let first = decls.first().map(|d| impl_decl_ast_range(d).start);
                out.push(Unit {
                    key: UnitKey {
                        scope: Vec::new(),
                        start: i,
                        kind: "Module".to_string(),
                    },
                    range: header_range(&module, first),
                    unclosed_begin: None,
                    shape: project(|| impl_module_header(&module)).map(UnitShape::ImplModule),
                });
                our_impl_decls(&decls, vec![Scope::Module(i)], &mut out);
            }
        }
        SyntaxKind::SIG_FILE => {
            let file = SigFile::cast(parse.root.clone()).expect("kind already checked");
            for (i, module) in file.modules().enumerate() {
                let decls: Vec<SigDecl> = module
                    .sig_decls()
                    .filter(|d| !is_light_hash_directive(d.syntax()))
                    .collect();
                let first = decls.first().map(|d| sig_decl_ast_range(d).start);
                out.push(Unit {
                    key: UnitKey {
                        scope: Vec::new(),
                        start: i,
                        kind: "Module".to_string(),
                    },
                    range: header_range(&module, first),
                    unclosed_begin: None,
                    shape: project(|| sig_module_header(&module)).map(UnitShape::SigModule),
                });
                our_sig_decls(&decls, vec![Scope::Module(i)], &mut out);
            }
        }
        other => panic!("unexpected root kind {other:?}"),
    }
    out
}

/// A module header spans from the module's first significant token to its
/// first declaration (which may start earlier, at an XML doc comment).
fn header_range(module: &ModuleOrNamespace, first_decl: Option<usize>) -> Range<usize> {
    let whole = node_source_range(module.syntax());
    match first_decl {
        Some(first) => whole.start.min(first)..first,
        None => whole,
    }
}

fn our_impl_decls(decls: &[ModuleDecl], scope: Vec<Scope>, out: &mut Vec<Unit>) {
    for decl in decls {
        let range = impl_decl_ast_range(decl);
        let kind = impl_decl_kind(decl).to_string();
        let shape = project(|| impl_decl_unit(decl)).map(UnitShape::Decl);
        if let ModuleDecl::NestedModule(nested) = decl {
            let children: Vec<ModuleDecl> = nested
                .decls()
                .filter(|d| !is_light_hash_directive(d.syntax()))
                .collect();
            let body = children.first().map(|d| impl_decl_ast_range(d).start);
            out.push(Unit {
                key: UnitKey {
                    scope: scope.clone(),
                    start: range.start,
                    kind,
                },
                range: range.start..body.unwrap_or(range.end).max(range.start),
                unclosed_begin: impl_decl_unclosed_begin(decl),
                shape,
            });
            let mut inner = scope.clone();
            inner.push(Scope::Nested(range.start));
            our_impl_decls(&children, inner, out);
        } else {
            out.push(Unit {
                key: UnitKey {
                    scope: scope.clone(),
                    start: range.start,
                    kind,
                },
                unclosed_begin: impl_decl_unclosed_begin(decl),
                range,
                shape,
            });
        }
    }
}

fn our_sig_decls(decls: &[SigDecl], scope: Vec<Scope>, out: &mut Vec<Unit>) {
    for decl in decls {
        let range = sig_decl_ast_range(decl);
        let kind = sig_decl_kind(decl).to_string();
        let shape = project(|| sig_decl_unit(decl)).map(UnitShape::SigDecl);
        if let SigDecl::NestedModule(nested) = decl {
            let children: Vec<SigDecl> = nested
                .sig_decls()
                .filter(|d| !is_light_hash_directive(d.syntax()))
                .collect();
            let body = children.first().map(|d| sig_decl_ast_range(d).start);
            out.push(Unit {
                key: UnitKey {
                    scope: scope.clone(),
                    start: range.start,
                    kind,
                },
                range: range.start..body.unwrap_or(range.end).max(range.start),
                unclosed_begin: None,
                shape,
            });
            let mut inner = scope.clone();
            inner.push(Scope::Nested(range.start));
            our_sig_decls(&children, inner, out);
        } else {
            out.push(Unit {
                key: UnitKey {
                    scope: scope.clone(),
                    start: range.start,
                    kind,
                },
                unclosed_begin: None,
                range,
                shape,
            });
        }
    }
}

// ---------------------------------------------------------------------------
// FCS side
// ---------------------------------------------------------------------------

/// Every unit of FCS's tree, in source order.
pub fn fcs_units(json: &str, source: &str) -> Vec<Unit> {
    let dump = crate::common::fcs_record::read_fcs_record(json);
    let tree = dump
        .get("ParseTree")
        .expect("fcs-dump record has a ParseTree");
    let line_index = LineIndex::new(source);
    let mut out = Vec::new();
    let sig = match case_name(tree) {
        "ImplFile" => false,
        "SigFile" => true,
        other => panic!("unknown ParsedInput case {other:?}"),
    };
    let file = &fields(tree)[0];
    let modules = fields(file)[if sig { 3 } else { 4 }]
        .as_array()
        .expect("ParsedInput modules must be an array");
    for (i, module) in modules.iter().enumerate() {
        let mf = fields(module);
        let whole = fcs_byte_range(&mf[7], &line_index);
        let decls = mf[3].as_array().expect("module decls must be an array");
        let first = decls
            .first()
            .map(|d| fcs_decl_range(d, sig, &line_index).start);
        out.push(Unit {
            key: UnitKey {
                scope: Vec::new(),
                start: i,
                kind: "Module".to_string(),
            },
            range: match first {
                Some(first) => whole.start.min(first)..first,
                None => whole,
            },
            unclosed_begin: None,
            shape: if sig {
                project(|| fcs_sig_module_header(module)).map(UnitShape::SigModule)
            } else {
                project(|| fcs_impl_module_header(module)).map(UnitShape::ImplModule)
            },
        });
        fcs_decls(decls, sig, vec![Scope::Module(i)], &line_index, &mut out);
    }
    out
}

fn fcs_decl_range(decl: &Value, sig: bool, line_index: &LineIndex<'_>) -> Range<usize> {
    let kind = case_name(decl);
    let f = fields(decl);
    let range = if sig {
        fcs_sig_decl_range(kind, f)
    } else {
        fcs_impl_decl_range(kind, f)
    };
    fcs_byte_range(range, line_index)
}

fn fcs_decls(
    decls: &[Value],
    sig: bool,
    scope: Vec<Scope>,
    line_index: &LineIndex<'_>,
    out: &mut Vec<Unit>,
) {
    for decl in decls {
        let kind = case_name(decl).to_string();
        let range = fcs_decl_range(decl, sig, line_index);
        let shape = if sig {
            project(|| fcs_sig_decl_unit(decl)).map(UnitShape::SigDecl)
        } else {
            project(|| fcs_impl_decl_unit(decl)).map(UnitShape::Decl)
        };
        if kind == "NestedModule" {
            let children = fields(decl)[2]
                .as_array()
                .expect("NestedModule decls must be an array");
            let body = children
                .first()
                .map(|d| fcs_decl_range(d, sig, line_index).start);
            out.push(Unit {
                key: UnitKey {
                    scope: scope.clone(),
                    start: range.start,
                    kind,
                },
                range: range.start..body.unwrap_or(range.end).max(range.start),
                unclosed_begin: None,
                shape,
            });
            let mut inner = scope.clone();
            inner.push(Scope::Nested(range.start));
            fcs_decls(children, sig, inner, line_index, out);
        } else {
            out.push(Unit {
                key: UnitKey {
                    scope: scope.clone(),
                    start: range.start,
                    kind,
                },
                unclosed_begin: None,
                range,
                shape,
            });
        }
    }
}

fn case_name(v: &Value) -> &str {
    v.get("Case")
        .and_then(Value::as_str)
        .expect("FCS union value missing Case string")
}

fn fields(v: &Value) -> &Vec<Value> {
    v.get("Fields")
        .and_then(Value::as_array)
        .expect("FCS union value missing Fields array")
}

// ---------------------------------------------------------------------------
// Damage
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
struct Diagnostics {
    #[serde(rename = "Diagnostics")]
    diagnostics: Vec<Diagnostic>,
}

#[derive(Deserialize)]
struct Diagnostic {
    #[serde(rename = "Severity")]
    severity: String,
    #[serde(rename = "Range")]
    range: Value,
}

/// The byte spans of every error-severity diagnostic in an `fcs-dump ast`
/// record, `parse` being our parse of `source`. Warnings are not damage: FCS
/// builds the tree as if they were absent.
///
/// FCS reports a diagnostic with the file's `#line` directives applied
/// (`range.ApplyLineDirectives`), but its tree without, so a diagnostic's
/// lines are mapped back to physical ones. A mapped line can come from more
/// than one directive's segment; the diagnostic then damages each.
pub fn fcs_error_spans(json: &str, source: &str, parse: &Parse) -> Vec<Range<usize>> {
    let dump: Diagnostics = serde_json::from_str(json).expect("fcs-dump record has Diagnostics");
    let line_index = LineIndex::new(source);
    let directives = line_directives(parse, source);
    let last_line = source.matches('\n').count() as i64 + 1;
    let mut spans = Vec::new();
    for d in dump.diagnostics.iter().filter(|d| d.severity == "Error") {
        let line = |at: &str| {
            d.range[at]["Line"]
                .as_i64()
                .expect("FCS diagnostic line must be a number")
        };
        for shift in physical_shifts(&directives, line("Start"), last_line) {
            let mut range = d.range.clone();
            for at in ["Start", "End"] {
                range[at]["Line"] = Value::from(line(at) + shift);
            }
            spans.push(fcs_byte_range(&range, &line_index));
        }
    }
    spans
}

/// Each active `#line` directive in `parse` (of `source`): the 1-based
/// physical line it sits on, and the line it names for the line after it.
/// FCS counts lines by `\n` alone, as [`LineIndex`] does.
fn line_directives(parse: &Parse, source: &str) -> Vec<(i64, i64)> {
    parse
        .root
        .descendants_with_tokens()
        .filter_map(|el| el.into_token())
        .filter(|t| t.kind() == SyntaxKind::HASH_LINE)
        .filter_map(|t| {
            let at = usize::from(t.text_range().start());
            let Some(Ok(recognised)) = recognise_directive(source, at) else {
                return None;
            };
            let Directive::Line { number, .. } = recognised.directive else {
                return None;
            };
            let line = source[..at].matches('\n').count() as i64 + 1;
            Some((line, i64::from(number)))
        })
        .collect()
}

/// How far back to shift a diagnostic that FCS reports on `line`, once for
/// each physical line of a `last_line`-line file it may have started on.
/// FCS's mapping is `range.ApplyLineDirectives`: a line after directive
/// `(at, target)`, and before the next one, is reported as
/// `target + line - at - 1`; a line before every directive keeps its number.
fn physical_shifts(directives: &[(i64, i64)], line: i64, last_line: i64) -> Vec<i64> {
    let first = directives.first().map_or(i64::MAX, |&(at, _)| at);
    let segments = std::iter::once((0, line, first)).chain(directives.iter().enumerate().map(
        |(i, &(at, target))| {
            let next = directives.get(i + 1).map_or(i64::MAX, |&(next, _)| next);
            (at, line - target + at + 1, next)
        },
    ));
    segments
        .filter(|&(at, physical, next)| {
            physical > at && physical <= next && (1..=last_line).contains(&physical)
        })
        .map(|(_, physical, _)| physical - line)
        .collect()
}

/// The damaged region of one file: closed byte intervals.
#[derive(Debug, Clone, Default)]
pub struct Damage {
    spans: Vec<(usize, usize)>,
}

impl Damage {
    /// The damage of `errors`, each widened back to the end of the last
    /// significant token of `parse` (a tree of the same source) that ends at
    /// or before it.
    pub fn new(parse: &Parse, errors: impl IntoIterator<Item = Range<usize>>) -> Self {
        let ends: Vec<usize> = parse
            .root
            .descendants_with_tokens()
            .filter_map(|el| el.into_token())
            .filter(|t| !t.kind().is_trivia() && !t.text_range().is_empty())
            .map(|t| usize::from(t.text_range().end()))
            .collect();
        let spans = errors
            .into_iter()
            .map(|e| {
                let start = e.start.min(e.end);
                let end = e.start.max(e.end);
                // `ends` is sorted: tokens come in source order.
                let i = ends.partition_point(|&x| x <= start);
                let widened = if i == 0 { start } else { ends[i - 1] };
                (widened, end)
            })
            .collect();
        Damage { spans }
    }

    /// Whether the closed interval `[r.start, r.end]` meets any damage.
    pub fn touches(&self, r: &Range<usize>) -> bool {
        self.spans.iter().any(|&(a, b)| r.start <= b && a <= r.end)
    }

    pub fn is_empty(&self) -> bool {
        self.spans.is_empty()
    }

    /// The first damaged offset, or `None` when nothing is damaged.
    pub fn start(&self) -> Option<usize> {
        self.spans.iter().map(|&(a, _)| a).min()
    }

    /// The last damaged offset, or `None` when nothing is damaged.
    pub fn end(&self) -> Option<usize> {
        self.spans.iter().map(|&(_, b)| b).max()
    }
}

// ---------------------------------------------------------------------------
// The relation
// ---------------------------------------------------------------------------

/// The strongest relation a recovered pair satisfies.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Relation {
    /// The whole normalised trees are equal.
    Exact,
    /// The undamaged units agree, key for key and shape for shape.
    OutsideDamage,
    /// An undamaged unit is missing, misplaced or different on one side.
    Divergent,
}

impl Relation {
    pub fn name(&self) -> &'static str {
        match self {
            Relation::Exact => "exact",
            Relation::OutsideDamage => "outside-damage",
            Relation::Divergent => "divergent",
        }
    }
}

/// The graded comparison of one recovered pair.
#[derive(Debug, Clone)]
pub struct Verdict {
    pub relation: Relation,
    /// Undamaged unit pairs both normalisers model, and so were compared.
    pub compared: usize,
    /// Undamaged units on the FCS side.
    pub undamaged: usize,
    /// All units on the FCS side.
    pub total: usize,
    /// Our undamaged units FCS has no counterpart for because its tree stops
    /// short of them (see [`fcs_reach`]): not graded, and counted so that a
    /// change moving declarations out of FCS's reach still moves a pinned line.
    pub beyond_fcs: usize,
    /// The first offending key and why, for a [`Relation::Divergent`] verdict.
    pub first_divergence: Option<String>,
    /// Every offending unit's key, so that a second divergence in a file that
    /// already diverges still moves its line.
    pub offenders: std::collections::BTreeSet<UnitKey>,
}

/// How many offending units [`Verdict::token_with_offenders`] lists by key.
const SHOWN_OFFENDERS: usize = 8;

impl Verdict {
    /// The manifest token: `<relation> <compared>/<undamaged>/<total>`, then
    /// ` beyond-fcs:<n>` when any of our units lie past FCS's reach.
    pub fn token(&self) -> String {
        let mut token = format!(
            "{} {}/{}/{}",
            self.relation.name(),
            self.compared,
            self.undamaged,
            self.total
        );
        if self.beyond_fcs > 0 {
            token.push_str(&format!(" beyond-fcs:{}", self.beyond_fcs));
        }
        token
    }

    /// [`Self::token`], then, for a divergent verdict, ` at:<keys>`: each
    /// offending unit's key (its scope, kind and start, so a top-level header,
    /// whose start is a module ordinal, never reads as a declaration at that
    /// byte). A corpus manifest pins a whole file on one line, so without them
    /// a second divergence in a file that already diverges moves nothing
    /// unless it moves a count. Grids whose cells vary only in layout compare
    /// [`Self::token`], which offsets would split.
    ///
    /// Past the first [`SHOWN_OFFENDERS`], the rest are summarised as
    /// `+<count>#<hash>` (FNV-1a over their keys), so a cascade through a
    /// long file stays one readable line and any movement in it still shows.
    pub fn token_with_offenders(&self) -> String {
        let mut token = self.token();
        if self.offenders.is_empty() {
            return token;
        }
        let keys: Vec<String> = self.offenders.iter().map(UnitKey::to_string).collect();
        let (shown, rest) = keys.split_at(keys.len().min(SHOWN_OFFENDERS));
        token.push_str(&format!(" at:{}", shown.join(",")));
        if !rest.is_empty() {
            let mut hash: u32 = 0x811c_9dc5;
            for key in rest {
                for byte in key.bytes().chain(*b",") {
                    hash = (hash ^ u32::from(byte)).wrapping_mul(0x0100_0193);
                }
            }
            token.push_str(&format!(",+{}#{hash:08x}", rest.len()));
        }
        token
    }
}

/// Grade our recovered `parse` of `source` against FCS's `json` record.
pub fn grade(parse: &Parse, symbols: &HashSet<String>, json: &str, source: &str) -> Verdict {
    let fcs = fcs_units(json, source);
    let ours = our_units(parse);
    let damage = Damage::new(
        parse,
        parse
            .errors
            .iter()
            .map(|e| e.span.clone())
            .chain(fcs_error_spans(json, source, parse)),
    );
    let layout = Layout::new(parse, symbols, source);
    let mut verdict = compare_units(&fcs, &ours, &damage, &layout);
    if verdict.relation == Relation::OutsideDamage {
        let exact = matches!(
            (project(|| normalise_parse(parse)), project(|| normalise_fcs_dump(json))),
            (Ok(a), Ok(b)) if a == b
        );
        if exact {
            verdict.relation = Relation::Exact;
        }
    }
    verdict
}

/// The undamaged units of `fcs` and `ours`, compared under `damage`.
pub fn compare_units(fcs: &[Unit], ours: &[Unit], damage: &Damage, layout: &Layout<'_>) -> Verdict {
    // A unit is damaged when it touches the damage on *either* side: the two
    // parsers disagree about where a recovered declaration ends (FCS often
    // stops a broken type's range short of the error that broke it), and the
    // relation must not read that disagreement as one side keeping the unit
    // clean.
    let damaged: std::collections::BTreeSet<&UnitKey> = fcs
        .iter()
        .chain(ours)
        .filter(|u| damage.touches(&u.range))
        .map(|u| &u.key)
        .collect();
    let undamaged = |units: &[Unit]| -> BTreeMap<UnitKey, Option<UnitShape>> {
        units
            .iter()
            .filter(|u| !damaged.contains(&u.key))
            .map(|u| (u.key.clone(), u.shape.clone().ok()))
            .collect()
    };
    let f = undamaged(fcs);
    let o = undamaged(ours);
    let reach = fcs_reach(fcs);
    let mut compared = 0;
    let mut beyond_fcs = 0;
    let mut first_divergence = None;
    let mut offenders = std::collections::BTreeSet::new();
    let mut offend = |key: &UnitKey, why: &dyn Fn() -> String| {
        offenders.insert(key.clone());
        first_divergence.get_or_insert_with(why);
    };
    for (key, fs) in &f {
        match o.get(key) {
            None => offend(key, &|| format!("{key}: only FCS has it clean")),
            Some(os) => {
                if let (Some(fs), Some(os)) = (fs, os) {
                    compared += 1;
                    if fs != os {
                        offend(key, &|| {
                            format!("{key}: shapes differ\n  ours: {os:?}\n  fcs:  {fs:?}")
                        });
                    }
                }
            }
        }
    }
    let first_tokens: BTreeMap<&UnitKey, usize> = ours
        .iter()
        .map(|u| (&u.key, u.first_token_from()))
        .collect();
    let aligned = |key: &UnitKey| {
        first_tokens
            .get(key)
            .is_some_and(|&from| layout.is_aligned(&key.scope, from))
    };
    for key in o.keys() {
        if f.contains_key(key) {
            continue;
        }
        if is_beyond(key, &reach) && aligned(key) {
            beyond_fcs += 1;
        } else {
            offend(key, &|| format!("{key}: only ours has it clean"));
        }
    }
    // Boundaries: a unit whose *start* is undamaged must start on both sides,
    // even when the rest of it is damaged. This is what catches the remains of
    // an abandoned construct parsed as declarations of their own: each sits
    // next to one of our own errors, so the whole unit is damaged, but where
    // it begins is not, and FCS begins nothing there.
    let starts = |units: &[Unit]| -> std::collections::BTreeSet<UnitKey> {
        units
            .iter()
            .filter(|u| !damage.touches(&(u.range.start..u.range.start)))
            .map(|u| u.key.clone())
            .collect()
    };
    let fs = starts(fcs);
    let os = starts(ours);
    let all_ours: std::collections::BTreeSet<&UnitKey> = ours.iter().map(|u| &u.key).collect();
    let all_fcs: std::collections::BTreeSet<&UnitKey> = fcs.iter().map(|u| &u.key).collect();
    for key in &fs {
        if !all_ours.contains(key) {
            offend(key, &|| format!("{key}: only FCS starts a unit here"));
        }
    }
    for key in &os {
        if !all_fcs.contains(key) && !(is_beyond(key, &reach) && aligned(key)) {
            offend(key, &|| format!("{key}: only ours starts a unit here"));
        }
    }
    Verdict {
        relation: if first_divergence.is_some() {
            Relation::Divergent
        } else {
            Relation::OutsideDamage
        },
        compared,
        undamaged: f.len(),
        total: fcs.len(),
        beyond_fcs,
        first_divergence,
        offenders,
    }
}

/// How far into each top-level module FCS's tree reaches: the end of its last
/// declaration unit there (at any depth), or nowhere (offset 0) when it kept
/// none — FCS ranges an emptied anonymous module at the end of the file, which
/// is no measure of what it read.
///
/// FCS's implementation-file `recover` arm drops the rest of a module after an
/// error it cannot resynchronise from, so a declaration past that point has no
/// counterpart in FCS's tree, and no verdict FCS can give about it.
fn fcs_reach(fcs: &[Unit]) -> BTreeMap<usize, usize> {
    let mut reach = BTreeMap::new();
    for u in fcs {
        match u.key.scope.first() {
            None => {
                reach.entry(u.key.start).or_insert(0);
            }
            Some(Scope::Module(i)) => {
                let r = reach.entry(*i).or_insert(u.range.end);
                *r = (*r).max(u.range.end);
            }
            Some(Scope::Nested(_)) => unreachable!("a unit's scope starts at a top-level module"),
        }
    }
    reach
}

/// The byte column of `offset` in `source`, on the lex filter's scale: a
/// file-start UTF-8 BOM is not indentation, so line 1's columns start after
/// it.
fn column(source: &str, offset: usize) -> usize {
    let offset = offset.min(source.len());
    let line_start = match source[..offset].rfind('\n') {
        Some(nl) => nl + 1,
        None if source.starts_with('\u{FEFF}') => '\u{FEFF}'.len_utf8().min(offset),
        None => 0,
    };
    offset - line_start
}

/// Where our units sit against their modules' offside lines.
pub struct Layout<'a> {
    root: SyntaxNode,
    source: &'a str,
    columns: BodyColumns,
}

impl<'a> Layout<'a> {
    /// The layout of `parse`, the parse of `source` under `symbols`.
    pub fn new(parse: &Parse, symbols: &HashSet<String>, source: &'a str) -> Self {
        Layout {
            root: parse.root.clone(),
            source,
            columns: body_columns(parse, symbols, source),
        }
    }

    /// Whether our unit `key` starts on its enclosing module's offside line
    /// (see [`body_columns`]). A unit past FCS's reach is only exempt from
    /// grading when it does: a misaligned one is the debris of a construct our
    /// recovery abandoned (a member body spilled out of its type as a
    /// module-level expression), and is a divergence whether or not FCS kept
    /// anything there.
    ///
    /// A unit's column is its first significant token's, the first at or
    /// after `first_token_from` ([`Unit::first_token_from`]) in a unit of
    /// `scope`. Its key starts at its XML doc comment when it has one, and a
    /// comment is trivia to the offside rule, on whatever column it sits.
    fn is_aligned(&self, scope: &[Scope], first_token_from: usize) -> bool {
        let Some(&body) = self.columns.get(scope) else {
            return false;
        };
        first_significant_token_from(&self.root, first_token_from)
            .is_some_and(|t| column(self.source, usize::from(t.text_range().start())) == body)
    }
}

/// Each module body's offside column, keyed by the scope of the declarations
/// inside it (see [`body_columns`]).
pub type BodyColumns = BTreeMap<Vec<Scope>, usize>;

/// The offside column of every module body in our tree, as our lex filter laid
/// it out: the column of the block its declarations are separated in (see
/// [`declarations_block`]). The lex filter is differentially tested against
/// FCS's, so this does not depend on what either parser made of the body:
/// anchoring on our own first declaration instead would let that declaration,
/// when it is itself debris, align with itself.
///
/// A module is matched to the filter's context by its header keyword. An
/// anonymous module's body is the file's top-level block.
fn body_columns(parse: &Parse, symbols: &HashSet<String>, source: &str) -> BodyColumns {
    let pushes = borzoi_cst::parser::context_pushes(source, symbols, parse.lang);
    // The block anchor of each module body, keyed by its header keyword.
    let mut bodies = BTreeMap::new();
    for (i, push) in pushes.iter().enumerate() {
        let whole_file = match push.kind {
            PushedContext::ModuleBody { whole_file } => whole_file,
            PushedContext::NamespaceBody => true,
            _ => continue,
        };
        if let Some(anchor) = declarations_block(&pushes[i + 1..], push.depth, !whole_file) {
            bodies.insert(push.anchor, anchor);
        }
    }
    let top_level = pushes
        .iter()
        .find(|p| p.depth == 0 && p.kind == PushedContext::SeqBlock)
        .map(|p| p.anchor);
    let body = |node: &SyntaxNode| -> Option<usize> {
        match header_keyword(node) {
            Some(keyword) => bodies.get(&keyword).copied(),
            None => top_level,
        }
        .map(|anchor| column(source, anchor))
    };
    let mut out = BTreeMap::new();
    match parse.root.kind() {
        SyntaxKind::IMPL_FILE => {
            let file = ImplFile::cast(parse.root.clone()).expect("kind already checked");
            for (i, m) in file.modules().enumerate() {
                let scope = vec![Scope::Module(i)];
                if let Some(c) = body(m.syntax()) {
                    out.insert(scope.clone(), c);
                }
                let decls: Vec<ModuleDecl> = m.decls().collect();
                nested_impl_columns(&decls, scope, &body, &mut out);
            }
        }
        SyntaxKind::SIG_FILE => {
            let file = SigFile::cast(parse.root.clone()).expect("kind already checked");
            for (i, m) in file.modules().enumerate() {
                let scope = vec![Scope::Module(i)];
                if let Some(c) = body(m.syntax()) {
                    out.insert(scope.clone(), c);
                }
                let decls: Vec<SigDecl> = m.sig_decls().collect();
                nested_sig_columns(&decls, scope, &body, &mut out);
            }
        }
        other => panic!("unexpected root kind {other:?}"),
    }
    out
}

/// The anchor of the block a module body's declarations are separated in,
/// read off the pushes `after` the body's own context (at `depth`): the
/// `SeqBlock` the body opens. A nested module's body may instead be wrapped
/// in `begin … end` (FCS's `wrappedNamedModuleDefn`, `moduleSpecBlock`): when
/// the body's block opens with a `begin`, its declarations are in the block
/// inside the `begin`.
fn declarations_block(after: &[ContextPush], depth: usize, nested: bool) -> Option<usize> {
    let block = after
        .first()
        .filter(|p| p.kind == PushedContext::SeqBlock && p.depth == depth + 1)?;
    let mut inner = after.iter().skip_while(|p| p.depth <= depth + 1);
    let wrapped = nested
        && inner.next().is_some_and(|p| {
            p.kind == PushedContext::Paren(Opener::Begin)
                && p.depth == depth + 2
                && p.anchor == block.anchor
        });
    if !wrapped {
        return Some(block.anchor);
    }
    inner
        .next()
        .filter(|p| p.kind == PushedContext::SeqBlock && p.depth == depth + 3)
        .map(|p| p.anchor)
}

/// The byte offset of a module's `module` or `namespace` keyword, if it has
/// one: the anchor the lex filter gives its body's context.
fn header_keyword(node: &SyntaxNode) -> Option<usize> {
    node.children_with_tokens()
        .filter_map(|el| el.into_token())
        .find(|t| matches!(t.kind(), SyntaxKind::MODULE_TOK | SyntaxKind::NAMESPACE_TOK))
        .map(|t| usize::from(t.text_range().start()))
}

fn nested_impl_columns(
    decls: &[ModuleDecl],
    scope: Vec<Scope>,
    body: &dyn Fn(&SyntaxNode) -> Option<usize>,
    out: &mut BodyColumns,
) {
    for decl in decls {
        if let ModuleDecl::NestedModule(nested) = decl {
            let mut inner = scope.clone();
            inner.push(Scope::Nested(impl_decl_ast_range(decl).start));
            if let Some(c) = body(nested.syntax()) {
                out.insert(inner.clone(), c);
            }
            let children: Vec<ModuleDecl> = nested.decls().collect();
            nested_impl_columns(&children, inner, body, out);
        }
    }
}

fn nested_sig_columns(
    decls: &[SigDecl],
    scope: Vec<Scope>,
    body: &dyn Fn(&SyntaxNode) -> Option<usize>,
    out: &mut BodyColumns,
) {
    for decl in decls {
        if let SigDecl::NestedModule(nested) = decl {
            let mut inner = scope.clone();
            inner.push(Scope::Nested(sig_decl_ast_range(decl).start));
            if let Some(c) = body(nested.syntax()) {
                out.insert(inner.clone(), c);
            }
            let children: Vec<SigDecl> = nested.sig_decls().collect();
            nested_sig_columns(&children, inner, body, out);
        }
    }
}

/// Whether our unit `key` starts where FCS's tree no longer reaches (see
/// [`fcs_reach`]). A unit in a module FCS does not have at all is not beyond
/// it: that is a module-structure divergence.
fn is_beyond(key: &UnitKey, reach: &BTreeMap<usize, usize>) -> bool {
    match key.scope.first() {
        Some(Scope::Module(i)) => reach.get(i).is_some_and(|&end| key.start >= end),
        _ => false,
    }
}

/// Grade our recovered tree of the implementation file `source` against FCS's.
pub fn recovered_verdict(source: &str) -> Verdict {
    let mut tmp = tempfile::NamedTempFile::with_suffix(".fs").expect("create tempfile");
    std::io::Write::write_all(&mut tmp, source.as_bytes()).expect("write source");
    let json = super::fcs_ast_batch(tmp.path());
    let parse = borzoi_cst::parser::parse(source);
    grade(&parse, &HashSet::new(), &json, source)
}

/// Grade our recovered tree of the implementation file `source` against FCS's,
/// asserting the relation holds (exactly or outside the damage) and that at
/// least `min_compared` undamaged units were compared, so the case cannot pass
/// by damaging everything. Returns the verdict for further assertions.
#[track_caller]
pub fn assert_recovered_trees_agree(source: &str, min_compared: usize) -> Verdict {
    let mut tmp = tempfile::NamedTempFile::with_suffix(".fs").expect("create tempfile");
    std::io::Write::write_all(&mut tmp, source.as_bytes()).expect("write source");
    let json = super::fcs_ast_batch(tmp.path());
    let parse = borzoi_cst::parser::parse(source);
    assert_graded_trees_agree(&parse, &json, source, min_compared)
}

/// [`assert_recovered_trees_agree`] for a caller that already holds our
/// `parse` of `source` and FCS's `json` record of it.
#[track_caller]
pub fn assert_graded_trees_agree(
    parse: &Parse,
    json: &str,
    source: &str,
    min_compared: usize,
) -> Verdict {
    let verdict = grade(parse, &HashSet::new(), json, source);
    assert!(
        verdict.relation != Relation::Divergent,
        "recovered trees diverge for {source:?}: {}\n{}\n  our errors: {:?}",
        verdict.token(),
        verdict.first_divergence.as_deref().unwrap_or(""),
        parse.errors,
    );
    assert!(
        verdict.compared >= min_compared,
        "only {} undamaged units compared for {source:?} (want ≥ {min_compared}): {}",
        verdict.compared,
        verdict.token(),
    );
    verdict
}

/// [`physical_shifts`] inverts FCS's `range.ApplyLineDirectives` exactly: over
/// every list of up to three directives on lines 1–6 naming lines 0–4, in a
/// file of 9 lines, the shifts for each line's mapped number include its own,
/// and each shift lands on a line of the file that maps back to that number.
#[test]
fn physical_shifts_invert_fcs_line_directives() {
    let forward = |directives: &[(i64, i64)], line: i64| match directives
        .iter()
        .rev()
        .find(|&&(at, _)| line > at)
    {
        Some(&(at, target)) => target + line - at - 1,
        None => line,
    };
    let mut lists: Vec<Vec<(i64, i64)>> = vec![Vec::new()];
    for _ in 0..3 {
        let longer: Vec<_> = lists
            .iter()
            .flat_map(|list| {
                let after = list.last().map_or(1, |&(at, _)| at + 1);
                (after..=6).flat_map(move |at| {
                    (0..=4).map(move |target| {
                        let mut list = list.clone();
                        list.push((at, target));
                        list
                    })
                })
            })
            .collect();
        lists.extend(longer);
    }
    for directives in &lists {
        for line in 1..=9 {
            let mapped = forward(directives, line);
            let shifts = physical_shifts(directives, mapped, 9);
            assert!(
                shifts.contains(&(line - mapped)),
                "{directives:?}: line {line} maps to {mapped}, shifts {shifts:?}"
            );
            for shift in shifts {
                assert!(
                    (1..=9).contains(&(mapped + shift)),
                    "{directives:?}: shift {shift} from {mapped} leaves the file"
                );
                assert_eq!(
                    forward(directives, mapped + shift),
                    mapped,
                    "{directives:?}: shift {shift} from {mapped}"
                );
            }
        }
    }
}

/// A module body's offside column is the lex filter's, whatever the parsers
/// made of the body. Here the body's block opens on a stray `member`, so the
/// spilled `this.Foo` (column 11) is off the line. An anonymous module's body
/// is the file's top-level block.
#[test]
fn body_columns_are_the_lex_filters() {
    let source = "module M\nmodule N =\n    member this.Foo\n";
    let columns = body_columns(&borzoi_cst::parser::parse(source), &HashSet::new(), source);
    assert_eq!(columns.get(&vec![Scope::Module(0)]), Some(&0));
    assert_eq!(
        columns.get(&vec![Scope::Module(0), Scope::Nested(9)]),
        Some(&4)
    );
    let anonymous = "  let x = 1\n  let y = 2\n";
    let columns = body_columns(
        &borzoi_cst::parser::parse(anonymous),
        &HashSet::new(),
        anonymous,
    );
    assert_eq!(columns.get(&vec![Scope::Module(0)]), Some(&2));
}

/// One cell of [`layout_grid`]: a module body laid out on a known offside
/// column, with the alignment the generator intends for each place a unit may
/// start.
pub struct LayoutCase {
    pub source: String,
    /// The scope of the declarations in the laid-out body.
    pub scope: Vec<Scope>,
    /// The body's offside column, as the generator placed it.
    pub column: usize,
    /// Each offset a unit may start at, and whether a unit starting there is
    /// on the body's offside line.
    pub aligned: BTreeMap<usize, bool>,
    /// Where the stray `member`'s `this.Foo` starts, when it has one: an
    /// expression FCS does not keep, off the body's offside line.
    pub spill: Option<usize>,
    /// The cell with its doc comment and attribute removed: every cell of a
    /// family lays out the same declarations.
    pub family: String,
}

/// A module body on a known column: an optional `let a = 0`, a stray `member`
/// or `member this.Foo` (whose spill, `this.Foo`, is off the line), then
/// optionally `let b = 1` and `let c = 2`. The grid is the body's host (an
/// anonymous module, a named top-level one, or a nested one opened by `=` or
/// by `= begin … end`, at two indentations) × whether the file starts with a
/// UTF-8 BOM (which is not indentation), a line directive, or neither ×
/// whether `let a` leads × the stray
/// line × whether the trailing declarations follow, and if they do, whether
/// `let b` carries a doc comment, and on which column × whether it carries an
/// attribute.
///
/// With no `let a`, a `begin` four columns in sits on the spill's column, so
/// a body column read off the `begin` would align the spill with itself; with
/// no trailing declarations, the spill is past FCS's reach, where only its
/// alignment decides whether it is graded.
pub fn layout_grid() -> Vec<LayoutCase> {
    #[derive(Clone, Copy, Debug)]
    enum Host {
        Anonymous,
        TopLevel,
        Equals(usize),
        Begin(usize),
    }
    let hosts = [
        Host::Anonymous,
        Host::TopLevel,
        Host::Equals(2),
        Host::Equals(4),
        Host::Begin(2),
        Host::Begin(4),
    ];
    let line = |source: &mut String, col: usize, text: &str| {
        source.push_str(&" ".repeat(col));
        let at = source.len();
        source.push_str(text);
        source.push('\n');
        at
    };
    let mut out = Vec::new();
    // What the file starts with, none of which is layout: a UTF-8 BOM, or a
    // line directive, which FCS applies to its diagnostics but not its tree.
    let prefixes = ["", "\u{FEFF}", "# 1000 \"generated.fs\"\n"];
    for (host, prefix) in hosts.into_iter().flat_map(|h| prefixes.map(|p| (h, p))) {
        for lead in [false, true] {
            for spill in [false, true] {
                // `None`: no trailing declarations; otherwise `let b`'s doc
                // comment column (relative to the body's) and attribute.
                let tails = std::iter::once(None).chain(
                    [None, Some(0), Some(2)]
                        .into_iter()
                        .flat_map(|doc| [false, true].map(|attr| Some((doc, attr)))),
                );
                for tail in tails {
                    let mut source = String::from(prefix);
                    if !matches!(host, Host::Anonymous) {
                        source.push_str("module M\n");
                    }
                    let nested = source.len();
                    let (scope, column) = match host {
                        Host::Anonymous | Host::TopLevel => (vec![Scope::Module(0)], 0),
                        Host::Equals(i) => {
                            source.push_str("module N =\n");
                            (vec![Scope::Module(0), Scope::Nested(nested)], i)
                        }
                        Host::Begin(i) => {
                            source.push_str("module N = begin\n");
                            (vec![Scope::Module(0), Scope::Nested(nested)], i)
                        }
                    };
                    let mut aligned = BTreeMap::new();
                    if lead {
                        aligned.insert(line(&mut source, column, "let a = 0"), true);
                    }
                    let spill = if spill {
                        let member = line(&mut source, column, "member this.Foo");
                        aligned.insert(member, true);
                        aligned.insert(member + "member ".len(), false);
                        Some(member + "member ".len())
                    } else {
                        aligned.insert(line(&mut source, column, "member"), true);
                        None
                    };
                    if let Some((doc, attr)) = tail {
                        if let Some(d) = doc {
                            aligned.insert(line(&mut source, column + d, "/// docs"), true);
                        }
                        if attr {
                            aligned.insert(line(&mut source, column, "[<A>]"), true);
                        }
                        aligned.insert(line(&mut source, column, "let b = 1"), true);
                        aligned.insert(line(&mut source, column, "let c = 2"), true);
                    }
                    if matches!(host, Host::Begin(_)) {
                        source.push_str("end\n");
                    }
                    out.push(LayoutCase {
                        source,
                        scope,
                        column,
                        aligned,
                        spill,
                        family: format!(
                            "{host:?} lead={lead} spill={} tail={}",
                            spill.is_some(),
                            tail.is_some()
                        ),
                    });
                }
            }
        }
    }
    out
}

/// Over [`layout_grid`]: every module body's offside column is the one the
/// generator laid its declarations on, whatever wraps the body; and a unit
/// is on that line exactly when the generator put its declaration there,
/// whatever the column of its doc comment.
#[test]
fn body_columns_and_alignment_follow_the_generated_layout() {
    let mut failures = Vec::new();
    for case in layout_grid() {
        let source = case.source.as_str();
        let parse = borzoi_cst::parser::parse(source);
        let layout = Layout::new(&parse, &HashSet::new(), source);
        if layout.columns.get(&case.scope) != Some(&case.column) {
            failures.push(format!(
                "{source:?}: body column {:?}, laid out on {}",
                layout.columns.get(&case.scope),
                case.column
            ));
            continue;
        }
        for unit in our_units(&parse) {
            if unit.key.scope != case.scope {
                continue;
            }
            // A unit starting anywhere the generator did not place one is
            // debris this property says nothing about.
            let Some(&want) = case.aligned.get(&unit.key.start) else {
                continue;
            };
            let got = layout.is_aligned(&unit.key.scope, unit.first_token_from());
            if got != want {
                failures.push(format!(
                    "{source:?}: {} is {}aligned, laid out {}",
                    unit.key,
                    if got { "" } else { "not " },
                    if want { "on the line" } else { "off it" },
                ));
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// Line endings are layout-neutral: `source` with every `\n` spelled `\r\n`
/// must give our parser the same units, offsets mapped back. FCS counts lines
/// at `\n` either way, so a unit that moves is a defect whatever FCS does.
/// Returns what differs.
pub fn crlf_units_differ(source: &str) -> Option<String> {
    let crlf = source.replace('\n', "\r\n");
    // The LF offset of a CRLF offset: one byte less for each `\r` before it.
    let lf = |o: usize| o - crlf[..o].matches("\r\n").count();
    let map = |k: &UnitKey| UnitKey {
        scope: k
            .scope
            .iter()
            .map(|s| match s {
                Scope::Module(i) => Scope::Module(*i),
                Scope::Nested(o) => Scope::Nested(lf(*o)),
            })
            .collect(),
        start: lf(k.start),
        kind: k.kind.clone(),
    };
    let keys = |units: Vec<Unit>| units.into_iter().map(|u| u.key).collect::<Vec<_>>();
    let want = keys(our_units(&borzoi_cst::parser::parse(source)));
    let got: Vec<UnitKey> = keys(our_units(&borzoi_cst::parser::parse(&crlf)))
        .iter()
        .map(map)
        .collect();
    (want != got).then(|| {
        let show = |ks: &[UnitKey]| {
            ks.iter()
                .map(|k| k.to_string())
                .collect::<Vec<_>>()
                .join(", ")
        };
        format!("LF: [{}]\nCRLF: [{}]", show(&want), show(&got))
    })
}

/// Grades sources that nobody chose one by one: a table's product, or random ones.
/// `cases` are `(name, source)` pairs, each parsed by us and by FCS. Everything
/// that differs from FCS is held to `main`, and nothing else is. Whoever adds a
/// source to a hand-made grid has to answer for how we read it; these only show
/// whether we read one worse than `main` does. Each difference is a line:
///
/// - `{name} | FCS accepts, we reject`, `both accept, with different trees`,
///   `both accept, and a tree cannot be compared` (its normaliser does not model
///   it), `FCS rejects, we accept` or `we panic`;
/// - `{name} | loses {kind}@{offset} `{first line}`` for a declaration FCS keeps and
///   we do not, matched by start and kind; the file's header unit is not graded,
///   its first declaration is;
/// - `{name} | places {kind}@{offset} `{first line}` in {ours}, FCS in {fcs}` for one
///   that we keep in another module;
/// - `{name} | loses {what} {n} of {total}` for each thing inside a declaration
///   that FCS has more of than we do, in the whole file ([`Inside`]): `member`,
///   `object member`, `type after and` or `binding after and`;
/// - `{name} | is not compared` where either tree has a node that its normaliser
///   does not model, so that a tree coming to have one is a difference too.
///
/// With [`Compared::Verdicts`], only the first of these.
///
/// The lines are pinned in `tests/manifests/{sweep}.txt`, and each must be in the
/// base file, which has those of the parser on `main` (`tools/cst-grid-base.sh`).
/// `accepted` names the ones it does not have, each with its reason at the call
/// site. `update` is the command that regenerates the manifest, for the failure
/// message.
///
/// With `explain` naming one case, prints its source and its lines and checks
/// nothing.
pub fn check_sources_no_worse_than_on_main(
    sweep: &str,
    compared: Compared,
    update: &str,
    cases: &[(String, String)],
    accepted: &[&str],
    explain: Option<&str>,
) {
    use super::par_map;
    use borzoi_oracle_harness::manifest::Manifest;

    if let Some(wanted) = explain {
        let (name, source) = cases
            .iter()
            .find(|(name, _)| name == wanted)
            .unwrap_or_else(|| panic!("no case is named {wanted:?}"));
        println!("{source}");
        for line in differences_from_fcs(compared, name, source) {
            println!("{line}");
        }
        return;
    }
    let lines: Vec<String> = par_map(cases.len(), |i| {
        differences_from_fcs(compared, &cases[i].0, &cases[i].1)
    })
    .into_iter()
    .flatten()
    .collect();
    super::corpus_manifest::check_no_worse_than_base(sweep, &lines, accepted);
    let actual = Manifest::from_entries(lines).expect("one line per case and finding");
    super::corpus_manifest::check_manifest(sweep, &actual, update);
}

/// What [`check_sources_no_worse_than_on_main`] compares of each source.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Compared {
    /// The verdict, and the tree of a source that both accept.
    Verdicts,
    /// Those, and the declarations and members kept.
    Everything,
}

/// The lines of [`check_sources_no_worse_than_on_main`] for one source.
fn differences_from_fcs(compared: Compared, name: &str, source: &str) -> Vec<String> {
    use super::{fcs_ast_batch, fcs_parse_had_errors};
    use std::io::Write;

    let mut tmp = tempfile::NamedTempFile::with_suffix(".fs").expect("create tempfile");
    tmp.write_all(source.as_bytes()).expect("write source");
    let json = fcs_ast_batch(tmp.path());
    let fcs_accepts = !fcs_parse_had_errors(&json);
    // A parse that panics keeps nothing.
    let parse = catch_unwind_silent(|| borzoi_cst::parser::parse(source)).ok();
    // `Err` for a tree that its normaliser does not model.
    let normalise = |f: &dyn Fn() -> NormalisedRoot| {
        catch_unwind_silent(std::panic::AssertUnwindSafe(f)).map_err(|_| ())
    };
    let fcs = normalise(&|| normalise_fcs_dump(&json));
    let ours = parse
        .as_ref()
        .map(|parse| normalise(&|| normalise_parse(parse)));

    let mut lines = Vec::new();
    match &parse {
        None => lines.push(format!("{name} | we panic")),
        Some(parse) if fcs_accepts && !parse.errors.is_empty() => {
            lines.push(format!("{name} | FCS accepts, we reject"));
        }
        Some(parse) if !fcs_accepts && parse.errors.is_empty() => {
            lines.push(format!("{name} | FCS rejects, we accept"));
        }
        Some(_) => {
            if fcs_accepts {
                let ours = ours.as_ref().expect("a parse that did not panic");
                lines.extend(
                    accepted_trees_differ(ours, &fcs).map(|what| format!("{name} | {what}")),
                );
            }
        }
    }
    if compared == Compared::Verdicts {
        return lines;
    }
    let our_units = parse.as_ref().map_or_else(Vec::new, our_units);
    for unit in fcs_units(&json, source) {
        let UnitKey { scope, start, kind } = &unit.key;
        if kind == "Module" && scope.is_empty() {
            continue;
        }
        let line = source[*start..].lines().next().unwrap_or("");
        match our_units
            .iter()
            .find(|o| o.key.start == *start && o.key.kind == *kind)
        {
            None => lines.push(format!("{name} | loses {kind}@{start} `{line}`")),
            Some(o) if o.key.scope != *scope => lines.push(format!(
                "{name} | places {kind}@{start} `{line}` in {}, FCS in {}",
                show_scope(&o.key.scope),
                show_scope(scope)
            )),
            Some(_) => {}
        }
    }
    match (&ours, &fcs) {
        (Some(Err(())), _) | (_, Err(())) => lines.push(format!("{name} | is not compared")),
        (ours, Ok(fcs)) => {
            let mut fcs = inside(fcs);
            fcs.object_members = fcs_object_members(&json);
            let mut kept = ours.iter().flatten().map(inside).next().unwrap_or_default();
            kept.object_members = parse.as_ref().map_or(0, our_object_members);
            for ((what, ours), (_, fcs)) in kept.counts().into_iter().zip(fcs.counts()) {
                lines.extend(
                    (ours..fcs).map(|n| format!("{name} | loses {what} {} of {fcs}", n + 1)),
                );
            }
        }
    }
    lines
}

/// The finding for a source that both accept, given each side's tree, `Err` where
/// its normaliser does not model it.
fn accepted_trees_differ<T: PartialEq>(
    ours: &Result<T, ()>,
    fcs: &Result<T, ()>,
) -> Option<&'static str> {
    match (ours, fcs) {
        (Ok(ours), Ok(fcs)) if ours == fcs => None,
        (Ok(_), Ok(_)) => Some("both accept, with different trees"),
        _ => Some("both accept, and a tree cannot be compared"),
    }
}

/// A unit's enclosing modules, outermost first, as `module[0]/nested@12`.
fn show_scope(scope: &[Scope]) -> String {
    let parts: Vec<String> = scope
        .iter()
        .map(|s| match s {
            Scope::Module(i) => format!("module[{i}]"),
            Scope::Nested(at) => format!("nested@{at}"),
        })
        .collect();
    if parts.is_empty() {
        "the file".to_string()
    } else {
        parts.join("/")
    }
}

/// How many of each thing a file holds inside its declarations, in every module
/// and nested module. A declaration is matched by its start and kind alone, so
/// one that we keep without these would show no difference.
#[derive(Debug, Clone, Copy, Default)]
struct Inside {
    /// Each type definition's object-model and outer members, and each exception's,
    /// an interface block's members among them.
    members: usize,
    /// The same of each object expression, its value bindings among them.
    object_members: usize,
    /// The definitions of a `type … and …` after the first.
    types_after_and: usize,
    /// The bindings of a `let … and …` after the first, a class's among them.
    bindings_after_and: usize,
}

impl Inside {
    /// Each count, by the name that a finding has for it.
    fn counts(self) -> [(&'static str, usize); 4] {
        [
            ("member", self.members),
            ("object member", self.object_members),
            ("type after and", self.types_after_and),
            ("binding after and", self.bindings_after_and),
        ]
    }

    fn add_members(&mut self, members: &[NormalisedMember]) {
        self.members += members.len();
        for member in members {
            match member {
                NormalisedMember::Interface {
                    members: Some(inner),
                    ..
                } => self.add_members(inner),
                NormalisedMember::LetBindings { bindings, .. } => {
                    self.bindings_after_and += bindings.len().saturating_sub(1);
                }
                _ => {}
            }
        }
    }

    fn add_decls(&mut self, decls: &[NormalisedDecl]) {
        for decl in decls {
            match decl {
                NormalisedDecl::Types(defs) => {
                    self.types_after_and += defs.len().saturating_sub(1);
                    for def in defs {
                        if let NormalisedTypeRepr::ObjectModel { members, .. } = &def.repr {
                            self.add_members(members);
                        }
                        self.add_members(&def.members);
                    }
                }
                NormalisedDecl::Exception(def) => self.add_members(&def.members),
                NormalisedDecl::NestedModule { decls, .. } => self.add_decls(decls),
                NormalisedDecl::Let { bindings, .. } => {
                    self.bindings_after_and += bindings.len().saturating_sub(1);
                }
                NormalisedDecl::Expr(_)
                | NormalisedDecl::Open { .. }
                | NormalisedDecl::ModuleAbbrev { .. }
                | NormalisedDecl::Attributes(_)
                | NormalisedDecl::HashDirective { .. } => {}
            }
        }
    }
}

/// All of [`Inside`] but the object members, which are in expressions.
fn inside(root: &NormalisedRoot) -> Inside {
    let mut out = Inside::default();
    if let NormalisedRoot::Impl(file) = root {
        for module in &file.modules {
            out.add_decls(&module.decls);
        }
    }
    out
}

/// [`Inside::object_members`] of our tree.
fn our_object_members(parse: &Parse) -> usize {
    parse
        .root
        .descendants()
        .filter_map(ObjExpr::cast)
        .map(|object| {
            let extra: usize = object
                .extra_impls()
                .map(|member| match member {
                    MemberDefn::Interface(interface) => 1 + interface.members().count(),
                    _ => 1,
                })
                .sum();
            object.bindings().count() + object.members().count() + extra
        })
        .sum()
}

/// [`Inside::object_members`] of an FCS dump: the lists of each
/// `SynExpr.ObjExpr(objType, argOptions, withKeyword, bindings, members,
/// extraImpls, …)` and of each `SynInterfaceImpl(interfaceTy, withKeyword,
/// bindings, members, …)` among the last.
fn fcs_object_members(json: &str) -> usize {
    fn length(value: &Value) -> usize {
        value.as_array().map_or(0, Vec::len)
    }
    fn walk(value: &Value) -> usize {
        let here = match (&value["Case"], value["Fields"].as_array()) {
            (Value::String(case), Some(fields)) if case == "ObjExpr" => {
                let extra: usize = fields[5]
                    .as_array()
                    .map_or(&[][..], |impls| impls)
                    .iter()
                    .map(|one| 1 + length(&one["Fields"][2]) + length(&one["Fields"][3]))
                    .sum();
                length(&fields[3]) + length(&fields[4]) + extra
            }
            _ => 0,
        };
        let below: usize = match value {
            Value::Array(items) => items.iter().map(walk).sum(),
            Value::Object(fields) => fields.values().map(walk).sum(),
            _ => 0,
        };
        here + below
    }
    walk(&crate::common::fcs_record::read_fcs_record(json))
}

/// A tree that cannot be compared is a finding, whichever side it is on.
#[test]
fn an_accepted_tree_that_cannot_be_compared_is_a_finding() {
    let uncompared = Some("both accept, and a tree cannot be compared");
    assert_eq!(accepted_trees_differ(&Ok(1), &Ok(1)), None);
    assert_eq!(
        accepted_trees_differ(&Ok(1), &Ok(2)),
        Some("both accept, with different trees")
    );
    assert_eq!(accepted_trees_differ(&Err(()), &Ok(1)), uncompared);
    assert_eq!(accepted_trees_differ(&Ok(1), &Err(())), uncompared);
    assert_eq!(accepted_trees_differ::<u8>(&Err(()), &Err(())), uncompared);
}

/// Both sides count what is inside each kind of declaration that can hold
/// something, and count it alike.
#[test]
fn what_is_inside_a_declaration_is_counted() {
    use std::io::Write;
    // The source, then members, object members, types and bindings after `and`.
    let cases = [
        (
            "type T() =\n    member _.M = 1\n    member _.N = 2\n",
            [3, 0, 0, 0],
        ),
        ("type T = { X: int } with member _.M = 1\n", [1, 0, 0, 0]),
        (
            "type T() =\n    interface I with\n        member _.M = 1\n",
            [3, 0, 0, 0],
        ),
        ("exception E with\n    member _.M = 1\n", [1, 0, 0, 0]),
        (
            "module A =\n    exception E with\n        member _.M = 1\n",
            [1, 0, 0, 0],
        ),
        ("type T = int\nand U = int\nand V = int\n", [0, 0, 2, 0]),
        ("let rec f = 1\nand g = 2\n", [0, 0, 0, 1]),
        (
            "type T() =\n    let rec f = 1\n    and g = 2\n",
            [2, 0, 0, 1],
        ),
        (
            "let o = f { new I with\n              member _.M = 1\n              member _.N = 2 }\n",
            [0, 2, 0, 0],
        ),
        (
            "let o = { new I with\n            member _.M = 1\n          interface J with\n            member _.N = 2 }\n",
            [0, 3, 0, 0],
        ),
        ("let o = { new T() with X = 1 and Y = 2 }\n", [0, 2, 0, 0]),
    ];
    for (source, wanted) in cases {
        let mut tmp = tempfile::NamedTempFile::with_suffix(".fs").expect("create tempfile");
        tmp.write_all(source.as_bytes()).expect("write source");
        let json = super::fcs_ast_batch(tmp.path());
        assert!(!super::fcs_parse_had_errors(&json), "{source:?}");
        let parse = borzoi_cst::parser::parse(source);
        let mut fcs = inside(&normalise_fcs_dump(&json));
        fcs.object_members = fcs_object_members(&json);
        let mut ours = inside(&normalise_parse(&parse));
        ours.object_members = our_object_members(&parse);
        assert_eq!(fcs.counts().map(|(_, n)| n), wanted, "FCS, {source:?}");
        assert_eq!(ours.counts().map(|(_, n)| n), wanted, "ours, {source:?}");
    }
}
