import { useTenant } from '../../app/TenantContext';
import { createInvitation, transferOwner } from './api';
import { ConfirmAction } from '../../shared/ui/ConfirmAction';
import { StatusMessage } from '../../shared/ui/StatusMessage';
import { useLogicalCommandMutation } from '../../shared/ui/useLogicalCommandMutation';

function field(data: FormData, name: string): string {
  return String(data.get(name) ?? '').trim();
}

const INVITATION_LIFETIME_MS = 24 * 60 * 60 * 1000;

export function AccessWorkspace() {
  const { tenantId } = useTenant();
  const invitation = useLogicalCommandMutation((input: { invitationId: string; invitedEmail: string; expiresAtMs: number }, idempotencyKey) => createInvitation(tenantId, input, idempotencyKey));
  const invitationLink = invitation.data ? new URL('/users', window.location.origin) : null;
  if (invitationLink && invitation.data) {
    invitationLink.hash = new URLSearchParams({ tenant: tenantId, invitation: invitation.data.resourceId }).toString();
  }
  const owner = useLogicalCommandMutation((input: { nextOwnerActorId: string; currentOwnerVersion: number; nextOwnerVersion: number }, idempotencyKey) => transferOwner(tenantId, input, idempotencyKey));
  const enabled = tenantId.length > 0;

  return (
    <div className="workspace-grid">
      <section className="panel">
        <h2>Invite a member</h2>
        <p>Share the link with the person you invite. It expires after 24 hours.</p>
        <form className="stack-form" onSubmit={(event) => {
          event.preventDefault();
          const data = new FormData(event.currentTarget);
          invitation.mutate({
            invitationId: `invitation_${globalThis.crypto.randomUUID()}`,
            invitedEmail: field(data, 'email'),
            expiresAtMs: Date.now() + INVITATION_LIFETIME_MS,
          });
        }}>
          <label>Email address<input name="email" type="email" maxLength={320} required disabled={!enabled} /></label>
          <button type="submit" disabled={!enabled || invitation.isPending}>Create invitation</button>
        </form>
        <StatusMessage state={invitation.error ?? (invitationLink ? 'Invitation created.' : null)} />
        {invitation.isError && <button type="button" onClick={() => { void invitation.retryLatestCommand().catch(() => undefined); }}>
          Retry original invitation
        </button>}
        {invitationLink && <label>Invitation link<input readOnly value={invitationLink.href} /></label>}
      </section>

      <OwnerTransferPanel disabled={!enabled || owner.isPending} onTransfer={(input) => owner.mutateAsync(input).then(() => undefined)} />
      <StatusMessage state={owner.error ?? (owner.data ? `${owner.data.resultCode}: ${owner.data.resourceId}` : null)} />
    </div>
  );
}

function OwnerTransferPanel({ disabled, onTransfer }: { disabled: boolean; onTransfer: (input: { nextOwnerActorId: string; currentOwnerVersion: number; nextOwnerVersion: number }) => Promise<void> }) {
  let pending: { nextOwnerActorId: string; currentOwnerVersion: number; nextOwnerVersion: number } | null = null;
  return (
    <section className="panel">
      <span className="eyebrow">High-impact ceremony</span><h2>Transfer owner</h2>
      <form className="stack-form" onSubmit={(event) => event.preventDefault()}>
        <label>Next owner actor ID<input name="nextOwnerActorId" required disabled={disabled} /></label>
        <label>Current owner version<input name="currentOwnerVersion" type="number" min="1" defaultValue="1" required disabled={disabled} /></label>
        <label>Next owner version<input name="nextOwnerVersion" type="number" min="1" defaultValue="1" required disabled={disabled} /></label>
        <ConfirmAction
          label="transfer tenant ownership"
          consequence="Ownership is singular. This command changes the tenant owner and must only be confirmed with the expected versions shown by trusted operational evidence."
          disabled={disabled}
          onConfirm={async () => {
            const form = document.activeElement?.closest('form');
            if (!(form instanceof HTMLFormElement)) throw new Error('Owner transfer form is unavailable');
            const data = new FormData(form);
            pending = { nextOwnerActorId: field(data, 'nextOwnerActorId'), currentOwnerVersion: Number(field(data, 'currentOwnerVersion')), nextOwnerVersion: Number(field(data, 'nextOwnerVersion')) };
            await onTransfer(pending);
          }}
        />
      </form>
    </section>
  );
}
