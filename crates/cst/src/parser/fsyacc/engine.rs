//! FsYacc's LALR engine (prim-parsing.fs's `interpret`, at the corpus pin)
//! over [`super::tables`]: the same shifts, reductions, pops and discards,
//! the end-of-file countdown included, with no grammar actions run. What the
//! actions report comes from [`super::verdict`], and the one value an action
//! of that table reads, whether a `recover` or `ends_*` child came through
//! `error`, is tracked on the value stack.

use std::collections::HashMap;
use std::sync::OnceLock;

use super::tables::{
    ACTION_TABLE_ELEMENTS, ACTION_TABLE_ROW_OFFSETS, END_OF_INPUT_TAG, GOTOS, IMMEDIATE_ACTIONS,
    NONTERMINALS, PRODUCTION_TO_NON_TERMINAL_TABLE, REDUCTION_SYMBOL_COUNTS,
    SPARSE_GOTO_TABLE_ROW_OFFSETS, TAG_OF_ERROR_TERMINAL, TERMINALS,
};
use super::verdict::{REPORTING, Reports};

/// prim-parsing.fs's `anyMarker`: no immediate action.
const ANY_MARKER: u16 = 0xffff;
const SHIFT: u16 = 0x0000;
const REDUCE: u16 = 0x4000;
const ERROR: u16 = 0x8000;
const ACCEPT: u16 = 0xc000;
const ACTION_MASK: u16 = 0xc000;
/// How many end-of-file tokens the engine supplies after the input for
/// error recovery (prim-parsing.fs's `eofCountDown`).
const EOF_COUNT_DOWN: u32 = 20;
/// A bound on the engine's steps, which FsYacc's loop does not have: a run
/// that reaches it has no verdict ([`StepLimitReached`]).
pub const STEP_LIMIT: usize = 50_000_000;

/// The engine took more steps than it was allowed. FsYacc's loop has no
/// bound, so this says nothing about the source: it is not a rejection, and
/// the run has no verdict.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StepLimitReached;

/// Why [`Engine::interpret`] stopped short of a verdict.
enum Stop {
    /// FsYacc's engine throws here (`failwith`), which FCS reports as a
    /// failed parse.
    Throws(&'static str),
    /// The step limit, which is ours.
    StepLimit,
}

/// A terminal's tag by its name in [`super::tables::TERMINALS`].
pub fn tag(name: &str) -> Option<u16> {
    static TAGS: OnceLock<HashMap<&'static str, u16>> = OnceLock::new();
    TAGS.get_or_init(|| {
        TERMINALS
            .iter()
            .enumerate()
            .map(|(i, &n)| (n, u16::try_from(i).expect("fewer than 65536 terminals")))
            .collect()
    })
    .get(name)
    .copied()
}

/// One step of the engine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    /// The terminal at `input` (`None` for a countdown copy of the end of
    /// the file) shifted into `state`.
    Shift { input: Option<usize>, state: u16 },
    /// `production` reduced; `first` and `last` are the input indices of the
    /// terminals it covers (`None` for an empty or error-only reduction).
    Reduce {
        production: u16,
        first: Option<usize>,
        last: Option<usize>,
    },
    /// FsYacc's `parseError`: a syntax error reported at the lookahead.
    Error { input: Option<usize> },
    /// The `error` terminal shifted into `state`.
    ShiftError { state: u16 },
    /// A state popped while looking for one that shifts `error`.
    Pop { state: u16 },
    /// The lookahead discarded during error suppression.
    Discard { input: Option<usize> },
    /// The action of the production just reduced raised FsYacc's
    /// `RecoverableParseError`: its value is dropped, not pushed.
    Raise,
    /// The start production reduced: the parse is accepted.
    Accept,
}

/// Why the engine calls a source rejected.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Rejection {
    /// A syntax error at the lookahead.
    Error { input: Option<usize> },
    /// A production whose action always reports reduced.
    Reports { production: u16 },
    /// A production whose action reports unless a `recover` or `ends_*`
    /// child came through `error` reduced with that child another way.
    ChildNotError { production: u16 },
    /// FsYacc's engine throws here (`failwith` in prim-parsing.fs: an empty
    /// stack, the end of the file during suppression, a shift past the end
    /// of the input), which FCS reports as a failed parse.
    Failed(&'static str),
}

/// The engine's run over one input.
#[derive(Debug, Clone, Default)]
pub struct Run {
    pub events: Vec<Event>,
    pub rejections: Vec<Rejection>,
    /// The productions reduced whose actions make no claim
    /// ([`Reports::NoClaim`]): each may report, on values the engine does
    /// not compute or inside a function the action returns.
    pub no_claim: Vec<u16>,
    /// The index in [`Self::events`] of the first reduction whose action
    /// may raise instead of returning, on parsed values (in pars.fsy or in a
    /// function it calls). Where it raises, FCS pops to an error state (on
    /// `RecoverableParseError`) or stops its parse (on any other exception),
    /// and the engine does neither, so the events from there on are not
    /// claimed to be FCS's; a rejection still is, as either way FCS's parse
    /// reports an error.
    pub uncertain_from: Option<usize>,
    pub accepted: bool,
}

impl Run {
    /// Whether the engine calls the source rejected.
    pub fn rejected(&self) -> bool {
        !self.rejections.is_empty()
    }
}

/// What a value on the stack is, as far as the actions in
/// [`super::verdict`] read it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Other,
    /// The `error` terminal.
    ErrorToken,
    /// A `recover` or `ends_*` value: whether it came through `error`.
    Recovered(bool),
}

#[derive(Debug, Clone, Copy)]
struct Value {
    kind: Kind,
    first: Option<usize>,
    last: Option<usize>,
}

fn kind_of(action: u16) -> u16 {
    action & ACTION_MASK
}

fn value_of(action: u16) -> u16 {
    action & !ACTION_MASK
}

/// prim-parsing.fs's `AssocTable.Read`: the value of `key` in `row`, or the
/// row's default, by the same binary search.
fn assoc(elements: &[u16], offsets: &[u16], row: usize, key: usize) -> u16 {
    let head = usize::from(offsets[row]);
    let count = usize::from(elements[head * 2]);
    let default = elements[head * 2 + 1];
    let (mut lo, mut hi) = (head + 1, head + 1 + count);
    loop {
        let mid = (lo + hi) / 2;
        if mid == hi {
            return default;
        }
        let x = usize::from(elements[mid * 2]);
        if key == x {
            return elements[mid * 2 + 1];
        } else if key < x {
            hi = mid;
        } else {
            lo = mid + 1;
        }
    }
}

fn action(state: usize, tag: usize) -> u16 {
    assoc(ACTION_TABLE_ELEMENTS, ACTION_TABLE_ROW_OFFSETS, state, tag)
}

fn reports(production: u16) -> Option<Reports> {
    REPORTING
        .binary_search_by_key(&production, |&(p, _)| p)
        .ok()
        .map(|i| REPORTING[i].1)
}

/// Whether `production`'s left-hand side is `recover` or one of the
/// `ends_*` nonterminals built on it, whose value says whether it came
/// through `error`.
fn is_recover_like(production: u16) -> bool {
    let lhs = NONTERMINALS[usize::from(PRODUCTION_TO_NON_TERMINAL_TABLE[usize::from(production)])];
    lhs == "recover" || lhs.starts_with("ends_")
}

fn is_start(production: u16) -> bool {
    NONTERMINALS[usize::from(PRODUCTION_TO_NON_TERMINAL_TABLE[usize::from(production)])]
        .starts_with("_start")
}

struct Engine<'a> {
    input: &'a [u16],
    states: Vec<usize>,
    values: Vec<Value>,
    run: Run,
}

impl Engine<'_> {
    /// Note that the reduction just recorded may raise instead of
    /// returning.
    fn mark_uncertain(&mut self) {
        let at = self.run.events.len() - 1;
        self.run.uncertain_from.get_or_insert(at);
    }

    /// prim-parsing.fs's `popStackUntilErrorShifted`: pop until a state
    /// shifts `error` (and, given `token`, the state after it shifts that
    /// token too), then shift `error`. `Err` where FsYacc throws.
    fn pop_until_error_shifted(&mut self, token: Option<u16>) -> Result<(), Stop> {
        loop {
            let Some(&current) = self.states.last() else {
                return Err(Stop::Throws("parse error"));
            };
            let a = action(current, TAG_OF_ERROR_TERMINAL);
            let shifts = kind_of(a) == SHIFT
                && token.is_none_or(|t| {
                    kind_of(action(usize::from(value_of(a)), usize::from(t))) == SHIFT
                });
            if shifts {
                let next = value_of(a);
                self.values.push(Value {
                    kind: Kind::ErrorToken,
                    first: None,
                    last: None,
                });
                self.states.push(usize::from(next));
                self.run.events.push(Event::ShiftError { state: next });
                return Ok(());
            }
            if self.values.is_empty() {
                return Err(Stop::Throws("parse error"));
            }
            self.values.pop();
            let popped = self.states.pop().expect("a state per value");
            self.run.events.push(Event::Pop {
                state: u16::try_from(popped).expect("a state fits u16"),
            });
        }
    }

    /// prim-parsing.fs's `interpret`, for at most `step_limit` steps.
    fn interpret(&mut self, start_state: usize, step_limit: usize) -> Result<(), Stop> {
        // The lookahead: its tag and its index in the input (`None` for a
        // countdown copy of the end of the file).
        let mut lookahead: Option<(u16, Option<usize>)> = None;
        let mut last_read: Option<u16> = None;
        let mut next = 0;
        let mut eof_count_down = EOF_COUNT_DOWN;
        let mut in_eof_count_down = false;
        let mut suppression = 0u32;
        self.states.push(start_state);
        for _ in 0..step_limit {
            // FsYacc ends its loop on an empty state stack, but no step
            // empties it: a reduction pops one state per value, and popping
            // for `error` throws before the last value goes.
            let state = *self.states.last().expect("a state below every value");
            let immediate = IMMEDIATE_ACTIONS[state];
            let a = if immediate != ANY_MARKER {
                immediate
            } else {
                if lookahead.is_none() {
                    if next >= self.input.len() {
                        // Past the end of the input: supply the last token
                        // read again, `eofCountDown` times.
                        if eof_count_down > 0 {
                            lookahead = last_read.map(|t| (t, None));
                            eof_count_down -= 1;
                            in_eof_count_down = true;
                        }
                    } else {
                        lookahead = Some((self.input[next], Some(next)));
                        last_read = Some(self.input[next]);
                        next += 1;
                    }
                }
                let tag = lookahead.map_or(END_OF_INPUT_TAG, |(t, _)| usize::from(t));
                action(state, tag)
            };
            match kind_of(a) {
                SHIFT => {
                    suppression = suppression.saturating_sub(1);
                    let Some((_, input)) = lookahead.take() else {
                        return Err(Stop::Throws("shift on end of input!"));
                    };
                    self.values.push(Value {
                        kind: Kind::Other,
                        first: input,
                        last: input,
                    });
                    self.states.push(usize::from(value_of(a)));
                    self.run.events.push(Event::Shift {
                        input,
                        state: value_of(a),
                    });
                }
                REDUCE => {
                    let production = value_of(a);
                    let n = usize::from(REDUCTION_SYMBOL_COUNTS[usize::from(production)]);
                    if self.values.len() < n {
                        return Err(Stop::Throws("empty symbol stack"));
                    }
                    let children = self.values.split_off(self.values.len() - n);
                    self.states.truncate(self.states.len() - n);
                    let first = children.iter().find_map(|v| v.first);
                    let last = children.iter().rev().find_map(|v| v.last);
                    self.run.events.push(Event::Reduce {
                        production,
                        first,
                        last,
                    });
                    if is_start(production) {
                        self.run.events.push(Event::Accept);
                        self.run.accepted = true;
                        return Ok(());
                    }
                    match reports(production) {
                        Some(Reports::Always { raises }) => {
                            self.run.rejections.push(Rejection::Reports { production });
                            if raises {
                                // RecoverableParseError: pop to an error
                                // state instead of the goto.
                                self.run.events.push(Event::Raise);
                                self.pop_until_error_shifted(None)?;
                                suppression = 3;
                                continue;
                            }
                        }
                        Some(Reports::UnlessError {
                            child,
                            no_claim,
                            may_raise,
                        }) => {
                            if children[usize::from(child) - 1].kind != Kind::Recovered(true) {
                                self.run
                                    .rejections
                                    .push(Rejection::ChildNotError { production });
                            }
                            if no_claim {
                                self.run.no_claim.push(production);
                            }
                            if may_raise {
                                self.mark_uncertain();
                            }
                        }
                        Some(Reports::NoClaim { may_raise }) => {
                            self.run.no_claim.push(production);
                            if may_raise {
                                self.mark_uncertain();
                            }
                        }
                        None => {}
                    }
                    let kind = if is_recover_like(production) {
                        Kind::Recovered(matches!(
                            children.as_slice(),
                            [Value {
                                kind: Kind::ErrorToken | Kind::Recovered(true),
                                ..
                            }]
                        ))
                    } else {
                        Kind::Other
                    };
                    self.values.push(Value { kind, first, last });
                    let top = *self.states.last().expect("a state below every value");
                    let lhs =
                        usize::from(PRODUCTION_TO_NON_TERMINAL_TABLE[usize::from(production)]);
                    self.states.push(usize::from(assoc(
                        GOTOS,
                        SPARSE_GOTO_TABLE_ROW_OFFSETS,
                        lhs,
                        top,
                    )));
                }
                ERROR => {
                    if suppression > 0 {
                        if in_eof_count_down && eof_count_down < 10 {
                            self.pop_until_error_shifted(lookahead.map(|(t, _)| t))?;
                        }
                        let Some((_, input)) = lookahead.take() else {
                            return Err(Stop::Throws("parse error: unexpected end of file"));
                        };
                        self.run.events.push(Event::Discard { input });
                        suppression = 3;
                    } else {
                        let input = lookahead.and_then(|(_, i)| i);
                        self.run.events.push(Event::Error { input });
                        self.run.rejections.push(Rejection::Error { input });
                        self.pop_until_error_shifted(None)?;
                        suppression = 3;
                    }
                }
                ACCEPT => {
                    self.run.events.push(Event::Accept);
                    self.run.accepted = true;
                    return Ok(());
                }
                _ => unreachable!("an action's kind is one of four"),
            }
        }
        Err(Stop::StepLimit)
    }
}

/// Run the engine over `input` (terminal tags, ending with `EOF`) from
/// `start_state`, for at most `step_limit` steps ([`STEP_LIMIT`] unless a
/// test asks for fewer).
pub fn run(input: &[u16], start_state: usize, step_limit: usize) -> Result<Run, StepLimitReached> {
    let mut engine = Engine {
        input,
        states: Vec::new(),
        values: Vec::new(),
        run: Run::default(),
    };
    match engine.interpret(start_state, step_limit) {
        Ok(()) => {}
        Err(Stop::Throws(why)) => engine.run.rejections.push(Rejection::Failed(why)),
        Err(Stop::StepLimit) => return Err(StepLimitReached),
    }
    Ok(engine.run)
}
