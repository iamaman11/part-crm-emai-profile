#![forbid(unsafe_code)]

/// Existing one-shot installation and activation commands; not browser Open or Sync.

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ShippingDeliveryCommand {
    InstallStaged(crate::installed_connection::ControlPlaneOrigin),
    ActivateStaged,
    HandoffArrived,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ShippingCompositionError {
    UnsupportedPlatform,
    Configuration,
    ExternalNetworkConfiguration,
    Clock,
    ControlPlane,
    DeliveryHealth,
    DeliveryHandoff,
    FirstInstallation(crate::windows_delivery_handoff::DeliveryHandoffError),
    InstalledConnection(crate::installed_connection::InstalledConnectionError),
    DeliveryRecoveryRequired,
    /// Cloud CURRENT recovery was required but not proven. Local bytes untouched.
    RestoreUnavailable,
    SyncUnconfirmed,
    SyncLeaseConflict,
    SyncServerRejected,
    /// Server CURRENT is a different committed candidate; dirty bytes are preserved.
    SyncVersionConflict,
    LocalDelete(crate::local_profile_delete::TerminalDeleteError),
    #[cfg(windows)]
    DeliveryRuntime(crate::windows_delivery_runtime::WindowsDeliveryRuntimeError),
    // Diagnostic-only historical outcomes; the v2 Open/Sync path cannot construct them.
    Operator(crate::operator_flow::OperatorFlowError),
    ActiveSessionMissing,
    CloseObservation(bridge_domain::BridgePortError),
    CommittedRecoveryRequired,
    HeartbeatAuthorityUncertain,
    Initialization(crate::generation_initialization::InitialProfileError),
    #[cfg(windows)]
    LocalOpen(crate::local_browser_open::LocalOpenError),
}

impl core::fmt::Display for ShippingCompositionError {
    fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        formatter.write_str(match self {
            Self::UnsupportedPlatform => "shipping Profile Bridge requires Windows",
            Self::Configuration => "shipping Profile Bridge configuration is invalid",
            Self::ExternalNetworkConfiguration => "external manual network settings require repair",
            Self::Clock => "shipping Profile Bridge clock is unavailable",
            Self::ControlPlane => "shipping Profile Bridge control-plane lease state is invalid",
            Self::DeliveryHealth => {
                "shipping Profile Bridge candidate health could not be confirmed"
            }
            Self::DeliveryHandoff => "shipping Profile Bridge delivery handoff failed closed",
            Self::FirstInstallation(_) => "Profile Bridge first installation failed closed",
            Self::InstalledConnection(_) => "Profile Bridge installed connection is invalid",
            Self::DeliveryRecoveryRequired => {
                "shipping Profile Bridge delivery recovery is required"
            }
            Self::RestoreUnavailable => {
                "Verified cloud CURRENT could not be restored; local profile was not opened or overwritten"
            }
            Self::SyncUnconfirmed => "Native Close succeeded; cloud Sync not confirmed",
            Self::SyncLeaseConflict => "Coordinator lease conflict: original local unsynced data preserved; explicit recovery required",
            Self::SyncServerRejected => "Cloud Sync request was rejected by the server; local unsynced data preserved for verified recovery",
            Self::SyncVersionConflict => "Cloud CURRENT differs from the saved local candidate; preserve original local data for explicit recovery",
            Self::LocalDelete(error) => return core::fmt::Display::fmt(error, formatter),
            #[cfg(windows)]
            Self::DeliveryRuntime(error) => return core::fmt::Display::fmt(error, formatter),
            Self::Operator(_) => "retired Profile Bridge operator outcome",
            Self::ActiveSessionMissing => "retired Profile Bridge active session outcome",
            Self::CloseObservation(_) => "retired Profile Bridge close observation outcome",
            Self::CommittedRecoveryRequired => "retired Profile Bridge committed recovery outcome",
            Self::HeartbeatAuthorityUncertain => "retired Profile Bridge heartbeat outcome",
            Self::Initialization(_) => "profile first-open preparation failed",
            #[cfg(windows)]
            Self::LocalOpen(error) => return core::fmt::Display::fmt(error, formatter),
        })
    }
}

impl std::error::Error for ShippingCompositionError {}

pub fn run_initial_profile(
    intent: &crate::generation_initialization::InitialProfileOpen,
) -> Result<(), ShippingCompositionError> {
    #[cfg(windows)]
    {
        windows::run_initial(intent)
    }
    #[cfg(not(windows))]
    {
        let _ = intent;
        Err(ShippingCompositionError::UnsupportedPlatform)
    }
}

/* Internal one-shot invocation of the SAME installed Bridge executable.
 * Only the cloud Sync owner runs here; native Camoufox is never relaunched. */
pub fn run_closed_profile_sync(
    intent: &crate::generation_initialization::InitialProfileOpen,
) -> Result<(), ShippingCompositionError> {
    #[cfg(windows)]
    {
        windows::run_closed_sync(intent).map(|_| ())
    }
    #[cfg(not(windows))]
    {
        let _ = intent;
        Err(ShippingCompositionError::UnsupportedPlatform)
    }
}

pub fn show_profile_save_status(
    intent: &crate::generation_initialization::InitialProfileOpen,
) -> Result<(), ShippingCompositionError> {
    #[cfg(windows)]
    {
        windows::show_profile_save_status(intent)
    }
    #[cfg(not(windows))]
    {
        let _ = intent;
        Err(ShippingCompositionError::UnsupportedPlatform)
    }
}

/// Only an authenticated terminal D1 readback permits the existing file owner
/// to remove exact closed local CURRENT. No background GC or second process.
pub fn run_terminal_profile_delete(
    intent: &crate::local_profile_delete::TerminalProfileDelete,
) -> Result<(), ShippingCompositionError> {
    #[cfg(windows)]
    {
        windows::run_terminal_delete(intent)
    }
    #[cfg(not(windows))]
    {
        let _ = intent;
        Err(ShippingCompositionError::UnsupportedPlatform)
    }
}

/// The READY path shares the exact local filesystem owner, but never invokes
/// terminal deletion or changes the server generation.
pub fn run_ready_local_copy_eviction(
    intent: &crate::local_profile_delete::ReadyLocalCopyEviction,
) -> Result<(), ShippingCompositionError> {
    #[cfg(windows)]
    {
        windows::run_ready_local_copy_eviction(intent)
    }
    #[cfg(not(windows))]
    {
        let _ = intent;
        Err(ShippingCompositionError::UnsupportedPlatform)
    }
}

pub fn run_delivery_command(
    command: ShippingDeliveryCommand,
) -> Result<(), ShippingCompositionError> {
    #[cfg(windows)]
    {
        return windows::run_delivery_command(command);
    }
    #[cfg(not(windows))]
    {
        let _ = command;
        Err(ShippingCompositionError::UnsupportedPlatform)
    }
}

#[cfg(windows)]
mod windows {
    use super::{ShippingCompositionError, ShippingDeliveryCommand};
    use crate::authoritative_generation::{
        AuthoritativeGenerationMaterializationError, AuthoritativeGenerationPreWriteError,
        ensure_authoritative_current_with_cold_evidence, prove_cold_current_restore,
        reconcile_closed_draft_with_confirmed_current,
        reconcile_closed_ready_with_confirmed_current, refresh_authoritative_current,
    };
    use crate::dirty_generation::{GenerationWriteAdmissionPort, closed_current_candidate_id};
    use crate::generation_initialization::{
        ClosedSaveProgress, ClosedSnapshotBoundary, InitialProfileOpen, InitialProfileStatus,
        OpenCurrentAuthority, finish_pending_sync_under_writer, read_open_current,
        reauthorize_current_ready_generation, request_draft_open, sync_closed_local_draft,
    };
    use crate::generation_reopen::{
        GenerationDownloadCapability, GenerationObjectDownloadError, GenerationReopenControlPort,
        VerifiedGenerationObjectStreamDownloader,
    };
    use crate::generation_snapshot::{
        ClosedProfileEncryptedStream, digest_closed_workspace_streaming,
        seal_closed_workspace_streaming,
    };
    use crate::local_profile::{
        ClosedSyncAdmission, DeliveryActivationGuard, GenerationWorkspace, LocalProfileError,
        MaterializationRoot, PendingSyncDescriptor, QuiescentProfileCurrentGuard,
    };
    use crate::native_transport::{
        HttpFailure, observe_connection, record_connection_interruption,
    };
    use crate::shipping_control_plane::SyncEnrollmentPort;
    use crate::shipping_control_plane::{
        ClosedOwnershipObservation, ControlPlaneCoordinator, ControlPlaneEnrollment,
        MachineHttpPort, SharedControlPlaneCoordinator, ShippingControlPlaneError,
        safe_reconnect_writer_window,
    };
    #[cfg(test)]
    use crate::shipping_control_plane::{MachineHttpMethod, MachineHttpResponse};
    use crate::shipping_generation_successor_control::{
        observe_current_successor_profile_version, publish_closed_streamed_successor,
    };
    use crate::user_diagnostics::report::{self, Cause, Cloud, Outcome, Stage};
    use crate::windows_delivery_handoff::{
        DeliveryHandoffCoordinator, DeliveryHandoffRestartDisposition,
    };
    use crate::windows_delivery_runtime::ActiveWindowsDeliveryRuntime;
    use crate::windows_device_application::{
        WindowsApplicationSessionHttp, WindowsDeviceApplication, WindowsDeviceApplicationBinding,
    };
    use crate::windows_generation_get::WindowsSignedGenerationObjectGet;
    use crate::windows_generation_put::WindowsSignedGenerationObjectPut;
    use crate::windows_reopen_handoff::{SaveReopenGate, pipe_name, request_reopen};
    use application_ports::ProfileCoordinatorPort;
    #[cfg(test)]
    use bridge_domain::BridgePortError;
    use control_plane_contract::coordinator_api::CoordinatorNativeActivityDto as NativeActivity;
    use control_plane_contract::generation_initialization_api::InitialGenerationWriter;
    #[cfg(test)]
    use control_plane_contract::profile_generation_api::{
        BRIDGE_PROFILE_GENERATION_COMMIT_PATH_TEMPLATE,
        BRIDGE_PROFILE_GENERATION_OBSERVE_PATH_TEMPLATE, BridgeGenerationSuccessorCommitOutcomeDto,
        BridgeGenerationSuccessorCommitResponse, BridgeGenerationSuccessorObserveResponse,
    };
    use encrypted_generation_domain::inspect_generation_metadata_prelude;
    #[cfg(test)]
    use profile_platform_primitives::CorrelationId;
    use profile_platform_primitives::{GenerationId, UnixMillis};
    use session_domain::ProfileLease;
    use std::env;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex, mpsc};
    use std::thread;
    use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

    const NETWORK_POLICY_PATH_ENV: &str = "PROFILE_BRIDGE_NETWORK_POLICY_PATH";
    const PROXY_CONFIG_PATH_ENV: &str = "PROFILE_BRIDGE_PROXY_CONFIG_PATH";
    const HEARTBEAT_TRANSPORT_RETRY_MS: u64 = 1_000;
    const NATIVE_FILE_RELEASE_TIMEOUT: Duration = Duration::from_secs(120);
    const MAX_CLOSED_SYNC_ATTEMPTS: u64 = 3;
    const SAVE_HEARTBEAT_PERIOD_MS: u64 = 5_000;
    const SAVE_RECONNECT_WINDOW: Duration = Duration::from_secs(180);

    // Test observation only, confined to the invoking Sync/test thread. This
    // cannot become a second retry or generation-state authority.
    #[cfg(test)]
    thread_local! {
        static READY_SYNC_SNAPSHOT_STARTS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
        // Only an explicitly armed, disposable #[ignore] Rust test can
        // suppress one response AFTER the signed real Commit returned 2xx.
        static TEST_LOST_COMMIT_ACK: std::cell::RefCell<Option<TestLostCommitAckScope>> =
            const { std::cell::RefCell::new(None) };
    }

    #[cfg(test)]
    struct TestLostCommitAckScope {
        root: PathBuf,
        tenant: String,
        profile: String,
        proved: bool,
        commit_attempts: usize,
        observe_attempts: usize,
    }

    /// The scope is per Rust test thread, never an installed-runtime switch.
    /// Drop clears the fault even if a physical test fails or panics.
    #[cfg(test)]
    struct TestLostCommitAckArm;

    #[cfg(test)]
    impl TestLostCommitAckArm {
        fn arm(
            root: &MaterializationRoot,
            intent: &crate::generation_initialization::InitialProfileOpen,
        ) -> Result<Self, &'static str> {
            TEST_LOST_COMMIT_ACK.with(|slot| {
                let mut scope = slot.borrow_mut();
                if scope.is_some() {
                    return Err("nested K1 lost-ACK physical test scope");
                }
                *scope = Some(TestLostCommitAckScope {
                    root: root.path().to_path_buf(),
                    tenant: intent.tenant_id.as_str().to_owned(),
                    profile: intent.profile_id.as_str().to_owned(),
                    proved: false,
                    commit_attempts: 0,
                    observe_attempts: 0,
                });
                Ok(Self)
            })
        }

        fn proved(&self) -> bool {
            TEST_LOST_COMMIT_ACK
                .with(|slot| slot.borrow().as_ref().is_some_and(|scope| scope.proved))
        }
    }

    #[cfg(test)]
    impl Drop for TestLostCommitAckArm {
        fn drop(&mut self) {
            TEST_LOST_COMMIT_ACK.with(|slot| {
                slot.borrow_mut().take();
            });
        }
    }

    #[cfg(test)]
    struct TestOnlyDropCommitAck<'a, T> {
        inner: &'a mut T,
        commit_path: String,
        observe_path: String,
        commits: usize,
        observes: usize,
        masked_successful_ack: bool,
        observed_active_exact: bool,
    }

    #[cfg(test)]
    impl<'a, T> TestOnlyDropCommitAck<'a, T> {
        fn new(
            inner: &'a mut T,
            tenant: &profile_platform_primitives::TenantId,
            profile: &profile_platform_primitives::ProfileId,
        ) -> Self {
            let scoped = |template: &str| {
                template
                    .replace("{tenantId}", tenant.as_str())
                    .replace("{profileId}", profile.as_str())
            };
            Self {
                inner,
                commit_path: scoped(BRIDGE_PROFILE_GENERATION_COMMIT_PATH_TEMPLATE),
                observe_path: scoped(BRIDGE_PROFILE_GENERATION_OBSERVE_PATH_TEMPLATE),
                commits: 0,
                observes: 0,
                masked_successful_ack: false,
                observed_active_exact: false,
            }
        }

        fn proved(&self) -> bool {
            self.commits == 1
                && self.observes == 1
                && self.masked_successful_ack
                && self.observed_active_exact
        }
    }

    #[cfg(test)]
    impl<T: MachineHttpPort<Error = BridgePortError>> MachineHttpPort for TestOnlyDropCommitAck<'_, T> {
        type Error = BridgePortError;

        fn request(
            &mut self,
            method: MachineHttpMethod,
            path: &str,
            correlation_id: &CorrelationId,
            body: Option<&[u8]>,
        ) -> Result<MachineHttpResponse, Self::Error> {
            if path == self.commit_path.as_str() {
                if method != MachineHttpMethod::PostJson || body.is_none() {
                    return Err(BridgePortError::InvalidResponse);
                }
                self.commits += 1;
                // Count over the ENTIRE physically armed Sync, not just one
                // adapter instance: a later Sync retry must not create a
                // fresh wrapper and accidentally transmit a second Commit.
                let globally_first = TEST_LOST_COMMIT_ACK.with(|slot| {
                    slot.borrow_mut().as_mut().is_none_or(|scope| {
                        scope.commit_attempts += 1;
                        if scope.commit_attempts != 1 {
                            scope.proved = false;
                            return false;
                        }
                        true
                    })
                });
                if self.commits != 1 || !globally_first {
                    // Refuse even to send an unsafe duplicate mutation.
                    return Err(BridgePortError::InvalidResponse);
                }
                let applied = self.inner.request(method, path, correlation_id, body)?;
                if (200..300).contains(&applied.status())
                    && matches!(
                        serde_json::from_slice::<BridgeGenerationSuccessorCommitResponse>(
                            applied.body(),
                        ),
                        Ok(BridgeGenerationSuccessorCommitResponse {
                            outcome: BridgeGenerationSuccessorCommitOutcomeDto::Activated,
                        })
                    )
                {
                    self.masked_successful_ack = true;
                    return Err(BridgePortError::Unavailable);
                }
                // A rejected/invalid Commit may not be disguised as applied.
                return Ok(applied);
            }
            if path == self.observe_path.as_str() {
                if method != MachineHttpMethod::PostJson {
                    return Err(BridgePortError::InvalidResponse);
                }
                self.observes += 1;
                let globally_first = TEST_LOST_COMMIT_ACK.with(|slot| {
                    slot.borrow_mut().as_mut().is_none_or(|scope| {
                        scope.observe_attempts += 1;
                        if scope.observe_attempts != 1 || scope.commit_attempts != 1 {
                            scope.proved = false;
                            return false;
                        }
                        true
                    })
                });
                if self.observes != 1 || !globally_first {
                    return Err(BridgePortError::InvalidResponse);
                }
                let observed = self.inner.request(method, path, correlation_id, body)?;
                self.observed_active_exact = (200..300).contains(&observed.status())
                    && matches!(
                        serde_json::from_slice::<BridgeGenerationSuccessorObserveResponse>(
                            observed.body(),
                        ),
                        Ok(BridgeGenerationSuccessorObserveResponse {
                            active_exact: true,
                            ..
                        })
                    );
                return Ok(observed);
            }
            self.inner.request(method, path, correlation_id, body)
        }
    }

    #[cfg(test)]
    #[allow(clippy::too_many_arguments)]
    fn publish_with_scoped_test_ack_loss(
        intent: &crate::generation_initialization::InitialProfileOpen,
        root: &MaterializationRoot,
        base: &profile_platform_primitives::GenerationId,
        candidate: &profile_platform_primitives::GenerationId,
        encrypted: &crate::generation_snapshot::ClosedProfileEncryptedStream,
        lease: &ProfileLease,
        coordinator: &SharedControlPlaneCoordinator<WindowsApplicationSessionHttp>,
        transport: &mut WindowsApplicationSessionHttp,
        upload: &mut WindowsSignedGenerationObjectPut,
    ) -> Result<(), ShippingControlPlaneError> {
        let armed = TEST_LOST_COMMIT_ACK.with(|slot| {
            slot.borrow().as_ref().is_some_and(|scope| {
                scope.root.as_path() == root.path()
                    && scope.tenant == intent.tenant_id.as_str()
                    && scope.profile == intent.profile_id.as_str()
            })
        });
        if !armed {
            return publish_closed_streamed_successor(
                &intent.tenant_id,
                &intent.profile_id,
                base,
                candidate,
                encrypted,
                lease,
                coordinator,
                transport,
                upload,
            );
        }
        let mut masked =
            TestOnlyDropCommitAck::new(transport, &intent.tenant_id, &intent.profile_id);
        let result = publish_closed_streamed_successor(
            &intent.tenant_id,
            &intent.profile_id,
            base,
            candidate,
            encrypted,
            lease,
            coordinator,
            &mut masked,
            upload,
        );
        let proved = masked.proved();
        TEST_LOST_COMMIT_ACK.with(|slot| {
            if let Some(scope) = slot.borrow_mut().as_mut() {
                scope.proved = proved && scope.commit_attempts == 1 && scope.observe_attempts == 1;
            }
        });
        if !proved {
            return Err(ShippingControlPlaneError::InvalidResponse);
        }
        result
    }

    /// Fast, provider-free proof that the physical-test adapter hides ONLY
    /// one valid 2xx Commit ACK after forwarding the real typed request.
    #[cfg(test)]
    #[test]
    fn test_only_lost_commit_ack_port_forwards_then_masks_one_valid_receipt()
    -> Result<(), Box<dyn std::error::Error>> {
        struct Port {
            requests: Vec<String>,
            commit_response: MachineHttpResponse,
            observe_active_exact: bool,
        }

        impl MachineHttpPort for Port {
            type Error = BridgePortError;

            fn request(
                &mut self,
                _method: MachineHttpMethod,
                path: &str,
                _correlation_id: &CorrelationId,
                _body: Option<&[u8]>,
            ) -> Result<MachineHttpResponse, Self::Error> {
                self.requests.push(path.to_owned());
                if path.ends_with("/generation-successor/commit") {
                    return Ok(self.commit_response.clone());
                }
                if path.ends_with("/generation-successor/observe") {
                    return Ok(MachineHttpResponse::new(
                        200,
                        if self.observe_active_exact {
                            br#"{"activeExact":true}"#.to_vec()
                        } else {
                            br#"{"activeExact":false}"#.to_vec()
                        },
                    ));
                }
                Err(BridgePortError::InvalidResponse)
            }
        }

        let tenant = profile_platform_primitives::TenantId::parse("tenant_k1_port")?;
        let profile = profile_platform_primitives::ProfileId::parse("profile_k1_port")?;
        let correlation = CorrelationId::parse("corr_k1_ack_loss")?;
        let mut port = Port {
            requests: Vec::new(),
            commit_response: MachineHttpResponse::new(200, br#"{"outcome":"ACTIVATED"}"#.to_vec()),
            observe_active_exact: true,
        };
        let mut scoped = TestOnlyDropCommitAck::new(&mut port, &tenant, &profile);
        let commit = scoped.commit_path.clone();
        let observe = scoped.observe_path.clone();
        assert_eq!(
            scoped.request(
                MachineHttpMethod::PostJson,
                &commit,
                &correlation,
                Some(b"{}")
            ),
            Err(BridgePortError::Unavailable),
            "valid real 2xx response must be suppressed after the request"
        );
        let observed = scoped.request(
            MachineHttpMethod::PostJson,
            &observe,
            &correlation,
            Some(b"{}"),
        )?;
        assert_eq!(observed.body(), br#"{"activeExact":true}"#);
        assert!(scoped.proved());
        assert_eq!(
            scoped.request(
                MachineHttpMethod::PostJson,
                &commit,
                &correlation,
                Some(b"{}")
            ),
            Err(BridgePortError::InvalidResponse),
            "second Commit must never reach the signed machine port"
        );
        drop(scoped);
        assert_eq!(port.requests, vec![commit.clone(), observe.clone()]);
        for rejected in [
            MachineHttpResponse::new(200, br#"{"outcome":"ALREADY_ACTIVE"}"#.to_vec()),
            MachineHttpResponse::new(503, b"temporarily unavailable".to_vec()),
        ] {
            let mut port = Port {
                requests: Vec::new(),
                commit_response: rejected.clone(),
                observe_active_exact: true,
            };
            let mut scoped = TestOnlyDropCommitAck::new(&mut port, &tenant, &profile);
            assert_eq!(
                scoped.request(
                    MachineHttpMethod::PostJson,
                    &commit,
                    &correlation,
                    Some(b"{}")
                ),
                Ok(rejected),
                "only a newly ACTIVATED successful Commit may be masked"
            );
            assert!(!scoped.proved());
            drop(scoped);
            assert_eq!(port.requests, vec![commit.clone()]);
        }
        let mut false_observation = Port {
            requests: Vec::new(),
            commit_response: MachineHttpResponse::new(200, br#"{"outcome":"ACTIVATED"}"#.to_vec()),
            observe_active_exact: false,
        };
        let mut scoped = TestOnlyDropCommitAck::new(&mut false_observation, &tenant, &profile);
        assert_eq!(
            scoped.request(
                MachineHttpMethod::PostJson,
                &commit,
                &correlation,
                Some(b"{}")
            ),
            Err(BridgePortError::Unavailable)
        );
        assert_eq!(
            scoped
                .request(
                    MachineHttpMethod::PostJson,
                    &observe,
                    &correlation,
                    Some(b"{}")
                )?
                .body(),
            br#"{"activeExact":false}"#
        );
        assert!(
            !scoped.proved(),
            "only a positive exact observation proves the masked ACK"
        );
        Ok(())
    }

    /// A retry creates a NEW publisher/port adapter. Its local counter starts
    /// at zero, but the original per-thread K1 scope MUST still reject Commit.
    #[cfg(test)]
    #[test]
    fn test_only_lost_commit_ack_scope_blocks_second_wrapper_commit()
    -> Result<(), Box<dyn std::error::Error>> {
        use crate::generation_initialization::{InitialProfileOpen, InitialProfileStatus};
        use profile_platform_primitives::{ActorId, ProfileId, TenantId};

        #[derive(Default)]
        struct Port {
            requests: Vec<String>,
        }

        impl MachineHttpPort for Port {
            type Error = BridgePortError;

            fn request(
                &mut self,
                _method: MachineHttpMethod,
                path: &str,
                _correlation_id: &CorrelationId,
                _body: Option<&[u8]>,
            ) -> Result<MachineHttpResponse, Self::Error> {
                self.requests.push(path.to_owned());
                if path.ends_with("/generation-successor/commit") {
                    return Ok(MachineHttpResponse::new(
                        200,
                        br#"{"outcome":"ACTIVATED"}"#.to_vec(),
                    ));
                }
                if path.ends_with("/generation-successor/observe") {
                    return Ok(MachineHttpResponse::new(
                        200,
                        br#"{"activeExact":true}"#.to_vec(),
                    ));
                }
                Err(BridgePortError::InvalidResponse)
            }
        }

        let directory = tempfile::tempdir()?;
        let root = MaterializationRoot::open_or_create(directory.path())?;
        let intent = InitialProfileOpen {
            tenant_id: TenantId::parse("tenant_k1_scope_retry")?,
            actor_id: ActorId::parse("actor_k1_scope_retry")?,
            profile_id: ProfileId::parse("profile_k1_scope_retry")?,
            expected_version: 1,
            status: InitialProfileStatus::Ready,
        };
        let correlation = CorrelationId::parse("corr_k1_scope_retry")?;
        let armed = TestLostCommitAckArm::arm(&root, &intent)?;
        let mut port = Port::default();
        let mut first =
            TestOnlyDropCommitAck::new(&mut port, &intent.tenant_id, &intent.profile_id);
        let commit = first.commit_path.clone();
        let observe = first.observe_path.clone();
        assert_eq!(
            first.request(
                MachineHttpMethod::PostJson,
                &commit,
                &correlation,
                Some(b"{}")
            ),
            Err(BridgePortError::Unavailable)
        );
        assert_eq!(
            first
                .request(
                    MachineHttpMethod::PostJson,
                    &observe,
                    &correlation,
                    Some(b"{}")
                )?
                .status(),
            200
        );
        assert!(first.proved());
        drop(first);
        // Simulate the publish helper recording the first verified success.
        TEST_LOST_COMMIT_ACK.with(|slot| {
            slot.borrow_mut().as_mut().expect("armed K1 scope").proved = true;
        });
        assert!(armed.proved());
        let requests_before_retry = port.requests.clone();
        assert_eq!(requests_before_retry, vec![commit.clone(), observe]);

        let mut second =
            TestOnlyDropCommitAck::new(&mut port, &intent.tenant_id, &intent.profile_id);
        assert_eq!(
            second.request(
                MachineHttpMethod::PostJson,
                &commit,
                &correlation,
                Some(b"{}")
            ),
            Err(BridgePortError::InvalidResponse),
            "a second wrapper may not transmit a second signed Commit"
        );
        assert!(!second.proved());
        drop(second);
        assert_eq!(
            port.requests, requests_before_retry,
            "no second network call"
        );
        assert!(
            !armed.proved(),
            "duplicate attempt must invalidate K1 proof"
        );
        Ok(())
    }

    /// A scoped helper for the existing one-shot Sync's long native-seal/R2-PUT path.
    /// It shares that Sync's coordinator cursor; it creates no second writer or
    /// persisted state. Dropping the scope joins the heartbeat before exit.
    #[derive(Default)]
    struct NativeActivityState {
        phase: Option<NativeActivity>,
        revision: u64,
    }

    /// The one existing lease owner reports native milestones. Updating a
    /// milestone never waits for cloud I/O or becomes launch authority.
    /// The existing renewal cadence carries the latest report; there is no
    /// additional network traffic just for diagnostics.
    #[derive(Clone, Default)]
    struct NativeActivityReporter {
        current: Arc<Mutex<NativeActivityState>>,
    }

    impl NativeActivityReporter {
        fn set(&self, next: Option<NativeActivity>) {
            if let Ok(mut current) = self.current.lock()
                && current.phase != next
            {
                current.phase = next;
                current.revision = current.revision.saturating_add(1);
            }
        }

        fn activity(&self) -> Option<NativeActivity> {
            self.current.lock().ok().and_then(|current| current.phase)
        }

        fn ready_callback(
            &self,
            opening: NativeActivity,
            ready: NativeActivity,
        ) -> crate::local_browser_open::NativeReadyObservation {
            // An old stderr reader can outlive a closed driver pipe. Bind its
            // one-shot Ready to the exact native attempt, even if a subsequent
            // attempt has the same Reopening phase.
            let revision = self.current.lock().ok().map(|current| current.revision);
            let reporter = self.clone();
            Box::new(move || {
                if let Ok(mut current) = reporter.current.lock()
                    && Some(current.revision) == revision
                    && current.phase == Some(opening)
                {
                    current.phase = Some(ready);
                    current.revision = current.revision.saturating_add(1);
                }
            })
        }

        fn closed(&self, result: &Result<(), crate::local_browser_open::LocalOpenError>) {
            self.set(result.is_ok().then_some(NativeActivity::Saving));
        }
    }

    #[cfg(test)]
    #[test]
    fn native_activity_reports_verified_milestones_without_reopening_on_late_ready() {
        let activity = NativeActivityReporter::default();
        activity.set(Some(NativeActivity::Opening));
        let ready = activity.ready_callback(NativeActivity::Opening, NativeActivity::BrowserOpen);
        ready();
        assert_eq!(activity.activity(), Some(NativeActivity::BrowserOpen));
        activity.closed(&Ok(()));
        assert_eq!(activity.activity(), Some(NativeActivity::Saving));
        activity.set(Some(NativeActivity::Reopening));
        let late = activity.ready_callback(
            NativeActivity::Reopening,
            NativeActivity::BrowserOpenDuringSave,
        );
        activity.closed(&Ok(()));
        activity.set(Some(NativeActivity::Reopening));
        late();
        assert_eq!(activity.activity(), Some(NativeActivity::Reopening));
        let ready = activity.ready_callback(
            NativeActivity::Reopening,
            NativeActivity::BrowserOpenDuringSave,
        );
        ready();
        assert_eq!(
            activity.activity(),
            Some(NativeActivity::BrowserOpenDuringSave)
        );
        activity.closed(&Err(
            crate::local_browser_open::LocalOpenError::BrowserNotClosedCleanly,
        ));
        assert_eq!(activity.activity(), None);
    }

    struct RetainedSaveHeartbeat {
        stop: mpsc::Sender<()>,
        activity: NativeActivityReporter,
        thread: Option<thread::JoinHandle<()>>,
        healthy: Arc<AtomicBool>,
        interruption: Arc<Mutex<Option<HttpFailure>>>,
    }

    impl RetainedSaveHeartbeat {
        fn start(
            coordinator: SharedControlPlaneCoordinator<WindowsApplicationSessionHttp>,
            lease: ProfileLease,
        ) -> Self {
            let (stop, receiver) = mpsc::channel();
            let activity = NativeActivityReporter::default();
            let reporter = activity.clone();
            let healthy = Arc::new(AtomicBool::new(true));
            let observed = Arc::clone(&healthy);
            let interruption = Arc::new(Mutex::new(None));
            let failure = Arc::clone(&interruption);
            let thread = thread::spawn(move || {
                while matches!(
                    receiver.recv_timeout(Duration::from_millis(SAVE_HEARTBEAT_PERIOD_MS)),
                    Err(mpsc::RecvTimeoutError::Timeout)
                ) {
                    match (coordinator.runtime_timing(), now()) {
                        (Ok(timing), Ok(observed_at))
                            if safe_reconnect_writer_window(
                                timing.idle_expires_at_ms(),
                                timing.hard_expires_at_ms(),
                                observed_at,
                            ) => {}
                        _ => {
                            observed.store(false, Ordering::Release);
                            return;
                        }
                    }
                    // One exact-key retry on transport uncertainty only.
                    // The shared coordinator retains the same command and
                    // proves a replay against fresh DO state; no guessed
                    // authority or second sequence is ever minted.
                    let phase = reporter.activity();
                    let (acknowledged, connection_failure) = observe_connection(None, || {
                        match coordinator.renew_native_lease(&lease, phase) {
                            Ok(()) => true,
                            Err(
                                ShippingControlPlaneError::Transport
                                | ShippingControlPlaneError::HttpServerUncertain,
                            ) => {
                                thread::sleep(Duration::from_millis(HEARTBEAT_TRANSPORT_RETRY_MS));
                                matches!(
                                    (coordinator.runtime_timing(), now()),
                                    (Ok(timing), Ok(observed_at))
                                        if safe_reconnect_writer_window(
                                            timing.idle_expires_at_ms(),
                                            timing.hard_expires_at_ms(),
                                            observed_at,
                                        )
                                ) && coordinator.renew_native_lease(&lease, phase).is_ok()
                            }
                            Err(_) => false,
                        }
                    });
                    // Only confirmed authority permits the ongoing Save to
                    // finish; the original native checkpoint always survives.
                    if !acknowledged {
                        if let Ok(mut slot) = failure.lock() {
                            *slot = connection_failure;
                        }
                        observed.store(false, Ordering::Release);
                        eprintln!(
                            "P3_SAVE_HEARTBEAT=NOT_CONFIRMED;NEXT_SAFE_STEP=PRESERVE_LOCAL_BYTES"
                        );
                        return;
                    }
                }
            });
            Self {
                stop,
                activity,
                thread: Some(thread),
                healthy,
                interruption,
            }
        }

        fn is_healthy(&self) -> bool {
            self.healthy.load(Ordering::Acquire)
        }
    }

    impl Drop for RetainedSaveHeartbeat {
        fn drop(&mut self) {
            let _ = self.stop.send(());
            if let Some(task) = self.thread.take() {
                let _ = task.join();
            }
        }
    }

    /// One exact Coordinator cursor for a DRAFT or READY native session and
    /// its final closed Save. Explicit recovery uses the same acquisition owner.
    struct ProfileSessionLease {
        coordinator: SharedControlPlaneCoordinator<WindowsApplicationSessionHttp>,
        lease: ProfileLease,
        heartbeat: Option<RetainedSaveHeartbeat>,
        reopen_runtime: Option<(PathBuf, WindowsApplicationSessionHttp)>,
        release_attempted: bool,
    }

    impl ProfileSessionLease {
        fn acquire(
            intent: &InitialProfileOpen,
            device: &profile_platform_primitives::DeviceId,
            generation: &GenerationId,
            transport: &mut WindowsApplicationSessionHttp,
        ) -> Result<Self, ClosedReadySyncError> {
            let actor = profile_platform_primitives::ActorContext::new(
                profile_platform_primitives::TenantScope::new(intent.tenant_id.clone()),
                intent.actor_id.clone(),
                profile_platform_primitives::CorrelationId::parse("corr_ready_profile_owner")
                    .map_err(|_| ())?,
            );
            let claim = reauthorize_current_ready_generation(intent, &actor, device, transport)
                .map_err(classify_prepare_refusal)?;
            let mut enrollment = ControlPlaneEnrollment::new(transport.clone());
            let enrolled = enrollment
                .redeem_claim(&claim, device, now().map_err(|_| ())?)
                .map_err(classify_control_plane_refusal)?;
            if enrolled.actor().actor_id() != actor.actor_id()
                || enrolled.actor().tenant_scope().tenant_id() != actor.tenant_scope().tenant_id()
                || enrolled.profile_id() != &intent.profile_id
                || enrolled.generation_id() != generation
            {
                return Err(ClosedReadySyncError::VersionConflict);
            }
            Self::claim(
                intent,
                enrolled.actor(),
                device,
                enrolled.launch_intent_id(),
                transport,
            )
        }

        fn acquire_draft(
            intent: &InitialProfileOpen,
            device: &profile_platform_primitives::DeviceId,
            transport: &mut WindowsApplicationSessionHttp,
        ) -> Result<Self, ClosedReadySyncError> {
            let actor = profile_platform_primitives::ActorContext::new(
                profile_platform_primitives::TenantScope::new(intent.tenant_id.clone()),
                intent.actor_id.clone(),
                profile_platform_primitives::CorrelationId::parse("corr_draft_profile_owner")
                    .map_err(|_| ())?,
            );
            let launch = request_draft_open(intent, transport).map_err(classify_prepare_refusal)?;
            Self::claim(intent, &actor, device, &launch, transport)
        }

        fn claim(
            intent: &InitialProfileOpen,
            actor: &profile_platform_primitives::ActorContext,
            device: &profile_platform_primitives::DeviceId,
            launch: &profile_platform_primitives::LaunchIntentId,
            transport: &mut WindowsApplicationSessionHttp,
        ) -> Result<Self, ClosedReadySyncError> {
            let mut coordinator =
                SharedControlPlaneCoordinator::new(ControlPlaneCoordinator::new(transport.clone()));
            let lease = coordinator
                .claim_launch_intent(actor, &intent.profile_id, device, launch)
                .map_err(classify_control_plane_refusal)?;
            let heartbeat = RetainedSaveHeartbeat::start(coordinator.clone(), lease.clone());
            Ok(Self {
                coordinator,
                lease,
                heartbeat: Some(heartbeat),
                reopen_runtime: None,
                release_attempted: false,
            })
        }

        fn report_activity(&self, activity: NativeActivity) {
            if let Some(heartbeat) = &self.heartbeat {
                heartbeat.activity.set(Some(activity));
            }
        }

        fn initial_writer(&self) -> InitialGenerationWriter {
            InitialGenerationWriter {
                session_id: self.lease.session_id().as_str().to_owned(),
                epoch: self.lease.epoch(),
                fencing_token: self.lease.fencing_token().as_str().to_owned(),
            }
        }

        fn is_healthy(&self) -> bool {
            confirmed_lease_window(
                &self.coordinator,
                self.heartbeat
                    .as_ref()
                    .is_some_and(RetainedSaveHeartbeat::is_healthy),
            )
        }

        // Only a failed Save authority check may import the terminal failure
        // of this exact retained heartbeat, never an unrelated request.
        fn save_is_healthy(&self) -> bool {
            let healthy = self.is_healthy();
            if !healthy {
                let interruption = self.heartbeat.as_ref().and_then(|heartbeat| {
                    heartbeat.interruption.lock().ok().and_then(|slot| *slot)
                });
                record_connection_interruption(interruption);
            }
            healthy
        }

        fn finish_without_browser_use(mut self) -> Result<(), ClosedReadySyncError> {
            if !self.is_healthy() {
                return Err(ClosedReadySyncError::Unconfirmed);
            }
            drop(self.heartbeat.take());
            self.release_attempted = true;
            self.coordinator
                .close_without_browser_use(&self.lease)
                .map_err(classify_control_plane_refusal)
        }

        fn finish(&mut self, confirmed: bool) -> Result<(), ClosedReadySyncError> {
            let confirmed = confirmed && self.save_is_healthy();
            drop(self.heartbeat.take());
            self.release_attempted = true;
            if confirmed {
                self.coordinator.close_confirmed_save(&self.lease)
            } else {
                self.coordinator.close_lease(&self.lease)
            }
            .map_err(classify_control_plane_refusal)?;
            if confirmed {
                Ok(())
            } else {
                Err(ClosedReadySyncError::Unconfirmed)
            }
        }

        // Native Close and reopen quiescence have already been proved.
        // Keep the exact cursor, including any pending command, in memory.
        // No destructor may discard it via another offline release attempt.
        fn stop_for_reconnect(&mut self) {
            drop(self.heartbeat.take());
            self.release_attempted = true;
        }

        fn reconcile_closed_lease(
            &self,
            intent: &InitialProfileOpen,
        ) -> Result<(), ShippingCompositionError> {
            let actor = profile_platform_primitives::ActorContext::new(
                profile_platform_primitives::TenantScope::new(intent.tenant_id.clone()),
                intent.actor_id.clone(),
                profile_platform_primitives::CorrelationId::parse("corr_closed_reconnect_owner")
                    .map_err(|_| ShippingCompositionError::Configuration)?,
            );
            self.coordinator
                .reconcile_closed_lease(&actor, &self.lease)
                .map_err(classify_control_plane_refusal)
                .map_err(closed_ready_error)
        }
    }

    impl Drop for ProfileSessionLease {
        fn drop(&mut self) {
            drop(self.heartbeat.take());
            if !self.release_attempted {
                // A failed native launch/Save cannot prove a clean transfer.
                // The DO retains uncertain ownership for original-device recovery.
                let _ = self.coordinator.close_lease(&self.lease);
            }
        }
    }

    fn confirmed_lease_window(
        coordinator: &SharedControlPlaneCoordinator<WindowsApplicationSessionHttp>,
        heartbeat_healthy: bool,
    ) -> bool {
        heartbeat_healthy
            && matches!(
                (coordinator.runtime_timing(), now()),
                (Ok(timing), Ok(observed_at))
                    if safe_reconnect_writer_window(
                        timing.idle_expires_at_ms(),
                        timing.hard_expires_at_ms(),
                        observed_at,
                    )
            )
    }

    /// The pipe carries only a new Open request to this exact live owner.
    /// The same Coordinator cursor and native writer are reused.
    fn start_reopen_gate(
        intent: &InitialProfileOpen,
        binding: &WindowsDeviceApplicationBinding,
        root: &MaterializationRoot,
        retained: Option<&ProfileSessionLease>,
    ) -> SaveReopenGate {
        let Some(scope) = retained else {
            return SaveReopenGate::default();
        };
        let Some((runtime, transport)) = &scope.reopen_runtime else {
            return SaveReopenGate::default();
        };
        let Some(heartbeat) = &scope.heartbeat else {
            return SaveReopenGate::default();
        };
        let name = pipe_name(root, intent, binding.device_id());
        let auth_coordinator = scope.coordinator.clone();
        let auth_healthy = Arc::clone(&heartbeat.healthy);
        let auth_root = root.clone();
        let auth_intent = intent.clone();
        let mut auth_transport = transport.clone();
        let reopen_coordinator = scope.coordinator.clone();
        let reopen_healthy = Arc::clone(&heartbeat.healthy);
        let reopen_activity = heartbeat.activity.clone();
        let reopen_root = root.clone();
        let reopen_intent = intent.clone();
        let runtime = runtime.clone();
        let device = binding.device_id().clone();
        SaveReopenGate::start(
            name,
            move || {
                if !confirmed_lease_window(&auth_coordinator, auth_healthy.load(Ordering::Acquire))
                {
                    return None;
                }
                let authority = read_open_current(&auth_intent, &mut auth_transport).ok()?;
                if matches!(
                    &authority,
                    OpenCurrentAuthority::Ready {
                        device_authorized: false,
                        ..
                    }
                ) {
                    return None;
                }
                let workspace = auth_root
                    .open_profile_current(&auth_intent.tenant_id, &auth_intent.profile_id)
                    .ok()?;
                if workspace.pending_sync().is_none()
                    || !crate::local_browser_open::matches_open_current(&workspace, &authority)
                {
                    return None;
                }
                Some(authority)
            },
            move |authority| {
                let coordinator = reopen_coordinator.clone();
                let healthy = Arc::clone(&reopen_healthy);
                reopen_activity.set(Some(NativeActivity::Reopening));
                let before_launch: crate::local_browser_open::BeforeLaunch = Box::new(move || {
                    if confirmed_lease_window(&coordinator, healthy.load(Ordering::Acquire)) {
                        Ok(None)
                    } else {
                        Err(())
                    }
                });
                crate::local_browser_open::open_with_before_launch_and_after_close(
                    &reopen_root,
                    &reopen_intent,
                    &device,
                    &runtime,
                    Some(before_launch),
                    Some(reopen_activity.ready_callback(
                        NativeActivity::Reopening,
                        NativeActivity::BrowserOpenDuringSave,
                    )),
                    Some(&authority),
                    |result| reopen_activity.closed(&result),
                )
            },
        )
    }

    struct ShippingConfig {
        device_application_binding_path: PathBuf,
        control_plane_origin: String,
        materialization_root: PathBuf,
    }

    impl ShippingConfig {
        fn from_installation() -> Result<Self, ShippingCompositionError> {
            // Never silently discard restrictions left by a previous manual setup.
            // New installations select network behavior from the authenticated generation.
            if env::var_os(NETWORK_POLICY_PATH_ENV).is_some()
                || env::var_os(PROXY_CONFIG_PATH_ENV).is_some()
            {
                return Err(ShippingCompositionError::ExternalNetworkConfiguration);
            }
            let connection = crate::installed_connection::InstalledConnection::open_current()
                .map_err(ShippingCompositionError::InstalledConnection)?;
            let device_application_binding_path = connection.binding_path();
            let control_plane_origin = connection.origin().as_str().to_owned();
            let materialization_root = materialization_root_path()?;
            Ok(Self {
                device_application_binding_path,
                control_plane_origin,
                materialization_root,
            })
        }
    }

    /// Reuse the existing authenticated Profile claim/DO fence, encrypted
    /// successor writer, signed R2 PUT and D1 CAS ONLY after native Close.
    /// Ordinary browser Open remains local and never acquires this authority.
    ///
    /// This does not launch Camoufox, clone Firefox into a generation folder,
    /// introduce a daemon or replace the stable local current path.
    fn pending_descriptor_matches_current(
        pending: &PendingSyncDescriptor,
        current: &crate::generation_reopen::GenerationDownloadCapability,
    ) -> bool {
        current.generation_id() == pending.candidate_generation_id()
            && current.metadata_digest() == *pending.metadata_digest()
            && current.container_digest() == *pending.container_digest()
            && current.container_bytes() == pending.container_bytes()
    }

    /// An unmatched pending descriptor is only retryable while a read shows
    /// the PREVIOUS CURRENT. An exact candidate with conflicting metadata,
    /// or any other confirmed successor, requires explicit recovery.
    fn unmatched_pending_is_terminal_conflict(
        pending: &PendingSyncDescriptor,
        current: &crate::generation_reopen::GenerationDownloadCapability,
        base: Option<&profile_platform_primitives::GenerationId>,
    ) -> bool {
        current.generation_id() == pending.candidate_generation_id()
            || base.is_some_and(|base| current.generation_id() != base)
    }

    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    enum ClosedReadySyncError {
        Unconfirmed,
        LeaseConflict,
        ServerRejected,
        VersionConflict,
    }

    fn closed_ready_error(error: ClosedReadySyncError) -> ShippingCompositionError {
        match error {
            ClosedReadySyncError::LeaseConflict => ShippingCompositionError::SyncLeaseConflict,
            ClosedReadySyncError::ServerRejected => ShippingCompositionError::SyncServerRejected,
            ClosedReadySyncError::Unconfirmed => ShippingCompositionError::SyncUnconfirmed,
            ClosedReadySyncError::VersionConflict => ShippingCompositionError::SyncVersionConflict,
        }
    }

    fn classify_prepare_refusal(
        error: crate::generation_initialization::InitialProfileError,
    ) -> ClosedReadySyncError {
        match error {
            crate::generation_initialization::InitialProfileError::LeaseConflict => {
                ClosedReadySyncError::LeaseConflict
            }
            crate::generation_initialization::InitialProfileError::ServerRejected => {
                ClosedReadySyncError::ServerRejected
            }
            _ => ClosedReadySyncError::Unconfirmed,
        }
    }

    fn classify_control_plane_refusal(error: ShippingControlPlaneError) -> ClosedReadySyncError {
        match error {
            ShippingControlPlaneError::LaunchLeaseConflict => ClosedReadySyncError::LeaseConflict,
            ShippingControlPlaneError::HttpStatus => ClosedReadySyncError::ServerRejected,
            _ => ClosedReadySyncError::Unconfirmed,
        }
    }

    impl From<()> for ClosedReadySyncError {
        fn from(_: ()) -> Self {
            Self::Unconfirmed
        }
    }

    /// The D1 successor journal records the exact predecessor version.
    /// The CRM projection is not authoritative for recovering a committed
    /// successor after local finalization was interrupted.
    fn confirmed_successor_profile_version(
        local_profile_version: u64,
        expected_base_profile_version: u64,
    ) -> Result<u64, ClosedReadySyncError> {
        if expected_base_profile_version != local_profile_version {
            return Err(ClosedReadySyncError::VersionConflict);
        }
        expected_base_profile_version
            .checked_add(1)
            .ok_or(ClosedReadySyncError::VersionConflict)
    }

    fn rebase_local_current_after_exact_successor(
        root: &MaterializationRoot,
        tenant_id: &profile_platform_primitives::TenantId,
        profile_id: &profile_platform_primitives::ProfileId,
        device: &profile_platform_primitives::DeviceId,
        base: &profile_platform_primitives::GenerationId,
        expected_profile_version: u64,
        successor: &profile_platform_primitives::GenerationId,
        next_profile_version: u64,
        original_inventory: &crate::local_profile::GenerationInventory,
    ) -> Result<(), ClosedReadySyncError> {
        use crate::browser_execution::browser_writer_locks_absent;
        use crate::local_profile::BridgeWorkspaceLock;
        use std::fs;

        let workspace = root
            .open_profile_current(tenant_id, profile_id)
            .map_err(|_| ClosedReadySyncError::Unconfirmed)?;
        if expected_profile_version == 0
            || expected_profile_version.checked_add(1) != Some(next_profile_version)
            || workspace.base_generation_id() != Some(base)
            || workspace.profile_version() != expected_profile_version
            || workspace.pending_sync().is_some()
            || fs::read(workspace.path().join(".local-unsynced"))
                .map_err(|_| ClosedReadySyncError::Unconfirmed)?
                != b"local-unsynced-v2"
            || workspace
                .inventory()
                .map_err(|_| ClosedReadySyncError::Unconfirmed)?
                != *original_inventory
            || !matches!(browser_writer_locks_absent(&workspace), Ok(true))
        {
            return Err(ClosedReadySyncError::VersionConflict);
        }

        let guard = BridgeWorkspaceLock::acquire_or_recover_interrupted(
            &workspace,
            device,
            now()
                .map_err(|_| ClosedReadySyncError::Unconfirmed)?
                .value(),
        )
        .map_err(|_| ClosedReadySyncError::Unconfirmed)?;
        let result = (|| {
            // Re-read every local precondition while the existing exclusive
            // native workspace admission is held. Only the marker may change.
            let active = root
                .open_profile_current(tenant_id, profile_id)
                .map_err(|_| ClosedReadySyncError::Unconfirmed)?;
            if active.path() != workspace.path()
                || active.generation_id() != workspace.generation_id()
                || active.base_generation_id() != Some(base)
                || active.profile_version() != expected_profile_version
                || active.pending_sync().is_some()
                || fs::read(active.path().join(".local-unsynced"))
                    .map_err(|_| ClosedReadySyncError::Unconfirmed)?
                    != b"local-unsynced-v2"
                || active
                    .inventory()
                    .map_err(|_| ClosedReadySyncError::Unconfirmed)?
                    != *original_inventory
                || !matches!(browser_writer_locks_absent(&active), Ok(true))
            {
                return Err(ClosedReadySyncError::VersionConflict);
            }
            let rebased = root
                .update_profile_current_sync_base(&active, successor, next_profile_version)
                .map_err(|_| ClosedReadySyncError::Unconfirmed)?;
            if rebased.base_generation_id() != Some(successor)
                || rebased.profile_version() != next_profile_version
                || rebased.pending_sync().is_some()
                || rebased
                    .inventory()
                    .map_err(|_| ClosedReadySyncError::Unconfirmed)?
                    != *original_inventory
                || fs::read(rebased.path().join(".local-unsynced"))
                    .map_err(|_| ClosedReadySyncError::Unconfirmed)?
                    != b"local-unsynced-v2"
            {
                return Err(ClosedReadySyncError::Unconfirmed);
            }
            Ok(())
        })();
        let released = guard
            .release()
            .map_err(|_| ClosedReadySyncError::Unconfirmed);
        result?;
        released?;
        Ok(())
    }

    /// A previous signed PUT could have failed after sealing the exact local
    /// Prepared descriptor. An old CURRENT read alone is NEVER permission to
    /// erase it: first acquire the same fresh Coordinator authority as a
    /// normal READY Sync and obtain the existing affirmative D1 retry verdict.
    /// Under native writer admission only the local pending marker is retired;
    /// all Firefox bytes, fingerprint, base version and dirty evidence survive.
    fn clear_prepared_pending_after_proven_nonapplication(
        intent: &crate::generation_initialization::InitialProfileOpen,
        binding: &WindowsDeviceApplicationBinding,
        root: &MaterializationRoot,
        origin: &str,
        base: &profile_platform_primitives::GenerationId,
        pending: &PendingSyncDescriptor,
        retained: Option<&ProfileSessionLease>,
    ) -> Result<(), ClosedReadySyncError> {
        use crate::browser_execution::browser_writer_locks_absent;
        use crate::local_profile::BridgeWorkspaceLock;
        use crate::shipping_generation_successor_control::request_prepared_pending_retry_decision;
        use control_plane_contract::profile_generation_api::BridgeGenerationSuccessorRetryVerdict;
        use std::fs;

        if pending.is_committed() {
            return Err(ClosedReadySyncError::VersionConflict);
        }
        let application = WindowsDeviceApplication::from_system(origin.to_owned(), binding.clone())
            .map_err(|_| ClosedReadySyncError::Unconfirmed)?;
        let mut transport = application.transport();
        let owned = if retained.is_none() {
            Some(ProfileSessionLease::acquire(
                intent,
                binding.device_id(),
                base,
                &mut transport,
            )?)
        } else {
            None
        };
        let scope = retained
            .or(owned.as_ref())
            .ok_or(ClosedReadySyncError::Unconfirmed)?;
        if !scope.save_is_healthy() {
            return Err(ClosedReadySyncError::Unconfirmed);
        }
        let lease = &scope.lease;
        let coordinator = &scope.coordinator;
        let outcome = (|| -> Result<(), ClosedReadySyncError> {
            if request_prepared_pending_retry_decision(
                &intent.tenant_id,
                &intent.profile_id,
                base,
                pending,
                lease,
                &mut transport,
            )
            .map_err(|_| ClosedReadySyncError::Unconfirmed)?
                != BridgeGenerationSuccessorRetryVerdict::NotAppliedRetryable
            {
                // A registered, committed or foreign candidate is NEVER
                // discarded as a retryable upload.
                return Err(ClosedReadySyncError::VersionConflict);
            }
            let timing = coordinator
                .runtime_timing()
                .map_err(|_| ClosedReadySyncError::Unconfirmed)?;
            if !safe_reconnect_writer_window(
                timing.idle_expires_at_ms(),
                timing.hard_expires_at_ms(),
                now().map_err(|_| ClosedReadySyncError::Unconfirmed)?,
            ) {
                return Err(ClosedReadySyncError::Unconfirmed);
            }
            let workspace = root
                .open_profile_current(&intent.tenant_id, &intent.profile_id)
                .map_err(|_| ClosedReadySyncError::Unconfirmed)?;
            if workspace.profile_version() != intent.expected_version
                || workspace.base_generation_id() != Some(base)
                || workspace.pending_sync() != Some(pending)
                || fs::read(workspace.path().join(".local-unsynced"))
                    .map_err(|_| ClosedReadySyncError::Unconfirmed)?
                    != b"local-unsynced-v2"
                || !matches!(browser_writer_locks_absent(&workspace), Ok(true))
            {
                return Err(ClosedReadySyncError::VersionConflict);
            }
            let guard = BridgeWorkspaceLock::acquire_or_recover_interrupted(
                &workspace,
                binding.device_id(),
                now()
                    .map_err(|_| ClosedReadySyncError::Unconfirmed)?
                    .value(),
            )
            .map_err(|_| ClosedReadySyncError::Unconfirmed)?;
            let mutation = (|| -> Result<(), ClosedReadySyncError> {
                let active = root
                    .open_profile_current(&intent.tenant_id, &intent.profile_id)
                    .map_err(|_| ClosedReadySyncError::Unconfirmed)?;
                if active.path() != workspace.path()
                    || active.generation_id() != workspace.generation_id()
                    || active.profile_version() != intent.expected_version
                    || active.base_generation_id() != Some(base)
                    || active.pending_sync() != Some(pending)
                    || fs::read(active.path().join(".local-unsynced"))
                        .map_err(|_| ClosedReadySyncError::Unconfirmed)?
                        != b"local-unsynced-v2"
                    || !matches!(browser_writer_locks_absent(&active), Ok(true))
                {
                    return Err(ClosedReadySyncError::VersionConflict);
                }
                let cleared = root
                    .clear_profile_current_pending_sync(&active)
                    .map_err(|_| ClosedReadySyncError::Unconfirmed)?;
                if cleared.pending_sync().is_some()
                    || cleared.profile_version() != intent.expected_version
                    || cleared.base_generation_id() != Some(base)
                    || fs::read(cleared.path().join(".local-unsynced"))
                        .map_err(|_| ClosedReadySyncError::Unconfirmed)?
                        != b"local-unsynced-v2"
                {
                    return Err(ClosedReadySyncError::Unconfirmed);
                }
                Ok(())
            })();
            let released = guard
                .release()
                .map_err(|_| ClosedReadySyncError::Unconfirmed);
            mutation?;
            released?;
            Ok(())
        })();
        // The standalone recovery owner must confirm its UNCERTAIN release
        // before any new claim. A browser-lifetime lease stays live for Save.
        outcome?;
        if let Some(mut owned) = owned {
            drop(owned.heartbeat.take());
            owned.release_attempted = true;
            owned
                .coordinator
                .close_lease(&owned.lease)
                .map_err(classify_control_plane_refusal)?;
        }
        eprintln!("BRIDGE_PENDING_RETRY_D1_NONAPPLIED_CONFIRMED;LOCAL_DIRTY_PRESERVED");
        Ok(())
    }

    /// Only the Rust test executable can stop at this physical boundary.
    /// The normal installed Release contains no environment-triggered crash
    /// path. A scratch fixture previously authenticated by cold Restore and
    /// separately admitted for staging mutation is required before aborting.
    #[cfg(test)]
    fn test_only_abort_after_confirmed_commit(
        root: &MaterializationRoot,
        intent: &crate::generation_initialization::InitialProfileOpen,
    ) {
        if std::env::var("PROFILE_BRIDGE_TEST_ABORT_AFTER_CONFIRMED_COMMIT").as_deref()
            != Ok("YES_ONE_DISPOSABLE_POSTCOMMIT")
            || std::env::var("PROFILE_BRIDGE_TEST_ALLOW_STAGING_MUTATION").as_deref()
                != Ok("YES_SCOPED_DISPOSABLE_PROFILE")
            || std::env::var("PROFILE_BRIDGE_TEST_CLOSED_SYNC_PROFILE").as_deref()
                != Ok(intent.profile_id.as_str())
        {
            return;
        }
        let Some(selected_root) = std::env::var_os("PROFILE_BRIDGE_TEST_CLOSED_SYNC_ROOT") else {
            return;
        };
        if !std::fs::canonicalize(selected_root).is_ok_and(|selected| selected == root.path())
            || !physical_staging_closed_sync::is_opted_in_disposable_restore(
                root.path(),
                intent.profile_id.as_str(),
            )
        {
            return;
        }
        // D1 already confirmed the exact candidate, but the original local
        // vN, dirty marker and fsynced Prepared descriptor have not advanced.
        // The next independent Sync must observe CURRENT without PUT/Commit.
        eprintln!("TEST_ONLY_POSTCOMMIT_LOCAL_RECEIPT_INTERRUPTION;CLOUD_COMMIT_CONFIRMED");
        std::process::abort();
    }

    /// Both the digest and the later seal must use the SAME verified local
    /// base/marker. Cloud waits do not block a new native Open, so the caller
    /// supplies the held writer lock as a type-level admission witness.
    fn current_closed_ready_under_writer(
        root: &MaterializationRoot,
        intent: &crate::generation_initialization::InitialProfileOpen,
        original: &crate::local_profile::GenerationWorkspace,
        base: &profile_platform_primitives::GenerationId,
        _writer: &crate::local_profile::BridgeWorkspaceLock,
    ) -> Result<crate::local_profile::GenerationWorkspace, ()> {
        use std::fs;

        let active = root
            .open_profile_current(&intent.tenant_id, &intent.profile_id)
            .map_err(|_| ())?;
        if active.path() != original.path()
            || active.generation_id() != original.generation_id()
            || active.base_generation_id() != Some(base)
            || active.profile_version() != original.profile_version()
            || active.pending_sync().is_some()
            || fs::read(active.path().join(".local-unsynced")).map_err(|_| ())?
                != b"local-unsynced-v2"
        {
            return Err(());
        }
        Ok(active)
    }
    /// Reconcile an existing pending checkpoint against the server-selected
    /// CURRENT. Only the exact committed descriptor permits local finalization.
    /// The previous CURRENT is not evidence of nonapplication.
    fn reconcile_pending_current(
        root: &MaterializationRoot,
        workspace: &GenerationWorkspace,
        device: &profile_platform_primitives::DeviceId,
        pending: &PendingSyncDescriptor,
        current: &GenerationDownloadCapability,
    ) -> Result<Option<ClosedSaveProgress>, ClosedReadySyncError> {
        use crate::local_profile::BridgeWorkspaceLock;

        if !pending_descriptor_matches_current(pending, current) {
            if unmatched_pending_is_terminal_conflict(
                pending,
                current,
                workspace.base_generation_id(),
            ) {
                return Err(ClosedReadySyncError::VersionConflict);
            }
            return Ok(None);
        }
        let guard = BridgeWorkspaceLock::acquire_or_recover_interrupted(
            workspace,
            device,
            now().map_err(|_| ())?.value(),
        )
        .map_err(|_| ())?;
        let active = root
            .open_profile_current(workspace.tenant_id(), workspace.profile_id())
            .map_err(|_| ())?;
        let applied = (|| {
            if active.pending_sync() != Some(pending) {
                return Err(());
            }
            finish_pending_sync_under_writer(root, &active, pending).map_err(|_| ())
        })();
        let unlocked = guard.release().map_err(|_| ());
        let unchanged = applied?;
        unlocked?;
        Ok(Some(ClosedSaveProgress::from_unchanged(unchanged)))
    }

    fn sync_closed_ready_with_rebase(
        intent: &crate::generation_initialization::InitialProfileOpen,
        binding: &WindowsDeviceApplicationBinding,
        root: &MaterializationRoot,
        origin: &str,
        allow_same_device_rebase: bool,
        retained: Option<&ProfileSessionLease>,
        reopen: &mut SaveReopenGate,
    ) -> Result<ClosedSaveProgress, ClosedReadySyncError> {
        use crate::browser_execution::browser_writer_locks_absent;
        use crate::local_profile::BridgeWorkspaceLock;
        use std::fs;

        let workspace = root
            .open_profile_current(&intent.tenant_id, &intent.profile_id)
            .map_err(|_| ())?;
        if let Some(pending) = workspace.pending_sync().cloned() {
            let reader_app =
                WindowsDeviceApplication::from_system(origin.to_owned(), binding.clone())
                    .map_err(|_| ())?;
            let mut read_only =
                ControlPlaneCoordinator::for_local_current_restore(reader_app.transport());
            let current = read_only
                .download_capability(&intent.tenant_id, &intent.profile_id)
                .map_err(classify_control_plane_refusal)?;
            if let Some(progress) = reconcile_pending_current(
                root,
                &workspace,
                binding.device_id(),
                &pending,
                &current,
            )? {
                return Ok(progress);
            }
            // CURRENT still equals the original base. The exact retained
            // BPGC can be retried under the existing fenced Save authority.
            let base = workspace
                .base_generation_id()
                .ok_or(ClosedReadySyncError::VersionConflict)?;
            if current.generation_id() != base {
                return Err(ClosedReadySyncError::VersionConflict);
            }
            if let Some(encrypted) =
                ClosedProfileEncryptedStream::open_retained(&workspace, &pending, Some(base))
                    .map_err(|_| ClosedReadySyncError::Unconfirmed)?
            {
                let mut transport = reader_app.transport();
                let owned = if retained.is_none() {
                    Some(ProfileSessionLease::acquire(
                        intent,
                        binding.device_id(),
                        base,
                        &mut transport,
                    )?)
                } else {
                    None
                };
                let scope = retained
                    .or(owned.as_ref())
                    .ok_or(ClosedReadySyncError::Unconfirmed)?;
                let progress = publish_prepared_ready_snapshot(
                    intent,
                    root,
                    base,
                    &pending,
                    &encrypted,
                    scope,
                    &mut transport,
                    reopen,
                )?;
                if let Some(mut owned) = owned {
                    owned.finish(progress == ClosedSaveProgress::CurrentConfirmed)?;
                }
                return Ok(progress);
            }
            // Legacy missing spool: the existing affirmative D1 decision is
            // still required before retiring a nonapplied pending marker.
            clear_prepared_pending_after_proven_nonapplication(
                intent, binding, root, origin, base, &pending, retained,
            )?;
            // Same READY Sync under the same ClosedSyncAdmission. No alternate
            // upload path, cloud generation guess or local byte replacement.
            return sync_closed_ready_with_rebase(
                intent,
                binding,
                root,
                origin,
                allow_same_device_rebase,
                retained,
                reopen,
            );
        }
        let Some(base) = workspace.base_generation_id().cloned() else {
            // First DRAFT -> READY committed in D1, but our HTTP response or
            // local receipt update was lost. Admit only the expected single
            // Profile-version increment and exact native-byte equality with
            // the verified, server-selected CURRENT. No overwrite or N+2.
            if workspace.profile_version().checked_add(1) != Some(intent.expected_version)
                || fs::read(workspace.path().join(".local-unsynced")).map_err(|_| ())?
                    != b"local-unsynced-v2"
            {
                return Err(ClosedReadySyncError::Unconfirmed);
            }
            let application =
                WindowsDeviceApplication::from_system(origin.to_owned(), binding.clone())
                    .map_err(|_| ())?;
            let mut control =
                ControlPlaneCoordinator::for_local_current_restore(application.transport());
            let confirmed = control
                .download_capability(&intent.tenant_id, &intent.profile_id)
                .map_err(|_| ())?;
            if confirmed.generation_id() != workspace.generation_id() {
                return Err(ClosedReadySyncError::VersionConflict);
            }
            let reader = WindowsSignedGenerationObjectGet::from_system().map_err(|_| ())?;
            let mut downloader = VerifiedGenerationObjectStreamDownloader::new(reader);
            return reconcile_closed_draft_with_confirmed_current(
                root,
                &intent.tenant_id,
                &intent.profile_id,
                confirmed.generation_id(),
                intent.expected_version,
                binding.device_id(),
                now().map_err(|_| ())?.value(),
                &mut control,
                &mut downloader,
            )
            .map(|()| ClosedSaveProgress::CurrentConfirmed)
            .map_err(|_| ClosedReadySyncError::Unconfirmed);
        };
        if fs::read(workspace.path().join(".local-unsynced")).map_err(|_| ())?
            != b"local-unsynced-v2"
        {
            return Err(ClosedReadySyncError::Unconfirmed);
        }
        let device = binding.device_id();
        // Authenticated CURRENT readback is the first potentially failing
        // network request. Refuse offline/unauthorized Sync before hashing a
        // potentially large Firefox directory on every bounded retry.
        // This is the EXISTING readback, not an extra probe or R2 download.
        // Local Open can proceed during this cloud wait, so re-read the local
        // marker and hash the ACTUAL closed bytes under the native writer.
        let readback_started = Instant::now();
        let application = WindowsDeviceApplication::from_system(origin.to_owned(), binding.clone())
            .map_err(|_| ())?;
        let mut read_only =
            ControlPlaneCoordinator::for_local_current_restore(application.transport());
        let current = read_only
            .download_capability(&intent.tenant_id, &intent.profile_id)
            .map_err(|_| ())?;
        report::record_generation_phase(Stage::SyncCurrentReadback, readback_started);

        // Retry diagnostics only: identify a native snapshot attempt without
        // granting any Sync or filesystem authority.
        #[cfg(test)]
        READY_SYNC_SNAPSHOT_STARTS.with(|count| count.set(count.get() + 1));
        report::record_current(
            Stage::SyncSnapshot,
            Outcome::Started,
            Cloud::Unknown,
            Cause::None,
            0,
        );
        let snapshot_started = Instant::now();
        let lock = BridgeWorkspaceLock::acquire_or_recover_interrupted(
            &workspace,
            device,
            now().map_err(|_| ())?.value(),
        )
        .map_err(|_| ())?;
        let captured = (|| {
            let workspace =
                current_closed_ready_under_writer(root, intent, &workspace, &base, &lock)?;
            if !matches!(browser_writer_locks_absent(&workspace), Ok(true)) {
                return Err(());
            }
            let inventory = workspace.inventory().map_err(|_| ())?;
            let (bytes, digest) =
                digest_closed_workspace_streaming(&workspace, &inventory).map_err(|_| ())?;
            Ok((inventory, bytes, digest))
        })();
        let unlock = lock.release().map_err(|_| ());
        let (original_inventory, plaintext_bytes, digest) = captured?;
        unlock?;
        report::record_generation_phase(Stage::SyncSnapshot, snapshot_started);
        let candidate =
            closed_current_candidate_id(&intent.tenant_id, &intent.profile_id, &base, digest)
                .map_err(|_| ())?;

        // Derive the candidate from the original local base and closed bytes.
        // An exact candidate is reconciled only after same-device D1 proof and
        // a full native-byte comparison. A different direct same-device
        // successor permits only a marker rebase before Syncing preserved bytes.
        // The same device-bound application session serves the readback above
        // and later authoritative Sync calls. Server D1/Coordinator checks
        // still reauthorize every write; this early CURRENT can be stale.
        if current.generation_id() == &candidate {
            // Even an exact local candidate is finalized only when the
            // current actor/device owns the exact direct D1 successor.
            let mut observation_transport = application.transport();
            let expected_base_version = observe_current_successor_profile_version(
                &intent.tenant_id,
                &intent.profile_id,
                &base,
                &current,
                &mut observation_transport,
            )
            .map_err(|_| ClosedReadySyncError::Unconfirmed)?
            .ok_or(ClosedReadySyncError::VersionConflict)?;
            let next_version = confirmed_successor_profile_version(
                workspace.profile_version(),
                expected_base_version,
            )?;
            let reader = WindowsSignedGenerationObjectGet::from_system().map_err(|_| ())?;
            let mut downloader = VerifiedGenerationObjectStreamDownloader::new(reader);
            return reconcile_closed_ready_with_confirmed_current(
                root,
                &intent.tenant_id,
                &intent.profile_id,
                &candidate,
                &base,
                next_version,
                binding.device_id(),
                now().map_err(|_| ())?.value(),
                &mut read_only,
                &mut downloader,
            )
            .map(|()| ClosedSaveProgress::CurrentConfirmed)
            .map_err(|_| ClosedReadySyncError::Unconfirmed);
        }
        if current.generation_id() != &base {
            if !allow_same_device_rebase {
                return Err(ClosedReadySyncError::VersionConflict);
            }
            // The only recoverable newer CURRENT is the exact direct
            // INTERACTIVE_LAUNCH successor committed by this actor/device
            // from this local base at this exact local profile version.
            let mut observation_transport = application.transport();
            let expected_base_version = observe_current_successor_profile_version(
                &intent.tenant_id,
                &intent.profile_id,
                &base,
                &current,
                &mut observation_transport,
            )
            .map_err(|_| ClosedReadySyncError::Unconfirmed)?
            .ok_or(ClosedReadySyncError::VersionConflict)?;
            let next_version = confirmed_successor_profile_version(
                workspace.profile_version(),
                expected_base_version,
            )?;
            rebase_local_current_after_exact_successor(
                root,
                &intent.tenant_id,
                &intent.profile_id,
                device,
                &base,
                expected_base_version,
                current.generation_id(),
                next_version,
                &original_inventory,
            )?;
            // Re-enter the SAME Sync owner once, now based on the exact
            // verified CURRENT. All browser bytes and LOCAL_UNSYNCED remain.
            let mut rebased_intent = intent.clone();
            rebased_intent.status = InitialProfileStatus::Ready;
            rebased_intent.expected_version = next_version;
            return sync_closed_ready_with_rebase(
                &rebased_intent,
                binding,
                root,
                origin,
                false,
                retained,
                reopen,
            );
        }
        // If CURRENT is still our original base, no exact successor exists
        // to reconcile. Only then may the current CRM projection's version
        // admit a new Sync attempt.
        if workspace.profile_version() != intent.expected_version {
            return Err(ClosedReadySyncError::Unconfirmed);
        }

        let admission_started = Instant::now();
        let mut transport = application.transport();
        let owned = if retained.is_none() {
            Some(ProfileSessionLease::acquire(
                intent,
                device,
                &base,
                &mut transport,
            )?)
        } else {
            None
        };
        let scope = retained
            .or(owned.as_ref())
            .ok_or(ClosedReadySyncError::Unconfirmed)?;
        if !scope.save_is_healthy() {
            return Err(ClosedReadySyncError::Unconfirmed);
        }
        scope.report_activity(NativeActivity::Saving);
        let coordinator = &scope.coordinator;
        report::record_generation_phase(Stage::SyncAdmission, admission_started);
        let prepared = (|| {
            let material_started = Instant::now();
            let mut sealer = coordinator.clone();
            let material = sealer
                .admit_write(
                    &intent.tenant_id,
                    &intent.profile_id,
                    &base,
                    &candidate,
                    digest,
                )
                .map_err(|_| ())?;
            report::record_generation_phase(Stage::SyncWriteAdmission, material_started);
            // Network/key service does not hold the local admission. Only the
            // ORIGINAL closed folder is read for the streaming BPGC seal.
            let seal_started = Instant::now();
            let lock = BridgeWorkspaceLock::acquire_or_recover_interrupted(
                &workspace,
                device,
                now().map_err(|_| ())?.value(),
            )
            .map_err(|_| ())?;
            let encrypted = (|| {
                let workspace =
                    current_closed_ready_under_writer(root, intent, &workspace, &base, &lock)?;
                if !matches!(browser_writer_locks_absent(&workspace), Ok(true)) {
                    return Err(());
                }
                let encrypted = seal_closed_workspace_streaming(
                    &workspace,
                    &original_inventory,
                    &candidate,
                    Some(&base),
                    material,
                    plaintext_bytes,
                    digest,
                )
                .map_err(|_| ())?;
                let pending = PendingSyncDescriptor::new(
                    candidate.clone(),
                    encrypted.metadata_digest(),
                    encrypted.container_digest(),
                    encrypted.container_bytes(),
                    digest,
                    plaintext_bytes,
                )
                .map_err(|_| ())?;
                root.set_profile_current_pending_sync(&workspace, pending.clone())
                    .map_err(|_| ())?;
                Ok((encrypted, pending))
            })();
            let unlock = lock.release().map_err(|_| ());
            let (encrypted, pending) = encrypted?;
            unlock?;
            report::record_generation_phase(Stage::SyncContainerWrite, seal_started);
            Ok::<_, ClosedReadySyncError>((encrypted, pending))
        })()?;
        let (encrypted, pending) = prepared;
        let progress = publish_prepared_ready_snapshot(
            intent,
            root,
            &base,
            &pending,
            &encrypted,
            scope,
            &mut transport,
            reopen,
        )?;
        if let Some(mut owned) = owned {
            owned.finish(progress == ClosedSaveProgress::CurrentConfirmed)?;
        }
        Ok(progress)
    }

    /// One exact publication/receipt owner for a freshly sealed or recovered
    /// READY pending object. No native reads are required for an exact retry.
    #[allow(clippy::too_many_arguments)]
    fn publish_prepared_ready_snapshot(
        intent: &InitialProfileOpen,
        root: &MaterializationRoot,
        base: &GenerationId,
        pending: &PendingSyncDescriptor,
        encrypted: &ClosedProfileEncryptedStream,
        scope: &ProfileSessionLease,
        transport: &mut WindowsApplicationSessionHttp,
        reopen: &mut SaveReopenGate,
    ) -> Result<ClosedSaveProgress, ClosedReadySyncError> {
        use crate::browser_execution::browser_writer_locks_absent;
        use crate::local_profile::BridgeWorkspaceLock;

        if !scope.save_is_healthy() {
            return Err(ClosedReadySyncError::Unconfirmed);
        }
        scope.report_activity(NativeActivity::Saving);
        let candidate = pending.candidate_generation_id();
        let lease = &scope.lease;
        reopen.sealed();
        let outcome = (|| {
            let publish_started = Instant::now();
            let mut upload = WindowsSignedGenerationObjectPut::from_system().map_err(|_| ())?;
            #[cfg(test)]
            let publication = publish_with_scoped_test_ack_loss(
                intent,
                root,
                base,
                candidate,
                encrypted,
                lease,
                &scope.coordinator,
                transport,
                &mut upload,
            );
            #[cfg(not(test))]
            let publication = publish_closed_streamed_successor(
                &intent.tenant_id,
                &intent.profile_id,
                base,
                candidate,
                encrypted,
                lease,
                &scope.coordinator,
                transport,
                &mut upload,
            );
            publication.map_err(|_| ())?;
            report::record_generation_phase(Stage::SyncPublish, publish_started);
            #[cfg(test)]
            test_only_abort_after_confirmed_commit(root, intent);
            Ok::<(), ClosedReadySyncError>(())
        })();
        // No local receipt, retry or lease transfer can race the accepted
        // native reopen. The network publication used only the sealed file.
        reopen
            .quiesce()
            .map_err(|_| ClosedReadySyncError::Unconfirmed)?;
        outcome?;
        if !scope.save_is_healthy() {
            return Err(ClosedReadySyncError::Unconfirmed);
        }

        let active = root
            .open_profile_current(&intent.tenant_id, &intent.profile_id)
            .map_err(|_| ())?;
        let guard = BridgeWorkspaceLock::acquire_or_recover_interrupted(
            &active,
            lease.device_id(),
            now().map_err(|_| ())?.value(),
        )
        .map_err(|_| ())?;
        let applied = (|| {
            if active.base_generation_id() != Some(base)
                || active.profile_version() != intent.expected_version
                || active.pending_sync() != Some(pending)
                || !matches!(browser_writer_locks_absent(&active), Ok(true))
            {
                return Err(());
            }
            finish_pending_sync_under_writer(root, &active, pending).map_err(|_| ())
        })();
        let unlocked = guard.release().map_err(|_| ());
        let unchanged = applied?;
        unlocked?;
        Ok(ClosedSaveProgress::from_unchanged(unchanged))
    }

    /// The SAME post-close handler runs after normal Open and READY restore.
    /// Neither Firefox closure nor its local bytes depend on the cloud result.
    fn sync_after_native_close(
        intent: &crate::generation_initialization::InitialProfileOpen,
        binding: &WindowsDeviceApplicationBinding,
        root: &MaterializationRoot,
        origin: &str,
        retained: Option<&ProfileSessionLease>,
        reopen: &mut SaveReopenGate,
    ) -> Result<ClosedSaveProgress, ShippingCompositionError> {
        if intent.status == InitialProfileStatus::Ready {
            sync_closed_ready_with_rebase(intent, binding, root, origin, true, retained, reopen)
                .map_err(closed_ready_error)
        } else {
            let application =
                WindowsDeviceApplication::from_system(origin.to_owned(), binding.clone())
                    .map_err(|_| ShippingCompositionError::SyncUnconfirmed)?;
            let mut transport = application.transport();
            let mut uploader = WindowsSignedGenerationObjectPut::from_system()
                .map_err(|_| ShippingCompositionError::SyncUnconfirmed)?;
            let actor = profile_platform_primitives::ActorContext::new(
                profile_platform_primitives::TenantScope::new(intent.tenant_id.clone()),
                intent.actor_id.clone(),
                profile_platform_primitives::CorrelationId::parse("corr_local_draft_sync")
                    .map_err(|_| ShippingCompositionError::SyncUnconfirmed)?,
            );
            let owned = if retained.is_none() {
                match read_open_current(intent, &mut transport)
                    .map_err(|_| ShippingCompositionError::SyncUnconfirmed)?
                {
                    OpenCurrentAuthority::Draft { version }
                        if version == intent.expected_version =>
                    {
                        Some(
                            ProfileSessionLease::acquire_draft(
                                intent,
                                binding.device_id(),
                                &mut transport,
                            )
                            .map_err(closed_ready_error)?,
                        )
                    }
                    OpenCurrentAuthority::Ready { version, .. }
                        if intent.expected_version.checked_add(1) == Some(version) =>
                    {
                        let mut proof = intent.clone();
                        proof.status = InitialProfileStatus::Ready;
                        proof.expected_version = version;
                        return sync_closed_ready_with_rebase(
                            &proof, binding, root, origin, false, None, reopen,
                        )
                        .map_err(closed_ready_error);
                    }
                    _ => return Err(ShippingCompositionError::SyncVersionConflict),
                }
            } else {
                None
            };
            let scope = retained
                .or(owned.as_ref())
                .ok_or(ShippingCompositionError::SyncUnconfirmed)?;
            if !scope.save_is_healthy() {
                return Err(ShippingCompositionError::SyncUnconfirmed);
            }
            scope.report_activity(NativeActivity::Saving);
            let initial = sync_closed_local_draft(
                intent,
                &actor,
                binding.device_id(),
                root,
                &scope.initial_writer(),
                &mut transport,
                &mut uploader,
                &mut |boundary| match boundary {
                    ClosedSnapshotBoundary::Sealed => {
                        reopen.sealed();
                        Ok(())
                    }
                    ClosedSnapshotBoundary::PublicationFinished => reopen.quiesce().map_err(|_| {
                        crate::generation_initialization::InitialProfileError::SavedRecovery
                    }),
                },
            );
            // A reopened browser without verified Close is terminal for
            // automatic Save; never enter cloud recovery or retry in this case.
            reopen
                .quiesce()
                .map_err(ShippingCompositionError::LocalOpen)?;
            let outcome = match initial {
                Ok(progress) => Ok(progress),
                Err(error) => {
                    if error == crate::generation_initialization::InitialProfileError::LeaseConflict
                    {
                        return Err(ShippingCompositionError::SyncLeaseConflict);
                    }
                    // The first exact D1 Commit may have succeeded while its
                    // HTTP reply was lost. ONLY a verified server-selected
                    // CURRENT matching the original local native bytes may
                    // reconcile it; no blind second PUT or generation is made.
                    let mut proof = intent.clone();
                    proof.status = InitialProfileStatus::Ready;
                    proof.expected_version = proof
                        .expected_version
                        .checked_add(1)
                        .ok_or(ShippingCompositionError::Initialization(error))?;
                    sync_closed_ready_with_rebase(
                        &proof, binding, root, origin, false, Some(scope), reopen,
                    ).map_err(
                        |recovery| match recovery {
                            ClosedReadySyncError::LeaseConflict => {
                                ShippingCompositionError::SyncLeaseConflict
                            }
                            ClosedReadySyncError::ServerRejected => {
                                ShippingCompositionError::SyncServerRejected
                            }
                            ClosedReadySyncError::Unconfirmed => {
                                if error
                                    == crate::generation_initialization::InitialProfileError::ServerRejected
                                {
                                    ShippingCompositionError::SyncServerRejected
                                } else {
                                    ShippingCompositionError::Initialization(error)
                                }
                            }
                            ClosedReadySyncError::VersionConflict => {
                                ShippingCompositionError::SyncVersionConflict
                            }
                        },
                    )
                }
            };
            let progress = outcome?;
            if let Some(mut owner) = owned {
                owner
                    .finish(progress == ClosedSaveProgress::CurrentConfirmed)
                    .map_err(closed_ready_error)?;
            }
            Ok(progress)
        }
    }

    /// The same D1 admission is replay-safe for one uncertain HTTP response.
    /// Never repeat the expensive cold GET or retry a definitive 4xx refusal.
    fn admit_retirement_with_uncertain_retry(
        mut admit: impl FnMut() -> Result<bool, ShippingControlPlaneError>,
        mut pause: impl FnMut(Duration),
    ) -> Result<bool, ShippingControlPlaneError> {
        match admit() {
            Err(
                ShippingControlPlaneError::Transport
                | ShippingControlPlaneError::HttpServerUncertain,
            ) => {
                pause(Duration::from_millis(250));
                admit()
            }
            result => result,
        }
    }

    /// Retention is strictly optional and only follows a REAL cold Restore.
    /// Worker D1 owns exact admission; existing cron owns the eventual DELETE.
    /// If not admitted, keep old immutable R2 bytes; never delay local Open
    /// or revoke VERIFIED CURRENT on an optional cleanup failure.
    pub(super) fn try_admit_retirement_after_cold_restore(
        intent: &crate::generation_initialization::InitialProfileOpen,
        binding: &WindowsDeviceApplicationBinding,
        origin: &str,
        generation: &GenerationId,
        version: u64,
        digest: [u8; 32],
        prelude: &[u8],
    ) -> bool {
        let result = (|| -> Result<bool, ()> {
            let application =
                WindowsDeviceApplication::from_system(origin.to_owned(), binding.clone())
                    .map_err(|_| ())?;
            let mut control =
                ControlPlaneCoordinator::for_local_current_restore(application.transport());
            let admitted = admit_retirement_with_uncertain_retry(
                || {
                    control.admit_cold_current_retirement(
                        &intent.tenant_id,
                        &intent.profile_id,
                        generation,
                        version,
                        prelude,
                        digest,
                    )
                },
                thread::sleep,
            )
            .map_err(|_| ())?;
            Ok(admitted)
        })();
        if !matches!(result, Ok(true)) {
            eprintln!("BRIDGE_COLD_CURRENT_RETIREMENT_DEFERRED");
        }
        matches!(result, Ok(true))
    }

    /// Optional retention may fail after a successful Save. Preserve the
    /// existing typed failure class in the diagnostic owner; no failure here
    /// is a reason to revoke CURRENT or change a confirmed Save receipt.
    fn cold_current_proof_failure_cause(
        error: AuthoritativeGenerationMaterializationError,
    ) -> Cause {
        use AuthoritativeGenerationMaterializationError as Error;
        use AuthoritativeGenerationPreWriteError as PreWrite;
        match error {
            Error::Local | Error::LocalAccessDenied | Error::IncompleteLocalEvidence => {
                Cause::LocalStateUncertain
            }
            Error::ControlPlane(_) | Error::ControlPlaneBeforeLocalUse(_) => {
                Cause::CloudRestoreUnavailable
            }
            Error::Download(error) | Error::ReadBeforeLocalUse(PreWrite::Download(error)) => {
                match error {
                    GenerationObjectDownloadError::DigestMismatch
                    | GenerationObjectDownloadError::SizeMismatch => Cause::IntegrityFailed,
                    _ => Cause::DownloadFailed,
                }
            }
            Error::InvalidLocalEvidence
            | Error::DescriptorMismatch
            | Error::MetadataMismatch
            | Error::ObjectIntegrity
            | Error::BrowserIdentity
            | Error::Snapshot
            | Error::ReadBeforeLocalUse(_) => Cause::IntegrityFailed,
        }
    }

    /// An initial generation has no predecessor to retire. Its independent
    /// cold-current proof is still successful; only successor generations
    /// need the optional D1 retirement admission.
    fn cold_current_has_retirable_predecessor(prelude: &[u8]) -> Result<bool, Cause> {
        inspect_generation_metadata_prelude(prelude)
            .map(|inspected| inspected.metadata().base_generation_id().is_some())
            .map_err(|_| Cause::IntegrityFailed)
    }

    #[cfg(test)]
    #[test]
    fn cold_current_retirement_is_not_applicable_to_initial_generation() {
        use encrypted_generation_domain::{
            GenerationIdentity, GenerationMetadata, seal_generation,
        };
        use profile_platform_primitives::{ProfileId, TenantId};

        let tenant = TenantId::parse("tenant_01JSTEP9").expect("tenant");
        let profile = ProfileId::parse("profile_01JSTEP9").expect("profile");
        let generation = GenerationId::parse("generation_01JSTEP9").expect("generation");
        let predecessor = GenerationId::parse("generation_01JSTEP8").expect("predecessor");
        for (base, expected) in [(None, false), (Some(predecessor), true)] {
            let metadata = GenerationMetadata::for_plaintext(
                GenerationIdentity::new(tenant.clone(), profile.clone(), generation.clone(), base),
                b"native snapshot",
            )
            .expect("metadata");
            let sealed = seal_generation(&metadata, b"native snapshot").expect("sealed");
            let inspected = inspect_generation_metadata_prelude(sealed.container())
                .expect("canonical metadata prelude");
            let prelude = &sealed.container()[..inspected.prelude_bytes()];
            assert_eq!(
                cold_current_has_retirable_predecessor(prelude),
                Ok(expected)
            );

            let mut corrupted = prelude.to_vec();
            corrupted[0] ^= 1;
            assert_eq!(
                cold_current_has_retirable_predecessor(&corrupted),
                Err(Cause::IntegrityFailed)
            );
        }
    }

    #[cfg(test)]
    #[test]
    fn post_save_proof_classifies_existing_typed_failures_without_reclassifying_save() {
        use crate::generation_reopen::GenerationReopenControlError;
        use AuthoritativeGenerationMaterializationError as Error;

        assert_eq!(
            cold_current_proof_failure_cause(Error::IncompleteLocalEvidence),
            Cause::LocalStateUncertain
        );
        assert_eq!(
            cold_current_proof_failure_cause(Error::ControlPlane(
                GenerationReopenControlError::Transport
            )),
            Cause::CloudRestoreUnavailable
        );
        assert_eq!(
            cold_current_proof_failure_cause(Error::Download(
                GenerationObjectDownloadError::Transport
            )),
            Cause::DownloadFailed
        );
        assert_eq!(
            cold_current_proof_failure_cause(Error::Download(
                GenerationObjectDownloadError::DigestMismatch
            )),
            Cause::IntegrityFailed
        );
        assert_eq!(
            cold_current_proof_failure_cause(Error::ObjectIntegrity),
            Cause::IntegrityFailed
        );
    }

    /// A confirmed ordinary Save does not itself prove that R2 CURRENT can be
    /// recovered. Recover it independently into disposable local storage,
    /// compare the full native BPGW snapshot to the closed saved workspace,
    /// and use the SAME D1 cold-current retirement admission as a real Restore.
    ///
    /// This optional read-back runs only after the cloud Save receipt has been
    /// recorded AND the Sync admission has been released. It cannot block a
    /// new Close/Sync, alter its outcome, change CURRENT authority or delete R2.
    /// The extra full GET has a real bandwidth/disk cost and must be measured
    /// in STAGING before any separate Release/Capability Profile decision.
    fn try_admit_retirement_after_confirmed_save(
        intent: &crate::generation_initialization::InitialProfileOpen,
        binding: &WindowsDeviceApplicationBinding,
        root: &MaterializationRoot,
        origin: &str,
        generation: &GenerationId,
        version: u64,
    ) -> bool {
        let started = Instant::now();
        report::record_current(
            Stage::SyncColdProof,
            Outcome::Started,
            Cloud::CommittedExact,
            Cause::None,
            0,
        );
        let evidence = (|| -> Result<([u8; 32], Vec<u8>), Cause> {
            // Another Open or Save can start after the old Sync owner exits.
            // Reject changed/dirty/busy local state before spending a full GET;
            // the independent cold proof rechecks it under the writer lock.
            let workspace = root
                .open_profile_current(&intent.tenant_id, &intent.profile_id)
                .map_err(|_| Cause::LocalStateUncertain)?;
            if workspace.base_generation_id() != Some(generation)
                || workspace.profile_version() != version
                || workspace.pending_sync().is_some()
                || !matches!(
                    std::fs::symlink_metadata(workspace.path().join(".local-unsynced")),
                    Err(ref error) if error.kind() == std::io::ErrorKind::NotFound
                )
                || !matches!(
                    crate::browser_execution::browser_writer_locks_absent(&workspace),
                    Ok(true)
                )
            {
                return Err(Cause::LocalStateUncertain);
            }
            let application =
                WindowsDeviceApplication::from_system(origin.to_owned(), binding.clone())
                    .map_err(|_| Cause::CloudRestoreUnavailable)?;
            let mut control =
                ControlPlaneCoordinator::for_local_current_restore(application.transport());
            let reader = WindowsSignedGenerationObjectGet::from_system()
                .map_err(|_| Cause::CloudRestoreUnavailable)?;
            let mut downloader = VerifiedGenerationObjectStreamDownloader::new(reader);
            prove_cold_current_restore(
                root,
                &intent.tenant_id,
                &intent.profile_id,
                generation,
                version,
                binding.device_id(),
                now().map_err(|_| Cause::LocalStateUncertain)?.value(),
                &mut control,
                &mut downloader,
            )
            .map_err(cold_current_proof_failure_cause)
        })();
        let proof = evidence.and_then(|(digest, prelude)| {
            let has_predecessor = cold_current_has_retirable_predecessor(&prelude)?;
            Ok((digest, prelude, has_predecessor))
        });
        let duration_ms = u64::try_from(started.elapsed().as_millis())
            .unwrap_or(u64::MAX)
            .min(86_400_000);
        let (digest, prelude, has_predecessor) = match proof {
            Ok(proof) => {
                report::record_current(
                    Stage::SyncColdProof,
                    Outcome::Succeeded,
                    Cloud::CommittedExact,
                    Cause::None,
                    duration_ms,
                );
                proof
            }
            Err(cause) => {
                eprintln!("BRIDGE_COLD_CURRENT_RETIREMENT_PROOF_DEFERRED");
                report::record_current(
                    Stage::SyncColdProof,
                    Outcome::Unconfirmed,
                    Cloud::CommittedExact,
                    cause,
                    duration_ms,
                );
                return false;
            }
        };
        if !has_predecessor {
            // A first generation has nothing to retire.
            return false;
        }
        let started = Instant::now();
        let admitted = try_admit_retirement_after_cold_restore(
            intent, binding, origin, generation, version, digest, &prelude,
        );
        report::record_current(
            Stage::SyncRetirementAdmission,
            if admitted {
                Outcome::Succeeded
            } else {
                Outcome::Unconfirmed
            },
            Cloud::CommittedExact,
            if admitted {
                Cause::None
            } else {
                Cause::OtherSafeFailure
            },
            u64::try_from(started.elapsed().as_millis())
                .unwrap_or(u64::MAX)
                .min(86_400_000),
        );
        admitted
    }
    fn wait_for_native_writer_release<E>(
        mut probe: impl FnMut() -> Result<bool, E>,
        mut pause: impl FnMut(Duration),
        timeout: Duration,
    ) -> Result<(), ShippingCompositionError> {
        let started = Instant::now();
        let mut delay_seconds = 1_u64;
        loop {
            match probe() {
                Ok(true) => return Ok(()),
                Ok(false) => {
                    let remaining = timeout.saturating_sub(started.elapsed());
                    if remaining.is_zero() {
                        // Native files remain with Firefox; the existing local
                        // dirty/pending evidence stays intact for later Sync.
                        eprintln!("BRIDGE_SYNC_NATIVE_FILE_RELEASE_UNCONFIRMED");
                        return Err(ShippingCompositionError::SyncUnconfirmed);
                    }
                    eprintln!("BRIDGE_SYNC_WAITING_FOR_NATIVE_FILE_RELEASE");
                    pause(Duration::from_secs(delay_seconds).min(remaining));
                    delay_seconds = delay_seconds.saturating_mul(2).min(15);
                }
                Err(_) => return Err(ShippingCompositionError::SyncUnconfirmed),
            }
        }
    }

    pub fn run_terminal_delete(
        intent: &crate::local_profile_delete::TerminalProfileDelete,
    ) -> Result<(), ShippingCompositionError> {
        let config = ShippingConfig::from_installation()?;
        let binding =
            WindowsDeviceApplicationBinding::open(&config.device_application_binding_path)
                .map_err(|_| ShippingCompositionError::Configuration)?;
        if binding.tenant_id() != &intent.tenant_id || binding.actor_id() != &intent.actor_id {
            return Err(ShippingCompositionError::LocalDelete(
                crate::local_profile_delete::TerminalDeleteError::AuthorizationUnconfirmed,
            ));
        }
        let application =
            WindowsDeviceApplication::from_system(config.control_plane_origin, binding).map_err(
                |_| {
                    ShippingCompositionError::LocalDelete(
                        crate::local_profile_delete::TerminalDeleteError::AuthorizationUnconfirmed,
                    )
                },
            )?;
        let mut transport = application.transport();
        crate::local_profile_delete::confirm_terminal_delete(intent, &mut transport)
            .map_err(ShippingCompositionError::LocalDelete)?;
        let root =
            MaterializationRoot::open_or_create(&config.materialization_root).map_err(|_| {
                ShippingCompositionError::LocalDelete(
                    crate::local_profile_delete::TerminalDeleteError::LocalFilesystem,
                )
            })?;
        crate::local_profile_delete::cleanup_confirmed_current(&root, intent)
            .map_err(ShippingCompositionError::LocalDelete)
    }

    pub fn run_ready_local_copy_eviction(
        intent: &crate::local_profile_delete::ReadyLocalCopyEviction,
    ) -> Result<(), ShippingCompositionError> {
        let config = ShippingConfig::from_installation()?;
        let binding =
            WindowsDeviceApplicationBinding::open(&config.device_application_binding_path)
                .map_err(|_| ShippingCompositionError::Configuration)?;
        if binding.tenant_id() != &intent.tenant_id || binding.actor_id() != &intent.actor_id {
            return Err(ShippingCompositionError::LocalDelete(
                crate::local_profile_delete::TerminalDeleteError::AuthorizationUnconfirmed,
            ));
        }
        let application =
            WindowsDeviceApplication::from_system(config.control_plane_origin, binding).map_err(
                |_| {
                    ShippingCompositionError::LocalDelete(
                        crate::local_profile_delete::TerminalDeleteError::AuthorizationUnconfirmed,
                    )
                },
            )?;
        let mut transport = application.transport();
        let current = crate::local_profile_delete::confirm_ready_local_copy(intent, &mut transport)
            .map_err(ShippingCompositionError::LocalDelete)?;
        if !windows_desktop_ui::confirm_ready_local_copy_removal() {
            return Err(ShippingCompositionError::LocalDelete(
                crate::local_profile_delete::TerminalDeleteError::UserDeclined,
            ));
        }
        let root =
            MaterializationRoot::open_or_create(&config.materialization_root).map_err(|_| {
                ShippingCompositionError::LocalDelete(
                    crate::local_profile_delete::TerminalDeleteError::LocalFilesystem,
                )
            })?;
        crate::local_profile_delete::cleanup_clean_ready_current(&root, intent, &current)
            .map_err(ShippingCompositionError::LocalDelete)
    }

    #[derive(Debug, Eq, PartialEq)]
    enum ProfileSaveStatus {
        NoLocalCopy,
        Busy,
        Pending,
        CloudVersionConfirmed,
        NoCloudConfirmation,
    }

    fn observe_local_save(
        root: &MaterializationRoot,
        intent: &InitialProfileOpen,
    ) -> Result<ProfileSaveStatus, LocalProfileError> {
        let workspace = match root.open_profile_current(&intent.tenant_id, &intent.profile_id) {
            Ok(workspace) => workspace,
            Err(LocalProfileError::Io(std::io::ErrorKind::NotFound)) => {
                return Ok(ProfileSaveStatus::NoLocalCopy);
            }
            Err(error) => return Err(error),
        };
        let _guard = match QuiescentProfileCurrentGuard::acquire(&workspace) {
            Ok(guard) => guard,
            Err(LocalProfileError::LockBusy) => return Ok(ProfileSaveStatus::Busy),
            Err(error) => return Err(error),
        };
        let current = root.open_profile_current(&intent.tenant_id, &intent.profile_id)?;
        if current.path() != workspace.path() {
            return Ok(ProfileSaveStatus::Busy);
        }
        let workspace = current;
        match std::fs::symlink_metadata(workspace.path().join(".local-unsynced")) {
            Ok(_) => return Ok(ProfileSaveStatus::Pending),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
        Ok(if workspace.pending_sync().is_some() {
            ProfileSaveStatus::Pending
        } else if workspace.base_generation_id().is_some() {
            ProfileSaveStatus::CloudVersionConfirmed
        } else {
            ProfileSaveStatus::NoCloudConfirmation
        })
    }

    #[cfg(test)]
    #[test]
    fn local_save_status_distinguishes_busy_pending_and_confirmed_copies()
    -> Result<(), Box<dyn std::error::Error>> {
        let directory = tempfile::tempdir()?;
        let root = MaterializationRoot::open_or_create(directory.path())?;
        let intent = InitialProfileOpen::parse(
            "profilebridge://open/v2/tenant_status/actor_status/profile_status/1/DRAFT",
        )?;
        assert_eq!(
            observe_local_save(&root, &intent)?,
            ProfileSaveStatus::NoLocalCopy
        );
        let generation = GenerationId::parse("generation_status")?;
        let workspace =
            root.create_profile_current(&intent.tenant_id, &intent.profile_id, &generation, 1)?;
        assert_eq!(
            observe_local_save(&root, &intent)?,
            ProfileSaveStatus::NoCloudConfirmation
        );
        let dirty = workspace.path().join(".local-unsynced");
        std::fs::write(&dirty, b"local-unsynced-v2")?;
        assert_eq!(
            observe_local_save(&root, &intent)?,
            ProfileSaveStatus::Pending
        );
        let sync = ClosedSyncAdmission::try_acquire(&workspace)?.expect("fixture Sync admission");
        assert_eq!(observe_local_save(&root, &intent)?, ProfileSaveStatus::Busy);
        drop(sync);
        root.update_profile_current_sync_base(&workspace, &generation, 2)?;
        assert_eq!(
            observe_local_save(&root, &intent)?,
            ProfileSaveStatus::Pending
        );
        std::fs::remove_file(dirty)?;
        assert_eq!(
            observe_local_save(&root, &intent)?,
            ProfileSaveStatus::CloudVersionConfirmed
        );
        Ok(())
    }

    /// Called only by the existing exclusive closed-operation owner. Local
    /// clean evidence is necessary but does not by itself prove cloud CURRENT
    /// or permission to clear another machine's lease.
    fn exact_clean_local_current(
        root: &MaterializationRoot,
        intent: &InitialProfileOpen,
    ) -> Result<(GenerationId, u64), ShippingCompositionError> {
        let workspace = root
            .open_profile_current(&intent.tenant_id, &intent.profile_id)
            .map_err(|_| ShippingCompositionError::SyncUnconfirmed)?;
        if workspace.pending_sync().is_some()
            || !matches!(
                std::fs::symlink_metadata(workspace.path().join(".local-unsynced")),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound
            )
            || !matches!(
                crate::browser_execution::browser_writer_locks_absent(&workspace),
                Ok(true)
            )
        {
            return Err(ShippingCompositionError::SyncUnconfirmed);
        }
        let generation = workspace
            .base_generation_id()
            .cloned()
            .ok_or(ShippingCompositionError::SyncUnconfirmed)?;
        Ok((generation, workspace.profile_version()))
    }

    /// Recover clean ownership after process death without persisting a
    /// fencing credential. The server's existing original-device recovery
    /// claim is authoritative; a still-live owner is never displaced.
    fn recover_clean_cloud_ownership(
        intent: &InitialProfileOpen,
        binding: &WindowsDeviceApplicationBinding,
        root: &MaterializationRoot,
        origin: &str,
    ) -> Result<ClosedOwnershipObservation, ShippingCompositionError> {
        let (generation, version) = exact_clean_local_current(root, intent)?;
        let application = WindowsDeviceApplication::from_system(origin.to_owned(), binding.clone())
            .map_err(|_| ShippingCompositionError::SyncUnconfirmed)?;
        let mut transport = application.transport();
        let authority = OpenCurrentAuthority::Ready {
            generation: generation.clone(),
            version,
            device_authorized: true,
        };
        if read_open_current(intent, &mut transport)
            .map_err(|_| ShippingCompositionError::SyncUnconfirmed)?
            != authority
        {
            return Err(ShippingCompositionError::SyncVersionConflict);
        }
        let actor = profile_platform_primitives::ActorContext::new(
            profile_platform_primitives::TenantScope::new(intent.tenant_id.clone()),
            intent.actor_id.clone(),
            profile_platform_primitives::CorrelationId::parse("corr_clean_owner_recovery")
                .map_err(|_| ShippingCompositionError::Configuration)?,
        );
        let mut observer = ControlPlaneCoordinator::new(transport.clone());
        let observed = observer
            .observe_closed_ownership(&actor, &intent.profile_id)
            .map_err(classify_control_plane_refusal)
            .map_err(closed_ready_error)?;
        if observed != ClosedOwnershipObservation::RecoveryRequired {
            return Ok(observed);
        }

        let mut effective = intent.clone();
        effective.status = InitialProfileStatus::Ready;
        effective.expected_version = version;
        let owner = match ProfileSessionLease::acquire(
            &effective,
            binding.device_id(),
            &generation,
            &mut transport,
        ) {
            Ok(owner) => owner,
            Err(ClosedReadySyncError::LeaseConflict) => {
                return Ok(ClosedOwnershipObservation::Blocked);
            }
            Err(error) => return Err(closed_ready_error(error)),
        };
        // Reconfirm both exact identities under the fresh recovered lease.
        // No Firefox launch, R2 transfer, or generation mutation is needed.
        if read_open_current(&effective, &mut transport)
            .map_err(|_| ShippingCompositionError::SyncUnconfirmed)?
            != authority
            || exact_clean_local_current(root, &effective)? != (generation, version)
        {
            return Err(ShippingCompositionError::SyncVersionConflict);
        }
        owner
            .finish_without_browser_use()
            .map_err(closed_ready_error)?;
        Ok(ClosedOwnershipObservation::Free)
    }

    fn observe_clean_cloud_ownership(
        intent: &InitialProfileOpen,
        binding: &WindowsDeviceApplicationBinding,
        root: &MaterializationRoot,
        origin: &str,
    ) -> Result<ClosedOwnershipObservation, ShippingCompositionError> {
        let workspace = root
            .open_profile_current(&intent.tenant_id, &intent.profile_id)
            .map_err(|_| ShippingCompositionError::SyncUnconfirmed)?;
        let Some(_operation) = ClosedSyncAdmission::try_acquire(&workspace)
            .map_err(|_| ShippingCompositionError::SyncUnconfirmed)?
        else {
            return Ok(ClosedOwnershipObservation::Blocked);
        };
        recover_clean_cloud_ownership(intent, binding, root, origin)
    }

    pub(super) fn show_profile_save_status(
        intent: &InitialProfileOpen,
    ) -> Result<(), ShippingCompositionError> {
        let config = ShippingConfig::from_installation()?;
        let binding =
            WindowsDeviceApplicationBinding::open(&config.device_application_binding_path)
                .map_err(|_| ShippingCompositionError::Configuration)?;
        if binding.tenant_id() != &intent.tenant_id || binding.actor_id() != &intent.actor_id {
            return Err(ShippingCompositionError::Configuration);
        }
        let (status, ownership) =
            match MaterializationRoot::open_existing(&config.materialization_root) {
                Ok(root) => {
                    let status = observe_local_save(&root, intent)
                        .map_err(|_| ShippingCompositionError::SyncUnconfirmed)?;
                    let ownership = if status == ProfileSaveStatus::CloudVersionConfirmed {
                        Some(observe_clean_cloud_ownership(
                            intent,
                            &binding,
                            &root,
                            &config.control_plane_origin,
                        ))
                    } else {
                        None
                    };
                    (status, ownership)
                }
                Err(LocalProfileError::Io(std::io::ErrorKind::NotFound)) => {
                    (ProfileSaveStatus::NoLocalCopy, None)
                }
                Err(_) => return Err(ShippingCompositionError::SyncUnconfirmed),
            };
        let message = match status {
            ProfileSaveStatus::NoLocalCopy => {
                "No local copy of this profile was found on this computer."
            }
            ProfileSaveStatus::Busy => {
                "This profile is open or being saved. Check again after the browser closes and saving finishes."
            }
            ProfileSaveStatus::Pending => {
                "Changes remain on this computer. Saving them to the cloud has not been confirmed.\n\nRetry saving now?"
            }
            ProfileSaveStatus::CloudVersionConfirmed => match ownership {
                Some(Ok(ClosedOwnershipObservation::Free)) => {
                    "No pending local changes. The cloud copy matches and ownership was available at the last check."
                }
                Some(Ok(_)) => {
                    "No pending local changes were found. Cloud ownership is busy or requires recovery."
                }
                Some(Err(ShippingCompositionError::SyncVersionConflict)) => {
                    "No pending local changes were found. The local version does not match the confirmed cloud CURRENT; the next Open will check and refresh it."
                }
                _ => {
                    "No pending local changes were found. The last cloud version is recorded, but current cloud status could not be confirmed."
                }
            },
            ProfileSaveStatus::NoCloudConfirmation => {
                "There are no pending changes on this computer. A cloud copy has not been confirmed."
            }
        };
        if windows_desktop_ui::show_profile_save_status(
            message,
            status == ProfileSaveStatus::Pending,
        ) {
            let completion = run_closed_sync(intent)?;
            windows_desktop_ui::show_profile_save_status(completion.message(), false);
        } else if matches!(ownership, Some(Ok(ClosedOwnershipObservation::Free)))
            && let Ok(root) = MaterializationRoot::open_existing(&config.materialization_root)
        {
            // A clean status check is also a retry point after a crash between
            // Commit and proof. Never make the dialog wait for maintenance.
            finish_cleanup(intent, &binding, &root, &config.control_plane_origin, None);
        }
        Ok(())
    }

    fn finish_cleanup(
        intent: &InitialProfileOpen,
        binding: &WindowsDeviceApplicationBinding,
        root: &MaterializationRoot,
        origin: &str,
        confirmed: Option<(GenerationId, u64)>,
    ) {
        if let Some((generation, version)) = &confirmed {
            try_admit_retirement_after_confirmed_save(
                intent, binding, root, origin, generation, *version,
            );
        }
        let result = WindowsDeviceApplication::from_system(origin.to_owned(), binding.clone())
            .map_err(|_| Cause::RuntimeDependency)
            .and_then(|app| {
                crate::profile_cleanup::resume(
                    &mut app.transport(),
                    intent,
                    root,
                    confirmed.as_ref().map(|(id, _)| id),
                    |target, generation| {
                        try_admit_retirement_after_confirmed_save(
                            target,
                            binding,
                            root,
                            origin,
                            generation,
                            target.expected_version,
                        );
                    },
                )
            });
        if let Err(cause) = result {
            report::record_current(
                Stage::CleanupDiscovery,
                Outcome::Unconfirmed,
                Cloud::Unknown,
                cause,
                0,
            );
        }
    }

    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    pub enum ClosedSyncCompletion {
        NoPendingChanges,
        SavedOwnershipAvailable,
        SavedOwnershipUnconfirmed,
    }

    impl ClosedSyncCompletion {
        fn message(self) -> &'static str {
            match self {
                Self::NoPendingChanges => "There were no pending changes to save.",
                Self::SavedOwnershipAvailable => {
                    "Cloud save confirmed. Ownership was available at the last check."
                }
                Self::SavedOwnershipUnconfirmed => {
                    "Cloud save confirmed. Current ownership could not be confirmed. Check Save status before reopening."
                }
            }
        }
    }

    fn confirmed_save_completion(
        ownership: Result<ClosedOwnershipObservation, ShippingCompositionError>,
    ) -> ClosedSyncCompletion {
        match ownership {
            Ok(ClosedOwnershipObservation::Free) => ClosedSyncCompletion::SavedOwnershipAvailable,
            _ => ClosedSyncCompletion::SavedOwnershipUnconfirmed,
        }
    }

    #[cfg(test)]
    #[test]
    fn confirmed_save_is_not_revoked_by_unconfirmed_ownership() {
        use ClosedSyncCompletion::*;
        assert_eq!(
            confirmed_save_completion(Ok(ClosedOwnershipObservation::Free)),
            SavedOwnershipAvailable
        );
        for observation in [
            Ok(ClosedOwnershipObservation::Blocked),
            Ok(ClosedOwnershipObservation::RecoveryRequired),
            Err(ShippingCompositionError::SyncUnconfirmed),
            Err(ShippingCompositionError::SyncVersionConflict),
        ] {
            assert_eq!(
                confirmed_save_completion(observation),
                SavedOwnershipUnconfirmed
            );
        }
    }

    pub fn run_closed_sync(
        intent: &InitialProfileOpen,
    ) -> Result<ClosedSyncCompletion, ShippingCompositionError> {
        // One short-lived process owns explicit closed-profile recovery.
        // The same bounded Sync code runs inline after normal native Close.
        // Dirty/pending evidence survives exhausted retries and process death.
        let config = ShippingConfig::from_installation()?;
        let binding =
            WindowsDeviceApplicationBinding::open(&config.device_application_binding_path)
                .map_err(|_| ShippingCompositionError::Configuration)?;
        if binding.tenant_id() != &intent.tenant_id || binding.actor_id() != &intent.actor_id {
            return Err(ShippingCompositionError::Configuration);
        }
        let root = MaterializationRoot::open_or_create(&config.materialization_root)
            .map_err(|_| ShippingCompositionError::Configuration)?;
        let initial = root
            .open_profile_current(&intent.tenant_id, &intent.profile_id)
            .map_err(|_| ShippingCompositionError::SyncUnconfirmed)?;
        // One kernel-held owner covers the WHOLE Sync, including cloud network
        // gaps. The inner Bridge writer lock still protects native file bytes.
        // A second Close joins the existing owner without starting cloud work.
        let sync_owner = match ClosedSyncAdmission::try_acquire(&initial) {
            Ok(Some(owner)) => owner,
            Ok(None) => {
                // No cloud call and, crucially, no Save receipt: another
                // process owns the operation but has not necessarily finished.
                eprintln!("BRIDGE_CLOSED_SYNC_ALREADY_OWNED");
                return Err(ShippingCompositionError::SyncUnconfirmed);
            }
            Err(_) => return Err(ShippingCompositionError::SyncUnconfirmed),
        };
        run_closed_sync_owned(
            intent,
            &binding,
            &root,
            &config.control_plane_origin,
            sync_owner,
            None,
            &mut SaveReopenGate::default(),
        )
    }

    // Explicit recovery and an interrupted native Close share this owner.
    // Reconnect transfers the existing admission; it never reacquires it.
    fn run_closed_sync_owned(
        intent: &InitialProfileOpen,
        binding: &WindowsDeviceApplicationBinding,
        root: &MaterializationRoot,
        origin: &str,
        sync_owner: ClosedSyncAdmission,
        previously_confirmed: Option<(GenerationId, u64)>,
        reopen: &mut SaveReopenGate,
    ) -> Result<ClosedSyncCompletion, ShippingCompositionError> {
        let confirmed = run_closed_sync_with_admission(
            intent,
            binding,
            root,
            origin,
            None,
            &mut SaveReopenGate::default(),
        )?
        .or(previously_confirmed);
        // A reconciled exact Save may have completed without a fresh lease.
        // Recover ownership under the same closed-operation admission, using
        // the existing original-device claim only if the Coordinator requires
        // it. Never replay a Commit or turn a confirmed Save into a failure.
        let completion = if confirmed.is_some() {
            let started = Instant::now();
            let ownership = recover_clean_cloud_ownership(intent, binding, root, origin);
            let result = confirmed_save_completion(ownership);
            let (outcome, cause) = if result == ClosedSyncCompletion::SavedOwnershipAvailable {
                (Outcome::Succeeded, Cause::None)
            } else {
                (Outcome::Unconfirmed, Cause::CoordinatorUncertain)
            };
            report::record_current(
                Stage::SyncOwnershipCheck,
                outcome,
                Cloud::CommittedExact,
                cause,
                u64::try_from(started.elapsed().as_millis())
                    .unwrap_or(u64::MAX)
                    .min(86_400_000),
            );
            result
        } else {
            // A no-op closed recovery may also need to clear a previous
            // uncertain Release, but it has no new Save receipt.
            if root
                .open_profile_current(&intent.tenant_id, &intent.profile_id)
                .map_err(|_| ShippingCompositionError::SyncUnconfirmed)?
                .base_generation_id()
                .is_some()
                && recover_clean_cloud_ownership(intent, binding, root, origin)?
                    != ClosedOwnershipObservation::Free
            {
                return Err(ShippingCompositionError::SyncLeaseConflict);
            }
            ClosedSyncCompletion::NoPendingChanges
        };
        // The expensive optional cold GET must not hold the per-profile Sync
        // admission. The next Close can now commit without waiting for it.
        drop(sync_owner);
        reopen
            .finish()
            .map_err(ShippingCompositionError::LocalOpen)?;
        finish_cleanup(intent, binding, root, origin, confirmed);
        Ok(completion)
    }

    // Called only with the profile admission already held by either the normal
    // browser Open or the explicit closed-recovery CLI. This is ONE Sync engine,
    // with no lock-release window between Firefox Close and cloud CURRENT.
    fn run_closed_sync_with_admission(
        intent: &crate::generation_initialization::InitialProfileOpen,
        binding: &WindowsDeviceApplicationBinding,
        root: &MaterializationRoot,
        origin: &str,
        retained: Option<&ProfileSessionLease>,
        reopen: &mut SaveReopenGate,
    ) -> Result<Option<(GenerationId, u64)>, ShippingCompositionError> {
        let mut retry_delay_seconds = 2_u64;
        let mut attempt = 0_u64;
        // A clean no-op invocation must not re-download an entire encrypted
        // CURRENT merely to retry optional retirement. Only this invocation's
        // confirmed Save may initiate an independent cold proof.
        let mut saved_in_this_sync = false;
        loop {
            record_connection_interruption(None);
            let workspace = root
                .open_profile_current(&intent.tenant_id, &intent.profile_id)
                .map_err(|_| ShippingCompositionError::SyncUnconfirmed)?;
            let dirty = workspace.path().join(".local-unsynced");
            if matches!(
                std::fs::symlink_metadata(&dirty),
                Err(ref error) if error.kind() == std::io::ErrorKind::NotFound
            ) && workspace.pending_sync().is_none()
            {
                // Save receipt and exact identity are captured while the Sync
                // owner still holds its admission. Cold proof occurs only
                // after that owner is released by run_closed_sync.
                if saved_in_this_sync {
                    // The CURRENT Save is already confirmed and the native
                    // marker is clean. Optional R2-retirement proof cannot
                    // revoke this receipt or hold up its observation.
                    report::record_current(
                        Stage::CloudSaveConfirmed,
                        Outcome::Succeeded,
                        Cloud::CommittedExact,
                        Cause::None,
                        0,
                    );
                    return Ok(workspace
                        .base_generation_id()
                        .cloned()
                        .map(|generation| (generation, workspace.profile_version())));
                }
                return Ok(None);
            }
            // If Camouhost exited before Playwright could deliver its close
            // event, this same process waits for the native OS file lock to
            // clear. It never guesses from a PID/window or needs CRM to retry.
            wait_for_native_writer_release(
                || crate::browser_execution::browser_writer_locks_absent(&workspace),
                thread::sleep,
                NATIVE_FILE_RELEASE_TIMEOUT,
            )?;
            // Observation, not a clean-close or cloud-Commit receipt.
            report::record_current(
                Stage::LocalUnsynced,
                Outcome::Observed,
                Cloud::NotConfirmed,
                Cause::None,
                0,
            );
            // A completed first DRAFT Commit advances the same local marker.
            // Retry outstanding native edits as READY without creating a
            // second local folder or replaying the first DRAFT generation.
            let mut effective = intent.clone();
            if workspace.base_generation_id().is_some() {
                effective.status = InitialProfileStatus::Ready;
                effective.expected_version = workspace.profile_version();
            }
            if retained.is_some_and(|scope| !scope.save_is_healthy()) {
                return Err(ShippingCompositionError::SyncUnconfirmed);
            }
            reopen.begin_attempt();
            let outcome =
                sync_after_native_close(&effective, binding, root, origin, retained, reopen);
            reopen
                .quiesce()
                .map_err(ShippingCompositionError::LocalOpen)?;
            if matches!(outcome, Err(ShippingCompositionError::SyncLeaseConflict)) {
                report::record_current(
                    Stage::RecoveryRequired,
                    Outcome::Unconfirmed,
                    Cloud::NotConfirmed,
                    Cause::CoordinatorLeaseConflict,
                    0,
                );
                return outcome.map(|_| None);
            }
            if matches!(outcome, Err(ShippingCompositionError::SyncVersionConflict)) {
                // CURRENT has a confirmed *different* generation. No retry
                // can authorize adopting it or rewriting the dirty local copy.
                eprintln!("BRIDGE_SYNC_VERSION_CONFLICT;NEXT_SAFE_STEP=PRESERVE_LOCAL_BYTES");
                report::record_current(
                    Stage::RecoveryRequired,
                    Outcome::Unconfirmed,
                    Cloud::NotConfirmed,
                    Cause::CloudSaveFailed,
                    0,
                );
                return outcome.map(|_| None);
            }
            if matches!(outcome, Err(ShippingCompositionError::SyncServerRejected)) {
                // A verified server refusal is not a transient network gap.
                // The existing exact CURRENT/pending proof was already tried;
                // never retry a rejected mutation or infer a saved receipt.
                eprintln!("BRIDGE_SYNC_SERVER_REJECTED;NEXT_SAFE_STEP=PRESERVE_LOCAL_BYTES");
                report::record_current(
                    Stage::RecoveryRequired,
                    Outcome::Unconfirmed,
                    Cloud::NotConfirmed,
                    Cause::CloudSaveRejected,
                    0,
                );
                return outcome.map(|_| None);
            }
            if outcome.is_err() {
                // Keep local dirty/pending evidence on every error. Never
                // convert a terminal mismatch into an endless process loop.
                report::record_current(
                    Stage::CloudSaveAttempt,
                    Outcome::Unconfirmed,
                    Cloud::NotConfirmed,
                    Cause::CloudSaveFailed,
                    0,
                );
            }
            if let Ok(progress) = outcome {
                let latest = root
                    .open_profile_current(&intent.tenant_id, &intent.profile_id)
                    .map_err(|_| ShippingCompositionError::SyncUnconfirmed)?;
                if matches!(
                    std::fs::symlink_metadata(&dirty),
                    Err(ref error) if error.kind() == std::io::ErrorKind::NotFound
                ) && latest.pending_sync().is_none()
                {
                    // The exact cloud Save and local clean marker are complete.
                    // Re-enter the clean branch to attempt independent,
                    // non-critical retirement admission exactly once.
                    saved_in_this_sync = true;
                    continue;
                }
                if progress == ClosedSaveProgress::NewerLocalEdits {
                    // Confirmed progress is not a failed network attempt.
                    // The next Save must use the advanced base, without a
                    // backoff or releasing the retained session authority.
                    let advanced = latest.profile_version() > workspace.profile_version()
                        || workspace.pending_sync().is_some_and(|pending| {
                            latest.base_generation_id() == Some(pending.candidate_generation_id())
                        });
                    if !advanced
                        || latest.base_generation_id().is_none()
                        || latest.pending_sync().is_some()
                        || std::fs::read(&dirty)
                            .map_err(|_| ShippingCompositionError::SyncUnconfirmed)?
                            != b"local-unsynced-v2"
                    {
                        return Err(ShippingCompositionError::SyncUnconfirmed);
                    }
                    saved_in_this_sync = true;
                    attempt = 0;
                    retry_delay_seconds = 2;
                    continue;
                }
            }
            attempt = attempt.saturating_add(1);
            if attempt >= MAX_CLOSED_SYNC_ATTEMPTS {
                eprintln!(
                    "BRIDGE_CLOUD_SYNC_STOPPED;attempts={attempt};NEXT_SAFE_STEP=PRESERVE_LOCAL_BYTES"
                );
                return Err(outcome
                    .err()
                    .unwrap_or(ShippingCompositionError::SyncUnconfirmed));
            }
            eprintln!("BRIDGE_CLOUD_SYNC_RETRY_PENDING attempt={attempt}");
            thread::sleep(Duration::from_secs(retry_delay_seconds));
            retry_delay_seconds = next_sync_retry_delay(retry_delay_seconds);
        }
    }

    fn next_sync_retry_delay(current_seconds: u64) -> u64 {
        current_seconds.saturating_mul(2).min(4)
    }

    fn save_failed_during_disconnect(
        error: ShippingCompositionError,
        connection_failure: Option<HttpFailure>,
    ) -> bool {
        use crate::generation_initialization::InitialProfileError;
        connection_failure.is_some()
            && matches!(
                error,
                ShippingCompositionError::SyncUnconfirmed
                    | ShippingCompositionError::Initialization(
                        InitialProfileError::Authorization
                            | InitialProfileError::Upload
                            | InitialProfileError::Commit
                    )
            )
    }

    fn wait_for_save_reconnection(
        mut probe: impl FnMut(Duration) -> Result<(), bool>,
        mut sleep: impl FnMut(Duration),
        elapsed: impl Fn() -> Duration,
    ) -> bool {
        let mut delay = Duration::from_secs(5);
        loop {
            let remaining = SAVE_RECONNECT_WINDOW.saturating_sub(elapsed());
            if remaining.is_zero() {
                return false;
            }
            match probe(remaining) {
                Ok(()) => return elapsed() < SAVE_RECONNECT_WINDOW,
                Err(false) => return false,
                Err(true) => {}
            }
            let remaining = SAVE_RECONNECT_WINDOW.saturating_sub(elapsed());
            if remaining.is_zero() {
                return false;
            }
            sleep(delay.min(remaining));
            delay = (delay * 2).min(Duration::from_secs(30));
        }
    }

    fn recover_save_after_reconnect<T: MachineHttpPort>(
        intent: &InitialProfileOpen,
        transport: &mut T,
        error: ShippingCompositionError,
        connection_failure: Option<HttpFailure>,
        reconcile_owner: impl FnOnce() -> Result<(), ShippingCompositionError>,
        resume_closed_sync: impl FnOnce() -> Result<(), ShippingCompositionError>,
    ) -> Result<(), ShippingCompositionError> {
        if !save_failed_during_disconnect(error, connection_failure) {
            return Err(error);
        }

        let started = Instant::now();
        report::record_current(
            Stage::SyncReconnect,
            Outcome::Started,
            Cloud::NotConfirmed,
            Cause::None,
            0,
        );
        let connected = wait_for_save_reconnection(
            |_| {
                let (readback, interruption) =
                    observe_connection(Some(started + SAVE_RECONNECT_WINDOW), || {
                        read_open_current(intent, transport)
                    });
                match readback {
                    Ok(OpenCurrentAuthority::Ready {
                        device_authorized: false,
                        ..
                    }) => Err(false),
                    Ok(_) => Ok(()),
                    Err(_) => Err(interruption.is_some()),
                }
            },
            thread::sleep,
            || started.elapsed(),
        );
        report::record_current(
            Stage::SyncReconnect,
            if connected {
                Outcome::Succeeded
            } else {
                Outcome::Unconfirmed
            },
            Cloud::NotConfirmed,
            if connected {
                Cause::None
            } else {
                Cause::CloudSaveFailed
            },
            started.elapsed().as_millis() as u64,
        );
        if !connected {
            return Err(error);
        }
        // Connectivity is not ownership. Reconcile the original exact
        // cursor before permitting any new claim or successor publication.
        let (reconciled, _) =
            observe_connection(Some(started + SAVE_RECONNECT_WINDOW), reconcile_owner);
        reconciled?;
        resume_closed_sync()
    }

    #[cfg(test)]
    #[test]
    fn closed_save_reconnect_stops_at_server_refusal_or_deadline() {
        use std::cell::Cell;

        let elapsed = Cell::new(Duration::ZERO);
        let attempts = Cell::new(0);
        let sleep = |delay| elapsed.set(elapsed.get() + delay);
        assert!(wait_for_save_reconnection(
            |remaining| {
                assert_eq!(remaining, SAVE_RECONNECT_WINDOW - elapsed.get());
                attempts.set(attempts.get() + 1);
                if attempts.get() == 3 {
                    Ok(())
                } else {
                    Err(true)
                }
            },
            sleep,
            || elapsed.get(),
        ));
        assert_eq!(elapsed.get(), Duration::from_secs(15));

        elapsed.set(Duration::ZERO);
        assert!(!wait_for_save_reconnection(
            |_| Err(false),
            sleep,
            || elapsed.get()
        ));
        assert_eq!(elapsed.get(), Duration::ZERO);
        assert!(!wait_for_save_reconnection(
            |_| Err(true),
            sleep,
            || elapsed.get()
        ));
        assert_eq!(elapsed.get(), SAVE_RECONNECT_WINDOW);
        elapsed.set(Duration::ZERO);
        assert!(!wait_for_save_reconnection(
            |remaining| {
                elapsed.set(elapsed.get() + remaining);
                Ok(())
            },
            sleep,
            || elapsed.get(),
        ));
    }

    #[cfg(test)]
    #[test]
    fn only_a_scoped_transport_interruption_allows_automatic_closed_recovery() {
        let connection = Some(HttpFailure::Connect);
        let eligible = ShippingCompositionError::SyncUnconfirmed;
        assert!(save_failed_during_disconnect(eligible, connection));
        assert!(!save_failed_during_disconnect(eligible, None));
        for error in [
            ShippingCompositionError::SyncLeaseConflict,
            ShippingCompositionError::SyncVersionConflict,
            ShippingCompositionError::SyncServerRejected,
        ] {
            assert!(!save_failed_during_disconnect(error, connection));
        }
    }

    #[cfg(test)]
    mod reconnect_pending_tests {
        use super::*;
        use control_plane_contract::generation_reopen_api::{
            BRIDGE_PROFILE_GENERATION_DOWNLOAD_CAPABILITY_PATH_TEMPLATE,
            BridgeGenerationDownloadCapabilityRequest, BridgeGenerationDownloadCapabilityResponse,
        };
        use control_plane_contract::profile_generation_api::{
            BRIDGE_PROFILE_OPEN_READBACK_PATH_TEMPLATE, BridgeProfileOpenReadback, ProfileStatusDto,
        };
        use profile_platform_primitives::DeviceId;
        use std::{cell::Cell, fs};

        struct Reply {
            method: MachineHttpMethod,
            path: String,
            response: Option<MachineHttpResponse>,
        }

        impl MachineHttpPort for Reply {
            type Error = BridgePortError;

            fn request(
                &mut self,
                method: MachineHttpMethod,
                path: &str,
                _correlation_id: &CorrelationId,
                body: Option<&[u8]>,
            ) -> Result<MachineHttpResponse, Self::Error> {
                assert_eq!(method, self.method);
                assert_eq!(path, self.path);
                if method == MachineHttpMethod::PostJson {
                    let request: BridgeGenerationDownloadCapabilityRequest =
                        serde_json::from_slice(body.ok_or(BridgePortError::InvalidResponse)?)
                            .map_err(|_| BridgePortError::InvalidResponse)?;
                    assert!(request.is_local_restore());
                } else {
                    assert!(body.is_none());
                }
                self.response.take().ok_or(BridgePortError::InvalidResponse)
            }
        }

        #[test]
        fn reconnect_pending_exact_current_preserves_data_and_refuses_mismatch()
        -> Result<(), Box<dyn std::error::Error>> {
            // The real local marker, native lock, readback decoder and CURRENT
            // capability adapter are exercised. Only the remote replies are
            // synthetic; no provider, installed profile or cloud write is used.
            for (authorized, exact, newer_edits, ownership_reconciled) in [
                (true, true, false, true),
                (true, true, true, true),
                (false, true, false, true),
                (true, false, false, true),
                (true, true, false, false),
            ] {
                let directory = tempfile::tempdir()?;
                let root = MaterializationRoot::open_or_create(directory.path())?;
                let intent = InitialProfileOpen::parse(
                    "profilebridge://open/v2/tenant_reconnect/actor_reconnect/profile_reconnect/11/READY",
                )?;
                let device = DeviceId::parse("device_reconnect")?;
                let base = GenerationId::parse("generation_reconnect_base")?;
                let candidate = GenerationId::parse("generation_reconnect_next")?;
                let draft =
                    root.create_profile_current(&intent.tenant_id, &intent.profile_id, &base, 1)?;
                let ready = root.update_profile_current_sync_base(&draft, &base, 11)?;
                let file = ready.path().join("user_data/prefs.js");
                fs::create_dir_all(ready.path().join("user_data"))?;
                fs::write(&file, b"saved browser preferences")?;
                let dirty = ready.path().join(".local-unsynced");
                fs::write(&dirty, b"local-unsynced-v2")?;
                let (plaintext_bytes, plaintext_digest) =
                    digest_closed_workspace_streaming(&ready, &ready.inventory()?)?;
                let pending = PendingSyncDescriptor::new(
                    candidate.clone(),
                    [0xaa; 32],
                    [0xbb; 32],
                    4096,
                    plaintext_digest,
                    plaintext_bytes,
                )?;
                root.set_profile_current_pending_sync(&ready, pending.clone())?;
                if newer_edits {
                    fs::write(&file, b"newer browser preferences")?;
                }
                let expected_bytes = fs::read(&file)?;
                let scoped_path = |template: &str| {
                    template
                        .replace("{tenantId}", intent.tenant_id.as_str())
                        .replace("{profileId}", intent.profile_id.as_str())
                };
                let mut probe = Reply {
                    method: MachineHttpMethod::Get,
                    path: scoped_path(BRIDGE_PROFILE_OPEN_READBACK_PATH_TEMPLATE),
                    response: Some(MachineHttpResponse::new(
                        200,
                        serde_json::to_vec(&BridgeProfileOpenReadback {
                            profile_id: intent.profile_id.as_str().to_owned(),
                            profile_version: 12,
                            status: ProfileStatusDto::Ready,
                            generation_id: Some(candidate.as_str().to_owned()),
                            device_authorized: authorized,
                        })?,
                    )),
                };
                let object = encrypted_generation_domain::canonical_generation_object_key(
                    &intent.tenant_id,
                    &intent.profile_id,
                    &candidate,
                );
                let url = "https://0123456789abcdef0123456789abcdef.r2.cloudflarestorage.com/profile-generations/tenants/tenant_reconnect/profiles/profile_reconnect/generations/generation_reconnect_next.bpgc?X-Amz-Algorithm=AWS4-HMAC-SHA256&X-Amz-Credential=access%2F20260830%2Fauto%2Fs3%2Faws4_request&X-Amz-Date=20260830T120000Z&X-Amz-Expires=300&X-Amz-SignedHeaders=host&X-Amz-Signature=aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
                let descriptor = BridgeGenerationDownloadCapabilityResponse::new(
                    candidate.as_str(),
                    &object,
                    if exact { "aa" } else { "cc" }.repeat(32),
                    "bb".repeat(32),
                    4096,
                    url,
                    300,
                );
                let reply = Reply {
                    method: MachineHttpMethod::PostJson,
                    path: scoped_path(BRIDGE_PROFILE_GENERATION_DOWNLOAD_CAPABILITY_PATH_TEMPLATE),
                    response: Some(MachineHttpResponse::new(
                        200,
                        serde_json::to_vec(&descriptor)?,
                    )),
                };
                // The original local operation owner survives the entire
                // network gap and is not reacquired by the resumed Sync.
                let _operation = ClosedSyncAdmission::try_acquire(&ready)?
                    .ok_or("missing original operation admission")?;
                let reconciles = Cell::new(0);
                let resumes = Cell::new(0);
                let result = recover_save_after_reconnect(
                    &intent,
                    &mut probe,
                    ShippingCompositionError::SyncUnconfirmed,
                    Some(HttpFailure::ConnectionReset),
                    || {
                        reconciles.set(reconciles.get() + 1);
                        assert!(
                            ClosedSyncAdmission::try_acquire(&ready)
                                .ok()
                                .flatten()
                                .is_none()
                        );
                        if ownership_reconciled {
                            Ok(())
                        } else {
                            Err(ShippingCompositionError::SyncLeaseConflict)
                        }
                    },
                    || {
                        assert_eq!(reconciles.get(), 1);
                        assert!(ownership_reconciled);
                        resumes.set(resumes.get() + 1);
                        let workspace = root
                            .open_profile_current(&intent.tenant_id, &intent.profile_id)
                            .map_err(|_| ShippingCompositionError::SyncUnconfirmed)?;
                        assert!(
                            ClosedSyncAdmission::try_acquire(&workspace)
                                .map_err(|_| ShippingCompositionError::SyncUnconfirmed)?
                                .is_none()
                        );
                        let mut coordinator =
                            ControlPlaneCoordinator::for_local_current_restore(reply);
                        let current = coordinator
                            .download_capability(&intent.tenant_id, &intent.profile_id)
                            .map_err(|_| ShippingCompositionError::SyncUnconfirmed)?;
                        let progress = reconcile_pending_current(
                            &root, &workspace, &device, &pending, &current,
                        )
                        .map_err(closed_ready_error)?;
                        assert_eq!(
                            progress,
                            Some(ClosedSaveProgress::from_unchanged(!newer_edits))
                        );
                        Ok(())
                    },
                );
                assert_eq!(reconciles.get(), usize::from(authorized));
                assert_eq!(
                    resumes.get(),
                    usize::from(authorized && ownership_reconciled)
                );
                assert!(probe.response.is_none());
                let after = root.open_profile_current(&intent.tenant_id, &intent.profile_id)?;
                assert_eq!(fs::read(&file)?, expected_bytes);
                if authorized && exact && ownership_reconciled {
                    assert_eq!(result, Ok(()));
                    assert_eq!(after.profile_version(), 12);
                    assert_eq!(after.base_generation_id(), Some(&candidate));
                    assert!(after.pending_sync().is_none());
                    assert_eq!(dirty.exists(), newer_edits);
                } else {
                    assert_eq!(
                        result,
                        Err(if authorized && !ownership_reconciled {
                            ShippingCompositionError::SyncLeaseConflict
                        } else if authorized {
                            ShippingCompositionError::SyncVersionConflict
                        } else {
                            ShippingCompositionError::SyncUnconfirmed
                        })
                    );
                    assert_eq!(after.profile_version(), 11);
                    assert_eq!(after.base_generation_id(), Some(&base));
                    assert_eq!(after.pending_sync(), Some(&pending));
                    assert_eq!(fs::read(&dirty)?, b"local-unsynced-v2");
                }
            }
            Ok(())
        }
    }

    #[cfg(test)]
    mod retirement_replay_tests {
        use super::{ShippingControlPlaneError, admit_retirement_with_uncertain_retry};
        use std::time::Duration;

        #[test]
        fn temporary_transport_failure_replays_only_the_same_admission_once() {
            let mut outcomes = [Err(ShippingControlPlaneError::Transport), Ok(true)].into_iter();
            let mut waits = Vec::new();
            let result = admit_retirement_with_uncertain_retry(
                || outcomes.next().expect("one bounded replay"),
                |delay| waits.push(delay),
            );
            assert_eq!(result, Ok(true));
            assert_eq!(waits, vec![Duration::from_millis(250)]);
        }

        #[test]
        fn definitive_denial_or_no_predecessor_never_retries() {
            for result in [Err(ShippingControlPlaneError::HttpStatus), Ok(false)] {
                let mut attempts = 0;
                let observed = admit_retirement_with_uncertain_retry(
                    || {
                        attempts += 1;
                        result
                    },
                    |_| panic!("unexpected replay delay"),
                );
                assert_eq!(observed, result);
                assert_eq!(attempts, 1);
            }
        }

        #[test]
        fn a_second_uncertain_response_never_loops_or_restarts_cold_proof() {
            let mut attempts = 0;
            let result = admit_retirement_with_uncertain_retry(
                || {
                    attempts += 1;
                    Err(ShippingControlPlaneError::HttpServerUncertain)
                },
                |_| {},
            );
            assert_eq!(result, Err(ShippingControlPlaneError::HttpServerUncertain));
            assert_eq!(attempts, 2);
        }
    }

    #[cfg(test)]
    mod native_writer_wait_tests {
        use super::{ShippingCompositionError, wait_for_native_writer_release};
        use std::time::Duration;

        #[test]
        fn same_sync_waits_for_native_file_release_with_backoff() {
            let mut probes = [Ok::<bool, ()>(false), Ok(false), Ok(true)].into_iter();
            let mut pauses = Vec::new();
            wait_for_native_writer_release(
                || probes.next().expect("three native lock probes"),
                |delay| pauses.push(delay),
                Duration::from_secs(120),
            )
            .expect("released native file lock");
            assert_eq!(pauses, vec![Duration::from_secs(1), Duration::from_secs(2)]);
        }

        #[test]
        fn native_writer_that_never_releases_times_out_without_retrying_save() {
            let mut probes = 0;
            let mut pauses = Vec::new();
            let result = wait_for_native_writer_release(
                || {
                    probes += 1;
                    Ok::<bool, ()>(false)
                },
                |delay| pauses.push(delay),
                Duration::ZERO,
            );
            assert!(matches!(
                result,
                Err(ShippingCompositionError::SyncUnconfirmed)
            ));
            assert_eq!(probes, 1);
            assert!(pauses.is_empty());
        }

        #[test]
        fn unknown_native_file_state_fails_closed_without_waiting() {
            let mut pauses = Vec::new();
            let result = wait_for_native_writer_release(
                || Err("native file state unavailable"),
                |delay| pauses.push(delay),
                Duration::from_secs(120),
            );
            assert!(matches!(
                result,
                Err(ShippingCompositionError::SyncUnconfirmed)
            ));
            assert!(pauses.is_empty());
        }
    }

    #[cfg(test)]
    mod local_successor_rebase_tests {
        use super::{
            ClosedReadySyncError, confirmed_successor_profile_version,
            rebase_local_current_after_exact_successor,
        };
        use crate::local_profile::MaterializationRoot;
        use profile_platform_primitives::{DeviceId, GenerationId, ProfileId, TenantId};
        use std::fs;

        fn fixture(
            profile_name: &str,
        ) -> Result<
            (
                tempfile::TempDir,
                MaterializationRoot,
                TenantId,
                ProfileId,
                DeviceId,
                GenerationId,
                GenerationId,
                crate::local_profile::GenerationWorkspace,
            ),
            Box<dyn std::error::Error>,
        > {
            let directory = tempfile::tempdir()?;
            let root = MaterializationRoot::open_or_create(directory.path())?;
            let tenant = TenantId::parse("tenant_local_rebase_01")?;
            let profile = ProfileId::parse(profile_name)?;
            let device = DeviceId::parse("device_local_rebase_01")?;
            let base = GenerationId::parse("generation_local_rebase_base")?;
            let successor = GenerationId::parse("generation_local_rebase_next")?;
            let draft = root.create_profile_current(&tenant, &profile, &base, 1)?;
            let workspace = root.update_profile_current_sync_base(&draft, &base, 11)?;
            fs::create_dir_all(workspace.path().join("user_data"))?;
            fs::write(
                workspace.path().join("user_data").join("prefs.js"),
                b"local browser preferences",
            )?;
            fs::write(
                workspace.path().join(".local-unsynced"),
                b"local-unsynced-v2",
            )?;
            Ok((
                directory, root, tenant, profile, device, base, successor, workspace,
            ))
        }

        #[test]
        fn exact_successor_uses_the_d1_predecessor_version_not_the_crm_projection() {
            assert_eq!(confirmed_successor_profile_version(11, 11), Ok(12),);
            assert_eq!(
                confirmed_successor_profile_version(11, 10),
                Err(ClosedReadySyncError::VersionConflict),
            );
            assert_eq!(
                confirmed_successor_profile_version(u64::MAX, u64::MAX),
                Err(ClosedReadySyncError::VersionConflict),
            );
        }

        #[test]
        fn marker_only_rebase_is_profile_agnostic() -> Result<(), Box<dyn std::error::Error>> {
            for profile_name in [
                "profile_local_rebase_alpha",
                "profile_local_rebase_beta",
                "profile_local_rebase_gamma",
            ] {
                let (_directory, root, tenant, profile, device, base, successor, workspace) =
                    fixture(profile_name)?;
                let inventory = workspace.inventory()?;
                assert_eq!(
                    rebase_local_current_after_exact_successor(
                        &root, &tenant, &profile, &device, &base, 11, &successor, 12, &inventory,
                    ),
                    Ok(()),
                );
                let updated = root.open_profile_current(&tenant, &profile)?;
                assert_eq!(updated.generation_id(), &successor);
                assert_eq!(updated.base_generation_id(), Some(&successor));
                assert_eq!(updated.profile_version(), 12);
                assert_eq!(updated.inventory()?, inventory);
                assert_eq!(
                    fs::read(updated.path().join("user_data").join("prefs.js"))?,
                    b"local browser preferences"
                );
                assert_eq!(
                    fs::read(updated.path().join(".local-unsynced"))?,
                    b"local-unsynced-v2"
                );
            }
            Ok(())
        }

        #[test]
        fn exact_same_device_successor_rebases_marker_only_and_keeps_local_bytes()
        -> Result<(), Box<dyn std::error::Error>> {
            let (_directory, root, tenant, profile, device, base, successor, workspace) =
                fixture("profile_local_rebase_01")?;
            let inventory = workspace.inventory()?;
            assert_eq!(
                rebase_local_current_after_exact_successor(
                    &root, &tenant, &profile, &device, &base, 11, &successor, 12, &inventory,
                ),
                Ok(())
            );
            let updated = root.open_profile_current(&tenant, &profile)?;
            assert_eq!(updated.generation_id(), &successor);
            assert_eq!(updated.base_generation_id(), Some(&successor));
            assert_eq!(updated.profile_version(), 12);
            assert_eq!(updated.inventory()?, inventory);
            assert_eq!(
                fs::read(updated.path().join("user_data").join("prefs.js"))?,
                b"local browser preferences"
            );
            assert_eq!(
                fs::read(updated.path().join(".local-unsynced"))?,
                b"local-unsynced-v2"
            );
            Ok(())
        }

        #[test]
        fn mismatched_local_version_refuses_rebase_without_mutating_any_marker_or_bytes()
        -> Result<(), Box<dyn std::error::Error>> {
            let (_directory, root, tenant, profile, device, base, successor, workspace) =
                fixture("profile_local_rebase_01")?;
            let inventory = workspace.inventory()?;
            assert_eq!(
                rebase_local_current_after_exact_successor(
                    &root, &tenant, &profile, &device, &base, 10, &successor, 11, &inventory,
                ),
                Err(ClosedReadySyncError::VersionConflict)
            );
            let unchanged = root.open_profile_current(&tenant, &profile)?;
            assert_eq!(unchanged.generation_id(), &base);
            assert_eq!(unchanged.base_generation_id(), Some(&base));
            assert_eq!(unchanged.profile_version(), 11);
            assert_eq!(unchanged.inventory()?, inventory);
            assert_eq!(
                fs::read(unchanged.path().join(".local-unsynced"))?,
                b"local-unsynced-v2"
            );
            Ok(())
        }
    }

    #[cfg(test)]
    mod pending_sync_descriptor_tests {
        use super::{pending_descriptor_matches_current, unmatched_pending_is_terminal_conflict};
        use crate::generation_reopen::GenerationDownloadCapability;
        use crate::local_profile::PendingSyncDescriptor;
        use profile_platform_primitives::GenerationId;

        #[test]
        fn pending_checkpoint_matches_only_the_exact_worker_current_descriptor()
        -> Result<(), Box<dyn std::error::Error>> {
            let candidate = GenerationId::parse("generation_pending_descriptor")?;
            let pending = PendingSyncDescriptor::new(
                candidate.clone(),
                [0x11; 32],
                [0x22; 32],
                4_096,
                [0x33; 32],
                2_048,
            )?;
            let exact = GenerationDownloadCapability::new(
                candidate.clone(),
                "tenant/profile/generation_pending_descriptor.bpgc".to_owned(),
                [0x11; 32],
                [0x22; 32],
                4_096,
                "https://example.invalid/signed".to_owned(),
                60,
            );
            assert!(pending_descriptor_matches_current(&pending, &exact));

            let wrong_digest = GenerationDownloadCapability::new(
                candidate.clone(),
                "tenant/profile/generation_pending_descriptor.bpgc".to_owned(),
                [0x12; 32],
                [0x22; 32],
                4_096,
                "https://example.invalid/signed".to_owned(),
                60,
            );
            assert!(!pending_descriptor_matches_current(&pending, &wrong_digest));

            let wrong_size = GenerationDownloadCapability::new(
                candidate,
                "tenant/profile/generation_pending_descriptor.bpgc".to_owned(),
                [0x11; 32],
                [0x22; 32],
                4_097,
                "https://example.invalid/signed".to_owned(),
                60,
            );
            assert!(!pending_descriptor_matches_current(&pending, &wrong_size));

            let base = GenerationId::parse("generation_previous_confirmed")?;
            let old_current = GenerationDownloadCapability::new(
                base.clone(),
                "tenant/profile/previous.bpgc".to_owned(),
                [0x44; 32],
                [0x55; 32],
                4_096,
                "https://example.invalid/signed".to_owned(),
                60,
            );
            assert!(
                !unmatched_pending_is_terminal_conflict(&pending, &old_current, Some(&base)),
                "an old CURRENT read cannot cancel an in-flight candidate"
            );
            assert!(
                unmatched_pending_is_terminal_conflict(&pending, &wrong_digest, Some(&base)),
                "the same committed candidate with mismatched digest is terminal"
            );
            let foreign = GenerationId::parse("generation_other_confirmed")?;
            let newer_current = GenerationDownloadCapability::new(
                foreign,
                "tenant/profile/other.bpgc".to_owned(),
                [0x66; 32],
                [0x77; 32],
                4_096,
                "https://example.invalid/signed".to_owned(),
                60,
            );
            assert!(
                unmatched_pending_is_terminal_conflict(&pending, &newer_current, Some(&base)),
                "another confirmed CURRENT must not be replayed as the local candidate"
            );
            Ok(())
        }
    }

    fn delivery_health_before_launch(
        pending: Option<crate::windows_delivery_runtime::PendingWindowsDeliveryHealthConfirmation>,
    ) -> Option<crate::local_browser_open::BeforeLaunch> {
        pending.map(|pending| {
            Box::new(move || {
                let started = pending.start_before_runtime_health().map_err(|_| ())?;
                let ready: crate::local_browser_open::ReadyConfirmation =
                    Box::new(move || started.confirm_after_runtime_ready().is_ok());
                Ok(Some(ready))
            }) as crate::local_browser_open::BeforeLaunch
        })
    }

    // Only a proven native Close admits automatic Sync. A failed launch,
    // unconfirmed SDK shutdown, or unproven writer leaves .local-unsynced
    // intact for the existing explicit closed-recovery owner instead.
    fn native_close_admits_automatic_sync(
        result: &Result<(), crate::local_browser_open::LocalOpenError>,
    ) -> bool {
        result.is_ok()
    }

    #[cfg(test)]
    mod native_close_proof_tests {
        use super::native_close_admits_automatic_sync;
        use crate::local_browser_open::LocalOpenError;

        #[test]
        fn only_proven_native_close_enters_automatic_cloud_sync() {
            assert!(native_close_admits_automatic_sync(&Ok(())));
            for error in [
                LocalOpenError::RuntimeUnavailable,
                LocalOpenError::IdentityPreparation,
                LocalOpenError::BrowserLaunchFailed,
                LocalOpenError::BrowserExitedBeforeReady,
                LocalOpenError::LaunchConfirmation,
                LocalOpenError::BrowserNotClosedCleanly,
                LocalOpenError::ProfileBusy,
                LocalOpenError::OperationInProgress,
                LocalOpenError::StaleLocalWorkspace,
                LocalOpenError::RestoreRequired,
            ] {
                assert!(
                    !native_close_admits_automatic_sync(&Err(error)),
                    "{error:?} must preserve local bytes for explicit recovery"
                );
            }
        }
    }

    pub fn run_initial(
        intent: &crate::generation_initialization::InitialProfileOpen,
    ) -> Result<(), ShippingCompositionError> {
        run_initial_attempt(intent, true)
    }

    fn initial_workspace(
        root: &MaterializationRoot,
        intent: &InitialProfileOpen,
    ) -> Result<Option<GenerationWorkspace>, ShippingCompositionError> {
        match root.open_profile_current(&intent.tenant_id, &intent.profile_id) {
            Ok(workspace) => Ok(Some(workspace)),
            Err(LocalProfileError::Io(std::io::ErrorKind::NotFound)) => Ok(None),
            // No remote read has occurred. An unreadable marker must never
            // authorize replacing the local copy or imply a cloud failure.
            Err(_) => Err(ShippingCompositionError::LocalOpen(
                crate::local_browser_open::LocalOpenError::InvalidLocalWorkspace,
            )),
        }
    }

    #[test]
    fn locked_current_marker_is_local_and_reopens_after_release()
    -> Result<(), Box<dyn std::error::Error>> {
        use crate::user_diagnostics::UserDiagnostic;
        use profile_platform_primitives::{ActorId, ProfileId, TenantId};
        use std::os::windows::fs::OpenOptionsExt;

        let scratch = tempfile::tempdir()?;
        let root = MaterializationRoot::open_or_create(scratch.path().join("profiles"))?;
        let intent = InitialProfileOpen {
            tenant_id: TenantId::parse("tenant_marker")?,
            actor_id: ActorId::parse("actor_marker")?,
            profile_id: ProfileId::parse("profile_marker")?,
            expected_version: 6,
            status: InitialProfileStatus::Ready,
        };
        assert!(initial_workspace(&root, &intent)?.is_none());
        let workspace = root.create_profile_current(
            &intent.tenant_id,
            &intent.profile_id,
            &GenerationId::parse("generation_marker")?,
            6,
        )?;
        let marker = workspace.path().join(".profile-generation");
        let before = std::fs::read(&marker)?;
        let lock = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(&marker)?;
        let error = initial_workspace(&root, &intent)
            .err()
            .ok_or("locked marker admitted")?;
        let diagnostic = UserDiagnostic::Launch(error);
        assert_eq!(diagnostic.code(), "BRIDGE_LOCAL_FOLDER_UNAVAILABLE");
        assert!(diagnostic.message().contains("folder permissions"));
        drop(lock);
        assert_eq!(std::fs::read(marker)?, before);
        assert_eq!(
            initial_workspace(&root, &intent)?
                .ok_or("missing")?
                .profile_version(),
            6
        );
        Ok(())
    }

    fn run_initial_attempt(
        intent: &crate::generation_initialization::InitialProfileOpen,
        retry_after_release: bool,
    ) -> Result<(), ShippingCompositionError> {
        // The CRM URI selects a profile, not authoritative cloud bytes.
        if recover_delivery_before_open()? {
            return Ok(());
        }
        let config = ShippingConfig::from_installation()?;
        let delivery = ActiveWindowsDeliveryRuntime::resolve_for_browser_open()
            .map_err(ShippingCompositionError::DeliveryRuntime)?;
        let binding =
            WindowsDeviceApplicationBinding::open(&config.device_application_binding_path)
                .map_err(|_| ShippingCompositionError::Configuration)?;
        if binding.tenant_id() != &intent.tenant_id || binding.actor_id() != &intent.actor_id {
            return Err(ShippingCompositionError::Configuration);
        }
        let root = MaterializationRoot::open_or_create(&config.materialization_root)
            .map_err(|_| ShippingCompositionError::Configuration)?;

        let mut effective = intent.clone();
        let initial = initial_workspace(&root, intent)?;
        // A live local owner may already be saving this profile. Route Open
        // to that owner before doing Restore or obtaining another cloud lease.
        if let Some(workspace) = &initial {
            if ClosedSyncAdmission::try_acquire(workspace)
                .map_err(|_| ShippingCompositionError::SyncUnconfirmed)?
                .is_none()
            {
                if request_reopen(&pipe_name(&root, intent, binding.device_id())) {
                    return Ok(());
                }
                let available = ClosedSyncAdmission::try_acquire(workspace)
                    .map_err(|_| ShippingCompositionError::SyncUnconfirmed)?
                    .is_some();
                if available && retry_after_release {
                    // The prior owner completed while this request was in
                    // the pipe. Start once with fresh local and cloud CURRENT.
                    return run_initial_attempt(intent, false);
                }
                return Err(ShippingCompositionError::LocalOpen(
                    crate::local_browser_open::LocalOpenError::OperationInProgress,
                ));
            }
        }
        let application = WindowsDeviceApplication::from_system(
            config.control_plane_origin.clone(),
            binding.clone(),
        )
        .map_err(|_| ShippingCompositionError::RestoreUnavailable)?;
        let mut transport = application.transport();
        let authority = read_open_current(intent, &mut transport)
            .map_err(|_| ShippingCompositionError::RestoreUnavailable)?;
        let reusable = initial.as_ref().is_some_and(|workspace| {
            crate::local_browser_open::matches_open_current(workspace, &authority)
        });
        match &authority {
            OpenCurrentAuthority::Draft { version } => {
                effective.status = InitialProfileStatus::Draft;
                effective.expected_version = *version;
                if initial.is_some() && !reusable {
                    return Err(ShippingCompositionError::SyncVersionConflict);
                }
            }
            OpenCurrentAuthority::Ready {
                generation,
                version,
                device_authorized,
            } => {
                effective.status = InitialProfileStatus::Ready;
                effective.expected_version = *version;
                if !reusable || !device_authorized {
                    let mut remote =
                        ControlPlaneCoordinator::for_local_current_restore(application.transport());
                    if reusable {
                        // Only the existing exact-generation device admission may
                        // authorize a newly bound machine. No R2 body is fetched.
                        let capability = remote
                            .download_capability(&intent.tenant_id, &intent.profile_id)
                            .map_err(|_| ShippingCompositionError::RestoreUnavailable)?;
                        if capability.generation_id() != generation {
                            return Err(ShippingCompositionError::SyncVersionConflict);
                        }
                    } else {
                        let reader = WindowsSignedGenerationObjectGet::from_system()
                            .map_err(|_| ShippingCompositionError::RestoreUnavailable)?;
                        let mut downloader = VerifiedGenerationObjectStreamDownloader::new(reader);
                        let epoch = now()?.value();
                        if let Some(workspace) = initial.as_ref() {
                            if !crate::generation_snapshot::clean_current_refresh_eligible(
                                workspace, generation, *version,
                            ) {
                                return Err(ShippingCompositionError::SyncVersionConflict);
                            }
                            refresh_authoritative_current(
                                &root,
                                &intent.tenant_id,
                                &intent.profile_id,
                                generation,
                                *version,
                                binding.device_id(),
                                epoch,
                                &mut remote,
                                &mut downloader,
                            )
                            .map_err(|_| ShippingCompositionError::RestoreUnavailable)?;
                        } else {
                            let cold_evidence = ensure_authoritative_current_with_cold_evidence(
                                &root,
                                &intent.tenant_id,
                                &intent.profile_id,
                                generation,
                                *version,
                                binding.device_id(),
                                epoch,
                                &mut remote,
                                &mut downloader,
                            )
                            .map_err(|_| ShippingCompositionError::RestoreUnavailable)?;
                            if let Some((digest, prelude)) = cold_evidence {
                                try_admit_retirement_after_cold_restore(
                                    &effective,
                                    &binding,
                                    &config.control_plane_origin,
                                    generation,
                                    *version,
                                    digest,
                                    &prelude,
                                );
                            }
                        }
                    }
                    // A concurrent remote Save may have advanced CURRENT during the GET.
                    let observed = read_open_current(intent, &mut transport)
                        .map_err(|_| ShippingCompositionError::RestoreUnavailable)?;
                    if observed
                        != (OpenCurrentAuthority::Ready {
                            generation: generation.clone(),
                            version: *version,
                            device_authorized: true,
                        })
                    {
                        return Err(ShippingCompositionError::SyncVersionConflict);
                    }
                }
            }
        }
        let workspace = crate::local_browser_open::prepare_local_workspace(&root, &effective)
            .map_err(ShippingCompositionError::LocalOpen)?;
        let operation = match ClosedSyncAdmission::try_acquire(&workspace)
            .map_err(|_| ShippingCompositionError::SyncUnconfirmed)?
        {
            Some(operation) => operation,
            None => {
                if request_reopen(&pipe_name(&root, intent, binding.device_id())) {
                    return Ok(());
                }
                let available = ClosedSyncAdmission::try_acquire(&workspace)
                    .map_err(|_| ShippingCompositionError::SyncUnconfirmed)?
                    .is_some();
                if available && retry_after_release {
                    return run_initial_attempt(intent, false);
                }
                return Err(ShippingCompositionError::LocalOpen(
                    crate::local_browser_open::LocalOpenError::OperationInProgress,
                ));
            }
        };
        let mut retained = match &authority {
            OpenCurrentAuthority::Ready {
                generation,
                version,
                ..
            } => {
                let owner = ProfileSessionLease::acquire(
                    &effective,
                    binding.device_id(),
                    generation,
                    &mut transport,
                )
                .map_err(closed_ready_error)?;
                // Claim and metadata read are separate effects; compare again
                // with the exact generation now protected by the live lease.
                let observed = read_open_current(intent, &mut transport)
                    .map_err(|_| ShippingCompositionError::RestoreUnavailable)?;
                if observed
                    != (OpenCurrentAuthority::Ready {
                        generation: generation.clone(),
                        version: *version,
                        device_authorized: true,
                    })
                    || !owner.is_healthy()
                {
                    return Err(ShippingCompositionError::SyncVersionConflict);
                }
                Some(owner)
            }
            OpenCurrentAuthority::Draft { version } => {
                let owner = ProfileSessionLease::acquire_draft(
                    &effective,
                    binding.device_id(),
                    &mut transport,
                )
                .map_err(closed_ready_error)?;
                let observed = read_open_current(intent, &mut transport)
                    .map_err(|_| ShippingCompositionError::RestoreUnavailable)?;
                if observed != (OpenCurrentAuthority::Draft { version: *version })
                    || !owner.is_healthy()
                {
                    return Err(ShippingCompositionError::SyncVersionConflict);
                }
                Some(owner)
            }
        };
        if let Some(owner) = retained.as_mut() {
            owner.reopen_runtime = Some((delivery.runtime_root().to_path_buf(), transport.clone()));
        }
        let activity = retained
            .as_ref()
            .and_then(|owner| owner.heartbeat.as_ref())
            .map(|heartbeat| heartbeat.activity.clone());
        if let Some(activity) = &activity {
            activity.set(Some(NativeActivity::Opening));
        }
        let mut saved = None;
        let mut reopen = SaveReopenGate::default();
        let result = crate::local_browser_open::open_with_before_launch_and_after_close(
            &root,
            &effective,
            binding.device_id(),
            delivery.runtime_root(),
            delivery_health_before_launch(delivery.pending_health_confirmation()),
            activity.as_ref().map(|activity| {
                activity.ready_callback(NativeActivity::Opening, NativeActivity::BrowserOpen)
            }),
            Some(&authority),
            |open_result| {
                if let Some(activity) = &activity {
                    activity.closed(&open_result);
                }
                // The native writer has been released. Only the existing closed
                // Sync owner may publish and confirm a new cloud generation.
                if native_close_admits_automatic_sync(&open_result) {
                    reopen = start_reopen_gate(&effective, &binding, &root, retained.as_ref());
                    saved = Some(observe_connection(None, || {
                        run_closed_sync_with_admission(
                            &effective,
                            &binding,
                            &root,
                            &config.control_plane_origin,
                            retained.as_ref(),
                            &mut reopen,
                        )
                    }));
                }
            },
        );
        result.map_err(ShippingCompositionError::LocalOpen)?;
        let (completed, connection_failure) =
            saved.ok_or(ShippingCompositionError::SyncUnconfirmed)?;
        let previously_confirmed = completed.as_ref().ok().cloned().flatten();
        let (completed, connection_failure) = match completed {
            Ok(confirmed) => observe_connection(None, || match retained.as_mut() {
                Some(owner) => owner
                    .finish(confirmed.is_some())
                    .map_err(closed_ready_error)
                    .map(|()| confirmed),
                None => Ok(confirmed),
            }),
            Err(error) => (Err(error), connection_failure),
        };
        if let Err(error) = &completed
            && save_failed_during_disconnect(*error, connection_failure)
        {
            // No native writer may reopen while the original cursor is
            // being reconciled. Keep the existing operation admission.
            reopen
                .quiesce()
                .map_err(ShippingCompositionError::LocalOpen)?;
            if let Some(owner) = retained.as_mut() {
                owner.stop_for_reconnect();
            }
            return recover_save_after_reconnect(
                &effective,
                &mut transport,
                *error,
                connection_failure,
                || match retained {
                    Some(owner) => owner.reconcile_closed_lease(&effective),
                    None => Ok(()),
                },
                || {
                    run_closed_sync_owned(
                        &effective,
                        &binding,
                        &root,
                        &config.control_plane_origin,
                        operation,
                        previously_confirmed,
                        &mut reopen,
                    )
                    .map(|_| ())
                },
            );
        }
        drop(retained);
        drop(operation);
        // Only now may a waiting pipe client retry normal Open against a
        // freshly read CURRENT. There is no second owner or timed pause.
        reopen
            .finish()
            .map_err(ShippingCompositionError::LocalOpen)?;
        finish_cleanup(
            &effective,
            &binding,
            &root,
            &config.control_plane_origin,
            completed?,
        );
        Ok(())
    }

    pub fn run_delivery_command(
        command: ShippingDeliveryCommand,
    ) -> Result<(), ShippingCompositionError> {
        let map_handoff_error = |error| match &command {
            ShippingDeliveryCommand::InstallStaged(_) => {
                ShippingCompositionError::FirstInstallation(error)
            }
            _ => ShippingCompositionError::DeliveryHandoff,
        };
        let (coordinator, current_executable) =
            delivery_process_context().map_err(map_handoff_error)?;
        let materialization_root = delivery_materialization_root(&coordinator)?;
        let guard = DeliveryActivationGuard::acquire(&materialization_root).map_err(|_| {
            map_handoff_error(
                crate::windows_delivery_handoff::DeliveryHandoffError::ActivationGuardUnavailable,
            )
        })?;
        match command {
            ShippingDeliveryCommand::InstallStaged(origin) => {
                let connection =
                    crate::installed_connection::InstalledConnection::prepare(&coordinator, origin)
                        .map_err(ShippingCompositionError::InstalledConnection)?;
                coordinator
                    .complete_installation(&guard, &current_executable)
                    .map_err(ShippingCompositionError::FirstInstallation)?;
                connection
                    .persist()
                    .map_err(ShippingCompositionError::InstalledConnection)?;
            }
            ShippingDeliveryCommand::ActivateStaged => coordinator
                .start_activation(&guard, std::process::id(), &current_executable)
                .map_err(|_| ShippingCompositionError::DeliveryHandoff)?,
            ShippingDeliveryCommand::HandoffArrived => coordinator
                .complete_arrival(&guard, &current_executable)
                .map_err(|_| ShippingCompositionError::DeliveryHandoff)?,
        }
        hold_activation_guard_until_process_exit(guard);
        Ok(())
    }

    fn recover_delivery_before_open() -> Result<bool, ShippingCompositionError> {
        let (coordinator, current_executable) =
            delivery_process_context().map_err(|_| ShippingCompositionError::DeliveryHandoff)?;
        if !coordinator
            .restart_recovery_pending()
            .map_err(|_| ShippingCompositionError::DeliveryHandoff)?
        {
            return Ok(false);
        }
        let materialization_root = delivery_materialization_root(&coordinator)?;
        let guard = DeliveryActivationGuard::acquire(&materialization_root)
            .map_err(|_| ShippingCompositionError::DeliveryHandoff)?;
        match coordinator
            .recover_or_resume_started(&guard, std::process::id(), &current_executable)
            .map_err(|_| ShippingCompositionError::DeliveryHandoff)?
        {
            DeliveryHandoffRestartDisposition::None => Ok(false),
            DeliveryHandoffRestartDisposition::TransferScheduled => {
                hold_activation_guard_until_process_exit(guard);
                Ok(true)
            }
            DeliveryHandoffRestartDisposition::RecoveryRequired => {
                Err(ShippingCompositionError::DeliveryRecoveryRequired)
            }
        }
    }

    fn delivery_process_context() -> Result<
        (DeliveryHandoffCoordinator, PathBuf),
        crate::windows_delivery_handoff::DeliveryHandoffError,
    > {
        let current_executable = env::current_exe().map_err(|_| {
            crate::windows_delivery_handoff::DeliveryHandoffError::InvalidCurrentProcess
        })?;
        let coordinator = DeliveryHandoffCoordinator::from_current_executable(&current_executable)?;
        Ok((coordinator, current_executable))
    }

    fn delivery_materialization_root(
        coordinator: &DeliveryHandoffCoordinator,
    ) -> Result<MaterializationRoot, ShippingCompositionError> {
        let path = coordinator
            .installed_profile_root()
            .map_err(|_| ShippingCompositionError::Configuration)?;
        MaterializationRoot::open_or_create(path)
            .map_err(|_| ShippingCompositionError::Configuration)
    }

    fn materialization_root_path() -> Result<PathBuf, ShippingCompositionError> {
        let (coordinator, _) =
            delivery_process_context().map_err(|_| ShippingCompositionError::Configuration)?;
        coordinator
            .installed_profile_root()
            .map_err(|_| ShippingCompositionError::Configuration)
    }

    fn hold_activation_guard_until_process_exit(guard: DeliveryActivationGuard) {
        // The OS releases the exclusive admission handle when this process terminates. Retaining it
        // closes the window between durable handoff evidence and the old process actually exiting.
        std::mem::forget(guard);
    }

    fn now() -> Result<UnixMillis, ShippingCompositionError> {
        let millis = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| ShippingCompositionError::Clock)?
            .as_millis();
        let millis = u64::try_from(millis).map_err(|_| ShippingCompositionError::Clock)?;
        Ok(UnixMillis::new(millis))
    }

    #[cfg(test)]
    mod physical_staging_closed_sync {
        use super::{
            ClosedSyncAdmission, MaterializationRoot, READY_SYNC_SNAPSHOT_STARTS, SaveReopenGate,
            TestLostCommitAckArm, WindowsDeviceApplicationBinding,
            pending_descriptor_matches_current, run_closed_sync_with_admission,
        };
        use crate::generation_initialization::{InitialProfileOpen, InitialProfileStatus};
        use crate::generation_reopen::GenerationReopenControlPort;
        use crate::shipping_control_plane::ControlPlaneCoordinator;
        use crate::windows_device_application::WindowsDeviceApplication;
        use profile_platform_primitives::ProfileId;
        use sha2::{Digest, Sha256};
        use std::io::{Read, Write};
        use std::path::{Path, PathBuf};

        pub(super) fn is_opted_in_disposable_restore(root: &Path, profile: &str) -> bool {
            if !root.is_absolute() {
                return false;
            }
            // Windows canonicalize yields a verbatim \\?\ path, while temp_dir
            // commonly uses a drive path. Compare the same path representation.
            let Ok(temp) = std::fs::canonicalize(std::env::temp_dir()) else {
                return false;
            };
            let Ok(scratch) = std::fs::canonicalize(root) else {
                return false;
            };
            scratch.starts_with(&temp)
                && scratch != temp
                && std::fs::read_to_string(scratch.join(".physical-staging-verified-restore"))
                    .as_deref()
                    .is_ok_and(|found| found == format!("restored-test-profile={profile}\n"))
        }

        #[test]
        fn staging_sync_requires_matching_authenticated_restore_marker()
        -> Result<(), Box<dyn std::error::Error>> {
            let root = std::env::temp_dir().join(format!(
                "profilebridge-physical-guard-{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)?
                    .as_nanos()
            ));
            std::fs::create_dir(&root)?;
            assert!(!is_opted_in_disposable_restore(&root, "profile_example_a"));
            std::fs::write(
                root.join(".physical-staging-verified-restore"),
                "restored-test-profile=profile_example_b\n",
            )?;
            assert!(!is_opted_in_disposable_restore(&root, "profile_example_a"));
            assert!(is_opted_in_disposable_restore(&root, "profile_example_b"));
            let canonical = std::fs::canonicalize(&root)?;
            assert!(!is_opted_in_disposable_restore(
                &canonical,
                "profile_example_a"
            ));
            assert!(is_opted_in_disposable_restore(
                &canonical,
                "profile_example_b"
            ));
            let canonical_temp = std::fs::canonicalize(std::env::temp_dir())?;
            assert!(!is_opted_in_disposable_restore(
                &canonical_temp,
                "profile_example_b"
            ));
            std::fs::remove_dir_all(root)?;
            Ok(())
        }

        /// Test-only, explicitly opted-in transport-refusal fault. No staging
        /// cloud host is reachable through this origin. The native profile
        /// remains openable and its CURRENT base, fingerprint and dirty WAL
        /// must be unchanged after the bounded Sync retry path fails.
        #[test]
        #[ignore = "requires previously restored disposable CURRENT and explicit loopback failure opt-in"]
        fn network_refusal_does_not_erase_local_ready_profile()
        -> Result<(), Box<dyn std::error::Error>> {
            if std::env::var("PROFILE_BRIDGE_TEST_FORCE_NETWORK_REFUSAL").as_deref()
                != Ok("YES_LOOPBACK_NO_CLOUD")
            {
                eprintln!("PHYSICAL_OFFLINE_SYNC_SKIPPED: no explicit fault opt-in");
                return Ok(());
            }
            let root_path = PathBuf::from(
                std::env::var_os("PROFILE_BRIDGE_TEST_CLOSED_SYNC_ROOT")
                    .ok_or("missing disposable CURRENT fixture")?,
            );
            let profile = std::env::var("PROFILE_BRIDGE_TEST_CLOSED_SYNC_PROFILE")?;
            if !is_opted_in_disposable_restore(&root_path, &profile) {
                return Err("refuse non-restored or non-disposable profile root".into());
            }
            let binding_path = PathBuf::from(
                std::env::var_os("PROFILE_BRIDGE_TEST_CLOSED_SYNC_BINDING")
                    .ok_or("missing disposable test binding")?,
            );
            let binding = WindowsDeviceApplicationBinding::open(&binding_path)?;
            let profile_id = ProfileId::parse(profile)?;
            let expected_version =
                std::env::var("PROFILE_BRIDGE_TEST_CLOSED_SYNC_VERSION")?.parse::<u64>()?;
            let root = MaterializationRoot::open_or_create(&root_path)?;
            let before = root.open_profile_current(binding.tenant_id(), &profile_id)?;
            if before.profile_version() != expected_version
                || before.base_generation_id().is_none()
                || before.pending_sync().is_some()
                || !crate::browser_execution::browser_writer_locks_absent(&before)?
            {
                return Err("fixture not a closed verified CURRENT".into());
            }
            let dirty_path = before.path().join(".local-unsynced");
            let dirty_bytes = std::fs::read(&dirty_path)?;
            if dirty_bytes != b"local-unsynced-v2" {
                return Err("test requires prior successful GUI CleanClose".into());
            }
            let fingerprint_path = before.path().join("camoufox-config.json");
            let fingerprint = std::fs::read(&fingerprint_path)?;
            let current_base = before.base_generation_id().cloned();
            let intent = InitialProfileOpen {
                tenant_id: binding.tenant_id().clone(),
                actor_id: binding.actor_id().clone(),
                profile_id: profile_id.clone(),
                expected_version,
                status: InitialProfileStatus::Ready,
            };
            let _sync_owner = ClosedSyncAdmission::try_acquire(&before)?
                .ok_or("another Sync owner already holds the fixture")?;
            let snapshots_before = READY_SYNC_SNAPSHOT_STARTS.with(std::cell::Cell::get);
            // Intentionally no D1/R2 route: refusal on local loopback. The
            // exact production Sync owner, retry and local checkpoint remain.
            eprintln!("R13_SCOPED_NETWORK_REFUSAL_STARTED");
            let result = run_closed_sync_with_admission(
                &intent,
                &binding,
                &root,
                "https://127.0.0.1:1",
                None,
                &mut SaveReopenGate::default(),
            );
            assert!(
                matches!(
                    result,
                    Err(super::ShippingCompositionError::SyncUnconfirmed)
                ),
                "offline Sync must refuse without granting a cloud receipt: {result:?}"
            );
            assert_eq!(
                READY_SYNC_SNAPSHOT_STARTS.with(std::cell::Cell::get),
                snapshots_before,
                "three failed auth attempts must perform zero native snapshots"
            );
            let after = root.open_profile_current(binding.tenant_id(), &profile_id)?;
            assert_eq!(after.profile_version(), expected_version);
            assert_eq!(after.base_generation_id(), current_base.as_ref());
            assert!(after.pending_sync().is_none());
            assert_eq!(std::fs::read(&dirty_path)?, dirty_bytes);
            assert_eq!(std::fs::read(&fingerprint_path)?, fingerprint);
            assert!(crate::browser_execution::browser_writer_locks_absent(
                &after
            )?);
            eprintln!("R13_SCOPED_NETWORK_REFUSAL_DIRTY_PROFILE_PRESERVED_PASS");
            Ok(())
        }
        /// Explicitly opted-in staging-only test. The original Rust Sync
        /// owner, signed R2 PUT and exact D1 CURRENT are all used unchanged.
        /// Only a separately restored/closed disposable scratch profile may
        /// be used; never point this test at the installed profile root.
        #[test]
        #[ignore = "mutates one explicitly opted-in staging TEST profile only"]
        fn authorized_test_profile_closed_sync_advances_exact_current()
        -> Result<(), Box<dyn std::error::Error>> {
            let Some(scratch) = std::env::var_os("PROFILE_BRIDGE_TEST_CLOSED_SYNC_ROOT") else {
                eprintln!("PHYSICAL_STAGING_SYNC_SKIPPED: no mutation fixture");
                return Ok(());
            };
            if std::env::var("PROFILE_BRIDGE_TEST_ALLOW_STAGING_MUTATION").as_deref()
                != Ok("YES_SCOPED_DISPOSABLE_PROFILE")
            {
                return Err("explicit staging TEST mutation admission required".into());
            }
            // A Save-only test must never silently acquire cloud-retirement
            // authority. A second exact opt-in covers this additional D1
            // admission and its later, server-owned predecessor deletion.
            let require_postsave_retirement =
                match std::env::var("PROFILE_BRIDGE_TEST_ALLOW_POSTSAVE_RETIREMENT") {
                    Err(std::env::VarError::NotPresent) => false,
                    Ok(value) if value == "YES_ONE_SCOPED_POSTSAVE_RETIREMENT" => true,
                    _ => return Err("invalid or ambiguous post-Save retirement opt-in".into()),
                };
            let scratch = PathBuf::from(scratch);
            let profile_text = std::env::var("PROFILE_BRIDGE_TEST_CLOSED_SYNC_PROFILE")?;
            if !is_opted_in_disposable_restore(&scratch, &profile_text) {
                return Err("refuse non-test or installed profile path".into());
            }
            let binding_path = std::env::var_os("PROFILE_BRIDGE_TEST_CLOSED_SYNC_BINDING")
                .ok_or("missing test device binding")?;
            let profile_id = ProfileId::parse(profile_text)?;
            let version =
                std::env::var("PROFILE_BRIDGE_TEST_CLOSED_SYNC_VERSION")?.parse::<u64>()?;
            let binding = WindowsDeviceApplicationBinding::open(&PathBuf::from(binding_path))?;
            let root = MaterializationRoot::open_or_create(&scratch)?;
            let workspace = root.open_profile_current(binding.tenant_id(), &profile_id)?;
            if workspace.profile_version() != version
                || workspace.base_generation_id().is_none()
                || std::fs::read(workspace.path().join(".local-unsynced"))? != b"local-unsynced-v2"
                || !crate::browser_execution::browser_writer_locks_absent(&workspace)?
            {
                return Err("test profile not a closed dirty verified CURRENT".into());
            }
            let cloud_owner = ClosedSyncAdmission::try_acquire(&workspace)?
                .ok_or("another cloud Sync owner already active")?;
            let intent = InitialProfileOpen {
                tenant_id: binding.tenant_id().clone(),
                actor_id: binding.actor_id().clone(),
                profile_id: profile_id.clone(),
                expected_version: version,
                status: InitialProfileStatus::Ready,
            };
            eprintln!("R6_STAGING_EXACT_CLOSED_SYNC_STARTED");
            let confirmed = run_closed_sync_with_admission(
                &intent,
                &binding,
                &root,
                "https://staging.alegria.by",
                None,
                &mut SaveReopenGate::default(),
            )?
            .ok_or("dirty closed STAGING test did not confirm a new Save")?;
            let after = root.open_profile_current(binding.tenant_id(), &profile_id)?;
            assert_eq!(after.profile_version(), version + 1);
            assert!(after.pending_sync().is_none());
            assert!(!after.path().join(".local-unsynced").exists());
            assert_eq!(after.base_generation_id(), Some(&confirmed.0));
            assert_eq!(confirmed.1, after.profile_version());
            eprintln!("R6_STAGING_EXACT_CLOSED_SYNC_CLEAN_LOCAL_PASS");
            // Match the production order: release the Sync owner BEFORE the
            // optional independent full-current GET and D1 retirement request.
            drop(cloud_owner);
            if require_postsave_retirement {
                if !super::try_admit_retirement_after_confirmed_save(
                    &intent,
                    &binding,
                    &root,
                    "https://staging.alegria.by",
                    &confirmed.0,
                    confirmed.1,
                ) {
                    return Err("post-Save independent proof or exact D1 admission refused".into());
                }
                eprintln!("R6_STAGING_POSTSAVE_PREDECESSOR_RETIREMENT_ADMITTED");
            }
            Ok(())
        }

        /// Check every descendant component, not only the canonical staging
        /// root: a Windows junction beneath TEMP must never redirect a native
        /// SQLite read into an installed or user-owned profile.
        fn require_disposable_regular_file(
            root: &Path,
            path: &Path,
        ) -> Result<(), Box<dyn std::error::Error>> {
            use std::os::windows::fs::MetadataExt;
            let root_meta = std::fs::symlink_metadata(root)?;
            if root_meta.file_type().is_symlink() || root_meta.file_attributes() & 0x0400 != 0 {
                return Err("K1 refuses a redirected scratch root".into());
            }
            let relative = path.strip_prefix(root)?;
            let mut current = root.to_path_buf();
            for component in relative.components() {
                if !matches!(component, std::path::Component::Normal(_)) {
                    return Err("K1 refuses a non-normal fixture path".into());
                }
                current.push(component.as_os_str());
                let metadata = std::fs::symlink_metadata(&current)?;
                if metadata.file_type().is_symlink() || metadata.file_attributes() & 0x0400 != 0 {
                    return Err("K1 refuses a symlink or Windows reparse descendant".into());
                }
            }
            if !std::fs::canonicalize(path)?.starts_with(std::fs::canonicalize(root)?)
                || !std::fs::symlink_metadata(path)?.is_file()
            {
                return Err("K1 refuses a non-regular or escaped source file".into());
            }
            Ok(())
        }

        /// Bounded full-file SHA-256; callers hold the one read-only source
        /// pathname and recheck it after all clone validation and Sync.
        fn physical_file_sha256(
            root: &Path,
            path: &Path,
        ) -> Result<(u64, [u8; 32]), Box<dyn std::error::Error>> {
            require_disposable_regular_file(root, path)?;
            let mut file = std::fs::File::open(path)?;
            let bytes = file.metadata()?.len();
            let mut sha = Sha256::new();
            let mut buffer = [0_u8; 65_536];
            loop {
                let read = file.read(&mut buffer)?;
                if read == 0 {
                    break;
                }
                sha.update(&buffer[..read]);
            }
            Ok((bytes, sha.finalize().into()))
        }

        /// Reject a magic-only/sparse substitute before a real SQLite engine
        /// independently proves the exact DB+WAL pair on disposable COPIES.
        fn require_populated_stress_wal(
            root: &Path,
            path: &Path,
        ) -> Result<(u64, [u8; 32]), Box<dyn std::error::Error>> {
            let fingerprint = physical_file_sha256(root, path)?;
            if fingerprint.0 < 65 * 1024 * 1024 {
                return Err("K1 SQLite stress WAL must contain >=65 MiB".into());
            }
            let mut file = std::fs::File::open(path)?;
            let mut header = [0_u8; 32];
            file.read_exact(&mut header)?;
            if !matches!(
                &header[..4],
                [0x37, 0x7f, 0x06, 0x82] | [0x37, 0x7f, 0x06, 0x83]
            ) || u32::from_be_bytes(header[4..8].try_into()?) != 3_007_000
            {
                return Err("K1 stress WAL has invalid SQLite header".into());
            }
            let page_size = u32::from_be_bytes(header[8..12].try_into()?);
            if !matches!(page_size, 512..=65_536)
                || !page_size.is_power_of_two()
                || (fingerprint.0 - 32) % (u64::from(page_size) + 24) != 0
            {
                return Err("K1 stress WAL has invalid page/frame alignment".into());
            }
            let mut buffer = [0_u8; 65_536];
            let mut populated = 0_u64;
            loop {
                let read = file.read(&mut buffer)?;
                if read == 0 {
                    break;
                }
                if buffer[..read].iter().any(|byte| *byte != 0) {
                    populated += 1;
                }
            }
            if populated < 260 {
                return Err("K1 stress WAL is sparse or unpopulated".into());
            }
            Ok(fingerprint)
        }

        #[test]
        fn k1_split_rejects_bad_alignment_and_sparse_fake_wal_without_staging()
        -> Result<(), Box<dyn std::error::Error>> {
            let root = tempfile::tempdir()?;
            let wal = root.path().join("k1-structured.sqlite-wal");
            let mut file = std::fs::File::create(&wal)?;
            let mut header = [0_u8; 32];
            header[..4].copy_from_slice(&[0x37, 0x7f, 0x06, 0x82]);
            header[4..8].copy_from_slice(&3_007_000_u32.to_be_bytes());
            header[8..12].copy_from_slice(&4096_u32.to_be_bytes());
            file.write_all(&header)?;
            let minimum = 65_u64 * 1024 * 1024;
            file.set_len(minimum)?;
            file.sync_all()?;
            drop(file);
            assert!(
                require_populated_stress_wal(root.path(), &wal).is_err(),
                "an aligned-looking header with invalid frame boundary is refused"
            );
            let frame_bytes = 4096_u64 + 24;
            let frames = (minimum - 32).div_ceil(frame_bytes);
            let file = std::fs::OpenOptions::new().write(true).open(&wal)?;
            file.set_len(32 + frames * frame_bytes)?;
            file.sync_all()?;
            drop(file);
            assert!(
                require_populated_stress_wal(root.path(), &wal).is_err(),
                "a frame-aligned but sparse magic-only fake is refused"
            );
            Ok(())
        }

        fn sqlite_clone_readback(
            sqlite_exe: &Path,
            db: &Path,
            query: &str,
        ) -> Result<String, Box<dyn std::error::Error>> {
            let result = std::process::Command::new(sqlite_exe)
                .arg("-batch")
                // Only a private temp clone is opened: SQLite may construct
                // its -shm index/checkpoint here, never on the source pair.
                .arg(db)
                .arg(query)
                .output()?;
            if !result.status.success() || !result.stderr.is_empty() || result.stdout.len() > 4096 {
                return Err("K1 SQLite clone validation failed".into());
            }
            Ok(String::from_utf8(result.stdout)?.trim().replace('\r', ""))
        }

        /// `k1-structured.sqlite` is an independent SQLite-engine-produced
        /// stress database, NEVER a replacement for Firefox `cookies.sqlite`.
        /// Its preexisting base contains an empty k1_wal_probe table. Exactly
        /// 1152 x 65536-byte rows must be committed ONLY in the WAL: SQLite
        /// must see none without the WAL, and all with it. This defeats a fake
        /// magic header, invalid checksum/salt or an ignored/truncated WAL.
        fn validate_sqlite_stress_pair(
            root: &Path,
            db: &Path,
            wal: &Path,
            sqlite_exe: &Path,
        ) -> Result<((u64, [u8; 32]), (u64, [u8; 32])), Box<dyn std::error::Error>> {
            let db_sha = physical_file_sha256(root, db)?;
            let wal_sha = require_populated_stress_wal(root, wal)?;
            let plain = tempfile::tempdir()?;
            let paired = tempfile::tempdir()?;
            let db_name = "k1-structured.sqlite";
            let plain_db = plain.path().join(db_name);
            let paired_db = paired.path().join(db_name);
            std::fs::copy(db, &plain_db)?;
            std::fs::copy(db, &paired_db)?;
            std::fs::copy(wal, paired.path().join("k1-structured.sqlite-wal"))?;
            let base = sqlite_clone_readback(
                sqlite_exe,
                &plain_db,
                "PRAGMA integrity_check(1); SELECT count(*) FROM k1_wal_probe;",
            )?;
            let activated = sqlite_clone_readback(
                sqlite_exe,
                &paired_db,
                "PRAGMA integrity_check(1); SELECT count(*), sum(length(payload)), sum(length(payload)!=65536) FROM k1_wal_probe;",
            )?;
            if base != "ok\n0" || activated != "ok\n1152|75497472|0" {
                return Err("K1 SQLite WAL-only committed rows/integrity not verified".into());
            }
            if physical_file_sha256(root, db)? != db_sha
                || physical_file_sha256(root, wal)? != wal_sha
            {
                return Err("K1 original SQLite source changed during clone inspection".into());
            }
            Ok((db_sha, wal_sha))
        }

        /// The real browser cookie database is a separate, naturally sized
        /// source. Its WAL may legitimately be absent/empty after CleanClose.
        /// An independent SQLite engine opens ONLY this disposable copy;
        /// Firefox provenance/CleanClose remains a separately recorded GUI
        /// acceptance, never inferred from a file name or magic header.
        fn optional_native_wal_sha(
            root: &Path,
            wal: &Path,
        ) -> Result<Option<(u64, [u8; 32])>, Box<dyn std::error::Error>> {
            match std::fs::symlink_metadata(wal) {
                Ok(_) => Ok(Some(physical_file_sha256(root, wal)?)),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
                Err(error) => Err(error.into()),
            }
        }

        fn validate_native_cookie_pair(
            root: &Path,
            db: &Path,
            wal: &Path,
            sqlite_exe: &Path,
        ) -> Result<((u64, [u8; 32]), Option<(u64, [u8; 32])>), Box<dyn std::error::Error>>
        {
            let db_sha = physical_file_sha256(root, db)?;
            let wal_sha = optional_native_wal_sha(root, wal)?;
            let clone = tempfile::tempdir()?;
            let copied_db = clone.path().join("cookies.sqlite");
            std::fs::copy(db, &copied_db)?;
            if wal_sha.is_some() {
                std::fs::copy(wal, clone.path().join("cookies.sqlite-wal"))?;
            }
            let observed = sqlite_clone_readback(
                sqlite_exe,
                &copied_db,
                "PRAGMA integrity_check(1); SELECT count(*) FROM sqlite_master WHERE type='table' AND name='moz_cookies';",
            )?;
            if observed != "ok\n1" {
                return Err("K1 native Firefox cookie DB clone failed SQLite validation".into());
            }
            if physical_file_sha256(root, db)? != db_sha
                || optional_native_wal_sha(root, wal)? != wal_sha
            {
                return Err("K1 native cookie source changed during clone inspection".into());
            }
            Ok((db_sha, wal_sha))
        }

        /// ONE real signed Windows Sync on a closed disposable staging profile:
        /// (1) natural Firefox cookie DB and optional WAL, never fabricated,
        /// (2) separate SQLite-created >=65 MiB WAL stress pair whose WAL-only
        /// committed rows are proved by SQLite on private clones. The real D1
        /// Commit must apply with 2xx, lose ONLY its ACK and Observe ACTIVE_EXACT.
        /// Exact N+1/no N+2 and source SHA are checked. Cold Restore/browser
        /// semantics and Firefox producer receipt remain independent evidence;
        /// this ignored test alone is NOT overall K1 GO or run authorization.
        #[test]
        #[ignore = "requires separately owner-authorized disposable Firefox+valid SQLite WAL fixture and real signed staging Commit"]
        fn authorized_test_profile_k1_split_wal_lost_commit_ack_exact_current()
        -> Result<(), Box<dyn std::error::Error>> {
            if std::env::var("PROFILE_BRIDGE_TEST_ALLOW_STAGING_MUTATION").as_deref()
                != Ok("YES_SCOPED_DISPOSABLE_PROFILE")
                || std::env::var("PROFILE_BRIDGE_TEST_LOST_COMMIT_ACK_STRUCTURED_WAL_65MIB")
                    .as_deref()
                    != Ok("YES_ONE_DISPOSABLE_WAL_ACK_LOSS")
            {
                return Err("separate exact disposable K1 staging authorization required".into());
            }
            // An older ignored fault may otherwise abort this process AFTER
            // the real D1 Commit and before the new K1 receipt is persisted.
            if std::env::var_os("PROFILE_BRIDGE_TEST_ABORT_AFTER_CONFIRMED_COMMIT").is_some() {
                return Err("refuse conflicting inherited post-Commit abort switch".into());
            }
            let sqlite_exe = PathBuf::from(
                std::env::var_os("PROFILE_BRIDGE_TEST_SQLITE3_EXE")
                    .ok_or("missing exact disposable K1 SQLite validator executable")?,
            );
            if !sqlite_exe.is_absolute() || !sqlite_exe.is_file() {
                return Err("K1 SQLite validator must be an existing absolute executable".into());
            }
            let scratch = PathBuf::from(
                std::env::var_os("PROFILE_BRIDGE_TEST_CLOSED_SYNC_ROOT")
                    .ok_or("missing disposable K1 scratch root")?,
            );
            let profile_text = std::env::var("PROFILE_BRIDGE_TEST_CLOSED_SYNC_PROFILE")?;
            if !is_opted_in_disposable_restore(&scratch, &profile_text) {
                return Err("refuse installed or non-restored K1 profile".into());
            }
            let profile_id = ProfileId::parse(profile_text)?;
            let version =
                std::env::var("PROFILE_BRIDGE_TEST_CLOSED_SYNC_VERSION")?.parse::<u64>()?;
            let binding = WindowsDeviceApplicationBinding::open(&PathBuf::from(
                std::env::var_os("PROFILE_BRIDGE_TEST_CLOSED_SYNC_BINDING")
                    .ok_or("missing exact device binding")?,
            ))?;
            let root = MaterializationRoot::open_or_create(&scratch)?;
            let before = root.open_profile_current(binding.tenant_id(), &profile_id)?;
            let old_base = before
                .base_generation_id()
                .ok_or("fixture requires an already verified READY generation")?
                .clone();
            if before.profile_version() != version
                || before.pending_sync().is_some()
                || std::fs::read(before.path().join(".local-unsynced"))? != b"local-unsynced-v2"
                || !crate::browser_execution::browser_writer_locks_absent(&before)?
            {
                return Err("K1 fixture is not a closed dirty CURRENT".into());
            }
            let old_path = before.path().to_path_buf();
            let native_db = old_path.join("user_data/cookies.sqlite");
            let native_wal = old_path.join("user_data/cookies.sqlite-wal");
            // Preparer atomically renames a complete pair directory into
            // user_data; a running snapshot can never see only one half.
            let stress_db = old_path.join("user_data/k1-structured/k1-structured.sqlite");
            let stress_wal = old_path.join("user_data/k1-structured/k1-structured.sqlite-wal");
            let native_before =
                validate_native_cookie_pair(root.path(), &native_db, &native_wal, &sqlite_exe)?;
            let stress_before =
                validate_sqlite_stress_pair(root.path(), &stress_db, &stress_wal, &sqlite_exe)?;
            eprintln!(
                "K1_SPLIT_NATIVE_COOKIE_WAL_OBSERVED;present={};bytes={};STRUCTURED_SQLITE_WAL_BYTES={}",
                native_before.1.is_some(),
                native_before.1.map_or(0, |entry| entry.0),
                stress_before.1.0,
            );
            let app = WindowsDeviceApplication::from_system(
                "https://staging.alegria.by",
                binding.clone(),
            )?;
            let mut read_only = ControlPlaneCoordinator::for_local_current_restore(app.transport());
            let old_cloud = read_only.download_capability(binding.tenant_id(), &profile_id)?;
            if old_cloud.generation_id() != &old_base {
                return Err("staging D1 CURRENT differs from exact local base".into());
            }
            let intent = InitialProfileOpen {
                tenant_id: binding.tenant_id().clone(),
                actor_id: binding.actor_id().clone(),
                profile_id: profile_id.clone(),
                expected_version: version,
                status: InitialProfileStatus::Ready,
            };
            let _sync_owner = ClosedSyncAdmission::try_acquire(&before)?
                .ok_or("another Sync already owns the K1 fixture")?;
            let ack = TestLostCommitAckArm::arm(&root, &intent)?;
            run_closed_sync_with_admission(
                &intent,
                &binding,
                &root,
                "https://staging.alegria.by",
                None,
                &mut SaveReopenGate::default(),
            )?;
            assert!(
                ack.proved(),
                "real signed 2xx Commit ACK was not masked exactly once"
            );
            drop(ack);
            let current = read_only.download_capability(binding.tenant_id(), &profile_id)?;
            let after = root.open_profile_current(binding.tenant_id(), &profile_id)?;
            assert_ne!(current.generation_id(), &old_base, "D1 must advance to N+1");
            assert_eq!(after.generation_id(), current.generation_id());
            assert_eq!(after.base_generation_id(), Some(current.generation_id()));
            assert_eq!(
                after.profile_version(),
                version
                    .checked_add(1)
                    .ok_or("K1 profile version overflow")?
            );
            assert_eq!(
                after.path(),
                old_path.as_path(),
                "working folder must not be replaced"
            );
            assert!(after.pending_sync().is_none(), "no unknown prepared N+2");
            assert!(!after.path().join(".local-unsynced").exists());
            assert_eq!(
                (
                    physical_file_sha256(root.path(), &native_db)?,
                    optional_native_wal_sha(root.path(), &native_wal)?
                ),
                native_before,
                "natural Firefox cookie DB/WAL source bytes must remain identical"
            );
            assert_eq!(
                (
                    physical_file_sha256(root.path(), &stress_db)?,
                    physical_file_sha256(root.path(), &stress_wal)?
                ),
                stress_before,
                "independent valid SQLite stress DB/WAL source bytes must remain identical"
            );

            // Re-enter the ACTUAL shipping Sync on clean CURRENT under the
            // same held admission. It must be a no-op, not a second Commit or
            // candidate generation. Re-read D1 rather than trusting the
            // earlier response, and re-open the local persisted marker.
            run_closed_sync_with_admission(
                &intent,
                &binding,
                &root,
                "https://staging.alegria.by",
                None,
                &mut SaveReopenGate::default(),
            )?;
            let still_current = read_only.download_capability(binding.tenant_id(), &profile_id)?;
            let still_local = root.open_profile_current(binding.tenant_id(), &profile_id)?;
            assert_eq!(
                still_current.generation_id(),
                current.generation_id(),
                "no D1 N+2"
            );
            assert_eq!(
                still_local.generation_id(),
                current.generation_id(),
                "no local N+2"
            );
            assert_eq!(
                still_local.base_generation_id(),
                Some(current.generation_id())
            );
            assert_eq!(still_local.profile_version(), after.profile_version());
            assert_eq!(still_local.path(), old_path.as_path());
            assert!(still_local.pending_sync().is_none());
            assert!(!still_local.path().join(".local-unsynced").exists());
            assert_eq!(
                (
                    physical_file_sha256(root.path(), &native_db)?,
                    optional_native_wal_sha(root.path(), &native_wal)?
                ),
                native_before
            );
            assert_eq!(
                (
                    physical_file_sha256(root.path(), &stress_db)?,
                    physical_file_sha256(root.path(), &stress_wal)?
                ),
                stress_before
            );
            eprintln!(
                "K1_SPLIT_NATIVE_COOKIE_AND_STRUCTURED_SQLITE_65MIB_LOST_ACK_EXACT_CURRENT_SOURCE_PASS;COLD_RESTORE_AND_BROWSER_UNPROVEN"
            );
            Ok(())
        }

        /// Run only AFTER the separate ignored closed-Sync test was aborted
        /// at TEST_ONLY_POSTCOMMIT_LOCAL_RECEIPT_INTERRUPTION. This proves
        /// exact CURRENT adoption by the existing pending-only recovery path,
        /// preserving the original fingerprint and producing no N+2.
        #[test]
        #[ignore = "requires explicitly authorized disposable staging scratch with a real post-Commit interrupted Prepared descriptor"]
        fn authorized_test_profile_postcommit_exact_recovery()
        -> Result<(), Box<dyn std::error::Error>> {
            if std::env::var("PROFILE_BRIDGE_TEST_ALLOW_STAGING_MUTATION").as_deref()
                != Ok("YES_SCOPED_DISPOSABLE_PROFILE")
            {
                return Err("explicit disposable test mutation admission required".into());
            }
            let scratch = PathBuf::from(
                std::env::var_os("PROFILE_BRIDGE_TEST_CLOSED_SYNC_ROOT")
                    .ok_or("missing disposable restored scratch root")?,
            );
            let profile_text = std::env::var("PROFILE_BRIDGE_TEST_CLOSED_SYNC_PROFILE")?;
            if !is_opted_in_disposable_restore(&scratch, &profile_text) {
                return Err("refuse non-restored or non-disposable profile".into());
            }
            let profile_id = ProfileId::parse(profile_text)?;
            let version =
                std::env::var("PROFILE_BRIDGE_TEST_CLOSED_SYNC_VERSION")?.parse::<u64>()?;
            let binding = WindowsDeviceApplicationBinding::open(&PathBuf::from(
                std::env::var_os("PROFILE_BRIDGE_TEST_CLOSED_SYNC_BINDING")
                    .ok_or("missing exact test binding")?,
            ))?;
            let root = MaterializationRoot::open_or_create(&scratch)?;
            let before = root.open_profile_current(binding.tenant_id(), &profile_id)?;
            let pending = before
                .pending_sync()
                .ok_or("post-Commit abort must preserve Prepared descriptor")?
                .clone();
            if pending.is_committed()
                || before.profile_version() != version
                || before.base_generation_id().is_none()
                || std::fs::read(before.path().join(".local-unsynced"))? != b"local-unsynced-v2"
                || !crate::browser_execution::browser_writer_locks_absent(&before)?
            {
                return Err("fixture not an interrupted post-Commit local checkpoint".into());
            }
            let fingerprint = std::fs::read(before.path().join("camoufox-config.json"))?;
            let application = WindowsDeviceApplication::from_system(
                "https://staging.alegria.by",
                binding.clone(),
            )?;
            let mut read_only =
                ControlPlaneCoordinator::for_local_current_restore(application.transport());
            let current = read_only.download_capability(binding.tenant_id(), &profile_id)?;
            if !pending_descriptor_matches_current(&pending, &current) {
                return Err("D1 CURRENT is not the exact interrupted candidate".into());
            }
            let _sync_owner = ClosedSyncAdmission::try_acquire(&before)?
                .ok_or("another Sync process owns this profile")?;
            let intent = InitialProfileOpen {
                tenant_id: binding.tenant_id().clone(),
                actor_id: binding.actor_id().clone(),
                profile_id: profile_id.clone(),
                expected_version: version,
                status: InitialProfileStatus::Ready,
            };
            run_closed_sync_with_admission(
                &intent,
                &binding,
                &root,
                "https://staging.alegria.by",
                None,
                &mut SaveReopenGate::default(),
            )?;
            let after = root.open_profile_current(binding.tenant_id(), &profile_id)?;
            assert_eq!(after.profile_version(), version + 1);
            assert_eq!(after.base_generation_id(), Some(current.generation_id()));
            assert!(after.pending_sync().is_none());
            assert!(!after.path().join(".local-unsynced").exists());
            assert_eq!(
                std::fs::read(after.path().join("camoufox-config.json"))?,
                fingerprint
            );
            eprintln!("TEST_ONLY_POSTCOMMIT_EXACT_RECOVERY_NO_N_PLUS_TWO_PASS");
            Ok(())
        }
    }

    #[cfg(test)]
    mod closed_sync_retry_tests {
        use super::{
            ClosedReadySyncError, MAX_CLOSED_SYNC_ATTEMPTS, ShippingControlPlaneError,
            classify_control_plane_refusal, classify_prepare_refusal, next_sync_retry_delay,
        };
        use crate::generation_initialization::InitialProfileError;

        #[test]
        fn closed_sync_stops_after_three_attempts_without_long_lived_retry_process() {
            assert_eq!(MAX_CLOSED_SYNC_ATTEMPTS, 3);
            // Only two pauses are possible before the owner exits.
            assert_eq!(next_sync_retry_delay(2), 4);
            assert_eq!(next_sync_retry_delay(4), 4);
        }

        #[test]
        fn recognized_server_refusal_is_terminal_but_uncertain_transport_remains_retryable() {
            assert_eq!(
                classify_prepare_refusal(InitialProfileError::ServerRejected),
                ClosedReadySyncError::ServerRejected
            );
            assert_eq!(
                classify_prepare_refusal(InitialProfileError::LeaseConflict),
                ClosedReadySyncError::LeaseConflict
            );
            assert_eq!(
                classify_prepare_refusal(InitialProfileError::Authorization),
                ClosedReadySyncError::Unconfirmed
            );
            assert_eq!(
                classify_control_plane_refusal(ShippingControlPlaneError::HttpStatus),
                ClosedReadySyncError::ServerRejected
            );
            assert_eq!(
                classify_control_plane_refusal(ShippingControlPlaneError::HttpServerUncertain),
                ClosedReadySyncError::Unconfirmed
            );
            assert_eq!(
                classify_control_plane_refusal(ShippingControlPlaneError::Transport),
                ClosedReadySyncError::Unconfirmed
            );
        }
    }
}

#[cfg(test)]
mod tests {
    #[cfg(not(windows))]
    #[test]
    fn non_windows_shipping_binary_has_no_browser_or_sync_fallback()
    -> Result<(), Box<dyn std::error::Error>> {
        use super::{ShippingCompositionError, run_closed_profile_sync, run_initial_profile};
        use crate::generation_initialization::{InitialProfileOpen, InitialProfileStatus};
        use profile_platform_primitives::{ActorId, ProfileId, TenantId};

        let intent = InitialProfileOpen {
            tenant_id: TenantId::parse("tenant_01JLOCAL")?,
            actor_id: ActorId::parse("actor_01JLOCAL")?,
            profile_id: ProfileId::parse("profile_01JLOCAL")?,
            expected_version: 1,
            status: InitialProfileStatus::Draft,
        };
        assert!(matches!(
            run_initial_profile(&intent),
            Err(ShippingCompositionError::UnsupportedPlatform)
        ));
        assert!(matches!(
            run_closed_profile_sync(&intent),
            Err(ShippingCompositionError::UnsupportedPlatform)
        ));
        Ok(())
    }
}

// A physically run, read-only staging CURRENT acceptance probe.
// No user profile, D1/R2 mutation or installed runtime is changed.
#[cfg(all(windows, test))]
mod physical_cloud_current_restore {
    use crate::authoritative_generation::ensure_authoritative_current_with_cold_evidence;
    use crate::generation_reopen::{
        GenerationReopenControlPort, VerifiedGenerationObjectStreamDownloader,
    };
    use crate::local_profile::MaterializationRoot;
    use crate::shipping_control_plane::ControlPlaneCoordinator;
    use crate::windows_device_application::{
        WindowsDeviceApplication, WindowsDeviceApplicationBinding,
    };
    use crate::windows_generation_get::WindowsSignedGenerationObjectGet;
    use profile_platform_primitives::ProfileId;
    use std::path::PathBuf;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    #[ignore = "requires a bound Windows device and explicitly selected staging test profile; waits real signed URL lifetime"]
    fn staging_expired_signed_get_and_fresh_capability() -> Result<(), Box<dyn std::error::Error>> {
        use crate::generation_reopen::SignedGenerationObjectStreamGetPort;
        let root = PathBuf::from(
            std::env::var_os("PROFILE_BRIDGE_TEST_COLD_RESTORE_ROOT")
                .ok_or("missing scratch root")?,
        );
        if !root.is_absolute()
            || !root.starts_with(std::env::temp_dir())
            || !root.is_dir()
            || std::fs::read_dir(&root)?.next().is_some()
        {
            return Err("refuse nonempty or nonscratch root".into());
        }
        let binding = WindowsDeviceApplicationBinding::open(&PathBuf::from(
            std::env::var_os("PROFILE_BRIDGE_TEST_COLD_RESTORE_BINDING")
                .ok_or("missing binding")?,
        ))?;
        let profile_id =
            ProfileId::parse(&std::env::var("PROFILE_BRIDGE_TEST_COLD_RESTORE_PROFILE")?)?;
        let app =
            WindowsDeviceApplication::from_system("https://staging.alegria.by", binding.clone())?;
        let mut control = ControlPlaneCoordinator::for_local_current_restore(app.transport());
        let cap = control.download_capability(binding.tenant_id(), &profile_id)?;
        let url = cap.signed_url().ok_or("missing signed capability")?;
        let mut http = WindowsSignedGenerationObjectGet::from_system()?;
        let received = http.get_exact_stream(url, cap.container_bytes(), &mut std::io::sink())?;
        assert_eq!(received, 200);
        let ttl = cap.expires_seconds();
        assert!((1..=300).contains(&ttl));
        eprintln!("SIGNED_GET_VALID_HTTP=200 TTL_SECONDS={ttl}");
        std::thread::sleep(std::time::Duration::from_secs(u64::from(ttl) + 5));
        let expired = http.get_exact_stream(url, cap.container_bytes(), &mut std::io::sink())?;
        assert_eq!(expired, 403);
        eprintln!("EXPIRED_GET_HTTP={expired}");
        let fresh = control.download_capability(binding.tenant_id(), &profile_id)?;
        assert_eq!(fresh.generation_id(), cap.generation_id());
        assert_eq!(fresh.container_digest(), cap.container_digest());
        assert_eq!(fresh.container_bytes(), cap.container_bytes());
        assert!(fresh.signed_url() != cap.signed_url());
        let mut downloader = VerifiedGenerationObjectStreamDownloader::new(http);
        let verified = downloader.download_to_temporary_file(&fresh, &root)?;
        drop(verified);
        eprintln!("FRESH_SIGNED_GET_EXACT_DIGEST_PASS");
        Ok(())
    }

    #[test]
    #[ignore = "requires a bound Windows device and a fresh disposable staging Restore root"]
    fn staging_verified_current_cold_restore_to_scratch() -> Result<(), Box<dyn std::error::Error>>
    {
        let Some(root_path) = std::env::var_os("PROFILE_BRIDGE_TEST_COLD_RESTORE_ROOT") else {
            eprintln!("PHYSICAL_STAGING_RESTORE_SKIPPED: no cloud fixture");
            return Ok(());
        };
        let binding_path = std::env::var_os("PROFILE_BRIDGE_TEST_COLD_RESTORE_BINDING")
            .ok_or("incomplete cloud fixture: binding")?;
        let profile_id_text = std::env::var("PROFILE_BRIDGE_TEST_COLD_RESTORE_PROFILE")
            .map_err(|_| "incomplete cloud fixture: profile")?;
        let version = std::env::var("PROFILE_BRIDGE_TEST_COLD_RESTORE_VERSION")
            .map_err(|_| "incomplete cloud fixture: version")?
            .parse::<u64>()?;
        let root_path = PathBuf::from(root_path);
        if !root_path.is_absolute()
            || !root_path.starts_with(std::env::temp_dir())
            || !root_path.is_dir()
            || std::fs::read_dir(&root_path)?.next().is_some()
        {
            return Err("refuse nonempty or nonscratch restore destination".into());
        }
        let binding = WindowsDeviceApplicationBinding::open(&PathBuf::from(binding_path))?;
        let profile_id = ProfileId::parse(&profile_id_text)?;
        let app =
            WindowsDeviceApplication::from_system("https://staging.alegria.by", binding.clone())?;
        let mut control = ControlPlaneCoordinator::for_local_current_restore(app.transport());
        eprintln!("R5_STAGING_CURRENT_CAPABILITY_REQUESTED");
        let current = control.download_capability(binding.tenant_id(), &profile_id)?;
        eprintln!("R5_STAGING_CURRENT_CAPABILITY_CONFIRMED");
        let mut downloader = VerifiedGenerationObjectStreamDownloader::new(
            WindowsSignedGenerationObjectGet::from_system()?,
        );
        let root = MaterializationRoot::open_or_create(&root_path)?;
        let epoch = u64::try_from(SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis())?;
        let cold_evidence = ensure_authoritative_current_with_cold_evidence(
            &root,
            binding.tenant_id(),
            &profile_id,
            current.generation_id(),
            version,
            binding.device_id(),
            epoch,
            &mut control,
            &mut downloader,
        )?;
        let recovered = root.open_profile_current(binding.tenant_id(), &profile_id)?;
        assert_eq!(recovered.profile_version(), version);
        assert_eq!(
            recovered.base_generation_id(),
            Some(current.generation_id())
        );
        assert!(recovered.path().join("user_data").is_dir());
        assert!(!recovered.path().join(".local-unsynced").exists());
        let _ = recovered.inventory()?;
        let (native_digest, prelude) =
            cold_evidence.ok_or("authenticated cold Restore proof unavailable")?;
        if std::env::var("PROFILE_BRIDGE_TEST_ALLOW_STAGING_MUTATION").as_deref()
            == Ok("YES_SCOPED_DISPOSABLE_PROFILE")
        {
            let intent = crate::generation_initialization::InitialProfileOpen {
                tenant_id: binding.tenant_id().clone(),
                actor_id: binding.actor_id().clone(),
                profile_id: profile_id.clone(),
                expected_version: version,
                status: crate::generation_initialization::InitialProfileStatus::Ready,
            };
            if !super::windows::try_admit_retirement_after_cold_restore(
                &intent,
                &binding,
                "https://staging.alegria.by",
                current.generation_id(),
                version,
                native_digest,
                &prelude,
            ) {
                return Err("explicit staging cold retirement admission not confirmed".into());
            }
            eprintln!("STAGING_EXISTING_D1_COLD_RETIREMENT_ADMITTED");
        }
        // Only a successful, authenticated, disposable Restore arms the
        // explicit opt-in physical staging Sync test for this profile.
        std::fs::write(
            root_path.join(".physical-staging-verified-restore"),
            format!("restored-test-profile={profile_id_text}\n"),
        )?;
        eprintln!("R5_STAGING_CURRENT_AUTHENTICATED_COLD_RESTORE_PASS");
        Ok(())
    }

    #[test]
    #[ignore = "requires prior authenticated cold Restore and scoped GUI WM_CLOSE"]
    fn staging_restored_current_reopens_in_real_camoufox() -> Result<(), Box<dyn std::error::Error>>
    {
        let Some(root_path) = std::env::var_os("PROFILE_BRIDGE_TEST_COLD_RESTORE_ROOT") else {
            eprintln!("PHYSICAL_STAGING_GUI_SKIPPED: no Restore fixture");
            return Ok(());
        };
        let binding_path = std::env::var_os("PROFILE_BRIDGE_TEST_COLD_RESTORE_BINDING")
            .ok_or("incomplete restored GUI fixture: binding")?;
        let runtime = std::env::var_os("PROFILE_BRIDGE_TEST_NATIVE_RUNTIME_ROOT")
            .ok_or("incomplete restored GUI fixture: SDK runtime")?;
        let profile_id =
            ProfileId::parse(std::env::var("PROFILE_BRIDGE_TEST_COLD_RESTORE_PROFILE")?)?;
        let version = std::env::var("PROFILE_BRIDGE_TEST_COLD_RESTORE_VERSION")?.parse::<u64>()?;
        let root_path = PathBuf::from(root_path);
        if !root_path.starts_with(std::env::temp_dir()) || !root_path.is_absolute() {
            return Err("refuse nonscratch restored GUI root".into());
        }
        let binding = WindowsDeviceApplicationBinding::open(&PathBuf::from(binding_path))?;
        let root = MaterializationRoot::open_or_create(&root_path)?;
        let workspace = root.open_profile_current(binding.tenant_id(), &profile_id)?;
        if workspace.profile_version() != version || workspace.base_generation_id().is_none() {
            return Err("only previously restored verified CURRENT may be opened".into());
        }
        let config_path = workspace.path().join("camoufox-config.json");
        let config_before = std::fs::read(&config_path)?;
        let intent = crate::generation_initialization::InitialProfileOpen {
            tenant_id: binding.tenant_id().clone(),
            actor_id: binding.actor_id().clone(),
            profile_id: profile_id.clone(),
            expected_version: version,
            status: crate::generation_initialization::InitialProfileStatus::Ready,
        };
        eprintln!("R5_STAGING_RESTORED_GUI_OPEN_STARTED");
        assert_eq!(
            crate::local_browser_open::open_with_before_launch(
                &root,
                &intent,
                binding.device_id(),
                &PathBuf::from(runtime),
                None,
            ),
            Ok(()),
            "real restored Camoufox must close Clean after external user-style WM_CLOSE"
        );
        assert_eq!(std::fs::read(&config_path)?, config_before);
        assert!(workspace.path().join(".local-unsynced").is_file());
        assert!(crate::browser_execution::browser_writer_locks_absent(
            &workspace
        )?);
        eprintln!("R5_STAGING_RESTORED_GUI_CLEANCLOSE_PASS");
        Ok(())
    }
}
