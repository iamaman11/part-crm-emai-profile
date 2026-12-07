import { useEffect, useId, useRef, useState } from 'react';
import { invokeProfileBridgeDiagnostics } from '../../shared/bridgeDiagnostics';
import type { dispatchBrowserProfileOpen, ProfileProjection } from './api';
import { openProfileSaveStatus } from './launchBridge';
import type { useProfileObservation } from './useProfileObservation';
import { ProfileObservationStatus } from './ProfileObservationStatus';

type OpenableProfile = Pick<
  ProfileProjection, 'profileId' | 'displayName' | 'status' | 'version' | 'canOperate' | 'activeGenerationId'
>;

export const PROFILE_OPEN_REQUESTED = 'Open requested. The first launch can take more than a minute.';
const OPEN_RETRY_DELAY_MS = 10_000;
const FIRST_OPEN_RETRY_DELAY_MS = 75_000;

/** A shared profile Open user gesture. The installed Bridge owns launch admission; the
 * CRM read projection only explains whether this actor may request Open.
 */
export function ProfileOpenAction({
  tenantId,
  actorId,
  profile,
  observation,
  dispatchOpen,
  onError,
  compact = false,
  blockedReason = null,
  buttonLabel,
  manualCheck,
}: {
  tenantId: string;
  actorId: string | null;
  profile: OpenableProfile;
  observation: ReturnType<typeof useProfileObservation>;
  dispatchOpen: typeof dispatchBrowserProfileOpen;
  onError: (error: Error | null) => void;
  compact?: boolean;
  blockedReason?: string | null;
  buttonLabel?: string;
  manualCheck?: { onClick: () => void; disabled: boolean };
}) {
  const reasonId = useId();
  const [request, setRequest] = useState<'idle' | 'waiting' | 'retry'>('idle');
  const openInProgress = useRef(false);
  const retryTimer = useRef<ReturnType<typeof setTimeout> | null>(null);
  const openable = profile.status === 'DRAFT' || profile.status === 'READY';
  const canCheckSave = openable || ['IN_USE', 'DIRTY_LOCAL', 'SYNCING'].includes(profile.status);
  const unavailable = observation.accessLost ? 'Profile access is no longer available.'
    : !actorId ? 'Organization access is unavailable.'
    : !profile.canOperate ? 'Operator permission is required.'
      : !openable
        ? `Cannot open a ${profile.status} profile.` : blockedReason;
  const pending = request === 'waiting' && openable && !observation.cloudCopyUpdated;
  const retry = request === 'retry' && openable && !observation.cloudCopyUpdated;

  useEffect(() => {
    if (openable && !observation.accessLost && !observation.cloudCopyUpdated) return;
    if (retryTimer.current !== null) clearTimeout(retryTimer.current);
    retryTimer.current = null;
    openInProgress.current = false;
    setRequest('idle');
  }, [openable, observation.accessLost, observation.cloudCopyUpdated]);

  useEffect(() => () => {
    if (retryTimer.current !== null) clearTimeout(retryTimer.current);
  }, []);

  const open = () => {
    // No asynchronous preflight: the protocol dispatch remains in the actual
    // click and must use this exact row's tenant, actor and profile version.
    if (openInProgress.current || unavailable !== null || !actorId
      || (profile.status !== 'DRAFT' && profile.status !== 'READY')) return;
    openInProgress.current = true;
    onError(null);
    try {
      dispatchOpen(tenantId, actorId, profile.profileId, profile.version, profile.status);
      // Protocol handoff is not a witness of BrowserReady, Close or cloud Saved.
      setRequest('waiting');
      observation.start();
      retryTimer.current = setTimeout(() => {
        openInProgress.current = false;
        retryTimer.current = null;
        setRequest('retry');
      }, profile.status === 'DRAFT' ? FIRST_OPEN_RETRY_DELAY_MS : OPEN_RETRY_DELAY_MS);
    } catch {
      openInProgress.current = false;
      setRequest('idle');
      onError(new Error(`Could not hand off ${profile.displayName} to the installed Profile Bridge. Check the installation and try again.`));
    }
  };

  return (
    <div className={compact ? 'profile-open-control compact' : 'profile-open-control'}>
      <button
        type="button"
        aria-label={retry ? `Retry opening ${profile.displayName}` : buttonLabel ?? `Open browser for ${profile.displayName}`}
        disabled={unavailable !== null || pending}
        aria-describedby={unavailable ? reasonId : undefined}
        title={unavailable ?? 'Open with installed Profile Bridge'}
        onClick={open}
      >
        {retry ? 'Retry opening' : 'Open browser'}
      </button>
      {(!compact || manualCheck || observation.requiresDiagnostics) && <button
        type="button"
        className="secondary"
        aria-label={manualCheck ? 'Check status' : `Check status for ${profile.displayName}`}
        disabled={observation.checking || manualCheck?.disabled}
        onClick={manualCheck?.onClick ?? (() => { void observation.check(); })}
      >
        Check status
      </button>}
      {actorId && profile.canOperate && canCheckSave && !observation.accessLost && (
        <button type="button" className="secondary"
          aria-label={compact && manualCheck ? 'Save status on this computer' : `Save status for ${profile.displayName} on this computer`}
          onClick={() => {
            const intentStatus = profile.status === 'READY'
              || (profile.status !== 'DRAFT' && profile.activeGenerationId !== null) ? 'READY' : 'DRAFT';
            onError(null);
            try {
              openProfileSaveStatus(tenantId, actorId, profile.profileId, profile.version, intentStatus);
            } catch {
              onError(new Error('Could not open Save status in the installed Profile Bridge.'));
            }
          }}>
          Save status on this computer
        </button>
      )}
      {!compact && <details className="profile-row-tools">
        <summary className="inline-summary" aria-label={`More actions for ${profile.displayName}`}>More</summary>
        <button
          type="button"
          className="profile-open-diagnostics"
          onClick={invokeProfileBridgeDiagnostics}
          title="Copy the installed Bridge's redacted local observations; nothing is uploaded"
        >
          Copy diagnostics
        </button>
      </details>}
      {pending && (
        <small className="profile-open-reason" role="status">
          {profile.status === 'DRAFT' ? PROFILE_OPEN_REQUESTED : 'Open requested. Look for the browser window.'}
        </small>
      )}
      <ProfileObservationStatus observation={observation} compact={compact} />
      {unavailable && <small className="profile-open-reason" id={reasonId}>{unavailable}</small>}
    </div>
  );
}
