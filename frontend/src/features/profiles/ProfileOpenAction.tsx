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
  showSaveStatus = false,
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
  showSaveStatus?: boolean;
}) {
  const reasonId = useId();
  const [request, setRequest] = useState<'idle' | 'waiting'>('idle');
  const openInProgress = useRef(false);
  // Lifecycle observations are not local browser admission. A new explicit
  // request during an active Save must reach the same native owner.
  const openable = ['DRAFT', 'READY', 'IN_USE', 'SYNCING'].includes(profile.status);
  const canCheckSave = openable || profile.status === 'DIRTY_LOCAL';
  const unavailable = observation.accessLost ? 'Profile access is no longer available.'
    : !actorId ? 'Organization access is unavailable.'
    : !profile.canOperate ? 'Operator permission is required.'
      : !openable
        ? `Cannot open a ${profile.status} profile.` : blockedReason;
  const unresolved = request === 'waiting' && unavailable === null && !observation.saveObservationComplete;
  // A paused read window is not a native launch failure. Only an explicit user
  // retry is offered; the installed Bridge still owns exclusive launch admission.
  const retry = unresolved && observation.requiresDiagnostics && !observation.polling;
  const pending = unresolved && !retry;
  // A lost owner clears native activity. Recovery guidance then supersedes
  // launch advice without changing native admission or replaying Open.
  const showLaunchHint = !observation.recoveryRequired && !['browser_open', 'browser_open_during_save', 'saving']
    .includes(observation.nativeActivity ?? '');

  useEffect(() => {
    if (unavailable !== null || observation.saveObservationComplete) {
      openInProgress.current = false;
      setRequest('idle');
    } else if (retry) {
      openInProgress.current = false;
    }
  }, [unavailable, observation.saveObservationComplete, retry]);

  const open = (repeat = false) => {
    // Only an explicit second gesture bypasses the CRM observation window.
    // The native per-profile admission and authenticated CURRENT decide
    // whether to reopen, join the active owner, or refuse a foreign writer.
    if ((!repeat && openInProgress.current) || unavailable !== null || !actorId || !openable) return;
    const intentStatus = profile.status === 'DRAFT'
      || (profile.status !== 'READY' && profile.activeGenerationId === null) ? 'DRAFT' : 'READY';
    openInProgress.current = true;
    onError(null);
    try {
      dispatchOpen(tenantId, actorId, profile.profileId, profile.version, intentStatus);
      // Protocol handoff is not a witness of BrowserReady, Close or cloud Saved.
      setRequest('waiting');
      observation.start();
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
        onClick={() => open()}
      >
        {retry ? 'Retry opening' : 'Open browser'}
      </button>
      {pending && <button
        type="button"
        className="secondary"
        aria-label={`Open ${profile.displayName} again on this computer`}
        title="Request another Open; Profile Bridge checks the actual native owner"
        onClick={() => open(true)}
      >
        Open again
      </button>}
      {(!compact || manualCheck || observation.requiresDiagnostics) && <button
        type="button"
        className="secondary"
        aria-label={manualCheck ? 'Check status' : `Check status for ${profile.displayName}`}
        disabled={observation.checking || manualCheck?.disabled}
        onClick={manualCheck?.onClick ?? (() => { void observation.check(); })}
      >
        Check status
      </button>}
      {(showSaveStatus || observation.recoveryRequired) && actorId && profile.canOperate && canCheckSave && !observation.accessLost && (
        <button type="button" className="secondary"
          aria-label={compact && manualCheck ? 'Save status on this computer' : `Save status for ${profile.displayName} on this computer`}
          onClick={() => {
            const intentStatus = profile.status === 'READY'
              || (profile.status !== 'DRAFT' && profile.activeGenerationId !== null) ? 'READY' : 'DRAFT';
            onError(null);
            try {
              openProfileSaveStatus(tenantId, actorId, profile.profileId, profile.version, intentStatus);
              // Recovery may outlast a paused Open observation. Resume the
              // existing read-only window without replaying either command.
              void observation.startRecovery();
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
      {pending && showLaunchHint && (
        <small className="profile-open-reason" role="status">
          {profile.status === 'DRAFT' ? PROFILE_OPEN_REQUESTED : 'Open requested. Look for the browser window.'}
        </small>
      )}
      {retry && showLaunchHint && <small className="profile-open-reason" role="status">Previous launch outcome is unknown. Check the browser before retrying.</small>}
      <ProfileObservationStatus observation={observation} compact={compact} />
      {unavailable && <small className="profile-open-reason" id={reasonId}>{unavailable}</small>}
    </div>
  );
}
