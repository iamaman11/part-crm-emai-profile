//! Ephemeral same-device Open handoff owned by the existing closed Save.
//! The pipe transfers a request, never cloud authority or a browser snapshot.
use crate::generation_initialization::InitialProfileOpen;
use crate::local_browser_open::LocalOpenError;
use crate::local_profile::MaterializationRoot;
use profile_platform_primitives::DeviceId;
use sha2::{Digest, Sha256};
use std::os::windows::ffi::OsStrExt;
use std::sync::{Arc, Mutex, mpsc};
use std::thread;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::windows::named_pipe::{ClientOptions, ServerOptions};
use tokio::sync::watch;

const OPEN_REQUEST: u8 = 1;
const OPEN_ACCEPTED: u8 = 1;
const OPEN_ACK: u8 = 2;
const OPEN_REFUSED: u8 = 0;
const PIPE_IO_DEADLINE: Duration = Duration::from_secs(2);
const REQUEST_DEADLINE: Duration = Duration::from_secs(120);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum SavePhase {
    Capturing,
    Sealed,
    Finalizing,
    Finished,
}

pub(crate) fn pipe_name(
    root: &MaterializationRoot,
    intent: &InitialProfileOpen,
    device: &DeviceId,
) -> String {
    let mut digest = Sha256::new();
    digest.update(b"profile-bridge/reopen/v1\0");
    for unit in root.path().as_os_str().encode_wide() {
        digest.update(unit.to_le_bytes());
    }
    for value in [
        intent.tenant_id.as_str(),
        intent.actor_id.as_str(),
        intent.profile_id.as_str(),
        device.as_str(),
    ] {
        digest.update([0, 0]);
        digest.update(value.as_bytes());
    }
    let hex: String = digest
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    format!(r"\\.\pipe\profile-bridge-reopen-{hex}")
}

/// Called only after the existing per-profile OS operation lock refused this
/// process. The reply acknowledges request admission, not BrowserReady.
pub(crate) fn request_reopen(name: &str) -> bool {
    let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    else {
        return false;
    };
    runtime.block_on(async {
        let Ok(mut pipe) = ClientOptions::new().open(name) else {
            return false;
        };
        let request = async {
            pipe.write_all(&[OPEN_REQUEST]).await?;
            let mut reply = [OPEN_REFUSED];
            pipe.read_exact(&mut reply).await?;
            if reply != [OPEN_ACCEPTED] {
                return Ok(false);
            }
            pipe.write_all(&[OPEN_ACK]).await?;
            Ok::<_, std::io::Error>(true)
        };
        matches!(
            tokio::time::timeout(REQUEST_DEADLINE, request).await,
            Ok(Ok(true))
        )
    })
}

/// One short-lived request receiver for the entire closed Save operation.
/// It cannot mint or release a lease, read browser files, or publish a generation.
#[derive(Default)]
pub(crate) struct SaveReopenGate {
    phase: Option<watch::Sender<SavePhase>>,
    worker: Option<thread::JoinHandle<Result<(), LocalOpenError>>>,
    // Serializes the accepted native launch with receipt reconciliation.
    // The existing native writer still protects the actual Firefox bytes.
    activity: Arc<Mutex<Option<LocalOpenError>>>,
    failure: Option<LocalOpenError>,
}

impl SaveReopenGate {
    pub(crate) fn start<A: 'static>(
        name: String,
        authorize: impl FnMut() -> Option<A> + Send + 'static,
        reopen: impl FnMut(A) -> Result<(), LocalOpenError> + Send + 'static,
    ) -> Self {
        let (phase, receiver) = watch::channel(SavePhase::Capturing);
        let (started, ready) = mpsc::sync_channel(1);
        let activity = Arc::new(Mutex::new(None));
        let worker_activity = Arc::clone(&activity);
        let Ok(worker) = thread::Builder::new()
            .name("profile-reopen".to_owned())
            .spawn(move || {
                serve(
                    &name,
                    receiver,
                    started,
                    &worker_activity,
                    authorize,
                    reopen,
                )
            })
        else {
            return Self::default();
        };
        if ready.recv() != Ok(true) {
            let _ = worker.join();
            return Self::default();
        }
        Self {
            phase: Some(phase),
            worker: Some(worker),
            activity,
            failure: None,
        }
    }

    /// Begin the next sequential Save without recreating the pipe or losing
    /// a request that arrived while the previous receipt was finalized.
    pub(crate) fn begin_attempt(&self) {
        if let Some(phase) = &self.phase {
            phase.send_replace(SavePhase::Capturing);
        }
    }

    /// The existing snapshot owner has persisted its exact pending descriptor
    /// and released the native writer; only immutable object bytes are used
    /// for the subsequent signed PUT and Commit.
    pub(crate) fn sealed(&self) {
        if let Some(phase) = &self.phase {
            phase.send_replace(SavePhase::Sealed);
        }
    }

    /// Stop admitting new native launches before receipt reconciliation.
    /// Join the already admitted browser, but keep the receiver alive.
    /// A request arriving now waits for the next seal or owner completion.
    pub(crate) fn quiesce(&self) -> Result<(), LocalOpenError> {
        if let Some(phase) = &self.phase {
            phase.send_replace(SavePhase::Finalizing);
        }
        let activity = self
            .activity
            .lock()
            .map_err(|_| LocalOpenError::BrowserNotClosedCleanly)?;
        (*activity).map_or(Ok(()), Err)
    }

    /// Stop the receiver after final ownership release (or failed operation).
    /// A waiting caller must independently obtain native admission again.
    pub(crate) fn finish(&mut self) -> Result<(), LocalOpenError> {
        if let Some(phase) = self.phase.take() {
            phase.send_replace(SavePhase::Finished);
        }
        if let Some(worker) = self.worker.take() {
            self.failure = match worker.join() {
                Ok(result) => result.err(),
                Err(_) => Some(LocalOpenError::BrowserNotClosedCleanly),
            };
        }
        self.failure.map_or(Ok(()), Err)
    }
}

impl Drop for SaveReopenGate {
    fn drop(&mut self) {
        let _ = self.finish();
    }
}

async fn wait_finished(phase: &mut watch::Receiver<SavePhase>) {
    loop {
        if *phase.borrow_and_update() == SavePhase::Finished {
            return;
        }
        if phase.changed().await.is_err() {
            return;
        }
    }
}

async fn wait_sealed(phase: &mut watch::Receiver<SavePhase>) -> bool {
    loop {
        match *phase.borrow_and_update() {
            SavePhase::Sealed => return true,
            SavePhase::Finished => return false,
            SavePhase::Capturing | SavePhase::Finalizing => {}
        }
        if phase.changed().await.is_err() {
            return false;
        }
    }
}

fn serve<A>(
    name: &str,
    mut phase: watch::Receiver<SavePhase>,
    started: mpsc::SyncSender<bool>,
    activity: &Mutex<Option<LocalOpenError>>,
    mut authorize: impl FnMut() -> Option<A>,
    mut reopen: impl FnMut(A) -> Result<(), LocalOpenError>,
) -> Result<(), LocalOpenError> {
    let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    else {
        return Ok(());
    };
    // Default Windows pipe security requires duplex access for our client;
    // remote clients and an already-existing server instance are rejected.
    let Ok(mut pipe) = runtime.block_on(async {
        ServerOptions::new()
            .first_pipe_instance(true)
            .reject_remote_clients(true)
            .create(name)
    }) else {
        return Ok(());
    };
    if started.send(true).is_err() {
        return Ok(());
    }
    loop {
        let connected = runtime.block_on(async {
            tokio::select! {
                biased;
                () = wait_finished(&mut phase) => false,
                result = pipe.connect() => result.is_ok(),
            }
        });
        if !connected {
            return Ok(());
        }
        let requested = runtime.block_on(async {
            let mut command = [0];
            let read = tokio::select! {
                biased;
                () = wait_finished(&mut phase) => false,
                result = tokio::time::timeout(PIPE_IO_DEADLINE, pipe.read_exact(&mut command)) => {
                    matches!(result, Ok(Ok(_)))
                }
            };
            read && command == [OPEN_REQUEST]
        });
        let mut replied = false;
        while requested && runtime.block_on(wait_sealed(&mut phase)) {
            let mut active = activity
                .lock()
                .map_err(|_| LocalOpenError::BrowserNotClosedCleanly)?;
            // quiesce() publishes Finalizing before acquiring this same
            // mutex. A request that lost the race waits for the next seal;
            // one that won may finish under the still retained cloud lease.
            if *phase.borrow() != SavePhase::Sealed {
                continue;
            }
            // Reauthorize the exact profile using the existing machine session.
            let authority = authorize();
            let reply = if authority.is_some() {
                OPEN_ACCEPTED
            } else {
                OPEN_REFUSED
            };
            let delivered = runtime.block_on(async {
                let exchange = async {
                    pipe.write_all(&[reply]).await?;
                    if reply != OPEN_ACCEPTED {
                        return Ok(false);
                    }
                    // DisconnectNamedPipe discards unread bytes. The client
                    // acknowledges admission before the native launch begins.
                    let mut ack = [0];
                    pipe.read_exact(&mut ack).await?;
                    Ok::<_, std::io::Error>(ack == [OPEN_ACK])
                };
                matches!(
                    tokio::time::timeout(PIPE_IO_DEADLINE, exchange).await,
                    Ok(Ok(true))
                )
            });
            replied = true;
            // One connected instance: no duplicate request can launch
            // while this Firefox owns the independent native writer.
            if let Some(authority) = authority.filter(|_| delivered)
                && let Err(error) = reopen(authority)
            {
                *active = Some(error);
                return Err(error);
            }
            break;
        }
        if !replied {
            // On completion the client rechecks the OS operation lock and
            // reloads authoritative CURRENT; this is never launch authority.
            let _ = runtime.block_on(async {
                tokio::time::timeout(PIPE_IO_DEADLINE, pipe.write_all(&[OPEN_REFUSED])).await
            });
        }
        if pipe.disconnect().is_err() {
            return Ok(());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    fn test_name() -> String {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        format!(
            r"\\.\pipe\profile-bridge-reopen-test-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        )
    }

    #[test]
    fn native_pipe_admits_only_after_seal_and_joins_the_reopened_browser()
    -> Result<(), Box<dyn std::error::Error>> {
        let name = test_name();
        let (opened, observed) = mpsc::channel();
        let (close, closing) = mpsc::channel();
        let mut gate = SaveReopenGate::start(
            name.clone(),
            || Some(()),
            move |()| {
                opened
                    .send(())
                    .map_err(|_| LocalOpenError::LaunchConfirmation)?;
                closing
                    .recv()
                    .map_err(|_| LocalOpenError::BrowserNotClosedCleanly)
            },
        );
        assert!(gate.worker.is_some());
        let client_name = name.clone();
        let client = thread::spawn(move || request_reopen(&client_name));
        assert!(observed.try_recv().is_err());
        gate.sealed();
        assert!(client.join().map_err(|_| "client panicked")?);
        observed.recv_timeout(Duration::from_secs(5))?;
        assert!(!request_reopen(&name));
        close.send(())?;
        gate.finish()?;
        assert!(!request_reopen(&name));
        Ok(())
    }

    #[test]
    fn finalization_keeps_the_request_receiver_for_the_next_snapshot()
    -> Result<(), Box<dyn std::error::Error>> {
        let name = test_name();
        let (opened, observed) = mpsc::channel();
        let mut gate = SaveReopenGate::start(
            name.clone(),
            || Some(()),
            move |()| {
                opened
                    .send(())
                    .map_err(|_| LocalOpenError::LaunchConfirmation)
            },
        );
        assert!(gate.worker.is_some());
        gate.sealed();
        gate.quiesce()?;
        let (connected, connection) = mpsc::channel();
        let client = thread::spawn(move || -> Result<bool, std::io::Error> {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()?;
            runtime.block_on(async {
                let mut pipe = ClientOptions::new().open(&name)?;
                pipe.write_all(&[OPEN_REQUEST]).await?;
                connected.send(()).map_err(std::io::Error::other)?;
                let mut reply = [OPEN_REFUSED];
                tokio::time::timeout(Duration::from_secs(5), pipe.read_exact(&mut reply)).await??;
                if reply != [OPEN_ACCEPTED] {
                    return Ok(false);
                }
                pipe.write_all(&[OPEN_ACK]).await?;
                Ok(true)
            })
        });
        connection.recv_timeout(Duration::from_secs(5))?;
        assert!(observed.try_recv().is_err());
        gate.begin_attempt();
        gate.sealed();
        assert!(client.join().map_err(|_| "client panicked")??);
        observed.recv_timeout(Duration::from_secs(5))?;
        gate.quiesce()?;
        gate.finish()?;
        Ok(())
    }

    #[test]
    fn native_pipe_refuses_unsealed_and_unauthorized_requests()
    -> Result<(), Box<dyn std::error::Error>> {
        let name = test_name();
        let mut gate = SaveReopenGate::start(
            name.clone(),
            || Some(()),
            |()| Err(LocalOpenError::LaunchConfirmation),
        );
        assert!(gate.worker.is_some());
        let client_name = name.clone();
        let client = thread::spawn(move || request_reopen(&client_name));
        gate.finish()?;
        assert!(!client.join().map_err(|_| "client panicked")?);

        let name = test_name();
        let mut gate = SaveReopenGate::start(
            name.clone(),
            || None::<()>,
            |()| Err(LocalOpenError::LaunchConfirmation),
        );
        assert!(gate.worker.is_some());
        gate.sealed();
        assert!(!request_reopen(&name));
        gate.finish()?;
        Ok(())
    }
}
