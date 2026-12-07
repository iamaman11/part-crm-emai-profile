import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { fireEvent, render, screen, waitFor } from '@testing-library/react';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import { TenantProvider } from '../../app/TenantContext';
import { acceptInvitation, createInvitation, listMembers, updateMembershipStatus } from './api';
import { UsersPage } from './route';

vi.mock('./api', async (loadOriginal) => ({
  ...await loadOriginal<typeof import('./api')>(),
  listMembers: vi.fn(),
  createInvitation: vi.fn(),
  acceptInvitation: vi.fn(),
  updateMembershipStatus: vi.fn(),
}));

const mockedListMembers = vi.mocked(listMembers);

function renderUsers(role: 'TENANT_OWNER' | 'MEMBER') {
  const query = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  return render(
    <QueryClientProvider client={query}>
      <TenantProvider loadTenantContexts={async () => ({
        tenants: [{
          tenantId: 'tenant_01JAUTH',
          displayName: 'Disposable team',
          actorId: 'actor_01JAUTH',
          role,
        }],
      })}>
        <UsersPage />
      </TenantProvider>
    </QueryClientProvider>,
  );
}

describe('Users scope after physical Windows audit', () => {
  beforeEach(() => {
    vi.clearAllMocks();
    window.history.replaceState(null, '', '/users');
    mockedListMembers.mockResolvedValue({ members: [], nextCursor: null });
  });

  it('does not expose owner ceremonies and HMAC/version inputs to regular members', async () => {
    renderUsers('MEMBER');
    await waitFor(() => expect(mockedListMembers).toHaveBeenCalledTimes(1));
    expect(screen.getByText(/This view is read-only/)).toBeTruthy();
    expect(screen.queryByLabelText('Invited contact HMAC')).toBeNull();
    expect(screen.queryByRole('button', { name: 'Transfer owner' })).toBeNull();
    expect(screen.queryByText('Advanced owner operations')).toBeNull();
  });

  it('creates an email-bound invitation without a manually entered version or proof', async () => {
    vi.mocked(createInvitation).mockResolvedValue({
      resourceId: 'invitation_fixture', resultCode: 'created', aggregateVersion: 2,
    });
    renderUsers('TENANT_OWNER');
    await waitFor(() => expect(mockedListMembers).toHaveBeenCalledTimes(1));
    expect(screen.getByRole('heading', { name: 'Advanced owner operations' })).toBeTruthy();
    expect(screen.queryByLabelText('Invited contact HMAC')).toBeNull();
    fireEvent.change(screen.getByLabelText('Email address'), { target: { value: 'invitee@example.test' } });
    fireEvent.click(screen.getByRole('button', { name: 'Create invitation' }));
    const link = await screen.findByLabelText('Invitation link') as HTMLInputElement;
    expect(new URL(link.value).hash).toBe('#tenant=tenant_01JAUTH&invitation=invitation_fixture');
    expect(vi.mocked(createInvitation)).toHaveBeenCalledWith(
      'tenant_01JAUTH',
      { invitationId: expect.stringMatching(/^invitation_/), invitedEmail: 'invitee@example.test', expiresAtMs: expect.any(Number) },
      expect.any(String),
    );
  });

  it('lets the recipient accept their linked invitation without supplying identity or actor IDs', async () => {
    window.history.replaceState(null, '', '/users#tenant=tenant_01JAUTH&invitation=invitation_fixture');
    vi.mocked(acceptInvitation).mockRejectedValueOnce(new Error('Unconfirmed response')).mockResolvedValueOnce({
      resourceId: 'actor_invited', resultCode: 'accepted', aggregateVersion: 1,
    });
    renderUsers('MEMBER');
    fireEvent.click(await screen.findByRole('button', { name: 'Accept invitation' }));
    fireEvent.click(await screen.findByRole('button', { name: 'Retry acceptance' }));
    expect(await screen.findByRole('link', { name: 'Open workspace' })).toBeTruthy();
    expect(vi.mocked(acceptInvitation)).toHaveBeenCalledWith('tenant_01JAUTH', 'invitation_fixture', expect.any(String));
    expect(vi.mocked(acceptInvitation).mock.calls[1]).toEqual(vi.mocked(acceptInvitation).mock.calls[0]);
    expect(mockedListMembers).not.toHaveBeenCalled();
  });

  it('loads the next authorized member page and keeps the first page visible', async () => {
    mockedListMembers.mockResolvedValueOnce({
      members: [{ actorId: 'actor_first', role: 'MEMBER', status: 'ACTIVE' }],
      nextCursor: 'cursor_next',
    }).mockResolvedValueOnce({
      members: [{ actorId: 'actor_next', role: 'MEMBER', status: 'SUSPENDED' }],
      nextCursor: null,
    });

    renderUsers('TENANT_OWNER');
    fireEvent.click(await screen.findByRole('button', { name: 'Load more members' }));
    await screen.findByText('actor_next');
    expect(screen.getByText('actor_first')).toBeTruthy();
    expect(mockedListMembers).toHaveBeenLastCalledWith('tenant_01JAUTH', expect.any(AbortSignal), 'cursor_next');
    expect(screen.queryByRole('button', { name: 'Load more members' })).toBeNull();
  });

  it('requires confirmation to revoke a member and sends their observed version', async () => {
    mockedListMembers.mockResolvedValueOnce({
      members: [{ actorId: 'actor_member', role: 'MEMBER', status: 'ACTIVE', version: 8 }],
      nextCursor: null,
    }).mockResolvedValueOnce({
      members: [{ actorId: 'actor_member', role: 'MEMBER', status: 'REVOKED', version: 9 }],
      nextCursor: null,
    });
    vi.mocked(updateMembershipStatus).mockResolvedValue({
      resourceId: 'actor_member', resultCode: 'updated', aggregateVersion: 9,
    });
    renderUsers('TENANT_OWNER');
    fireEvent.click(await screen.findByRole('button', { name: 'revoke access' }));
    expect(vi.mocked(updateMembershipStatus)).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole('button', { name: 'Confirm revoke access' }));
    expect(await screen.findByText('REVOKED')).toBeTruthy();
    expect(vi.mocked(updateMembershipStatus)).toHaveBeenCalledWith(
      'tenant_01JAUTH', 'actor_member', { status: 'REVOKED', expectedVersion: 8 }, expect.any(String),
    );
    expect(screen.queryByRole('button', { name: 'revoke access' })).toBeNull();
  });
});
