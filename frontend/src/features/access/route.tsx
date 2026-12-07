import { createRoute, type AnyRoute } from '@tanstack/react-router';
import { AccessWorkspace } from './AccessWorkspace';
import { MemberDirectory } from './MemberDirectory';
import { useTenant } from '../../app/TenantContext';
import { StatusMessage } from '../../shared/ui/StatusMessage';
import { useLogicalCommandMutation } from '../../shared/ui/useLogicalCommandMutation';
import { acceptInvitation } from './api';

const opaqueId = /^[A-Za-z0-9_-]{8,96}$/;

function InvitationAcceptance({ tenant, invitation }: { tenant: string; invitation: string }) {
  const accept = useLogicalCommandMutation((_, key) => acceptInvitation(tenant, invitation, key));
  return (
    <section className="panel">
      <h2>Accept invitation</h2>
      <p>Sign in with the email address that received this invitation.</p>
      {accept.data
        ? <p role="status">Invitation accepted. <a href="/">Open workspace</a></p>
        : <button type="button" disabled={accept.isPending} onClick={() => {
          if (accept.isError) {
            void accept.retryLatestCommand().catch(() => undefined);
          } else {
            accept.mutate(undefined);
          }
        }}>
          {accept.isPending ? 'Accepting…' : accept.isError ? 'Retry acceptance' : 'Accept invitation'}
        </button>}
      <StatusMessage state={accept.error} />
    </section>
  );
}

export function UsersPage() {
  const { tenantId, contexts } = useTenant();
  const isOwner = contexts.some((entry) => entry.tenantId === tenantId && entry.role === 'TENANT_OWNER');
  const invitationLink = new URLSearchParams(window.location.hash.slice(1));
  const invitation = invitationLink.get('invitation');
  const invitedTenant = invitationLink.get('tenant');
  if (invitation !== null && invitedTenant !== null && opaqueId.test(invitation) && opaqueId.test(invitedTenant)) {
    return <InvitationAcceptance key={`${invitedTenant}:${invitation}`} tenant={invitedTenant} invitation={invitation} />;
  }
  return (
    <div className="page-stack">
      <MemberDirectory key={tenantId} />
      {isOwner ? (
        <>
          <section className="panel" aria-label="Advanced owner operations">
            <h2>Advanced owner operations</h2>
            <p>
              Ownership transfer requires a verified member identifier and current server versions.
            </p>
          </section>
          <AccessWorkspace key={tenantId} />
        </>
      ) : (
        <section className="panel" aria-label="Membership operations unavailable">
          <h2>Membership directory</h2>
          <p>
            This view is read-only. Invitations, role changes and owner transfer are
            restricted to the existing owner-governed command path; no ordinary
            member action or approval is implied by this directory.
          </p>
        </section>
      )}
    </div>
  );
}

export function createAccessRoute(parentRoute: AnyRoute) {
  return createRoute({
    getParentRoute: () => parentRoute,
    path: '/users',
    component: UsersPage,
  });
}
