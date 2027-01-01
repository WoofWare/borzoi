//! Cancel a request at a checkpoint of its own choosing
//! ([`borzoi::inbox::CHECKPOINT_EVENT`]): the request stops at that very
//! checkpoint, or finishes if it reaches fewer.

/// A `tracing` subscriber that counts the checkpoints of the request run
/// under it that a notification can stop (`watched`), and cancels the request
/// at the one numbered `at`, before that checkpoint reads whether it stops.
pub struct CancelAt {
    at: usize,
    seen: std::sync::atomic::AtomicUsize,
    sender: borzoi::inbox::InboxSender,
}

impl tracing::Subscriber for CancelAt {
    fn enabled(&self, metadata: &tracing::Metadata<'_>) -> bool {
        metadata.is_event() && metadata.name() == borzoi::inbox::CHECKPOINT_EVENT
    }
    fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::span::Id {
        tracing::span::Id::from_u64(1)
    }
    fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {}
    fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}
    fn event(&self, event: &tracing::Event<'_>) {
        let mut watched = Watched(false);
        event.record(&mut watched);
        if !watched.0 {
            return;
        }
        let seen = 1 + self.seen.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        if seen == self.at {
            self.sender
                .send(lsp_server::Message::Notification(
                    lsp_server::Notification::new(
                        "$/cancelRequest".to_string(),
                        lsp_types::CancelParams {
                            id: lsp_types::NumberOrString::Number(1),
                        },
                    ),
                ))
                .unwrap();
        }
    }
    fn enter(&self, _: &tracing::span::Id) {}
    fn exit(&self, _: &tracing::span::Id) {}
}

/// The `watched` field of a checkpoint event.
struct Watched(bool);

impl tracing::field::Visit for Watched {
    fn record_bool(&mut self, field: &tracing::field::Field, value: bool) {
        if field.name() == "watched" {
            self.0 = value;
        }
    }
    fn record_debug(&mut self, _: &tracing::field::Field, _: &dyn std::fmt::Debug) {}
}

/// Run `request` under a watch for request 1, cancelled at its checkpoint
/// numbered `at`: what it gave, `Err` where it stopped there, and how many
/// checkpoints it passed.
pub fn stopped_at<T>(
    at: usize,
    request: impl FnOnce(&borzoi::inbox::Watch) -> Result<T, borzoi::inbox::Superseded>,
) -> (Result<T, borzoi::inbox::Superseded>, usize) {
    let (sender, inbox) = borzoi::inbox::channel(16);
    let (step, _) = inbox.begin_step(16);
    let watch = step.for_requests([lsp_server::RequestId::from(1)]);
    let subscriber = std::sync::Arc::new(CancelAt {
        at,
        seen: std::sync::atomic::AtomicUsize::new(0),
        sender,
    });
    let result = super::with_subscriber(std::sync::Arc::clone(&subscriber), || request(&watch));
    let seen = subscriber.seen.load(std::sync::atomic::Ordering::SeqCst);
    drop(inbox);
    (result, seen)
}
