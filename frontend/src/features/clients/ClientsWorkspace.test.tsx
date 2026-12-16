import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { fireEvent, render, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import styles from '../../app/styles.css?inline';
import { createClient, getClient, getClientHistory, listClients } from './api';
import { ClientsWorkspace } from './ClientsWorkspace';

const tenantState = vi.hoisted(() => ({ tenantId: 'tenant_ui' }));
vi.mock('../../app/TenantContext', () => ({ useTenant: () => ({ tenantId: tenantState.tenantId, contexts: [{ tenantId: tenantState.tenantId, actorId: 'actor_ui' }] }) }));
vi.mock('../../app/CapabilityContext', () => ({ useCapabilities: () => ({ enabled: () => false }) }));
vi.mock('./api', () => ({ createClient: vi.fn(), listClients: vi.fn(), getClient: vi.fn(), getClientHistory: vi.fn() }));
vi.mock('./ClientProfilesPanel', () => ({ ClientProfilesPanel: () => null }));
vi.mock('./ClientGrantPanel', () => ({ ClientGrantPanel: () => null }));
vi.mock('./ClientMutationPanels', () => ({ ClientMutationPanels: () => null }));
vi.mock('./ClientMailPanel', () => ({ ClientMailPanel: () => null }));

const mockedCreate = vi.mocked(createClient);
const mockedList = vi.mocked(listClients);

function renderWorkspace(onClientSelected = vi.fn()) {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false }, mutations: { retry: false } } });
  render(<QueryClientProvider client={client}><ClientsWorkspace onClientSelected={onClientSelected} /></QueryClientProvider>);
  return onClientSelected;
}

describe('ClientsWorkspace new client flow', () => {
  beforeEach(() => {
    vi.resetAllMocks();
    tenantState.tenantId = 'tenant_ui';
    globalThis.history.replaceState(null, '', '/clients');
    mockedList.mockResolvedValue({ clients: [] });
  });

  it('allows the full client name and unbroken history identifiers to wrap inside the card', async () => {
    const clientId = 'client_' + 'a'.repeat(32);
    const displayName = 'QA870-R667-1216-' + 'Я'.repeat(92);
    const profileId = 'profile_' + 'b'.repeat(32);
    vi.mocked(getClient).mockResolvedValue({ clientId, displayName, status: 'ACTIVE', kind: 'PERSON', version: 1 });
    vi.mocked(getClientHistory).mockResolvedValue({
      contacts: [], activity: [],
      assignments: [{ assignmentId: 'assignment_ui', profileId, status: 'ACTIVE', reason: 'Assigned', assignedAtMs: 1, closedAtMs: null }],
    });
    render(<QueryClientProvider client={new QueryClient()}>
      <style>{styles}</style>
      <ClientsWorkspace selectedClientId={clientId} onClientSelected={vi.fn()} />
    </QueryClientProvider>);
    const heading = await screen.findByRole('heading', { name: displayName });
    const historyPanel = (await screen.findByText(profileId)).closest('section');
    expect(getComputedStyle(heading).overflowWrap).toBe('anywhere');
    expect(historyPanel && getComputedStyle(historyPanel).overflowWrap).toBe('anywhere');
  });

  it('loads the next server page and restarts the cursor when searching', async () => {
    const row = (id: string) => ({
      clientId: id, displayName: id, kind: 'PERSON' as const, status: 'ACTIVE' as const, version: 1,
    });
    mockedList.mockImplementation(async (_tenant, _signal, cursor, search) => {
      if (search === 'outside') return { clients: [row('outside result')] };
      if (cursor === 'next') return { clients: [row('second page')] };
      return { clients: [row('first page')], nextCursor: 'next' };
    });
    renderWorkspace();
    fireEvent.click(await screen.findByRole('button', { name: 'Load more clients' }));
    expect(await screen.findByText('second page')).toBeTruthy();
    fireEvent.change(screen.getByRole('searchbox'), { target: { value: 'outside' } });
    expect(await screen.findByText('outside result')).toBeTruthy();
    expect(mockedList).toHaveBeenLastCalledWith('tenant_ui', expect.anything(), null, 'outside', 'ACTIVE');
    expect(screen.queryByText('first page')).toBeNull();
  });

  it('creates from a name with a generated immutable ID', async () => {
    mockedCreate.mockResolvedValue({ resultCode: 'created', resourceId: 'client_created', aggregateVersion: 1 });
    const selected = renderWorkspace();
    fireEvent.click(screen.getByRole('button', { name: '+ Create client' }));
    expect(screen.getByRole('textbox', { name: 'Client name' })).toBe(globalThis.document.activeElement);
    fireEvent.change(screen.getByRole('textbox', { name: 'Client name' }), { target: { value: 'Northern Sales' } });
    fireEvent.change(screen.getByRole('combobox', { name: 'Type' }), { target: { value: 'ORGANIZATION' } });
    fireEvent.click(screen.getByRole('button', { name: 'Create client' }));

    await waitFor(() => expect(mockedCreate).toHaveBeenCalledTimes(1));
    expect(mockedCreate.mock.calls[0]![0]).toBe('tenant_ui');
    expect(mockedCreate.mock.calls[0]![1]).toEqual({ clientId: expect.stringMatching(/^client_[0-9a-f]{32}$/), displayName: 'Northern Sales', kind: 'ORGANIZATION' });
    expect(mockedCreate.mock.calls[0]![2]).toBeTruthy();
    await waitFor(() => expect(selected).toHaveBeenCalledWith('client_created'));
  });

  it('does not generate a duplicate ID or idempotency key after an ambiguous creation error', async () => {
    mockedCreate.mockRejectedValueOnce(new Error('unconfirmed network response'));
    mockedCreate.mockResolvedValue({ resultCode: 'created', resourceId: 'client_retried', aggregateVersion: 1 });
    const selected = renderWorkspace();
    fireEvent.click(screen.getByRole('button', { name: '+ Create client' }));
    fireEvent.change(screen.getByRole('textbox', { name: 'Client name' }), { target: { value: 'Retry contact' } });
    fireEvent.click(screen.getByRole('button', { name: 'Create client' }));

    expect((await screen.findByRole('alert')).textContent).toContain('retry the original request');
    expect((screen.getByRole('button', { name: 'Create client' }) as HTMLButtonElement).disabled).toBe(true);
    fireEvent.click(screen.getByRole('button', { name: 'Retry client creation' }));

    await waitFor(() => expect(mockedCreate).toHaveBeenCalledTimes(2));
    expect(mockedCreate.mock.calls[1]![1]).toEqual(mockedCreate.mock.calls[0]![1]);
    expect(mockedCreate.mock.calls[1]![2]).toBe(mockedCreate.mock.calls[0]![2]);
    await waitFor(() => expect(selected).toHaveBeenCalledWith('client_retried'));
  });

  it('cancels without submitting, restores focus, and preserves the registry search', () => {
    renderWorkspace();
    const search = screen.getByRole('searchbox', { name: 'Search clients' }) as HTMLInputElement;
    fireEvent.change(search, { target: { value: 'existing filter' } });
    const trigger = screen.getByRole('button', { name: '+ Create client' });
    fireEvent.click(trigger);
    fireEvent.change(screen.getByRole('textbox', { name: 'Client name' }), { target: { value: 'Draft name' } });
    fireEvent.click(screen.getByRole('button', { name: 'Cancel' }));

    expect(mockedCreate).not.toHaveBeenCalled();
    expect(search.value).toBe('existing filter');
    expect(globalThis.document.activeElement).toBe(trigger);
    expect((screen.getByRole('textbox', { name: 'Client name', hidden: true }) as HTMLInputElement).value).toBe('');
  });

  it('opens the same form on a deep-link without a second click', async () => {
    globalThis.history.replaceState(null, '', '/clients#create-client');
    renderWorkspace();
    await waitFor(() => expect(screen.getByRole('textbox', { name: 'Client name' })).toBe(globalThis.document.activeElement));
  });

  it('opens the form with the keyboard and returns focus on Cancel', async () => {
    const user = userEvent.setup();
    renderWorkspace();
    const trigger = screen.getByRole('button', { name: '+ Create client' });
    trigger.focus();
    await user.keyboard('{Enter}');
    expect(screen.getByRole('textbox', { name: 'Client name' })).toBe(globalThis.document.activeElement);
    await user.click(screen.getByRole('button', { name: 'Cancel' }));
    expect(globalThis.document.activeElement).toBe(trigger);
  });

  it('shows a field error for spaces and prevents duplicate submission on rapid clicks', async () => {
    let resolveCreate!: (result: { resultCode: string; resourceId: string; aggregateVersion: number }) => void;
    mockedCreate.mockImplementation(() => new Promise((resolve) => { resolveCreate = resolve; }));
    const selected = renderWorkspace();
    fireEvent.click(screen.getByRole('button', { name: '+ Create client' }));
    const field = screen.getByRole('textbox', { name: 'Client name' });
    fireEvent.change(field, { target: { value: '   ' } });
    const submit = screen.getByRole('button', { name: 'Create client' });
    fireEvent.click(submit);

    expect(screen.getByRole('alert').textContent).toContain('Spaces alone');
    expect(field).toBe(globalThis.document.activeElement);
    expect(mockedCreate).not.toHaveBeenCalled();

    fireEvent.change(field, { target: { value: 'Single client' } });
    fireEvent.click(submit);
    fireEvent.click(submit);
    await waitFor(() => expect(mockedCreate).toHaveBeenCalledTimes(1));
    resolveCreate({ resultCode: 'created', resourceId: 'client_once', aggregateVersion: 1 });
    await waitFor(() => expect(selected).toHaveBeenCalledWith('client_once'));
  });

  it('rejects names exceeding the server UTF-8 byte limit', () => {
    renderWorkspace();
    fireEvent.click(screen.getByRole('button', { name: '+ Create client' }));
    fireEvent.change(screen.getByRole('textbox', { name: 'Client name' }), { target: { value: 'я'.repeat(101) } });
    fireEvent.click(screen.getByRole('button', { name: 'Create client' }));

    expect(screen.getByRole('alert').textContent).toContain('200 UTF-8 bytes');
    expect(mockedCreate).not.toHaveBeenCalled();
  });

  it('clears the failed command and sensitive draft on tenant switch', async () => {
    mockedCreate.mockRejectedValueOnce(new Error('unconfirmed response'));
    const client = new QueryClient({ defaultOptions: { queries: { retry: false }, mutations: { retry: false } } });
    const view = () => <QueryClientProvider client={client}><ClientsWorkspace onClientSelected={vi.fn()} key="same-workspace" /></QueryClientProvider>;
    const { rerender } = render(view());
    fireEvent.click(screen.getByRole('button', { name: '+ Create client' }));
    fireEvent.change(screen.getByRole('textbox', { name: 'Client name' }), { target: { value: 'Private draft' } });
    fireEvent.click(screen.getByRole('button', { name: 'Create client' }));
    await screen.findByRole('alert');

    tenantState.tenantId = 'tenant_other';
    rerender(view());
    fireEvent.click(screen.getByRole('button', { name: '+ Create client' }));
    expect((screen.getByRole('textbox', { name: 'Client name' }) as HTMLInputElement).value).toBe('');
    await waitFor(() => expect((screen.getByRole('button', { name: 'Create client' }) as HTMLButtonElement).disabled).toBe(false));
    expect(screen.queryByRole('button', { name: 'Retry client creation' })).toBeNull();
  });
});
