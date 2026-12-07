import { createRoute, lazyRouteComponent, type AnyRoute } from '@tanstack/react-router';

export function createSettingsRoute(parentRoute: AnyRoute) {
  return createRoute({
    getParentRoute: () => parentRoute,
    path: '/settings',
    component: lazyRouteComponent(() => import('./SettingsWorkspace'), 'SettingsWorkspace'),
  });
}
