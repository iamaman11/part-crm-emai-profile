import {
  acceptTenantInvitation as acceptTenantInvitationOperation,
  bootstrapInitialOrganization as bootstrapInitialOrganizationOperation,
  createTenantInvitation as createTenantInvitationOperation,
  listMembers as listMembersOperation,
  transferTenantOwner as transferTenantOwnerOperation,
  updateMembershipStatus as updateMembershipStatusOperation,
} from '../../shared/api/generated/operations';
import type { MemberListPageDto } from '../../shared/api/generated/operations';

export function bootstrapOwner(
  input: { tenantDisplayName: string },
  idempotencyKey: string,
) {
  return bootstrapInitialOrganizationOperation({
    body: input,
    idempotencyKey,
  });
}

export function transferOwner(
  tenantId: string,
  input: { nextOwnerActorId: string; currentOwnerVersion: number; nextOwnerVersion: number },
  idempotencyKey: string,
) {
  return transferTenantOwnerOperation({
    tenantId,
    body: input,
    idempotencyKey,
  });
}

export function createInvitation(
  tenantId: string,
  input: { invitationId: string; invitedEmail: string; expiresAtMs: number },
  idempotencyKey: string,
) {
  return createTenantInvitationOperation({
    tenantId,
    body: input,
    idempotencyKey,
  });
}

export function acceptInvitation(
  tenantId: string,
  invitationId: string,
  idempotencyKey: string,
) {
  return acceptTenantInvitationOperation({
    tenantId,
    invitationId,
    body: {},
    idempotencyKey,
  });
}

export function listMembers(
  tenantId: string,
  signal?: AbortSignal,
  cursor?: string | null,
  limit = 50,
): Promise<MemberListPageDto> {
  return listMembersOperation({
    tenantId,
    limit,
    includeVersion: true,
    ...(cursor === null || cursor === undefined ? {} : { cursor }),
    ...(signal === undefined ? {} : { signal }),
  });
}

export function updateMembershipStatus(
  tenantId: string,
  actorId: string,
  input: { status: 'ACTIVE' | 'SUSPENDED' | 'REVOKED'; expectedVersion: number },
  idempotencyKey: string,
) {
  return updateMembershipStatusOperation({
    tenantId,
    actorId,
    body: input,
    idempotencyKey,
  });
}
