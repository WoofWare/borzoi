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

/// The integration tests' helper, shared by path: it installs a global
/// subscriber that answers every callsite `sometimes` before the first scope,
/// so a callsite another thread reached first, with no subscriber, still
/// reaches this one.
#[path = "../tests/all/common/subscriber.rs"]
mod subscriber;

/// `f`'s result, and every span `f` opened on this thread. Captures on other
/// threads may be live at the same time; one nested in `f` takes this
/// thread's spans while it lasts, so a nested capture's spans are not in
/// this one.
pub(crate) fn capture<T>(f: impl FnOnce() -> T) -> (T, CapturedTrace) {
    let subscriber = CaptureSubscriber::new();
    let result = subscriber::with_subscriber(subscriber.clone(), f);
    (result, subscriber.trace())
}

#[cfg(test)]
mod tests {
    use super::capture;

    /// A callsite used by nothing else, so its first use is in this test.
    fn probe() {
        let _s = tracing::info_span!("test_trace.probe").entered();
    }

    /// A span the capturing thread opens is captured even when another
    /// thread, with no subscriber, reached its callsite first.
    #[test]
    fn a_capture_sees_a_span_whose_callsite_another_thread_reached_first() {
        let ((), trace) = capture(|| {
            std::thread::spawn(probe).join().unwrap();
            probe();
        });
        assert_eq!(trace.spans_named("test_trace.probe").len(), 1);
    }
}
