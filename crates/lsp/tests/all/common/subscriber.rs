//! The one way a test in `borzoi` installs a `tracing` subscriber.
//!
//! Both of the crate's test binaries compile this file: the integration
//! tests as `common::subscriber`, the library's unit tests through `#[path]`
//! from `src/test_trace.rs`. Each binary has its own copy of the statics, as
//! each is its own process. `crates/lsp/clippy.toml` refuses the install
//! functions of `tracing::subscriber` and `tracing::dispatcher` anywhere
//! else in the crate.
//!
//! One window stays open: a thread that reaches a callsite for the first
//! time, with no subscriber, while the binary's first scope installs the
//! global subscriber can store `never` after that install's rebuild. The next
//! scope's registration repairs it. What a test that uses this helper relies
//! on holds for callsites first reached once the first install is done.

/// `f` with `subscriber` as this thread's default.
///
/// `tracing` keeps, for the whole process, each callsite's interest and a
/// maximum level. It recomputes both from the live dispatchers when one is
/// registered, when a callsite is first used (from whatever thread hits it,
/// with the dispatchers live when it looks) and on an explicit rebuild, never
/// when one is dropped. Before the first scope a global [`Abstain`] is
/// installed, which answers every callsite `sometimes` and hints the maximum
/// level `TRACE`. It takes part in every later recomputation, so whatever
/// snapshot of the dispatchers one sees, and in whatever order two of them
/// store their results, no callsite is `never` and the maximum level is never
/// below `TRACE`: each event asks the thread's own subscriber.
///
/// So scopes on different threads overlap freely. The lock covers only the
/// installation: the global [`Abstain`], this scope's registration, and the
/// rebuild that makes this scope's interest current. `f` runs outside it, so
/// a scope never waits for another thread's to end
/// (`subscriber_scopes::a_scope_does_not_wait_for_another_threads_scope_to_end`,
/// `incremental_state_machine::a_hooked_session_answers_inside_another_subscriber_scope`),
/// and each still sees its own thread's events
/// (`subscriber_scopes::a_callsite_first_used_outside_any_scope_reaches_a_live_scope`,
/// `subscriber_scopes::overlapping_scopes_each_see_all_their_own_events`).
pub fn with_subscriber<S, T>(subscriber: S, f: impl FnOnce() -> T) -> T
where
    S: tracing::Subscriber + Send + Sync + 'static,
{
    static SUBSCRIBERS: std::sync::Mutex<()> = std::sync::Mutex::new(());
    static ABSTAIN: std::sync::Once = std::sync::Once::new();
    let _scope = {
        let _installing = SUBSCRIBERS.lock().unwrap_or_else(|e| e.into_inner());
        ABSTAIN.call_once(|| {
            #[expect(clippy::disallowed_methods, reason = "the one helper that installs")]
            tracing::subscriber::set_global_default(Abstain)
                .expect("no global subscriber is installed in the test binary");
        });
        #[expect(clippy::disallowed_methods, reason = "the one helper that installs")]
        let scope = tracing::subscriber::set_default(subscriber);
        tracing::callsite::rebuild_interest_cache();
        scope
    };
    f()
}

/// The global subscriber of the test binary ([`with_subscriber`]): enables
/// nothing itself, and leaves every callsite to be asked per event.
struct Abstain;

impl tracing::Subscriber for Abstain {
    fn register_callsite(
        &self,
        _: &'static tracing::Metadata<'static>,
    ) -> tracing::subscriber::Interest {
        tracing::subscriber::Interest::sometimes()
    }
    fn max_level_hint(&self) -> Option<tracing::level_filters::LevelFilter> {
        Some(tracing::level_filters::LevelFilter::TRACE)
    }
    fn enabled(&self, _: &tracing::Metadata<'_>) -> bool {
        false
    }
    fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::span::Id {
        tracing::span::Id::from_u64(1)
    }
    fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {}
    fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}
    fn event(&self, _: &tracing::Event<'_>) {}
    fn enter(&self, _: &tracing::span::Id) {}
    fn exit(&self, _: &tracing::span::Id) {}
}
