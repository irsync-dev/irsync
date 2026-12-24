//! iroh's test relay on a runtime of its own, so a test can stall it.

use iroh::{RelayMap, RelayUrl};

/// iroh's test relay on a thread and runtime of its own, so a test can
/// stall it.
pub struct StallableRelay {
    pub map: RelayMap,
    pub url: RelayUrl,
    runtime: tokio::runtime::Handle,
    /// Dropping it stops the relay's thread.
    _stop: tokio::sync::oneshot::Sender<()>,
}

impl StallableRelay {
    pub fn start() -> StallableRelay {
        let (tx, rx) = std::sync::mpsc::channel();
        let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
        std::thread::spawn(move || {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap();
            rt.block_on(async move {
                let (map, url, server) = iroh::test_utils::run_relay_server()
                    .await
                    .expect("test relay");
                tx.send((map, url, tokio::runtime::Handle::current()))
                    .unwrap();
                let _ = stopped.await;
                drop(server);
            });
        });
        let (map, url, runtime) = rx.recv().unwrap();
        StallableRelay {
            map,
            url,
            runtime,
            _stop: stop,
        }
    }

    /// Blocks the relay's thread for `d`: it answers nothing meanwhile.
    /// Returns once the block has begun.
    pub fn stall(&self, d: std::time::Duration) {
        let (began, wait) = std::sync::mpsc::channel();
        self.runtime.spawn(async move {
            let _ = began.send(());
            std::thread::sleep(d)
        });
        wait.recv().unwrap();
    }
}
