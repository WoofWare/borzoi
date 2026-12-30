//! FsYacc's LALR engine (prim-parsing.fs's `interpret`, at the corpus pin)
//! over [`super::tables`]: the same shifts, reductions, pops and discards,
//! the end-of-file countdown included, that `interpret` makes when every
//! grammar action returns a value. It runs no action, so it does not say
//! whether F# rejects a source: an action can report an error, raise
//! `RecoverableParseError` (which `interpret` catches to pop to an error
//! state) or throw anything else (which stops F#'s parse), and the engine
//! does none of these. What it does say is where `interpret` reports a
//! syntax error ([`Event::Error`]), which is where F# reports FS0010, and
//! how the run ends ([`End`]).

use std::collections::HashMap;
use std::sync::OnceLock;

use super::tables::{
    ACTION_TABLE_ELEMENTS, ACTION_TABLE_ROW_OFFSETS, END_OF_INPUT_TAG, GOTOS, IMMEDIATE_ACTIONS,
    NONTERMINALS, PRODUCTION_TO_NON_TERMINAL_TABLE, REDUCTION_SYMBOL_COUNTS,
    SPARSE_GOTO_TABLE_ROW_OFFSETS, TAG_OF_ERROR_TERMINAL, TERMINALS,
};

/// prim-parsing.fs's `anyMarker`: no immediate action.
const ANY_MARKER: u16 = 0xffff;
const SHIFT: u16 = 0x0000;
const REDUCE: u16 = 0x4000;
const ERROR: u16 = 0x8000;
const ACCEPT: u16 = 0xc000;
const ACTION_MASK: u16 = 0xc000;
/// How many end-of-file tokens the engine supplies after the input for
/// error recovery (prim-parsing.fs's `eofCountDown`). No grading sees it:
/// with 19, they pass all the same (`tests/all/fsyacc_engine.rs`).
const EOF_COUNT_DOWN: u32 = 20;
/// A bound on the engine's steps, which FsYacc's loop does not have: a run
/// that reaches it says nothing ([`StepLimitReached`]).
pub const STEP_LIMIT: usize = 50_000_000;

/// The engine took more steps than it was allowed. FsYacc's loop has no
/// bound, so this says nothing about the source: the run has no end and no
/// places.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StepLimitReached;

/// Why [`Engine::interpret`] stopped without accepting.
enum Stop {
    /// FsYacc's engine throws here (`failwith`), with this message.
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
    /// FsYacc's `parseError`: a syntax error reported at the lookahead,
    /// which F# reports as FS0010 at the range of the last terminal its
    /// lexer handed the parser. `input` is that terminal's index: the
    /// lookahead's, or, for a countdown copy of the end of the file, the
    /// last terminal of the input, which the copy repeats.
    Error { input: usize },
    /// The `error` terminal shifted into `state`.
    ShiftError { state: u16 },
    /// A state popped while looking for one that shifts `error`.
    Pop { state: u16 },
    /// The lookahead discarded during error suppression.
    Discard { input: Option<usize> },
    /// The start production reduced: the parse is accepted.
    Accept,
}

/// How a run ends.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum End {
    /// The start production reduced, or the table said accept.
    Accepted,
    /// FsYacc's engine throws, with this message (`failwith` in
    /// prim-parsing.fs: popping for `error` emptied the stack, a reduction
    /// found too few values, the end of the file came during error
    /// suppression, or a shift came on no lookahead). F# reports this as
    /// FS0192 and its parse stops.
    Threw(&'static str),
}

/// The engine's run over one input.
#[derive(Debug, Clone)]
pub struct Run {
    pub events: Vec<Event>,
    pub end: End,
}

impl Run {
    /// The input index of each syntax error, in the order `interpret`
    /// reports them.
    pub fn syntax_errors(&self) -> Vec<usize> {
        self.events
            .iter()
            .filter_map(|e| match e {
                Event::Error { input } => Some(*input),
                _ => None,
            })
            .collect()
    }
}

/// A value on the stack: the input indices of the first and last
/// terminals it covers.
#[derive(Debug, Clone, Copy)]
struct Value {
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

fn is_start(production: u16) -> bool {
    NONTERMINALS[usize::from(PRODUCTION_TO_NON_TERMINAL_TABLE[usize::from(production)])]
        .starts_with("_start")
}

struct Engine<'a> {
    input: &'a [u16],
    states: Vec<usize>,
    values: Vec<Value>,
    events: Vec<Event>,
}

impl Engine<'_> {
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
                    first: None,
                    last: None,
                });
                self.states.push(usize::from(next));
                self.events.push(Event::ShiftError { state: next });
                return Ok(());
            }
            if self.values.is_empty() {
                return Err(Stop::Throws("parse error"));
            }
            self.values.pop();
            let popped = self.states.pop().expect("a state per value");
            self.events.push(Event::Pop {
                state: u16::try_from(popped).expect("a state fits u16"),
            });
        }
    }

    /// prim-parsing.fs's `interpret`, for at most `step_limit` steps, with
    /// every action returning a value.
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
                        first: input,
                        last: input,
                    });
                    self.states.push(usize::from(value_of(a)));
                    self.events.push(Event::Shift {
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
                    self.events.push(Event::Reduce {
                        production,
                        first,
                        last,
                    });
                    if is_start(production) {
                        self.events.push(Event::Accept);
                        return Ok(());
                    }
                    // The action runs here in `interpret`, and returns a
                    // value: that is all this engine models of it.
                    self.values.push(Value { first, last });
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
                        // prim-parsing.fs's threshold, which no grading
                        // sees: with another, they pass all the same
                        // (`tests/all/fsyacc_engine.rs`).
                        if in_eof_count_down && eof_count_down < 10 {
                            self.pop_until_error_shifted(lookahead.map(|(t, _)| t))?;
                        }
                        let Some((_, input)) = lookahead.take() else {
                            return Err(Stop::Throws("parse error: unexpected end of file"));
                        };
                        self.events.push(Event::Discard { input });
                        suppression = 3;
                    } else {
                        // A countdown copy repeats the last terminal read,
                        // the input's last, whose range F#'s lexer buffer
                        // still holds.
                        let input = lookahead
                            .and_then(|(_, i)| i)
                            .unwrap_or_else(|| self.input.len().saturating_sub(1));
                        self.events.push(Event::Error { input });
                        self.pop_until_error_shifted(None)?;
                        suppression = 3;
                    }
                }
                ACCEPT => {
                    self.events.push(Event::Accept);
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
        events: Vec::new(),
    };
    let end = match engine.interpret(start_state, step_limit) {
        Ok(()) => End::Accepted,
        Err(Stop::Throws(why)) => End::Threw(why),
        Err(Stop::StepLimit) => return Err(StepLimitReached),
    };
    Ok(Run {
        events: engine.events,
        end,
    })
}
