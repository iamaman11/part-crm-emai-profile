import { useEffect, useRef, useState } from 'react';
import { useQuery } from '@tanstack/react-query';
import { ApiProblem } from '../../shared/api/openapi-runtime';
import { NetworkError } from '../../shared/api/transport';
import { getCoordinator, getProfile, type CoordinatorResponse, type ProfileListPageDto, type ProfileProjection } from './api';

type ObservedProfile = Pick<
  ProfileProjection,
  'profileId' | 'status' | 'version' | 'metadataVersion' | 'activeGenerationId'
>;

interface ObservationWindow {
  readonly tenantId: string;
  readonly profileId: string;
  readonly targetRevision: number;
  readonly startedAt: number;
  readonly baselineGenerationId: string | null;
  readonly completedGenerationId?: string;
}

interface ObservationOptions {
  readonly tenantId: string;
  readonly profile: ObservedProfile;
  /** Only the selected profile card reads ownership before any Open. */
  readonly observeSelected?: boolean;
  readonly onRead?: (profile: ProfileProjection) => void;
}

const FIRST_INTERVAL_MS = 5_000;
const LATER_INTERVAL_MS = 15_000;
const SLOW_AFTER_MS = 60_000;
const PAUSE_AFTER_MS = 180_000;

function safeReadback(read: ProfileProjection | undefined, initial: ObservedProfile): ProfileProjection | null {
  if (!read || read.profileId !== initial.profileId
    || read.version < initial.version || read.metadataVersion < initial.metadataVersion
    || (initial.status === 'DELETED' && read.status !== 'DELETED')) return null;
  return read;
}

/** Preserve list-only fields when the single-profile read omits an optional
 * relationship, while taking every confirmed lifecycle/permission revision. */
export function reconcileObservedProfile(
  listed: ProfileListPageDto['profiles'][number],
  latest: ProfileProjection | null,
): ProfileListPageDto['profiles'][number] {
  if (!latest) return listed;
  const linkedClientId = latest.linkedClientId === undefined ? listed.linkedClientId : latest.linkedClientId;
  return {
    ...listed,
    ...latest,
    linkedClientId,
    linkedClientName: linkedClientId === listed.linkedClientId ? (listed.linkedClientName ?? null) : null,
  };
}

function statusLabel(status: ProfileProjection['status']): string {
  switch (status) {
    case 'IN_USE': return 'In use';
    case 'DIRTY_LOCAL': return 'Local changes pending';
    case 'SYNCING': return 'Syncing';
    case 'DRAFT': return 'Draft';
    case 'READY': return 'Ready';
    case 'SUSPENDED': return 'Suspended';
    case 'QUARANTINED': return 'Quarantined';
    case 'DELETING': return 'Deleting';
    case 'DELETED': return 'Deleted';
  }
}

type Ownership = 'free' | 'held' | 'recovery' | 'unknown';
type NativeActivity = NonNullable<CoordinatorResponse['projection']['native_activity']>;
interface OwnerObservation {
  readonly ownership: Ownership;
  readonly activeDeviceId: string | null;
  readonly nativeActivity: NativeActivity | null;
}

const unknownOwner: OwnerObservation = { ownership: 'unknown', activeDeviceId: null, nativeActivity: null };

function ownershipOf(snapshot: CoordinatorResponse | null, tenantId: string, profileId: string): OwnerObservation {
  if (!snapshot || snapshot.outcome !== 'snapshot' || !snapshot.projection
    || snapshot.version < 1 || snapshot.projection.version !== snapshot.version
    || snapshot.projection.sequence !== snapshot.sequence
    || snapshot.projection.tenant_id !== tenantId || snapshot.projection.profile_id !== profileId
    // Snapshot envelopes expose the same active epoch as the projection, never a fence.
    || snapshot.fencing_token !== null || snapshot.epoch !== snapshot.projection.active_epoch
    || (snapshot.epoch !== null && (!Number.isSafeInteger(snapshot.epoch) || snapshot.epoch < 1))) return unknownOwner;
  const p = snapshot.projection;
  if (p.status === 'dirty' || p.status === 'uncertain') return { ownership: 'recovery', activeDeviceId: null, nativeActivity: null };
  if (p.status === 'active' || p.status === 'draining'
    || p.active_session_id || p.active_device_id || p.active_epoch || p.pending_launch_intent_id
    || p.pending_intent_expires_at_ms || p.idle_expires_at_ms || p.hard_expires_at_ms || p.drain_deadline_ms) {
    // The DO filters expired native observations at read time. Activity
    // requires an exact active lease, not merely an issued launch intent.
    const nativeActivity = p.status === 'active' && p.active_session_id && p.active_device_id
      && p.active_epoch && p.idle_expires_at_ms && p.hard_expires_at_ms
      && p.idle_expires_at_ms <= p.hard_expires_at_ms
      ? p.native_activity ?? null : null;
    return { ownership: 'held', activeDeviceId: p.active_device_id ?? null, nativeActivity };
  }
  return p.status === 'idle' && !p.native_activity
    ? { ownership: 'free', activeDeviceId: null, nativeActivity: null } : unknownOwner;
}

function ownershipLabel(owner: OwnerObservation): string {
  switch (owner.nativeActivity) {
    case 'opening': return 'Opening browser (last device report)';
    case 'browser_open': return 'Browser open (last device report)';
    case 'saving': return 'Saving closed profile (last device report)';
    case 'reopening': return 'Reopening during Save (last device report)';
    case 'browser_open_during_save': return 'Browser open during Save (last device report)';
  }
  switch (owner.ownership) {
    case 'free': return 'Cloud ownership available at last check';
    case 'held': return 'Profile reserved or in use; browser or Save may be active';
    case 'recovery': return 'Cloud ownership requires recovery';
    case 'unknown': return 'Cloud ownership not confirmed';
  }
}

function liveProfile(status: ProfileProjection['status']): boolean {
  return ['DRAFT', 'READY', 'IN_USE', 'DIRTY_LOCAL', 'SYNCING'].includes(status);
}

async function observeOwner(tenantId: string, profileId: string): Promise<OwnerObservation> {
  try {
    return ownershipOf(await getCoordinator(tenantId, profileId), tenantId, profileId);
  } catch {
    return unknownOwner;
  }
}

async function observeProfile(tenantId: string, profileId: string) {
  const profile = await getProfile(tenantId, profileId);
  // Failure of the separate lease read never erases a confirmed cloud pointer.
  const owner = liveProfile(profile.status) ? await observeOwner(tenantId, profileId) : unknownOwner;
  return { profile, ...owner };
}

/** One read-only observer per actually selected profile. The native Open call
 * stays in the user click; HTTP reads never issue another native command.
 */
export function useProfileObservation({ tenantId, profile, observeSelected = false, onRead }: ObservationOptions) {
  const [window, setWindow] = useState<ObservationWindow | null>(null);
  const [expiredWindow, setExpiredWindow] = useState<ObservationWindow | null>(null);
  const target = useRef({ tenantId, profileId: profile.profileId, revision: 0 });
  if (target.current.tenantId !== tenantId || target.current.profileId !== profile.profileId) {
    target.current = { tenantId, profileId: profile.profileId, revision: target.current.revision + 1 };
  }
  const onReadRef = useRef(onRead);
  onReadRef.current = onRead;
  // A -> B -> A cannot resurrect A's old observation window.
  const currentWindow = window?.targetRevision === target.current.revision
    && window.tenantId === tenantId && window.profileId === profile.profileId ? window : null;
  const activeWindow = currentWindow?.completedGenerationId === undefined ? currentWindow : null;

  const query = useQuery({
    queryKey: ['operator-query', tenantId, 'profile-observation', profile.profileId],
    queryFn: () => observeProfile(tenantId, profile.profileId),
    enabled: activeWindow !== null,
    // Only the metadata GET can reject here. Never replay a native action,
    // retry an HTTP denial or extend a timed-out request.
    retry: (failures, error) => failures === 0 && error instanceof NetworkError,
    retryDelay: 500,
    refetchOnWindowFocus: false,
    // Only the explicitly opened profile is observed, for the existing bounded window.
    // Native browsing must not require keeping the CRM tab visible.
    refetchIntervalInBackground: true,
    refetchInterval: (read) => {
      if (!activeWindow) return false;
      const error = read.state.error;
      if (error instanceof ApiProblem && (error.status === 403 || error.status === 404)) return false;
      const current = safeReadback(read.state.data?.profile, profile);
      if (current && (
        ['SUSPENDED', 'QUARANTINED', 'DELETING', 'DELETED'].includes(current.status)
        || (!error && read.state.fetchFailureCount === 0 && read.state.data?.ownership === 'free' && current.activeGenerationId !== null
          && current.activeGenerationId !== activeWindow.baselineGenerationId)
      )) return false;
      const elapsed = Date.now() - activeWindow.startedAt;
      // A confirmed live owner can outlast the initial Open observation.
      // Keep watching that one profile; unknown/no-progress remains bounded.
      if (elapsed >= PAUSE_AFTER_MS) {
        return !error && read.state.fetchFailureCount === 0 && current && read.state.data?.ownership === 'held' ? LATER_INTERVAL_MS : false;
      }
      return elapsed < SLOW_AFTER_MS ? FIRST_INTERVAL_MS : LATER_INTERVAL_MS;
    },
  });
  const latest = safeReadback(query.data?.profile, profile);
  // During a retry React Query retains data and has not published the final
  // error yet. A failed paired read cannot confirm current ownership.
  const pairedOwner = latest && query.failureCount === 0 && !query.error ? query.data ?? unknownOwner : unknownOwner;
  const retryingRead = query.isFetching && query.failureCount > 0 && !query.error;
  const status = latest?.status ?? profile.status;
  // Null is an authoritative absence of CURRENT, not an absent field.
  const generationId = latest ? latest.activeGenerationId : profile.activeGenerationId;
  const accessLost = query.error instanceof ApiProblem && (query.error.status === 403 || query.error.status === 404);
  const hasNewPointer = activeWindow !== null && latest !== null
    && latest.activeGenerationId !== null
    && latest.activeGenerationId !== activeWindow.baselineGenerationId;
  const terminal = ['SUSPENDED', 'QUARANTINED', 'DELETING', 'DELETED'].includes(status);
  // A new CURRENT may be an intermediate Save of an already reopened
  // profile. The observation only settles when ownership is also available.
  const settled = hasNewPointer && pairedOwner.ownership === 'free';
  // The card already has its authorized profile metadata. Do not fetch it
  // twice just to read ownership. Only this selected card makes this read;
  // the catalog and other rows do not fan out into N Durable Object calls.
  const selectedOwner = useQuery({
    queryKey: ['operator-query', tenantId, 'profile-owner', profile.profileId],
    queryFn: () => observeOwner(tenantId, profile.profileId),
    enabled: observeSelected && !accessLost && (!activeWindow || settled) && profile.version > 0 && liveProfile(status),
    retry: false,
    refetchOnWindowFocus: 'always',
    // Only the currently visible selected card, never every catalog row.
    refetchInterval: LATER_INTERVAL_MS,
  });
  // A historical Save observation must not hide a new remote owner.
  // Refresh current ownership independently of the already completed Save.
  const selectedIsNewer = observeSelected && (!activeWindow || settled)
    && selectedOwner.dataUpdatedAt >= query.dataUpdatedAt && selectedOwner.data !== undefined;
  const owner = accessLost ? unknownOwner : selectedIsNewer
    ? selectedOwner.data ?? unknownOwner : pairedOwner;
  const ownership = owner.ownership;
  // Completion belongs to one generation. A later owner or manual read must
  // never resume comparisons against the baseline of a finished Save.
  const showCompletion = currentWindow !== null && query.failureCount === 0 && !query.error && ownership === 'free' && !terminal
    && (settled || currentWindow.completedGenerationId === generationId);
  useEffect(() => {
    if (!currentWindow) return;
    if (settled && generationId !== null) {
      setWindow((current) => current === currentWindow
        ? { ...current, completedGenerationId: generationId } : current);
    } else if (currentWindow.completedGenerationId !== undefined && !showCompletion) {
      setWindow((current) => current === currentWindow ? null : current);
    }
  }, [currentWindow, settled, generationId, showCompletion]);

  // A manual read can be the only sighting of a short session between polls.
  // Refresh CURRENT on a subsequent ownership-only release, never after a
  // paired read that already includes the profile.
  const priorSelectedOwner = useRef<{ tenantId: string; profileId: string; ownership: Ownership } | null>(null);
  useEffect(() => {
    if (!observeSelected || activeWindow || accessLost || terminal || (!selectedIsNewer && !latest)) {
      priorSelectedOwner.current = null;
      return;
    }
    const previous = priorSelectedOwner.current;
    priorSelectedOwner.current = { tenantId, profileId: profile.profileId, ownership };
    if (selectedIsNewer && previous?.tenantId === tenantId && previous.profileId === profile.profileId
      && previous.ownership !== 'free' && ownership === 'free') {
      void query.refetch({ cancelRefetch: false });
    }
  }, [observeSelected, activeWindow, accessLost, terminal, selectedIsNewer, latest, tenantId, profile.profileId, ownership, query.refetch]);
  const paused = activeWindow !== null && expiredWindow === activeWindow && !settled && ownership !== 'held';
  const polling = activeWindow !== null && !accessLost && !settled && !paused && !terminal;

  useEffect(() => {
    if (!activeWindow || accessLost || settled || terminal) return;
    const remaining = Math.max(0, PAUSE_AFTER_MS - (Date.now() - activeWindow.startedAt));
    const timeout = globalThis.setTimeout(() => setExpiredWindow(activeWindow), remaining);
    return () => globalThis.clearTimeout(timeout);
  }, [activeWindow, accessLost, settled, terminal]);

  // Only an accepted current readback may update the owning profile details.
  useEffect(() => {
    if (latest) onReadRef.current?.(latest);
  }, [latest]);

  useEffect(() => {
    if (!activeWindow || accessLost || terminal || settled) return;
    const refresh = () => {
      if (globalThis.document.visibilityState !== 'visible') return;
      // Focus and visibilitychange often arrive together. React Query owns
      // the same-key in-flight read; cancelRefetch:false joins rather than repeats.
      if (Date.now() - activeWindow.startedAt >= PAUSE_AFTER_MS) {
        setWindow((current) => current === activeWindow
          ? { ...current, startedAt: Date.now() } : current);
      }
      void query.refetch({ cancelRefetch: false });
    };
    globalThis.addEventListener('focus', refresh);
    globalThis.document.addEventListener('visibilitychange', refresh);
    return () => {
      globalThis.removeEventListener('focus', refresh);
      globalThis.document.removeEventListener('visibilitychange', refresh);
    };
  }, [activeWindow, accessLost, settled, terminal, query.refetch]);

  const start = () => {
    const baseline = latest ? latest.activeGenerationId : profile.activeGenerationId;
    setWindow({
      tenantId, profileId: profile.profileId, targetRevision: target.current.revision,
      startedAt: Date.now(), baselineGenerationId: baseline,
    });
  };
  const check = () => {
    // A manual check resumes the same bounded observation, not a new Open.
    // Preserve the original generation baseline so a later pointer change
    // cannot be misreported as a save caused by this click.
    if (activeWindow && !settled && !terminal) {
      setWindow((current) => current === activeWindow
        ? { ...current, startedAt: Date.now() } : current);
    }
    return query.refetch({ cancelRefetch: false });
  };

  const startRecovery = () => {
    // Recovery may be requested from a fresh card, after a previous Save
    // settled, or during a paused Open. Preserve an unresolved baseline;
    // otherwise begin a new bounded read-only observation of the current
    // pointer. Neither path dispatches another native command.
    if (!activeWindow || settled) start();
    return check();
  };

  const recoveryRequired = !terminal && !accessLost && (ownership === 'recovery' || status === 'DIRTY_LOCAL');
  let feedback: string | null = null;
  if (showCompletion) {
    feedback = currentWindow.baselineGenerationId === null
      ? 'Cloud copy available. The saving browser session is not confirmed.'
      : 'Active cloud copy updated. This does not confirm which browser session saved it.';
  } else if (activeWindow) {
    if (accessLost) feedback = 'Profile access is no longer available. Automatic checks stopped.';
    else if (terminal) feedback = `The profile is ${statusLabel(status).toLowerCase()}. Automatic checks stopped.`;
    else if (query.error) feedback = 'Status check failed. The last known state is retained; check your connection and try again.';
    else if (retryingRead) feedback = 'Retrying status check. Current ownership is not confirmed.';
    else if (paused) feedback = 'Automatic checks paused. Use Check status to continue.';
    else if (hasNewPointer) feedback = 'Cloud copy updated. Final ownership release is not confirmed.';
    else if (ownership === 'recovery') feedback = 'Cloud ownership requires recovery. Check Save status on this computer.';
    else if (ownership === 'held') feedback = 'Profile reserved or in use. Waiting for a profile update.';
    else if (status === 'IN_USE') feedback = 'In use. Waiting for a profile update.';
    else if (status === 'DIRTY_LOCAL') feedback = 'Local changes pending. Waiting for a profile update.';
    else if (status === 'SYNCING') feedback = 'Syncing. Waiting for a profile update.';
    else if (status === 'READY' && activeWindow.baselineGenerationId !== null) {
      feedback = 'Previous cloud copy available. Waiting for a profile update.';
    } else feedback = 'Waiting for a profile update.';
  }
  else if (query.error) feedback = 'Status check failed. The last known state is retained; check your connection and try again.';
  else if (retryingRead) feedback = 'Retrying status check. Current ownership is not confirmed.';
  else if (recoveryRequired) {
    feedback = 'Cloud save is unconfirmed. Use Save status on this computer to check for pending changes or retry.';
  }

  return {
    start,
    check,
    startRecovery,
    latestProfile: latest,
    accessLost,
    statusLabel: statusLabel(status),
    cloudCopyLabel: accessLost ? 'Profile access unavailable'
      : status === 'DELETED' || status === 'DELETING'
        ? 'No available cloud copy'
        : generationId ? 'Cloud copy available' : 'Cloud copy not confirmed',
    ownershipLabel: !terminal && !accessLost && (observeSelected || latest) ? ownershipLabel(owner) : null,
    activeDeviceId: !terminal && !accessLost ? owner.activeDeviceId : null,
    nativeActivity: !terminal && !accessLost ? owner.nativeActivity : null,
    lastCheckedAt: selectedIsNewer ? selectedOwner.dataUpdatedAt : latest ? query.dataUpdatedAt : null,
    feedback,
    // Background ownership reads never disable an explicit metadata refresh.
    checking: query.isFetching,
    problem: query.error ? 'Status unavailable' : null,
    polling,
    cloudCopyUpdated: hasNewPointer || showCompletion,
    recoveryRequired,
    saveObservationComplete: settled || showCompletion,
    observing: activeWindow !== null && !terminal,
    requiresDiagnostics: query.error !== null || (activeWindow !== null && (paused || accessLost)),
  };
}
