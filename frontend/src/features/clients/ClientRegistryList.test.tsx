import { fireEvent, render, screen } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';
import type { ClientProjection } from './api';
import { ClientRegistryList } from './ClientRegistryList';

const clients: ClientProjection[] = [
  { clientId: 'client_b', displayName: 'Beta Sales', kind: 'ORGANIZATION', status: 'ACTIVE', version: 1 },
  { clientId: 'client_a', displayName: 'Alpha Contact', kind: 'PERSON', status: 'ACTIVE', version: 2 },
  { clientId: 'client_old', displayName: 'Old Project', kind: 'ORGANIZATION', status: 'ARCHIVED', version: 3 },
];

describe('ClientRegistryList browsing controls', () => {
  it('forwards search, filters and continuation and retains the selected client', () => {
    const onSelect = vi.fn();
    const onSearch = vi.fn();
    const onShowArchived = vi.fn();
    const loadMore = vi.fn();
    const onCreate = vi.fn();
    render(<ClientRegistryList clients={clients} selectedClientId="client_old" onSelect={onSelect}
      onSearch={onSearch} search="" showArchived={false} onShowArchived={onShowArchived}
      loadMore={loadMore} onCreate={onCreate} />);
    expect(screen.getByText('Old Project').closest('button')?.getAttribute('aria-pressed')).toBe('true');
    fireEvent.change(screen.getByRole('searchbox'), { target: { value: 'alpha' } });
    expect(onSearch).toHaveBeenCalledWith('alpha');
    fireEvent.click(screen.getByRole('checkbox', { name: 'Show archived' }));
    expect(onShowArchived).toHaveBeenCalledWith(true);
    fireEvent.click(screen.getByRole('button', { name: 'Load more clients' }));
    expect(loadMore).toHaveBeenCalledOnce();
    fireEvent.click(screen.getByRole('button', { name: /Alpha Contact/ }));
    expect(onSelect).toHaveBeenCalledWith('client_a');
    fireEvent.click(screen.getByRole('button', { name: '+ Create client' }));
    expect(onCreate.mock.calls[0]![0]).toBeInstanceOf(HTMLButtonElement);
  });
});
