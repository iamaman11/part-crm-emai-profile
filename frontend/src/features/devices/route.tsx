import { Link, createRoute, type AnyRoute } from '@tanstack/react-router';
import { useCapabilities } from '../../app/CapabilityContext';
import { DevicePairingPanel } from './DevicePairingPanel';

import { useTenant } from '../../app/TenantContext';

function DevicesPage() {
  const { tenantId } = useTenant();
  const { ready, error, enabled, retry } = useCapabilities();
  return (
    <div className="page-stack">
      <section className="hero panel">
        <span className="eyebrow">Device / Bridge boundary</span>
        <h2>Device operations</h2>
        <p>
          Device claim, heartbeat, generation upload and outcome endpoints remain machine-authenticated
          protocol surfaces. Browser participation is limited to the explicit one-time authorization used
          to bind a non-exportable Profile Bridge device key to the signed-in actor.
        </p>
      </section>
      <DevicePairingPanel />
      {!ready && (
        <section className="panel" role={error ? 'alert' : 'status'}>
          <p>{error ? 'Availability could not be checked.' : 'Checking available features…'}</p>
          {error && <button type="button" onClick={retry}>Check availability again</button>}
        </section>
      )}
      <section className="workspace-grid">
        <article className="panel">
          <h3>Profile execution state</h3>
          <p>Inspect canonical profile generations, coordinator ownership and recovery state.</p>
          {ready && (enabled('browser_profiles')
            ? <Link to="/profiles" search={{ tenant: tenantId || undefined }}>Open profiles</Link>
            : <p>Browser profiles are disabled for this workspace.</p>)}
        </article>
        <article className="panel">
          <h3>Browser mailbox lane</h3>
          <p>Inspect governed mailbox binding metadata without turning browser execution into a web command.</p>
          {ready && (enabled('mailbox_admin')
            ? <Link to="/mailboxes" search={{ tenant: tenantId || undefined }}>Open mailboxes</Link>
            : <p>Mailboxes are disabled for this workspace.</p>)}
        </article>
      </section>
    </div>
  );
}

export function createDevicesRoute(parentRoute: AnyRoute) {
  return createRoute({
    getParentRoute: () => parentRoute,
    path: '/devices',
    component: DevicesPage,
  });
}
