import { createRoute, type AnyRoute } from '@tanstack/react-router';
import { lazy } from 'react';

const MailboxDirectory = lazy(() => import('./MailboxDirectory').then(({ MailboxDirectory }) => ({ default: MailboxDirectory })));
const MailboxesWorkspace = lazy(() => import('./MailboxesWorkspace').then(({ MailboxesWorkspace }) => ({ default: MailboxesWorkspace })));

function MailboxesPage() {
  return (
    <div className="page-stack">
      <MailboxDirectory />
      <MailboxesWorkspace />
    </div>
  );
}

export function createMailboxesRoute(parentRoute: AnyRoute) {
  return createRoute({
    getParentRoute: () => parentRoute,
    path: '/mailboxes',
    component: MailboxesPage,
  });
}
