import type { useProfileObservation } from './useProfileObservation';
import { invokeProfileBridgeDiagnostics } from '../../shared/bridgeDiagnostics';

type Observation = ReturnType<typeof useProfileObservation>;

export function ProfileObservationStatus({ observation, compact = false }: { observation: Observation; compact?: boolean }) {
  return (
    <div className="profile-observation">
      {!compact && <small>Status: {observation.statusLabel} · {observation.cloudCopyLabel}</small>}
      {!compact && <small>Last checked: {observation.lastCheckedAt === null
        ? '—' : new Date(observation.lastCheckedAt).toLocaleTimeString()}</small>
      }
      {observation.ownershipLabel && <small>{observation.ownershipLabel}</small>}
      {observation.feedback && <small role="status">{observation.feedback}</small>}
      {!compact && observation.requiresDiagnostics && (
        <button type="button" className="secondary" onClick={invokeProfileBridgeDiagnostics}>Copy diagnostics</button>
      )}
    </div>
  );
}
