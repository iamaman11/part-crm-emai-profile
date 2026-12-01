import {
  invokeProfileBridgeLaunch, localProfileOpenUri, invokeProfileBridgeDeletion, localProfileDeleteUri,
  invokeReadyCopyEviction, localReadyCopyEvictionUri,
} from './launchBridge';
import {
  activateProfileGeneration as activateProfileGenerationOperation,
  assignProfileToClient as assignProfileToClientOperation,
  createProfileMetadata as createProfileMetadataOperation,
  renameProfileMetadata as renameProfileMetadataOperation,
  deleteProfileMetadata as deleteProfileMetadataOperation,
  deactivateProfileGeneration as deactivateProfileGenerationOperation,
  detachProfileFromClient as detachProfileFromClientOperation,
  getProfileCoordinator as getProfileCoordinatorOperation,
  getProfileGeneration as getProfileGenerationOperation,
  getProfileMetadata as getProfileMetadataOperation,
  grantProfileAccess as grantProfileAccessOperation,
  issueProfileCoordinatorCommand as issueProfileCoordinatorCommandOperation,
  listProfiles as listProfilesOperation,
  quarantineProfileGeneration as quarantineProfileGenerationOperation,
  registerProfileGeneration as registerProfileGenerationOperation,
  revokeProfileAccess as revokeProfileAccessOperation,
  verifyProfileGeneration as verifyProfileGenerationOperation,
} from '../../shared/api/generated/operations';
import type {
  ActivateProfileGenerationRequest,
  AssignmentRequest,
  CoordinatorCommandDto as GeneratedCoordinatorCommandDto,
  CoordinatorCommandRequestDto,
  CoordinatorResponseDto,
  MutationReceipt,
  OperatorProfileDirectoryFilter,
  ProfileCreateRequest,
  ProfileRenameRequest,
  ProfileDeleteResponse,
  ProfileDetachmentRequest,
  ProfileGenerationResponse,
  ProfileGrantRequest,
  ProfileListPageDto,
  ProfileView,
  RegisterProfileGenerationRequest,
  VerifyProfileGenerationRequest,
} from '../../shared/api/generated/operations';

export type CreateProfileInput = ProfileCreateRequest;
export type RenameProfileInput = ProfileRenameRequest;
export type AssignProfileInput = AssignmentRequest;
export type DetachProfileInput = ProfileDetachmentRequest;
export type SetProfileGrantInput = ProfileGrantRequest;
export type RegisterGenerationInput = RegisterProfileGenerationRequest;
export type VerifyGenerationInput = VerifyProfileGenerationRequest;
export type ChangeGenerationActivationInput = { readonly expectedProfileVersion: number };
export type QuarantineGenerationInput = { readonly expectedGenerationVersion: number };
export type ProfileProjection = ProfileView;
export type GenerationProjection = ProfileGenerationResponse;
export type CoordinatorResponse = CoordinatorResponseDto;
export type CoordinatorCommandDto = GeneratedCoordinatorCommandDto;
export type { CoordinatorCommandRequestDto, ProfileListPageDto };
export type ProfileDirectoryStatus = OperatorProfileDirectoryFilter;

export function listProfiles(
  tenantId: string,
  signal?: AbortSignal,
  cursor?: string | null,
  limit = 50,
  filter?: { search?: string; status?: ProfileDirectoryStatus },
): Promise<ProfileListPageDto> {
  return listProfilesOperation({
    tenantId,
    limit,
    ...(cursor === undefined || cursor === null ? {} : { cursor }),
    ...(filter?.search ? { search: filter.search } : {}),
    ...(filter?.status ? { status: filter.status } : {}),
    ...(signal === undefined ? {} : { signal }),
  });
}

export function getProfile(tenantId: string, profileId: string): Promise<ProfileProjection> {
  return getProfileMetadataOperation({ tenantId, profileId });
}

export function createProfile(
  tenantId: string,
  profileId: string,
  displayName: string,
  idempotencyKey: string,
  clientId?: string,
): Promise<MutationReceipt> {
  return createProfileMetadataOperation({
    tenantId,
    body: { profileId, displayName, ...(clientId === undefined ? {} : { clientId }) },
    idempotencyKey,
  });
}

export function renameProfile(tenantId: string, profileId: string, body: RenameProfileInput, idempotencyKey: string): Promise<MutationReceipt> {
  return renameProfileMetadataOperation({ tenantId, profileId, body, idempotencyKey });
}

export function deleteProfile(
  tenantId: string,
  profileId: string,
  expectedProfileVersion: number,
): Promise<ProfileDeleteResponse> {
  // One user command; the existing Worker cron owns durable DELETING replay.
  return deleteProfileMetadataOperation({
    tenantId,
    profileId,
    body: { expectedProfileVersion },
  });
}

export function assignProfile(
  tenantId: string,
  profileId: string,
  input: AssignProfileInput,
  idempotencyKey: string,
): Promise<MutationReceipt> {
  return assignProfileToClientOperation({
    tenantId,
    profileId,
    body: input,
    idempotencyKey,
  });
}

export function detachProfile(
  tenantId: string,
  profileId: string,
  input: DetachProfileInput,
  idempotencyKey: string,
): Promise<MutationReceipt> {
  return detachProfileFromClientOperation({
    tenantId,
    profileId,
    body: input,
    idempotencyKey,
  });
}

export function setProfileGrant(
  tenantId: string,
  profileId: string,
  actorId: string,
  input: SetProfileGrantInput,
  idempotencyKey: string,
  revoke = false,
): Promise<MutationReceipt | undefined> {
  const command = {
    tenantId,
    profileId,
    actorId,
    body: input,
    idempotencyKey,
  };
  return revoke ? revokeProfileAccessOperation(command) : grantProfileAccessOperation(command);
}

export function getGeneration(
  tenantId: string,
  profileId: string,
  generationId: string,
): Promise<GenerationProjection> {
  return getProfileGenerationOperation({ tenantId, profileId, generationId });
}

export function registerGeneration(
  tenantId: string,
  profileId: string,
  input: RegisterGenerationInput,
  idempotencyKey: string,
): Promise<MutationReceipt> {
  return registerProfileGenerationOperation({
    tenantId,
    profileId,
    body: input,
    idempotencyKey,
  });
}

export function verifyGeneration(
  tenantId: string,
  profileId: string,
  generationId: string,
  input: VerifyGenerationInput,
  idempotencyKey: string,
): Promise<MutationReceipt> {
  return verifyProfileGenerationOperation({
    tenantId,
    profileId,
    generationId,
    body: input,
    idempotencyKey,
  });
}

export function changeGenerationActivation(
  tenantId: string,
  profileId: string,
  generationId: string,
  expectedProfileVersion: number,
  activate: boolean,
  idempotencyKey: string,
): Promise<MutationReceipt> {
  const command = {
    tenantId,
    profileId,
    generationId,
    body: { expectedProfileVersion },
    idempotencyKey,
  };
  return activate
    ? activateProfileGenerationOperation(command)
    : deactivateProfileGenerationOperation(command);
}

export function quarantineGeneration(
  tenantId: string,
  profileId: string,
  generationId: string,
  expectedGenerationVersion: number,
  idempotencyKey: string,
): Promise<MutationReceipt> {
  return quarantineProfileGenerationOperation({
    tenantId,
    profileId,
    generationId,
    body: { expectedGenerationVersion },
    idempotencyKey,
  });
}

export function getCoordinator(tenantId: string, profileId: string): Promise<CoordinatorResponse> {
  return getProfileCoordinatorOperation({ tenantId, profileId });
}

export function commandCoordinator(
  tenantId: string,
  profileId: string,
  input: CoordinatorCommandRequestDto,
): Promise<CoordinatorResponse> {
  return issueProfileCoordinatorCommandOperation({ tenantId, profileId, body: input });
}

export function dispatchBrowserProfileOpen(
  tenantId: string,
  actorId: string,
  profileId: string,
  expectedVersion: number,
  status: 'DRAFT' | 'READY',
): void {
  // The profile and authenticated tenant context are already selected.
  // Installed Bridge still enforces device binding, local version and OS lock.
  invokeProfileBridgeLaunch(
    localProfileOpenUri(tenantId, actorId, profileId, expectedVersion, status),
  );
}

/** Local deletion is an explicit installed Bridge effect. Cloud DELETE/terminal
 * projection is a prerequisite, never delegated to the browser.
 */
export function dispatchBrowserProfileDelete(
  tenantId: string, actorId: string, profileId: string, terminalVersion: number,
): void {
  invokeProfileBridgeDeletion(localProfileDeleteUri(tenantId, actorId, profileId, terminalVersion));
}

export function dispatchReadyLocalCopyEviction(
  tenantId: string, actorId: string, profileId: string, readyVersion: number,
): void {
  invokeReadyCopyEviction(localReadyCopyEvictionUri(tenantId, actorId, profileId, readyVersion));
}
