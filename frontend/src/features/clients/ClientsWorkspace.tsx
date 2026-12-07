import { useInfiniteQuery, useQuery, useQueryClient } from '@tanstack/react-query';
import { useEffect, useRef, useState, type FormEvent } from 'react';
import { useCapabilities } from '../../app/CapabilityContext';
import { useTenant } from '../../app/TenantContext';
import { createClient, getClient, getClientHistory, listClients, type ClientListProjection } from './api';
import { StatusMessage } from '../../shared/ui/StatusMessage';
import { ClientGrantPanel } from './ClientGrantPanel';
import { ClientHistoryPanel } from './ClientHistoryPanel';
import { ClientMailPanel } from './ClientMailPanel';
import { ClientMutationPanels } from './ClientMutationPanels';
import { ClientProfilesPanel } from './ClientProfilesPanel';
import { ClientRegistryList } from './ClientRegistryList';
import { useLogicalCommandMutation } from '../../shared/ui/useLogicalCommandMutation';
import { StatusBadge } from '../../shared/ui/StatusBadge';

function field(form: FormData, name: string): string {
  return String(form.get(name) ?? '').trim();
}

export function ClientsWorkspace({
  selectedClientId = null,
  onClientSelected,
}: {
  selectedClientId?: string | null;
  onClientSelected: (clientId: string) => void;
}) {
  const { tenantId, contexts } = useTenant();
  const actorId = contexts.find((context) => context.tenantId === tenantId)?.actorId ?? null;
  const { enabled } = useCapabilities();
  const queryClient = useQueryClient();
  const createDetails = useRef<HTMLDetailsElement>(null);
  const createForm = useRef<HTMLFormElement>(null);
  const createName = useRef<HTMLInputElement>(null);
  const createOrigin = useRef<HTMLButtonElement | null>(null);
  const createSubmitting = useRef<{ tenantId: string; clientId: string } | null>(null);
  const selectedTenant = useRef(tenantId);
  selectedTenant.current = tenantId;
  const [nameError, setNameError] = useState<string | null>(null);
  const requireTenant = tenantId.length > 0;

  const openCreate = (origin: HTMLButtonElement | null) => {
    if (origin) createOrigin.current = origin;
    if (!createDetails.current) return;
    createDetails.current.open = true;
    createDetails.current.scrollIntoView?.({ block: 'nearest' });
    createName.current?.focus();
  };

  const [search, setSearch] = useState('');
  const [showArchived, setShowArchived] = useState(false);
  const list = useInfiniteQuery({
    queryKey: ['client-registry', tenantId, 'directory', search.trim(), showArchived],
    initialPageParam: null as string | null,
    getNextPageParam: (lastPage: ClientListProjection) => lastPage.nextCursor ?? undefined,
    queryFn: ({ signal, pageParam }) => listClients(tenantId, signal, pageParam, search.trim(), showArchived ? 'ALL' : 'ACTIVE'),
    enabled: requireTenant,
  });
  const detail = useQuery({
    queryKey: ['client-registry', tenantId, selectedClientId, 'detail'],
    queryFn: () => getClient(tenantId, selectedClientId ?? ''),
    enabled: requireTenant && selectedClientId !== null,
  });
  const history = useQuery({
    queryKey: ['client-registry', tenantId, selectedClientId, 'history'],
    queryFn: ({ signal }) => getClientHistory(tenantId, selectedClientId ?? '', signal),
    enabled: requireTenant && selectedClientId !== null,
  });
  const create = useLogicalCommandMutation(
    (input: { tenantId: string; clientId: string; kind: 'PERSON' | 'ORGANIZATION'; displayName: string }, idempotencyKey) =>
      createClient(input.tenantId, { clientId: input.clientId, kind: input.kind, displayName: input.displayName }, idempotencyKey),
    {
      onSuccess: async (receipt, input) => {
        if (createSubmitting.current?.tenantId === input.tenantId && createSubmitting.current.clientId === input.clientId) {
          createSubmitting.current = null;
        }
        await queryClient.invalidateQueries({ queryKey: ['client-registry', input.tenantId] });
        if (selectedTenant.current !== input.tenantId) return;
        if (createDetails.current) createDetails.current.open = false;
        createForm.current?.reset();
        setNameError(null);
        if (receipt?.resourceId) onClientSelected(receipt.resourceId);
      },
      onError: (_error, input) => {
        if (createSubmitting.current?.tenantId === input.tenantId && createSubmitting.current.clientId === input.clientId) {
          createSubmitting.current = null;
        }
      },
    },
  );

  useEffect(() => {
    // A previous tenant's failed or still-pending command must not block a
    // different tenant or leave its entered client name visible.
    setSearch('');
    setShowArchived(false);
    create.reset();
    createSubmitting.current = null;
    createForm.current?.reset();
    if (createDetails.current) createDetails.current.open = false;
    createOrigin.current = null;
    setNameError(null);
    const openFromUrl = () => {
      if (globalThis.location.hash === '#create-client') openCreate(null);
    };
    openFromUrl();
    globalThis.addEventListener('hashchange', openFromUrl);
    return () => globalThis.removeEventListener('hashchange', openFromUrl);
  }, [tenantId]);

  const cancelCreate = () => {
    if (create.isPending || create.isError) return;
    createForm.current?.reset();
    setNameError(null);
    if (createDetails.current) createDetails.current.open = false;
    createOrigin.current?.focus();
  };

  const refreshSelected = async () => {
    await queryClient.invalidateQueries({ queryKey: ['client-registry', tenantId] });
  };

  const clients = list.data?.pages.flatMap(page => page.clients) ?? [];
  const selectedClient = detail.isError ? undefined : detail.data;
  if (selectedClient && !clients.some(client => client.clientId === selectedClient.clientId)) {
    clients.unshift(selectedClient);
  }

  return (
    <div className="workspace-grid">
      <ClientRegistryList
        clients={clients}
        search={search}
        showArchived={showArchived}
        onSearch={setSearch}
        onShowArchived={setShowArchived}
        loadMore={list.hasNextPage ? () => { void list.fetchNextPage(); } : undefined}
        loadingMore={list.isFetchingNextPage}
        selectedClientId={selectedClientId}
        onSelect={onClientSelected}
        onCreate={(origin) => openCreate(origin)}
      />

      <section className="panel client-overview">
        <h2>{selectedClient?.displayName ?? 'Choose a client'}</h2>
        <StatusMessage
          state={
            list.error
            ?? detail.error
            ?? history.error
            ?? (list.isPending ? 'Loading visible clients…' : null)
            ?? (selectedClientId && detail.isPending ? 'Loading client…' : null)
            ?? (selectedClientId && history.isPending ? 'Loading history…' : null)
          }
        />
        {!selectedClientId && <p>Select a client to see its browser profiles and details.</p>}
        {selectedClientId && !detail.isPending && !selectedClient && (
          <p>The selected resource is no longer visible. Refreshing the registry removes stale access.</p>
        )}
        {selectedClient && (
          <>
            <StatusBadge status={selectedClient.status} />
            <dl className="projection"><div><dt>Type</dt><dd>{selectedClient.kind === 'PERSON' ? 'Person' : 'Organization'}</dd></div></dl>
            <details className="relationship-tools">
              <summary>Technical details</summary>
              <dl className="projection"><div><dt>ID</dt><dd>{selectedClient.clientId}</dd></div><div><dt>Version</dt><dd>{selectedClient.version}</dd></div></dl>
            </details>
          </>
        )}
      </section>

      {selectedClient && (
        <>
          <ClientProfilesPanel
            key={`${tenantId}:${selectedClient.clientId}`}
            tenantId={tenantId}
            actorId={actorId}
            clientId={selectedClient.clientId}
            clientStatus={selectedClient.status}
            onMutated={refreshSelected}
          />
          <ClientMutationPanels
            key={`${tenantId}:${selectedClient.clientId}`}
            tenantId={tenantId}
            client={selectedClient}
            {...(history.data ? { history: history.data } : {})}
            onMutated={refreshSelected}
          />
          <details className="full-span relationship-tools">
            <summary>Manage access</summary>
            <ClientGrantPanel
              tenantId={tenantId}
              client={selectedClient}
              onMutated={refreshSelected}
            />
          </details>
          {enabled('mailbox_read') ? (
            <ClientMailPanel
              clientId={selectedClient.clientId}
              outboundMailEnabled={enabled('outbound_mail')}
            />
          ) : null}
        </>
      )}

      <details id="create-client" ref={createDetails} className="panel full-span client-create-panel">
        <summary>New client</summary>
        <p>Name the person or organization. The technical identifier is generated automatically. New client access is granted only to its creator.</p>
        <form ref={createForm} className="stack-form" noValidate onSubmit={(event: FormEvent<HTMLFormElement>) => {
          event.preventDefault();
          if (createSubmitting.current?.tenantId === tenantId || create.isPending || create.isError || !requireTenant) return;
          const data = new FormData(event.currentTarget);
          const displayName = field(data, 'displayName');
          if (!displayName) {
            setNameError('Enter a client name. Spaces alone are not a name.');
            createName.current?.focus();
            return;
          }
          if (new TextEncoder().encode(displayName).byteLength > 200) {
            setNameError('Client name is too long. Shorten it to 200 UTF-8 bytes or fewer.');
            createName.current?.focus();
            return;
          }
          const kind = field(data, 'kind');
          if (kind !== 'PERSON' && kind !== 'ORGANIZATION') return;
          setNameError(null);
          const clientId = `client_${globalThis.crypto.randomUUID().replaceAll('-', '')}`;
          createSubmitting.current = { tenantId, clientId };
          create.mutate({
            tenantId,
            clientId,
            kind,
            displayName,
          });
        }}>
          <label htmlFor="client-name">Client name</label>
          <input id="client-name" ref={createName} name="displayName" maxLength={200} required aria-invalid={Boolean(nameError)} aria-describedby={nameError ? 'client-name-error' : undefined} onChange={() => setNameError(null)} disabled={!requireTenant || create.isPending || create.isError} placeholder="Name or organization" />
          {nameError && <p id="client-name-error" role="alert">{nameError}</p>}
          <label htmlFor="client-kind">Type</label>
          <select id="client-kind" name="kind" defaultValue="PERSON" disabled={!requireTenant || create.isPending || create.isError}>
            <option value="PERSON">Person</option><option value="ORGANIZATION">Organization</option>
          </select>
          <div className="row-actions">
            <button type="submit" disabled={!requireTenant || create.isPending || create.isError}>Create client</button>
            <button type="button" className="secondary" disabled={create.isPending || create.isError} onClick={cancelCreate}>Cancel</button>
          </div>
        </form>
        {create.isError && <div role="alert">
          <p>Creation was not confirmed. To avoid duplicates, retry the original request with the same identifier.</p>
          <button type="button" disabled={create.isPending} onClick={() => { void create.retryLatestCommand().catch(() => undefined); }}>Retry client creation</button>
        </div>}
        <StatusMessage state={create.isError ? null : (create.data ? 'Client created.' : null)} />
      </details>

      <ClientHistoryPanel history={selectedClient ? history.data : undefined} />
    </div>
  );
}
