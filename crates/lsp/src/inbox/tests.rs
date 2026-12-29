//! The protocol between the input thread and the loop, over every
//! interleaving.
//!
//! The input thread's actions are those [`handover`] describes for each
//! notification, which [`InboxSender::send`] performs, in order. The loop's are
//! [`Inbox::begin_step_interleaved`] (what was published, then each waiting
//! message), one notification applied per step, as the plan applies them,
//! and, once no notification is waiting, a request's run: two checkpoints,
//! then the one after the handler, then its answer. A run stopped at a
//! checkpoint is run again in a later step, and a cancellation of the request
//! applied before it runs refuses it. The input thread may act at any point
//! between two of the loop's actions; the explorer below tries every way of
//! spreading its actions over those points.

use std::cell::RefCell;
use std::collections::VecDeque;

use lsp_server::{Message, Notification, RequestId};

use super::*;

/// Checkpoints a run passes before the one after its handler.
const CHECKPOINTS: usize = 2;

/// The id of the request the loop runs.
const RUNNING: &str = "running";

/// What a notification of the schedule is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    /// A text sync: the loop applies it, so a run stops for it.
    Sync,
    /// A notification the server ignores.
    Ignored,
    /// A cancellation of the running request.
    CancelRunning,
    /// A cancellation of another request.
    CancelOther,
}

impl Kind {
    const ALL: [Kind; 4] = [
        Kind::Sync,
        Kind::Ignored,
        Kind::CancelRunning,
        Kind::CancelOther,
    ];

    fn message(self, i: usize) -> Message {
        let (method, params) = match self {
            Kind::Sync => (
                "textDocument/didChange",
                serde_json::json!({
                    "textDocument": { "uri": format!("file:///n{i}.fs"), "version": 1 },
                    "contentChanges": [{ "text": "" }],
                }),
            ),
            // `n` tells notifications of one kind apart; nothing reads it.
            Kind::Ignored => ("$/borzoi-test/ignored", serde_json::json!({ "n": i })),
            Kind::CancelRunning => (
                "$/cancelRequest",
                serde_json::json!({ "id": RUNNING, "n": i }),
            ),
            Kind::CancelOther => (
                "$/cancelRequest",
                serde_json::json!({ "id": format!("other{i}"), "n": i }),
            ),
        };
        Message::Notification(Notification {
            method: method.to_string(),
            params,
        })
    }

    /// Whether the run must stop for it.
    fn stops_the_run(self) -> bool {
        matches!(self, Kind::Sync | Kind::CancelRunning)
    }
}

/// The input thread's actions for `kinds`, as [`handover`] describes them,
/// each with the notification it belongs to.
struct Input {
    sender: InboxSender,
    actions: VecDeque<(usize, Handover)>,
    /// For each notification, whether its last action is done: it is in the
    /// channel and published wherever it is published.
    published: Vec<bool>,
}

impl Input {
    fn new(sender: InboxSender, kinds: &[Kind]) -> Input {
        let actions = kinds
            .iter()
            .enumerate()
            .flat_map(|(i, kind)| {
                handover(kind.message(i))
                    .into_iter()
                    .map(move |action| (i, action))
            })
            .collect();
        Input {
            sender,
            actions,
            published: vec![false; kinds.len()],
        }
    }

    fn remaining(&self) -> usize {
        self.actions.len()
    }

    fn act(&mut self) {
        let (i, action) = self.actions.pop_front().expect("an action remains");
        if self.actions.front().is_none_or(|(next, _)| *next != i) {
            self.published[i] = true;
        }
        self.sender.perform(action).expect("the inbox is alive");
    }
}

/// Replays a prefix of choices and extends it with zeros, recording how many
/// choices each point had, so that every schedule is visited once.
struct Explorer {
    choices: Vec<usize>,
    options: Vec<usize>,
    at: usize,
}

impl Explorer {
    fn new() -> Explorer {
        Explorer {
            choices: Vec::new(),
            options: Vec::new(),
            at: 0,
        }
    }

    fn choose(&mut self, options: usize) -> usize {
        if self.at == self.choices.len() {
            self.choices.push(0);
            self.options.push(options);
        }
        let choice = self.choices[self.at];
        assert!(
            choice < options,
            "a replayed schedule offers the same choices"
        );
        self.options[self.at] = options;
        self.at += 1;
        choice
    }

    /// Move to the next schedule; `false` once every one has been visited.
    fn advance(&mut self) -> bool {
        self.choices.truncate(self.at);
        self.options.truncate(self.at);
        while let Some(last) = self.choices.pop() {
            let options = self.options.pop().expect("aligned");
            if last + 1 < options {
                self.choices.push(last + 1);
                self.options.push(options);
                self.at = 0;
                return true;
            }
        }
        false
    }
}

struct World {
    input: Input,
    explorer: Explorer,
}

impl World {
    /// A point between two of the loop's actions: the input thread performs
    /// as many of its remaining actions as the schedule says.
    fn point(&mut self) {
        let remaining = self.input.remaining();
        let acts = self.explorer.choose(remaining + 1);
        for _ in 0..acts {
            self.input.act();
        }
    }
}

/// The request's answer.
#[derive(Debug, PartialEq, Eq)]
enum Answer {
    /// A run's result: the notifications applied before the run that
    /// produced it began, and those published before its last checkpoint.
    Ran {
        applied: Vec<usize>,
        published: Vec<usize>,
    },
    /// Refused for a cancellation applied before it ran.
    Cancelled,
}

/// What one schedule did.
struct Outcome {
    /// The notifications applied, in order.
    applied: Vec<usize>,
    answers: Vec<Answer>,
    /// How many runs stopped at a checkpoint.
    stops: usize,
}

fn published(world: &RefCell<World>) -> Vec<usize> {
    let world = world.borrow();
    (0..world.input.published.len())
        .filter(|&i| world.input.published[i])
        .collect()
}

fn run_schedule(world: &RefCell<World>, inbox: &Inbox, kinds: &[Kind]) -> Outcome {
    let index_of = |notification: &Notification| {
        (0..kinds.len())
            .find(|&i| {
                let Message::Notification(n) = kinds[i].message(i) else {
                    unreachable!()
                };
                n.method == notification.method && n.params == notification.params
            })
            .expect("a notification of the schedule")
    };
    let mut applied = Vec::new();
    let mut waiting: VecDeque<Message> = VecDeque::new();
    let mut answers = Vec::new();
    let mut stops = 0;
    let mut cancelled = false;
    loop {
        // What the step's read will see: nothing acts between this and the
        // read, which comes before the first `between`.
        let read = published(world);
        let (watch, messages) =
            inbox.begin_step_interleaved(usize::MAX, || world.borrow_mut().point());
        waiting.extend(messages);
        if let Some(message) = waiting.pop_front() {
            let Message::Notification(notification) = message else {
                unreachable!("only notifications are sent")
            };
            let i = index_of(&notification);
            cancelled |= kinds[i] == Kind::CancelRunning;
            applied.push(i);
            world.borrow_mut().point();
            continue;
        }
        if cancelled {
            answers.push(Answer::Cancelled);
            break;
        }
        let watch = watch.for_requests([RequestId::from(RUNNING.to_string())]);
        let before = applied.clone();
        let mut superseded = false;
        for _ in 0..=CHECKPOINTS {
            world.borrow_mut().point();
            if watch.check().is_err() {
                superseded = true;
                break;
            }
        }
        if superseded {
            let now = published(world);
            assert!(
                now.iter()
                    .any(|i| !read.contains(i) && kinds[*i].stops_the_run()),
                "a run stopped with no notification that stops it published since its step \
                 read (published then {read:?}, now {now:?}; schedule {:?})",
                world.borrow().explorer.choices
            );
            stops += 1;
            continue;
        }
        answers.push(Answer::Ran {
            applied: before,
            published: published(world),
        });
        break;
    }
    // The input thread finishes; the loop applies what is left.
    {
        let mut world = world.borrow_mut();
        while world.input.remaining() > 0 {
            world.input.act();
        }
    }
    while let Ok(message) = inbox.try_recv() {
        waiting.push_back(message);
    }
    for message in waiting {
        let Message::Notification(notification) = message else {
            unreachable!()
        };
        applied.push(index_of(&notification));
    }
    Outcome {
        applied,
        answers,
        stops,
    }
}

/// Every schedule for the notifications `kinds` against one request: the
/// request is answered once, every notification is applied once, in order,
/// and a run stops only for a notification that stops it, published since
/// its step read ([`run_schedule`]). An answer a run gave was computed after
/// every text sync published before its last checkpoint, and with no
/// cancellation of the request published by then; a refusal follows a
/// cancellation of it. Returns how many schedules there were, and how many
/// of them stopped a run.
fn explore(kinds: &[Kind]) -> (usize, usize) {
    let mut explorer = Explorer::new();
    let mut schedules = 0;
    let mut stopped = 0;
    loop {
        let (sender, inbox) = channel(16);
        let world = RefCell::new(World {
            input: Input::new(sender, kinds),
            explorer,
        });
        let outcome = run_schedule(&world, &inbox, kinds);
        let mut world = world.into_inner();
        let schedule = &world.explorer.choices;
        schedules += 1;
        let expected: Vec<usize> = (0..kinds.len()).collect();
        assert_eq!(
            outcome.applied, expected,
            "{kinds:?}: every notification is applied once, in order (schedule {schedule:?})",
        );
        assert_eq!(
            outcome.answers.len(),
            1,
            "{kinds:?}: the request is answered once (schedule {schedule:?})",
        );
        match &outcome.answers[0] {
            Answer::Ran { applied, published } => {
                for &i in published {
                    match kinds[i] {
                        Kind::Sync => assert!(
                            applied.contains(&i),
                            "{kinds:?}: the answer was computed without {i}, published before \
                             its last checkpoint (applied before the run: {applied:?}; \
                             schedule {schedule:?})",
                        ),
                        Kind::CancelRunning => panic!(
                            "{kinds:?}: answered, though its cancellation {i} was published \
                             before its last checkpoint (schedule {schedule:?})"
                        ),
                        Kind::Ignored | Kind::CancelOther => {}
                    }
                }
            }
            Answer::Cancelled => assert!(
                kinds.contains(&Kind::CancelRunning),
                "{kinds:?}: refused with no cancellation (schedule {schedule:?})"
            ),
        }
        if outcome.stops > 0 {
            stopped += 1;
        }
        if !world.explorer.advance() {
            break;
        }
        explorer = std::mem::replace(&mut world.explorer, Explorer::new());
    }
    (schedules, stopped)
}

/// Every sequence of up to two notifications of every kind, and some of
/// three, each against one request over every interleaving: see [`explore`].
/// Its non-vacuity: where a notification that stops the run is among them,
/// some schedules stop it and some do not; where none is, none does.
#[test]
fn every_interleaving_answers_after_every_counted_notification() {
    let mut sequences: Vec<Vec<Kind>> = vec![vec![]];
    for a in Kind::ALL {
        sequences.push(vec![a]);
        for b in Kind::ALL {
            sequences.push(vec![a, b]);
        }
    }
    sequences.extend([
        vec![Kind::Sync, Kind::Sync, Kind::Sync],
        vec![Kind::Ignored, Kind::Sync, Kind::CancelRunning],
        vec![Kind::CancelOther, Kind::CancelRunning, Kind::Ignored],
        vec![Kind::CancelOther, Kind::Ignored, Kind::CancelOther],
    ]);
    for kinds in sequences {
        let (schedules, stopped) = explore(&kinds);
        assert!(schedules >= 1);
        if kinds.iter().any(|kind| kind.stops_the_run()) {
            assert!(
                stopped > 0 && stopped < schedules,
                "{kinds:?}: {stopped} of {schedules} schedules stopped a run"
            );
        } else {
            assert_eq!(stopped, 0, "{kinds:?}: a run stopped for nothing");
        }
    }
}

/// A run examines each cancellation once: a checkpoint leaves the watch past
/// every one that is of no request it answers, and at the first that is, so
/// that every later checkpoint stops for it too. A watch made for other
/// requests starts again from what the step read.
#[test]
fn a_checkpoint_reads_on_from_the_last_cancellation_examined() {
    let (sender, inbox) = channel(16);
    let (step, _) = inbox.begin_step(16);
    let watch = step.for_requests([RequestId::from(RUNNING.to_owned())]);
    for sent in 1..=3 {
        sender.send(Kind::CancelOther.message(sent)).unwrap();
        assert_eq!(watch.check(), Ok(()));
        assert_eq!(watch.examined.get(), sent as u64);
        assert_eq!(watch.check(), Ok(()));
        assert_eq!(watch.examined.get(), sent as u64);
    }
    sender.send(Kind::CancelRunning.message(4)).unwrap();
    sender.send(Kind::CancelOther.message(5)).unwrap();
    for _ in 0..2 {
        assert_eq!(watch.check(), Err(Superseded));
        assert_eq!(watch.examined.get(), 3);
    }

    assert_eq!(step.check(), Ok(()));
    assert_eq!(step.examined.get(), 5);
    let same = step.for_requests([RequestId::from(RUNNING.to_owned())]);
    assert_eq!(same.check(), Err(Superseded));
}

/// A watch that nothing can stop holds through any number of notifications.
#[test]
fn an_unwatched_computation_is_never_stopped() {
    let (sender, inbox) = channel(4);
    let watch = Watch::unwatched();
    sender.send(Kind::Sync.message(0)).unwrap();
    assert_eq!(watch.check(), Ok(()));
    drop(inbox);
}

/// A buffered inbox admits exactly its capacity before the loop takes a message.
#[test]
fn a_buffered_inbox_holds_exactly_its_capacity() {
    let (sender, inbox) = channel(2);
    assert_eq!(inbox.messages.capacity(), Some(2));
    sender.send(Kind::Sync.message(0)).unwrap();
    sender.send(Kind::Sync.message(1)).unwrap();
    let Err(crossbeam_channel::TrySendError::Full(third)) =
        sender.messages.try_send(Kind::Sync.message(2))
    else {
        panic!("a full inbox must refuse the third notification");
    };
    let (watch, messages) = inbox.begin_step(1);
    assert_eq!(messages.len(), 1);
    assert_eq!(watch.stops, 2);
    sender.send(third).unwrap();
    assert_eq!(watch.check(), Err(Superseded));
    let (watch, messages) = inbox.begin_step(usize::MAX);
    assert_eq!(messages.len(), 2);
    assert_eq!(watch.stops, 3);
    assert_eq!(watch.check(), Ok(()));
}

/// At capacity zero a successful try_recv can only take a message from a
/// waiting sender. Neither watching readiness nor begin_step's try_recv
/// offers a waiting receiver that a nonblocking send could hand it to.
#[test]
fn a_full_inbox_holds_the_sender_back() {
    let (sender, inbox) = channel(0);
    assert_eq!(inbox.messages.capacity(), Some(0));
    let thread = std::thread::spawn(move || sender.send(Kind::Sync.message(0)));
    let mut ready = crossbeam_channel::Select::new();
    ready.recv(&inbox.messages);
    let (watch, messages) = loop {
        // Readiness can be spurious. If the sender exits without a message,
        // disconnection also wakes us and the join exposes its result.
        ready.ready();
        let (watch, messages) = inbox.begin_step(1);
        if !messages.is_empty() || thread.is_finished() {
            break (watch, messages);
        }
    };
    thread.join().unwrap().expect("the send must wait for room");
    assert_eq!(messages.len(), 1);
    assert_eq!(watch.stops, 0, "the waiting send was already counted");
    assert_eq!(watch.check(), Err(Superseded));
    assert_eq!(inbox.published.stops.load(Ordering::Acquire), 1);
}
