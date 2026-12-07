const PROFILE_BRIDGE_OPEN = /^profilebridge:\/\/open\/v2\/[A-Za-z0-9_-]{8,96}\/[A-Za-z0-9_-]{8,96}\/[A-Za-z0-9_-]{8,96}\/[1-9][0-9]{0,18}\/(?:DRAFT|READY)$/;
const PROFILE_BRIDGE_DELETE = /^profilebridge:\/\/delete\/v1\/[A-Za-z0-9_-]{8,96}\/[A-Za-z0-9_-]{8,96}\/[A-Za-z0-9_-]{8,96}\/[1-9][0-9]{0,18}$/;
const PROFILE_BRIDGE_LOCAL_COPY = /^profilebridge:\/\/local-copy\/v1\/[A-Za-z0-9_-]{8,96}\/[A-Za-z0-9_-]{8,96}\/[A-Za-z0-9_-]{8,96}\/[1-9][0-9]{0,18}$/;

/** One installed native Bridge URI, assembled from the already loaded
 * authenticated tenant context and selected CRM profile projection.
 * No per-Open cloud command or extra state owner is required.
 */
export function localProfileOpenUri(
  tenantId: string,
  actorId: string,
  profileId: string,
  version: number,
  status: 'DRAFT' | 'READY',
): string {
  if (!Number.isSafeInteger(version) || version <= 0) {
    throw new Error('Invalid local profile version');
  }
  const uri = `profilebridge://open/v2/${tenantId}/${actorId}/${profileId}/${version}/${status}`;
  if (!PROFILE_BRIDGE_OPEN.test(uri)) {
    throw new Error('Invalid native profile Open context');
  }
  return uri;
}

export function invokeProfileBridgeLaunch(launchUri: string): void {
  if (!PROFILE_BRIDGE_OPEN.test(launchUri)) throw new Error('Profile Bridge open response failed closed');
  globalThis.location.assign(launchUri);
}

export function profileSaveStatusUri(
  tenantId: string,
  actorId: string,
  profileId: string,
  version: number,
  status: 'DRAFT' | 'READY',
): string {
  const uri = localProfileOpenUri(tenantId, actorId, profileId, version, status);
  return uri.replace('profilebridge://open/v2/', 'profilebridge://save-status/v1/');
}

export function openProfileSaveStatus(
  tenantId: string,
  actorId: string,
  profileId: string,
  version: number,
  status: 'DRAFT' | 'READY',
): void {
  globalThis.location.assign(profileSaveStatusUri(tenantId, actorId, profileId, version, status));
}

/** A terminal D1 receipt is not deletion authority. The installed Bridge
 * re-verifies DELETED using its own signed device-session GET and checks the
 * OS native lock before removing only the selected local CURRENT.
 */
export function localProfileDeleteUri(
  tenantId: string, actorId: string, profileId: string, terminalVersion: number,
): string {
  if (!Number.isSafeInteger(terminalVersion) || terminalVersion <= 0) {
    throw new Error('Invalid terminal profile version');
  }
  const uri = `profilebridge://delete/v1/${tenantId}/${actorId}/${profileId}/${terminalVersion}`;
  if (!PROFILE_BRIDGE_DELETE.test(uri)) throw new Error('Invalid native deletion context');
  return uri;
}

export function invokeProfileBridgeDeletion(deleteUri: string): void {
  if (!PROFILE_BRIDGE_DELETE.test(deleteUri)) throw new Error('Profile Bridge Delete failed closed');
  globalThis.location.assign(deleteUri);
}

/** An explicit request, not a cloud authorization grant. The installed Bridge
 * independently proves exact READY VERIFIED CURRENT and clean native bytes.
 */
export function localReadyCopyEvictionUri(
  tenantId: string, actorId: string, profileId: string, readyVersion: number,
): string {
  if (!Number.isSafeInteger(readyVersion) || readyVersion <= 0) {
    throw new Error('Invalid READY profile version');
  }
  const uri = `profilebridge://local-copy/v1/${tenantId}/${actorId}/${profileId}/${readyVersion}`;
  if (!PROFILE_BRIDGE_LOCAL_COPY.test(uri)) throw new Error('Invalid READY local copy request');
  return uri;
}

export function invokeReadyCopyEviction(uri: string): void {
  if (!PROFILE_BRIDGE_LOCAL_COPY.test(uri)) throw new Error('Profile Bridge local copy request failed closed');
  globalThis.location.assign(uri);
}
