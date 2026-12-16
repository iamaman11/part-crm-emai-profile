import { useInfiniteQuery, useQueryClient } from '@tanstack/react-query';
import { useRef, useState, type FormEvent } from 'react';
import {
  assignProfile,
  createProfile,
  detachProfile,
  getProfile,
  listProfiles,
  dispatchBrowserProfileOpen,
  ProfileOpenAction,
  reconcileObservedProfile,
  useProfileObservation,
} from '../profiles';
import { ConfirmAction } from '../../shared/ui/ConfirmAction';
import { StatusMessage } from '../../shared/ui/StatusMessage';
import { useDisplayNameField } from '../../shared/ui/useDisplayNameField';
import { useLogicalCommandMutation } from '../../shared/ui/useLogicalCommandMutation';
import { getClient, listClientProfiles, type ClientProjection } from './api';
import { StatusBadge } from '../../shared/ui/StatusBadge';

function field(data: FormData, name: string): string {
  return String(data.get(name) ?? '').trim();
}

type AttachedProfile = Awaited<ReturnType<typeof listClientProfiles>>['profiles'][number];

function DetachProfileControl({ profile, disabled, busy, onDetach }: {
  profile: AttachedProfile;
  disabled: boolean;
  busy: boolean;
  onDetach: (profile: AttachedProfile, reason: string) => Promise<void>;
}) {
  const [reason, setReason] = useState('');
  return (
    <details className="relationship-tools">
      <summary className="inline-summary">Manage relationship</summary>
      <label className="stack-form" htmlFor={`detach-reason-${profile.profileId}`}>Detach reason</label>
      <input id={`detach-reason-${profile.profileId}`} value={reason} maxLength={500}
        onChange={(event) => setReason(event.currentTarget.value)} placeholder="Why should this profile be detached?" />
      <ConfirmAction
        label="detach profile"
        consequence="This closes only the active Client/Profile relationship. The Client, Profile and explicit ACL grants remain intact."
        disabled={disabled || busy || !reason.trim()}
        onConfirm={() => onDetach(profile, reason.trim())}
      />
    </details>
  );
}

function ClientProfileRow({ tenantId, actorId, profile, missingActor, detachPending, onOpenError, onDetach }: {
  tenantId: string;
  actorId: string | null;
  profile: AttachedProfile;
  missingActor: boolean;
  detachPending: boolean;
  onOpenError: (error: Error | null) => void;
  onDetach: (profile: AttachedProfile, reason: string) => Promise<void>;
}) {
  const observation = useProfileObservation({ tenantId, profile });
  const current = reconcileObservedProfile(profile, observation.latestProfile);

  return (
    <article className="registry-row">
      <div>
        <a href={`/profiles/${encodeURIComponent(current.profileId)}?tenant=${encodeURIComponent(tenantId)}`}
          aria-label={`View profile ${current.profileId}`}>{current.displayName}</a>
        <div><StatusBadge status={current.status} /></div>
        <details className="profile-row-id"><summary>Technical details</summary>{current.displayName !== current.profileId && <><code>{current.profileId}</code> · </>}browser v{current.version} · metadata v{current.metadataVersion}</details>
      </div>
      <div className="row-actions">
        <ProfileOpenAction compact tenantId={tenantId} actorId={actorId} profile={current}
          observation={observation} dispatchOpen={dispatchBrowserProfileOpen} onError={onOpenError} />
        <DetachProfileControl profile={current} disabled={missingActor} busy={detachPending} onDetach={onDetach} />
      </div>
    </article>
  );
}

export function ClientProfilesPanel({
  tenantId,
  actorId,
  clientId,
  clientStatus,
  onMutated,
}: {
  tenantId: string;
  actorId: string | null;
  clientId: string;
  clientStatus: ClientProjection['status'];
  onMutated: () => Promise<void>;
}) {
  const queryClient = useQueryClient();
  const [attachError, setAttachError] = useState<string | null>(null);
  const [attachExpanded, setAttachExpanded] = useState(false);
  const [attachSearch, setAttachSearch] = useState('');
  const search = attachSearch.trim();
  const searchTooLong = new TextEncoder().encode(search).byteLength > 160;
  const createForm = useRef<HTMLFormElement>(null);
  const createName = useDisplayNameField('profile');
  const missingActor = !actorId || !tenantId;
  const inactiveClient = clientStatus !== 'ACTIVE';
  const relationshipUnavailable = missingActor || inactiveClient;
  const [openError, setOpenError] = useState<{ tenantId: string; clientId: string; error: Error } | null>(null);
  const queryKey = ['client-registry', tenantId, clientId, 'profiles'] as const;

  const profiles = useInfiniteQuery({
    queryKey,
    initialPageParam: null as string | null,
    queryFn: ({ pageParam, signal }) => listClientProfiles(tenantId, clientId, signal, pageParam),
    getNextPageParam: (lastPage) => lastPage.nextCursor ?? undefined,
  });

  // Independently visible profiles are discoverable by name. The client
  // relationship never grants profile visibility or permission to Open.
  const available = useInfiniteQuery({
    queryKey: ['operator-query', tenantId, 'profiles', 'client-picker', search],
    initialPageParam: null as string | null,
    queryFn: ({ pageParam, signal }) => listProfiles(tenantId, signal, pageParam, 50, { search, status: 'ACTIVE' }),
    getNextPageParam: (lastPage) => lastPage.nextCursor ?? undefined,
    enabled: !relationshipUnavailable && attachExpanded && !searchTooLong,
  });

  const refreshRelationship = async () => {
    await Promise.all([
      queryClient.invalidateQueries({ queryKey }),
      queryClient.invalidateQueries({ queryKey: ['client-registry', tenantId, clientId, 'history'] }),
      queryClient.invalidateQueries({ queryKey: ['operator-query', tenantId, 'profiles'] }),
      onMutated(),
    ]);
  };

  const assign = useLogicalCommandMutation(
    async (
      input: { profileId: string; reason: string },
      idempotencyKey,
    ) => {
      // The client card is a projection; a changed server status must not
      // produce a command against an archived Client.
      const currentClient = await getClient(tenantId, clientId);
      if (currentClient.status !== 'ACTIVE') {
        throw new Error('This client is no longer active. Refresh the client before attaching a profile.');
      }
      const profile = await getProfile(tenantId, input.profileId);
      if (profile.linkedClientId === clientId) {
        return { kind: 'already-linked' as const };
      }
      const receipt = await assignProfile(
        tenantId,
        input.profileId,
        {
          clientId,
          reason: input.reason,
          expectedMetadataVersion: profile.metadataVersion,
        },
        idempotencyKey,
      );
      const confirmed = await getProfile(tenantId, input.profileId);
      if (confirmed.linkedClientId !== clientId) {
        throw new Error('Profile attachment was not confirmed. Check the relationship before retrying.');
      }
      return { kind: 'assigned' as const, receipt };
    },
    { onSuccess: refreshRelationship },
  );

  const createForClient = useLogicalCommandMutation(
    async (input: { tenantId: string; clientId: string; profileId: string; displayName: string }, idempotencyKey) => {
      // The Profile application owns creation and initial Client association
      // as one idempotent command. A stale card cannot override its Client
      // status and authorization checks.
      await createProfile(input.tenantId, input.profileId, input.displayName, idempotencyKey, input.clientId);
      const confirmed = await getProfile(input.tenantId, input.profileId);
      if (confirmed.linkedClientId !== input.clientId) {
        throw new Error('The profile association was not confirmed.');
      }
      return { profileId: input.profileId };
    },
    {
      onSuccess: async (_receipt, input) => {
        createForm.current?.reset();
        await Promise.all([
          queryClient.invalidateQueries({ queryKey: ['operator-query', input.tenantId, 'profiles'] }),
          queryClient.invalidateQueries({ queryKey: ['client-registry', input.tenantId, input.clientId, 'profiles'] }),
          queryClient.invalidateQueries({ queryKey: ['client-registry', input.tenantId, input.clientId, 'history'] }),
          onMutated(),
        ]);
      },
      onError: async (_error, input) => {
        // The atomic command may have committed even if its ACK was lost.
        await Promise.all([
          queryClient.invalidateQueries({ queryKey: ['operator-query', input.tenantId, 'profiles'] }),
          queryClient.invalidateQueries({ queryKey: ['client-registry', input.tenantId, input.clientId, 'profiles'] }),
        ]);
      },
    },
  );

  const detach = useLogicalCommandMutation(
    (
      input: { profileId: string; expectedMetadataVersion: number; reason: string },
      idempotencyKey,
    ) => detachProfile(
      tenantId,
      input.profileId,
      {
        expectedMetadataVersion: input.expectedMetadataVersion,
        reason: input.reason,
      },
      idempotencyKey,
    ),
    { onSuccess: refreshRelationship },
  );

  const visibleProfiles = profiles.data?.pages.flatMap((page) => page.profiles) ?? [];
  const selectableProfiles = available.data?.pages.flatMap((page) => page.profiles)
    .filter((profile) => profile.linkedClientId !== clientId && profile.status !== 'DELETED' && profile.status !== 'DELETING') ?? [];
  return (
    <section className="panel full-span">
      <div className="directory-heading">
        <h2>Profiles</h2>
        <a href="#client-profile-create" className="secondary-link" onClick={() => {
          const target = globalThis.document.getElementById('client-profile-create');
          if (target instanceof HTMLDetailsElement) target.open = true;
        }}>Create profile</a>
      </div>
      {inactiveClient && (
        <p role="status">This client is {clientStatus.toLowerCase()}. Profile creation and attachment require an active client.</p>
      )}
      <details id="client-profile-create" className="relationship-tools">
        <summary>Create a profile for this client</summary>
        <p>Give the browser a name. The server creates and links it in one action.</p>
        <form
          ref={createForm}
          className="stack-form"
          onSubmit={(event: FormEvent<HTMLFormElement>) => {
            event.preventDefault();
            if (relationshipUnavailable || createForClient.isPending || createForClient.isError) return;
            const name = createName.read(new FormData(event.currentTarget));
            if (!name) return;
            createForClient.mutate({
              tenantId,
              clientId,
              profileId: `profile_${globalThis.crypto.randomUUID().replaceAll('-', '')}`,
              displayName: name,
            });
          }}
        >
          <label htmlFor={`client-profile-create-name-${clientId}`}>Profile name</label>
          <input id={`client-profile-create-name-${clientId}`} {...createName.input}
            onChange={() => {
              createName.clear();
              if (createForClient.isSuccess) createForClient.reset();
            }}
            placeholder="For example, Sales mailbox" disabled={relationshipUnavailable || createForClient.isPending || createForClient.isError} />
          {createName.feedback}
          <button type="submit" disabled={relationshipUnavailable || createForClient.isPending || createForClient.isError}>{createForClient.isPending ? 'Creating…' : 'Create profile'}</button>
        </form>
        {createForClient.data && !createForClient.error && (
          <p role="status">Profile created and linked. <a href={`/profiles/${encodeURIComponent(createForClient.data.profileId)}?tenant=${encodeURIComponent(tenantId)}`}>Open profile details</a></p>
        )}
        {createForClient.error && (
          <div role="alert">
            <p>Creation is not confirmed. Another profile will not be created until the original request is resolved.</p>
            {createForClient.variables?.input && (
              <p>Profile ID: <code>{createForClient.variables.input.profileId}</code> · <a href={`/profiles/${encodeURIComponent(createForClient.variables.input.profileId)}?tenant=${encodeURIComponent(tenantId)}`}>Inspect profile</a></p>
            )}
            <button type="button" disabled={relationshipUnavailable || createForClient.isPending} onClick={() => { void createForClient.retryLatestCommand().catch(() => undefined); }}>Retry original request</button>
          </div>
        )}
      </details>
      <button
        type="button"
        className="secondary"
        disabled={profiles.isFetching || (attachExpanded && available.isFetching)}
        onClick={() => { void Promise.all([profiles.refetch(), ...(attachExpanded ? [available.refetch()] : [])]); }}
      >
        {profiles.isFetching || (attachExpanded && available.isFetching) ? 'Refreshing profiles…' : 'Refresh profiles'}
      </button>
      <StatusMessage
        state={
          profiles.error
          ?? assign.error
          ?? detach.error
          ?? (profiles.isPending ? 'Loading attached profiles…' : null)
          ?? (assign.data
            ? assign.data.kind === 'already-linked' ? 'Profile attachment confirmed.'
              : `${assign.data.receipt.resultCode}: ${assign.data.receipt.resourceId}`
            : null)
          ?? (detach.data ? `${detach.data.resultCode}: ${detach.data.resourceId}` : null)
        }
      />
      <StatusMessage state={openError?.tenantId === tenantId && openError.clientId === clientId ? openError.error : null} />

      {!profiles.isPending && visibleProfiles.length === 0 && !profiles.error ? (
        <p>No profiles attached to this client are visible to your account. Create one here or attach an existing accessible profile below.</p>
      ) : null}

      {visibleProfiles.length > 0 && (
        <p className="muted">{visibleProfiles.length} client profile{visibleProfiles.length === 1 ? '' : 's'} loaded{profiles.hasNextPage ? ' · more available below' : ''}.</p>
      )}

      {visibleProfiles.length > 0 ? (
        <div className="stack-form">
          <div className="registry-list">
            {visibleProfiles.map((profile) => (
              <ClientProfileRow key={profile.profileId}
                tenantId={tenantId} actorId={actorId} profile={profile}
                missingActor={missingActor} detachPending={detach.isPending}
                onOpenError={(error) => setOpenError(error ? { tenantId, clientId, error } : null)}
                onDetach={(target, reason) => detach.mutateAsync({
                  profileId: target.profileId,
                  expectedMetadataVersion: target.metadataVersion,
                  reason,
                }).then(() => undefined)}
              />
            ))}
          </div>
        </div>
      ) : null}

      {profiles.hasNextPage ? (
        <button
          type="button"
          disabled={profiles.isFetchingNextPage}
          onClick={() => profiles.fetchNextPage()}
        >
          {profiles.isFetchingNextPage ? 'Loading more…' : 'Load more profiles'}
        </button>
      ) : null}

      <details className="relationship-tools" onToggle={(event) => setAttachExpanded(event.currentTarget.open)}>
      <summary>Attach existing profile</summary>
      <p>
        Select an accessible profile by name. The server separately checks profile visibility,
        current version and permission to change the client relationship.
      </p>
      <label htmlFor={`client-profile-attach-search-${clientId}`}>Search profiles</label>
      <input id={`client-profile-attach-search-${clientId}`} type="search" maxLength={80}
        value={attachSearch} onChange={(event) => setAttachSearch(event.currentTarget.value)}
        placeholder="Profile name" disabled={relationshipUnavailable || assign.isPending || assign.isError} />
      {searchTooLong && <p role="alert">Search text is too long. Use 160 UTF-8 bytes or fewer.</p>}
      <StatusMessage state={searchTooLong ? attachError : (available.error ?? (attachExpanded && !relationshipUnavailable && available.isPending ? 'Loading available profiles…' : null) ?? attachError)} />
      {attachExpanded && !searchTooLong && available.data && selectableProfiles.length === 0 && !available.hasNextPage && (
        <p>No available profiles match this search.</p>
      )}
      <form
        className="stack-form"
        onSubmit={(event: FormEvent<HTMLFormElement>) => {
          event.preventDefault();
          if (assign.isPending || assign.isError) return;
          const data = new FormData(event.currentTarget);
          const selectedId = field(data, 'profileId');
          const advancedId = field(data, 'manualProfileId');
          if (relationshipUnavailable) {
            setAttachError(inactiveClient ? 'An archived client cannot receive profile assignments.' : 'Organization access is unavailable.');
            return;
          }
          if (selectedId && advancedId && selectedId !== advancedId) {
            setAttachError('Choose one profile. Clear the advanced identifier or select the same profile.');
            return;
          }
          if (!selectedId && !advancedId) {
            setAttachError('Choose an accessible profile by name.');
            return;
          }
          setAttachError(null);
          assign.mutate({
            profileId: selectedId || advancedId,
            reason: field(data, 'reason') || 'Attached from the client card',
          });
        }}
      >
        <label htmlFor={`client-profile-attach-choice-${clientId}`}>Available profiles</label>
        <select key={search} id={`client-profile-attach-choice-${clientId}`} name="profileId" disabled={relationshipUnavailable || assign.isPending || assign.isError || searchTooLong || available.isPending || available.isError} defaultValue="">
          <option value="">Choose a profile…</option>
          {selectableProfiles.map((profile) => (
            <option key={profile.profileId} value={profile.profileId}>
              {profile.displayName} · {profile.status}{profile.linkedClientId ? ` · Assigned to ${profile.linkedClientName ?? 'another client'}` : ''}
            </option>
          ))}
        </select>
        <details className="relationship-tools">
          <summary>Advanced options</summary>
          <label htmlFor={`client-profile-attach-id-${clientId}`}>Profile ID</label>
          <input id={`client-profile-attach-id-${clientId}`} name="manualProfileId" placeholder="profile_..." disabled={relationshipUnavailable || assign.isPending || assign.isError} />
          <label htmlFor={`client-profile-attach-reason-${clientId}`}>Reason for association</label>
          <input id={`client-profile-attach-reason-${clientId}`} name="reason" maxLength={500} disabled={relationshipUnavailable || assign.isPending || assign.isError} placeholder="Optional" />
        </details>
        <button type="submit" disabled={relationshipUnavailable || assign.isPending || assign.isError}>Attach selected profile</button>
      </form>
      {assign.isError && (
        <div role="alert">
          <p>Profile attachment is not confirmed. Check the existing relationship and retry the original request, without creating another profile.</p>
          <button type="button" disabled={relationshipUnavailable || assign.isPending}
            onClick={() => { void assign.retryLatestCommand().catch(() => undefined); }}>Retry same attachment</button>
        </div>
      )}
      {available.hasNextPage && (
        <button type="button" disabled={available.isFetchingNextPage} onClick={() => { void available.fetchNextPage(); }}>
          {available.isFetchingNextPage ? 'Loading more available profiles…' : 'Load more available profiles'}
        </button>
      )}
      </details>
    </section>
  );
}
