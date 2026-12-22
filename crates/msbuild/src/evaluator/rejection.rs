//! What may make MSBuild reject the whole project (#820, #845, #783), and the
//! withdrawal that follows: [`crate::ParsedProject::rejection`].
//!
//! MSBuild fails the evaluation when an import it makes names no file it can
//! load, when a file it loads breaks its loader's schema ([`judge_load_time`],
//! #888, #917), or when a condition it evaluates throws, and then has no value
//! for anything. The walk records the first such construct as a [`Rejection`]
//! (the first [`RejectionCertainty::Certain`] one, if any) and keeps going,
//! for the read set and the diagnostics; [`State::into_project`] withdraws
//! what it publishes.
//!
//! **Possible.** A [`RejectionCertainty::Possible`] site claims nothing about
//! MSBuild, so it needs no proof that MSBuild reaches it. The import sites are:
//!
//! - an import the walk took whose path is empty or absent, which failed to
//!   load ([`State::push`]), or whose path it could not compute and may load
//!   nothing ([`taken_import_with_undecided_path`]);
//! - an import whose gate the walk could not decide and skipped, which MSBuild
//!   may make ([`undecided_import`]), and each import of an `<ImportGroup>` the
//!   walk skipped so ([`undecided_import_group`]);
//! - a `Directory.Build.*` import point the walk could not decide
//!   (`directory_build::visit_point`, through [`may_load_nothing_at`]).
//!
//! An import under a gate the walk could not decide is excused when the gate
//! is false whenever MSBuild's `Exists` of the import's own `Project` text is
//! (`Exists` as a conjunct, [`condition::requires_exists`]) and nothing is at
//! that path. `Exists` is true of a directory and of a dangling link, neither
//! of which an import loads, so either is still a rejection.
//!
//! A condition is a site too ([`judge_condition_rejection`]): one the walk
//! evaluates to [`condition::Outcome::Illegal`], or one whose evaluation stops
//! at an operand MSBuild may throw on (a property function the walk does not
//! model, reached on values it holds or on a name it holds no value of, since
//! the walk knows nothing of what such a function does on any value:
//! `'$(B.Contains(null))'` throws on every `B`, #1352). So is one MSBuild
//! may evaluate where the walk does not: under a gate the walk could not
//! decide from certain inputs ([`judge_unwalked`]), and every condition of
//! the item pass, judged group by group ([`judge_deferred`]) because MSBuild
//! evaluates an item's condition, and an `Include` item's metadata
//! conditions, whatever its group's or its own gate holds.
//!
//! So is a property function MSBuild throws on (an indexer out of range, a
//! malformed `[MSBuild]::Version*` operand: [`properties::Issue::Throws`]) in
//! text it evaluates: a property body, walked or not ([`judge_unwalked_body`]),
//! an item's attributes and metadata, an item definition's
//! ([`judge_throwing_expression`]). One the walk does not model in such text
//! is no site yet (#1094): the SDK's own bodies call several on certain
//! values; nor is one reading item metadata in a metadatum, which MSBuild
//! hands the metadatum's value ([`judge_metadata_text`]). An item metadatum
//! the project writes is the exception: outside a closed grammar of text
//! that cannot throw ([`metadata_cannot_throw`]) it is a Possible site,
//! whatever the walk models of it. Nor is a modelled throw on a
//! value the walk holds none of (a write it refused to compute, a reserved
//! name it does not seed), in a condition or a text, unless it throws
//! whatever values are tried for that name: whether MSBuild's own value
//! throws is the judgement over the values a name may hold, #1009's second
//! stage (#1201). A leaf of a condition that reads such a name has none of
//! MSBuild's booleans, so what comes after it is reached perhaps, and judged
//! on the values held. In content the walk does not take
//! ([`State::speculating`]) no value is tried for any name: a throw on the
//! values held is a Possible site there, whatever names it read (#1164).
//!
//! So is a `<UsingTask>` MSBuild refuses as it registers the task without an
//! expression throwing: a name that expands to empty, a flag no boolean, a
//! type it does not take, a body under no task factory
//! ([`judge_using_task`], #1099).
//!
//! **Certain.** A [`RejectionCertainty::Certain`] site is a claim the
//! differentials grade, so it needs MSBuild to reach the construct for
//! certain ([`reach_is_certain`]): the walk has hidden nothing before it
//! ([`State::walk_opaque`]), it is in no doubted `Directory.Build.*` walk and
//! behind no import gate the walk did not decide from certain inputs
//! (`directory_build::reached_for_certain`), and every gate around it in its
//! file was decided from certain inputs ([`State::reach_doubted`]). The walk
//! never descends a `<Target>`, which MSBuild does not evaluate. On top of
//! that:
//!
//! - an import that failed to load ([`import_failure_certainty`]) or has no
//!   path ([`State::note_unloadable_import`]) must name its path from certain
//!   values ([`import_path_is_certain`]) and not be a duplicate MSBuild skips,
//!   which the walk's own skip settles before it tries the file. Only a
//!   missing file at a path with nothing to collapse and an empty path are
//!   claimed: what the walk's XML reader and file system call malformed or
//!   unreadable, MSBuild may read;
//! - an illegal condition must throw whatever the names it reaches that the
//!   walk is not certain of hold, the stale channel included
//!   ([`judge_condition_rejection`]): a syntax error, or an ill-typed operand
//!   (MSB4086, a non-boolean scalar) or a property function MSBuild throws on,
//!   reached, left to right, through operands of certain value. What an
//!   operand MSBuild never reaches reads does not matter;
//! - a property function MSBuild throws on in text must read only names the
//!   walk is certain of ([`judge_throwing_expression`]).
//!
//! Short of that, the same construct is a Possible site.
//!
//! Where MSBuild evaluates a condition at all is pinned against the oracle in
//! `tests/all/condition_diff.rs`'s `where_msbuild_evaluates_a_condition`: never
//! under a false `<PropertyGroup>`, `<ItemDefinitionGroup>` (or false item
//! definition) or `<ImportGroup>`, an unchosen `<When>` (nor a `<When>` after
//! the chosen one), on or inside a `<Target>`, or on a write of a global
//! property; always for an `<ItemGroup>`'s items and an `Include` item's
//! metadata; an `Update` item's metadata only when the update applies.
//!
//! "Always" is design-time evaluation's rule (the editable `Project`, which
//! `dotnet msbuild -getProperty:` with no target also builds), and the one
//! these judgements follow. A build (`ProjectInstance`: `dotnet build`, `dotnet
//! restore`) evaluates an item under a false gate not at all, so it accepts
//! every project whose only illegal condition sits there. Design-time
//! evaluation rejects every project a build rejects, so a withdrawal by this
//! rule commits nothing a build rejects; a Certain claim on such an item is a
//! claim about design-time evaluation. The same test pins which projects only
//! design-time evaluation rejects.
//!
//! **What is not judged.** Content the walk did not see may hold an import
//! that fails, or rewrite a value so that one the walk reached fails; the walk
//! cannot know of either. So for a Possible import site, a doubt that is only
//! the walk's opacity — an undefined read that would be exact had the walk
//! seen every write, or a value hidden content may have rewritten
//! ([`super::Trust::stale`]) — is that content's doubt, and the judgement reads
//! such a name as the walk holds it ([`certain_but_for_opacity`]), as every
//! reader but the import points and the Compile items does (#792). Nor is an
//! SDK the walk cannot resolve: its resolver may decline one MSBuild resolves.
//! The pure walker follows no import and judges none; it judges conditions.
//!
//! **The second walk.** A write the walk refuses to compute (an item
//! reference, a property function it does not model) unbinds its name and
//! leaves a mark on it ([`super::Trust::refused`]) that a later clean write
//! keeps, for the import points. The judgement reads that mark as doubt too
//! ([`directory_build::is_certain`]), and which of a text's throws it names,
//! and where a site is certain, turn on that doubt: a throw on a name read
//! certain is the one a walk names, and a refused-then-rebound name is
//! doubted though the build holds its value (#1153). So wherever the first
//! walk's judgement read a name it
//! doubts only for such a mark, the project having written it again after
//! the refusal ([`State::rewritten_after_refusal`], [`State::second_walk_needed`]),
//! the evaluation is walked a second time,
//! its judgement holding such a bound name certain where it names which of a
//! text's throws reached for certain is the site
//! ([`directory_build::is_certain_setting_aside_refusal`],
//! [`judge_throwing_expression`]), and every site the second
//! walk notes that the first did not is adopted as a Possible one, after the
//! first walk's ([`State::adopt_second_walk`]). It reaches what the first
//! walk reaches, so it can only add sites. The
//! walks name a site by its construct in the source, not by where their
//! courses took them, which may part: a site one notes may leave a
//! `<Choose>` undecided that the other decides. Each walk decides its own
//! course and reach with the walk's own code, so the second claims nothing:
//! it only declines more. The two readings bracket the judgement's doubt about
//! a refused-then-rebound name; a name neither reading settles (the #1051
//! class) is not this walk's to find.

use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::path::{Path, PathBuf};

use roxmltree::Node;

use crate::diagnostic::ImportFailReason;
use crate::document::{self, attribute};
use crate::imports::normalise;
use crate::{DiagnosticKind, Rejection, RejectionCause, RejectionCertainty, UnloadableImport};

use super::item_pass::{DeferredGroupKind, expand_silent, metadata_attribute};
use super::observed::{self, EntryKind};
use super::{
    Arm, PathOf, SdkResolution, Speculation, State, collect_element_text, condition,
    condition_exists, directory_build, import_dedup_key, loader, properties, sdk_import_path,
    sdk_project_in_alphabet, sdk_project_under_root, sdk_project_written_rooted,
    sdk_root_is_reparsed,
};

impl State<'_> {
    /// Record that MSBuild may reject the project, or does (`certainty`), for
    /// `cause`, at `span`: the first certain construct, else the first, is the
    /// evaluation's [`Rejection`], and each gets a [`crate::DiagnosticKind::Rejected`]
    /// or [`crate::DiagnosticKind::MayBeRejected`].
    pub(super) fn note_rejection(
        &mut self,
        certainty: RejectionCertainty,
        cause: RejectionCause,
        span: Range<usize>,
    ) {
        self.note_rejection_at(certainty, cause, span, 0);
    }

    /// [`Self::note_rejection`] of a site in the text of its element at
    /// `text` ([`text_at`]).
    fn note_rejection_at(
        &mut self,
        certainty: RejectionCertainty,
        cause: RejectionCause,
        span: Range<usize>,
        text: u32,
    ) {
        let replaces = match &self.rejection {
            None => true,
            Some(held) => {
                held.certainty == RejectionCertainty::Possible
                    && certainty == RejectionCertainty::Certain
            }
        };
        let rejection = Rejection {
            certainty,
            cause,
            span: self.effective_span(span.clone()),
            origin: self.current_origin(),
        };
        let kind = rejection.diagnostic_kind();
        // `push` records the diagnostic first, at this index, whatever it
        // pushes after it.
        self.noted_sites.push(NotedSite {
            construct: SiteConstruct {
                file: self.site_file.clone(),
                start: span.start,
                end: span.end,
                text,
            },
            diagnostic: self.diagnostics.len(),
        });
        if replaces {
            self.rejection = Some(rejection);
        }
        self.push(kind, span);
    }

    /// Adopt `second`'s sites that this walk did not note, each as a
    /// [`RejectionCertainty::Possible`] one (see the module docs, "The second
    /// walk"): `second` is this evaluation walked again, its rejection
    /// judgement holding a name refused then rebound certain.
    ///
    /// A site is the same in both walks where its construct ([`SiteConstruct`])
    /// and cause are, however the walks' courses part (a site one notes may
    /// leave a `<Choose>` undecided that the other decides), and a construct
    /// the second walk notes more than once is adopted once. The adopted ones
    /// follow this walk's
    /// diagnostics, in the order the second walk noted them, and the first of
    /// them is the evaluation's [`Rejection`] where this walk noted none. The
    /// order claims nothing about MSBuild's: a possible site is one that may
    /// make it reject the project, not the one it would report. A site
    /// adopted so is pushed as it stands: the effects [`Self::push`] has
    /// besides concern values the rejection withdraws.
    pub(super) fn adopt_second_walk(&mut self, second: State<'_>) {
        assert!(
            !self.second_walk && second.second_walk,
            "a second walk is adopted into the first"
        );
        crate::cost::count(|costs| costs.second_walks += 1);
        let mut probes = 0u64;
        let mut noted: HashSet<(&SiteConstruct, &RejectionCause)> = HashSet::new();
        for site in &self.noted_sites {
            probes += 1;
            noted.insert((&site.construct, site.cause(&self.diagnostics)));
        }
        let mut adopted: Vec<(SiteConstruct, crate::Diagnostic)> = Vec::new();
        for site in &second.noted_sites {
            probes += 1;
            // Inserted as it is adopted: a construct the second walk notes
            // twice (a file two undecided import points both walk) is one
            // site.
            if noted.insert((&site.construct, site.cause(&second.diagnostics))) {
                adopted.push((
                    site.construct.clone(),
                    second.diagnostics[site.diagnostic].clone(),
                ));
            }
        }
        drop(noted);
        crate::cost::count(|costs| costs.site_merge_probes += probes);
        for (construct, diagnostic) in adopted {
            let (DiagnosticKind::Rejected { cause } | DiagnosticKind::MayBeRejected { cause }) =
                diagnostic.kind
            else {
                unreachable!("a noted site's diagnostic is a rejection's")
            };
            let rejection = Rejection {
                certainty: RejectionCertainty::Possible,
                cause,
                span: diagnostic.span,
                origin: diagnostic.origin,
            };
            #[cfg(feature = "test-support")]
            crate::test_support::record_second_walk_site(&rejection.span, &rejection.cause);
            self.noted_sites.push(NotedSite {
                construct,
                diagnostic: self.diagnostics.len(),
            });
            self.diagnostics.push(crate::Diagnostic {
                kind: rejection.diagnostic_kind(),
                span: rejection.span.clone(),
                origin: rejection.origin.clone(),
            });
            if self.rejection.is_none() {
                self.rejection = Some(rejection);
            }
        }
    }

    /// Publish each site once: a construct noted again with one cause (a
    /// file two undecided import points both walk, or one file reached
    /// through two spellings) keeps one diagnostic, its first certain one if
    /// any was certain, else its first. Done when the walks are over, so that
    /// what the walk read of its own diagnostics as it went (whether a gate
    /// raised doubt) is what it pushed.
    pub(super) fn publish_each_site_once(&mut self) {
        let diagnostics = &self.diagnostics;
        let certain = |site: &NotedSite| {
            matches!(
                diagnostics[site.diagnostic].kind,
                DiagnosticKind::Rejected { .. }
            )
        };
        // The diagnostic each construct and cause keeps.
        let mut kept: HashMap<(&SiteConstruct, &RejectionCause), usize> = HashMap::new();
        for site in &self.noted_sites {
            let key = (&site.construct, site.cause(diagnostics));
            match kept.get(&key) {
                Some(&first)
                    if certain(site)
                        && !matches!(diagnostics[first].kind, DiagnosticKind::Rejected { .. }) =>
                {
                    kept.insert(key, site.diagnostic);
                }
                Some(_) => {}
                None => {
                    kept.insert(key, site.diagnostic);
                }
            }
        }
        let keep: HashSet<usize> = kept.into_values().collect();
        let mut dropped = vec![false; self.diagnostics.len()];
        self.noted_sites.retain(|site| {
            let stays = keep.contains(&site.diagnostic);
            if !stays {
                dropped[site.diagnostic] = true;
            }
            stays
        });
        if !dropped.contains(&true) {
            return;
        }
        // Each kept diagnostic moves down by the dropped ones before it.
        let mut before = Vec::with_capacity(dropped.len());
        let mut removed = 0;
        for &gone in &dropped {
            before.push(removed);
            removed += usize::from(gone);
        }
        for site in &mut self.noted_sites {
            site.diagnostic -= before[site.diagnostic];
        }
        let mut index = 0;
        self.diagnostics.retain(|_| {
            let keep = !dropped[index];
            index += 1;
            keep
        });
    }

    /// Each site the evaluation publishes, by construct and cause, where
    /// `test_support::published_sites` collects: what a sweep counts
    /// repetitions by, before spans are remapped.
    #[cfg(feature = "test-support")]
    pub(super) fn record_published_sites(&self) {
        crate::test_support::record_published_sites(|| {
            self.noted_sites
                .iter()
                .map(|site| {
                    let SiteConstruct {
                        file,
                        start,
                        end,
                        text,
                    } = &site.construct;
                    let cause = site.cause(&self.diagnostics);
                    format!("{file:?}:{start}..{end}#{text} {cause:?}")
                })
                .collect()
        });
    }

    /// [`Self::note_rejection`] of a [`RejectionCertainty::Possible`] site.
    pub(super) fn note_possible_rejection(&mut self, cause: RejectionCause, span: Range<usize>) {
        self.note_rejection(RejectionCertainty::Possible, cause, span);
    }

    /// [`Self::note_rejection`] for an import at `node` the walk took and
    /// cannot load: certain for an import with no path, named from certain
    /// values ([`State::taken_import_path_certain`]) where MSBuild reaches it
    /// for certain.
    pub(super) fn note_unloadable_import(&mut self, node: Node<'_, '_>, why: UnloadableImport) {
        let project = attribute(node, "Project").unwrap_or_default().into_owned();
        let certainty = certain_if(
            why == UnloadableImport::NoPath
                && self.taken_import_path_certain
                && reach_is_certain(self),
        );
        self.note_rejection(
            certainty,
            RejectionCause::Import {
                project,
                gate_undecided: false,
                why,
            },
            node.range(),
        );
    }
}

/// A site the rejection judgement noted ([`State::note_rejection`]): the
/// construct it is about and the index of its diagnostic among the walk's,
/// which holds its cause. Its construct and cause name it in both walks.
#[derive(Debug, Clone)]
pub(super) struct NotedSite {
    construct: SiteConstruct,
    diagnostic: usize,
}

impl NotedSite {
    /// The site's cause, from its diagnostic in `diagnostics`, the walk's.
    fn cause<'d>(&self, diagnostics: &'d [crate::Diagnostic]) -> &'d RejectionCause {
        match &diagnostics[self.diagnostic].kind {
            DiagnosticKind::Rejected { cause } | DiagnosticKind::MayBeRejected { cause } => cause,
            other => unreachable!("a noted site's diagnostic is a rejection's, not {other:?}"),
        }
    }
}

/// The construct a site is about, named by the source alone: the entry
/// project's buffer or the imported file it is in ([`State::site_file`]), its
/// element's span there (not the import site a
/// published span names, which every construct of an imported file shares),
/// and which of the element's texts it is ([`text_at`]).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct SiteConstruct {
    file: Option<std::rc::Rc<Path>>,
    start: usize,
    end: usize,
    text: u32,
}

/// Which of `node`'s texts MSBuild expands a site is in, for its
/// [`SiteConstruct`]: its `attribute`'s place among the attributes, or, for
/// the element's contents (`None`), after them all.
pub(super) fn text_at(node: Node<'_, '_>, attribute: Option<&str>) -> u32 {
    text_place(
        attribute
            .and_then(|name| {
                node.attributes()
                    .position(|a| a.namespace().is_none() && a.name() == name)
            })
            .unwrap_or_else(|| node.attributes().count()),
    )
}

/// [`text_at`] of the attribute at `place` among its element's: for a caller
/// already visiting them in order.
fn text_place(place: usize) -> u32 {
    u32::try_from(place).unwrap_or(u32::MAX)
}

fn certain_if(certain: bool) -> RejectionCertainty {
    if certain {
        RejectionCertainty::Certain
    } else {
        RejectionCertainty::Possible
    }
}

/// Whether MSBuild reaches the walk's current position for certain (see the
/// module docs): the walk has hidden nothing before it, it is in no doubted
/// walk and behind no import gate or path it did not decide from certain
/// inputs, and every gate around it in its file was so decided.
pub(super) fn reach_is_certain(state: &State<'_>) -> bool {
    state.walk_opaque.is_none()
        && state.reach_doubted == 0
        && directory_build::reached_for_certain(state)
}

/// Whether every name `text` reads is read now as the build reads it, every
/// trust channel clean, staleness included ([`directory_build::is_certain`]).
pub(super) fn operands_are_certain(state: &State<'_>, text: &str) -> bool {
    properties::property_references(text).all(|name| directory_build::is_certain(state, name))
}

/// Whether the walk holds a value of `name` MSBuild may hold, as a Possible
/// site asks: one it computed (bound), however it doubts it, or an undefined
/// read it shows exact. A value the walk doubts is one MSBuild may hold among
/// others: a write it skipped under a gate it could not decide adds one, and
/// hidden content may have rewritten it, or not. A name the walk holds no
/// value of and cannot show undefined is otherwise: `""` for a write it
/// refused to compute, or for a reserved name it does not seed, is a value
/// MSBuild need not hold at all, so what a function does on it says nothing of
/// the build.
pub(super) fn holds_a_value_msbuild_may(state: &State<'_>, name: &str) -> bool {
    (state.lookup.is_bound(name) || state.undefined_read_is_exact(name))
        && !state.speculatively_unheld(name)
}

impl State<'_> {
    /// Whether the judgement stands in content the walk does not take: a
    /// speculative walk, or a group the item pass judges from a path the walk
    /// did not take ([`Self::open_speculation`], [`Self::judge_from_path`]).
    /// There a name the content writes holds a value from before it, which
    /// MSBuild may not hold on that path, so the judgement tries no value for
    /// any name: what a value tried for one name does beside such a name
    /// proves nothing, and which names such content writes moves with a
    /// refused history, so trying values there is not monotone in them
    /// (#1164). A throw on the values held is a Possible site there instead:
    /// a decline where MSBuild's value on the path does not throw (#1200).
    pub(super) fn speculating(&self) -> bool {
        self.speculation.is_some()
    }

    /// Where the conditions the walk evaluates now are MSBuild's: the
    /// property pass's, an item definition group's, or another of the item
    /// pass's ([`condition::Site`]).
    pub(super) fn condition_site(&self) -> condition::Site {
        match self.item_pass {
            None => condition::Site::PropertyPass,
            Some(DeferredGroupKind::ItemDefinitionGroup) => condition::Site::ItemDefinition,
            Some(DeferredGroupKind::ItemGroup | DeferredGroupKind::UsingTask) => {
                condition::Site::ItemPass
            }
        }
    }

    /// Whether the speculative walk of content the walk does not take
    /// ([`State::speculation`]) leaves `name`'s value unknown.
    pub(super) fn speculatively_unheld(&self, name: &str) -> bool {
        self.speculation.as_ref().is_some_and(|speculation| {
            let name = name.to_ascii_lowercase();
            speculation.unheld.contains(&name)
                || speculation
                    .inherited
                    .as_ref()
                    .is_some_and(|inherited| inherited.unknown(&name))
        })
    }

    /// Open a walk of content the walk does not take: what a write there
    /// names ([`speculative_write`]) is unknown to what follows on that path,
    /// until the outermost walk closes. MSBuild's value on that path is the
    /// judgement over the values a name may hold (#1009's second stage); the
    /// value the walk holds is not it.
    fn open_speculation(&mut self) {
        match &mut self.speculation {
            Some(speculation) => speculation.depth += 1,
            None => {
                self.speculation = Some(Speculation {
                    unheld: HashSet::new(),
                    gained: Vec::new(),
                    walk_written: std::rc::Rc::default(),
                    arms: Vec::new(),
                    inherited: None,
                    depth: 1,
                    dead_arms: 0,
                });
            }
        }
    }

    /// Close one walk of content the walk does not take.
    fn close_speculation(&mut self) {
        let speculation = self.speculation.as_mut().expect("a speculation is open");
        speculation.depth -= 1;
        if speculation.depth == 0 {
            self.speculation = None;
        }
    }

    /// Where an item group from the walk the judgement makes now stands, for
    /// it to be judged later ([`State::defer_judgement`]): the walk's writes,
    /// shared and still filling until the walk closes, and the arms the
    /// group is in.
    pub(super) fn speculatively_written(&self) -> Option<PathOf> {
        self.speculation.as_ref().map(|speculation| PathOf {
            writes: speculation.walk_written.clone(),
            arms: speculation.arms.as_slice().into(),
        })
    }

    /// Record the write of `name` on the path the judgement walks now, in the
    /// arms it walks.
    fn record_write(&mut self, name: String) {
        if let Some(speculation) = self.speculation.as_mut() {
            let arms: std::rc::Rc<[Arm]> = speculation.arms.as_slice().into();
            speculation
                .walk_written
                .borrow_mut()
                .writes
                .entry(name.clone())
                .or_default()
                .push(arms);
        }
        self.mark_unheld([name]);
    }

    /// Mark `names` unknown to what follows on the path the judgement walks
    /// now. Their writes are recorded where they were made
    /// ([`State::record_write`]).
    fn mark_unheld(&mut self, names: impl IntoIterator<Item = String>) {
        if let Some(speculation) = self.speculation.as_mut() {
            for name in names {
                if speculation.unheld.insert(name.clone()) {
                    speculation.gained.push(name);
                }
            }
        }
    }

    /// Judge, as [`judge_deferred`] does, an item group from content the walk
    /// does not take, with `written` where it stands in that walk: the names
    /// written on its path, before the group or after it, and in no arm of a
    /// `<Choose>` another arm of which holds it, whose final value is still
    /// not certain, since a certain write after the walk settles the value
    /// MSBuild reads in the item pass. Which names are not certain is
    /// computed once per walk, the table being final.
    pub(super) fn judge_from_path(
        &mut self,
        written: Option<&PathOf>,
        judge: impl FnOnce(&mut State<'_>),
    ) {
        let Some(written) = written else {
            judge(self);
            return;
        };
        if written.writes.borrow().settled.is_none() {
            let names: HashSet<String> = written
                .writes
                .borrow()
                .writes
                .keys()
                .filter(|name| {
                    crate::cost::count(|costs| costs.path_writes_examined += 1);
                    // Settled as main reads it, in either walk: what the path
                    // leaves unknown decides only that the judgement tries
                    // no value there ([`State::speculating`]), which no
                    // reading of a refused name moves, so it schedules no
                    // second walk.
                    !directory_build::is_certain(self, name)
                })
                .cloned()
                .collect();
            #[cfg(any(test, feature = "test-support"))]
            if crate::cost::census_requested() {
                written.writes.borrow_mut().refusal_only = names
                    .iter()
                    .filter(|name| directory_build::is_certain_setting_aside_refusal(self, name))
                    .cloned()
                    .collect();
            }
            written.writes.borrow_mut().settled = Some(std::rc::Rc::new(names));
        }
        #[cfg(any(test, feature = "test-support"))]
        if !self.second_walk
            && crate::cost::census_requested()
            && written
                .writes
                .borrow()
                .refusal_only
                .iter()
                .any(|name| written.reaches_uncounted(name))
        {
            crate::cost::count(|costs| costs.refusal_paths += 1);
        }
        let saved = self.speculation.replace(Speculation {
            unheld: HashSet::new(),
            gained: Vec::new(),
            walk_written: std::rc::Rc::default(),
            arms: Vec::new(),
            inherited: Some(written.clone()),
            depth: 1,
            dead_arms: 0,
        });
        judge(self);
        self.speculation = saved;
    }
}

/// On the path the judgement walks, the write at `node`, whose gate may hold:
/// its name's value is unknown to what follows there.
fn speculative_write(node: Node<'_, '_>, state: &mut State<'_>) {
    state.record_write(node.tag_name().name().to_ascii_lowercase());
}

/// Whether the walk names the `Project` of the import at `node` from certain
/// values ([`operands_are_certain`]), with nothing it leaves as text.
pub(super) fn import_path_is_certain(node: Node<'_, '_>, state: &State<'_>) -> bool {
    let project =
        super::import_project_as_expanded(&attribute(node, "Project").unwrap_or_default());
    !expand_silent(&project, state).had_unsupported && operands_are_certain(state, &project)
}

/// How sure the walk is that a failed load of `path`, the import it is taking,
/// for `reason`, makes MSBuild reject the project. Asked as the failure is
/// pushed, before it latches the walk opaque. MSBuild collapses `..` and `.` in
/// an import's path as text before it opens the file, as the walk's own
/// imports do (`walk_external_file`): a failure recorded at a path that does
/// not collapse to itself was not opened as MSBuild opens it, and claims
/// nothing.
pub(super) fn import_failure_certainty(
    state: &State<'_>,
    path: &Path,
    reason: &ImportFailReason,
) -> RejectionCertainty {
    certain_if(
        matches!(reason, ImportFailReason::NotFound)
            && path.is_absolute()
            && normalise(path) == path
            && state.taken_import_path_certain
            && reach_is_certain(state),
    )
}

/// Note the rejection MSBuild may make evaluating `condition`, at `span`,
/// which the walk evaluated to `outcome` on the values it holds, `Exists`
/// resolved against `exists_dir`. `reached`: whether MSBuild evaluates the
/// condition for certain.
///
/// A condition that throws on the values the walk holds
/// ([`condition::Outcome::Illegal`]) may make MSBuild reject the project. The
/// rejection is certain where MSBuild throws whatever the names the walk is
/// not certain of hold ([`directory_build::is_certain`], the stale channel
/// included): MSBuild evaluates the condition left to right and stops at the
/// operand that decides it ([`condition::throws_whatever`]), so a throw on certain
/// values that MSBuild reaches through operands of certain value is certain,
/// whatever an operand it never reaches reads.
///
/// One whose evaluation stopped at an operand we cannot evaluate
/// ([`condition::Outcome::Unsupported`]) is a Possible site where, on the
/// values the walk holds, that operand may throw itself (one we do not model,
/// a property function included), or may let MSBuild reach one it throws on.
/// An operand MSBuild evaluates without throwing, to a boolean we cannot
/// compute (a string equality whose case folding we do not model), is no
/// site of its own ([`condition::Throws::Never`]).
///
/// A condition legal on the values the walk holds is judged too where it
/// reads a name the walk is not certain of: a leaf on one has none of
/// MSBuild's booleans, so an operand after it is reached perhaps, and a throw
/// there on the values held is a Possible site
/// ([`condition::may_throw_on_held`]). The leaf itself is judged on the value
/// held, though it may throw on another value of the name
/// ([`condition::Throws::Maybe`]): judging that withdraws every project the
/// SDK's own conditions read such a name in, so it waits on knowing what
/// values such a name may hold (#1009's second stage).
pub(super) fn judge_condition_rejection(
    state: &mut State<'_>,
    condition: &str,
    outcome: condition::Outcome,
    exists_dir: &Path,
    reached: bool,
    span: Range<usize>,
    text: u32,
) {
    let observer = state.observer;
    let exists = |path: &str| condition_exists(observer, path, exists_dir);
    let probes = state.follow_imports.then_some(condition::Probes {
        exists: &exists,
        observer,
    });
    // In content the walk does not take no name is doubted: every leaf is
    // judged on the values held ([`State::speculating`]).
    let speculating = state.speculating();
    let doubted = |name: &str| !speculating && !holds_a_value_msbuild_may(state, name);
    // Which operands MSBuild reaches is main's to decide, in either walk: a
    // name the second walk holds certain may be one whose value is not the
    // build's (#1153). What the second walk holds is the path's settlement.
    let uncertain = |name: &str| !directory_build::is_certain(state, name);
    if matches!(
        outcome,
        condition::Outcome::True | condition::Outcome::False
    ) && !properties::property_references(condition).any(uncertain)
    {
        return;
    }
    // Reached only perhaps, it is Possible however its operands stand, and
    // judging them would only probe the file system for nothing.
    let certainly = reached
        && outcome == condition::Outcome::Illegal
        && condition::throws_whatever(
            condition,
            &state.lookup,
            probes,
            state.condition_site(),
            &uncertain,
        );
    // Short of that, evaluation threw, or stopped at an operand we cannot
    // evaluate, which may throw, or return a value that lets MSBuild reach
    // one it throws on with the values the walk holds. What an operand past
    // it reads from the file system may decide whether it throws, so the
    // judgement probes as the evaluation would have.
    if certainly
        || condition::may_throw_on_held(
            condition,
            &state.lookup,
            probes,
            state.condition_site(),
            &uncertain,
            &doubted,
            speculating,
        )
    {
        state.note_rejection_at(
            certain_if(certainly),
            RejectionCause::IllegalCondition {
                condition: condition.to_owned(),
            },
            span,
            text,
        );
    }
}

/// A `$(…)` MSBuild throws on, on the values the walk holds
/// ([`properties::Issue::Throws`]).
#[derive(Debug, Clone)]
pub(super) struct Thrown {
    /// The expression, as written.
    pub(super) expression: String,
    /// The names its evaluation read before it threw: what the throw rests
    /// on.
    reads: Vec<String>,
}

/// Every `$(…)` of `text` MSBuild throws on, on the values the walk holds
/// ([`properties::Issue::Throws`]): for text MSBuild may evaluate where the
/// walk does not. Expanded with the file system where the walk has it, as
/// the walk's own expansions are, so a probe it makes is recorded.
pub(super) fn throwing_expressions(text: &str, state: &State<'_>) -> Vec<Thrown> {
    let (_, issues) = if state.follow_imports {
        properties::substitute_with_fs(text, &state.lookup, state.observer)
    } else {
        properties::substitute(text, &state.lookup)
    };
    throws_in(&issues)
}

/// Every expression of an expansion's `issues` MSBuild throws on, on the
/// values the expansion read ([`properties::Issue::Throws`]), in order.
pub(super) fn throws_in(issues: &[properties::Issue]) -> Vec<Thrown> {
    issues
        .iter()
        .filter_map(|issue| match issue {
            properties::Issue::Throws { expression, reads } => Some(Thrown {
                expression: expression.clone(),
                reads: reads.clone(),
            }),
            _ => None,
        })
        .collect()
}

/// Note the rejection MSBuild makes evaluating a text, at `span`, whose
/// `$(…)` expressions `thrown` throw on the values the walk holds. `reached`:
/// whether MSBuild evaluates the text for certain. MSBuild expands the whole
/// text, and a throw anywhere in it rejects the project, so what an
/// expression before a throwing one does is moot: it is certain where it is
/// reached for certain and every name one of them read before it threw is
/// certain ([`directory_build::is_certain`]).
///
/// Short of that it is Possible, where every name one of them read holds a
/// value MSBuild may hold ([`holds_a_value_msbuild_may`]), or where the text
/// stands in content the walk does not take ([`State::speculating`]), or
/// where one throws whatever its expressions on the names that do not return
/// ([`condition::expression_throws_whatever_they_return`]). Any other throw on
/// such a name is no site: the value held is none MSBuild need hold, and
/// whether the function throws on MSBuild's own value is the judgement over
/// the values a name may hold (#1009's second stage, #1201), as for a
/// condition ([`condition::may_throw_on_held`]). Whether it noted a site.
pub(super) fn judge_throwing_expression(
    state: &mut State<'_>,
    thrown: Vec<Thrown>,
    reached: bool,
    span: Range<usize>,
    text: u32,
) -> bool {
    // In content the walk does not take no name is unheld: no value is
    // tried there ([`State::speculating`]).
    let speculating = state.speculating();
    let unheld = |name: &str| !speculating && !holds_a_value_msbuild_may(state, name);
    let (held, on_unheld): (Vec<Thrown>, Vec<Thrown>) = thrown
        .into_iter()
        .partition(|thrown| !thrown.reads.iter().any(|name| unheld(name)));
    // The first held throw on names read certain, as each walk reads them:
    // the second walk sets a rewritten name's refusal aside. Which throw is
    // named is all that can differ (a second walk's certainty is discarded),
    // so the first walk schedules the second only where the pick would move.
    let certain = if reached {
        let first_certain = |certain_of: &dyn Fn(&str) -> bool| {
            held.iter()
                .position(|thrown| thrown.reads.iter().all(|name| certain_of(name)))
        };
        let relaxed = || {
            first_certain(&|name| directory_build::is_certain_setting_aside_refusal(state, name))
        };
        let pick = if state.second_walk {
            relaxed()
        } else {
            let main = first_certain(&|name| directory_build::is_certain(state, name));
            if relaxed().unwrap_or(0) != main.unwrap_or(0) {
                state.second_walk_needed.set(true);
            }
            main
        };
        pick.map(|index| held[index].clone())
    } else {
        None
    };
    // One that read a name the walk holds none of throws whatever that
    // name's expressions return, perhaps: on each value tried, it throws on
    // the rest.
    let observer = state.follow_imports.then_some(state.observer);
    let possible = || {
        held.first().cloned().or_else(|| {
            on_unheld.into_iter().find(|thrown| {
                condition::expression_throws_whatever_they_return(
                    &thrown.expression,
                    &state.lookup,
                    observer,
                    &unheld,
                )
            })
        })
    };
    let (certainty, thrown) = match certain {
        Some(thrown) => (RejectionCertainty::Certain, thrown),
        None => match possible() {
            Some(thrown) => (RejectionCertainty::Possible, thrown),
            None => return false,
        },
    };
    state.note_rejection_at(
        certainty,
        RejectionCause::ThrowingExpression {
            expression: thrown.expression,
        },
        span,
        text,
    );
    true
}

/// Judge `text`, at `span`, which MSBuild evaluates as `reached` says and the
/// walk does not, for an expression MSBuild throws on.
fn judge_unwalked_text(
    state: &mut State<'_>,
    text: &str,
    reached: bool,
    span: Range<usize>,
    at: u32,
) {
    let expressions = throwing_expressions(text, state);
    if !expressions.is_empty() {
        judge_throwing_expression(state, expressions, reached, span, at);
    }
}

/// Judge the body of the property write at `node`, which MSBuild evaluates
/// as `reached` says and the walk does not ([`judge_unwalked_text`]).
pub(super) fn judge_unwalked_body(node: Node<'_, '_>, reached: bool, state: &mut State<'_>) {
    judge_element_contents(state, node, reached, Contents::Text);
}

/// Judge the file whose root element is `root`, which the walk is entering,
/// for a rule of MSBuild's loader it breaks (#888, #917; [`loader`]).
/// MSBuild parses the whole file before it evaluates any of it, so no
/// condition in the file matters, nor whether the walk later reaches the
/// construct: the rejection is certain wherever MSBuild certainly loads the
/// file, which is where the walk reaches the file's own import for certain,
/// and the port is sure of the rule. A rule a newer MSBuild's parse
/// configuration may relax is claimed only where none can apply
/// ([`parse_configuration_may_apply`]), unless the file breaks another rule
/// too.
pub(super) fn judge_load_time(root: Node<'_, '_>, state: &mut State<'_>) {
    let Some(mut found) = loader::first_violation(root, false) else {
        return;
    };
    if found.relaxable && parse_configuration_may_apply(state) {
        match loader::first_violation(root, true) {
            Some(strict) => found = strict,
            None => found.sure = false,
        }
    }
    state.note_rejection(
        certain_if(found.sure && reach_is_certain(state)),
        RejectionCause::LoadTime(found.error),
        found.span,
    );
}

/// Whether a newer MSBuild's parse configuration (`ParserIgnoreConfiguration`)
/// may apply to this evaluation: `MSBUILD_PARSE_CONFIG` is set, or a
/// `Directory.Parse.config` may stand in the project's directory or one above
/// it, where `dotnet msbuild` looks. The pure walker cannot look, so for it
/// one may.
fn parse_configuration_may_apply(state: &State<'_>) -> bool {
    if state.parse_configuration_named || !state.follow_imports {
        return true;
    }
    state.entry_project_dir.ancestors().any(|dir| {
        !matches!(
            observed::kind(state.observer, &dir.join("Directory.Parse.config")),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound
        )
    })
}

/// What a judged condition decides about the constructs under it.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Judged {
    /// Decided from certain inputs, to this boolean.
    Decided(bool),
    /// Anything else: MSBuild may take either side, or reject.
    Undecided,
}

impl Judged {
    /// Whether MSBuild evaluates what this gate gates, for certain
    /// (`Some(reached)`), perhaps (`Some(false)`) or never (`None`), the gate
    /// itself reached as `reached` says.
    fn inner(self, reached: bool) -> Option<bool> {
        match self {
            Judged::Decided(true) => Some(reached),
            Judged::Decided(false) => None,
            Judged::Undecided => Some(false),
        }
    }
}

/// Judge the condition at `node` as MSBuild evaluates it, `Exists` resolved
/// against `exists_dir`, noting a rejection when it is illegal. `reached`:
/// whether MSBuild evaluates it for certain.
fn judge_condition(node: Node<'_, '_>, exists_dir: &Path, reached: bool, state: &mut State<'_>) {
    if let Some(text) = attribute(node, "Condition") {
        judge_text(node, &text, exists_dir, reached, state);
    }
}

/// [`judge_condition`] of a gate, and what it decides about the constructs
/// under it.
fn judge_gate(
    node: Node<'_, '_>,
    exists_dir: &Path,
    reached: bool,
    state: &mut State<'_>,
) -> Judged {
    let Some(text) = attribute(node, "Condition") else {
        return Judged::Decided(true);
    };
    match judge_text(node, &text, exists_dir, reached, state) {
        outcome @ (condition::Outcome::True | condition::Outcome::False)
            if directory_build::decided_from_certain_inputs(state, &text, exists_dir) =>
        {
            Judged::Decided(outcome == condition::Outcome::True)
        }
        _ => Judged::Undecided,
    }
}

/// [`judge_condition`] of the condition `text` at `node`, returning its outcome.
fn judge_text(
    node: Node<'_, '_>,
    text: &str,
    exists_dir: &Path,
    reached: bool,
    state: &mut State<'_>,
) -> condition::Outcome {
    let observer = state.observer;
    let exists = |path: &str| condition_exists(observer, path, exists_dir);
    let outcome = if state.follow_imports {
        let probes = condition::Probes {
            exists: &exists,
            observer,
        };
        condition::evaluate_at(text, &state.lookup, Some(probes), state.condition_site()).outcome
    } else {
        condition::evaluate_at(text, &state.lookup, None, state.condition_site()).outcome
    };
    judge_condition_rejection(
        state,
        text,
        outcome,
        exists_dir,
        reached,
        node.range(),
        text_at(node, Some("Condition")),
    );
    outcome
}

/// Judge the conditions MSBuild evaluates in `node`, a construct of the
/// property pass the walk does not walk: one under a gate it could not decide
/// from certain inputs, or the gate of a group the walk skips unevaluated.
/// `dir` is the directory of the file holding it, and `reached` says whether
/// MSBuild reaches `node` for certain.
pub(super) fn judge_unwalked(node: Node<'_, '_>, dir: &Path, reached: bool, state: &mut State<'_>) {
    match node.tag_name().name() {
        "PropertyGroup" => {
            if let Some(inner) = judge_gate(node, dir, reached, state).inner(reached) {
                judge_properties(node, inner, state);
            }
        }
        "ImportGroup" => {
            if let Some(inner) = judge_gate(node, dir, reached, state).inner(reached) {
                judge_imports(node, dir, inner, state);
            }
        }
        "Import" => {
            judge_condition(node, dir, reached, state);
        }
        "Choose" => judge_whens(node, 0, dir, reached, state),
        // MSBuild evaluates these after every property write: from the
        // property pass, judged in the item pass against the final table.
        "ItemGroup" if state.item_pass.is_none() => {
            state.defer_judgement(node, DeferredGroupKind::ItemGroup, reached);
        }
        "ItemDefinitionGroup" if state.item_pass.is_none() => {
            state.defer_judgement(node, DeferredGroupKind::ItemDefinitionGroup, reached);
        }
        "UsingTask" if state.item_pass.is_none() => {
            state.defer_judgement(node, DeferredGroupKind::UsingTask, reached);
        }
        "ItemGroup" => judge_item_group(node, reached, state),
        "ItemDefinitionGroup" => judge_item_definition_group(node, reached, state),
        // A `<UsingTask>` resolves `Exists` against its own file's directory.
        // MSBuild expands its attributes where it takes it.
        // One under a prefix (`ext:UsingTask`) is none to the loader, which
        // refuses the file for it or, under a parse configuration, skips it
        // (`judge_load_time`): MSBuild registers nothing.
        "UsingTask" if loader::qname(node) != "UsingTask" => {}
        "UsingTask" => {
            let gate = judge_gate(node, dir, reached, state);
            if let Some(inner) = gate.inner(reached) {
                judge_using_task(node, inner, state);
            }
        }
        _ => {}
    }
}

/// Judge the property writes of the `<PropertyGroup>` at `node`, which
/// MSBuild evaluates as `reached` says: each one's condition, and its body
/// where the condition may hold. A write of a global property is discarded
/// unevaluated, condition and all.
pub(super) fn judge_properties(node: Node<'_, '_>, reached: bool, state: &mut State<'_>) {
    let entry_dir = state.entry_project_dir.clone();
    // Each write is judged on the path MSBuild takes: after the writes before
    // it there.
    state.open_speculation();
    for child in node.children().filter(Node::is_element) {
        if state
            .protected
            .contains(&child.tag_name().name().to_ascii_lowercase())
        {
            continue;
        }
        // A write whose gate is certainly false there writes nothing.
        if let Some(body_reached) = judge_gate(child, &entry_dir, reached, state).inner(reached) {
            judge_unwalked_body(child, body_reached, state);
            speculative_write(child, state);
        }
    }
    state.close_speculation();
}

/// Judge the imports' own conditions in the `<ImportGroup>` at `node`, which
/// MSBuild evaluates as `reached` says.
pub(super) fn judge_imports(node: Node<'_, '_>, dir: &Path, reached: bool, state: &mut State<'_>) {
    for child in node.children().filter(|c| c.has_tag_name("Import")) {
        judge_condition(child, dir, reached, state);
    }
}

/// Judge the `<When>`s of the `<Choose>` at `node` from the `from`th on, and
/// what they choose, MSBuild reaching the first of them as `reached` says.
/// MSBuild evaluates a `<When>` only while every earlier one was false, and
/// the `<Otherwise>` only when all were.
pub(super) fn judge_whens(
    node: Node<'_, '_>,
    from: usize,
    dir: &Path,
    reached: bool,
    state: &mut State<'_>,
) {
    let entry_dir = state.entry_project_dir.clone();
    let mut reach = Some(reached);
    // Each branch starts from what the path held before the `<Choose>`; what
    // follows it on the path, from what any of them wrote.
    let mut written = HashSet::new();
    for when in node
        .children()
        .filter(|c| c.has_tag_name("When"))
        .skip(from)
    {
        let Some(at) = reach else {
            break;
        };
        match judge_gate(when, &entry_dir, at, state) {
            Judged::Decided(true) => {
                written.extend(judge_branch(when, dir, at, state));
                reach = None;
            }
            Judged::Decided(false) => {}
            Judged::Undecided => {
                written.extend(judge_branch(when, dir, false, state));
                reach = Some(false);
            }
        }
    }
    if let Some(at) = reach
        && let Some(otherwise) = node.children().find(|c| c.has_tag_name("Otherwise"))
    {
        written.extend(judge_branch(otherwise, dir, at, state));
    }
    state.mark_unheld(written);
    state.arm_decisions.remove(&choose_key(node));
}

/// Judge what the `<When>` or `<Otherwise>` at `branch` holds, which MSBuild
/// evaluates as `reached` says, from what the path held before it. The names
/// it writes, which it leaves the path as it found it without.
pub(super) fn judge_branch(
    branch: Node<'_, '_>,
    dir: &Path,
    reached: bool,
    state: &mut State<'_>,
) -> HashSet<String> {
    // Decided before the walk opens, on the path as it stands at the
    // `<Choose>`.
    let dead = arm_is_dead(branch, state);
    state.open_speculation();
    let choose = branch.parent_element().unwrap_or(branch);
    let arm: Arm = (
        (
            std::ptr::from_ref(branch.document()) as usize,
            choose.range().start,
        ),
        branch.range().start,
    );
    let mark = match state.speculation.as_mut() {
        Some(speculation) => {
            speculation.arms.push(arm);
            speculation.dead_arms += usize::from(dead);
            speculation.gained.len()
        }
        None => 0,
    };
    judge_branch_children(branch, dir, reached, state);
    let mut written = HashSet::new();
    if let Some(speculation) = state.speculation.as_mut() {
        speculation.arms.pop();
        speculation.dead_arms -= usize::from(dead);
        for name in speculation.gained.drain(mark..) {
            speculation.unheld.remove(&name);
            written.insert(name);
        }
    }
    state.close_speculation();
    written
}

/// Whether MSBuild cannot take the `<When>` or `<Otherwise>` at `branch`, by
/// the gates of its `<Choose>`, which MSBuild evaluates on the state before
/// the `<Choose>`: an earlier `<When>`'s true, or its own false, each decided
/// whatever the names the walk doubts hold, those the judged path writes
/// included ([`State::reference_gate_decision`]). A refusal a clean write
/// overwrote does not keep such a gate open, as it keeps an import point's
/// ([`directory_build::decision_from_certain_inputs`]): the rejection
/// judgement walks the arm all the same; [`super::item_pass`]'s reference
/// check does not count what it defers from there.
///
/// Only an arm holding a `<ProjectReference>` is asked about, as only such an
/// arm defers a group the check reads, so an arm with none probes nothing.
/// The arms' fates are taken in one forward pass over the `<Choose>` per pass
/// over its arms (`State::arm_decisions`, which [`judge_whens`] and
/// `handle_choose` clear when the pass ends), as far as the arm asked about
/// and no further, and a gate after one that holds whatever the doubted names
/// hold is not evaluated, as MSBuild does not evaluate it: so a chain of `n`
/// arms costs at most `n` decisions, and the read set gains no probe MSBuild
/// does not make.
fn arm_is_dead(branch: Node<'_, '_>, state: &mut State<'_>) -> bool {
    if !branch.descendants().any(|node| {
        node.is_element() && node.has_tag_name("ProjectReference") && node.has_attribute("Include")
    }) {
        return false;
    }
    // Once the walk has hidden content no arm is ruled out (a gate reading a
    // doubted name settles nothing then, `State::reference_gate_decision`),
    // and a gate decided on held values alone may itself rest on a value the
    // hidden content rewrote, so none is probed: an arm counts as live, which
    // costs at most a decline.
    if state.walk_opaque.is_some() {
        return false;
    }
    let Some(choose) = branch.parent_element() else {
        return false;
    };
    let mut fates = state
        .arm_decisions
        .remove(&choose_key(choose))
        .unwrap_or_default();
    let from = fates.next;
    for arm in choose
        .children()
        .filter(|arm| arm.is_element() && arm.range().start >= from)
    {
        let gate = attribute(arm, "Condition").filter(|_| arm.has_tag_name("When"));
        let dead = fates.taken
            || match gate {
                Some(condition) => {
                    crate::cost::count(|costs| costs.arm_gate_decisions += 1);
                    match state.reference_gate_decision(&condition, None) {
                        Some(true) => {
                            fates.taken = true;
                            false
                        }
                        Some(false) => true,
                        None => false,
                    }
                }
                None => false,
            };
        fates.dead.insert(arm.range().start, dead);
        fates.next = arm.range().end;
        if arm.id() == branch.id() {
            break;
        }
    }
    let dead = fates
        .dead
        .get(&branch.range().start)
        .copied()
        .unwrap_or(false);
    state.arm_decisions.insert(choose_key(choose), fates);
    dead
}

/// The arms of one `<Choose>` whose fates [`arm_is_dead`] has taken so far,
/// in order.
#[derive(Default)]
pub(super) struct ArmFates {
    /// Each arm's fate, by the offset of its `<When>` or `<Otherwise>`.
    dead: HashMap<usize, bool>,
    /// Whether an arm taken so far holds whatever the doubted names hold, so
    /// that every later one is dead.
    taken: bool,
    /// The offset past the last arm taken so far.
    next: usize,
}

/// The key of the `<Choose>` at `choose` in `State::arm_decisions`.
pub(super) fn choose_key(choose: Node<'_, '_>) -> (usize, usize) {
    (
        std::ptr::from_ref(choose.document()) as usize,
        choose.range().start,
    )
}

/// [`judge_branch`] within its speculative walk.
fn judge_branch_children(branch: Node<'_, '_>, dir: &Path, reached: bool, state: &mut State<'_>) {
    for child in branch.children().filter(Node::is_element) {
        judge_unwalked(child, dir, reached, state);
    }
}

/// Judge the conditions of a group the item pass replays: `<ItemGroup>`,
/// `<ItemDefinitionGroup>` or `<UsingTask>`, against the final property
/// table. `reached`: whether MSBuild reaches the group for certain, as the
/// property pass found it ([`reach_is_certain`] there).
pub(super) fn judge_deferred(node: Node<'_, '_>, dir: &Path, reached: bool, state: &mut State<'_>) {
    judge_unwalked(node, dir, reached, state);
}

/// The text MSBuild expands of a `<UsingTask>`'s `AssemblyFile` written as
/// `raw`: it turns the attribute's own `\` into `/` before it expands it,
/// where `\` is no separator (`ProjectUsingTaskElement.AssemblyFile`,
/// `FixFilePath`), as an import's `Project`.
fn assembly_file_text(raw: &str) -> String {
    if std::path::MAIN_SEPARATOR == '\\' {
        raw.to_owned()
    } else {
        raw.replace('\\', "/")
    }
}

/// A `<UsingTask>` value as the walk holds it, for the registration
/// judgement ([`judge_using_task`]).
enum RegistrationValue {
    /// Expanded from names the walk is certain of ([`operands_are_certain`]),
    /// escapes and all, as MSBuild reads it (`ExpandIntoStringLeaveEscaped`).
    Certain(String),
    /// Expanded from names each of which holds a value MSBuild may hold
    /// ([`holds_a_value_msbuild_may`]), some of them doubted.
    Possible(String),
    /// A value holding an item list, which MSBuild expands as it registers
    /// the task (`ExpandPropertiesAndItems`) and the walk does not: it may be
    /// any value. A metadatum MSBuild leaves as written there, so it is text.
    Opaque(String),
    /// Not a value the walk can judge: an expression it does not model (no
    /// rejection site yet, #1094), or a name it holds no value MSBuild need
    /// hold of. Whether MSBuild refuses its own value is the judgement over
    /// the values a name may hold (#1051).
    Unheld,
    /// A single property function, the whole of the value, that returns a
    /// boolean the walk does not fold (`Issue::ReturnsBoolean`): `True` or
    /// `False`.
    SomeBoolean,
}

/// `raw` expanded as MSBuild registers it, with the file system where the
/// walk has it, as its other expansions are, so that a probe it makes is
/// recorded and a function that reads the file system is computed: the
/// value, escapes and all, and the expansion's issues. Each attribute the
/// registration reads is expanded once, here, for its throws and its rules
/// alike.
fn registration_expansion(raw: &str, state: &State<'_>) -> (String, Vec<properties::Issue>) {
    crate::cost::count(|costs| costs.registration_expansions += 1);
    let (value, issues) = if state.follow_imports {
        properties::substitute_with_fs(raw, &state.lookup, state.observer)
    } else {
        properties::substitute(raw, &state.lookup)
    };
    (value.ignoring_trust().as_escaped().to_owned(), issues)
}

/// The value MSBuild registers `raw` as, from its expansion
/// ([`registration_expansion`]).
fn registration_value(
    raw: &str,
    value: String,
    issues: &[properties::Issue],
    state: &State<'_>,
) -> RegistrationValue {
    // An expression MSBuild throws on is judged where it is, in the step.
    if issues
        .iter()
        .any(|issue| matches!(issue, properties::Issue::Throws { .. }))
    {
        return RegistrationValue::Unheld;
    }
    // One the walk does not model (a padded reference, `$( Flag)`, which
    // MSBuild expands to empty; a function it does not compute) holds a value
    // the walk does not know, which the registration may refuse.
    if issues
        .iter()
        .any(|issue| matches!(issue, properties::Issue::Unsupported { .. }))
    {
        return RegistrationValue::Opaque(value);
    }
    // A function returning a boolean the walk does not fold, standing alone:
    // `True` or `False`.
    let mut expressions = properties::expression_texts(raw);
    if !value.contains("@(")
        && !issues.is_empty()
        && issues
            .iter()
            .all(|issue| matches!(issue, properties::Issue::ReturnsBoolean { .. }))
        && expressions.next() == Some(raw.trim())
    {
        return RegistrationValue::SomeBoolean;
    }
    // A value MSBuild computes without throwing that the walk does not (a
    // host's architecture, a boolean beside other text), or an item list
    // MSBuild expands into it: any value.
    if value.contains("@(")
        || issues.iter().any(|issue| {
            matches!(
                issue,
                properties::Issue::ReturnsValue { .. } | properties::Issue::ReturnsBoolean { .. }
            )
        })
    {
        return RegistrationValue::Opaque(value);
    }
    // A backslash MSBuild may turn into a separator, by its working
    // directory: the value is one of two spellings.
    let spelling_undecided = issues
        .iter()
        .any(|issue| matches!(issue, properties::Issue::PathAdjustmentUndecided { .. }));
    if operands_are_certain(state, raw) && !spelling_undecided {
        RegistrationValue::Certain(value)
    } else if properties::property_references(raw)
        .all(|name| holds_a_value_msbuild_may(state, name))
    {
        RegistrationValue::Possible(value)
    } else {
        RegistrationValue::Unheld
    }
}

/// Whether `value` is one `Boolean.TryParse` reads: `true` or `false`, in
/// ASCII case, padded with whitespace (as `char.IsWhiteSpace` and Rust's
/// `trim` both classify it) or NUL.
fn parses_as_boolean(value: &str) -> bool {
    let trimmed = value.trim_matches(|c: char| c.is_whitespace() || c == '\0');
    trimmed.eq_ignore_ascii_case("true") || trimmed.eq_ignore_ascii_case("false")
}

/// The `ParameterType` names MSBuild resolves to a type it takes as an input
/// and as an output parameter, as written (`Type.GetType`, case-sensitive in
/// the core library; probed, `msbuild-condition-oracle`, SDK 10.0.401,
/// `tests/all/using_task_registration_diff.rs`). Any other name may not resolve,
/// or resolve to a type MSBuild refuses (`System.Object`), so it is a
/// possible refusal.
const PARAMETER_TYPES: &[&str] = &[
    "System.String",
    "System.String[]",
    "System.Boolean",
    "System.Boolean[]",
    "System.Char",
    "System.Byte",
    "System.Int16",
    "System.Int32",
    "System.Int32[]",
    "System.Int64",
    "System.UInt32",
    "System.Single",
    "System.Double",
    "System.Decimal",
    "System.DateTime",
    "Microsoft.Build.Framework.ITaskItem",
    "Microsoft.Build.Framework.ITaskItem[]",
];

/// What MSBuild's registration of a task makes of a value.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Registered {
    /// It takes the value.
    Takes,
    /// It refuses it, rejecting the project.
    Refuses,
    /// The walk does not know which.
    Unknown,
}

/// Judge the `<UsingTask>` at `node` as MSBuild registers the task, which it
/// does as `reached` says (`TaskRegistry.RegisterTasksFromUsingTaskElement`
/// and `ParameterGroupAndTaskElementRecord`, MSBuild 18.9), each value judged
/// where MSBuild expands it, for an expression it throws on
/// ([`judge_unwalked_text`]) and then for what the registration refuses
/// without one ([`judge_registered`], #1099):
///
/// - `TaskName`, which must not expand to empty;
/// - `TaskFactory`, under which children need one that is neither empty,
///   `AssemblyTaskFactory` nor `TaskHostFactory`;
/// - the `AssemblyFile` written, else the `AssemblyName`, which must not
///   expand to empty;
/// - the body (`ProjectUsingTaskElement.TaskBody`: the last child, if it is a
///   `<Task>`): its `Evaluate`, which `Boolean.TryParse` must read (written
///   empty, it reads as absent), and its text (CDATA included, and its
///   elements' attributes; not its comments) unless `Evaluate` holds `false`,
///   in any case and padding;
/// - the parameters (`ParameterGroup`: the first child, if it is a
///   `<ParameterGroup>`), each one's `ParameterType` (not empty, and a type
///   MSBuild takes: [`PARAMETER_TYPES`] are those probed), `Output` and
///   `Required` (booleans), and its name, which MSBuild keys
///   case-insensitively, so one an earlier name folds to fails its registry;
/// - `Runtime`, `Architecture` and `Override`.
///
/// It expands neither `Label` nor `RequiredPlatform` nor `RequiredRuntime`
/// (probed, `msbuild-condition-oracle`, SDK 10.0.401;
/// `tests/all/condition_diff.rs`'s
/// `using_task_texts_are_judged_where_msbuild_expands_them`), and its
/// `Condition` is judged as one.
///
/// A certain rejection claims that MSBuild rejects the project, and that the
/// construct it names is one MSBuild refuses: not that it is the first
/// MSBuild reports. Every step either passes or rejects the project, so a
/// refusal is a rejection however MSBuild fares at the steps before it; what
/// those steps decide is only which error MSBuild reports, which nothing
/// reads.
fn judge_using_task(node: Node<'_, '_>, reached: bool, state: &mut State<'_>) {
    let task: std::sync::Arc<str> =
        preview(&attribute(node, "TaskName").unwrap_or_default()).into();
    // The step of `raw`, judged by `rule`. Returns the value the walk holds
    // for certain, if it does.
    let step = |state: &mut State<'_>,
                raw: &str,
                span: Range<usize>,
                place: u32,
                attribute_name: &str,
                rule: Option<&dyn Fn(&str) -> Registered>|
     -> Option<String> {
        let (expanded, issues) = registration_expansion(raw, state);
        let thrown = throws_in(&issues);
        if !thrown.is_empty() {
            judge_throwing_expression(state, thrown, reached, span.clone(), place);
        }
        // An attribute no rule judges is read for its throws alone.
        rule?;
        let value = registration_value(raw, expanded, &issues, state);
        let certain = match &value {
            RegistrationValue::Certain(value) => Some(value.clone()),
            _ => None,
        };
        if let Some(rule) = rule {
            judge_registered(
                state,
                &task,
                raw,
                value,
                span,
                attribute_name,
                rule,
                reached,
            );
        }
        certain
    };
    let non_empty = |value: &str| {
        if value.is_empty() {
            Registered::Refuses
        } else {
            Registered::Takes
        }
    };
    let boolean = |value: &str| {
        if parses_as_boolean(value) {
            Registered::Takes
        } else {
            Registered::Refuses
        }
    };
    // The children MSBuild parses, by their names as written, prefix and all
    // (`ProjectParser`): an element the loader does not take is one a parse
    // configuration may have it skip, or one it refuses the file for
    // (`judge_load_time`).
    let named =
        |child: &Node<'_, '_>, name: &str| child.is_element() && loader::qname(*child) == name;
    let children: Vec<Node<'_, '_>> = node
        .children()
        .filter(|child| named(child, "Task") || named(child, "ParameterGroup"))
        .collect();
    let others = node.children().filter(Node::is_element).count() > children.len();
    let factory = |value: &str| {
        let refused = value.is_empty()
            || value.eq_ignore_ascii_case("AssemblyTaskFactory")
            || value.eq_ignore_ascii_case("TaskHostFactory");
        if !value.is_ascii() {
            // `OrdinalIgnoreCase` folds letters outside ASCII the walk does
            // not.
            Registered::Unknown
        } else if !refused {
            Registered::Takes
        } else if children.is_empty() {
            // MSBuild refuses any child element of the XML here
            // (`VerifyThrowProjectNoChildElements`), and the walk does not
            // know whether a parse configuration leaves a skipped one there.
            Registered::Unknown
        } else {
            Registered::Refuses
        }
    };
    let parameter_type = |value: &str| {
        if value.is_empty() {
            Registered::Refuses
        } else if PARAMETER_TYPES.contains(&value) {
            Registered::Takes
        } else {
            Registered::Unknown
        }
    };
    // An attribute written empty, or a `TaskFactory` missing under children,
    // is the loader's to refuse (`judge_load_time`): the registration judges
    // only one written with text, which may expand to empty.
    let written = |raw: &str| !raw.is_empty();
    if let Some(raw) = attribute(node, "TaskName") {
        step(
            state,
            &raw,
            node.range(),
            text_at(node, Some("TaskName")),
            "TaskName",
            written(&raw).then_some(&non_empty as &dyn Fn(&str) -> Registered),
        );
    }
    if let Some(raw) = attribute(node, "TaskFactory") {
        step(
            state,
            &raw,
            node.range(),
            text_at(node, Some("TaskFactory")),
            "TaskFactory",
            (written(&raw) && (!children.is_empty() || others))
                .then_some(&factory as &dyn Fn(&str) -> Registered),
        );
    }
    match (
        attribute(node, "AssemblyFile"),
        attribute(node, "AssemblyName"),
    ) {
        (Some(raw), _) if !raw.is_empty() => {
            step(
                state,
                &assembly_file_text(&raw),
                node.range(),
                text_at(node, Some("AssemblyFile")),
                "AssemblyFile",
                Some(&non_empty),
            );
        }
        (_, Some(raw)) => {
            step(
                state,
                &raw,
                node.range(),
                text_at(node, Some("AssemblyName")),
                "AssemblyName",
                written(&raw).then_some(&non_empty as &dyn Fn(&str) -> Registered),
            );
        }
        _ => {}
    }
    if let Some(body) = children.last().filter(|child| named(child, "Task")) {
        let body_reached = match attribute(*body, "Evaluate") {
            // Written empty, it reads as absent: `true`.
            None => Some(reached),
            Some(evaluate) if evaluate.is_empty() => Some(reached),
            Some(evaluate) => {
                let held = step(
                    state,
                    &evaluate,
                    body.range(),
                    text_at(*body, Some("Evaluate")),
                    "Evaluate",
                    (!evaluate.is_empty()).then_some(&boolean as &dyn Fn(&str) -> Registered),
                );
                // MSBuild reads the flag as expanded, escapes and all
                // (`%66alse` is no `false`; probed, `msbuild-condition-oracle`,
                // SDK 10.0.401), so the value the step holds for certain
                // decides whether it expands the body; any other, perhaps.
                match held {
                    Some(value)
                        if value
                            .trim_matches(|c: char| c.is_whitespace() || c == '\0')
                            .eq_ignore_ascii_case("false") =>
                    {
                        None
                    }
                    Some(value) if parses_as_boolean(&value) => Some(reached),
                    // A flag that is no boolean is refused before the body is
                    // read (the step's refusal): MSBuild never expands it.
                    Some(_) => None,
                    None => Some(false),
                }
            }
        };
        if let Some(body_reached) = body_reached {
            judge_element_contents(state, *body, body_reached, Contents::Text);
        }
    }
    if let Some(group) = children
        .first()
        .filter(|child| named(child, "ParameterGroup"))
    {
        let parameters: Vec<Node<'_, '_>> = group.children().filter(Node::is_element).collect();
        // The names MSBuild keys the parameters by, folded as
        // `OrdinalIgnoreCase` folds them (the loader admits only ASCII
        // names): it fails on the first that folds to an earlier one.
        let folded: Vec<String> = parameters
            .iter()
            .map(|parameter| loader::qname(*parameter).to_ascii_lowercase())
            .collect();
        let collision = loader::first_repeat(&folded);
        for (at, parameter) in parameters.iter().copied().enumerate() {
            for (name, rule) in [
                (
                    "ParameterType",
                    &parameter_type as &dyn Fn(&str) -> Registered,
                ),
                ("Output", &boolean),
                ("Required", &boolean),
            ] {
                if let Some(raw) = attribute(parameter, name) {
                    step(
                        state,
                        &raw,
                        parameter.range(),
                        text_at(parameter, Some(name)),
                        name,
                        (!raw.is_empty()).then_some(rule),
                    );
                }
            }
            // Two of one spelling are the loader's to refuse (MSB4173,
            // `judge_load_time`), before the registry sees either.
            if let Some((first, _)) = collision.filter(|(first, second)| {
                *second == at
                    && loader::qname(parameters[*first]) != loader::qname(parameters[*second])
                    && loader::is_valid_name(loader::qname(parameters[*first]))
                    && loader::is_valid_name(loader::qname(parameters[*second]))
            }) {
                state.note_rejection(
                    certain_if(reached),
                    RejectionCause::UsingTaskParameterCollision {
                        task: std::sync::Arc::clone(&task),
                        first: preview(loader::qname(parameters[first])).into(),
                        second: preview(loader::qname(parameter)).into(),
                    },
                    parameter.range(),
                );
                break;
            }
        }
    }
    for name in ["Runtime", "Architecture", "Override"] {
        if let Some(raw) = attribute(node, name) {
            step(
                state,
                &raw,
                node.range(),
                text_at(node, Some(name)),
                name,
                None,
            );
        }
    }
}

/// The longest refused value a registration diagnostic keeps, in bytes.
const PREVIEW_BYTES: usize = 256;

/// `value` as a diagnostic keeps it: whole up to [`PREVIEW_BYTES`], else its
/// start and an ellipsis, so that diagnostics of many parameters reading one
/// long property keep no copy of it each.
fn preview(value: &str) -> std::borrow::Cow<'_, str> {
    if value.len() <= PREVIEW_BYTES {
        return value.into();
    }
    let mut end = PREVIEW_BYTES;
    while !value.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}…", &value[..end]).into()
}

/// Judge `value`, as the walk holds it (written `raw_text`), of `attribute_name` of the
/// `<UsingTask>` of `task`, at `span`, which MSBuild registers as `reached`
/// says, by what its registration makes of the value (`rule`): certain where
/// the value is certain and the registration reached for certain; a refusal
/// on a value the walk doubts, or one it cannot tell, possible; one on a
/// value it holds none of no site (#1051).
#[allow(clippy::too_many_arguments)]
fn judge_registered(
    state: &mut State<'_>,
    task: &std::sync::Arc<str>,
    raw_text: &str,
    value: RegistrationValue,
    span: Range<usize>,
    attribute_name: &str,
    rule: &dyn Fn(&str) -> Registered,
    reached: bool,
) {
    let (certain, value, verdict) = match value {
        RegistrationValue::Certain(value) => {
            let verdict = rule(&value);
            (true, value, verdict)
        }
        RegistrationValue::Possible(value) => {
            let verdict = rule(&value);
            (false, value, verdict)
        }
        RegistrationValue::Opaque(value) => (false, value, Registered::Unknown),
        RegistrationValue::SomeBoolean => {
            let verdict = if rule("True") == Registered::Takes && rule("False") == Registered::Takes
            {
                Registered::Takes
            } else {
                Registered::Unknown
            };
            (false, raw_text.to_owned(), verdict)
        }
        RegistrationValue::Unheld => return,
    };
    let certainty = match verdict {
        Registered::Takes => return,
        Registered::Refuses if certain && reached => RejectionCertainty::Certain,
        Registered::Refuses | Registered::Unknown => RejectionCertainty::Possible,
    };
    state.note_rejection(
        certainty,
        RejectionCause::UsingTaskRegistration {
            task: std::sync::Arc::clone(task),
            attribute: attribute_name.to_owned(),
            value: preview(&value).into(),
        },
        span,
    );
}

/// What MSBuild reads as the text of `element`, a property, a metadatum or
/// an inline task body, unexpanded (`Utilities.GetXmlNodeInnerContents`),
/// where the walk reproduces it: [`collect_element_text`] for text, CDATA
/// sections and comments alone, else [`inner_xml`].
pub(crate) fn element_inner_contents(element: Node<'_, '_>) -> Option<String> {
    collect_element_text(element).or_else(|| inner_xml(element))
}

/// How the text of an element is judged.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Contents {
    /// A property's body or an inline task's ([`judge_unwalked_text`]).
    Text,
    /// A metadatum's ([`judge_metadata_text`]), of an item or a definition.
    Metadata(MetadataOf),
}

/// Whose metadatum a text is: an item's, or an item definition's, where
/// MSBuild refuses an item list ([`metadata_cannot_throw`]).
#[derive(Clone, Copy, PartialEq, Eq)]
enum MetadataOf {
    Item,
    Definition,
    /// A definition's that nothing the evaluation reaches reads
    /// ([`DefinitionReaders`]).
    UnreadDefinition,
}

/// Which item types' definitions MSBuild may read the metadata of, over every
/// group the walk found that it may evaluate, collected as the property pass meets them and so
/// complete before the item pass judges a definition.
///
/// A definition's metadatum is read through an item of its type, or by another
/// definition of that type. MSBuild scans what it reads there again: with the
/// default `<M>$%(Extension)(P[9])</M>`, an item with no extension and a
/// condition on `'%(M)'` throws.
#[derive(Default)]
pub(super) struct DefinitionReaders {
    /// Types, in ASCII lower case.
    types: HashSet<String>,
}

impl DefinitionReaders {
    /// Record what `group`, an `<ItemGroup>`, may read: every type it names an
    /// item of, whatever the operation and the conditions.
    pub(super) fn note_item_group(&mut self, group: Node<'_, '_>) {
        for item in group.children().filter(Node::is_element) {
            self.types
                .insert(item.tag_name().name().to_ascii_lowercase());
        }
    }

    /// Record what `group`, an `<ItemDefinitionGroup>`, may read: every type it
    /// defines but in one plain shape. In that shape a metadatum is an element
    /// of text, whose every `%` starts a reference to the item's own name;
    /// MSBuild has none to give a definition, so it reads no metadatum. And
    /// neither it, its definition nor the group has an attribute but a condition
    /// holding no `%`: a condition may read a metadatum, or name the item, which
    /// MSBuild refuses (MSB4190).
    pub(super) fn note_definition_group(&mut self, group: Node<'_, '_>) {
        let bare = |node: Node<'_, '_>| {
            namespace_declarations(node).is_empty()
                && node
                    .attributes()
                    .all(|a| a.name() == "Condition" && !a.value().contains('%'))
        };
        let plain_metadatum = |metadatum: Node<'_, '_>| {
            bare(metadatum)
                && metadatum.children().all(|content| {
                    document::text(content).is_some_and(|text| !reads_metadata(&text))
                })
        };
        let bare_group = bare(group);
        for definition in group.children().filter(Node::is_element) {
            let plain = bare_group
                && bare(definition)
                && definition
                    .children()
                    .filter(Node::is_element)
                    .all(plain_metadatum);
            if !plain {
                self.types
                    .insert(definition.tag_name().name().to_ascii_lowercase());
            }
        }
    }

    /// Whether nothing may read `definition`'s metadata. A type outside ASCII
    /// may be one spelt in another case, which this does not fold.
    fn none_of(&self, definition: Node<'_, '_>) -> bool {
        let name = definition.tag_name().name();
        name.is_ascii() && !self.types.contains(&name.to_ascii_lowercase())
    }
}

/// Whether `text` holds a `%` that starts no reference to the item's own name
/// ([`own_name_reference`]).
fn reads_metadata(text: &str) -> bool {
    text.match_indices('%')
        .any(|(at, _)| own_name_reference(&text[at..]).is_none())
}

/// Judge the text MSBuild reads of `element` ([`element_inner_contents`]),
/// which it expands as `reached` says. Where the walk cannot reproduce that
/// reading, an expression in it may throw on what the walk does not see: one
/// may be spelt with a reference (`&#36;(…)`), may stand in an attribute,
/// which serialized XML keeps, or may form across the markup an inner text
/// drops, so any of those in the source is a possible rejection.
fn judge_element_contents(
    state: &mut State<'_>,
    element: Node<'_, '_>,
    reached: bool,
    contents: Contents,
) {
    let at = text_at(element, None);
    match (element_inner_contents(element), contents) {
        (Some(text), Contents::Text) => {
            judge_unwalked_text(state, &text, reached, element.range(), at);
        }
        (Some(text), Contents::Metadata(of)) => {
            judge_metadata_text(state, &text, reached, element.range(), at, of);
        }
        (None, contents) => {
            let source = element_content_source(element);
            if !note_unread_contents(state, source, element.range(), at)
                && let Contents::Metadata(of) = contents
            {
                note_metadata_outside_grammar(state, None, source, element.range(), at, of);
            }
        }
    }
}

/// The source of `element`'s content: between its start tag and its end
/// tag, so neither its own attributes, which MSBuild does not read as its
/// text, nor its name. Empty for an empty element.
fn element_content_source<'input>(element: Node<'_, 'input>) -> &'input str {
    let source: &'input str = element.document().input_text();
    let whole = &source[element.range()];
    // The start tag ends at the first `>` outside an attribute's quotes; the
    // end tag starts at the last `</`, as nothing follows it but its name.
    let mut quote = None;
    let mut start = None;
    for (at, byte) in whole.bytes().enumerate() {
        match quote {
            Some(open) if byte == open => quote = None,
            Some(_) => {}
            None if matches!(byte, b'"' | b'\'') => quote = Some(byte),
            None if byte == b'>' => {
                start = Some(at + 1);
                break;
            }
            None => {}
        }
    }
    match (start, whole.rfind("</")) {
        (Some(start), Some(end)) if start <= end => &whole[start..end],
        _ => "",
    }
}

/// Note what a text MSBuild reads, and the walk could not read as it does,
/// may throw on: `source` is its markup as written. An expression may be
/// spelt with a reference (`&#36;(…)`), may stand in an attribute, which
/// serialized XML keeps, or may form across the markup an inner text drops,
/// and across the whitespace nodes it drops with it: any of those in the
/// source is a possible rejection. Whether it noted one.
fn note_unread_contents(state: &mut State<'_>, source: &str, span: Range<usize>, at: u32) -> bool {
    let joined: String = without_markup(source)
        .chars()
        .filter(|c| !matches!(c, ' ' | '\t' | '\n' | '\r'))
        .collect();
    if source.contains("$(") || source.contains("&#") || joined.contains("$(") {
        let expression = properties::expression_texts(source)
            .next()
            .unwrap_or(source)
            .to_owned();
        state.note_rejection_at(
            RejectionCertainty::Possible,
            RejectionCause::ThrowingExpression { expression },
            span,
            at,
        );
        return true;
    }
    false
}

/// The text of `element`, which holds an element or a processing
/// instruction, as MSBuild reads it (`Utilities.GetXmlNodeInnerContents`):
/// its inner text where it starts with a CDATA section after any
/// whitespace, else its inner XML as `XmlDocument` serializes it
/// ([`serialize_inner_xml`]). `None` where it holds neither, which MSBuild
/// reads otherwise, or where the walk does not reproduce that reading: a
/// text whose line ends `roxmltree` folds and MSBuild's reader keeps, an
/// `xml:space` scope, a CDATA section beside other text, a namespace
/// declared or a prefix spelt, or a value serializing would spell as a
/// reference. Held to MSBuild's reading by `tests/all/element_contents_diff.rs`.
fn inner_xml(element: Node<'_, '_>) -> Option<String> {
    if !element
        .children()
        .any(|child| child.is_element() || child.is_pi())
    {
        return None;
    }
    let source = element.document().input_text();
    let body = &source[element.range()];
    if body.contains("xml:space") || under_xml_space(element) {
        return None;
    }
    let first = element
        .children()
        .find(|child| !(child.is_text() && is_whitespace_node(*child)));
    if let Some(first) = first
        && first.is_text()
        && source[first.range()].trim_start().starts_with("<![CDATA[")
    {
        // The inner text: every text and CDATA section beneath it, joined,
        // but for a whitespace node, which MSBuild's reader drops. `roxmltree`
        // joins a CDATA section and the text beside it into one node, where
        // MSBuild's reader sees a section and a text, either of which may be
        // a whitespace node it drops, and folds line ends MSBuild's reader
        // keeps: a node that is not one piece read as MSBuild reads it
        // declines.
        let mut text = String::new();
        for descendant in element.descendants().filter(Node::is_text) {
            if is_whitespace_node(descendant) {
                continue;
            }
            #[allow(clippy::disallowed_methods)]
            let value = descendant.text()?;
            let raw = &source[descendant.range()];
            let one_piece = match raw
                .strip_prefix("<![CDATA[")
                .and_then(|rest| rest.strip_suffix("]]>"))
            {
                Some(section) => section == value,
                None => crate::document::text(descendant).is_some_and(|read| read == value),
            };
            if !one_piece {
                return None;
            }
            text.push_str(value);
        }
        return Some(text);
    }
    let mut out = String::new();
    for child in element.children() {
        serialize_inner_xml(child, &mut out, 0, None)?;
    }
    Some(out)
}

/// How deeply [`serialize_inner_xml`] descends into an element's contents
/// before it declines: it recurses once per element, and a body nested
/// deeper than any task holds would otherwise take the stack.
const MAX_TASK_BODY_DEPTH: usize = 64;

/// `source` without its markup (every `<…>`, CDATA delimiters included), so
/// that text an element's tags separate is joined as an inner text joins it.
fn without_markup(source: &str) -> String {
    let mut out = String::with_capacity(source.len());
    let mut rest = source;
    while let Some(open) = rest.find('<') {
        out.push_str(&rest[..open]);
        rest = &rest[open..];
        // A section's text is kept; a comment, a processing instruction and
        // a tag end where their own syntax ends, a tag's `>` outside its
        // attributes' quotes.
        let (kept, end) = if let Some(after) = rest.strip_prefix("<![CDATA[") {
            let end = after.find("]]>").unwrap_or(after.len());
            (&after[..end], "<![CDATA[".len() + end + "]]>".len())
        } else if let Some(after) = rest.strip_prefix("<!--") {
            let end = after.find("-->").unwrap_or(after.len());
            ("", "<!--".len() + end + "-->".len())
        } else if let Some(after) = rest.strip_prefix("<?") {
            let end = after.find("?>").unwrap_or(after.len());
            ("", "<?".len() + end + "?>".len())
        } else {
            let mut quote = None;
            let mut end = rest.len();
            for (at, byte) in rest.bytes().enumerate() {
                match quote {
                    Some(open) if byte == open => quote = None,
                    Some(_) => {}
                    None if matches!(byte, b'"' | b'\'') => quote = Some(byte),
                    None if byte == b'>' => {
                        end = at + 1;
                        break;
                    }
                    None => {}
                }
            }
            ("", end)
        };
        out.push_str(kept);
        rest = rest.get(end..).unwrap_or("");
    }
    out.push_str(rest);
    out
}

/// Whether `node` is in the scope of an `xml:space` attribute, under which
/// MSBuild's reader keeps whitespace the walk would drop: the walk declines
/// such a reading.
fn under_xml_space(node: Node<'_, '_>) -> bool {
    node.ancestors()
        .any(|element| crate::document::xml_space(element).is_some())
}

/// Whether the text node `node` is a whitespace node MSBuild's reader drops:
/// XML whitespace alone, no decimal reference spelling any of it.
fn is_whitespace_node(node: Node<'_, '_>) -> bool {
    let source = node.document().input_text();
    let raw = &source[node.range()];
    let is_xml_whitespace =
        |text: &str| text.chars().all(|c| matches!(c, ' ' | '\t' | '\n' | '\r'));
    crate::document::text(node).is_some_and(|value| is_xml_whitespace(&value))
        && !raw
            .match_indices("&#")
            .any(|(at, _)| raw[at + 2..].starts_with(|c: char| c.is_ascii_digit()))
}

/// `node` written as `XmlTextWriter` writes it into an element's inner XML:
/// an element as `<name a="v" />` or `<name a="v">…</name>` (`"` around
/// every attribute value, its `&`, `<`, `>` and `"` as entities, the default
/// namespace declared after them where `written_namespace`, the one the
/// written XML already declares, is another), text with its `&`, `<` and
/// `>` as entities, a whitespace node not at all, a comment as written, a
/// processing instruction as `<?target data?>`. `None` where that is not
/// certain (see [`inner_xml`]).
fn serialize_inner_xml(
    node: Node<'_, '_>,
    out: &mut String,
    depth: usize,
    written_namespace: Option<&str>,
) -> Option<()> {
    if depth >= MAX_TASK_BODY_DEPTH {
        return None;
    }
    let source = node.document().input_text();
    let raw = &source[node.range()];
    let escape = |text: &str, attribute: bool| {
        let mut escaped = String::with_capacity(text.len());
        for c in text.chars() {
            match c {
                '&' => escaped.push_str("&amp;"),
                '<' => escaped.push_str("&lt;"),
                '>' => escaped.push_str("&gt;"),
                '"' if attribute => escaped.push_str("&quot;"),
                '\n' if attribute => escaped.push_str("&#xA;"),
                '\r' if attribute => escaped.push_str("&#xD;"),
                '\t' | '\n' | '\r' => escaped.push(c),
                c if c.is_control() => return None,
                c => escaped.push(c),
            }
        }
        Some(escaped)
    };
    if node.is_element() {
        // A namespace declaration, which `roxmltree` keeps out of the
        // attributes and `XmlDocument` keeps among them, in their order,
        // even where it declares what is in scope already.
        let declares = super::loader::attribute_names(node)
            .iter()
            .any(|name| *name == "xmlns" || name.starts_with("xmlns:"));
        // An element in a namespace it inherits (the project's own, as most
        // `.targets` declare) is serialized with that declaration after its
        // attributes, where the inner XML has not declared it yet; one that
        // declares a namespace or spells a prefix declines, and so does one
        // in none beneath one in some (which would take `xmlns=""`).
        let name = node.tag_name().name();
        let unprefixed = raw[1..].starts_with(name)
            && raw[1 + name.len()..]
                .starts_with(|c: char| c.is_whitespace() || c == '>' || c == '/');
        let namespace = node.tag_name().namespace();
        if declares || !unprefixed || (namespace.is_none() && written_namespace.is_some()) {
            return None;
        }
        out.push('<');
        out.push_str(name);
        for attr in node.attributes() {
            if attr.namespace().is_some() {
                return None;
            }
            let value = attribute(node, attr.name())?;
            out.push(' ');
            out.push_str(attr.name());
            out.push_str("=\"");
            out.push_str(&escape(&value, true)?);
            out.push('"');
        }
        if let Some(namespace) = namespace
            && written_namespace != Some(namespace)
        {
            out.push_str(" xmlns=\"");
            out.push_str(&escape(namespace, true)?);
            out.push('"');
        }
        if node.children().next().is_none() && raw.ends_with("/>") {
            out.push_str(" />");
        } else {
            out.push('>');
            // An element of text, CDATA sections and comments alone is read
            // piece by piece, a CDATA section kept as one.
            match crate::document::element_content(node) {
                Some(contents) => {
                    for content in contents {
                        match content {
                            crate::document::Content::Text {
                                whitespace: true, ..
                            } => {}
                            crate::document::Content::Text { value, .. } => {
                                out.push_str(&escape(&value, false)?);
                            }
                            crate::document::Content::CData(text) => {
                                out.push_str("<![CDATA[");
                                out.push_str(text);
                                out.push_str("]]>");
                            }
                            crate::document::Content::Comment(text) => {
                                out.push_str("<!--");
                                out.push_str(text);
                                out.push_str("-->");
                            }
                        }
                    }
                }
                None => {
                    for child in node.children() {
                        serialize_inner_xml(child, out, depth + 1, namespace)?;
                    }
                }
            }
            out.push_str("</");
            out.push_str(name);
            out.push('>');
        }
    } else if node.is_text() {
        if is_whitespace_node(node) {
            return Some(());
        }
        out.push_str(&escape(&crate::document::text(node)?, false)?);
    } else if node.is_comment() {
        out.push_str(raw);
    } else if let Some(instruction) = node.pi() {
        // Written from its target and data, a space between them however
        // the source spaced them, or none.
        out.push_str("<?");
        out.push_str(instruction.target);
        out.push(' ');
        out.push_str(instruction.value.unwrap_or(""));
        out.push_str("?>");
    }
    Some(())
}

/// Judge each metadatum of the item or item definition at `node` (`of`)
/// written as an attribute, read as MSBuild reads one
/// (`item_pass::metadata_attribute`), which MSBuild expands as `reached` says.
fn judge_metadata_attributes(
    node: Node<'_, '_>,
    reached: bool,
    state: &mut State<'_>,
    of: MetadataOf,
) {
    for (place, attr) in node.attributes().enumerate() {
        if attr.namespace().is_none()
            && item_attribute(node, attr.name()) == ItemAttribute::Metadata
        {
            let at = text_place(place);
            match metadata_attribute(node, &attr) {
                Some(text) => judge_metadata_text(state, &text, reached, node.range(), at, of),
                // An XML fragment the walk does not read as MSBuild does.
                None => {
                    let value = crate::document::attribute(node, attr.name()).unwrap_or_default();
                    if !note_unread_contents(state, &value, node.range(), at) {
                        note_metadata_outside_grammar(state, None, &value, node.range(), at, of);
                    }
                }
            }
        }
    }
    note_namespace_declaration(node, state, of);
}

/// Note the namespace declaration the item or item definition at `node`
/// (`of`) writes, if any, as outside the no-throw grammar. It is an attribute
/// to MSBuild, and a metadatum it expands (`xmlns="@(I->Substring(0,5))"`
/// throws), but `roxmltree` keeps it out of the attributes, the only ones it
/// keeps out: the walk does not read it.
fn note_namespace_declaration(node: Node<'_, '_>, state: &mut State<'_>, of: MetadataOf) {
    if let Some((declaration, value)) = namespace_declarations(node).into_iter().next() {
        // Shown as written, with the value it declares, so a diagnostic names
        // the expression.
        let shown = format!("{declaration}=\"{value}\"");
        let at = text_place(node.attributes().len());
        note_metadata_outside_grammar(state, None, &shown, node.range(), at, of);
    }
}

/// The namespace declarations the element at `node` writes, each with the
/// value it declares (the element's own binding of that prefix), in the
/// start tag's order: attributes to MSBuild, which `roxmltree` keeps out of
/// the attributes.
fn namespace_declarations<'input>(node: Node<'_, 'input>) -> Vec<(&'input str, String)> {
    let declarations: Vec<&'input str> = super::loader::attribute_names(node)
        .into_iter()
        .filter(|name| *name == "xmlns" || name.starts_with("xmlns:"))
        .collect();
    if declarations.is_empty() {
        return Vec::new();
    }
    // Each prefix's binding nearest the element, read once.
    let mut bindings: HashMap<Option<&str>, &str> = HashMap::new();
    for namespace in node.namespaces() {
        bindings.entry(namespace.name()).or_insert(namespace.uri());
    }
    declarations
        .into_iter()
        .map(|declaration| {
            let prefix = declaration.strip_prefix("xmlns:");
            let value = bindings.get(&prefix).map_or("", |uri| uri).to_owned();
            (declaration, value)
        })
        .collect()
}

/// What an attribute of an item is to MSBuild's evaluation
/// (`tests/all/condition_diff.rs`'s `where_msbuild_evaluates_a_text`).
#[derive(Clone, Copy, PartialEq, Eq)]
enum ItemAttribute {
    /// Not expanded at evaluation: the condition (judged as one), a label,
    /// the operations only a target runs, the `MatchOnMetadata` options
    /// (parsed as written), and an operation's attribute the item's own
    /// operation does not read.
    Unexpanded,
    /// The item's operation: an `Include` and its `Exclude`, a `Remove` and
    /// its `MatchOnMetadata`, an `Update`.
    Operation,
    /// A metadatum of an `Include` or an `Update`, or of an item definition.
    Metadata,
}

/// What the attribute `name` of the item or item definition at `node` is to
/// MSBuild, by the item's operation: `LazyItemEvaluator.ProcessItemElement`
/// builds an `Include`, else a `Remove`, else an `Update`, and each build
/// expands only its own attributes. A reserved name in another case is no
/// metadatum but a loader error ([`loader`]), so the names are matched as
/// MSBuild spells them.
fn item_attribute(node: Node<'_, '_>, name: &str) -> ItemAttribute {
    let operation = ["Include", "Remove", "Update"]
        .into_iter()
        .find(|operation| attribute(node, operation).is_some());
    match (operation, name) {
        (
            _,
            "Condition"
            | "Label"
            | "KeepMetadata"
            | "RemoveMetadata"
            | "KeepDuplicates"
            | "MatchOnMetadataOptions",
        ) => ItemAttribute::Unexpanded,
        (Some("Include"), "Include" | "Exclude")
        | (Some("Remove"), "Remove" | "MatchOnMetadata")
        | (Some("Update"), "Update") => ItemAttribute::Operation,
        (_, "Include" | "Exclude" | "Remove" | "Update" | "MatchOnMetadata") => {
            ItemAttribute::Unexpanded
        }
        // A `Remove` builds no metadata: one written on it is never expanded
        // (probed, `msbuild-condition-oracle`, SDK 10.0.401).
        (Some("Remove"), _) => ItemAttribute::Unexpanded,
        _ => ItemAttribute::Metadata,
    }
}

/// Judge `text`, the value of an item's or item definition's metadatum
/// ([`judge_unwalked_text`]), but for an expression that reads item metadata
/// (`%(…)`): MSBuild expands a metadatum's metadata references into it before
/// its properties (escaped, so no expression's extent moves), and the walk's
/// expansion leaves them as text, so a throw it finds there is not MSBuild's.
/// An item list (`@(…)`) is expanded after the properties, so a function
/// reads it as written, as the walk does (`<M>$([MSBuild]::VersionEquals('@(J)',
/// '1.0'))</M>` throws whatever `J` holds; probed, `msbuild-condition-oracle`,
/// SDK 10.0.401).
fn judge_metadata_text(
    state: &mut State<'_>,
    text: &str,
    reached: bool,
    span: Range<usize>,
    at: u32,
    of: MetadataOf,
) {
    let expressions: Vec<Thrown> = throwing_expressions(text, state)
        .into_iter()
        .filter(|thrown| !thrown.expression.contains("%("))
        .collect();
    // A metadatum's value substituted into the text may move where an
    // expression starts or ends (`%(M)` holding `$(`), so a throw the walk
    // finds in such text is MSBuild's perhaps.
    let reached = reached && !text.contains("%(");
    let noted = !expressions.is_empty()
        && judge_throwing_expression(state, expressions, reached, span.clone(), at);
    if !noted {
        note_metadata_outside_grammar(state, Some(text), text, span, at, of);
    }
}

/// Note that MSBuild may reject the project over a metadatum it writes, at
/// `span` and text place `at`, whose `text` lies outside the no-throw grammar
/// ([`metadata_cannot_throw`]) for its owner `of`, or which the walk could not
/// read as MSBuild does (`None`; `source` is then its markup): the walk does
/// not know such a metadatum does not throw, so it declines whether or not
/// MSBuild throws on it, an over-decline to lift a production at a time
/// (#1253). One the SDK writes keeps #1094's assumption.
fn note_metadata_outside_grammar(
    state: &mut State<'_>,
    text: Option<&str>,
    source: &str,
    span: Range<usize>,
    at: u32,
    of: MetadataOf,
) {
    if state.in_sdk_subtree
        || text.is_some_and(|text| {
            metadata_cannot_throw(text, of, &|name| {
                property_read_forms_no_item_list(state, name)
            })
        })
    {
        return;
    }
    state.note_rejection_at(
        RejectionCertainty::Possible,
        RejectionCause::UnjudgedMetadata {
            text: preview(text.unwrap_or(source)).into_owned(),
        },
        span,
        at,
    );
}

/// Whether the value a metadatum's `$(name)` reads is certain
/// ([`directory_build::is_certain`]) and holds no `@`. MSBuild expands an
/// item list after the properties, in the text they expanded to
/// (`<P>@(I->Substring(0,5))</P>` and `M="$(P)"` throw), so a value holding
/// an `@` may form one, alone or with the text around the read; an escaped
/// `%40` forms none.
fn property_read_forms_no_item_list(state: &State<'_>, name: &str) -> bool {
    directory_build::is_certain(state, name)
        && state
            .lookup
            .get_ignoring_trust(name)
            .is_none_or(|value| !value.as_escaped().contains('@'))
}

/// Whether `text`, a metadatum's value, lies in the closed grammar of
/// metadata text MSBuild evaluates without throwing: literal text holding no
/// `@` and no other `%(`, property references `$(Name)` whose read
/// `property_is_inert` passes (any, in a definition nothing reads), and, in an item's metadatum (`of`), plain
/// item-list references `@(Type)` and `@(Type, 'sep')` (a name of ASCII
/// letters, digits, `_` and `-`, not starting with a digit or `-`; a
/// separator of literal text, quoted with `'`, holding no `$`, `%`, `@` or
/// quote, after a comma and at most one space), and, in a definition's nothing
/// reads, `%(Identity)`, `%(Filename)` and `%(Extension)`, concatenated. Any other
/// metadata reference, a transform or an item function, a property function, any other
/// spacing or separator, and a `$(` or `@(` the grammar does not close are
/// outside it, and so is any item list in an item definition's metadatum,
/// which MSBuild refuses however it is spelt (`&#64;(I)` too).
///
/// MSBuild expands a metadatum's metadata, then its properties, then its item
/// lists, each in what the one before expanded to. So a metadata reference's
/// value, which the walk does not know, may form any expression with the text
/// around it (`%(Dollar)(P[9])` with `Dollar="$"` throws), and a property's
/// value may form an item list, which is what `property_is_inert` is asked.
/// With every `@` the text's own lists', whose names and separators no
/// expansion touches, the item lists MSBuild expands are those lists.
///
/// In a definition's metadatum MSBuild expands no item list, so what a property
/// holds there is text, however uncertain the walk is of it. Nor is there an
/// item to read a name off: MSBuild leaves `%(Filename)` as text while it
/// expands the rest, so it completes no expression (`$%(Filename)(P[9])` is
/// text). So evaluating the definition throws on neither. What reads the
/// metadatum later scans the result again and may, so both are in the grammar
/// only where nothing does ([`DefinitionReaders`]). A definition's reference to
/// a custom metadatum is expanded there and then, as an item's is
/// (`<A>$</A><M>%(A)(P[9])</M>` throws).
/// `the_metadata_grid_declines_exactly_outside_the_no_throw_grammar` grades
/// every production and every form outside it against each SDK's MSBuild,
/// `a_definition_nothing_reads_never_throws` the definition's under every hostile
/// property value and beside every kind of reader, and
/// `property_values_never_make_the_grammar_throw` the reads of every hostile
/// property value.
fn metadata_cannot_throw(
    text: &str,
    of: MetadataOf,
    property_is_inert: &dyn Fn(&str) -> bool,
) -> bool {
    let bytes = text.as_bytes();
    let mut at = 0;
    while let Some(&byte) = bytes.get(at) {
        let opens = bytes.get(at + 1) == Some(&b'(');
        match byte {
            b'@' if !opens || of != MetadataOf::Item => return false,
            b'%' if opens => match own_name_reference(&text[at..]) {
                Some(len) if of == MetadataOf::UnreadDefinition => at += len,
                _ => return false,
            },
            b'$' | b'@' if opens => {
                let rest = &bytes[at + 2..];
                let len = rest
                    .iter()
                    .take_while(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
                    .count();
                let starts_well = rest
                    .first()
                    .is_some_and(|b| b.is_ascii_alphabetic() || *b == b'_');
                if !starts_well {
                    return false;
                }
                let name = &text[at + 2..at + 2 + len];
                let inert =
                    byte != b'$' || of == MetadataOf::UnreadDefinition || property_is_inert(name);
                let close = match (byte, rest.get(len)) {
                    (_, Some(b')')) if inert => len,
                    (b'@', Some(b',')) => match list_separator(&rest[len + 1..]) {
                        Some(sep) => len + 1 + sep,
                        None => return false,
                    },
                    _ => return false,
                };
                at += 2 + close + 1;
            }
            _ => at += 1,
        }
    }
    true
}

/// The length of the reference `text` starts with, where it is an unqualified,
/// unpadded one to a part of the item's own name ([`metadata_cannot_throw`]).
fn own_name_reference(text: &str) -> Option<usize> {
    let name = text.strip_prefix("%(")?.split_once(')')?.0;
    ["Identity", "Filename", "Extension"]
        .iter()
        .any(|own| own.eq_ignore_ascii_case(name))
        .then_some("%(".len() + name.len() + ")".len())
}

/// The length of a plain item list's separator and its closing quote, after
/// the comma ([`metadata_cannot_throw`]), up to the `)` that closes the list:
/// at most one space, then `'`, literal text holding no `$`, `%`, `@` or
/// quote, and `'`. `None` for anything else.
fn list_separator(rest: &[u8]) -> Option<usize> {
    let space = usize::from(rest.first() == Some(&b' '));
    let quoted = &rest[space..];
    if quoted.first() != Some(&b'\'') {
        return None;
    }
    let text = quoted[1..]
        .iter()
        .take_while(|b| !matches!(b, b'\'' | b'"' | b'$' | b'%' | b'@'))
        .count();
    (quoted.get(1 + text) == Some(&b'\'') && quoted.get(2 + text) == Some(&b')'))
        .then_some(space + 2 + text)
}

/// Judge the `<ItemGroup>` at `node`, which MSBuild reaches as `reached` says.
/// MSBuild evaluates each item's condition whatever the group's holds, and an
/// `Include` item's metadata conditions whatever the item's holds; an
/// `Update`'s metadata only where the update applies. Metadata that reads
/// item metadata (`%(…)`) or an item list (`@(…)`) is evaluated item by item,
/// so not at all when the `Include` names no item: then its conditions are
/// only possibly evaluated.
///
/// It expands an item's operation (an `Include` and its `Exclude`, a `Remove`
/// and its `MatchOnMetadata`, an `Update`) whatever the group's and the item's
/// conditions hold, and an `Include` item's metadata, child or attribute, as
/// it evaluates their conditions, but not under a false condition of the
/// metadatum's own; an `Update`'s metadata only where the update applies,
/// which the walk does not know here (`tests/all/condition_diff.rs`'s
/// `where_msbuild_evaluates_a_text`).
fn judge_item_group(node: Node<'_, '_>, reached: bool, state: &mut State<'_>) {
    let entry_dir = state.entry_project_dir.clone();
    judge_condition(node, &entry_dir, reached, state);
    for item in node.children().filter(Node::is_element) {
        judge_condition(item, &entry_dir, reached, state);
        // Design-time evaluation expands the operation whatever the group's
        // or the item's condition holds.
        for (place, attr) in item.attributes().enumerate() {
            if attr.namespace().is_none()
                && item_attribute(item, attr.name()) == ItemAttribute::Operation
                && let Some(text) = attribute(item, attr.name())
            {
                // MSBuild reads a metadata reference in an operation as
                // written, as the walk does (`expand_metadata`).
                judge_unwalked_text(state, &text, reached, item.range(), text_place(place));
            }
        }
        if let Some(sure) = loader::remove_matching_more_than_items(item) {
            state.note_rejection(
                certain_if(reached && sure),
                RejectionCause::IllegalItemOperation {
                    item: item.tag_name().name().to_owned(),
                },
                item.range(),
            );
        }
        // Read as MSBuild reads each value (a metadatum attribute read again
        // as XML, `&lt;![CDATA[%]]&gt;(Identity)` being `%(Identity)`); one the
        // walk cannot read counts as reading.
        let reads_items =
            |text: Option<&str>| text.is_none_or(|text| text.contains("%(") || text.contains("@("));
        let attribute_reads = |node: Node<'_, '_>, attr: &roxmltree::Attribute<'_, '_>| {
            if item_attribute(node, attr.name()) == ItemAttribute::Metadata {
                reads_items(metadata_attribute(node, attr).as_deref())
            } else {
                reads_items(attribute(node, attr.name()).as_deref())
            }
        };
        // A namespace declaration is a metadatum too, which `roxmltree`
        // keeps out of the attributes (`xmlns="%(Identity)"` batches the
        // item's metadata per item as a sibling's read does, #1263). MSBuild
        // reads its value again as XML, as it does a metadatum attribute's
        // (`%&lt;!--x--&gt;(Identity)` being `%(Identity)`): one holding
        // markup the walk does not read, so counts as reading. So does one
        // holding a `&`, which MSBuild takes literally (it re-reads only
        // text holding `<`, `item_pass::metadata_attribute`), and so does a
        // plain item list (`@(J)`), which batches nothing, as a sibling's
        // does here: documented over-declines of certainty to possible
        // (#1253).
        let per_item = item.attributes().any(|a| attribute_reads(item, &a))
            || namespace_declarations(item).iter().any(|(_, value)| {
                reads_items((!value.contains(['<', '&'])).then_some(value.as_str()))
            })
            || item.children().filter(Node::is_element).any(|metadata| {
                reads_items(element_inner_contents(metadata).as_deref())
                    || metadata
                        .attributes()
                        .any(|a| reads_items(attribute(metadata, a.name()).as_deref()))
            });
        let metadata_reached = reached && attribute(item, "Include").is_some() && !per_item;
        // An `Update`'s metadata is expanded only where the update applies,
        // which the walk does not know here: reached perhaps. One under a
        // gate certainly false applies nowhere.
        let ruled_out = |node: Node<'_, '_>| {
            attribute(node, "Condition").is_some_and(|condition| {
                directory_build::decision_from_certain_inputs(state, &condition, &entry_dir)
                    == Some(false)
            })
        };
        if attribute(item, "Include").is_none() && (ruled_out(node) || ruled_out(item)) {
            // Design-time evaluation still collects the `Update`'s metadata
            // references, parsing them (`$(P[1)` throws).
            note_unevaluated_update(item, state);
            continue;
        }
        judge_metadata_attributes(item, metadata_reached, state, MetadataOf::Item);
        for metadata in item.children().filter(Node::is_element) {
            match judge_gate(metadata, &entry_dir, metadata_reached, state).inner(metadata_reached)
            {
                Some(value_reached) => {
                    let contents = Contents::Metadata(MetadataOf::Item);
                    judge_element_contents(state, metadata, value_reached, contents);
                }
                // MSBuild expands a metadatum's properties as it collects the
                // item's metadata references, whatever the metadatum's own
                // condition holds (`<M Condition="false">$(P[1)</M>` throws),
                // so one outside the grammar may make it reject there too.
                None => note_element_outside_grammar(metadata, state),
            }
        }
    }
}

/// Note each text design-time evaluation parses on an `Update` under a false
/// condition (`node`) that lies outside the no-throw grammar. MSBuild applies
/// the `Update` nowhere, but collects its metadata references, parsing them:
/// a malformed text (`$(P[1)`) throws, a function it would have to run does
/// not, which the grammar does not tell apart (over-declined, #1253). The
/// metadata texts are the loader's schema of an item element, a closed set:
/// its metadata attributes, its namespace declaration, and each metadatum
/// child's text. A metadatum's condition, the one attribute it takes, is a
/// condition, not metadata text: the condition judgement's, which does not
/// reach an unapplied `Update` (#1268).
fn note_unevaluated_update(node: Node<'_, '_>, state: &mut State<'_>) {
    for (place, attr) in node.attributes().enumerate() {
        if attr.namespace().is_none()
            && item_attribute(node, attr.name()) == ItemAttribute::Metadata
        {
            let raw = crate::document::attribute(node, attr.name()).unwrap_or_default();
            let text = metadata_attribute(node, &attr);
            let shown = text.as_deref().unwrap_or(&raw);
            let at = text_place(place);
            note_metadata_outside_grammar(
                state,
                text.as_deref(),
                shown,
                node.range(),
                at,
                MetadataOf::Item,
            );
        }
    }
    note_namespace_declaration(node, state, MetadataOf::Item);
    for metadata in node.children().filter(Node::is_element) {
        note_element_outside_grammar(metadata, state);
    }
}

/// Note the item metadatum `metadata`, a child element, outside the no-throw
/// grammar, without judging its throws: for one MSBuild does not evaluate
/// but whose properties it expands.
fn note_element_outside_grammar(metadata: Node<'_, '_>, state: &mut State<'_>) {
    let at = text_at(metadata, None);
    let source = element_content_source(metadata);
    let text = element_inner_contents(metadata);
    let shown = text.as_deref().unwrap_or(source);
    note_metadata_outside_grammar(
        state,
        text.as_deref(),
        shown,
        metadata.range(),
        at,
        MetadataOf::Item,
    );
}

/// Judge the `<ItemDefinitionGroup>` at `node`, which MSBuild reaches as
/// `reached` says. MSBuild evaluates a definition's condition only under a
/// true group, and its metadata's only under a true definition. `Exists` resolves
/// against the project's directory, as for every item-pass condition.
fn judge_item_definition_group(node: Node<'_, '_>, reached: bool, state: &mut State<'_>) {
    let entry_dir = state.entry_project_dir.clone();
    let Some(inner) = judge_gate(node, &entry_dir, reached, state).inner(reached) else {
        return;
    };
    for definition in node.children().filter(Node::is_element) {
        let Some(metadata_reached) = judge_gate(definition, &entry_dir, inner, state).inner(inner)
        else {
            continue;
        };
        // Content the walk did not see may hold a reader.
        let of = if state.walk_opaque.is_none() && state.definition_readers.none_of(definition) {
            MetadataOf::UnreadDefinition
        } else {
            MetadataOf::Definition
        };
        judge_metadata_attributes(definition, metadata_reached, state, of);
        for metadata in definition.children().filter(Node::is_element) {
            if let Some(value_reached) =
                judge_gate(metadata, &entry_dir, metadata_reached, state).inner(metadata_reached)
            {
                let contents = Contents::Metadata(of);
                judge_element_contents(state, metadata, value_reached, contents);
            }
        }
    }
}

/// Whether a read of `name` now is the build's but for the walk's opacity: a
/// value no channel but staleness doubts, or an undefined read that would be
/// exact had the walk seen every write.
pub(super) fn certain_but_for_opacity(state: &State<'_>, name: &str) -> bool {
    !state.trust_of(name).reference_is_untrusted()
        && (state.lookup.is_bound(name) || state.undefined_read_is_exact_but_for_opacity(name))
}

/// What `condition` decides from the names [`certain_but_for_opacity`].
fn decision_but_for_opacity(
    state: &State<'_>,
    condition: &str,
    current_file_dir: &Path,
) -> condition::Decision {
    let observer = state.observer;
    let exists = |path: &str| condition_exists(observer, path, current_file_dir);
    let probes = state.follow_imports.then_some(condition::Probes {
        exists: &exists,
        observer,
    });
    let unknown = |name: &str| !certain_but_for_opacity(state, name);
    condition::decide_without(
        condition,
        &state.lookup,
        probes,
        state.condition_site(),
        &unknown,
    )
}

/// Whether the gate at `node` holds in no build but one hidden content steers.
pub(super) fn ruled_out_but_for_opacity(
    node: Node<'_, '_>,
    current_file_dir: &Path,
    state: &State<'_>,
) -> bool {
    attribute(node, "Condition").is_some_and(|condition| {
        decision_but_for_opacity(state, &condition, current_file_dir)
            == condition::Decision::Decided(false)
    })
}

/// An import at `node` whose gate the walk could not decide and skipped:
/// MSBuild may make it.
pub(super) fn undecided_import(node: Node<'_, '_>, current_file_dir: &Path, state: &mut State<'_>) {
    undecided_import_within(node, current_file_dir, &mut HashSet::new(), state);
}

/// [`undecided_import`], `seen` holding the imports MSBuild would have made
/// earlier in the same speculative sequence, by [`import_dedup_key`].
fn undecided_import_within(
    node: Node<'_, '_>,
    current_file_dir: &Path,
    seen: &mut HashSet<String>,
    state: &mut State<'_>,
) {
    if ruled_out_but_for_opacity(node, current_file_dir, state) {
        return;
    }
    let Some(project) = attribute(node, "Project") else {
        state.note_possible_rejection(
            RejectionCause::Import {
                project: String::new(),
                gate_undecided: true,
                why: UnloadableImport::NoPath,
            },
            node.range(),
        );
        return;
    };
    let guard = own_file_guard(node, &project);
    if let Some(why) = may_load_nothing(node, &project, current_file_dir, guard, seen, state) {
        state.note_possible_rejection(
            RejectionCause::Import {
                project: project.into_owned(),
                gate_undecided: true,
                why,
            },
            node.range(),
        );
    }
}

/// The imports of an `<ImportGroup>` at `node` whose gate the walk could not
/// decide and skipped: MSBuild may make each one its own gate does not rule
/// out.
pub(super) fn undecided_import_group(
    node: Node<'_, '_>,
    current_file_dir: &Path,
    state: &mut State<'_>,
) {
    // The pure walker follows no import and reads no file, so it judges none.
    if !state.follow_imports || ruled_out_but_for_opacity(node, current_file_dir, state) {
        return;
    }
    // The group's imports run in order, so a later one may be a duplicate of an
    // earlier one MSBuild would have made. Only an import MSBuild makes
    // whenever it takes the group, one with no condition of its own, makes a
    // later one a duplicate: one under a condition of its own may not be made
    // at all, so it is judged against no earlier import, and what it would
    // import makes no later one a duplicate.
    let mut seen = HashSet::new();
    for child in node.children().filter(|c| c.has_tag_name("Import")) {
        if attribute(child, "Condition").is_none() {
            undecided_import_within(child, current_file_dir, &mut seen, state);
        } else {
            undecided_import_within(child, current_file_dir, &mut HashSet::new(), state);
        }
    }
}

/// An import at `node` the walk took, whose path it could not compute: MSBuild
/// makes it, and may load nothing.
pub(super) fn taken_import_with_undecided_path(
    node: Node<'_, '_>,
    current_file_dir: &Path,
    state: &mut State<'_>,
) {
    let project = attribute(node, "Project").unwrap_or_default();
    let guard = own_file_guard(node, &project);
    let mut seen = HashSet::new();
    if let Some(why) = may_load_nothing(node, &project, current_file_dir, guard, &mut seen, state) {
        state.note_unloadable_import(node, why);
    }
}

/// Which gate of an import, if any, is false whenever MSBuild's `Exists` of
/// its `Project` is ([`own_file_guard`]).
#[derive(Clone, Copy, PartialEq, Eq)]
enum OwnFileGuard {
    /// Neither gate has that `Exists` as a conjunct.
    None,
    /// The `<ImportGroup>` around it has, which gates it as much. MSBuild
    /// evaluates that gate once, before the group's imports run, so what an
    /// earlier one of them writes does not reach it: the walk, reading the
    /// import's `Project` now, asks that `Exists` again only of a path that
    /// reads no property.
    Group,
    /// Its own condition has, evaluated when the import is reached.
    Own,
}

/// [`OwnFileGuard`] of the import at `node` of `project`. An SDK import's path
/// is not the `Exists` argument's, so none is. The argument and `project` are
/// compared as written ([`condition::requires_exists`]).
fn own_file_guard(node: Node<'_, '_>, project: &str) -> OwnFileGuard {
    let is_own_file = |arg: &str| arg == project;
    let requires = |gate: Node<'_, '_>| {
        attribute(gate, "Condition")
            .is_some_and(|condition| condition::requires_exists(&condition, &is_own_file))
    };
    if attribute(node, "Sdk").is_some() {
        OwnFileGuard::None
    } else if requires(node) {
        OwnFileGuard::Own
    } else if node
        .parent_element()
        .is_some_and(|parent| parent.has_tag_name("ImportGroup") && requires(parent))
    {
        OwnFileGuard::Group
    } else {
        OwnFileGuard::None
    }
}

/// Why an import of `project` at `node`, which MSBuild may make, may load no
/// file, or `None` when every file it names loads. `guard`: which of its gates
/// is false whenever MSBuild's `Exists` of `project` is.
fn may_load_nothing(
    node: Node<'_, '_>,
    project: &str,
    current_file_dir: &Path,
    guard: OwnFileGuard,
    seen: &mut HashSet<String>,
    state: &State<'_>,
) -> Option<UnloadableImport> {
    if let Some(sdk) = attribute(node, "Sdk") {
        return sdk_import_may_load_nothing(&sdk, project, seen, state);
    }
    let expansion = expand_silent(&super::import_project_as_expanded(project), state);
    // A guard requiring the file says nothing of a path the walk cannot
    // compute: `Exists` is true of a directory MSBuild cannot import, and of
    // a path an earlier import in the group rewrote after the group's gate
    // ran, and the walk cannot rule either out of text it does not hold.
    if path_undecided(project, state, expansion.had_unsupported) {
        return Some(UnloadableImport::PathUndecided);
    }
    // Its trust is judged just above, name by name.
    let value = expansion.value.ignoring_trust();
    // A `\` a property supplied that MSBuild's Unix path adjustment may keep
    // can name a file the walk does not (`adjustment_settles`), and `Exists`
    // collapses its argument otherwise than the import does, so a gate that
    // requires the file does not guard this one.
    let mut rewrites = None;
    if value.split_list().any(|segment| {
        !super::adjustment_settles(value.as_escaped(), &segment, &mut rewrites, state.observer)
    }) {
        return Some(UnloadableImport::PathUndecided);
    }
    // The gate's `Exists`, asked as the gate's own evaluation asks it
    // ([`condition::exists_of_list`]): false rules the import out; true
    // leaves each entry to be judged below, as with no guard; undecided says
    // nothing of the import.
    // A group's guard is asked again only of a path no write can have
    // changed since the group's gate ran: one that reads no property, or the
    // group's first import, before which none of its imports ran.
    // `prev_siblings` starts at `node` itself.
    let first_in_group = !node
        .prev_siblings()
        .skip(1)
        .any(|s| s.has_tag_name("Import"));
    let asked_again = match guard {
        OwnFileGuard::Own => true,
        OwnFileGuard::Group => {
            first_in_group || properties::property_references(project).next().is_none()
        }
        OwnFileGuard::None => false,
    };
    if asked_again {
        let exists = |path: &str| super::condition_exists(state.observer, path, current_file_dir);
        match condition::exists_of_list(value, &exists) {
            Some(false) => return None,
            Some(true) => {}
            None => return Some(UnloadableImport::PathUndecided),
        }
    }
    if value.as_escaped().trim().is_empty() && !value.as_escaped().contains(';') {
        return Some(UnloadableImport::NoPath);
    }
    value.split_list().find_map(|segment| {
        let relative = segment.unescape().replace('\\', "/");
        // A wildcard MSBuild may expand is not judged: what it matches, and
        // whether each match loads, the walk declines to settle under a gate
        // it could not decide.
        if segment.is_filespec_wildcard() {
            return Some(UnloadableImport::PathUndecided);
        }
        // `GetFullPath` keeps a trailing separator, and a path ending in one
        // names a directory, which MSBuild never imports (MSB4019); the
        // collapse in `load_failure` would drop it.
        if relative.ends_with('/') {
            return Some(UnloadableImport::Failed(ImportFailReason::NotFound));
        }
        let path = current_file_dir.join(relative);
        load_failure(state, &path, seen).map(UnloadableImport::Failed)
    })
}

/// Whether the walk cannot compute `project`: it reads a name not
/// [`certain_but_for_opacity`], or holds an expression the walk leaves as
/// text.
fn path_undecided(project: &str, state: &State<'_>, had_unsupported: bool) -> bool {
    had_unsupported
        || properties::property_references(project)
            .any(|name| !certain_but_for_opacity(state, name))
}

/// [`may_load_nothing`] for an import of `project` from the SDK `sdk`.
fn sdk_import_may_load_nothing(
    sdk: &str,
    project: &str,
    seen: &mut HashSet<String>,
    state: &State<'_>,
) -> Option<UnloadableImport> {
    let resolution = state
        .sdk_resolver
        .and_then(|resolver| resolver(sdk, state.observer).ok())?;
    let expansion = expand_silent(&super::import_project_as_expanded(project), state);
    // A rooted path that keeps a `\` is one the walk does not follow
    // (`follow_import_after_gate`).
    if path_undecided(project, state, expansion.had_unsupported)
        || super::sdk_import_keeps_a_rooted_backslash(
            project,
            expansion.value.ignoring_trust(),
            &resolution,
        )
    {
        return Some(UnloadableImport::PathUndecided);
    }
    // Judged name by name just above.
    let value = expansion.value.ignoring_trust();
    let relative = value.unescape();
    if relative.trim().is_empty() {
        return Some(UnloadableImport::NoPath);
    }
    // The file the walk would name, by the walk's own rules
    // (`follow_import_after_gate`): outside its alphabet, or under a root
    // MSBuild re-parses, it does not say what MSBuild names.
    if !sdk_project_in_alphabet(value.as_escaped(), &relative) {
        return Some(UnloadableImport::PathUndecided);
    }
    let relative = relative.replace('\\', "/");
    if relative.ends_with('/') {
        return Some(UnloadableImport::Failed(ImportFailReason::NotFound));
    }
    let under_root = sdk_project_under_root(project, &relative);
    let roots: Vec<PathBuf> = match resolution {
        // The SDK's own two files sit under its root, which MSBuild may read
        // as another directory.
        SdkResolution::Single(paths)
            if matches!(relative.as_str(), "Sdk.props" | "Sdk.targets")
                && sdk_root_is_reparsed(&paths.root) =>
        {
            return Some(UnloadableImport::PathUndecided);
        }
        SdkResolution::Single(paths) => match relative.as_str() {
            "Sdk.props" => {
                return load_failure(state, &paths.props, seen).map(UnloadableImport::Failed);
            }
            "Sdk.targets" => {
                return load_failure(state, &paths.targets, seen).map(UnloadableImport::Failed);
            }
            _ => vec![paths.root],
        },
        SdkResolution::Roots(roots) => roots,
    };
    roots.iter().find_map(|root| {
        if !sdk_project_written_rooted(project) && sdk_root_is_reparsed(root) {
            return Some(UnloadableImport::PathUndecided);
        }
        match sdk_import_path(root, under_root) {
            Ok(path) => load_failure(state, &path, seen).map(UnloadableImport::Failed),
            Err(e) => Some(UnloadableImport::Failed(ImportFailReason::Io {
                message: e.to_string(),
            })),
        }
    })
}

/// Why the file at `path` does not load as an import, or `None` when it does
/// or MSBuild skips it as a duplicate: it is missing, not a file (a directory,
/// a dangling link), unreadable, or not well-formed XML. The path is collapsed
/// lexically first, as MSBuild collapses an import's.
fn load_failure(
    state: &State<'_>,
    path: &Path,
    seen: &mut HashSet<String>,
) -> Option<ImportFailReason> {
    // `NormalizePath` is `GetFullPath`: a relative path resolves against the
    // working directory before `..` collapses.
    let path = match std::path::absolute(path) {
        Ok(path) => normalise(&path),
        Err(e) => {
            return Some(ImportFailReason::Io {
                message: e.to_string(),
            });
        }
    };
    // MSBuild skips an import of a path it has already imported, by its own
    // identity for one (`import_dedup_key`), without loading it.
    let key = import_dedup_key(&path);
    if state.imports_seen.contains(&key) || seen.contains(&key) {
        return None;
    }
    if observed::kind(state.observer, &path) != Ok(EntryKind::File) {
        return Some(ImportFailReason::NotFound);
    }
    match observed::read_document(state.observer, &path) {
        Ok(Ok(_)) => {
            seen.insert(key);
            None
        }
        Ok(Err(e)) => Some(ImportFailReason::MalformedXml {
            message: e.to_string(),
        }),
        Err(e) => Some(ImportFailReason::Io {
            message: e.to_string(),
        }),
    }
}

/// Why a `Directory.Build.*` import point whose gate the walk could not
/// decide may load nothing: its path is `path` (`None` when it names nothing)
/// and `certain` says whether the walk computes it, but for its opacity.
/// `guarded`: the gate is false whenever MSBuild's `Exists` of the path is.
pub(super) fn may_load_nothing_at(
    state: &State<'_>,
    path: Option<&Path>,
    certain: bool,
    guarded: bool,
) -> Option<UnloadableImport> {
    // As for an ordinary import, a guard says nothing of a path the walk
    // cannot compute (`may_load_nothing`).
    if !certain {
        return Some(UnloadableImport::PathUndecided);
    }
    let Some(path) = path else {
        return (!guarded).then_some(UnloadableImport::NoPath);
    };
    if guarded && observed::link_kind(state.observer, &normalise(path)).is_err() {
        return None;
    }
    load_failure(state, path, &mut HashSet::new()).map(UnloadableImport::Failed)
}

/// Judge the condition of the group at `node` alone, which the walk skips
/// unevaluated though MSBuild evaluates it as `reached` says: a
/// `<PropertyGroup>` whose every write MSBuild discards unevaluated.
pub(super) fn judge_unwalked_gate(
    node: Node<'_, '_>,
    dir: &Path,
    reached: bool,
    state: &mut State<'_>,
) {
    judge_condition(node, dir, reached, state);
}
