import { useInfiniteQuery, useQueryClient } from '@tanstack/react-query';
import { useTenant } from '../../app/TenantContext';
import { ApiProblem } from '../../shared/api/openapi-runtime';
import { ConfirmAction } from '../../shared/ui/ConfirmAction';
import { StatusMessage } from '../../shared/ui/StatusMessage';
import { useLogicalCommandMutation } from '../../shared/ui/useLogicalCommandMutation';
import { listMembers, updateMembershipStatus } from './api';

export function MemberDirectory() {
  const { tenantId, contexts } = useTenant();
  const owner = contexts.some((context) => context.tenantId === tenantId && context.role === 'TENANT_OWNER');
  const cache = useQueryClient();
  const queryKey = ['operator-query', tenantId, 'members'] as const;
  const query = useInfiniteQuery({
    queryKey,
    initialPageParam: null as string | null,
    queryFn: ({ signal, pageParam }) => listMembers(tenantId, signal, pageParam),
    getNextPageParam: (page) => page.nextCursor ?? undefined,
    enabled: tenantId.length > 0,
  });
  const changeStatus = useLogicalCommandMutation(
    (input: { actorId: string; version: number; status: 'ACTIVE' | 'SUSPENDED' | 'REVOKED' }, key) =>
      updateMembershipStatus(tenantId, input.actorId, { status: input.status, expectedVersion: input.version }, key),
    {
      onSuccess: () => cache.invalidateQueries({ queryKey }),
      onError: (error) => {
        if (error instanceof ApiProblem && error.status === 409) {
          return cache.invalidateQueries({ queryKey });
        }
      },
    },
  );
  const busy = changeStatus.isPending || query.isFetching || query.isError;
  const members = query.data?.pages.flatMap((page) => page.members) ?? [];

  return (
    <section className="panel full-span" aria-labelledby="member-directory-title">
      <span className="eyebrow">Live tenant membership</span>
      <h2 id="member-directory-title">Users & access directory</h2>
      <StatusMessage state={query.error ?? (query.isPending ? 'Loading tenant members…' : null)} />
      <StatusMessage state={changeStatus.error ?? (changeStatus.data ? 'Member access updated.' : null)} />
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
                {owner && <th scope="col">Access actions</th>}
              </tr>
            </thead>
            <tbody>
              {members.map((member) => {
                const { version } = member;
                return (
                <tr key={member.actorId}>
                  <td><code>{member.actorId}</code></td>
                  <td>{member.role}</td>
                  <td>{member.status}</td>
                  {owner && <td>
                    {member.role === 'MEMBER' && member.status !== 'REVOKED' && version !== undefined && (
                      <div className="action-row">
                        <button type="button" disabled={busy} onClick={() => changeStatus.mutate({
                          actorId: member.actorId, version,
                          status: member.status === 'ACTIVE' ? 'SUSPENDED' : 'ACTIVE',
                        })}>{member.status === 'ACTIVE' ? 'Suspend access' : 'Restore access'}</button>
                        <ConfirmAction
                          label="revoke access"
                          consequence="Revocation permanently ends this membership."
                          disabled={busy}
                          onConfirm={() => changeStatus.mutateAsync({
                            actorId: member.actorId, version, status: 'REVOKED',
                          }).then(() => undefined).catch(() => undefined)}
                        />
                      </div>
                    )}
                  </td>}
                </tr>
                );
              })}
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
