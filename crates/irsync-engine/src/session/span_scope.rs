//! The session span as the session's stream tasks carry it, for as long as
//! the session runs.
//!
//! A task instrumented with a span holds a copy of it, and a span closes
//! only when its last copy is gone. A failed session leaves its stream
//! tasks running a while after it returns, so that the peer reads its
//! `Error` before any stream ends (see the `Err` branch of the session in
//! `engine.rs`). Held by them, its span would close only once they end: up
//! to `control::DRAIN_TIMEOUT` later, missing from `/debug/timing` and
//! with that wait in its time (#657). These tasks take the span from a
//! [`SpanScope`] at each poll instead, and the session ends the scope when
//! it returns: what the tasks do after that is outside the span.

use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, RwLock};
use std::task::{Context, Poll};
use tokio::task::JoinHandle;

/// The span a session's stream tasks run in, until [`SpanScope::end`].
#[derive(Clone)]
pub(crate) struct SpanScope(Arc<RwLock<Option<tracing::Span>>>);

impl SpanScope {
    /// A scope of the current span.
    pub(crate) fn current() -> SpanScope {
        SpanScope(Arc::new(RwLock::new(Some(tracing::Span::current()))))
    }

    /// Spawns `fut`, which runs in the scope's span while the scope lasts.
    pub(crate) fn spawn<F>(&self, fut: F) -> JoinHandle<F::Output>
    where
        F: Future + Send + 'static,
        F::Output: Send + 'static,
    {
        tokio::spawn(Scoped {
            inner: Box::pin(fut),
            scope: self.clone(),
        })
    }

    /// Drops the scope's copy of the span. Waits for the tasks' polls under
    /// way, which hold the span while they run: once this returns, no task
    /// of the scope holds it.
    pub(crate) fn end(&self) {
        let span = self.0.write().unwrap_or_else(|e| e.into_inner()).take();
        drop(span);
    }
}

/// Ends its scope when dropped: on every way out of the session.
pub(crate) struct EndScope(pub(crate) SpanScope);

impl Drop for EndScope {
    fn drop(&mut self) {
        self.0.end();
    }
}

struct Scoped<F: Future> {
    inner: Pin<Box<F>>,
    scope: SpanScope,
}

impl<F: Future> Future for Scoped<F> {
    type Output = F::Output;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<F::Output> {
        let this = &mut *self;
        // Read-locked for the whole poll, so `end` waits for it.
        let span = this.scope.0.read().unwrap_or_else(|e| e.into_inner());
        let _entered = span.as_ref().map(tracing::Span::enter);
        this.inner.as_mut().poll(cx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_task_runs_in_the_span_until_the_scope_ends() {
        use tracing::instrument::WithSubscriber;
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<bool>();
        let (go, mut wait) = tokio::sync::mpsc::unbounded_channel::<()>();
        let sub = tracing_subscriber::registry();
        let task = async move {
            let span = tracing::info_span!("session");
            let scope = span.in_scope(SpanScope::current);
            let task = scope.spawn(
                async move {
                    while wait.recv().await.is_some() {
                        let _ = tx.send(!tracing::Span::current().is_none());
                    }
                }
                .with_current_subscriber(),
            );
            (scope, task)
        }
        .with_subscriber(sub)
        .await;
        let (scope, task) = task;
        go.send(()).unwrap();
        assert_eq!(rx.recv().await, Some(true), "outside the span");
        scope.end();
        go.send(()).unwrap();
        assert_eq!(rx.recv().await, Some(false), "still in the span");
        drop(go);
        task.await.unwrap();
    }
}
