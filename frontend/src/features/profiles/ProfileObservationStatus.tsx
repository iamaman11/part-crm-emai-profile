import type { useProfileObservation } from './useProfileObservation';
import { invokeProfileBridgeDiagnostics } from '../../shared/bridgeDiagnostics';

type Observation = ReturnType<typeof useProfileObservation>;

export function ProfileObservationStatus({ observation }: { observation: Observation }) {
  return (
    <div className="profile-observation">
      <small>Status: {observation.statusLabel} · {observation.cloudCopyLabel}</small>
      <small>Last checked: {observation.lastCheckedAt === null
        ? '—' : new Date(observation.lastCheckedAt).toLocaleTimeString()}</small>
      {observation.feedback && <small role="status">{observation.feedback}</small>}
      {observation.requiresDiagnostics && (
        <button type="button" className="secondary" onClick={invokeProfileBridgeDiagnostics}>Copy diagnostics</button>
      )}
    </div>
  );
}
