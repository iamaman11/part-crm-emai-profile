import type { ClientProjection } from './api';
import { StatusBadge } from '../../shared/ui/StatusBadge';

export function ClientRegistryList({
  clients,
  selectedClientId, search, showArchived, onSearch, onShowArchived, loadMore, loadingMore,
  onSelect,
  onCreate,
}: {
  clients: ReadonlyArray<ClientProjection>;
  selectedClientId: string | null;
  search: string;
  showArchived: boolean;
  onSearch: (value: string) => void;
  onShowArchived: (value: boolean) => void;
  loadMore?: (() => void) | undefined;
  loadingMore?: boolean;
  onSelect: (clientId: string) => void;
  onCreate: (source: HTMLButtonElement) => void;
}) {
  return (
    <section className="panel">
      <h2>Clients</h2>
      <div className="list-toolbar">
        <label className="search-field">Search clients
          <input type="search" maxLength={200} value={search} onChange={(event) => onSearch(event.target.value)} placeholder="Name or ID" />
        </label>
      </div>
      <label className="muted">
        <input type="checkbox" checked={showArchived} onChange={(event) => onShowArchived(event.target.checked)} />
        Show archived
      </label>
      {clients.length === 0 ? (
        <p>{search || !showArchived ? 'No clients match this search or filter.' : 'No clients are available in this organization.'}</p>
      ) : (
        <div className="client-registry-list">
          {clients.map((client) => (
            <button
              className="client-picker"
              key={client.clientId}
              type="button"
              aria-pressed={selectedClientId === client.clientId}
              onClick={() => onSelect(client.clientId)}
            >
              <span><span className="client-name">{client.displayName}</span><span className="client-kind">{client.kind === 'PERSON' ? 'Person' : 'Organization'}</span></span>
              <StatusBadge status={client.status} />
            </button>
          ))}
        </div>
      )}
      {loadMore && <button type="button" disabled={loadingMore} onClick={loadMore}>Load more clients</button>}
      <button type="button" className="secondary" onClick={(event) => onCreate(event.currentTarget)}>
        + Create client
      </button>
    </section>
  );
}
