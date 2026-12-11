import {
  createRoute,
  Link,
  type AnyRoute,
  useNavigate,
  useParams,
} from '@tanstack/react-router';
import { createContext, lazy, useContext, useState, type ReactNode } from 'react';
import { useTenant } from '../../app/TenantContext';
import type { ProfileDirectoryFilters } from './ProfileDirectory';

const ProfileDirectory = lazy(() => import('./ProfileDirectory').then(({ ProfileDirectory }) => ({ default: ProfileDirectory })));
const ProfilesWorkspace = lazy(() => import('./ProfilesWorkspace').then(({ ProfilesWorkspace }) => ({ default: ProfilesWorkspace })));

const DirectoryFilters = createContext<[
  ProfileDirectoryFilters, (filters: ProfileDirectoryFilters) => void,
] | null>(null);
const emptyFilters: ProfileDirectoryFilters = { search: '', status: 'ACTIVE' };

export function ProfileDirectoryPreferences({ children }: { children: ReactNode }) {
  const { tenantId, contexts } = useTenant();
  const actorId = contexts.find((context) => context.tenantId === tenantId)?.actorId;
  const [saved, setSaved] = useState<{ tenantId: string; actorId: string | undefined; filters: ProfileDirectoryFilters } | null>(null);
  const filters = saved?.tenantId === tenantId && saved.actorId === actorId ? saved.filters : emptyFilters;
  return (
    <DirectoryFilters.Provider value={[filters, (filters) => setSaved({ tenantId, actorId, filters })]}>
      {children}
    </DirectoryFilters.Provider>
  );
}

function useProfileSelectionNavigation() {
  const navigate = useNavigate();
  const { tenantId } = useTenant();
  return (profileId: string) => {
    void navigate({ to: '/profiles/$profileId', params: { profileId }, search: { tenant: tenantId || undefined } });
  };
}

function ProfilesIndexPage() {
  const onSelect = useProfileSelectionNavigation();
  const directory = useContext(DirectoryFilters);
  if (!directory) throw new Error('Profiles layout is missing');
  const [filters, setFilters] = directory;
  return (
    <div className="page-stack">
      <ProfileDirectory onSelect={onSelect} filters={filters} onFiltersChange={setFilters} />
      <ProfilesWorkspace onProfileSelected={onSelect} />
    </div>
  );
}

function ProfileDetailPage() {
  const { tenantId } = useTenant();
  const params = useParams({ strict: false });
  const selectedProfileId = typeof params.profileId === 'string' ? params.profileId : null;
  const onSelect = useProfileSelectionNavigation();
  return (
    <div className="page-stack">
      <div className="action-row">
        <Link to="/profiles" search={{ tenant: tenantId || undefined }}>← All profiles</Link>
      </div>
      <ProfilesWorkspace selectedProfileId={selectedProfileId} onProfileSelected={onSelect} />
    </div>
  );
}

export function createProfilesRoutes(parentRoute: AnyRoute) {
  return [
    createRoute({
      getParentRoute: () => parentRoute,
      path: '/profiles',
      component: ProfilesIndexPage,
    }),
    createRoute({
      getParentRoute: () => parentRoute,
      path: '/profiles/$profileId',
      component: ProfileDetailPage,
    }),
  ] as const;
}
