import {
  createContext,
  useContext,
  useEffect,
  useMemo,
  useState,
  type ReactNode,
} from 'react';
import { getSession, type ActivationUnit } from '../features/session/api';
import { useTenant } from './TenantContext';

export type { ActivationUnit };

interface CapabilityContextValue {
  profileId: string | null;
  profileDigest: string | null;
  capabilities: ReadonlySet<ActivationUnit>;
  ready: boolean;
  error: string | null;
  enabled: (unit: ActivationUnit) => boolean;
  retry: () => void;
}

const CapabilityContext = createContext<CapabilityContextValue | null>(null);
export function CapabilityProvider({ children }: { children: ReactNode }) {
  const { tenantId } = useTenant();
  const [profileId, setProfileId] = useState<string | null>(null);
  const [profileDigest, setProfileDigest] = useState<string | null>(null);
  const [capabilities, setCapabilities] = useState<ReadonlySet<ActivationUnit>>(new Set());
  const [ready, setReady] = useState(false);
  const [error, setError] = useState<string | null>(null);
  // A tenant switch renders before the next effect clears the old snapshot.
  // Keep the previous tenant's capabilities invisible in that render.
  const [resolvedTenantId, setResolvedTenantId] = useState<string | null>(null);
  const [requestVersion, setRequestVersion] = useState(0);

  useEffect(() => {
    const controller = new AbortController();
    setResolvedTenantId(null);
    setReady(false);
    setError(null);
    setProfileId(null);
    setProfileDigest(null);
    setCapabilities(new Set());

    if (!tenantId) {
      return () => controller.abort();
    }

    void (async () => {
      try {
        const session = await getSession(tenantId, controller.signal);
        if (session.tenantId !== tenantId) {
          throw new TypeError('Capability projection belongs to another organization');
        }
        const nextCapabilities = new Set<ActivationUnit>(session.capabilities);
        if (!nextCapabilities.has('foundation')) {
          throw new TypeError('Capability projection is missing foundation');
        }
        if (controller.signal.aborted) return;
        setProfileId(session.profileId);
        setProfileDigest(session.profileDigest);
        setCapabilities(nextCapabilities);
        setResolvedTenantId(tenantId);
        setReady(true);
      } catch (caught) {
        if (controller.signal.aborted) return;
        setError(caught instanceof Error ? caught.message : 'Capability projection unavailable');
        setResolvedTenantId(tenantId);
        setReady(false);
      }
    })();

    return () => controller.abort();
  }, [tenantId, requestVersion]);

  const value = useMemo<CapabilityContextValue>(() => {
    const currentTenant = Boolean(tenantId) && resolvedTenantId === tenantId;
    const currentReady = currentTenant && ready;
    return {
      profileId: currentReady ? profileId : null,
      profileDigest: currentReady ? profileDigest : null,
      capabilities: currentReady ? capabilities : new Set<ActivationUnit>(),
      ready: currentReady,
      error: currentTenant ? error : null,
      enabled: (unit) => currentReady && capabilities.has(unit),
      retry: () => {
        setResolvedTenantId(null);
        setRequestVersion((version) => version + 1);
      },
    };
  }, [tenantId, resolvedTenantId, profileId, profileDigest, capabilities, ready, error]);

  return <CapabilityContext.Provider value={value}>{children}</CapabilityContext.Provider>;
}

export function useCapabilities(): CapabilityContextValue {
  const value = useContext(CapabilityContext);
  if (value === null) throw new Error('CapabilityProvider is missing');
  return value;
}

export function CapabilityBoundary({
  unit,
  children,
}: {
  unit: ActivationUnit;
  children: ReactNode;
}) {
  const { ready, error, enabled } = useCapabilities();
  if (!ready) {
    return (
      <section className="panel" role="status">
        <h2>Capability unavailable</h2>
        <p>{error ?? 'Select a tenant and wait for the authenticated capability projection.'}</p>
      </section>
    );
  }
  if (!enabled(unit)) {
    return (
      <section className="panel" role="status">
        <h2>Capability unavailable</h2>
        <p>This capability is not enabled by the active release profile.</p>
      </section>
    );
  }
  return children;
}
