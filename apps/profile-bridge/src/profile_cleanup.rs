//! Revisit interrupted work from the existing D1 catalog. No local queue,
//! directory scan, credentials in diagnostics or second deletion authority.
use crate::generation_initialization::{InitialProfileOpen, InitialProfileStatus};
use crate::local_profile::{LocalProfileError, MaterializationRoot};
use crate::local_profile_delete::{
    TerminalDeleteError, TerminalProfileDelete, cleanup_deleted_if_clean,
};
use crate::shipping_control_plane::{MachineHttpMethod, MachineHttpPort};
use crate::user_diagnostics::report::{Cause, Cloud, Outcome, Stage, record_current};
use control_plane_contract::profile_generation_api::{
    BRIDGE_PROFILE_CLEANUP_PATH, BridgeCleanupCandidate, BridgeCleanupRequest, CLEANUP_PAGE_SIZE,
};
use profile_platform_primitives::{CorrelationId, GenerationId, ProfileId};
use std::time::{SystemTime, UNIX_EPOCH};

struct Candidate {
    profile: ProfileId,
    generation: GenerationId,
    version: u64,
    deleted: Option<u64>,
}

fn read_page(
    transport: &mut impl MachineHttpPort,
    context: &InitialProfileOpen,
    after: Option<String>,
    epoch: u128,
    page: usize,
) -> Result<Vec<Candidate>, Cause> {
    let path = BRIDGE_PROFILE_CLEANUP_PATH.replace("{tenantId}", context.tenant_id.as_str());
    let request = BridgeCleanupRequest {
        after_profile_id: after,
    };
    let body = serde_json::to_vec(&request).map_err(|_| Cause::RuntimeContract)?;
    let correlation = CorrelationId::parse(format!(
        "corr_cleanup_{}_{epoch}_{page}",
        std::process::id()
    ))
    .map_err(|_| Cause::RuntimeContract)?;
    let response = transport
        .request(
            MachineHttpMethod::PostJson,
            &path,
            &correlation,
            Some(&body),
        )
        .map_err(|_| Cause::RuntimeDependency)?;
    if response.status() != 200 || response.body().len() > 65_536 {
        return Err(Cause::RuntimeDependency);
    }
    let rows: Vec<BridgeCleanupCandidate> =
        serde_json::from_slice(response.body()).map_err(|_| Cause::RuntimeContract)?;
    if rows.len() > CLEANUP_PAGE_SIZE {
        return Err(Cause::RuntimeContract);
    }
    let mut previous = request.after_profile_id.as_deref().unwrap_or_default();
    for row in &rows {
        if row.profile_id.as_str() <= previous
            || row.local_version == 0
            || row.deleted_version.is_some_and(|v| v <= row.local_version)
        {
            return Err(Cause::RuntimeContract);
        }
        previous = &row.profile_id;
    }
    rows.into_iter()
        .map(|row| {
            Ok(Candidate {
                profile: ProfileId::parse(row.profile_id).map_err(|_| Cause::RuntimeContract)?,
                generation: GenerationId::parse(row.generation_id)
                    .map_err(|_| Cause::RuntimeContract)?,
                version: row.local_version,
                deleted: row.deleted_version,
            })
        })
        .collect()
}

fn local_outcome(result: Result<(), TerminalDeleteError>) {
    let (outcome, cause) = match result {
        Ok(()) => (Outcome::Succeeded, Cause::None),
        Err(TerminalDeleteError::AuthorizationUnconfirmed) => {
            (Outcome::Unconfirmed, Cause::LocalDeleteCloudUnconfirmed)
        }
        Err(TerminalDeleteError::LocalBusy) => (Outcome::Unconfirmed, Cause::BrowserProfileBusy),
        Err(_) => (Outcome::Unconfirmed, Cause::LocalStateUncertain),
    };
    record_current(Stage::CleanupLocal, outcome, Cloud::Unknown, cause, 0);
}

/// Called only after releasing the native operation. Hints are rechecked
/// locally and again by the existing authenticated owners. Bound expensive
/// work per invocation, even after upgrading a long-lived installation.
pub(crate) fn resume(
    transport: &mut impl MachineHttpPort,
    context: &InitialProfileOpen,
    root: &MaterializationRoot,
    already_checked: Option<&GenerationId>,
    prove: impl FnOnce(&InitialProfileOpen, &GenerationId),
) -> Result<(), Cause> {
    let epoch = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| Cause::RuntimeDependency)?
        .as_millis();
    let mut after = None;
    let mut ready = Vec::new();
    let mut deleted = Vec::new();
    for page in 0_usize.. {
        let rows = read_page(transport, context, after, epoch, page)?;
        let more = rows.len() == CLEANUP_PAGE_SIZE;
        after = rows.last().map(|c| c.profile.as_str().to_owned());
        for c in rows {
            if c.profile == context.profile_id && already_checked == Some(&c.generation) {
                continue;
            }
            let workspace = match root.open_profile_current(&context.tenant_id, &c.profile) {
                Ok(w) => w,
                Err(LocalProfileError::Io(std::io::ErrorKind::NotFound)) => continue,
                Err(_) => {
                    local_outcome(Err(TerminalDeleteError::LocalFilesystem));
                    continue;
                }
            };
            if workspace.base_generation_id() != Some(&c.generation)
                || workspace.profile_version() != c.version
                || workspace.pending_sync().is_some()
                || !matches!(std::fs::symlink_metadata(workspace.path().join(".local-unsynced")),
                    Err(e) if e.kind()==std::io::ErrorKind::NotFound)
            {
                local_outcome(Err(TerminalDeleteError::LocalNotClean));
                continue;
            }
            if let Some(version) = c.deleted {
                deleted.push((c, version));
            } else {
                ready.push(c);
            }
        }
        if !more {
            break;
        }
    }
    // Rotate eligible candidates so a permanently busy or damaged profile
    // cannot monopolize every retry. Time never authorizes an effect.
    if !deleted.is_empty() {
        let offset = (epoch % deleted.len() as u128) as usize;
        deleted.rotate_left(offset);
    }
    for (c, version) in deleted.into_iter().take(4) {
        let intent = TerminalProfileDelete {
            tenant_id: context.tenant_id.clone(),
            actor_id: context.actor_id.clone(),
            profile_id: c.profile,
            expected_deleted_version: version,
        };
        local_outcome(cleanup_deleted_if_clean(
            root,
            &intent,
            &c.generation,
            c.version,
            transport,
        ));
    }
    if !ready.is_empty() {
        let offset = (epoch % ready.len() as u128) as usize;
        let c = ready.swap_remove(offset);
        let target = InitialProfileOpen {
            tenant_id: context.tenant_id.clone(),
            actor_id: context.actor_id.clone(),
            profile_id: c.profile,
            expected_version: c.version,
            status: InitialProfileStatus::Ready,
        };
        prove(&target, &c.generation);
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::local_profile::{ClosedSyncAdmission, PendingSyncDescriptor};
    use crate::shipping_control_plane::MachineHttpResponse;
    use profile_platform_primitives::{ActorId, TenantId};
    use serde_json::{Value, json};
    use std::{fs, path::PathBuf};

    const PROFILE: &str = "profile_cleanup_test";
    const GENERATION: &str = "generation_cleanup_test";
    type TestResult = Result<(), Box<dyn std::error::Error>>;

    struct Catalog {
        page: Vec<Value>,
        status: u16,
        readback: Value,
        dirty_on_read: Option<PathBuf>,
        reads: usize,
    }

    impl MachineHttpPort for Catalog {
        type Error = ();
        fn request(
            &mut self,
            method: MachineHttpMethod,
            path: &str,
            _: &CorrelationId,
            body: Option<&[u8]>,
        ) -> Result<MachineHttpResponse, Self::Error> {
            match method {
                MachineHttpMethod::PostJson => {
                    assert_eq!(path, "/bridge/v1/tenants/tenant_cleanup/profile-cleanup");
                    let cursor: BridgeCleanupRequest =
                        serde_json::from_slice(body.ok_or(())?).map_err(|_| ())?;
                    if cursor.after_profile_id.is_some() {
                        assert_eq!(cursor.after_profile_id.as_deref(), Some("profile_063"));
                        self.page = vec![candidate(None)];
                    }
                    Ok(MachineHttpResponse::new(
                        self.status,
                        serde_json::to_vec(&self.page).map_err(|_| ())?,
                    ))
                }
                MachineHttpMethod::Get => {
                    assert_eq!(
                        path,
                        "/bridge/v1/tenants/tenant_cleanup/profiles/profile_cleanup_test/delete-readback"
                    );
                    self.reads += 1;
                    if let Some(file) = self.dirty_on_read.take() {
                        fs::write(file, b"unsaved").map_err(|_| ())?;
                    }
                    Ok(MachineHttpResponse::new(
                        200,
                        serde_json::to_vec(&self.readback).map_err(|_| ())?,
                    ))
                }
            }
        }
    }

    fn candidate(deleted: Option<u64>) -> Value {
        json!({"profileId":PROFILE,"generationId":GENERATION,"localVersion":3,"deletedVersion":deleted})
    }

    fn fixture(
        root: &MaterializationRoot,
    ) -> Result<(InitialProfileOpen, Catalog, PathBuf), Box<dyn std::error::Error>> {
        let ctx = InitialProfileOpen {
            tenant_id: TenantId::parse("tenant_cleanup")?,
            actor_id: ActorId::parse("actor_cleanup")?,
            profile_id: ProfileId::parse(PROFILE)?,
            expected_version: 3,
            status: InitialProfileStatus::Ready,
        };
        let generation = GenerationId::parse(GENERATION)?;
        let w = root.create_profile_current(&ctx.tenant_id, &ctx.profile_id, &generation, 3)?;
        let w = root.update_profile_current_sync_base(&w, &generation, 3)?;
        let catalog = Catalog {
            page: vec![candidate(Some(5))],
            status: 200,
            reads: 0,
            dirty_on_read: None,
            readback: json!({"profileId":PROFILE,"displayName":"QA","status":"DELETED","version":5,"metadataVersion":1,
            "linkedClientId":null,"activeGenerationId":GENERATION,"canOperate":false}),
        };
        Ok((ctx, catalog, w.path().to_owned()))
    }

    #[test]
    fn deleted_requires_exact_readback_and_clean_state_under_admission() -> TestResult {
        let dir = tempfile::tempdir()?;
        let root = MaterializationRoot::open_or_create(dir.path())?;
        let (ctx, mut catalog, path) = fixture(&root)?;
        let data = path.join("preserve.txt");
        fs::write(&data, b"keep")?;
        let check = |catalog: &mut Catalog| {
            assert_eq!(
                resume(catalog, &ctx, &root, None, |_, _| unreachable!()),
                Ok(())
            )
        };
        for (field, value) in [
            ("profileId", json!("profile_other")),
            ("status", json!("READY")),
            ("version", json!(6)),
            ("activeGenerationId", json!("generation_other")),
        ] {
            let previous = catalog.readback[field].take();
            catalog.readback[field] = value;
            check(&mut catalog);
            assert!(data.exists());
            catalog.readback[field] = previous;
        }
        let dirty = path.join(".local-unsynced");
        catalog.dirty_on_read = Some(dirty.clone());
        check(&mut catalog);
        assert!(data.exists() && dirty.exists());
        check(&mut catalog);
        assert_eq!(catalog.reads, 5);
        fs::remove_file(dirty)?;
        let w = root.open_profile_current(&ctx.tenant_id, &ctx.profile_id)?;
        let pending = PendingSyncDescriptor::new(
            GenerationId::parse("generation_uncommitted")?,
            [1; 32],
            [2; 32],
            99,
            [3; 32],
            7,
        )?;
        let pending = root.set_profile_current_pending_sync(&w, pending)?;
        check(&mut catalog);
        assert!(data.exists());
        let w = root.clear_profile_current_pending_sync(&pending)?;
        let guard = ClosedSyncAdmission::try_acquire(&w)?.ok_or("busy")?;
        check(&mut catalog);
        assert!(data.exists());
        drop(guard);
        check(&mut catalog);
        assert!(!path.exists());
        check(&mut catalog);
        assert_eq!(catalog.reads, 7);
        Ok(())
    }

    #[test]
    fn rediscover_skipped_proof_without_replaying_save_or_deleting_ready() -> TestResult {
        let dir = tempfile::tempdir()?;
        let root = MaterializationRoot::open_or_create(dir.path())?;
        let (mut ctx, mut catalog, path) = fixture(&root)?;
        catalog.page = vec![candidate(None)];
        catalog.status = 503;
        assert_eq!(
            resume(&mut catalog, &ctx, &root, None, |_, _| unreachable!()),
            Err(Cause::RuntimeDependency)
        );
        catalog.status = 200;
        let generation = GenerationId::parse(GENERATION)?;
        assert_eq!(
            resume(
                &mut catalog,
                &ctx,
                &root,
                Some(&generation),
                |_, _| unreachable!()
            ),
            Ok(())
        );
        ctx.profile_id = ProfileId::parse("profile_another_save")?;
        catalog.page = (0..CLEANUP_PAGE_SIZE)
            .map(|i| {
                let mut item = candidate(None);
                item["profileId"] = json!(format!("profile_{i:03}"));
                item
            })
            .collect();
        let mut proofs = 0;
        assert_eq!(
            resume(&mut catalog, &ctx, &root, Some(&generation), |target, g| {
                assert_eq!(target.profile_id.as_str(), PROFILE);
                assert_eq!(target.expected_version, 3);
                assert_eq!(g, &generation);
                proofs += 1;
            }),
            Ok(())
        );
        assert_eq!(proofs, 1);
        assert_eq!(catalog.reads, 0);
        assert!(path.exists());
        catalog.page = vec![candidate(Some(5)), candidate(Some(5))];
        assert_eq!(
            resume(&mut catalog, &ctx, &root, None, |_, _| unreachable!()),
            Err(Cause::RuntimeContract)
        );
        assert!(path.exists());
        Ok(())
    }
}
