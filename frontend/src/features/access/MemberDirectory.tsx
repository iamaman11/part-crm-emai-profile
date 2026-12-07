import { useInfiniteQuery } from '@tanstack/react-query';
import { useTenant } from '../../app/TenantContext';
import { listMembers } from './api';
import { StatusMessage } from '../../shared/ui/StatusMessage';

export function MemberDirectory() {
  const { tenantId } = useTenant();
  const query = useInfiniteQuery({
    queryKey: ['operator-query', tenantId, 'members'],
    initialPageParam: null as string | null,
    queryFn: ({ signal, pageParam }) => listMembers(tenantId, signal, pageParam),
    getNextPageParam: (page) => page.nextCursor ?? undefined,
    enabled: tenantId.length > 0,
  });
  const members = query.data?.pages.flatMap((page) => page.members) ?? [];

  return (
    <section className="panel full-span" aria-labelledby="member-directory-title">
      <span className="eyebrow">Live tenant membership</span>
      <h2 id="member-directory-title">Users & access directory</h2>
      <StatusMessage state={query.error ?? (query.isPending ? 'Loading tenant members…' : null)} />
      {!query.isPending && !query.error && members.length === 0 && (
        <p>No members are visible for the active tenant.</p>
      )}
      {members.length > 0 && (
        <div className="table-scroll">
          <table>
            <thead>
              <tr>
                <th scope="col">Actor</th>
                <th scope="col">Role</th>
                <th scope="col">Status</th>
              </tr>
            </thead>
            <tbody>
              {members.map((member) => (
                <tr key={member.actorId}>
                  <td><code>{member.actorId}</code></td>
                  <td>{member.role}</td>
                  <td>{member.status}</td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      )}
      {query.hasNextPage && (
        <button type="button" disabled={query.isFetchingNextPage} onClick={() => { void query.fetchNextPage(); }}>
          {query.isFetchingNextPage ? 'Loading members…' : 'Load more members'}
        </button>
      )}
    </section>
  );
}
