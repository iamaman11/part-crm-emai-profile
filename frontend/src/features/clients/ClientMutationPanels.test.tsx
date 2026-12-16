import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { fireEvent, render, screen, waitFor } from '@testing-library/react';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import { ApiProblem } from '../../shared/api/openapi-runtime';
import {
  archiveClient,
  archiveClientContact,
  mergeClient,
  updateClient,
  upsertClientContact,
} from './api';
import type { ClientHistoryProjection, ClientProjection } from './api';
import { ClientMutationPanels } from './ClientMutationPanels';

vi.mock('./api', () => ({
  archiveClient: vi.fn(),
  archiveClientContact: vi.fn(),
  mergeClient: vi.fn(),
  updateClient: vi.fn(),
  upsertClientContact: vi.fn(),
}));

const mockedUpsert = vi.mocked(upsertClientContact);
const mockedArchiveContact = vi.mocked(archiveClientContact);
const mockedUpdate = vi.mocked(updateClient);
const mockedArchiveClient = vi.mocked(archiveClient);
const mockedMerge = vi.mocked(mergeClient);
const client: ClientProjection = {
  clientId: 'client_contact', displayName: 'Contact QA', kind: 'PERSON', status: 'ACTIVE', version: 5,
};
const history: ClientHistoryProjection = {
  contacts: [{ contactPointId: 'contact_existing', kind: 'EMAIL', status: 'ACTIVE' }],
  assignments: [],
  activity: [],
};

function renderPanel({
  selectedClient = client,
  visibleHistory = history,
  onMutated = vi.fn().mockResolvedValue(undefined),
}: {
  selectedClient?: ClientProjection;
  visibleHistory?: ClientHistoryProjection;
  onMutated?: () => Promise<void>;
} = {}) {
  const queryClient = new QueryClient({ defaultOptions: { queries: { retry: false }, mutations: { retry: false } } });
  const result = render(
    <QueryClientProvider client={queryClient}>
      <ClientMutationPanels tenantId="tenant_ui" client={selectedClient} history={visibleHistory} onMutated={onMutated} />
    </QueryClientProvider>,
  );
  return { ...result, onMutated, queryClient };
}

function receipt(id: string) {
  return { resultCode: 'saved', resourceId: id, aggregateVersion: 6 };
}

describe('Client contact operator workflow', () => {
  beforeEach(() => {
    vi.resetAllMocks();
    vi.mocked(archiveClient).mockResolvedValue(receipt('client_contact'));
    vi.mocked(updateClient).mockResolvedValue(receipt('client_contact'));
    vi.mocked(mergeClient).mockResolvedValue(receipt('client_contact'));
    mockedArchiveContact.mockResolvedValue(receipt('contact_existing'));
    mockedUpsert.mockResolvedValue(receipt('contact_created'));
  });

  it('creates a protected contact with an auto-generated ID and immutable version', async () => {
    const { onMutated } = renderPanel();
    expect(screen.queryByLabelText('Contact point ID')).toBeNull();
    fireEvent.change(screen.getByLabelText('Value'), { target: { value: ' person@example.com ' } });
    fireEvent.click(screen.getByRole('button', { name: 'Save contact' }));

    await waitFor(() => expect(mockedUpsert).toHaveBeenCalledTimes(1));
    const [tenantId, clientId, contactId, input, key] = mockedUpsert.mock.calls[0]!;
    expect(tenantId).toBe('tenant_ui');
    expect(clientId).toBe('client_contact');
    expect(contactId).toMatch(/^contact_[0-9a-f]{32}$/);
    expect(input).toEqual({ kind: 'EMAIL', value: 'person@example.com', expectedClientVersion: 5 });
    expect(key).toBeTruthy();
    await waitFor(() => expect(onMutated).toHaveBeenCalledTimes(1));
    expect((screen.getByLabelText('Value') as HTMLInputElement).value).toBe('');
  });

  it('validates email, phone and URL using the server V1 rules without sending invalid commands', async () => {
    renderPanel();
    fireEvent.change(screen.getByLabelText('Value'), { target: { value: 'not-an-email' } });
    fireEvent.click(screen.getByRole('button', { name: 'Save contact' }));
    expect(screen.getByRole('alert').textContent).toContain('one @');

    fireEvent.change(screen.getByLabelText('Type'), { target: { value: 'PHONE' } });
    fireEvent.change(screen.getByLabelText('Value'), { target: { value: '123' } });
    fireEvent.click(screen.getByRole('button', { name: 'Save contact' }));
    expect(screen.getByRole('alert').textContent).toContain('7–15 digits');

    fireEvent.change(screen.getByLabelText('Type'), { target: { value: 'URL' } });
    fireEvent.change(screen.getByLabelText('Value'), { target: { value: 'javascript:alert(1)' } });
    fireEvent.click(screen.getByRole('button', { name: 'Save contact' }));
    expect(screen.getByRole('alert').textContent).toContain('http:// or https://');
    expect(mockedUpsert).not.toHaveBeenCalled();
  });

  it('updates the chosen contact ID without disclosing its protected value', async () => {
    renderPanel();
    expect(screen.queryByText('person@example.com')).toBeNull();
    fireEvent.click(screen.getByRole('button', { name: 'Edit contact' }));
    expect(screen.getByText('Enter a replacement value. Protected contact values are never returned by this view.')).toBeTruthy();
    expect((screen.getByLabelText('Value') as HTMLInputElement).value).toBe('');
    fireEvent.change(screen.getByLabelText('Value'), { target: { value: 'replacement@example.com' } });
    fireEvent.click(screen.getByRole('button', { name: 'Save replacement' }));
    await waitFor(() => expect(mockedUpsert).toHaveBeenCalledTimes(1));
    expect(mockedUpsert.mock.calls[0]![2]).toBe('contact_existing');
    expect(mockedUpsert.mock.calls[0]![3]).toEqual({ kind: 'EMAIL', value: 'replacement@example.com', expectedClientVersion: 5 });
  });

  it('retries the exact original contact command after an uncertain ACK', async () => {
    mockedUpsert.mockRejectedValueOnce(new Error('network ACK lost'));
    renderPanel();
    fireEvent.change(screen.getByLabelText('Value'), { target: { value: 'test@example.com' } });
    fireEvent.click(screen.getByRole('button', { name: 'Save contact' }));
    const retry = await screen.findByRole('button', { name: 'Retry original contact request' });
    expect((screen.getByRole('button', { name: 'Save contact' }) as HTMLButtonElement).disabled).toBe(true);
    fireEvent.click(retry);
    await waitFor(() => expect(mockedUpsert).toHaveBeenCalledTimes(2));
    expect(mockedUpsert.mock.calls[1]).toEqual(mockedUpsert.mock.calls[0]);
  });

  it('does not let a lost ACK be bypassed by choosing Add or Edit and allocating another ID', async () => {
    mockedUpsert.mockRejectedValueOnce(new Error('ACK unknown'));
    renderPanel();
    fireEvent.change(screen.getByLabelText('Value'), { target: { value: 'test@example.com' } });
    fireEvent.click(screen.getByRole('button', { name: 'Save contact' }));
    await screen.findByRole('button', { name: 'Retry original contact request' });
    const add = screen.getByRole('button', { name: 'Add contact' });
    const edit = screen.getByRole('button', { name: 'Edit contact' });
    expect((add as HTMLButtonElement).disabled).toBe(true);
    expect((edit as HTMLButtonElement).disabled).toBe(true);
    fireEvent.click(add);
    fireEvent.click(edit);
    expect(mockedUpsert).toHaveBeenCalledTimes(1);
  });

  it('holds a second submit while the first contact command is in flight', async () => {
    let finish!: (value: ReturnType<typeof receipt>) => void;
    mockedUpsert.mockImplementation(() => new Promise((resolve) => { finish = resolve; }));
    renderPanel();
    fireEvent.change(screen.getByLabelText('Value'), { target: { value: 'test@example.com' } });
    fireEvent.click(screen.getByRole('button', { name: 'Save contact' }));
    fireEvent.click(screen.getByRole('button', { name: 'Saving…' }));
    await waitFor(() => expect(mockedUpsert).toHaveBeenCalledTimes(1));
    finish(receipt('contact_created'));
    await screen.findByText('saved');
  });

  it('archives the selected metadata record and never asks for a manual ID', async () => {
    renderPanel();
    fireEvent.click(screen.getByRole('button', { name: 'archive email contact' }));
    fireEvent.click(screen.getByRole('button', { name: 'Confirm archive email contact' }));
    await waitFor(() => expect(mockedArchiveContact).toHaveBeenCalledTimes(1));
    expect(mockedArchiveContact.mock.calls[0]![2]).toBe('contact_existing');
    expect(mockedArchiveContact.mock.calls[0]![3]).toEqual({ kind: 'EMAIL', expectedClientVersion: 5 });
  });

  it('fails closed for an archived client', () => {
    renderPanel({ selectedClient: { ...client, status: 'ARCHIVED' } });
    expect((screen.getByRole('button', { name: 'Save contact' }) as HTMLButtonElement).disabled).toBe(true);
    expect((screen.getByRole('button', { name: 'archive email contact' }) as HTMLButtonElement).disabled).toBe(true);
    expect(mockedUpsert).not.toHaveBeenCalled();
  });

  it('offers refresh and a new command after a confirmed version conflict, never blind retry', async () => {
    mockedUpsert.mockRejectedValueOnce(new ApiProblem({
      type: 'https://example.test/conflict', title: 'Version conflict', status: 409,
      code: 'version_conflict', correlation_id: 'corr_test',
    }));
    const { onMutated } = renderPanel();
    fireEvent.change(screen.getByLabelText('Value'), { target: { value: 'test@example.com' } });
    fireEvent.click(screen.getByRole('button', { name: 'Save contact' }));
    const refresh = await screen.findByRole('button', { name: 'Refresh client and reapply' });
    expect(screen.queryByRole('button', { name: 'Retry original contact request' })).toBeNull();
    fireEvent.click(refresh);
    await waitFor(() => expect(onMutated).toHaveBeenCalledTimes(1));
    await waitFor(() => expect((screen.getByRole('button', { name: 'Save contact' }) as HTMLButtonElement).disabled).toBe(false));
    expect((screen.getByLabelText('Value') as HTMLInputElement).value).toBe('test@example.com');
  });

  it('keeps the original idempotent retry for a generic 409 conflict', async () => {
    mockedUpsert.mockRejectedValueOnce(new ApiProblem({
      type: 'https://example.test/conflict', title: 'Unconfirmed contact command', status: 409,
      code: 'conflict', correlation_id: 'corr_unknown',
    }));
    renderPanel();
    fireEvent.change(screen.getByLabelText('Value'), { target: { value: 'test@example.com' } });
    fireEvent.click(screen.getByRole('button', { name: 'Save contact' }));
    const retry = await screen.findByRole('button', { name: 'Retry original contact request' });
    expect(screen.queryByRole('button', { name: 'Refresh client and reapply' })).toBeNull();
    expect((screen.getByRole('button', { name: 'Add contact' }) as HTMLButtonElement).disabled).toBe(true);
    fireEvent.click(retry);
    await waitFor(() => expect(mockedUpsert).toHaveBeenCalledTimes(2));
    expect(mockedUpsert.mock.calls[1]).toEqual(mockedUpsert.mock.calls[0]);
  });

  it('explains invalid client names and accepts a corrected UTF-8 name', async () => {
    renderPanel();
    fireEvent.click(screen.getByText('Manage client — edit or archive'));
    const name = screen.getByLabelText('Display name');
    for (const value of ['   ', 'я'.repeat(101)]) {
      fireEvent.change(name, { target: { value } });
      fireEvent.click(screen.getByRole('button', { name: 'Update client' }));
      expect(screen.getByRole('alert').textContent).toContain(value.trim() ? '200 UTF-8 bytes' : 'Enter a client name');
      expect(document.activeElement).toBe(name);
      expect(mockedUpdate).not.toHaveBeenCalled();
    }
    fireEvent.change(name, { target: { value: 'я'.repeat(100) } });
    expect(screen.queryByRole('alert')).toBeNull();
    fireEvent.click(screen.getByRole('button', { name: 'Update client' }));
    await waitFor(() => expect(mockedUpdate).toHaveBeenCalledTimes(1));
  });

  it('keeps the original version and key for a client update even after the visible version changes', async () => {
    mockedUpdate.mockRejectedValueOnce(new Error('ACK unknown'));
    const { rerender, queryClient, onMutated } = renderPanel();
    fireEvent.click(screen.getByText('Manage client — edit or archive'));
    fireEvent.change(screen.getByLabelText('Display name'), { target: { value: 'New name' } });
    fireEvent.click(screen.getByRole('button', { name: 'Update client' }));
    const retry = await screen.findByRole('button', { name: 'Retry original client update' });
    expect((screen.getByRole('button', { name: 'Update client' }) as HTMLButtonElement).disabled).toBe(true);
    rerender(<QueryClientProvider client={queryClient}><ClientMutationPanels tenantId="tenant_ui"
      client={{ ...client, version: 6 }} history={history} onMutated={onMutated} /></QueryClientProvider>);
    fireEvent.click(retry);
    await waitFor(() => expect(mockedUpdate).toHaveBeenCalledTimes(2));
    expect(mockedUpdate.mock.calls[1]).toEqual(mockedUpdate.mock.calls[0]);
    expect(mockedUpdate.mock.calls[1]![3]).toBe(mockedUpdate.mock.calls[0]![3]);
  });

  it('keeps immutable archive command data after an uncertain client archive', async () => {
    mockedArchiveClient.mockRejectedValueOnce(new Error('ACK unknown'));
    const { rerender, queryClient, onMutated } = renderPanel();
    fireEvent.click(screen.getByText('Manage client — edit or archive'));
    fireEvent.click(screen.getByRole('button', { name: 'archive client' }));
    fireEvent.click(screen.getByRole('button', { name: 'Confirm archive client' }));
    const retry = await screen.findByRole('button', { name: 'Retry original client archive' });
    expect((screen.getByRole('button', { name: 'archive client' }) as HTMLButtonElement).disabled).toBe(true);
    rerender(<QueryClientProvider client={queryClient}><ClientMutationPanels tenantId="tenant_ui"
      client={{ ...client, version: 6 }} history={history} onMutated={onMutated} /></QueryClientProvider>);
    fireEvent.click(retry);
    await waitFor(() => expect(mockedArchiveClient).toHaveBeenCalledTimes(2));
    expect(mockedArchiveClient.mock.calls[1]).toEqual(mockedArchiveClient.mock.calls[0]);
  });

  it('keeps immutable source and target versions for a merge replay', async () => {
    mockedMerge.mockRejectedValueOnce(new Error('ACK unknown'));
    const { rerender, queryClient, onMutated } = renderPanel();
    fireEvent.click(screen.getByText('Merge client — advanced'));
    fireEvent.change(screen.getByLabelText('Target client ID'), { target: { value: 'client_target' } });
    fireEvent.change(screen.getByLabelText('Target expected version'), { target: { value: '9' } });
    fireEvent.change(screen.getByLabelText('Reason'), { target: { value: 'Consolidate' } });
    fireEvent.click(screen.getByRole('button', { name: 'merge source client' }));
    fireEvent.click(screen.getByRole('button', { name: 'Confirm merge source client' }));
    const retry = await screen.findByRole('button', { name: 'Retry original client merge' });
    expect((screen.getByRole('button', { name: 'merge source client' }) as HTMLButtonElement).disabled).toBe(true);
    rerender(<QueryClientProvider client={queryClient}><ClientMutationPanels tenantId="tenant_ui"
      client={{ ...client, version: 6 }} history={history} onMutated={onMutated} /></QueryClientProvider>);
    fireEvent.click(retry);
    await waitFor(() => expect(mockedMerge).toHaveBeenCalledTimes(2));
    expect(mockedMerge.mock.calls[1]).toEqual(mockedMerge.mock.calls[0]);
    expect(mockedMerge.mock.calls[1]![3]).toBe(mockedMerge.mock.calls[0]![3]);
  });
});
