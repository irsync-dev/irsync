//! The admin shell's way to the server, and its Ctrl-C.

use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};

use irsync_client::admin::{run_remote, RemoteOutcome, RemoteRequest};
use irsync_client::Connected;
use tokio_util::sync::CancellationToken;

/// One connection to the server that answers requests. A trait so tests
/// can stand in for the server.
#[allow(dead_code)] // used by the shell (next commit)
pub trait Remote: Send + Sync {
    fn ask(
        &self,
        req: RemoteRequest,
    ) -> Pin<Box<dyn Future<Output = anyhow::Result<RemoteOutcome>> + Send + '_>>;
}

impl Remote for Connected {
    fn ask(
        &self,
        req: RemoteRequest,
    ) -> Pin<Box<dyn Future<Output = anyhow::Result<RemoteOutcome>> + Send + '_>> {
        Box::pin(run_remote(self, req))
    }
}

/// Ctrl-C for the command that is running: it reaches that command only.
#[derive(Clone, Default)]
#[allow(dead_code)] // used by the shell (next commit)
pub struct Cancel(Arc<Mutex<Option<CancellationToken>>>);

#[allow(dead_code)] // used by the shell (next commit)
impl Cancel {
    /// A fresh token for the command now running.
    pub fn start(&self) -> CancellationToken {
        let t = CancellationToken::new();
        *self.0.lock().unwrap() = Some(t.clone());
        t
    }

    /// The command is over.
    pub fn done(&self) {
        *self.0.lock().unwrap() = None;
    }

    /// Cancels the running command; false when none runs.
    pub fn cancel(&self) -> bool {
        match self.0.lock().unwrap().as_ref() {
            Some(t) => {
                t.cancel();
                true
            }
            None => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cancel_reaches_only_the_running_command() {
        let c = Cancel::default();
        assert!(!c.cancel());
        let t = c.start();
        assert!(c.cancel());
        assert!(t.is_cancelled());
        c.done();
        assert!(!c.start().is_cancelled());
    }
}
