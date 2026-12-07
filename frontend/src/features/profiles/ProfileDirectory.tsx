import { useInfiniteQuery } from '@tanstack/react-query';
import { useDeferredValue, useState } from 'react';
import { useTenant } from '../../app/TenantContext';
import { dispatchBrowserProfileOpen, listProfiles, type ProfileDirectoryStatus, type ProfileListPageDto } from './api';
import { ProfileOpenAction } from './ProfileOpenAction';
import { reconcileObservedProfile, useProfileObservation } from './useProfileObservation';
import { StatusMessage } from '../../shared/ui/StatusMessage';
import { StatusBadge } from '../../shared/ui/StatusBadge';

type ListedProfile = ProfileListPageDto['profiles'][number];

export interface ProfileDirectoryFilters {
  search: string;
  status: ProfileDirectoryStatus;
}

function ProfileDirectoryRow({ tenantId, actorId, profile, selected, onSelect, onOpenError }: {
  tenantId: string;
  actorId: string | null;
  profile: ListedProfile;
  selected: boolean;
  onSelect: (profileId: string) => void;
  onOpenError: (error: Error | null) => void;
}) {
  // One observer owns both the visible status and the native Open arguments.
  const observation = useProfileObservation({ tenantId, profile });
  const current = reconcileObservedProfile(profile, observation.latestProfile);

  return (
    <tr aria-current={selected ? 'true' : undefined}>
      <td><button className="profile-name-link" type="button" onClick={() => onSelect(current.profileId)}>{current.displayName}</button></td>
      <td>{current.linkedClientName && current.linkedClientId
        ? <a href={`/clients/${encodeURIComponent(current.linkedClientId)}?tenant=${encodeURIComponent(tenantId)}`}>{current.linkedClientName}</a>
        : <span className="muted">{current.linkedClientId ? 'Restricted client' : 'Unassigned'}</span>}</td>
      <td><StatusBadge status={current.status} /></td>
      <td><div className="profile-row-actions">
        <ProfileOpenAction
          compact
          tenantId={tenantId}
          actorId={actorId}
          profile={current}
          observation={observation}
          dispatchOpen={dispatchBrowserProfileOpen}
          onError={onOpenError}
        />
      </div></td>
    </tr>
  );
}

export function ProfileDirectory({
  selectedProfileId,
  onSelect,
  filters,
  onFiltersChange,
}: {
  selectedProfileId?: string | null;
  onSelect: (profileId: string) => void;
  filters: ProfileDirectoryFilters;
  onFiltersChange: (filters: ProfileDirectoryFilters) => void;
}) {
  const { tenantId, contexts } = useTenant();
  const activeTenant = contexts.find((context) => context.tenantId === tenantId);
  const { search, status: statusFilter } = filters;
  const deferredSearch = useDeferredValue(search.trim());
  const searchExceedsServerBound = new TextEncoder().encode(deferredSearch).byteLength > 160;
  const query = useInfiniteQuery({
    queryKey: ['operator-query', tenantId, 'profiles', 'directory', deferredSearch, statusFilter],
    queryFn: ({ signal, pageParam }) => listProfiles(tenantId, signal, pageParam, 50, {
      search: deferredSearch, status: statusFilter,
    }),
    initialPageParam: null as string | null,
    getNextPageParam: (lastPage) => lastPage.nextCursor ?? undefined,
    enabled: tenantId.length > 0 && !searchExceedsServerBound,
  });
  const [openError, setOpenError] = useState<{ tenantId: string; error: Error } | null>(null);
  const profiles = query.data?.pages.flatMap((page) => page.profiles) ?? [];

  if (!tenantId) {
    return <section className="panel full-span" aria-labelledby="profile-directory-title"><h2 id="profile-directory-title">Profiles</h2><p>Select an authorized organization before loading profiles.</p></section>;
  }

  return (
    <section className="panel full-span" aria-labelledby="profile-directory-title">
      <div className="directory-heading">
        <h2 id="profile-directory-title">Profiles</h2>
        <a className="primary-link" href="#create-profile">Create profile</a>
      </div>
      <div className="list-toolbar">
        <label className="search-field">Search profiles
          <input type="search" maxLength={80} value={search} onChange={(event) => onFiltersChange({ ...filters, search: event.target.value })} placeholder="Profile name" />
        </label>
        <label>Status
          <select aria-label="Filter profiles by status" value={statusFilter} onChange={(event) => onFiltersChange({ ...filters, status: event.target.value as ProfileDirectoryStatus })}>
            <option value="ACTIVE">Active profiles</option><option value="READY">Ready</option><option value="IN_USE">In use</option><option value="ATTENTION">Needs attention</option><option value="DELETED">Deleted</option><option value="ALL">All profiles</option>
          </select>
        </label>
      </div>
      {searchExceedsServerBound && <p role="alert">Search text is too long. Use 160 UTF-8 bytes or fewer.</p>}
      <StatusMessage state={searchExceedsServerBound ? null : (query.error ?? (query.isPending ? 'Loading visible profiles…' : null))} />
      <StatusMessage state={openError?.tenantId === tenantId ? openError.error : null} />
      {!query.isPending && query.data && profiles.length === 0 && (
        <p>{deferredSearch || statusFilter !== 'ACTIVE'
          ? 'No profiles match this search and status. Change the filters to see other accessible profiles.'
          : 'No active profiles are visible in this organization.'}</p>
      )}
      {profiles.length > 0 && (
        <div className="table-scroll">
          <table className="profile-directory-table">
            <thead>
              <tr>
                <th scope="col">Profile</th>
                <th scope="col">Client</th>
                <th scope="col">Status</th>
                <th scope="col">Action</th>
              </tr>
            </thead>
            <tbody>
              {profiles.map((profile) => (
                <ProfileDirectoryRow key={profile.profileId}
                  tenantId={tenantId}
                  actorId={activeTenant?.actorId ?? null}
                  profile={profile}
                  selected={profile.profileId === selectedProfileId}
                  onSelect={onSelect}
                  onOpenError={(error) => setOpenError(error ? { tenantId, error } : null)}
                />
              ))}
            </tbody>
          </table>
        </div>
      )}
      {query.hasNextPage && (
        <button type="button" disabled={query.isFetchingNextPage} onClick={() => { void query.fetchNextPage(); }}>
          {query.isFetchingNextPage ? 'Loading more profiles…' : 'Show more profiles'}
        </button>
      )}
    </section>
  );
}
