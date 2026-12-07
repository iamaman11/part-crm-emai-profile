import { useEffect, useRef, useState } from 'react';
import { useQuery } from '@tanstack/react-query';
import { ApiProblem } from '../../shared/api/openapi-runtime';
import { getProfile, type ProfileListPageDto, type ProfileProjection } from './api';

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
}

interface ObservationOptions {
  readonly tenantId: string;
  readonly profile: ObservedProfile;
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

/** One read-only observer per actually selected profile. The native Open call
 * stays in the user click; HTTP reads never issue another native command.
 */
export function useProfileObservation({ tenantId, profile, onRead }: ObservationOptions) {
  const [window, setWindow] = useState<ObservationWindow | null>(null);
  const [expiredWindow, setExpiredWindow] = useState<ObservationWindow | null>(null);
  const target = useRef({ tenantId, profileId: profile.profileId, revision: 0 });
  if (target.current.tenantId !== tenantId || target.current.profileId !== profile.profileId) {
    target.current = { tenantId, profileId: profile.profileId, revision: target.current.revision + 1 };
  }
  const onReadRef = useRef(onRead);
  onReadRef.current = onRead;
  // A -> B -> A cannot resurrect A's old observation window.
  const activeWindow = window?.targetRevision === target.current.revision
    && window.tenantId === tenantId && window.profileId === profile.profileId ? window : null;

  const query = useQuery({
    queryKey: ['operator-query', tenantId, 'profile-observation', profile.profileId],
    queryFn: () => getProfile(tenantId, profile.profileId),
    enabled: activeWindow !== null,
    retry: false,
    refetchOnWindowFocus: false,
    // Only the explicitly opened profile is observed, for the existing bounded window.
    // Native browsing must not require keeping the CRM tab visible.
    refetchIntervalInBackground: true,
    refetchInterval: (read) => {
      if (!activeWindow) return false;
      const error = read.state.error;
      if (error instanceof ApiProblem && (error.status === 403 || error.status === 404)) return false;
      const current = safeReadback(read.state.data, profile);
      if (current && (
        ['SUSPENDED', 'QUARANTINED', 'DELETING', 'DELETED'].includes(current.status)
        || (current.activeGenerationId !== null
          && current.activeGenerationId !== activeWindow.baselineGenerationId)
      )) return false;
      const elapsed = Date.now() - activeWindow.startedAt;
      if (elapsed >= PAUSE_AFTER_MS) return false;
      return elapsed < SLOW_AFTER_MS ? FIRST_INTERVAL_MS : LATER_INTERVAL_MS;
    },
  });
  const latest = safeReadback(query.data, profile);
  const status = latest?.status ?? profile.status;
  // Null is an authoritative absence of CURRENT, not an absent field.
  const generationId = latest ? latest.activeGenerationId : profile.activeGenerationId;
  const accessLost = query.error instanceof ApiProblem && (query.error.status === 403 || query.error.status === 404);
  const hasNewPointer = activeWindow !== null && latest !== null
    && latest.activeGenerationId !== null
    && latest.activeGenerationId !== activeWindow.baselineGenerationId;
  const terminal = ['SUSPENDED', 'QUARANTINED', 'DELETING', 'DELETED'].includes(status);
  const paused = activeWindow !== null && expiredWindow === activeWindow && !hasNewPointer;
  const polling = activeWindow !== null && !accessLost && !hasNewPointer && !paused && !terminal;

  useEffect(() => {
    if (!activeWindow || accessLost || hasNewPointer || terminal) return;
    const remaining = Math.max(0, PAUSE_AFTER_MS - (Date.now() - activeWindow.startedAt));
    const timeout = globalThis.setTimeout(() => setExpiredWindow(activeWindow), remaining);
    return () => globalThis.clearTimeout(timeout);
  }, [activeWindow, accessLost, hasNewPointer, terminal]);

  // Only an accepted current readback may update the owning profile details.
  useEffect(() => {
    if (latest) onReadRef.current?.(latest);
  }, [latest]);

  useEffect(() => {
    if (!activeWindow || accessLost || hasNewPointer || terminal) return;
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
  }, [activeWindow, accessLost, hasNewPointer, terminal, query.refetch]);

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
    if (activeWindow && !hasNewPointer && !terminal) {
      setWindow((current) => current === activeWindow
        ? { ...current, startedAt: Date.now() } : current);
    }
    return query.refetch({ cancelRefetch: false });
  };

  let feedback: string | null = null;
  if (activeWindow) {
    if (accessLost) feedback = 'Profile access is no longer available. Automatic checks stopped.';
    else if (hasNewPointer) feedback = activeWindow.baselineGenerationId === null
      ? 'Cloud copy available. The saving browser session is not confirmed.'
      : 'Active cloud copy updated. This does not confirm which browser session saved it.';
    else if (terminal) feedback = `The profile is ${statusLabel(status).toLowerCase()}. Automatic checks stopped.`;
    else if (query.error) feedback = 'Status check failed. The last known state is retained; check your connection and try again.';
    else if (paused) feedback = 'Automatic checks paused. Use Check status to continue.';
    else if (status === 'IN_USE') feedback = 'In use. Waiting for a profile update.';
    else if (status === 'DIRTY_LOCAL') feedback = 'Local changes pending. Waiting for a profile update.';
    else if (status === 'SYNCING') feedback = 'Syncing. Waiting for a profile update.';
    else if (status === 'READY' && activeWindow.baselineGenerationId !== null) {
      feedback = 'Previous cloud copy available. Waiting for a profile update.';
    } else feedback = 'Waiting for a profile update.';
  }
  else if (query.error) feedback = 'Status check failed. The last known state is retained; check your connection and try again.';

  return {
    start,
    check,
    latestProfile: latest,
    accessLost,
    statusLabel: statusLabel(status),
    cloudCopyLabel: status === 'DELETED' || status === 'DELETING'
      ? 'No available cloud copy'
      : generationId ? 'Cloud copy available' : 'Cloud copy not confirmed',
    lastCheckedAt: latest ? query.dataUpdatedAt : null,
    feedback,
    checking: query.isFetching,
    problem: query.error ? 'Status unavailable' : null,
    polling,
    cloudCopyUpdated: hasNewPointer,
    observing: activeWindow !== null && !terminal,
    requiresDiagnostics: query.error !== null || (activeWindow !== null && (paused || accessLost)),
  };
}
