//! Receive LSP messages while a request is running. Use [`forward`] to read from the
//! transport or [`channel`] to supply test messages.
//!
//! Call [`Inbox::begin_step`] before starting a request. Its [`Watch`] lets the
//! handler check for edits, file changes, `exit` or cancellation. For example, if two
//! hover requests share a calculation, cancelling either one stops the calculation at
//! its next checkpoint. The dispatcher can then replan both requests.
//!
//! Notifications the server ignores and invalid cancellation parameters don't
//! interrupt a request.

use std::cell::Cell;
use std::collections::{HashSet, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use crossbeam_channel::{Receiver, RecvError, SendError, Sender, TryRecvError};
use lsp_server::{Message, RequestId};

use crate::batch::{Arrival, arrival};

/// Emitted before [`Watch::check`] checks for interruptions. A test can send a
/// notification here to stop a request at this checkpoint.
pub const CHECKPOINT_EVENT: &str = "inbox.checkpoint";

/// Emitted with the request's `method` when it stops at a checkpoint.
pub const STOPPED_EVENT: &str = "inbox.stopped";

/// Emitted when the dispatcher starts waiting for input. The `received` count lets
/// tests wait until the server has processed a particular batch of messages.
pub const IDLE_EVENT: &str = "inbox.idle";

/// Emitted after collecting workspace diagnostics but before sending the report. A
/// test can change files at this point.
pub const SWEEP_REPORT_EVENT: &str = "inbox.sweep_report";

/// Stop processing the request. Keep cached results but withhold the reply until the
/// dispatcher replans.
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

/// The receiver used by the request loop.
pub struct Inbox {
    messages: Receiver<Message>,
    published: Arc<Published>,
}

/// Deliver messages to the loop and signal interruptions to running requests.
#[derive(Clone)]
pub struct InboxSender {
    messages: Sender<Message>,
    published: Arc<Published>,
}

/// Create a sender and receiver. The sender waits when `capacity` messages are
/// already queued.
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

/// Forward messages on a separate thread so a busy server can still notice edits and
/// cancellations. The thread exits when the transport closes or it can no longer
/// deliver a message.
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
    /// Queue a message, waiting for space if necessary. Return an error if the
    /// receiver has gone away.
    pub fn send(&self, message: Message) -> Result<(), SendError<Message>> {
        // Queue the message before signalling it. Otherwise the dispatcher could
        // observe the signal, miss the message and run with an outdated plan.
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
    /// Take up to `room` messages without blocking. Use the returned [`Watch`]
    /// throughout this step to detect interruptions.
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
        // Snapshot before draining the channel. A notification between these
        // reads must either enter the plan or trip the watch at a checkpoint.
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

    /// Wait for the next message, or return an error if input has ended.
    pub fn recv(&self) -> Result<Message, RecvError> {
        self.messages.recv()
    }

    /// The next message if one is waiting.
    pub fn try_recv(&self) -> Result<Message, TryRecvError> {
        self.messages.try_recv()
    }
}

/// Check for interruptions during one step of the request loop.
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
    /// Create a watch that never interrupts work. Use this outside the request loop
    /// or when handling cancellation separately.
    pub fn unwatched() -> Watch {
        Watch {
            published: None,
            stops: 0,
            cancellations: 0,
            examined: Cell::new(0),
            requests: HashSet::new(),
        }
    }

    /// Watch for cancellation of any of these request IDs as well as for edits and
    /// other interruptions.
    pub fn for_requests(&self, requests: impl IntoIterator<Item = RequestId>) -> Watch {
        Watch {
            requests: requests.into_iter().collect(),
            examined: Cell::new(self.cancellations),
            ..self.clone()
        }
    }

    /// Return [`Superseded`] if a new notification interrupts this step or the client
    /// cancels a request covered by this watch.
    pub fn check(&self) -> Result<(), Superseded> {
        tracing::trace!(
            name: CHECKPOINT_EVENT,
            watched = self.published.is_some(),
            "checkpoint"
        );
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

/// Extract the result of a computation that ran with [`Watch::unwatched`].
pub fn never_superseded<T>(result: Result<T, Superseded>) -> T {
    result.unwrap_or_else(|Superseded| {
        unreachable!("an unwatched computation stopped at a checkpoint")
    })
}

#[cfg(test)]
mod tests;
