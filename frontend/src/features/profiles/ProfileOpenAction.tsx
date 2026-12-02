import { useId, useState } from 'react';
import { invokeProfileBridgeDiagnostics } from '../../shared/bridgeDiagnostics';
import type { dispatchBrowserProfileOpen, ProfileProjection } from './api';
import type { useProfileObservation } from './useProfileObservation';
import { ProfileObservationStatus } from './ProfileObservationStatus';

type OpenableProfile = Pick<ProfileProjection, 'profileId' | 'displayName' | 'status' | 'version' | 'canOperate'>;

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
  const [openRequested, setOpenRequested] = useState(false);
  const unavailable = observation.accessLost ? 'Profile access is no longer available.'
    : !actorId ? 'Organization access is unavailable.'
    : !profile.canOperate ? 'Operator permission is required.'
      : profile.status !== 'DRAFT' && profile.status !== 'READY'
        ? `Cannot open a ${profile.status} profile.` : blockedReason;

  const open = () => {
    // No asynchronous preflight: the protocol dispatch remains in the actual
    // click and must use this exact row's tenant, actor and profile version.
    if (unavailable !== null || !actorId || (profile.status !== 'DRAFT' && profile.status !== 'READY')) return;
    onError(null);
    setOpenRequested(false);
    try {
      dispatchOpen(tenantId, actorId, profile.profileId, profile.version, profile.status);
      // Protocol handoff is not a witness of BrowserReady, Close or cloud Saved.
      setOpenRequested(true);
      observation.start();
    } catch {
      onError(new Error(`Could not hand off ${profile.displayName} to the installed Profile Bridge. Check the installation and try again.`));
    }
  };

  return (
    <div className={compact ? 'profile-open-control compact' : 'profile-open-control'}>
      <button
        type="button"
        aria-label={buttonLabel ?? `Open browser for ${profile.displayName}`}
        disabled={unavailable !== null}
        aria-describedby={unavailable ? reasonId : undefined}
        title={unavailable ?? 'Open with installed Profile Bridge'}
        onClick={open}
      >
        Open browser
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
      {openRequested && (observation.polling || !observation.feedback) && (
        <small className="profile-open-reason" role="status">
          {PROFILE_OPEN_REQUESTED}
        </small>
      )}
      <ProfileObservationStatus observation={observation} compact={compact} />
      {unavailable && <small className="profile-open-reason" id={reasonId}>{unavailable}</small>}
    </div>
  );
}
