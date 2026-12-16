import { dispatchBrowserProfileDelete, dispatchBrowserProfileOpen, dispatchReadyLocalCopyEviction } from './api';
import { newIdempotencyKey } from '../../shared/api/idempotency';
import { useInfiniteQuery, useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import { useEffect, useRef, useState, type FormEvent } from 'react';
import { useTenant } from '../../app/TenantContext';
import {
  assignProfile,
  changeGenerationActivation,
  commandCoordinator,
  createProfile,
  deleteProfile,
  detachProfile,
  getCoordinator,
  getGeneration,
  getProfile,
  quarantineGeneration,
  renameProfile,
  registerGeneration,
  setProfileGrant,
  verifyGeneration,
} from './api';
import { useLogicalCommandMutation } from '../../shared/ui/useLogicalCommandMutation';
import type { CoordinatorResponse, GenerationProjection, ProfileProjection } from './api';
import { ConfirmAction } from '../../shared/ui/ConfirmAction';
import { StatusMessage } from '../../shared/ui/StatusMessage';
import { useDisplayNameField } from '../../shared/ui/useDisplayNameField';
import { StatusBadge } from '../../shared/ui/StatusBadge';
import { invokeProfileBridgeDiagnostics } from '../../shared/bridgeDiagnostics';
import { getClient, listClients, type ClientListProjection } from '../../shared/api/generated/operations';
import { ApiProblem } from '../../shared/api/openapi-runtime';
import { ProfileOpenAction } from './ProfileOpenAction';
import { useProfileObservation } from './useProfileObservation';

function field(data: FormData, name: string): string {
  return String(data.get(name) ?? '').trim();
}

type ProfileSelection = { tenantId: string; profileId: string };
type ReadyLocalEvictionTicket = ProfileSelection & {
  actorId: string;
  version: number;
  metadataVersion: number;
};
type GenerationActionTarget = ProfileSelection & { generationId: string };
type GenerationActionCommand = (
  | { kind: 'verify'; expectedVersion: number; reference: string }
  | { kind: 'activate' | 'deactivate'; expectedVersion: number }
  | { kind: 'quarantine'; expectedVersion: number }
) & { target: GenerationActionTarget };

type ProfileNameCommand = ProfileSelection & { displayName: string; metadataVersion: number };
type ProfileNameReadback = ProfileSelection & { displayName: string; minMetadataVersion: number };

type ProfileClientAssociationCommand =
  ProfileSelection
  & { metadataVersion: number; reason: string }
  & ({ kind: 'attach'; clientId: string } | { kind: 'detach' });

type ProfileClientAssociationReadback = ProfileSelection & {
  minMetadataVersion: number;
  linkedClientId: string | null;
};

interface GrantDraft {
  actorId: string;
  role: 'PROFILE_VIEWER' | 'PROFILE_OPERATOR';
  reason: string;
  expectedMetadataVersion: number;
}

// Projection reads can finish out of order for the same selected profile.
// Keep the last authoritative version; terminal DELETED must not resurrect Open.
function acceptProfileReadback(
  previous: ProfileProjection | null,
  latest: ProfileProjection | null,
): ProfileProjection | null {
  if (!previous || !latest || previous.profileId !== latest.profileId) return latest;
  if (latest.version < previous.version || latest.metadataVersion < previous.metadataVersion || (previous.status === 'DELETED' && latest.status !== 'DELETED')) {
    return previous;
  }
  return latest;
}

export function ProfilesWorkspace({
  selectedProfileId = null,
  onProfileSelected,
}: {
  selectedProfileId?: string | null;
  onProfileSelected: (profileId: string) => void;
}) {
  const { tenantId, contexts } = useTenant();
  const createName = useDisplayNameField('profile');
  const cache = useQueryClient();
  const [profileId, setProfileId] = useState(selectedProfileId ?? '');
  const [profile, setProfile] = useState<ProfileProjection | null>(null);
  const currentProfile = useRef(profile);
  currentProfile.current = profile;
  const activeTenant = contexts.find((context) => context.tenantId === tenantId);
  const owner = activeTenant?.role === 'TENANT_OWNER';
  const [generationId, setGenerationId] = useState('');
  const [generation, setGeneration] = useState<GenerationProjection | null>(null);
  const [coordinator, setCoordinator] = useState<CoordinatorResponse | null>(null);
  const [generationRefreshUnconfirmed, setGenerationRefreshUnconfirmed] = useState(false);
  const selected = useRef({ tenantId, profileId, generationId });
  selected.current = { tenantId, profileId, generationId };

  const [profileNameDraft, setProfileNameDraft] = useState('');
  const [profileNameUnconfirmed, setProfileNameUnconfirmed] = useState(false);
  const profileNameReadback = useRef<ProfileNameReadback | null>(null);
  const [showClientAssociation, setShowClientAssociation] = useState(false);
  const [clientIdDraft, setClientIdDraft] = useState('');
  const [relationshipReason, setRelationshipReason] = useState('');
  const [relationshipRefreshUnconfirmed, setRelationshipRefreshUnconfirmed] = useState(false);
  const relationshipReadback = useRef<ProfileClientAssociationReadback | null>(null);
  const [openFeedback, setOpenFeedback] = useState<Error | null>(null);
  const linkedClientId = profile?.profileId === profileId ? profile.linkedClientId : null;
  const linkedClient = useQuery({
    queryKey: ['client-registry', tenantId, 'profile-linked-client', linkedClientId],
    queryFn: ({ signal }) => getClient({ tenantId, clientId: linkedClientId ?? '', signal }),
    enabled: Boolean(activeTenant && linkedClientId),
    retry: false,
  });
  const clientName = !linkedClient.isError && linkedClient.data && linkedClient.data.clientId === linkedClientId
    ? linkedClient.data.displayName : undefined;
  const clientLabel = clientName ?? (!linkedClientId ? 'Unassigned'
    : linkedClient.isPending ? 'Checking client…'
      : linkedClient.error instanceof ApiProblem && [403, 404].includes(linkedClient.error.status)
        ? 'Restricted client' : 'Client name unavailable');
  const clientRegistry = useInfiniteQuery({
    queryKey: ['client-registry', tenantId, 'active-options'],
    initialPageParam: null as string | null,
    getNextPageParam: (page: ClientListProjection) => page.nextCursor ?? undefined,
    queryFn: ({ signal, pageParam }) => listClients({ tenantId, signal, status: 'ACTIVE', ...(pageParam ? { cursor: pageParam } : {}) }),
    enabled: Boolean(activeTenant && profile?.profileId === profileId
      && owner && showClientAssociation),
  });
  const visibleClients = clientRegistry.data?.pages.flatMap(page => page.clients) ?? [];
  const activeClients = visibleClients.filter((client) => client.status === 'ACTIVE');
  const canSelectClient = !clientRegistry.isError && activeClients.some((client) =>
    client.clientId === clientIdDraft && client.clientId !== profile?.linkedClientId);
  const [localRemovalFeedback, setLocalRemovalFeedback] = useState<Error | string | null>(null);
  const readyLocalEvictionTicket = useRef<ReadyLocalEvictionTicket | null>(null);
  const readyLocalEvictionArm = useRef(0);
  const observation = useProfileObservation({
    tenantId,
    observeSelected: profile !== null && profile.profileId === selectedProfileId,
    profile: profile ?? {
      profileId,
      status: 'DRAFT',
      version: 0,
      metadataVersion: 0,
      activeGenerationId: null,
    },
    onRead: (latest) => {
      if (selected.current.tenantId === tenantId && selected.current.profileId === latest.profileId) {
        setProfile((previous) => acceptProfileReadback(previous, latest));
      }
    },
  });
  const requestLocalDeletion = (terminal: ProfileProjection) => {
    if (!owner || !activeTenant || terminal.status !== 'DELETED'
      || terminal.profileId !== profileId) return;
    try {
      dispatchBrowserProfileDelete(
        tenantId, activeTenant.actorId, terminal.profileId, terminal.version,
      );
      setLocalRemovalFeedback('Local removal requested. Check Profile Bridge diagnostics for the result.');
    } catch {
      setLocalRemovalFeedback(new Error('Could not hand off local removal to Profile Bridge.'));
    }
  };
  const armReadyLocalEviction = async (ready: ProfileProjection): Promise<boolean> => {
    // Native Sync can advance READY while this page is unchanged. Read the
    // existing authoritative projection before presenting destructive consent.
    const arm = ++readyLocalEvictionArm.current;
    readyLocalEvictionTicket.current = null;
    if (!owner || !activeTenant || ready.status !== 'READY'
      || ready.profileId !== profileId || generationRefreshUnconfirmed || lookup.isPending) return false;
    const target = { tenantId, profileId, actorId: activeTenant.actorId };
    setLocalRemovalFeedback(null);
    try {
      const latest = await getProfile(target.tenantId, target.profileId);
      if (arm !== readyLocalEvictionArm.current
        || selected.current.tenantId !== target.tenantId
        || selected.current.profileId !== target.profileId) return false;
      const visible = currentProfile.current;
      if (latest.profileId !== target.profileId
        || latest.version < ready.version || latest.metadataVersion < ready.metadataVersion
        || (visible?.profileId === target.profileId
          && (latest.version < visible.version || latest.metadataVersion < visible.metadataVersion))) {
        setLocalRemovalFeedback(new Error('The latest profile version could not be confirmed. Refresh status before retrying.'));
        return false;
      }
      setProfile((previous) => acceptProfileReadback(previous, latest));
      if (latest.status !== 'READY') {
        setLocalRemovalFeedback(new Error('This profile is no longer READY. Local removal was not requested.'));
        return false;
      }
      readyLocalEvictionTicket.current = { ...target, version: latest.version, metadataVersion: latest.metadataVersion };
      return true;
    } catch {
      if (arm === readyLocalEvictionArm.current
        && selected.current.tenantId === target.tenantId
        && selected.current.profileId === target.profileId) {
        setLocalRemovalFeedback(new Error('Could not confirm the current cloud profile version. Local removal was not requested.'));
      }
      return false;
    }
  };
  const requestReadyLocalEviction = () => {
    // Consume the one-shot readback before synchronous native protocol dispatch.
    const ticket = readyLocalEvictionTicket.current;
    readyLocalEvictionTicket.current = null;
    if (!owner || !activeTenant || !ticket || profile?.status !== 'READY'
      || ticket.tenantId !== tenantId || ticket.actorId !== activeTenant.actorId
      || ticket.profileId !== profileId || profile.profileId !== profileId
      || ticket.version !== profile.version || ticket.metadataVersion !== profile.metadataVersion
      || generationRefreshUnconfirmed || lookup.isPending) {
      setLocalRemovalFeedback(new Error('The profile status changed. Check the latest status and confirm again.'));
      return;
    }
    try {
      dispatchReadyLocalCopyEviction(
        ticket.tenantId, ticket.actorId, ticket.profileId, ticket.version,
      );
      setLocalRemovalFeedback('Local removal requested. Check Profile Bridge diagnostics for the result.');
    } catch {
      setLocalRemovalFeedback(new Error('Could not hand off local removal to Profile Bridge.'));
    }
  };
  const lookup = useMutation({
    mutationFn: (target: ProfileSelection) => getProfile(target.tenantId, target.profileId),
    onSuccess: (data, target) => {
      // Late readback for the previous profile/tenant must never replace the
      // newly selected profile, even if the previous request succeeded.
      if (selected.current.tenantId === target.tenantId
        && selected.current.profileId === target.profileId) {
        const expected = relationshipReadback.current;
        if (expected
          && expected.tenantId === target.tenantId
          && expected.profileId === target.profileId) {
          if (!data || data.metadataVersion < expected.minMetadataVersion
            || data.linkedClientId !== expected.linkedClientId) {
            setRelationshipRefreshUnconfirmed(true);
            return;
          }
          relationshipReadback.current = null;
          setRelationshipRefreshUnconfirmed(false);
        }
        const nameExpected = profileNameReadback.current;
        if (nameExpected && nameExpected.tenantId === target.tenantId && nameExpected.profileId === target.profileId) {
          if (!data || data.metadataVersion < nameExpected.minMetadataVersion || data.displayName !== nameExpected.displayName) {
            setProfileNameUnconfirmed(true);
            return;
          }
          profileNameReadback.current = null;
          setProfileNameUnconfirmed(false);
        }
        if (data) setProfileNameDraft(data.displayName);
        setProfile((previous) => acceptProfileReadback(previous, data ?? null));
      }
    },
  });
  const create = useLogicalCommandMutation((input: { profileId: string; displayName: string }, idempotencyKey) => createProfile(tenantId, input.profileId, input.displayName, idempotencyKey), {
    onSuccess: (receipt) => {
      void cache.invalidateQueries({ queryKey: ['operator-query', tenantId, 'profiles'] });
      if (receipt?.resourceId) onProfileSelected(receipt.resourceId);
    },
  });
  const rename = useLogicalCommandMutation(
    (command: ProfileNameCommand, idempotencyKey) => renameProfile(
      command.tenantId, command.profileId,
      { displayName: command.displayName, expectedMetadataVersion: command.metadataVersion },
      idempotencyKey,
    ),
    {
      onSuccess: async (_receipt, command) => {
        if (selected.current.tenantId !== command.tenantId
          || selected.current.profileId !== command.profileId) return;
        const expected: ProfileNameReadback = {
          tenantId: command.tenantId, profileId: command.profileId,
          displayName: command.displayName, minMetadataVersion: command.metadataVersion + 1,
        };
        profileNameReadback.current = expected;
        setProfileNameUnconfirmed(true);
        void cache.invalidateQueries({ queryKey: ['operator-query', command.tenantId, 'profiles'] });
        try {
          const refreshed = await getProfile(command.tenantId, command.profileId);
          if (selected.current.tenantId !== command.tenantId
            || selected.current.profileId !== command.profileId
            || profileNameReadback.current !== expected
            || refreshed.metadataVersion < expected.minMetadataVersion
            || refreshed.displayName !== expected.displayName) return;
          profileNameReadback.current = null;
          setProfileNameUnconfirmed(false);
          setProfile((previous) => acceptProfileReadback(previous, refreshed));
          setProfileNameDraft(refreshed.displayName);
        } catch {
          // The command is not replayed when its readback is lost.
        }
      },
    },
  );
  const deleteAction = useMutation({
    mutationFn: async ({ targetTenant, targetProfile, expectedVersion }: {
      targetTenant: string;
      targetProfile: string;
      expectedVersion: number;
    }) => deleteProfile(targetTenant, targetProfile, expectedVersion),
    onSuccess: async (receipt, variables) => {
      await cache.invalidateQueries({ queryKey: ['operator-query', variables.targetTenant, 'profiles'] });
      if (selected.current.tenantId !== variables.targetTenant
        || selected.current.profileId !== variables.targetProfile) return;
      try {
        const refreshed = await getProfile(variables.targetTenant, variables.targetProfile);
        setProfile((previous) => acceptProfileReadback(previous, refreshed ?? null));
      } catch {
        // A stale local projection cannot be used as proof of deletion.
        setProfile(null);
      }
      if (receipt.status === 'DELETED') setGeneration(null);
    },
  });
  // Client linkage is a business relationship, not an ACL or browser state.
  // Reuse the identical typed optimistic commands already used in ClientProfilesPanel.
  const relationship = useLogicalCommandMutation(
    (command: ProfileClientAssociationCommand, idempotencyKey) =>
      command.kind === 'attach'
        ? assignProfile(command.tenantId, command.profileId, {
          clientId: command.clientId,
          reason: command.reason,
          expectedMetadataVersion: command.metadataVersion,
        }, idempotencyKey)
        : detachProfile(command.tenantId, command.profileId, {
          reason: command.reason,
          expectedMetadataVersion: command.metadataVersion,
        }, idempotencyKey),
    {
      onSuccess: async (_receipt, command) => {
        const expected: ProfileClientAssociationReadback = {
          tenantId: command.tenantId,
          profileId: command.profileId,
          minMetadataVersion: command.metadataVersion + 1,
          linkedClientId: command.kind === 'attach' ? command.clientId : null,
        };
        if (selected.current.tenantId !== command.tenantId
          || selected.current.profileId !== command.profileId) return;
        relationshipReadback.current = expected;
        setRelationshipRefreshUnconfirmed(true);
        void cache.invalidateQueries({ queryKey: ['operator-query', command.tenantId, 'profiles'] });
        void cache.invalidateQueries({ queryKey: ['client-registry', command.tenantId] });
        try {
          const refreshed = await getProfile(command.tenantId, command.profileId);
          if (selected.current.tenantId !== command.tenantId
            || selected.current.profileId !== command.profileId
            || relationshipReadback.current !== expected) return;
          if (refreshed.metadataVersion < expected.minMetadataVersion
            || refreshed.linkedClientId !== expected.linkedClientId) return;
          relationshipReadback.current = null;
          setRelationshipRefreshUnconfirmed(false);
          setRelationshipReason('');
          setProfile((previous) => acceptProfileReadback(previous, refreshed));
        } catch {
          // Never infer success from a receipt or replay a mutation on readback failure.
        }
      },
    },
  );
  const grant = useLogicalCommandMutation((input: GrantDraft & { revoke: boolean }, idempotencyKey) => setProfileGrant(
      tenantId,
      profileId,
      input.actorId,
      { role: input.role, reason: input.reason, expectedMetadataVersion: input.expectedMetadataVersion },
      idempotencyKey,
      input.revoke,
    ), {});
  const generationLookup = useMutation({
    mutationFn: (target: GenerationActionTarget) =>
      getGeneration(target.tenantId, target.profileId, target.generationId),
    onSuccess: (data, target) => {
      // A stale generation from another selection can never authorize actions.
      if (selected.current.tenantId === target.tenantId
        && selected.current.profileId === target.profileId
        && selected.current.generationId === target.generationId) setGeneration(data ?? null);
    },
  });
  const generationRegister = useLogicalCommandMutation((input: { generationId: string; objectKey: string; metadataDigest: string; containerDigest: string }, idempotencyKey) =>
    registerGeneration(tenantId, profileId, input, idempotencyKey));
  async function refreshGenerationProjection(
    requested: GenerationActionTarget = { tenantId, profileId, generationId },
  ): Promise<void> {
    // Refresh is read-only and does not repeat the successful generation action.
    // Use the invocation target for successful mutations: a later selection
    // must never inherit a previous profile's mutation receipt.
    const [profileResult, generationResult, directoryResult] = await Promise.allSettled([
      getProfile(requested.tenantId, requested.profileId),
      getGeneration(requested.tenantId, requested.profileId, requested.generationId),
      cache.invalidateQueries({ queryKey: ['operator-query', requested.tenantId, 'profiles'] }),
    ]);
    if (selected.current.tenantId !== requested.tenantId
      || selected.current.profileId !== requested.profileId
      || selected.current.generationId !== requested.generationId) return;
    if (profileResult.status === 'fulfilled' && generationResult.status === 'fulfilled'
      && directoryResult.status === 'fulfilled') {
      setProfile(profileResult.value ?? null);
      setGeneration(generationResult.value ?? null);
      setGenerationRefreshUnconfirmed(false);
    } else {
      // Fail closed: a stale READY snapshot cannot authorize another Open.
      setGenerationRefreshUnconfirmed(true);
    }
  }

  const generationAction = useLogicalCommandMutation((input: GenerationActionCommand, idempotencyKey) => {
      const { tenantId: commandTenant, profileId: commandProfile, generationId: commandGeneration } = input.target;
      if (input.kind === 'verify') {
        return verifyGeneration(commandTenant, commandProfile, commandGeneration, {
          expectedGenerationVersion: input.expectedVersion,
          verificationReference: input.reference,
        }, idempotencyKey);
      }
      if (input.kind === 'quarantine') {
        return quarantineGeneration(commandTenant, commandProfile, commandGeneration, input.expectedVersion, idempotencyKey);
      }
      return changeGenerationActivation(commandTenant, commandProfile, commandGeneration, input.expectedVersion, input.kind === 'activate', idempotencyKey);
    }, {
      onSuccess: (_receipt, input) => refreshGenerationProjection(input.target),
    },
  );
  const coordinatorLookup = useMutation({
    mutationFn: (target: ProfileSelection) => getCoordinator(target.tenantId, target.profileId),
    onSuccess: (data, target) => {
      // Never show a stale owner/lease projection for the newly selected profile.
      if (selected.current.tenantId === target.tenantId
        && selected.current.profileId === target.profileId) setCoordinator(data ?? null);
    },
  });
  const coordinatorCommand = useLogicalCommandMutation((command: import('./api').CoordinatorCommandDto, idempotencyKey) => {
      if (!coordinator) throw new Error('Load the coordinator snapshot before issuing a command.');
      return commandCoordinator(tenantId, profileId, {
        idempotency_key: idempotencyKey,
        sequence: coordinator.sequence + 1,
        expected_version: coordinator.version,
        command,
      });
    }, {
    onSuccess: (data) => setCoordinator(data ?? null),
  });

  useEffect(() => {
    readyLocalEvictionArm.current += 1;
    readyLocalEvictionTicket.current = null;
    const nextProfileId = selectedProfileId ?? '';
    setProfileId(nextProfileId);
    setProfile(null);
    setGenerationId('');
    setGeneration(null);
    setCoordinator(null);
    setGenerationRefreshUnconfirmed(false);
    setProfileNameDraft('');
    setProfileNameUnconfirmed(false);
    profileNameReadback.current = null;
    setOpenFeedback(null);
    setLocalRemovalFeedback(null);
    setShowClientAssociation(false);
    setClientIdDraft('');
    setRelationshipReason('');
    setRelationshipRefreshUnconfirmed(false);
    relationshipReadback.current = null;
    if (tenantId && nextProfileId) lookup.mutate({ tenantId, profileId: nextProfileId });
  }, [tenantId, selectedProfileId]);

  useEffect(() => {
    // Bridge saves are performed outside this tab. On return, read the
    // canonical projections through their existing query owners; a focus
    // event is a revalidation signal, not a second realtime control plane.
    const refresh = () => {
      if (!tenantId) return;
      void cache.invalidateQueries({ queryKey: ['operator-query', tenantId, 'profiles'] });
      if (selectedProfileId && !observation.observing) lookup.mutate({ tenantId, profileId: selectedProfileId });
    };
    const onVisibility = () => {
      if (globalThis.document.visibilityState === 'visible') refresh();
    };
    globalThis.addEventListener('focus', refresh);
    globalThis.document.addEventListener('visibilitychange', onVisibility);
    return () => {
      globalThis.removeEventListener('focus', refresh);
      globalThis.document.removeEventListener('visibilitychange', onVisibility);
    };
  }, [tenantId, selectedProfileId, cache, observation.observing]);

  useEffect(() => {
    // Only a confirmed DELETING projection needs periodic readback. The existing
    // Worker remains the sole Delete owner; never replay its mutation or launch
    // the native protocol from an asynchronous browser callback.
    if (!tenantId || !profileId || profile?.status !== 'DELETING' || profile.profileId !== profileId) return;
    let cancelled = false;
    let timer: ReturnType<typeof setTimeout>;
    const refreshPendingDelete = async () => {
      if (globalThis.document.visibilityState === 'visible') {
        try {
          const latest = await getProfile(tenantId, profileId);
          if (!cancelled && latest?.profileId === profileId
            && selected.current.tenantId === tenantId
            && selected.current.profileId === profileId) {
            setProfile((previous) => acceptProfileReadback(previous, latest));
          }
        } catch {
          // Keep the last confirmed projection; normal Refresh remains usable.
        }
      }
      if (!cancelled) timer = globalThis.setTimeout(() => { void refreshPendingDelete(); }, 5000);
    };
    timer = globalThis.setTimeout(() => { void refreshPendingDelete(); }, 5000);
    return () => {
      cancelled = true;
      globalThis.clearTimeout(timer);
    };
  }, [tenantId, profileId, profile?.status, profile?.version]);

  const enabled = tenantId.length > 0;
  // Explain an existing projection directly. Never query Worker merely to
  // decide whether a local Open button can be enabled.
  const openBlockedReason = profile?.profileId !== profileId
    ? 'Refresh the selected profile before opening it.'
    : generationAction.isPending ? 'The profile generation is being updated. Wait for the result.'
    : generationRefreshUnconfirmed ? 'The latest profile version is not confirmed. Refresh status.'
    : null;
  // A mutation receipt is historical; the last confirmed Profile projection is
  // the only authority for a terminal Delete. Do not leave DELETING on-screen
  // after a later Refresh observes DELETED (or reuse another profile's error).
  const deleteBelongsToSelection = deleteAction.variables?.targetTenant === tenantId
    && deleteAction.variables.targetProfile === profileId;
  const deletionStatus = !profile ? null
    : profile.status === 'DELETED' ? 'Cloud deletion confirmed.'
    : profile.status === 'DELETING'
      ? 'Deletion is pending; the server resumes automatically after signed upload permissions expire.'
      : deleteBelongsToSelection && deleteAction.variables?.expectedVersion === profile.version
        ? deleteAction.error
        : null;
  const profileLoaded = enabled && profileId.length > 0 && profile !== null;
  const actionTarget = generationAction.variables?.input.target;
  const actionBelongsToSelection = actionTarget?.tenantId === tenantId
    && actionTarget.profileId === profileId
    && actionTarget.generationId === generationId;

  return (
    <div className="workspace-grid">
      {selectedProfileId && <section className="panel full-span">
        <h2>{profile?.displayName ?? profile?.profileId ?? selectedProfileId ?? 'Profile'}</h2>
        {profile && <div className="profile-summary">
          <StatusBadge status={profile.status} />
          <span>{clientLabel}</span>
          <span className="muted">{observation.cloudCopyLabel}</span>
        </div>}
        <details><summary>Find a profile by identifier</summary>
        <form
          className="stack-form"
          onSubmit={(event) => {
            event.preventDefault();
            onProfileSelected(field(new FormData(event.currentTarget), 'profileId'));
          }}
        >
          <label htmlFor="profile-lookup-id">Profile ID</label>
          <input id="profile-lookup-id" name="profileId" placeholder="profile_..." required disabled={!enabled} />
          <button type="submit" disabled={!enabled || lookup.isPending}>Find profile</button>
        </form>
        </details>
        <StatusMessage state={lookup.error ?? (lookup.isPending ? 'Loading profile…' : null)} />
        {lookup.error && enabled && profileId && (
          <button type="button" className="secondary"
            onClick={() => lookup.mutate({ tenantId, profileId })}>
            Retry loading profile
          </button>
        )}
        {selectedProfileId && !lookup.isPending && !profile && !lookup.error && (
          <p>The selected profile is not visible to the active actor.</p>
        )}
        {profile && <>
          <ProfileOpenAction key={`${tenantId}:${profile.profileId}:${activeTenant?.actorId ?? ''}`}
            compact showSaveStatus buttonLabel="Open browser" blockedReason={openBlockedReason}
            manualCheck={{ disabled: lookup.isPending, onClick: () => {
              void cache.invalidateQueries({ queryKey: ['operator-query', tenantId, 'profiles'] });
              void observation.check();
            } }}
            tenantId={tenantId} actorId={activeTenant?.actorId ?? null} profile={profile}
            observation={observation} dispatchOpen={dispatchBrowserProfileOpen} onError={setOpenFeedback} />
          <StatusMessage state={openFeedback} />
          <StatusMessage state={deletionStatus} />
          <details className="relationship-tools">
            <summary>Diagnostics</summary>
            <p className="muted">Browser launch, latest server observation and cloud Save are separate facts. A request alone does not mean Saved.</p>
            <p className="muted">Last checked: {observation.lastCheckedAt === null ? 'Not checked' : new Date(observation.lastCheckedAt).toLocaleTimeString()}</p>
            {observation.activeDeviceId && <p className="muted">Cloud owner device: {observation.activeDeviceId}</p>}
            <div className="action-row">
              <button className="secondary" type="button" onClick={invokeProfileBridgeDiagnostics}>Copy diagnostics</button>
            </div>
          </details>
          {owner && (
            <details className="danger-zone">
              <summary>Advanced actions · use with care</summary>
              <p>These actions affect stored data. Opening a browser never requires them.</p>
              {['DRAFT', 'READY', 'SUSPENDED', 'QUARANTINED'].includes(profile.status) && (
                <ConfirmAction
                  label="Delete profile"
                  consequence={<>Delete this profile and its encrypted cloud snapshots. This cannot be undone. Close any open browser first if you need to save unsynced local changes.</>}
                  disabled={deleteAction.isPending}
                  onConfirm={async () => {
                    await deleteAction.mutateAsync({
                      targetTenant: tenantId,
                      targetProfile: profile.profileId,
                      expectedVersion: profile.version,
                    });
                  }}
                />
              )}
              {profile.status === 'DELETED' && (
                <div>
                  <button type="button" className="danger" onClick={() => requestLocalDeletion(profile)}>Remove local copy</button>
                  <p>Close Camoufox before requesting local removal. Profile Bridge checks the browser lock before removing files on this computer.</p>
                </div>
              )}
              {profile.status === 'READY' && (
                <div>
                  <ConfirmAction
                    key={`${tenantId}:${profileId}`}
                    label="Remove clean local copy"
                    consequence={<>This removes browser files on this computer, including local recovery state. Use only after Sync and browser close. The encrypted cloud generation stays READY. Bridge refuses dirty, pending, busy or mismatched copies and cannot return a completion receipt.</>}
                    disabled={lookup.isPending || generationRefreshUnconfirmed}
                    onArm={() => armReadyLocalEviction(profile)}
                    onConfirm={requestReadyLocalEviction}
                  />
                  <p>Next Open will Restore the cloud copy; existing open tabs are not touched.</p>
                </div>
              )}
              <StatusMessage state={localRemovalFeedback} />
            </details>
          )}
        </>}
        {profile && <>
          {owner && ['DRAFT', 'READY', 'SUSPENDED', 'QUARANTINED'].includes(profile.status) && (
            <details>
              <summary>Rename profile</summary>
              <form className="stack-form" onSubmit={(event) => {
                event.preventDefault();
                if (rename.isPending || profileNameUnconfirmed || relationship.isPending
                  || !profileNameDraft.trim() || profileNameDraft.trim() === profile.displayName) return;
                rename.mutate({
                  tenantId, profileId: profile.profileId, metadataVersion: profile.metadataVersion,
                  displayName: profileNameDraft.trim(),
                });
              }}>
                <label htmlFor="profile-display-name">Profile name</label>
                <input id="profile-display-name" value={profileNameDraft}
                  onChange={(event) => setProfileNameDraft(event.currentTarget.value)}
                  maxLength={80} required />
                <button type="submit" disabled={rename.isPending || profileNameUnconfirmed
                  || relationship.isPending || !profileNameDraft.trim()
                  || profileNameDraft.trim() === profile.displayName}>Save name</button>
              </form>
              <StatusMessage state={rename.error ?? (rename.isPending ? 'Renaming profile…' : null)} />
              {profileNameUnconfirmed && <div role="alert">
                Rename command completed, but the updated name was not confirmed. Refresh without repeating the command.
                <button type="button" disabled={lookup.isPending}
                  onClick={() => lookup.mutate({ tenantId, profileId: profile.profileId })}>
                  Refresh profile name
                </button>
              </div>}
            </details>
          )}
          {owner && ['DRAFT', 'READY', 'SUSPENDED', 'QUARANTINED'].includes(profile.status) && (
            <details open={showClientAssociation} onToggle={(event) => setShowClientAssociation(event.currentTarget.open)}>
              <summary>Manage client association</summary>
              <p>Client linkage is a business relationship; it does not grant profile access.</p>
              <form className="stack-form" onSubmit={(event: FormEvent<HTMLFormElement>) => {
                event.preventDefault();
                if (relationship.isPending || rename.isPending || profileNameUnconfirmed || relationshipRefreshUnconfirmed
                  || !canSelectClient || !relationshipReason.trim()) return;
                relationship.mutate({
                  kind: 'attach', tenantId, profileId: profile.profileId,
                  metadataVersion: profile.metadataVersion, clientId: clientIdDraft, reason: relationshipReason.trim(),
                });
              }}>
                <label htmlFor="profile-client-association-id">Client</label>
                <select id="profile-client-association-id" value={clientIdDraft}
                  onChange={(event) => setClientIdDraft(event.currentTarget.value)}
                  disabled={clientRegistry.isPending || clientRegistry.isError || activeClients.length === 0}
                  required={!profile.linkedClientId}>
                  <option value="">Choose a client</option>
                  {activeClients.map((client) => (
                    <option key={client.clientId} value={client.clientId} disabled={client.clientId === profile.linkedClientId}>
                      {client.displayName}
                    </option>
                  ))}
                </select>
                {clientRegistry.hasNextPage && <button type="button" disabled={clientRegistry.isFetchingNextPage} onClick={() => { void clientRegistry.fetchNextPage(); }}>Load more clients</button>}
                <StatusMessage state={clientRegistry.error
                  ?? (clientRegistry.isPending ? 'Loading clients…' : activeClients.length === 0 ? 'No active clients available.' : null)} />
                <label htmlFor="profile-client-association-reason">Reason</label>
                <input id="profile-client-association-reason" value={relationshipReason} onChange={(event) => setRelationshipReason(event.currentTarget.value)} maxLength={500} required />
                <button type="submit" disabled={relationship.isPending || rename.isPending || profileNameUnconfirmed || relationshipRefreshUnconfirmed || !canSelectClient || !relationshipReason.trim()}>
                  {profile.linkedClientId ? 'Change client' : 'Attach client'}
                </button>
              </form>
              {profile.linkedClientId && (
                <ConfirmAction
                  label="Detach client"
                  consequence="Remove only the Client/Profile relationship. Browser data and independent profile access remain unchanged."
                  disabled={relationship.isPending || rename.isPending || profileNameUnconfirmed || relationshipRefreshUnconfirmed || !relationshipReason.trim()}
                  onConfirm={() => relationship.mutateAsync({
                    kind: 'detach', tenantId, profileId: profile.profileId,
                    metadataVersion: profile.metadataVersion, reason: relationshipReason.trim(),
                  }).then(() => undefined)}
                />
              )}
              <StatusMessage state={relationship.error ?? (relationship.isPending ? 'Updating client relationship…' : null)} />
              {relationshipRefreshUnconfirmed && (
                <div role="alert">
                  Relationship command completed, but the new metadata version was not confirmed. Refresh the read model; do not repeat the command.
                  <button type="button" onClick={() => lookup.mutate({ tenantId, profileId: profile.profileId })} disabled={lookup.isPending}>Refresh relationship</button>
                </div>
              )}
            </details>
          )}
          <details>
            <summary>Technical identifiers</summary>
            <dl className="projection">
              <div><dt>ID</dt><dd>{profile.profileId}</dd></div>
              <div><dt>Version</dt><dd>{profile.version}</dd></div>
            </dl>
          </details>
        </>}
      </section>}

      {!selectedProfileId && <section id="create-profile" className="panel full-span">
        <h2>Create profile</h2>
        <p>Name your profile, then choose Open browser. The application prepares the browser state and saves changes when you close it.</p>
        <form className="stack-form" onSubmit={(event) => {
          event.preventDefault();
          const data = new FormData(event.currentTarget);
          if (!enabled || create.isPending) return;
          const displayName = createName.read(data);
          if (!displayName) return;
          create.mutate({ profileId: field(data, 'profileId') || `profile_${globalThis.crypto.randomUUID().replaceAll('-', '')}`,
            displayName });
        }}>
          <label htmlFor="profile-create-name">Profile name</label>
          <input id="profile-create-name" {...createName.input} disabled={!enabled || create.isPending}
            onChange={() => {
              createName.clear();
              if (create.isSuccess) create.reset();
            }}
            placeholder="For example, Sales mailbox" />
          {createName.feedback}
          <details><summary>Advanced: custom identifier</summary>
            <label htmlFor="profile-create-id">Profile ID</label>
            <input id="profile-create-id" name="profileId" placeholder="Generated automatically" disabled={!enabled} />
          </details>
          <button type="submit" disabled={!enabled || create.isPending}>Create</button>
        </form>
        <StatusMessage state={create.error ?? (create.data ? `${create.data.resultCode}: ${create.data.resourceId}` : null)} />
      </section>}

      {selectedProfileId && <details className="panel full-span"><summary>Advanced administration</summary>
      <section className="panel">
        <span className="eyebrow">Explicit profile ACL</span>
        <h2>Profile grant</h2>
        <ProfileGrantPanel
          disabled={!profileLoaded}
          defaultVersion={profile?.metadataVersion ?? 1}
          busy={grant.isPending}
          onGrant={(draft) => grant.mutate({ ...draft, revoke: false })}
          onRevoke={(draft) => grant.mutateAsync({ ...draft, revoke: true }).then(() => undefined)}
        />
        <StatusMessage state={grant.error ?? (grant.data ? `${grant.data.resultCode}: ${grant.data.resourceId}` : null)} />
      </section>

      <section className="panel full-span">
        <span className="eyebrow">Immutable generation registry</span>
        <h2>Generation</h2>
        <div className="split-grid">
          <form className="stack-form" onSubmit={(event) => {
            event.preventDefault();
            const id = field(new FormData(event.currentTarget), 'generationId');
            setGenerationId(id);
            setGeneration(null);
            generationLookup.mutate({ tenantId, profileId, generationId: id });
          }}>
            <label>Generation ID<input name="generationId" placeholder="generation_..." required disabled={!profileLoaded} /></label>
            <button type="submit" disabled={!profileLoaded || generationLookup.isPending}>Lookup generation</button>
          </form>
          <form className="stack-form" onSubmit={(event) => {
            event.preventDefault();
            const data = new FormData(event.currentTarget);
            const id = field(data, 'generationId');
            setGenerationId(id);
            generationRegister.mutate({
              generationId: id,
              objectKey: field(data, 'objectKey'),
              metadataDigest: field(data, 'metadataDigest'),
              containerDigest: field(data, 'containerDigest'),
            });
          }}>
            <label>Generation ID<input name="generationId" required disabled={!profileLoaded} /></label>
            <label>Object key<input name="objectKey" required disabled={!profileLoaded} /></label>
            <label>Metadata digest<input name="metadataDigest" minLength={64} maxLength={64} required disabled={!profileLoaded} /></label>
            <label>Container digest<input name="containerDigest" minLength={64} maxLength={64} required disabled={!profileLoaded} /></label>
            <button type="submit" disabled={!profileLoaded || generationRegister.isPending}>Register generation</button>
          </form>
        </div>
        <StatusMessage state={generationLookup.error ?? generationRegister.error ?? (generationRegister.data ? `${generationRegister.data.resultCode}: ${generationRegister.data.resourceId}` : null)} />
        {generation && <GenerationActions generation={generation} profileVersion={profile?.version ?? 1} busy={generationAction.isPending} onAction={(input) => generationAction.mutate({ ...input, target: { tenantId, profileId, generationId } })} onHighImpact={(input) => generationAction.mutateAsync({ ...input, target: { tenantId, profileId, generationId } }).then(() => undefined)} />}
        <StatusMessage state={actionBelongsToSelection
          ? (generationAction.error ?? (generationAction.data ? `${generationAction.data.resultCode}: ${generationAction.data.resourceId}` : null))
          : null} />
        {generationRefreshUnconfirmed && <div role="alert">
          The action completed, but the latest profile status could not be confirmed. Do not repeat the action.
          <button type="button" onClick={() => { void refreshGenerationProjection(); }}>Refresh current status</button>
        </div>}
      </section>

      <section className="panel full-span">
        <span className="eyebrow">Durable Object lease projection</span>
        <h2>Profile coordinator</h2>
        <button type="button" disabled={!profileLoaded || coordinatorLookup.isPending} onClick={() => coordinatorLookup.mutate({ tenantId, profileId })}>Load coordinator snapshot</button>
        <StatusMessage state={coordinatorLookup.error ?? coordinatorCommand.error ?? (coordinatorLookup.isPending ? 'Loading coordinator…' : null)} />
        {coordinator && (
          <>
            <dl className="projection horizontal">
              <div><dt>Status</dt><dd>{coordinator.projection.status}</dd></div>
              <div><dt>Version</dt><dd>{coordinator.version}</dd></div>
              <div><dt>Sequence</dt><dd>{coordinator.sequence}</dd></div>
              <div><dt>Active session</dt><dd>{coordinator.projection.active_session_id ?? 'None'}</dd></div>
              <div><dt>Active device</dt><dd>{coordinator.projection.active_device_id ?? 'None'}</dd></div>
            </dl>
            <div className="action-row">
              <button type="button" disabled={coordinatorCommand.isPending} onClick={() => coordinatorCommand.mutate({ type: 'begin_drain' })}>Begin drain</button>
              <ConfirmAction
                label="mark coordinator recovered"
                consequence="Recovery clears an uncertain/dirty coordinator state and is owner-only. Confirm only after external recovery evidence is complete."
                disabled={coordinatorCommand.isPending}
                onConfirm={() => coordinatorCommand.mutateAsync({ type: 'mark_recovered' }).then(() => undefined)}
              />
            </div>
          </>
        )}
      </section>
      </details>}
    </div>
  );
}

function ProfileGrantPanel({ disabled, defaultVersion, busy, onGrant, onRevoke }: {
  disabled: boolean;
  defaultVersion: number;
  busy: boolean;
  onGrant: (input: GrantDraft) => void;
  onRevoke: (input: GrantDraft) => Promise<void>;
}) {
  const [actorId, setActorId] = useState('');
  const [role, setRole] = useState<'PROFILE_VIEWER' | 'PROFILE_OPERATOR'>('PROFILE_VIEWER');
  const [reason, setReason] = useState('');
  const [expectedMetadataVersion, setExpectedVersion] = useState(defaultVersion);

  useEffect(() => {
    setExpectedVersion(defaultVersion);
  }, [defaultVersion]);

  const draft = { actorId, role, reason, expectedMetadataVersion };
  const unavailable = disabled || busy || !actorId || !reason;
  return (
    <div className="action-grid">
      <label>Actor ID<input value={actorId} onChange={(e) => setActorId(e.currentTarget.value)} disabled={disabled} /></label>
      <label>Role<select value={role} onChange={(e) => setRole(e.currentTarget.value as typeof role)} disabled={disabled}><option value="PROFILE_VIEWER">Viewer</option><option value="PROFILE_OPERATOR">Operator</option></select></label>
      <label>Expected metadata version<input type="number" min="1" value={expectedMetadataVersion} onChange={(e) => setExpectedVersion(Number(e.currentTarget.value))} disabled={disabled} /></label>
      <label className="wide">Reason<input value={reason} onChange={(e) => setReason(e.currentTarget.value)} disabled={disabled} /></label>
      <button type="button" disabled={unavailable} onClick={() => onGrant(draft)}>Apply grant</button>
      <ConfirmAction label="revoke profile grant" consequence="This removes explicit profile access. Client assignment is unaffected." disabled={unavailable} onConfirm={() => onRevoke(draft)} />
    </div>
  );
}

function GenerationActions({ generation, profileVersion, busy, onAction, onHighImpact }: {
  generation: GenerationProjection;
  profileVersion: number;
  busy: boolean;
  onAction: (input: { kind: 'verify'; expectedVersion: number; reference: string } | { kind: 'activate' | 'deactivate' | 'quarantine'; expectedVersion: number }) => void;
  onHighImpact: (input: { kind: 'activate' | 'deactivate' | 'quarantine'; expectedVersion: number }) => Promise<void>;
}) {
  const [reference, setReference] = useState('');
  return (
    <div className="generation-card">
      <dl className="projection horizontal">
        <div><dt>ID</dt><dd>{generation.generationId}</dd></div>
        <div><dt>Status</dt><dd>{generation.status}</dd></div>
        <div><dt>Version</dt><dd>{generation.version}</dd></div>
        <div><dt>Verification</dt><dd>{generation.verificationReference ?? 'Not verified'}</dd></div>
      </dl>
      <div className="action-row">
        <label>Verification reference<input value={reference} onChange={(e) => setReference(e.currentTarget.value)} /></label>
        <button type="button" disabled={busy || generation.status !== 'REGISTERED' || !reference} onClick={() => onAction({ kind: 'verify', expectedVersion: generation.version, reference })}>Verify</button>
        <ConfirmAction label="activate generation" consequence="Activation changes the profile's active immutable generation. The Worker enforces verified status and optimistic versioning." disabled={busy || generation.status !== 'VERIFIED'} onConfirm={() => onHighImpact({ kind: 'activate', expectedVersion: profileVersion })} />
        <ConfirmAction label="deactivate generation" consequence="Deactivation removes the active generation from the profile and can make it non-launchable." disabled={busy || generation.status !== 'VERIFIED'} onConfirm={() => onHighImpact({ kind: 'deactivate', expectedVersion: profileVersion })} />
        <ConfirmAction label="quarantine generation" consequence="Quarantine is terminal for this generation and blocks future activation." disabled={busy || generation.status === 'QUARANTINED'} onConfirm={() => onHighImpact({ kind: 'quarantine', expectedVersion: generation.version })} />
      </div>
      {generation.status === 'QUARANTINED' && <p role="status">This generation is quarantined and cannot be activated. Select a verified generation instead.</p>}
    </div>
  );
}
