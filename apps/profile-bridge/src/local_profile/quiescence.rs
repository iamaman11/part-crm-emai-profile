use super::filesystem;
use super::{GenerationWorkspace, LocalProfileError, MaterializationRoot};
use profile_platform_primitives::DeviceId;
use std::fs::{self, File, OpenOptions, TryLockError};
use std::path::{Path, PathBuf};

const ROOT_MARKER: &str = ".profile-platform-root";
const BRIDGE_LOCK_FILE: &str = ".profile-platform.lock";
const GENERATION_DEPTH_FROM_ROOT: usize = 3;
// OS-only native child launch admission; outside browser bytes and snapshots.
#[cfg(windows)]
const NATIVE_LAUNCH_ADMISSION: &str = ".profile-platform.launch-admission";

#[cfg(any(windows, test))]
/// One kernel-only Sync admission for a specific tenant/profile, held from the
/// first closed-snapshot decision through cloud CURRENT acknowledgement.
/// It is NOT browser ownership, a persisted Save receipt or a second Sync engine.
/// A crashed process releases both OS handles; files and pending evidence survive.
#[derive(Debug)]
pub(crate) struct ClosedSyncAdmission {
    _root: File,
    _profile_sync: File,
}

#[cfg(any(windows, test))]
impl ClosedSyncAdmission {
    /// A second close of the SAME profile joins the already-running owner
    /// by doing no cloud work. Different profiles have independent locks.
    pub(crate) fn try_acquire(
        workspace: &GenerationWorkspace,
    ) -> Result<Option<Self>, LocalProfileError> {
        // A previous Bridge may have crashed while its spawned Python is
        // still able to launch Firefox. The child inherited a Win32
        // FILE_SHARE_NONE handle, which survives its Rust parent.
        #[cfg(windows)]
        if !native_launch_admission_absent(workspace.path())? {
            return Ok(None);
        }
        let root = open_root_marker(workspace_root(workspace)?)?;
        root.try_lock_shared().map_err(map_try_lock_error)?;
        let profile_sync = open_sync_admission(workspace)?;
        match profile_sync.try_lock() {
            Ok(()) => {
                // Recheck UNDER the exclusive per-profile admission: the old
                // Rust owner might have died after our optimistic first
                // observation, leaving its child with the inherited file
                // handle. This is the crash-to-Sync admission boundary.
                #[cfg(windows)]
                if !native_launch_admission_absent(workspace.path())? {
                    return Ok(None);
                }
                Ok(Some(Self {
                    _root: root,
                    _profile_sync: profile_sync,
                }))
            }
            Err(TryLockError::WouldBlock) => Ok(None),
            Err(TryLockError::Error(error)) => Err(error.into()),
        }
    }
}

/// Exclusive removal admission for ONE selected local CURRENT, used after
/// either clean READY readback or terminal DELETED readback. Unlike installer
/// activation, another Profile's live browser/Sync must not veto this copy.
/// The shared root still excludes installer activation; the target Sync and
/// writer OS locks exclude cooperating mutations of the selected CURRENT.
#[derive(Debug)]
pub(crate) struct ProfileCurrentRemovalGuard {
    _root: File,
    _profile_sync: File,
    _generation: File,
}

impl ProfileCurrentRemovalGuard {
    pub(crate) fn acquire(workspace: &GenerationWorkspace) -> Result<Self, LocalProfileError> {
        #[cfg(windows)]
        if !native_launch_admission_absent(workspace.path())? {
            return Err(LocalProfileError::LockBusy);
        }

        let root = open_root_marker(workspace_root(workspace)?)?;
        if generation_admission_exists(workspace)? {
            root.try_lock_shared().map_err(map_try_lock_error)?;
        } else {
            // The unadmitted copy may still belong to a root-only legacy
            // writer, which participates in no per-generation admission.
            root.try_lock().map_err(map_try_lock_error)?;
        }
        let profile_sync = open_sync_admission(workspace)?;
        profile_sync.try_lock().map_err(map_try_lock_error)?;
        let generation = open_generation_admission(workspace)?;
        generation.try_lock().map_err(map_try_lock_error)?;

        // The native child can outlive Rust and acquire parent.lock later.
        // Recheck after acquiring the exact profile/generation admissions.
        #[cfg(windows)]
        if !native_launch_admission_absent(workspace.path())? {
            return Err(LocalProfileError::LockBusy);
        }
        if !matches!(
            crate::browser_execution::browser_writer_locks_absent(workspace),
            Ok(true)
        ) {
            return Err(LocalProfileError::LockBusy);
        }
        Ok(Self {
            _root: root,
            _profile_sync: profile_sync,
            _generation: generation,
        })
    }
}

/// Writer admission has two OS locks: shared root admission excludes native installer
/// activation; exclusive generation admission excludes another writer/recovery for THIS
/// generation. Neither lock creates a second authority or a durable state machine.
#[derive(Debug)]
pub struct BridgeWorkspaceLock {
    inner: filesystem::BridgeWorkspaceLock,
    _admission: File,
    _generation: File,
}

impl BridgeWorkspaceLock {
    pub fn acquire(
        workspace: &GenerationWorkspace,
        device_id: &DeviceId,
        epoch: u64,
    ) -> Result<Self, LocalProfileError> {
        let root = workspace_root(workspace)?;
        #[cfg(windows)]
        if !native_launch_admission_absent(workspace.path())? {
            return Err(LocalProfileError::LockBusy);
        }
        let admission = open_root_marker(root)?;
        admission.try_lock_shared().map_err(map_try_lock_error)?;

        // Shipping Bridge543 has only the root shared lock and the persistent
        // .profile-platform.lock. Do not install the NEW generation admission
        // while that legacy writer marker exists: its still-live owner does
        // not participate in the new per-generation OS lock.
        if !generation_admission_exists(workspace)?
            && fs::symlink_metadata(workspace.path().join(BRIDGE_LOCK_FILE)).is_ok()
        {
            return Err(LocalProfileError::LockBusy);
        }

        let generation = open_generation_admission(workspace)?;
        generation.try_lock().map_err(map_try_lock_error)?;
        // The first optimistic launch check can race a dying Rust owner.
        // Revalidate the child handle after acquiring OS exclusivity, before
        // modifying any durable .profile-platform.lock marker.
        #[cfg(windows)]
        if !native_launch_admission_absent(workspace.path())? {
            return Err(LocalProfileError::LockBusy);
        }
        let inner = filesystem::BridgeWorkspaceLock::acquire(workspace, device_id, epoch)?;
        Ok(Self {
            inner,
            _admission: admission,
            _generation: generation,
        })
    }

    /// Acquire the normal Bridge writer admission, recovering only an exact
    /// same-device interrupted marker after OS and native-file checks prove the
    /// previous writer is gone. Unknown or foreign writers remain blocked.
    pub(crate) fn acquire_or_recover_interrupted(
        workspace: &GenerationWorkspace,
        device_id: &DeviceId,
        epoch: u64,
    ) -> Result<Self, LocalProfileError> {
        match Self::acquire(workspace, device_id, epoch) {
            Ok(lock) => Ok(lock),
            Err(LocalProfileError::LockBusy) => {
                #[cfg(any(windows, test, feature = "synthetic-test-bin"))]
                {
                    Self::recover_interrupted_launch(workspace, device_id, epoch)
                }
                #[cfg(not(any(windows, test, feature = "synthetic-test-bin")))]
                {
                    Err(LocalProfileError::LockBusy)
                }
            }
            Err(error) => Err(error),
        }
    }

    /// Same-device recovery of an interrupted local Bridge marker.
    /// Only this generation requires OS exclusivity. A live OTHER profile must
    /// not block recovery of dirty bytes after browser/Bridge process death.
    /// The root shared lock still excludes installer activation across the whole root.
    #[cfg(any(windows, test, feature = "synthetic-test-bin"))]
    pub(crate) fn recover_interrupted_launch(
        workspace: &GenerationWorkspace,
        device_id: &DeviceId,
        fresh_epoch: u64,
    ) -> Result<Self, LocalProfileError> {
        let root = workspace_root(workspace)?;
        #[cfg(windows)]
        if !native_launch_admission_absent(workspace.path())? {
            return Err(LocalProfileError::LockBusy);
        }
        // The admission file can be left behind by a failed new-version
        // acquire while an old Bridge543 ROOT-only writer still owns v1.
        // Only the current v2 marker proves generation-scoped ownership.
        // V1 always requires exclusive root admission before adoption.
        let legacy_generation = !generation_admission_exists(workspace)?
            || !generation_scoped_marker_present(workspace)?;
        let root_lock = open_root_marker(root)?;
        if legacy_generation {
            // Bridge543 and all prior root-only writers hold this lock SHARED.
            // Their marker alone is not proof of death; require EXCLUSIVE root
            // admission before converting it to generation-scoped ownership.
            // This one-time adoption may wait for another legacy live profile.
            root_lock.try_lock().map_err(map_try_lock_error)?;
        } else {
            // Once adopted, unrelated new-version profiles stay independently
            // usable while this specific generation is recovered.
            root_lock.try_lock_shared().map_err(map_try_lock_error)?;
        }
        let generation = open_generation_admission(workspace)?;
        generation.try_lock().map_err(map_try_lock_error)?;
        #[cfg(windows)]
        if !native_launch_admission_absent(workspace.path())? {
            return Err(LocalProfileError::LockBusy);
        }

        // A stale Windows parent.lock file is permitted only when the actual
        // native handle has exited. A live or ambiguous Firefox writer blocks.
        if !matches!(
            crate::browser_execution::browser_writer_locks_absent(workspace),
            Ok(true)
        ) {
            return Err(LocalProfileError::LockBusy);
        }

        // The caller supplies a strictly newer same-device epoch. This replaces
        // only the exact older marker after root/generation OS admission and native
        // Firefox file-lock checks succeed. It grants no cloud effect and never
        // removes profile files, WAL or pending evidence.
        let inner = filesystem::BridgeWorkspaceLock::replace_interrupted(
            workspace,
            device_id,
            fresh_epoch,
        )?;

        let admission = if legacy_generation {
            // Never assume an exclusive root handle can stand in for shared
            // admission once normal browser execution begins. Installer cannot
            // pass while the durable writer marker exists, and the new generation
            // lock stays held throughout this transition.
            drop(root_lock);
            let shared = open_root_marker(root)?;
            if let Err(error) = shared.try_lock_shared() {
                inner.release()?;
                return Err(map_try_lock_error(error));
            }
            shared
        } else {
            root_lock
        };
        Ok(Self {
            inner,
            _admission: admission,
            _generation: generation,
        })
    }

    pub fn release(self) -> Result<(), LocalProfileError> {
        let Self {
            inner,
            _admission: admission,
            _generation: generation,
        } = self;
        let result = inner.release();
        drop(generation);
        drop(admission);
        result
    }
}

/// Race-free witness that no current Profile Bridge writer owns any generation under one canonical
/// materialization root and that no new writer can be admitted while activation is decided.
///
/// `File::try_lock` is OS-backed (`LockFileEx` on Windows) and the exclusive lock is released when
/// this handle is closed, including process termination. On Windows, a retained Bridge
/// marker is *not* a live writer: native Firefox handles are checked separately
/// without deleting or recovering any generation. Unknown native locks fail closed.
#[derive(Debug)]
pub struct DeliveryActivationGuard {
    _exclusive: File,
}

impl DeliveryActivationGuard {
    pub fn acquire(root: &MaterializationRoot) -> Result<Self, LocalProfileError> {
        let exclusive = open_root_marker(root.path())?;
        exclusive.try_lock().map_err(map_try_lock_error)?;
        if bridge_writer_lock_present(root.path(), 0)? {
            return Err(LocalProfileError::LockBusy);
        }
        Ok(Self {
            _exclusive: exclusive,
        })
    }

    #[must_use]
    pub const fn confirms_quiescence(&self) -> bool {
        true
    }
}

fn workspace_root(workspace: &GenerationWorkspace) -> Result<&Path, LocalProfileError> {
    workspace
        .path()
        .ancestors()
        .nth(GENERATION_DEPTH_FROM_ROOT)
        .ok_or(LocalProfileError::UnsafeRelativePath)
}

/// Persistent marker version, not mere lock-file existence, distinguishes
/// root-only Bridge543 from a generation-scoped writer. Corruption or an
/// unreadable/symlinked marker may never authorize a weaker admission check.
#[cfg(any(windows, test, feature = "synthetic-test-bin"))]
fn generation_scoped_marker_present(
    workspace: &GenerationWorkspace,
) -> Result<bool, LocalProfileError> {
    let marker = workspace.path().join(BRIDGE_LOCK_FILE);
    let metadata = fs::symlink_metadata(&marker)?;
    if metadata.file_type().is_symlink() {
        return Err(LocalProfileError::SymbolicLinkRejected);
    }
    if !metadata.is_file() {
        return Err(LocalProfileError::SpecialFileRejected);
    }
    if metadata.len() > 512 {
        return Err(LocalProfileError::LockBusy);
    }
    Ok(fs::read_to_string(marker)?.starts_with("profile-platform-bridge-lock-v2\n"))
}

fn generation_admission_exists(workspace: &GenerationWorkspace) -> Result<bool, LocalProfileError> {
    let path = workspace.path().join(".profile-platform.writer-admission");
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_symlink() => {
            Err(LocalProfileError::SymbolicLinkRejected)
        }
        Ok(metadata) if metadata.is_file() => Ok(true),
        Ok(_) => Err(LocalProfileError::SpecialFileRejected),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error.into()),
    }
}

fn open_generation_admission(workspace: &GenerationWorkspace) -> Result<File, LocalProfileError> {
    // A stable, empty OS-only lock file. Never lock .profile-generation itself.
    open_admission_marker(workspace.path().join(".profile-platform.writer-admission"))
}

fn open_sync_admission(workspace: &GenerationWorkspace) -> Result<File, LocalProfileError> {
    // The marker is beside CURRENT, outside its native browser inventory and
    // encrypted snapshot. It cannot be mistaken for a saved generation.
    let profile = workspace
        .path()
        .parent()
        .ok_or(LocalProfileError::UnsafeRelativePath)?;
    open_admission_marker(profile.join(".profile-platform.sync-admission"))
}

fn open_admission_marker(marker: PathBuf) -> Result<File, LocalProfileError> {
    // Reuse the same symlink/reparse-point rejection as the Bridge writer lock.
    match fs::symlink_metadata(&marker) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            match OpenOptions::new()
                .read(true)
                .write(true)
                .create_new(true)
                .open(&marker)
            {
                Ok(file) => {
                    file.sync_all()?;
                    return Ok(file);
                }
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(error) => return Err(error.into()),
            }
        }
        Err(error) => return Err(error.into()),
        Ok(_) => {}
    }
    let metadata = fs::symlink_metadata(&marker)?;
    if metadata.file_type().is_symlink() {
        return Err(LocalProfileError::SymbolicLinkRejected);
    }
    if !metadata.is_file() {
        return Err(LocalProfileError::SpecialFileRejected);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if metadata.file_attributes() & 0x0400 != 0 {
            return Err(LocalProfileError::SymbolicLinkRejected);
        }
    }
    OpenOptions::new()
        .read(true)
        .write(true)
        .open(marker)
        .map_err(LocalProfileError::from)
}

#[cfg(windows)]
pub(crate) fn native_child_launch_guard_stdout(
    workspace_path: &Path,
) -> Result<std::process::Stdio, LocalProfileError> {
    use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
    let profile = workspace_path
        .parent()
        .ok_or(LocalProfileError::UnsafeRelativePath)?;
    let path = profile.join(NATIVE_LAUNCH_ADMISSION);
    // Fail closed on links/reparse points; this file is never a cloud state
    // or a saved generation. The OS's deny-sharing decision is the witness.
    match fs::symlink_metadata(&path) {
        Ok(metadata)
            if metadata.file_type().is_symlink() || metadata.file_attributes() & 0x0400 != 0 =>
        {
            return Err(LocalProfileError::SymbolicLinkRejected);
        }
        Ok(metadata) if !metadata.is_file() => {
            return Err(LocalProfileError::SpecialFileRejected);
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.into()),
        Ok(_) => {}
    }
    // CreateProcess duplicates this standard-output handle atomically into
    // Python. Rust termination cannot make its last OS handle disappear.
    // Python keeps this OS handle open and redirects normal stdout to null.
    let handle = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .share_mode(0)
        .open(path)
        .map_err(LocalProfileError::from)?;
    Ok(std::process::Stdio::from(handle))
}

#[cfg(windows)]
fn native_launch_admission_absent(workspace_path: &Path) -> Result<bool, LocalProfileError> {
    let profile = workspace_path
        .parent()
        .ok_or(LocalProfileError::UnsafeRelativePath)?;
    native_launch_admission_absent_in_profile(profile)
}

#[cfg(windows)]
fn native_launch_admission_absent_in_profile(profile: &Path) -> Result<bool, LocalProfileError> {
    use std::os::windows::fs::MetadataExt;
    let path = profile.join(NATIVE_LAUNCH_ADMISSION);
    match fs::symlink_metadata(&path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(true),
        // Even metadata may fail while FILE_SHARE_NONE is held: that is
        // blocked, not proof that the child has exited.
        Err(error) if matches!(error.raw_os_error(), Some(5 | 32 | 33)) => Ok(false),
        Err(error) => Err(error.into()),
        Ok(metadata)
            if metadata.file_type().is_symlink() || metadata.file_attributes() & 0x0400 != 0 =>
        {
            Err(LocalProfileError::SymbolicLinkRejected)
        }
        Ok(metadata) if !metadata.is_file() => Err(LocalProfileError::SpecialFileRejected),
        Ok(_) => match OpenOptions::new().read(true).open(path) {
            Ok(_) => Ok(true),
            // ERROR_SHARING_VIOLATION, ERROR_LOCK_VIOLATION, ACCESS_DENIED:
            // unknown live ownership never authorizes a new writer.
            Err(error) if matches!(error.raw_os_error(), Some(5 | 32 | 33)) => Ok(false),
            Err(error) => Err(error.into()),
        },
    }
}

fn open_root_marker(root: &Path) -> Result<File, LocalProfileError> {
    let marker = root.join(ROOT_MARKER);
    let metadata = fs::symlink_metadata(&marker)?;
    if metadata.file_type().is_symlink() {
        return Err(LocalProfileError::SymbolicLinkRejected);
    }
    if !metadata.is_file() {
        return Err(LocalProfileError::SpecialFileRejected);
    }
    OpenOptions::new()
        .read(true)
        .write(true)
        .open(marker)
        .map_err(LocalProfileError::from)
}

fn bridge_writer_lock_present(root: &Path, depth: usize) -> Result<bool, LocalProfileError> {
    // Native child holds the OS share-deny handle even if Bridge was killed
    // before Firefox acquired parent.lock. Installer/Delete cannot enter.
    #[cfg(windows)]
    if depth + 1 == GENERATION_DEPTH_FROM_ROOT {
        if !native_launch_admission_absent_in_profile(root)? {
            return Ok(true);
        }
    }
    if depth == GENERATION_DEPTH_FROM_ROOT {
        #[cfg(windows)]
        {
            // This marker is durable *recovery evidence*, not a kernel lock. A
            // crashed Bridge may leave it alongside the only unsynced N+1.
            // Root exclusivity already excludes live cooperative Bridge writers.
            // Keep the marker, its epoch, and every pending browser byte intact.
            match fs::symlink_metadata(root.join(BRIDGE_LOCK_FILE)) {
                Ok(metadata) if metadata.file_type().is_symlink() => {
                    return Err(LocalProfileError::SymbolicLinkRejected);
                }
                Ok(metadata) if !metadata.is_file() => {
                    return Err(LocalProfileError::SpecialFileRejected);
                }
                Ok(_) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err(error.into()),
            }

            let user_data = root.join("user_data");
            match fs::symlink_metadata(&user_data) {
                Ok(metadata) if metadata.file_type().is_symlink() => {
                    return Err(LocalProfileError::SymbolicLinkRejected);
                }
                Ok(metadata) if !metadata.is_dir() => {
                    return Err(LocalProfileError::SpecialFileRejected);
                }
                Ok(_) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err(error.into()),
            }

            // During one-time Bridge543 adoption, a fresh generation
            // admission lock is obtained under the old exclusive root lock.
            // The legacy root handle is subsequently converted to shared
            // admission; unlike Bridge543, the new writer already holds its
            // per-generation OS lock. Check that lock as well: otherwise an
            // installer could enter the root-lock handoff gap before Camoufox
            // acquires parent.lock and falsely certify a quiescent workspace.
            // A stale marker with no OS owner remains valid recovery evidence.
            if generation_admission_held_at(root)? {
                return Ok(true);
            }

            // An orphaned live Firefox can outlast Bridge. Reuse the native
            // handle-based probe; unknown/unreadable locks block activation.
            return Ok(!matches!(
                crate::browser_execution::browser_writer_locks_absent_at(root),
                Ok(true)
            ));
        }

        #[cfg(not(windows))]
        return match fs::symlink_metadata(root.join(BRIDGE_LOCK_FILE)) {
            Ok(_) => Ok(true),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
            Err(error) => Err(error.into()),
        };
    }

    let mut children = fs::read_dir(root)?.collect::<Result<Vec<_>, _>>()?;
    children.sort_by_key(std::fs::DirEntry::file_name);
    for child in children {
        let path = child.path();
        let metadata = fs::symlink_metadata(&path)?;
        let file_type = metadata.file_type();
        if file_type.is_symlink() {
            return Err(LocalProfileError::SymbolicLinkRejected);
        }
        if file_type.is_dir() {
            if bridge_writer_lock_present(&path, depth + 1)? {
                return Ok(true);
            }
        } else if !file_type.is_file() {
            return Err(LocalProfileError::SpecialFileRejected);
        }
    }
    Ok(false)
}

/// The installer holds the exclusive root lock before calling this. On
/// Windows the legacy Bridge543 writer can briefly hand off that root lock
/// while retaining this generation-scoped admission. Probe via a separate
/// OS handle: a held lock rejects activation even before Firefox starts.
#[cfg(windows)]
fn generation_admission_held_at(workspace_path: &Path) -> Result<bool, LocalProfileError> {
    use std::os::windows::fs::MetadataExt;

    let path = workspace_path.join(".profile-platform.writer-admission");
    let metadata = match fs::symlink_metadata(&path) {
        Ok(value) => value,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error.into()),
    };
    if metadata.file_type().is_symlink() || metadata.file_attributes() & 0x0400 != 0 {
        return Err(LocalProfileError::SymbolicLinkRejected);
    }
    if !metadata.is_file() {
        return Err(LocalProfileError::SpecialFileRejected);
    }
    let handle = OpenOptions::new().read(true).write(true).open(path)?;
    match handle.try_lock() {
        Ok(()) => {
            handle.unlock()?;
            Ok(false)
        }
        Err(TryLockError::WouldBlock) => Ok(true),
        Err(TryLockError::Error(error)) => Err(error.into()),
    }
}

fn map_try_lock_error(error: TryLockError) -> LocalProfileError {
    match error {
        TryLockError::WouldBlock => LocalProfileError::LockBusy,
        TryLockError::Error(error) => LocalProfileError::from(error),
    }
}

#[cfg(test)]
mod tests {
    use super::{
        BRIDGE_LOCK_FILE, BridgeWorkspaceLock, ClosedSyncAdmission, DeliveryActivationGuard,
    };
    use crate::local_profile::{LocalProfileError, MaterializationRoot};
    use profile_platform_primitives::{DeviceId, GenerationId, ProfileId, TenantId};
    use std::fs;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    static TEST_SEQUENCE: AtomicU64 = AtomicU64::new(1);

    struct TestRoot(PathBuf);

    impl TestRoot {
        fn create(label: &str) -> Result<Self, std::io::Error> {
            let sequence = TEST_SEQUENCE.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!(
                "profile-bridge-quiescence-{label}-{}-{sequence}",
                std::process::id()
            ));
            fs::create_dir(&path)?;
            fs::remove_dir(&path)?;
            Ok(Self(path))
        }
    }

    impl Drop for TestRoot {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    type Fixture = (
        TestRoot,
        MaterializationRoot,
        crate::local_profile::GenerationWorkspace,
        DeviceId,
    );

    fn fixture(label: &str) -> Result<Fixture, Box<dyn std::error::Error>> {
        let test_root = TestRoot::create(label)?;
        let root = MaterializationRoot::open_or_create(&test_root.0)?;
        let sequence = TEST_SEQUENCE.fetch_add(1, Ordering::Relaxed);
        let tenant = TenantId::parse(format!("tenant_quiescence_{sequence}"))?;
        let profile = ProfileId::parse(format!("profile_quiescence_{sequence}"))?;
        let generation = GenerationId::parse(format!("generation_quiescence_{sequence}"))?;
        let workspace = root.create_generation(&tenant, &profile, &generation)?;
        let device = DeviceId::parse(format!("device_quiescence_{sequence}"))?;
        Ok((test_root, root, workspace, device))
    }

    #[test]
    fn closed_sync_has_one_os_owner_per_profile_and_excludes_installation()
    -> Result<(), Box<dyn std::error::Error>> {
        let (_test_root, root, workspace, _device) = fixture("single-sync-owner")?;
        let first = ClosedSyncAdmission::try_acquire(&workspace)?
            .ok_or("first Sync did not acquire admission")?;
        assert!(
            ClosedSyncAdmission::try_acquire(&workspace)?.is_none(),
            "a second Sync must not perform any cloud or local writes"
        );
        assert!(matches!(
            DeliveryActivationGuard::acquire(&root),
            Err(LocalProfileError::LockBusy)
        ));
        assert!(
            workspace
                .inventory()?
                .entries()
                .iter()
                .all(|entry| !entry.relative_path().contains("sync-admission")),
            "OS-only Sync admission cannot be serialized into a profile"
        );

        let other_profile = ProfileId::parse("profile_other_sync_owner")?;
        let other_generation = GenerationId::parse("generation_other_sync_owner")?;
        let independent =
            root.create_generation(workspace.tenant_id(), &other_profile, &other_generation)?;
        let other = ClosedSyncAdmission::try_acquire(&independent)?
            .ok_or("independent profile was incorrectly blocked")?;
        drop(first);
        let again = ClosedSyncAdmission::try_acquire(&workspace)?
            .ok_or("Sync admission did not release after owner exit")?;
        drop(again);
        drop(other);
        assert!(DeliveryActivationGuard::acquire(&root)?.confirms_quiescence());
        Ok(())
    }

    #[test]
    fn cloud_sync_admission_is_separate_from_exclusive_native_writer()
    -> Result<(), Box<dyn std::error::Error>> {
        let (_test_root, _root, workspace, device) = fixture("cloud-vs-browser")?;
        let sync = ClosedSyncAdmission::try_acquire(&workspace)?
            .ok_or("first cloud Sync owner missing")?;

        // A running browser must still acquire its native file writer
        // without waiting for any network request controlled by Sync.
        let writer = BridgeWorkspaceLock::acquire(&workspace, &device, 1)?;
        assert!(
            ClosedSyncAdmission::try_acquire(&workspace)?.is_none(),
            "the second cloud Sync owner must remain excluded"
        );
        assert!(matches!(
            BridgeWorkspaceLock::acquire(&workspace, &device, 2),
            Err(LocalProfileError::LockBusy)
        ));
        writer.release()?;
        drop(sync);

        BridgeWorkspaceLock::acquire(&workspace, &device, 3)?.release()?;
        Ok(())
    }

    /// The production Windows kernel must release an admission held by a
    /// killed child; no stale PID marker or manual lock cleanup is involved.
    #[cfg(windows)]
    #[test]
    fn native_closed_sync_admission_child() -> Result<(), Box<dyn std::error::Error>> {
        let Some(directory) = std::env::var_os("PROFILE_BRIDGE_TEST_SYNC_ROOT") else {
            return Ok(());
        };
        let root = MaterializationRoot::open_existing(directory)?;
        let tenant = TenantId::parse(std::env::var("PROFILE_BRIDGE_TEST_SYNC_TENANT")?)?;
        let profile = ProfileId::parse(std::env::var("PROFILE_BRIDGE_TEST_SYNC_PROFILE")?)?;
        let generation =
            GenerationId::parse(std::env::var("PROFILE_BRIDGE_TEST_SYNC_GENERATION")?)?;
        let workspace = if std::env::var_os("PROFILE_BRIDGE_TEST_SYNC_USE_CURRENT").is_some() {
            root.open_profile_current(&tenant, &profile)?
        } else {
            root.open_generation(&tenant, &profile, &generation)?
        };
        let _owner = ClosedSyncAdmission::try_acquire(&workspace)?
            .ok_or("native child could not acquire the Sync admission")?;
        std::thread::sleep(std::time::Duration::from_secs(12));
        Ok(())
    }

    #[cfg(windows)]
    #[test]
    fn native_closed_sync_admission_is_recovered_after_killing_owner_process()
    -> Result<(), Box<dyn std::error::Error>> {
        use std::process::{Command, Stdio};
        use std::time::Duration;

        let (_test_root, root, workspace, _device) = fixture("crashed-sync-owner")?;
        let data = workspace.path().join("user_data");
        fs::create_dir(&data)?;
        let wal = data.join("cookies.sqlite-wal");
        fs::write(&wal, b"original-unsynced-browser-wal")?;

        let mut child = Command::new(std::env::current_exe()?)
            .arg("native_closed_sync_admission_child")
            .arg("--nocapture")
            .env("PROFILE_BRIDGE_TEST_SYNC_ROOT", root.path())
            .env(
                "PROFILE_BRIDGE_TEST_SYNC_TENANT",
                workspace.tenant_id().as_str(),
            )
            .env(
                "PROFILE_BRIDGE_TEST_SYNC_PROFILE",
                workspace.profile_id().as_str(),
            )
            .env(
                "PROFILE_BRIDGE_TEST_SYNC_GENERATION",
                workspace.generation_id().as_str(),
            )
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;

        let mut child_owns_sync = false;
        for _ in 0..120 {
            match ClosedSyncAdmission::try_acquire(&workspace)? {
                None => {
                    child_owns_sync = true;
                    break;
                }
                Some(owner) => drop(owner),
            }
            if child.try_wait()?.is_some() {
                break;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        if !child_owns_sync {
            let _ = child.kill();
            let _ = child.wait();
            panic!("native child never acquired the profile-scoped Sync lock");
        }
        assert!(matches!(
            DeliveryActivationGuard::acquire(&root),
            Err(LocalProfileError::LockBusy)
        ));
        child.kill()?;
        child.wait()?;

        let _recovered = ClosedSyncAdmission::try_acquire(&workspace)?
            .ok_or("kernel failed to release Sync admission after child kill")?;
        assert_eq!(fs::read(&wal)?, b"original-unsynced-browser-wal");
        Ok(())
    }

    #[test]
    fn active_writer_blocks_activation_until_writer_releases()
    -> Result<(), Box<dyn std::error::Error>> {
        let (_test_root, root, workspace, device) = fixture("writer-blocks")?;
        let writer = BridgeWorkspaceLock::acquire(&workspace, &device, 1)?;

        assert!(matches!(
            DeliveryActivationGuard::acquire(&root),
            Err(LocalProfileError::LockBusy)
        ));

        writer.release()?;
        let guard = DeliveryActivationGuard::acquire(&root)?;
        assert!(guard.confirms_quiescence());
        Ok(())
    }

    #[test]
    fn activation_guard_blocks_new_writer_without_toctou_window()
    -> Result<(), Box<dyn std::error::Error>> {
        let (_test_root, root, workspace, device) = fixture("activation-blocks")?;
        let guard = DeliveryActivationGuard::acquire(&root)?;

        assert!(matches!(
            BridgeWorkspaceLock::acquire(&workspace, &device, 1),
            Err(LocalProfileError::LockBusy)
        ));

        drop(guard);
        BridgeWorkspaceLock::acquire(&workspace, &device, 1)?.release()?;
        Ok(())
    }

    #[cfg(not(windows))]
    #[test]
    fn unresolved_per_generation_writer_evidence_blocks_activation()
    -> Result<(), Box<dyn std::error::Error>> {
        let (_test_root, root, workspace, _device) = fixture("stale-writer")?;
        fs::write(
            workspace.path().join(BRIDGE_LOCK_FILE),
            b"unresolved-writer\n",
        )?;

        assert!(matches!(
            DeliveryActivationGuard::acquire(&root),
            Err(LocalProfileError::LockBusy)
        ));
        Ok(())
    }

    #[cfg(windows)]
    #[test]
    fn retained_marker_and_pending_save_allow_upgrade_without_modifying_local_data()
    -> Result<(), Box<dyn std::error::Error>> {
        let (_test_root, root, workspace, device) = fixture("pending-save-install")?;
        let marker = workspace.path().join(BRIDGE_LOCK_FILE);
        let content = format!("profile-platform-bridge-lock-v1\n{}\n5\n", device.as_str());
        fs::write(&marker, content.as_bytes())?;
        let browser_data = workspace.path().join("user_data");
        fs::create_dir(&browser_data)?;
        let parent_lock = browser_data.join("parent.lock");
        let wal = browser_data.join("cookies.sqlite-wal");
        let pending = workspace.path().join("unsynced-successor.bin");
        fs::write(&parent_lock, b"stale-native-parent-lock")?;
        fs::write(&wal, b"original-uncheckpointed-wal")?;
        fs::write(&pending, b"encrypted-original-n-plus-one")?;

        // Neither a valid old Bridge marker nor an inert Firefox parent.lock
        // is a live writer; admission must not repair/delete/rename the data.
        let guard = DeliveryActivationGuard::acquire(&root)?;
        assert!(guard.confirms_quiescence());
        assert!(matches!(
            BridgeWorkspaceLock::acquire(&workspace, &device, 6),
            Err(LocalProfileError::LockBusy)
        ));
        assert_eq!(fs::read(&marker)?, content.as_bytes());
        assert_eq!(fs::read(&parent_lock)?, b"stale-native-parent-lock");
        assert_eq!(fs::read(&wal)?, b"original-uncheckpointed-wal");
        assert_eq!(fs::read(&pending)?, b"encrypted-original-n-plus-one");
        drop(guard);
        Ok(())
    }

    #[cfg(windows)]
    #[test]
    fn installer_rejects_live_generation_admission_during_legacy_root_handoff()
    -> Result<(), Box<dyn std::error::Error>> {
        let (_test_root, root, workspace, _device) = fixture("legacy-root-handoff")?;
        fs::create_dir(workspace.path().join("user_data"))?;
        let wal = workspace.path().join("user_data/cookies.sqlite-wal");
        fs::write(&wal, b"unpublished-generation-dirty-wal")?;

        // Model the precise Bridge543 -> generation admission handoff:
        // the writer has taken its generation OS lock, but momentarily no
        // shared root lock is held. Firefox has not yet acquired parent.lock.
        let generation = super::open_generation_admission(&workspace)?;
        generation.try_lock()?;
        assert!(
            matches!(
                DeliveryActivationGuard::acquire(&root),
                Err(LocalProfileError::LockBusy)
            ),
            "installation cannot pass when the active generation OS lock is held"
        );
        assert_eq!(fs::read(&wal)?, b"unpublished-generation-dirty-wal");

        generation.unlock()?;
        drop(generation);
        assert!(
            DeliveryActivationGuard::acquire(&root)?.confirms_quiescence(),
            "stale admission file without a live OS lock is not a writer"
        );
        assert_eq!(fs::read(&wal)?, b"unpublished-generation-dirty-wal");
        Ok(())
    }

    #[cfg(windows)]
    #[test]
    fn live_native_firefox_handle_blocks_upgrade_even_without_a_bridge_writer()
    -> Result<(), Box<dyn std::error::Error>> {
        use std::os::windows::fs::OpenOptionsExt;
        let (_test_root, root, workspace, _device) = fixture("orphan-firefox")?;
        let browser_data = workspace.path().join("user_data");
        fs::create_dir(&browser_data)?;
        let lock = browser_data.join("parent.lock");
        fs::write(&lock, b"native-writer")?;
        let browser_handle = fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(&lock)?;
        assert!(matches!(
            DeliveryActivationGuard::acquire(&root),
            Err(LocalProfileError::LockBusy)
        ));
        drop(browser_handle);
        assert!(DeliveryActivationGuard::acquire(&root)?.confirms_quiescence());
        assert_eq!(fs::read(&lock)?, b"native-writer");
        Ok(())
    }

    #[test]
    fn interrupted_same_device_reclaims_only_old_marker_and_preserves_browser_files()
    -> Result<(), Box<dyn std::error::Error>> {
        let (_test_root, root, workspace, device) = fixture("same-device-recovery")?;
        let user_data = workspace.path().join("user_data");
        fs::create_dir(&user_data)?;
        let cookies = user_data.join("cookies.sqlite");
        let wal = user_data.join("cookies.sqlite-wal");
        let fingerprint = workspace.path().join("camoufox-config.json");
        let identity = workspace.path().join(".profile-browser-identity-v1");
        fs::write(&cookies, b"original-cookie-db")?;
        fs::write(&wal, b"uncheckpointed-wal")?;
        // Firefox on Windows can leave parent.lock on disk after power loss.
        // A *free* kernel file handle is not an active native browser writer.
        #[cfg(windows)]
        fs::write(user_data.join("parent.lock"), b"stale-native-parent-lock")?;
        fs::write(&fingerprint, b"pinned-config")?;
        fs::write(&identity, b"pinned-identity")?;

        // Simulate the predecessor dying without explicit release. No root OS lock
        // survives, but its persistent marker remains.
        fs::write(
            workspace.path().join(BRIDGE_LOCK_FILE),
            format!("profile-platform-bridge-lock-v1\n{}\n5\n", device.as_str()),
        )?;
        assert!(matches!(
            BridgeWorkspaceLock::acquire(&workspace, &device, 6),
            Err(LocalProfileError::LockBusy)
        ));
        let recovered = BridgeWorkspaceLock::recover_interrupted_launch(&workspace, &device, 6)?;
        assert_eq!(fs::read(cookies)?, b"original-cookie-db");
        assert_eq!(fs::read(wal)?, b"uncheckpointed-wal");
        assert_eq!(fs::read(fingerprint)?, b"pinned-config");
        assert_eq!(fs::read(identity)?, b"pinned-identity");
        assert!(matches!(
            DeliveryActivationGuard::acquire(&root),
            Err(LocalProfileError::LockBusy)
        ));
        assert!(matches!(
            BridgeWorkspaceLock::acquire(&workspace, &device, 7),
            Err(LocalProfileError::LockBusy)
        ));
        recovered.release()?;
        assert!(DeliveryActivationGuard::acquire(&root)?.confirms_quiescence());
        Ok(())
    }

    #[test]
    fn interrupted_reclaim_rejects_foreign_malformed_and_unadvanced_epoch()
    -> Result<(), Box<dyn std::error::Error>> {
        let (_test_root, _root, workspace, device) = fixture("reclaim-fail-closed")?;
        let marker = workspace.path().join(BRIDGE_LOCK_FILE);
        let foreign = DeviceId::parse("device_foreign_reclaim_test")?;
        fs::write(
            &marker,
            format!("profile-platform-bridge-lock-v1\n{}\n5\n", foreign.as_str()),
        )?;
        assert!(matches!(
            BridgeWorkspaceLock::recover_interrupted_launch(&workspace, &device, 6),
            Err(LocalProfileError::LockBusy)
        ));

        let prior = format!("profile-platform-bridge-lock-v1\n{}\n5\n", device.as_str());
        fs::write(&marker, &prior)?;
        for epoch in [1, 4, 5] {
            assert!(matches!(
                BridgeWorkspaceLock::recover_interrupted_launch(&workspace, &device, epoch),
                Err(LocalProfileError::LockBusy)
            ));
            assert_eq!(fs::read_to_string(&marker)?, prior);
        }
        fs::write(&marker, b"untrusted-marker\n")?;
        assert!(matches!(
            BridgeWorkspaceLock::recover_interrupted_launch(&workspace, &device, 6),
            Err(LocalProfileError::LockBusy)
        ));
        assert_eq!(fs::read(&marker)?, b"untrusted-marker\n");
        Ok(())
    }

    #[test]
    fn interrupted_reclaim_refuses_active_same_generation_writer()
    -> Result<(), Box<dyn std::error::Error>> {
        let (_test_root, _root, workspace, device) = fixture("bridge-still-live")?;
        let active = BridgeWorkspaceLock::acquire(&workspace, &device, 5)?;
        assert!(matches!(
            BridgeWorkspaceLock::recover_interrupted_launch(&workspace, &device, 6),
            Err(LocalProfileError::LockBusy)
        ));
        assert!(workspace.path().join(BRIDGE_LOCK_FILE).exists());
        active.release()?;
        Ok(())
    }

    #[test]
    fn crashed_profile_recovery_does_not_interrupt_other_live_profile()
    -> Result<(), Box<dyn std::error::Error>> {
        let (_test_root, root, crashed, device) = fixture("crashed-with-another-writer")?;
        let other_profile = ProfileId::parse("profile_other_live")?;
        let other_generation = GenerationId::parse("generation_other_live")?;
        let live =
            root.create_generation(crashed.tenant_id(), &other_profile, &other_generation)?;
        let live_digest_before = live.materialization_inventory_digest()?;
        let live_writer = BridgeWorkspaceLock::acquire(&live, &device, 10)?;
        assert_eq!(
            live.materialization_inventory_digest()?,
            live_digest_before,
            "OS admission must not affect materialization identity"
        );
        // Windows exclusive byte locks on this immutable identity would stop
        // normal read/write code even inside our own Bridge process.
        assert_eq!(
            fs::read(live.path().join(".profile-generation"))?,
            b"profile-platform-generation-v3\ngeneration_other_live\n-\n0\n-\n"
        );
        assert!(
            live.inventory()?
                .entries()
                .iter()
                .all(|entry| entry.relative_path() != ".profile-platform.writer-admission"),
            "OS-only admission marker must not leak into encrypted snapshot"
        );

        let user_data = crashed.path().join("user_data");
        fs::create_dir(&user_data)?;
        let wal = user_data.join("cookies.sqlite-wal");
        fs::write(&wal, b"unsaved-wal-must-survive")?;
        // Simulate a crashed post-upgrade Bridge. The OS handles drop on
        // process death, while the durable marker and new admission file stay.
        let crashed_writer = BridgeWorkspaceLock::acquire(&crashed, &device, 5)?;
        drop(crashed_writer);
        let recovered = BridgeWorkspaceLock::recover_interrupted_launch(&crashed, &device, 6)?;
        assert_eq!(fs::read(&wal)?, b"unsaved-wal-must-survive");
        assert_eq!(
            fs::read_to_string(live.path().join(BRIDGE_LOCK_FILE))?,
            format!("profile-platform-bridge-lock-v2\n{}\n10\n", device.as_str())
        );
        assert!(matches!(
            DeliveryActivationGuard::acquire(&root),
            Err(LocalProfileError::LockBusy)
        ));
        recovered.release()?;
        // Recovery must neither preempt nor release another generation's owner.
        assert!(matches!(
            BridgeWorkspaceLock::acquire(&live, &device, 11),
            Err(LocalProfileError::LockBusy)
        ));
        live_writer.release()?;
        assert!(DeliveryActivationGuard::acquire(&root)?.confirms_quiescence());
        Ok(())
    }

    #[test]
    fn legacy_bridge543_marker_requires_root_exclusivity_before_lock_upgrade()
    -> Result<(), Box<dyn std::error::Error>> {
        let (_test_root, root, workspace, device) = fixture("legacy-bridge543-migration")?;
        let wal_path = workspace
            .path()
            .join("user_data")
            .join("cookies.sqlite-wal");
        fs::create_dir(workspace.path().join("user_data"))?;
        fs::write(&wal_path, b"durable-unpublished-wal-from-543")?;
        let legacy_marker = workspace.path().join(BRIDGE_LOCK_FILE);
        let legacy_bytes = format!("profile-platform-bridge-lock-v1\n{}\n5\n", device.as_str());
        fs::write(&legacy_marker, &legacy_bytes)?;

        // Models a still-live pre-upgrade Bridge543 process, which owns only
        // a shared ROOT OS lock. No Firefox writer need be running yet.
        let older_bridge = super::open_root_marker(root.path())?;
        older_bridge.try_lock_shared()?;
        assert!(matches!(
            BridgeWorkspaceLock::acquire(&workspace, &device, 6),
            Err(LocalProfileError::LockBusy)
        ));
        assert!(!super::generation_admission_exists(&workspace)?);
        assert!(matches!(
            BridgeWorkspaceLock::recover_interrupted_launch(&workspace, &device, 6),
            Err(LocalProfileError::LockBusy)
        ));
        assert!(!super::generation_admission_exists(&workspace)?);
        assert_eq!(fs::read_to_string(&legacy_marker)?, legacy_bytes);
        assert_eq!(fs::read(&wal_path)?, b"durable-unpublished-wal-from-543");
        drop(older_bridge);

        // The old OS handle has actually died. Only a fresh new lease may
        // atomically adopt the old marker under exclusive root admission.
        let new_writer = BridgeWorkspaceLock::recover_interrupted_launch(&workspace, &device, 6)?;
        assert!(super::generation_admission_exists(&workspace)?);
        assert_eq!(fs::read(&wal_path)?, b"durable-unpublished-wal-from-543");
        assert!(matches!(
            BridgeWorkspaceLock::acquire(&workspace, &device, 7),
            Err(LocalProfileError::LockBusy)
        ));
        new_writer.release()?;
        Ok(())
    }

    #[test]
    fn abandoned_generation_admission_never_upgrades_a_live_bridge543_writer()
    -> Result<(), Box<dyn std::error::Error>> {
        let (_test_root, root, workspace, device) = fixture("orphaned-admission-v1")?;
        let user_data = workspace.path().join("user_data");
        fs::create_dir(&user_data)?;
        let wal = user_data.join("cookies.sqlite-wal");
        fs::write(&wal, b"unpublished-legacy-firefox-wal")?;
        let marker = workspace.path().join(BRIDGE_LOCK_FILE);
        let legacy = format!("profile-platform-bridge-lock-v1\n{}\n5\n", device.as_str());
        fs::write(&marker, &legacy)?;

        // A failed new-version acquire may have created this empty file
        // while the old Bridge543 continued holding the shared root lock.
        // File existence alone does NOT turn the old marker into a v2 owner.
        let abandoned = super::open_generation_admission(&workspace)?;
        drop(abandoned);
        let old_writer = super::open_root_marker(root.path())?;
        old_writer.try_lock_shared()?;
        assert!(matches!(
            BridgeWorkspaceLock::recover_interrupted_launch(&workspace, &device, 6),
            Err(LocalProfileError::LockBusy)
        ));
        assert_eq!(fs::read_to_string(&marker)?, legacy);
        assert_eq!(fs::read(&wal)?, b"unpublished-legacy-firefox-wal");
        drop(old_writer);

        // Once the old root-only writer really exits, the same fresh fence
        // may adopt it. The replacement is v2 and the dirty WAL is untouched.
        let recovered = BridgeWorkspaceLock::recover_interrupted_launch(&workspace, &device, 6)?;
        assert_eq!(
            fs::read_to_string(&marker)?,
            format!("profile-platform-bridge-lock-v2\n{}\n6\n", device.as_str())
        );
        assert_eq!(fs::read(&wal)?, b"unpublished-legacy-firefox-wal");
        recovered.release()?;
        Ok(())
    }

    // This helper is executed in a separate native Windows test process. Its
    // OS lock is released by the kernel on process death, not by Rust Drop.
    // Never enable the owner loop without an exact parent-set test marker.
    #[cfg(windows)]
    #[test]
    fn native_bridge_crash_owner_child() -> Result<(), Box<dyn std::error::Error>> {
        if std::env::var_os("PROFILE_BRIDGE_NATIVE_CRASH_CHILD").is_none() {
            return Ok(());
        }
        let root = MaterializationRoot::open_or_create(
            std::env::var_os("PROFILE_BRIDGE_NATIVE_CRASH_ROOT").ok_or("missing child root")?,
        )?;
        let tenant = TenantId::parse(std::env::var("PROFILE_BRIDGE_NATIVE_CRASH_TENANT")?)?;
        let profile = ProfileId::parse(std::env::var("PROFILE_BRIDGE_NATIVE_CRASH_PROFILE")?)?;
        let generation =
            GenerationId::parse(std::env::var("PROFILE_BRIDGE_NATIVE_CRASH_GENERATION")?)?;
        let device = DeviceId::parse(std::env::var("PROFILE_BRIDGE_NATIVE_CRASH_DEVICE")?)?;
        let workspace = root.open_generation(&tenant, &profile, &generation)?;
        let _live_owner = BridgeWorkspaceLock::acquire(&workspace, &device, 5)?;
        let ready = PathBuf::from(
            std::env::var_os("PROFILE_BRIDGE_NATIVE_CRASH_READY")
                .ok_or("missing child readiness path")?,
        );
        fs::write(ready, b"native-bridge-os-lock-held")?;
        // The parent deliberately terminates this process. A finite backup
        // bound ensures a failed parent cannot retain a writer indefinitely.
        std::thread::sleep(std::time::Duration::from_secs(30));
        Ok(())
    }

    #[cfg(windows)]
    #[test]
    fn killed_native_bridge_owner_reclaims_only_under_fresh_fence_and_keeps_wal()
    -> Result<(), Box<dyn std::error::Error>> {
        use std::process::{Command, Stdio};
        use std::time::{Duration, Instant};

        let (_test_root, root, workspace, device) = fixture("native-bridge-process-death")?;
        let browser_data = workspace.path().join("user_data");
        fs::create_dir(&browser_data)?;
        let wal = browser_data.join("cookies.sqlite-wal");
        let pending = workspace.path().join("pending-exact-successor.bin");
        fs::write(&wal, b"native-bridge-kill-unsynced-wal")?;
        fs::write(&pending, b"pending-encrypted-n-plus-one")?;
        let ready = root.path().join("native-bridge-child-ready");
        let mut child = Command::new(std::env::current_exe()?)
            .args([
                "--exact",
                "local_profile::quiescence::tests::native_bridge_crash_owner_child",
                "--nocapture",
            ])
            .env("PROFILE_BRIDGE_NATIVE_CRASH_CHILD", "1")
            .env("PROFILE_BRIDGE_NATIVE_CRASH_ROOT", root.path())
            .env(
                "PROFILE_BRIDGE_NATIVE_CRASH_TENANT",
                workspace.tenant_id().as_str(),
            )
            .env(
                "PROFILE_BRIDGE_NATIVE_CRASH_PROFILE",
                workspace.profile_id().as_str(),
            )
            .env(
                "PROFILE_BRIDGE_NATIVE_CRASH_GENERATION",
                workspace.generation_id().as_str(),
            )
            .env("PROFILE_BRIDGE_NATIVE_CRASH_DEVICE", device.as_str())
            .env("PROFILE_BRIDGE_NATIVE_CRASH_READY", &ready)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;

        let checked = (|| -> Result<(), Box<dyn std::error::Error>> {
            let deadline = Instant::now() + Duration::from_secs(15);
            while !ready.exists() {
                if let Some(status) = child.try_wait()? {
                    return Err(format!(
                        "native Bridge lock owner terminated before admission: {status}"
                    )
                    .into());
                }
                if Instant::now() >= deadline {
                    return Err("native Bridge lock owner never confirmed admission".into());
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            assert_eq!(fs::read(&ready)?, b"native-bridge-os-lock-held");
            assert!(
                child.try_wait()?.is_none(),
                "child exited before writer proof"
            );
            assert!(
                matches!(
                    BridgeWorkspaceLock::recover_interrupted_launch(&workspace, &device, 6),
                    Err(LocalProfileError::LockBusy)
                ),
                "second writer unexpectedly recovered a still-live Bridge"
            );
            assert!(
                matches!(
                    DeliveryActivationGuard::acquire(&root),
                    Err(LocalProfileError::LockBusy)
                ),
                "installer bypassed a live Bridge process"
            );
            assert_eq!(fs::read(&wal)?, b"native-bridge-kill-unsynced-wal");
            assert_eq!(fs::read(&pending)?, b"pending-encrypted-n-plus-one");

            child.kill()?; // Exact disposable test-owned child, not Firefox.
            assert!(
                !child.wait()?.success(),
                "killed child claimed a clean exit"
            );
            let recovered =
                BridgeWorkspaceLock::recover_interrupted_launch(&workspace, &device, 6)?;
            assert_eq!(
                fs::read_to_string(workspace.path().join(BRIDGE_LOCK_FILE))?,
                format!("profile-platform-bridge-lock-v2\n{}\n6\n", device.as_str())
            );
            assert_eq!(fs::read(&wal)?, b"native-bridge-kill-unsynced-wal");
            assert_eq!(fs::read(&pending)?, b"pending-encrypted-n-plus-one");
            assert!(matches!(
                BridgeWorkspaceLock::acquire(&workspace, &device, 7),
                Err(LocalProfileError::LockBusy)
            ));
            recovered.release()?;
            assert!(DeliveryActivationGuard::acquire(&root)?.confirms_quiescence());
            Ok(())
        })();

        // A failed assertion must never leave the disposable child holding
        // a background native writer. Do not modify the profile or locks.
        if child.try_wait()?.is_none() {
            let _ = child.kill();
            let _ = child.wait();
        }
        checked
    }

    #[test]
    fn interrupted_reclaim_refuses_native_firefox_writer() -> Result<(), Box<dyn std::error::Error>>
    {
        let (_test_root, _root, workspace, device) = fixture("firefox-still-live")?;
        let user_data = workspace.path().join("user_data");
        fs::create_dir(&user_data)?;
        fs::write(
            workspace.path().join(BRIDGE_LOCK_FILE),
            format!("profile-platform-bridge-lock-v1\n{}\n5\n", device.as_str()),
        )?;
        #[cfg(windows)]
        let writer = {
            use std::os::windows::fs::OpenOptionsExt;
            std::fs::OpenOptions::new()
                .write(true)
                .create(true)
                .share_mode(0)
                .open(user_data.join("parent.lock"))?
        };
        #[cfg(not(windows))]
        fs::write(user_data.join(".parentlock"), b"unresolved-native-writer")?;
        assert!(matches!(
            BridgeWorkspaceLock::recover_interrupted_launch(&workspace, &device, 6),
            Err(LocalProfileError::LockBusy)
        ));
        assert!(workspace.path().join(BRIDGE_LOCK_FILE).exists());
        #[cfg(windows)]
        drop(writer);
        Ok(())
    }
}
