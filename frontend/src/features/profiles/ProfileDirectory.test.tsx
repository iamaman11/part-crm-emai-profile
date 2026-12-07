import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { useState } from 'react';
import { act, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import { TenantProvider } from '../../app/TenantContext';
import { dispatchBrowserProfileOpen, getCoordinator, getProfile, listProfiles } from './api';
import type { ProfileListPageDto } from './api';
import { ApiProblem } from '../../shared/api/openapi-runtime';
import { ProfileDirectory, type ProfileDirectoryFilters } from './ProfileDirectory';
import { reconcileObservedProfile } from './useProfileObservation';

vi.mock('./api', () => ({ listProfiles: vi.fn(), getProfile: vi.fn(), getCoordinator: vi.fn(), dispatchBrowserProfileOpen: vi.fn() }));

const mockedListProfiles = vi.mocked(listProfiles);
const mockedGetProfile = vi.mocked(getProfile);
const mockedOpen = vi.mocked(dispatchBrowserProfileOpen);

type TenantContextsLoader = NonNullable<Parameters<typeof TenantProvider>[0]['loadTenantContexts']>;

function renderDirectory(loadTenantContexts: TenantContextsLoader, onSelect = vi.fn()) {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  function Directory() {
    const [filters, setFilters] = useState<ProfileDirectoryFilters>({ search: '', status: 'ACTIVE' });
    return <ProfileDirectory onSelect={onSelect} filters={filters} onFiltersChange={setFilters} />;
  }
  return render(
    <QueryClientProvider client={client}>
      <TenantProvider loadTenantContexts={loadTenantContexts}>
        <Directory />
      </TenantProvider>
    </QueryClientProvider>,
  );
}

describe('ProfileDirectory tenant bootstrap boundary', () => {
  beforeEach(() => {
    vi.resetAllMocks();
    window.history.replaceState(null, '', '/profiles');
    mockedGetProfile.mockImplementation(async (_tenant, profileId) => ({
      profileId, displayName: profileId, status: 'READY', version: 1,
      metadataVersion: 1, activeGenerationId: null, linkedClientId: null, canOperate: true,
    }));
  });

  it('never pairs a previous client name with a newly observed assignment', () => {
    const listed: ProfileListPageDto['profiles'][number] = {
      profileId: 'profile_test', displayName: 'Test', status: 'READY', version: 1, metadataVersion: 1,
      linkedClientId: 'client_old', linkedClientName: 'Old client', activeGenerationId: null, canOperate: true,
    };
    const latest = { ...listed, linkedClientId: 'client_new', metadataVersion: 2 };
    expect(reconcileObservedProfile(listed, latest).linkedClientName).toBeNull();
    expect(reconcileObservedProfile(listed, { ...latest, linkedClientId: null }).linkedClientName).toBeNull();
  });

  it('does not start a tenant-scoped profile request while tenant authorization is unresolved', async () => {
    renderDirectory(() => new Promise(() => undefined));

    expect(await screen.findByText('Select an authorized organization before loading profiles.')).toBeTruthy();
    expect(mockedListProfiles).not.toHaveBeenCalled();
  });

  it('requests deleted profiles only through the server status filter', async () => {
    const active: ProfileListPageDto['profiles'][number] =
        {
          profileId: 'profile_active_test',
          displayName: 'Test profile_active_test',
          status: 'READY',
          version: 2, metadataVersion: 2,
          linkedClientId: null,
          activeGenerationId: 'generation_active_test',
          canOperate: true,
        };
    const deleted: ProfileListPageDto['profiles'][number] =
        {
          profileId: 'profile_deleted_test',
          displayName: 'Test profile_deleted_test',
          status: 'DELETED',
          version: 3, metadataVersion: 3,
          linkedClientId: null,
          activeGenerationId: null,
          canOperate: false,
        };
    mockedListProfiles.mockImplementation(async (_tenant, _signal, _cursor, _limit, filter) => ({
      profiles: filter?.status === 'DELETED' ? [deleted] : [active], nextCursor: null,
    }));

    renderDirectory(async () => ({
      tenants: [{
        tenantId: 'tenant_01JAUTH',
        displayName: 'Authorized organization',
        actorId: 'actor_01JAUTH',
        role: 'TENANT_OWNER',
      }],
    }));

    expect(await screen.findByRole('button', { name: 'Test profile_active_test' })).toBeTruthy();
    expect(screen.queryByRole('button', { name: 'Test profile_deleted_test' })).toBeNull();
    fireEvent.change(screen.getByRole('combobox', { name: 'Filter profiles by status' }), { target: { value: 'DELETED' } });
    expect(await screen.findByRole('button', { name: 'Test profile_deleted_test' })).toBeTruthy();
    expect(screen.queryByRole('button', { name: 'Test profile_active_test' })).toBeNull();
    expect(mockedListProfiles.mock.calls[1]?.[4]).toEqual({ search: '', status: 'DELETED' });
    fireEvent.change(screen.getByRole('combobox', { name: 'Filter profiles by status' }), { target: { value: 'ACTIVE' } });
    expect(await screen.findByRole('button', { name: 'Test profile_active_test' })).toBeTruthy();
  });

  it('shows a server-backed empty state without offering an absent cursor', async () => {
    mockedListProfiles.mockResolvedValue({ profiles: [], nextCursor: null });

    renderDirectory(async () => ({
      tenants: [{
        tenantId: 'tenant_01JAUTH',
        displayName: 'Authorized organization',
        actorId: 'actor_01JAUTH',
        role: 'TENANT_OWNER',
      }],
    }));

    expect(await screen.findByText('No active profiles are visible in this organization.')).toBeTruthy();
    expect(screen.queryByRole('button', { name: 'Show more profiles' })).toBeNull();
    expect(mockedListProfiles.mock.calls[0]?.[4]).toEqual({ search: '', status: 'ACTIVE' });
  });

  it('loads a matching profile beyond the first server page using the same filter and cursor', async () => {
    mockedListProfiles.mockImplementation(async (_tenantId, _signal, cursor) => {
      if (cursor === 'next_test_page') {
        return {
          profiles: [{
            profileId: 'profile_page_two_ready',
            displayName: 'Test profile_page_two_ready',
            status: 'READY',
            version: 4, metadataVersion: 4,
            linkedClientId: null,
            activeGenerationId: 'generation_page_two',
            canOperate: true,
          }],
          nextCursor: null,
        };
      }
      return {
        profiles: [{
          profileId: 'profile_page_one_ready',
          displayName: 'Test profile_page_one_ready',
          status: 'READY',
          version: 3, metadataVersion: 3,
          linkedClientId: null,
          activeGenerationId: null,
          canOperate: true,
        }],
        nextCursor: 'next_test_page',
      };
    });

    renderDirectory(async () => ({
      tenants: [{
        tenantId: 'tenant_01JAUTH',
        displayName: 'Authorized organization',
        actorId: 'actor_01JAUTH',
        role: 'MEMBER',
      }],
    }));

    expect(await screen.findByRole('button', { name: 'Test profile_page_one_ready' })).toBeTruthy();
    fireEvent.click(screen.getByRole('button', { name: 'Show more profiles' }));
    expect(await screen.findByRole('button', { name: 'Test profile_page_two_ready' })).toBeTruthy();
    expect(screen.queryByRole('button', { name: 'Show more profiles' })).toBeNull();
    expect(mockedListProfiles).toHaveBeenCalledTimes(2);
    expect(mockedListProfiles.mock.calls[1]?.[2]).toBe('next_test_page');
    expect(mockedListProfiles.mock.calls[1]?.[4]).toEqual({ search: '', status: 'ACTIVE' });
  });

  it('keeps already loaded profiles visible after a later page fails', async () => {
    mockedListProfiles.mockImplementation(async (_tenantId, _signal, cursor) => {
      if (cursor === 'next_test_page') throw new Error('temporary page read failure');
      return {
        profiles: [{
          profileId: 'profile_page_one_ready',
          displayName: 'Test profile_page_one_ready',
          status: 'READY',
          version: 2, metadataVersion: 2,
          linkedClientId: null,
          activeGenerationId: 'generation_page_one',
          canOperate: true,
        }],
        nextCursor: 'next_test_page',
      };
    });

    renderDirectory(async () => ({
      tenants: [{
        tenantId: 'tenant_01JAUTH',
        displayName: 'Authorized organization',
        actorId: 'actor_01JAUTH',
        role: 'MEMBER',
      }],
    }));

    expect(await screen.findByRole('button', { name: 'Test profile_page_one_ready' })).toBeTruthy();
    fireEvent.click(screen.getByRole('button', { name: 'Show more profiles' }));
    await waitFor(() => expect(mockedListProfiles).toHaveBeenCalledTimes(2));
    expect(screen.getByRole('button', { name: 'Test profile_page_one_ready' })).toBeTruthy();
    expect(screen.getByRole('button', { name: 'Show more profiles' })).toBeTruthy();
  });

  it('starts the profile request only after exactly one authorized tenant resolves', async () => {
    mockedListProfiles.mockResolvedValue({ profiles: [], nextCursor: null });

    renderDirectory(async () => ({
      tenants: [
        {
          tenantId: 'tenant_01JAUTH',
          displayName: 'Authorized organization',
          actorId: 'actor_01JAUTH',
          role: 'MEMBER',
        },
      ],
    }));

    await waitFor(() => expect(mockedListProfiles).toHaveBeenCalledTimes(1));
    expect(mockedListProfiles.mock.calls[0]?.[0]).toBe('tenant_01JAUTH');
  });

  it('only links a client name when the server separately authorizes that client', async () => {
    mockedListProfiles.mockResolvedValue({ profiles: [
      { profileId: 'profile_visible_client', displayName: 'Sales browser', status: 'READY',
        version: 2, metadataVersion: 1, linkedClientId: 'client_visible',
        linkedClientName: 'Sales team', activeGenerationId: null, canOperate: true },
      { profileId: 'profile_restricted_client', displayName: 'Private browser', status: 'READY',
        version: 2, metadataVersion: 1, linkedClientId: 'client_restricted',
        linkedClientName: null, activeGenerationId: null, canOperate: true },
    ], nextCursor: null });
    renderDirectory(async () => ({ tenants: [{
      tenantId: 'tenant_01JAUTH', displayName: 'Organization', actorId: 'actor_01JAUTH', role: 'MEMBER',
    }] }));

    const visible = await screen.findByRole('row', { name: /Sales browser/ });
    expect(within(visible).getByRole('link', { name: 'Sales team' }).getAttribute('href'))
      .toBe('/clients/client_visible?tenant=tenant_01JAUTH');
    const restricted = screen.getByRole('row', { name: /Private browser/ });
    expect(within(restricted).getByText('Restricted client')).toBeTruthy();
    expect(within(restricted).queryByRole('link')).toBeNull();
    expect(restricted.textContent).not.toContain('client_restricted');
    expect(screen.queryByRole('button', { name: 'View details' })).toBeNull();
  });

  it('opens DRAFT and READY profiles directly from their list rows with the existing native URI owner', async () => {
    mockedListProfiles.mockResolvedValue({
      profiles: [
        { profileId: 'profile_draft_click', displayName: 'Draft browser', status: 'DRAFT', version: 4,
          metadataVersion: 2, linkedClientId: null, activeGenerationId: null, canOperate: true },
        { profileId: 'profile_ready_click', displayName: 'Ready browser', status: 'READY', version: 7,
          metadataVersion: 3, linkedClientId: null, activeGenerationId: 'generation_ready', canOperate: true },
      ],
      nextCursor: null,
    });
    const onSelect = vi.fn();
    renderDirectory(async () => ({ tenants: [{
      tenantId: 'tenant_01JAUTH', displayName: 'Organization', actorId: 'actor_01JAUTH', role: 'MEMBER',
    }] }), onSelect);

    fireEvent.click(await screen.findByRole('button', { name: 'Open browser for Draft browser' }));
    expect(mockedOpen).toHaveBeenNthCalledWith(1, 'tenant_01JAUTH', 'actor_01JAUTH', 'profile_draft_click', 4, 'DRAFT');
    fireEvent.click(screen.getByRole('button', { name: 'Open browser for Ready browser' }));
    expect(mockedOpen).toHaveBeenNthCalledWith(2, 'tenant_01JAUTH', 'actor_01JAUTH', 'profile_ready_click', 7, 'READY');
    expect(screen.getByText('Open requested. The first launch can take more than a minute.')).toBeTruthy();
    expect(screen.getByText('Open requested. Look for the browser window.')).toBeTruthy();
    expect(screen.queryByRole('button', { name: 'Copy diagnostics' })).toBeNull();
    expect(screen.queryByRole('button', { name: /Save status/ })).toBeNull();
    expect(mockedOpen).toHaveBeenCalledTimes(2);
    expect(mockedListProfiles).toHaveBeenCalledTimes(1);
    expect(onSelect).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole('button', { name: 'Draft browser' }));
    expect(onSelect).toHaveBeenCalledWith('profile_draft_click');
  });

  it('searches all authorized profiles on the server and filters without dispatching Open', async () => {
    const items: ProfileListPageDto['profiles'] = [
        { profileId: 'profile_sales', displayName: 'Sales browser', status: 'READY', version: 2,
          metadataVersion: 2, linkedClientId: 'client_sales', activeGenerationId: null, canOperate: true },
        { profileId: 'profile_review', displayName: 'Review browser', status: 'DIRTY_LOCAL', version: 5,
          metadataVersion: 3, linkedClientId: null, activeGenerationId: null, canOperate: true },
      ];
    mockedListProfiles.mockImplementation(async (_tenant, _signal, _cursor, _limit, filter) => ({
      profiles: items.filter((profile) => (!filter?.search || profile.displayName.toLowerCase().includes(filter.search.toLowerCase()))
        && (filter?.status !== 'ATTENTION' || profile.status === 'DIRTY_LOCAL')),
      nextCursor: null,
    }));
    renderDirectory(async () => ({ tenants: [{
      tenantId: 'tenant_01JAUTH', displayName: 'Organization', actorId: 'actor_01JAUTH', role: 'MEMBER',
    }] }));

    expect(await screen.findByText('Sales browser')).toBeTruthy();
    expect(screen.getByText('Review browser')).toBeTruthy();
    fireEvent.change(screen.getByRole('searchbox', { name: 'Search profiles' }), { target: { value: 'Sales' } });
    await waitFor(() => expect(mockedListProfiles.mock.lastCall?.[4]).toEqual({ search: 'Sales', status: 'ACTIVE' }));
    expect(await screen.findByText('Sales browser')).toBeTruthy();
    await waitFor(() => expect(screen.queryByText('Review browser')).toBeNull());
    fireEvent.change(screen.getByRole('searchbox'), { target: { value: '' } });
    fireEvent.change(screen.getByRole('combobox', { name: 'Filter profiles by status' }), { target: { value: 'ATTENTION' } });
    await waitFor(() => expect(mockedListProfiles.mock.lastCall?.[4]).toEqual({ search: '', status: 'ATTENTION' }));
    expect(await screen.findByText('Review browser')).toBeTruthy();
    expect(screen.queryByText('Sales browser')).toBeNull();
    expect(mockedOpen).not.toHaveBeenCalled();
  });

  it('disables direct Open for viewer grants and non-launchable or deleted lifecycle states', async () => {
    const items: ProfileListPageDto['profiles'] = [
        { profileId: 'profile_viewer_only', displayName: 'Viewer only', status: 'READY', version: 3,
          metadataVersion: 3, linkedClientId: null, activeGenerationId: null, canOperate: false },
        { profileId: 'profile_suspended', displayName: 'Suspended browser', status: 'SUSPENDED', version: 8,
          metadataVersion: 3, linkedClientId: null, activeGenerationId: null, canOperate: true },
        { profileId: 'profile_deleted', displayName: 'Deleted browser', status: 'DELETED', version: 9,
          metadataVersion: 5, linkedClientId: null, activeGenerationId: null, canOperate: true },
      ];
    mockedListProfiles.mockImplementation(async (_tenant, _signal, _cursor, _limit, filter) => ({
      profiles: filter?.status === 'DELETED' ? [items[2]!] : items.slice(0, 2), nextCursor: null,
    }));
    renderDirectory(async () => ({ tenants: [{
      tenantId: 'tenant_01JAUTH', displayName: 'Organization', actorId: 'actor_01JAUTH', role: 'MEMBER',
    }] }));

    const viewer = await screen.findByRole('button', { name: 'Open browser for Viewer only' }) as HTMLButtonElement;
    const suspended = screen.getByRole('button', { name: 'Open browser for Suspended browser' }) as HTMLButtonElement;
    expect(viewer.disabled).toBe(true);
    expect(viewer.title).toContain('Operator permission');
    expect(screen.getByText('Operator permission is required.')).toBeTruthy();
    expect(suspended.disabled).toBe(true);
    expect(suspended.title).toContain('SUSPENDED');
    expect(screen.getByText('Cannot open a SUSPENDED profile.')).toBeTruthy();
    expect(screen.queryByRole('button', { name: 'Open browser for Deleted browser' })).toBeNull();
    fireEvent.change(screen.getByRole('combobox', { name: 'Filter profiles by status' }), { target: { value: 'DELETED' } });
    expect((await screen.findByRole('button', { name: 'Open browser for Deleted browser' }) as HTMLButtonElement).disabled).toBe(true);
    expect(mockedOpen).not.toHaveBeenCalled();
  });

  it('shows a safe handoff failure without claiming an Open or retrying the native command', async () => {
    mockedListProfiles.mockResolvedValue({ profiles: [{
      profileId: 'profile_handoff_fail', displayName: 'Failed handoff', status: 'READY', version: 10,
      metadataVersion: 3, linkedClientId: null, activeGenerationId: null, canOperate: true,
    }], nextCursor: null });
    mockedOpen.mockImplementationOnce(() => { throw new Error('sensitive native details'); });
    renderDirectory(async () => ({ tenants: [{
      tenantId: 'tenant_01JAUTH', displayName: 'Organization', actorId: 'actor_01JAUTH', role: 'TENANT_OWNER',
    }] }));

    fireEvent.click(await screen.findByRole('button', { name: 'Open browser for Failed handoff' }));
    expect(mockedOpen).toHaveBeenCalledTimes(1);
    expect(screen.queryByText(/Open requested. The first launch can take more than a minute/)).toBeNull();
    expect((await screen.findByRole('alert')).textContent).toContain('Could not hand off Failed handoff');
    expect(screen.queryByText(/sensitive native details/)).toBeNull();
  });

  it('only watches the clicked row and does not confuse an older cloud copy with this Open saving', async () => {
    mockedListProfiles.mockResolvedValue({ profiles: [
      { profileId: 'profile_observed', displayName: 'Observed browser', status: 'READY', version: 5,
        metadataVersion: 2, linkedClientId: null, activeGenerationId: 'generation_before', canOperate: true },
      { profileId: 'profile_unobserved', displayName: 'Other browser', status: 'READY', version: 5,
        metadataVersion: 2, linkedClientId: null, activeGenerationId: 'generation_other', canOperate: true },
    ], nextCursor: null });
    mockedGetProfile.mockImplementation(async (_tenant, profileId) => ({
      profileId, displayName: profileId, status: 'READY', version: 6, metadataVersion: 3,
      linkedClientId: null, activeGenerationId: 'generation_before', canOperate: true,
    }));
    renderDirectory(async () => ({ tenants: [{
      tenantId: 'tenant_01JAUTH', displayName: 'Organization', actorId: 'actor_01JAUTH', role: 'MEMBER',
    }] }));
    fireEvent.click(await screen.findByRole('button', { name: 'Open browser for Observed browser' }));
    await waitFor(() => expect(mockedGetProfile).toHaveBeenCalledTimes(1));
    expect(mockedGetProfile).toHaveBeenCalledWith('tenant_01JAUTH', 'profile_observed');
    expect(screen.getByText('Previous cloud copy available. Waiting for a profile update.')).toBeTruthy();
    expect(screen.queryByRole('button', { name: /Check status for/ })).toBeNull();
    expect(screen.queryByText(/New cloud copy confirmed/)).toBeNull();
    expect(mockedOpen).toHaveBeenCalledTimes(1);
    expect(mockedGetProfile).toHaveBeenCalledTimes(1);
    expect(screen.queryByText(/New cloud copy confirmed/)).toBeNull();
  });

  it('reports the first cloud pointer safely and never attributes it to the just-opened browser', async () => {
    mockedListProfiles.mockResolvedValue({ profiles: [{
      profileId: 'profile_first_cloud', displayName: 'Fresh browser', status: 'DRAFT', version: 1,
      metadataVersion: 1, linkedClientId: null, activeGenerationId: null, canOperate: true,
    }], nextCursor: null });
    mockedGetProfile.mockResolvedValue({
      profileId: 'profile_first_cloud', displayName: 'Fresh browser', status: 'READY', version: 2,
      metadataVersion: 1, linkedClientId: null, activeGenerationId: 'generation_first_cloud', canOperate: true,
    });
    vi.mocked(getCoordinator).mockResolvedValue({
      outcome: 'snapshot', version: 3, sequence: 2, replayed: false,
      fencing_token: null, epoch: null,
      projection: {
        tenant_id: 'tenant_01JAUTH', profile_id: 'profile_first_cloud', status: 'idle',
        version: 3, sequence: 2, next_epoch: 2, active_session_id: null,
        active_device_id: null, active_epoch: null, idle_expires_at_ms: null,
        hard_expires_at_ms: null, drain_deadline_ms: null,
        pending_launch_intent_id: null, pending_intent_expires_at_ms: null,
      },
    });
    renderDirectory(async () => ({ tenants: [{
      tenantId: 'tenant_01JAUTH', displayName: 'Organization', actorId: 'actor_01JAUTH', role: 'MEMBER',
    }] }));
    fireEvent.click(await screen.findByRole('button', { name: 'Open browser for Fresh browser' }));
    expect(await screen.findByText('Cloud copy available. The saving browser session is not confirmed.')).toBeTruthy();
    const profileRow = screen.getByRole('row', { name: /Fresh browser/ });
    expect(within(profileRow).getByText('Ready')).toBeTruthy();
    expect(within(profileRow).queryByText('Draft')).toBeNull();
    expect(mockedOpen).toHaveBeenCalledTimes(1);
    expect(screen.queryByText(/New cloud copy confirmed/)).toBeNull();
    fireEvent.click(screen.getByRole('button', { name: 'Open browser for Fresh browser' }));
    expect(mockedOpen).toHaveBeenNthCalledWith(2, 'tenant_01JAUTH', 'actor_01JAUTH', 'profile_first_cloud', 2, 'READY');
  });

  it('uses a fresh operator verdict to disable Open, without replaying the old row command', async () => {
    mockedListProfiles.mockResolvedValue({ profiles: [{
      profileId: 'profile_permission_changed', displayName: 'Restricted browser', status: 'READY', version: 3,
      metadataVersion: 2, linkedClientId: null, activeGenerationId: 'generation_before', canOperate: true,
    }], nextCursor: null });
    mockedGetProfile.mockResolvedValue({
      profileId: 'profile_permission_changed', displayName: 'Restricted browser', status: 'READY', version: 3,
      metadataVersion: 2, linkedClientId: null, activeGenerationId: 'generation_before', canOperate: false,
    });
    renderDirectory(async () => ({ tenants: [{
      tenantId: 'tenant_01JAUTH', displayName: 'Organization', actorId: 'actor_01JAUTH', role: 'MEMBER',
    }] }));

    const open = await screen.findByRole('button', { name: 'Open browser for Restricted browser' }) as HTMLButtonElement;
    fireEvent.click(open);
    expect(await screen.findByText('Operator permission is required.')).toBeTruthy();
    expect(open.disabled).toBe(true);
    fireEvent.click(open);
    expect(mockedOpen).toHaveBeenCalledTimes(1);
  });

  it('ignores a readback older than the listed version when preparing another Open', async () => {
    mockedListProfiles.mockResolvedValue({ profiles: [{
      profileId: 'profile_stale_read', displayName: 'Versioned browser', status: 'DRAFT', version: 4,
      metadataVersion: 3, linkedClientId: null, activeGenerationId: null, canOperate: true,
    }], nextCursor: null });
    mockedGetProfile.mockResolvedValue({
      profileId: 'profile_stale_read', displayName: 'Outdated browser', status: 'READY', version: 3,
      metadataVersion: 2, linkedClientId: null, activeGenerationId: 'generation_outdated', canOperate: true,
    });
    renderDirectory(async () => ({ tenants: [{
      tenantId: 'tenant_01JAUTH', displayName: 'Organization', actorId: 'actor_01JAUTH', role: 'MEMBER',
    }] }));

    const open = await screen.findByRole('button', { name: 'Open browser for Versioned browser' });
    vi.useFakeTimers();
    try {
      fireEvent.click(open);
      await act(async () => { await vi.advanceTimersByTimeAsync(75_001); });
      expect((open as HTMLButtonElement).disabled).toBe(true);
      expect(screen.queryByRole('button', { name: 'Retry opening Versioned browser' })).toBeNull();
      expect(mockedOpen).toHaveBeenCalledTimes(1);
      await act(async () => { await vi.advanceTimersByTimeAsync(105_000); });
      expect(mockedGetProfile.mock.calls.length).toBeGreaterThan(1);
      expect(screen.getByText('Draft')).toBeTruthy();
      expect(screen.queryByText('Outdated browser')).toBeNull();
      fireEvent.click(screen.getByRole('button', { name: 'Retry opening Versioned browser' }));
      expect(mockedOpen).toHaveBeenNthCalledWith(2, 'tenant_01JAUTH', 'actor_01JAUTH', 'profile_stale_read', 4, 'DRAFT');
    } finally {
      vi.useRealTimers();
    }
  });

  it('stops automatic status reads on revoked access while retaining the last known state', async () => {
    mockedListProfiles.mockResolvedValue({ profiles: [{
      profileId: 'profile_revoked', displayName: 'Revoked browser', status: 'READY', version: 3,
      metadataVersion: 2, linkedClientId: null, activeGenerationId: 'generation_before', canOperate: true,
    }], nextCursor: null });
    mockedGetProfile.mockRejectedValue(new ApiProblem({
      type: 'about:blank', title: 'Not found', status: 404, code: 'not_found', correlation_id: 'corr_test',
    }));
    renderDirectory(async () => ({ tenants: [{
      tenantId: 'tenant_01JAUTH', displayName: 'Organization', actorId: 'actor_01JAUTH', role: 'MEMBER',
    }] }));
    fireEvent.click(await screen.findByRole('button', { name: 'Open browser for Revoked browser' }));
    expect(await screen.findByText('Profile access is no longer available. Automatic checks stopped.')).toBeTruthy();
    expect(within(screen.getByRole('row', { name: /Revoked browser/ })).getByText('Ready')).toBeTruthy();
    expect(mockedGetProfile).toHaveBeenCalledTimes(1);
    await act(async () => { fireEvent.focus(window); await Promise.resolve(); });
    expect(mockedGetProfile).toHaveBeenCalledTimes(1);
  });
});
