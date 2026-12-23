//! The dispatch loop's input, and the facts the thread that reads it shares
//! with the loop: how many notifications that stop a run it has handed over,
//! and which requests it has been asked to cancel
//! (`docs/incremental-lsp-plan.md`, Stage 9).
//!
//! The loop ([`crate::server::run_with_fetcher`]) owns every piece of the
//! server's state, and only it reads or writes any of it. What it does not
//! own is the transport. A thread of its own ([`forward`]) takes each message
//! from the transport the moment it is decoded and hands it over through an
//! [`InboxSender`]: into a bounded channel, then, for a notification that
//! stops a run (`crate::batch::Arrival`), one more on a shared counter,
//! and for a `$/cancelRequest`, its id onto a shared log. The channel, the
//! counter and the log are the only state two threads share.
//!
//! A request that runs watches them ([`Watch`]): the loop reads the counter
//! and the log's length before it reads the waiting messages for the step
//! that runs the request ([`Inbox::begin_step`]), and at each checkpoint the
//! request compares them with the values read. A notification counted since
//! is one the loop had not planned with when the run began, so the run stops
//! there ([`Superseded`]) and the loop plans again with it. So does a
//! cancellation logged since of the request or of one its run answers too
//! ([`Watch::for_requests`]); the log is read only when its length moved.
//!
//! **Why the order matters.** The sender counts or logs a notification only
//! after it is in the channel, and the loop reads the counter and the log's
//! length before it reads the channel. So a notification published before
//! the loop's read is in the channel when the loop reads it, and is planned
//! before the run begins; one published after the read moves what the run
//! watches. A sender that published first could let the loop read a count
//! that includes a notification still on its way into the channel, and run a
//! request that never sees it with no checkpoint to notice. A loop that read
//! the channel before the counter could miss a notification that landed
//! between the two reads.
//! `tests::every_interleaving_answers_after_every_counted_notification`
//! holds both orders to that, over every interleaving.
//!
//! A notification whose method the server ignores, and a cancellation whose
//! parameters do not parse, are handed over and published nowhere, so they
//! stop no run. A cancellation of a request the run does not answer is
//! logged like any other, but matches no id the run watches for, so it stops
//! nothing either: one of a request still waiting is planned when the run
//! ends, as is one of a `workspace/diagnostic` sweep in flight.

use std::cell::Cell;
use std::collections::{HashSet, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use crossbeam_channel::{Receiver, RecvError, SendError, Sender, TryRecvError};
use lsp_server::{Message, RequestId};

use crate::batch::{Arrival, arrival};

/// The name of the `tracing` event [`Watch::check`] emits at every checkpoint,
/// before it reads the counter. Tests send a notification from a subscriber
/// on it, which makes the running request stop at that very checkpoint.
pub const CHECKPOINT_EVENT: &str = "inbox.checkpoint";

/// The name of the `tracing` event the loop emits when a request's run stops
/// at a checkpoint, with the request's `method`.
pub const STOPPED_EVENT: &str = "inbox.stopped";

/// The name of the `tracing` event the loop emits each time it has nothing
/// left to do and waits for a message: everything it owed the client for
/// the messages it had has been sent. Its `received` field is how many
/// messages the loop has taken from its inbox since it started, so a test
/// that knows how many it handed over can wait for the idle that follows
/// them all, and compare what a client shows once the server is idle.
pub const IDLE_EVENT: &str = "inbox.idle";

/// The name of the `tracing` event the loop emits when a
/// `workspace/diagnostic` sweep's last step has produced its report, before
/// the report is sent. Tests change files on it, after every file the sweep
/// diagnosed and before the report reaches the client.
pub const SWEEP_REPORT_EVENT: &str = "inbox.sweep_report";

/// A running request stopped at a checkpoint: a notification that stops a
/// run, or a cancellation of a request the run answers, was handed to the
/// loop after the loop read what the run watches. Whatever the run computed
/// and cached stands; its answer is not sent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Superseded;

/// What the input thread publishes to the loop, besides the messages.
struct Published {
    /// Notifications handed over that stop a run ([`Arrival::Stops`]).
    stops: AtomicU64,
    /// The length of [`Self::cancelled`], ever: moved under its lock, so a
    /// reader holding the lock sees every entry it counts.
    cancellations: AtomicU64,
    cancelled: Mutex<CancelLog>,
}

/// The ids of the cancellations handed over, from the `first`th on: the
/// loop forgets those before the length it read for the current step, as
/// no live [`Watch`] reads them.
#[derive(Default)]
struct CancelLog {
    first: u64,
    ids: VecDeque<RequestId>,
}

impl Published {
    fn new() -> Published {
        Published {
            stops: AtomicU64::new(0),
            cancellations: AtomicU64::new(0),
            cancelled: Mutex::new(CancelLog::default()),
        }
    }

    fn log(&self) -> std::sync::MutexGuard<'_, CancelLog> {
        self.cancelled.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// The loop's side of the input: the channel the messages arrive on, and what
/// the input thread publishes.
pub struct Inbox {
    messages: Receiver<Message>,
    published: Arc<Published>,
}

/// The input thread's side: hands a message to the loop, then publishes what
/// a running request must see of it.
#[derive(Clone)]
pub struct InboxSender {
    messages: Sender<Message>,
    published: Arc<Published>,
}

/// A connected pair whose channel holds at most `capacity` messages; a
/// sender ahead of that waits.
pub fn channel(capacity: usize) -> (InboxSender, Inbox) {
    let (sender, receiver) = crossbeam_channel::bounded(capacity);
    let published = Arc::new(Published::new());
    (
        InboxSender {
            messages: sender,
            published: Arc::clone(&published),
        },
        Inbox {
            messages: receiver,
            published,
        },
    )
}

/// The loop's input from `transport`: a thread of its own takes each message
/// from it as soon as it arrives and hands it over through a channel of
/// `capacity` ([`InboxSender::send`]). The thread ends when the transport
/// ends or the loop drops the [`Inbox`].
///
/// `lsp-server`'s stdio transport hands each message over a rendezvous
/// channel and decodes the next only once the last was taken. Read directly,
/// a burst the client has sent would sit in stdin while the loop handled its
/// first message, and the loop would find nothing waiting to plan with it
/// ([`crate::batch`]); and a notification sent while a request runs would not
/// be counted until the request finished, so the request could not stop for
/// it.
pub fn forward(transport: Receiver<Message>, capacity: usize) -> Inbox {
    let (sender, inbox) = channel(capacity);
    std::thread::Builder::new()
        .name("borzoi-input".to_string())
        .spawn(move || {
            for message in transport {
                if sender.send(message).is_err() {
                    break;
                }
            }
        })
        .expect("spawn the input thread");
    inbox
}

/// One action of handing a message over ([`handover`]).
#[derive(Debug)]
enum Handover {
    /// Into the channel, waiting while it is full.
    Push(Message),
    /// One more on the counter of notifications that stop a run. `Release`,
    /// so a loop that reads the new count also sees the message in the
    /// channel.
    Count,
    /// The id onto the cancellation log, and the log's length moved, under
    /// the log's lock (`Release` too).
    Cancel(RequestId),
}

/// The actions that hand `message` over, in order: into the channel, then
/// published as its [`Arrival`] says. A description, so that the
/// interleaving test schedules the very actions [`InboxSender::send`]
/// performs.
fn handover(message: Message) -> Vec<Handover> {
    let published = match &message {
        Message::Notification(notification) => match arrival(notification) {
            Arrival::Stops => Some(Handover::Count),
            Arrival::Cancels(id) => Some(Handover::Cancel(id)),
            Arrival::Nothing => None,
        },
        Message::Request(_) | Message::Response(_) => None,
    };
    std::iter::once(Handover::Push(message))
        .chain(published)
        .collect()
}

impl InboxSender {
    /// Hand `message` to the loop: into the channel, waiting while it is
    /// full, and then published as `handover` says. Errs only when the loop
    /// has dropped its [`Inbox`].
    pub fn send(&self, message: Message) -> Result<(), SendError<Message>> {
        for action in handover(message) {
            self.perform(action)?;
        }
        Ok(())
    }

    fn perform(&self, action: Handover) -> Result<(), SendError<Message>> {
        match action {
            Handover::Push(message) => self.messages.send(message),
            Handover::Count => {
                self.published.stops.fetch_add(1, Ordering::Release);
                Ok(())
            }
            Handover::Cancel(id) => {
                let mut log = self.published.log();
                log.ids.push_back(id);
                self.published.cancellations.fetch_add(1, Ordering::Release);
                Ok(())
            }
        }
    }
}

impl Inbox {
    /// Read what the input thread published, then every message waiting, up
    /// to `room` of them: the start of a step. The [`Watch`] holds the values
    /// read, so a request the step runs stops for any notification not among
    /// `messages` or planned before them that stops a run, or that cancels a
    /// request it answers ([`Watch::for_requests`]).
    pub fn begin_step(&self, room: usize) -> (Watch, Vec<Message>) {
        self.begin_step_interleaved(room, || {})
    }

    /// [`Self::begin_step`], calling `between` after reading what was
    /// published and after each attempt to take a message: the points where
    /// the input thread can act while the loop begins a step. The exhaustive
    /// interleaving test acts there; the loop passes nothing.
    fn begin_step_interleaved(
        &self,
        room: usize,
        mut between: impl FnMut(),
    ) -> (Watch, Vec<Message>) {
        let stops = self.published.stops.load(Ordering::Acquire);
        let cancellations = self.published.cancellations.load(Ordering::Acquire);
        let watch = Watch {
            published: Some(Arc::clone(&self.published)),
            stops,
            cancellations,
            examined: Cell::new(cancellations),
            requests: HashSet::new(),
        };
        {
            // The previous step's watch is gone, and this one reads from
            // its own length on.
            let mut log = self.published.log();
            while log.first < watch.cancellations {
                log.ids.pop_front();
                log.first += 1;
            }
        }
        between();
        let mut messages = Vec::new();
        while messages.len() < room {
            let taken = self.messages.try_recv();
            between();
            match taken {
                Ok(message) => messages.push(message),
                Err(TryRecvError::Empty | TryRecvError::Disconnected) => break,
            }
        }
        (watch, messages)
    }

    /// Wait for the next message. Errs when the input has ended.
    pub fn recv(&self) -> Result<Message, RecvError> {
        self.messages.recv()
    }

    /// The next message if one is waiting.
    pub fn try_recv(&self) -> Result<Message, TryRecvError> {
        self.messages.try_recv()
    }
}

/// What a running request compares at its checkpoints: what the input thread
/// had published when the loop read the messages its run was planned with,
/// and the requests the run answers.
#[derive(Clone, Debug)]
pub struct Watch {
    /// `None` for a computation no notification can stop ([`Self::unwatched`]).
    published: Option<Arc<Published>>,
    stops: u64,
    cancellations: u64,
    /// The cancellations before this one are examined, and none of them is
    /// of a request in [`Self::requests`]: a checkpoint reads on from here,
    /// so a run examines each cancellation once however many checkpoints it
    /// passes. A checkpoint that finds one to stop for leaves it here, so
    /// the next stops too.
    examined: Cell<u64>,
    /// A cancellation of one of these stops the run.
    requests: HashSet<RequestId>,
}

impl std::fmt::Debug for Published {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Published")
            .field("stops", &self.stops)
            .field("cancellations", &self.cancellations)
            .finish_non_exhaustive()
    }
}

impl Watch {
    /// A watch that never sees a notification: for a computation outside a
    /// request the loop runs (a unit test, the workspace sweep, a caller
    /// that wants the answer whatever arrives).
    pub fn unwatched() -> Watch {
        Watch {
            published: None,
            stops: 0,
            cancellations: 0,
            examined: Cell::new(0),
            requests: HashSet::new(),
        }
    }

    /// This watch, for a run that answers `requests`: a cancellation of any
    /// of them stops it too. A watch for no request stops only for a
    /// notification that stops every run.
    pub fn for_requests(&self, requests: impl IntoIterator<Item = RequestId>) -> Watch {
        Watch {
            requests: requests.into_iter().collect(),
            examined: Cell::new(self.cancellations),
            ..self.clone()
        }
    }

    /// A checkpoint: `Err` once a notification that stops a run, or a
    /// cancellation of a request this watch's run answers, has been handed
    /// over since this watch's values were read. Emits [`CHECKPOINT_EVENT`]
    /// first.
    pub fn check(&self) -> Result<(), Superseded> {
        tracing::trace!(name: CHECKPOINT_EVENT, "checkpoint");
        let Some(published) = &self.published else {
            return Ok(());
        };
        if published.stops.load(Ordering::Acquire) != self.stops {
            return Err(Superseded);
        }
        if published.cancellations.load(Ordering::Acquire) != self.examined.get() {
            let log = published.log();
            // Every entry from this watch's length on is still in the log:
            // the loop forgets only those before the length its current
            // step read.
            let from = self
                .examined
                .get()
                .checked_sub(log.first)
                .and_then(|from| usize::try_from(from).ok())
                .expect("a watch is checked only within the step that read it");
            for id in log.ids.range(from..) {
                if self.requests.contains(id) {
                    return Err(Superseded);
                }
                self.examined.set(self.examined.get() + 1);
            }
        }
        Ok(())
    }
}

/// The value of a computation run under [`Watch::unwatched`], which no
/// checkpoint can stop.
pub fn never_superseded<T>(result: Result<T, Superseded>) -> T {
    result.unwrap_or_else(|Superseded| {
        unreachable!("an unwatched computation stopped at a checkpoint")
    })
}

#[cfg(test)]
mod tests;
