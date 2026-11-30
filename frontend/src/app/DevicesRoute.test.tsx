import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { Link, Outlet, RouterProvider, createMemoryHistory, createRootRoute, createRoute, createRouter } from '@tanstack/react-router';
import { render, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import { CapabilityProvider } from './CapabilityContext';
import { TenantChooser, TenantProvider } from './TenantContext';
import { getSession } from '../features/session/api';
import { createDevicesRoute } from '../features/devices';

vi.mock('../features/devices/DevicePairingPanel', () => ({
  DevicePairingPanel: () => <section aria-label="Device pairing">Pairing remains available</section>,
}));

vi.mock('../features/session/api', () => ({
  getSession: vi.fn(),
  getTenantContexts: vi.fn(),
}));

const mockedSession = vi.mocked(getSession);
const tenantA = 'tenant_01JALPHA';
const tenantB = 'tenant_01JBETA';

const contexts = [
  { tenantId: tenantA, displayName: 'Alpha organization', actorId: 'actor_01JALPHA', role: 'TENANT_OWNER' as const },
  { tenantId: tenantB, displayName: 'Beta organization', actorId: 'actor_01JBETA', role: 'MEMBER' as const },
];

function session(tenantId: string, capabilities: Array<'foundation' | 'mailbox_admin' | 'mailbox_read' | 'browser_profiles'>) {
  return {
    tenantId,
    actorId: tenantId === tenantA ? 'actor_01JALPHA' : 'actor_01JBETA',
    role: 'TENANT_OWNER' as const,
    profileId: 'rehearsal-core-v2',
    profileDigest: 'a'.repeat(64),
    capabilities,
  };
}

function renderDevices() {
  const queryClient = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  const root = createRootRoute({ component: () => <Outlet /> });
  const devices = createDevicesRoute(root);
  const profiles = createRoute({ getParentRoute: () => root, path: '/profiles', component: () => <Link to="/devices">Devices</Link> });
  const mailboxes = createRoute({ getParentRoute: () => root, path: '/mailboxes', component: () => <Link to="/devices">Devices</Link> });
  const router = createRouter({
    routeTree: root.addChildren([devices, profiles, mailboxes]),
    history: createMemoryHistory({ initialEntries: ['/devices'] }),
  });

  return render(
    <QueryClientProvider client={queryClient}>
      <TenantProvider loadTenantContexts={async () => ({ tenants: contexts })}>
        <CapabilityProvider>
          <TenantChooser />
          <RouterProvider router={router} />
        </CapabilityProvider>
      </TenantProvider>
    </QueryClientProvider>,
  );
}

describe('Devices navigation capabilities', () => {
  beforeEach(() => {
    vi.clearAllMocks();
    window.history.replaceState(null, '', `/devices?tenant=${tenantA}`);
  });

  it('only links to enabled admin surfaces while keeping pairing available', async () => {
    mockedSession.mockResolvedValue(session(tenantA, ['foundation', 'browser_profiles', 'mailbox_admin']));
    renderDevices();
    expect(await screen.findByRole('link', { name: 'Open profiles' })).toBeTruthy();
    expect(screen.getByRole('link', { name: 'Open mailboxes' })).toBeTruthy();
    expect(screen.getByText('Pairing remains available')).toBeTruthy();
  });

  it('does not treat mailbox_read as permission for mailbox administration', async () => {
    mockedSession.mockResolvedValue(session(tenantA, ['foundation', 'mailbox_read']));
    renderDevices();
    expect(await screen.findByText('Mailboxes are disabled for this workspace.')).toBeTruthy();
    expect(screen.getByText('Browser profiles are disabled for this workspace.')).toBeTruthy();
    expect(screen.queryByRole('link', { name: 'Open mailboxes' })).toBeNull();
    expect(screen.queryByRole('link', { name: 'Open profiles' })).toBeNull();
  });

  it('hides links while availability is loading, then distinguishes a read failure and retries', async () => {
    let rejectFirst: (reason: Error) => void = () => {};
    mockedSession.mockImplementationOnce(() => new Promise((_resolve, reject) => { rejectFirst = reject; }));
    mockedSession.mockResolvedValueOnce(session(tenantA, ['foundation', 'mailbox_admin']));
    renderDevices();

    expect(await screen.findByText('Checking available features…')).toBeTruthy();
    expect(screen.queryByRole('link', { name: 'Open mailboxes' })).toBeNull();
    await waitFor(() => expect(mockedSession).toHaveBeenCalledTimes(1));
    rejectFirst(new Error('Network failed'));
    const retry = await screen.findByRole('button', { name: 'Check availability again' });
    expect(screen.getByText('Availability could not be checked.')).toBeTruthy();
    expect(screen.queryByText('Mailboxes are disabled for this workspace.')).toBeNull();
    await userEvent.setup().click(retry);
    expect(await screen.findByRole('link', { name: 'Open mailboxes' })).toBeTruthy();
    expect(mockedSession).toHaveBeenCalledTimes(2);
  });

  it('never exposes capabilities from the previous tenant during a tenant switch', async () => {
    let resolveB: (value: ReturnType<typeof session>) => void = () => {};
    mockedSession.mockImplementation((tenantId) => tenantId === tenantA
      ? Promise.resolve(session(tenantA, ['foundation', 'mailbox_admin', 'browser_profiles']))
      : new Promise((resolve) => { resolveB = resolve; }));
    renderDevices();

    expect(await screen.findByRole('link', { name: 'Open mailboxes' })).toBeTruthy();
    await userEvent.setup().selectOptions(screen.getByLabelText('Organization'), tenantB);
    expect(await screen.findByText('Checking available features…')).toBeTruthy();
    expect(screen.queryByRole('link', { name: 'Open mailboxes' })).toBeNull();
    expect(screen.queryByRole('link', { name: 'Open profiles' })).toBeNull();

    resolveB(session(tenantB, ['foundation', 'browser_profiles']));
    expect(await screen.findByText('Mailboxes are disabled for this workspace.')).toBeTruthy();
    expect(screen.getByRole('link', { name: 'Open profiles' })).toBeTruthy();
    expect(screen.queryByRole('link', { name: 'Open mailboxes' })).toBeNull();
    await waitFor(() => expect(mockedSession).toHaveBeenCalledWith(tenantB, expect.any(AbortSignal)));
  });

  it('fails closed if the capability projection belongs to another organization', async () => {
    mockedSession.mockResolvedValue(session(tenantB, ['foundation', 'mailbox_admin']));
    renderDevices();
    expect(await screen.findByText('Availability could not be checked.')).toBeTruthy();
    expect(screen.queryByRole('link', { name: 'Open mailboxes' })).toBeNull();
    expect(screen.queryByText('Mailboxes are disabled for this workspace.')).toBeNull();
    expect(screen.getByRole('button', { name: 'Check availability again' })).toBeTruthy();
  });
});
