//! Tiny in-process tracing subscriber for assertions about span fields.

use std::collections::HashMap;
use std::fmt;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use tracing::field::{Field, Visit};
use tracing::span::{Attributes, Id, Record};
use tracing::{Event, Metadata, Subscriber};

#[derive(Clone, Debug)]
pub(crate) struct CapturedSpan {
    pub(crate) name: &'static str,
    fields: HashMap<&'static str, String>,
    signed_fields: HashMap<&'static str, i64>,
}

impl CapturedSpan {
    pub(crate) fn field(&self, name: &str) -> Option<&str> {
        self.fields.get(name).map(String::as_str)
    }

    pub(crate) fn i64_field(&self, name: &str) -> Option<i64> {
        self.signed_fields.get(name).copied()
    }
}

#[derive(Debug)]
pub(crate) struct CapturedTrace {
    spans: Vec<CapturedSpan>,
}

impl CapturedTrace {
    pub(crate) fn spans_named(&self, name: &str) -> Vec<&CapturedSpan> {
        self.spans.iter().filter(|span| span.name == name).collect()
    }

    pub(crate) fn only_span(&self, name: &str) -> &CapturedSpan {
        let spans = self.spans_named(name);
        assert_eq!(
            spans.len(),
            1,
            "expected one {name:?} span: {:#?}",
            self.spans
        );
        spans[0]
    }
}

#[derive(Clone)]
struct CaptureSubscriber {
    shared: Arc<Shared>,
}

struct Shared {
    next_id: AtomicU64,
    spans: Mutex<Vec<CapturedSpan>>,
}

impl CaptureSubscriber {
    fn new() -> Self {
        Self {
            shared: Arc::new(Shared {
                next_id: AtomicU64::new(1),
                spans: Mutex::new(Vec::new()),
            }),
        }
    }

    fn trace(&self) -> CapturedTrace {
        CapturedTrace {
            spans: self.shared.spans.lock().unwrap().clone(),
        }
    }
}

impl Subscriber for CaptureSubscriber {
    fn enabled(&self, _metadata: &Metadata<'_>) -> bool {
        true
    }

    fn new_span(&self, attrs: &Attributes<'_>) -> Id {
        let id = self.shared.next_id.fetch_add(1, Ordering::Relaxed);
        let mut span = CapturedSpan {
            name: attrs.metadata().name(),
            fields: HashMap::new(),
            signed_fields: HashMap::new(),
        };
        attrs.record(&mut FieldVisitor {
            fields: &mut span.fields,
            signed_fields: &mut span.signed_fields,
        });
        self.shared.spans.lock().unwrap().push(span);
        Id::from_u64(id)
    }

    fn record(&self, span: &Id, values: &Record<'_>) {
        let index = span.into_u64() as usize - 1;
        let mut spans = self.shared.spans.lock().unwrap();
        let span = &mut spans[index];
        values.record(&mut FieldVisitor {
            fields: &mut span.fields,
            signed_fields: &mut span.signed_fields,
        });
    }

    fn record_follows_from(&self, _span: &Id, _follows: &Id) {}

    fn event(&self, _event: &Event<'_>) {}

    fn enter(&self, _span: &Id) {}

    fn exit(&self, _span: &Id) {}
}

struct FieldVisitor<'a> {
    fields: &'a mut HashMap<&'static str, String>,
    signed_fields: &'a mut HashMap<&'static str, i64>,
}

impl Visit for FieldVisitor<'_> {
    fn record_bool(&mut self, field: &Field, value: bool) {
        self.fields.insert(field.name(), value.to_string());
        self.signed_fields.remove(field.name());
    }

    fn record_i64(&mut self, field: &Field, value: i64) {
        self.fields.insert(field.name(), value.to_string());
        self.signed_fields.insert(field.name(), value);
    }

    fn record_u64(&mut self, field: &Field, value: u64) {
        self.fields.insert(field.name(), value.to_string());
        self.signed_fields.remove(field.name());
    }

    fn record_str(&mut self, field: &Field, value: &str) {
        self.fields.insert(field.name(), value.to_string());
        self.signed_fields.remove(field.name());
    }

    fn record_debug(&mut self, field: &Field, value: &dyn fmt::Debug) {
        self.fields.insert(field.name(), format!("{value:?}"));
        self.signed_fields.remove(field.name());
    }
}

/// What `f` traces on this thread. Captures run one at a time
/// ([`with_subscriber`](crate::test_subscriber::with_subscriber)), so `f` must
/// not capture.
pub(crate) fn capture<T>(f: impl FnOnce() -> T) -> (T, CapturedTrace) {
    let subscriber = CaptureSubscriber::new();
    let result = crate::test_subscriber::with_subscriber(subscriber.clone(), f);
    (result, subscriber.trace())
}

mod tests {
    use super::*;

    /// A callsite whose first hit is on a thread with no subscriber, while a
    /// capture is live on another, is still captured where the capture is.
    #[test]
    fn a_callsite_first_hit_on_an_unsubscribed_thread_is_captured() {
        // One callsite, hit nowhere else.
        let hit = |origin: &str| {
            drop(tracing::info_span!(
                "test_trace_first_hit_elsewhere",
                origin
            ))
        };
        let ((), trace) = capture(|| {
            std::thread::scope(|scope| scope.spawn(|| hit("worker")).join().unwrap());
            hit("owner");
        });
        assert_eq!(
            trace
                .only_span("test_trace_first_hit_elsewhere")
                .field("origin"),
            Some("owner")
        );
    }

    /// No two captures are live at once: `tracing` recomputes every callsite's
    /// interest as each subscriber comes and goes, and two of those racing can
    /// leave a live one seeing nothing.
    #[test]
    fn captures_do_not_overlap() {
        let live = AtomicU64::new(0);
        std::thread::scope(|scope| {
            for _ in 0..4 {
                scope.spawn(|| {
                    let (others, _) = capture(|| {
                        let others = live.fetch_add(1, Ordering::SeqCst);
                        std::thread::sleep(std::time::Duration::from_millis(20));
                        live.fetch_sub(1, Ordering::SeqCst);
                        others
                    });
                    assert_eq!(others, 0, "another capture was live");
                });
            }
        });
    }
}
