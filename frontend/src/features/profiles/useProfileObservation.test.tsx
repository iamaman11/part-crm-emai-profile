import { focusManager, QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { act, fireEvent, render, screen } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { AbortedError, NetworkError, TimeoutError } from '../../shared/api/transport';
import { getCoordinator, getProfile, type CoordinatorResponse } from './api';
import { openProfileSaveStatus } from './launchBridge';
import { ProfileOpenAction } from './ProfileOpenAction';
import { useProfileObservation } from './useProfileObservation';

vi.mock('./api', () => ({ getProfile: vi.fn(), getCoordinator: vi.fn() }));
vi.mock('./launchBridge', () => ({ openProfileSaveStatus: vi.fn() }));

const profile = {
  profileId: 'profile_observation_test', status: 'READY' as const,
  version: 3, metadataVersion: 2, activeGenerationId: 'generation_before',
};

function coordinator(status: 'idle' | 'active' | 'uncertain', sequence = 1): CoordinatorResponse {
  return {
    outcome: 'snapshot', version: sequence + 1, sequence, replayed: true,
    fencing_token: null, epoch: status === 'active' ? 1 : null,
    projection: {
      tenant_id: 'tenant_test', profile_id: profile.profileId, status, version: sequence + 1,
      sequence, next_epoch: 1, active_session_id: status === 'active' ? 'session_test' : null,
      active_device_id: status === 'active' ? 'device_test' : null,
      active_epoch: status === 'active' ? 1 : null,
      idle_expires_at_ms: status === 'active' ? Date.now() + 30_000 : null,
      hard_expires_at_ms: status === 'active' ? Date.now() + 900_000 : null,
      drain_deadline_ms: null,
      pending_launch_intent_id: null, pending_intent_expires_at_ms: null,
    },
  };
}

function ObservationHarness() {
  const observation = useProfileObservation({ tenantId: 'tenant_test', profile });
  return (
    <div>
      <button type="button" onClick={observation.start}>Open request</button>
      <button type="button" onClick={() => { void observation.check(); }}>Check status</button>
      <p role="status">{observation.feedback}</p>
    </div>
  );
}

describe('Bounded profile status observation', () => {
  afterEach(() => {
    focusManager.setFocused(undefined);
    vi.restoreAllMocks();
    vi.useRealTimers();
    vi.resetAllMocks();
  });

  it('replaces the Open hint when Windows reports a browser or a closed save', async () => {
    vi.useFakeTimers();
    const row = { ...profile, displayName: 'Status test', canOperate: true };
    vi.mocked(getProfile).mockResolvedValue(row);
    function OpenAction() {
      const observation = useProfileObservation({ tenantId: 'tenant_test', profile: row });
      return <ProfileOpenAction tenantId="tenant_test" actorId="actor_test"
        profile={row} observation={observation} dispatchOpen={vi.fn()} onError={vi.fn()} />;
    }
    const setPhase = (native_activity: NonNullable<CoordinatorResponse['projection']['native_activity']>, sequence: number) => {
      const active = coordinator('active', sequence);
      vi.mocked(getCoordinator).mockResolvedValue({ ...active, projection: { ...active.projection, native_activity } });
    };
    setPhase('opening', 1);
    render(<QueryClientProvider client={new QueryClient()}><OpenAction /></QueryClientProvider>);
    fireEvent.click(screen.getByRole('button', { name: 'Open browser for Status test' }));
    await act(async () => { await vi.advanceTimersByTimeAsync(1); });
    expect(screen.getByText('Open requested. Look for the browser window.')).toBeTruthy();
    for (const [phase, label, sequence] of [
      ['browser_open', 'Browser open (last device report)', 2],
      ['saving', 'Saving closed profile (last device report)', 3],
    ] as const) {
      setPhase(phase, sequence);
      fireEvent.click(screen.getByRole('button', { name: 'Check status for Status test' }));
      await act(async () => { await vi.advanceTimersByTimeAsync(1); });
      expect(screen.getByText(label)).toBeTruthy();
      expect(screen.queryByText(/Open requested/)).toBeNull();
    }
  });

  it('checks the selected card ownership without another metadata read or native Open', async () => {
    vi.useFakeTimers();
    vi.mocked(getCoordinator).mockResolvedValue(coordinator('active'));
    vi.mocked(getProfile).mockResolvedValue({ ...profile, displayName: 'Status test', canOperate: true });
    function SelectedCard() {
      const observation = useProfileObservation({ tenantId: 'tenant_test', profile, observeSelected: true });
      return <div>{observation.ownershipLabel}<p>{observation.activeDeviceId}</p></div>;
    }
    const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
    render(<QueryClientProvider client={client}><SelectedCard /></QueryClientProvider>);
    await act(async () => { await vi.advanceTimersByTimeAsync(1); });
    expect(screen.getByText('Profile reserved or in use; browser or Save may be active')).toBeTruthy();
    expect(screen.getByText('device_test')).toBeTruthy();
    expect(getCoordinator).toHaveBeenCalledTimes(1);
    expect(getProfile).not.toHaveBeenCalled();
    vi.mocked(getCoordinator).mockResolvedValue(coordinator('idle', 2));
    await act(async () => { await vi.advanceTimersByTimeAsync(15_100); });
    expect(screen.getByText('Cloud ownership available at last check')).toBeTruthy();
    expect(screen.queryByText('device_test')).toBeNull();
    expect(getProfile).toHaveBeenCalledTimes(1); // Refresh exact CURRENT on release.
    // A different device can acquire the profile while the card stays open.
    vi.mocked(getCoordinator).mockResolvedValue(coordinator('active', 3));
    await act(async () => { await vi.advanceTimersByTimeAsync(15_100); });
    expect(screen.getByText('device_test')).toBeTruthy();
    vi.mocked(getCoordinator).mockRejectedValue(new Error('offline'));
    await act(async () => { await vi.advanceTimersByTimeAsync(15_100); });
    expect(screen.getByText('Cloud ownership not confirmed')).toBeTruthy();
    expect(screen.queryByText('device_test')).toBeNull();
    expect(getProfile).toHaveBeenCalledTimes(1);
  });

  it('renders only native activity attached to an authenticated active lease', async () => {
    vi.useFakeTimers();
    const active = coordinator('active', 2);
    const report = (native_activity: NonNullable<CoordinatorResponse['projection']['native_activity']>): CoordinatorResponse => ({
      ...active,
      projection: {
        ...active.projection, native_activity,
        idle_expires_at_ms: Date.now() + 30_000,
        hard_expires_at_ms: Date.now() + 900_000,
      },
    });
    vi.mocked(getCoordinator).mockResolvedValue(report('opening'));
    function SelectedCard() {
      const observation = useProfileObservation({ tenantId: 'tenant_test', profile, observeSelected: true });
      return <div>{observation.ownershipLabel}</div>;
    }
    const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
    render(<QueryClientProvider client={client}><SelectedCard /></QueryClientProvider>);
    await act(async () => { await vi.advanceTimersByTimeAsync(1); });
    expect(screen.getByText('Opening browser (last device report)')).toBeTruthy();
    for (const [phase, label] of [
      ['browser_open', 'Browser open (last device report)'],
      ['saving', 'Saving closed profile (last device report)'],
      ['reopening', 'Reopening during Save (last device report)'],
      ['browser_open_during_save', 'Browser open during Save (last device report)'],
    ] as const) {
      vi.mocked(getCoordinator).mockResolvedValue(report(phase));
      await act(async () => { await vi.advanceTimersByTimeAsync(15_100); });
      expect(screen.getByText(label)).toBeTruthy();
    }
    // A server snapshot with expired evidence omits the activity.
    vi.mocked(getCoordinator).mockResolvedValue(coordinator('active', 3));
    await act(async () => { await vi.advanceTimersByTimeAsync(15_100); });
    expect(screen.getByText('Profile reserved or in use; browser or Save may be active')).toBeTruthy();
    const inconsistent = coordinator('idle', 4);
    vi.mocked(getCoordinator).mockResolvedValue({
      ...inconsistent, projection: { ...inconsistent.projection, native_activity: 'browser_open' },
    });
    await act(async () => { await vi.advanceTimersByTimeAsync(15_100); });
    expect(screen.getByText('Cloud ownership not confirmed')).toBeTruthy();
    expect(getProfile).not.toHaveBeenCalled();
  });

  it('rejects inconsistent snapshot epochs and any exposed fencing token', async () => {
    vi.useFakeTimers();
    const active = coordinator('active', 2);
    vi.mocked(getCoordinator).mockResolvedValue(active);
    function SelectedCard() {
      const observation = useProfileObservation({ tenantId: 'tenant_test', profile, observeSelected: true });
      return <div>{observation.ownershipLabel}<p>{observation.activeDeviceId}</p></div>;
    }
    const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
    render(<QueryClientProvider client={client}><SelectedCard /></QueryClientProvider>);
    await act(async () => { await vi.advanceTimersByTimeAsync(1); });
    expect(screen.getByText('device_test')).toBeTruthy();
    for (const invalid of [
      { ...active, epoch: null },
      { ...active, epoch: 2 },
      { ...active, fencing_token: 'unexpected_fence' },
      { ...active, epoch: 0, projection: { ...active.projection, active_epoch: 0 } },
    ]) {
      vi.mocked(getCoordinator).mockResolvedValue(invalid);
      await act(async () => { await vi.advanceTimersByTimeAsync(15_100); });
      expect(screen.getByText('Cloud ownership not confirmed')).toBeTruthy();
      expect(screen.queryByText('device_test')).toBeNull();
    }
    vi.mocked(getCoordinator).mockResolvedValue(coordinator('idle', 3));
    await act(async () => { await vi.advanceTimersByTimeAsync(15_100); });
    expect(screen.getByText('Cloud ownership available at last check')).toBeTruthy();
  });

  it('lets an operator inspect unsaved changes without launching the browser', async () => {
    vi.useFakeTimers();
    const pending = { ...profile, status: 'DIRTY_LOCAL' as const, displayName: 'Status test', canOperate: true };
    const dispatchOpen = vi.fn();
    vi.mocked(getProfile).mockResolvedValue(pending);
    vi.mocked(getCoordinator).mockResolvedValue(coordinator('uncertain'));
    function PendingSaveAction() {
      const observation = useProfileObservation({ tenantId: 'tenant_test', profile: pending });
      return <ProfileOpenAction compact showSaveStatus tenantId="tenant_test" actorId="actor_test"
        profile={pending} observation={observation} dispatchOpen={dispatchOpen} onError={vi.fn()} />;
    }

    render(<QueryClientProvider client={new QueryClient()}><PendingSaveAction /></QueryClientProvider>);
    fireEvent.click(screen.getByRole('button', { name: 'Save status for Status test on this computer' }));
    expect(openProfileSaveStatus).toHaveBeenCalledExactlyOnceWith(
      'tenant_test', 'actor_test', profile.profileId, profile.version, 'READY',
    );
    expect(dispatchOpen).not.toHaveBeenCalled();
    await act(async () => { await vi.advanceTimersByTimeAsync(1); });
    expect(getProfile).toHaveBeenCalledTimes(1);
    // No prior Open observation: the recovery itself must be followed,
    // rather than checking once before the local Save can commit.
    vi.mocked(getProfile).mockResolvedValue({
      ...pending, status: 'READY', version: 4, activeGenerationId: 'generation_recovered',
    });
    vi.mocked(getCoordinator).mockResolvedValue(coordinator('idle', 2));
    await act(async () => { await vi.advanceTimersByTimeAsync(5_100); });
    expect(screen.getByText('Cloud ownership available at last check')).toBeTruthy();
    expect(screen.getByText('Active cloud copy updated. This does not confirm which browser session saved it.')).toBeTruthy();
    expect(openProfileSaveStatus).toHaveBeenCalledTimes(1);
    expect(dispatchOpen).not.toHaveBeenCalled();
  });

  it('replaces launch advice with a recovery action when the browser loses ownership', async () => {
    vi.useFakeTimers();
    const row = { ...profile, displayName: 'Status test', canOperate: true };
    vi.mocked(getProfile).mockResolvedValue(row);
    const active = coordinator('active');
    vi.mocked(getCoordinator).mockResolvedValue({
      ...active, projection: { ...active.projection, native_activity: 'browser_open' },
    });
    const dispatchOpen = vi.fn();
    function Row() {
      const observation = useProfileObservation({ tenantId: 'tenant_test', profile: row });
      return <ProfileOpenAction compact tenantId="tenant_test" actorId="actor_test"
        profile={row} observation={observation} dispatchOpen={dispatchOpen} onError={vi.fn()} />;
    }
    render(<QueryClientProvider client={new QueryClient()}><Row /></QueryClientProvider>);
    fireEvent.click(screen.getByRole('button', { name: 'Open browser for Status test' }));
    await act(async () => { await vi.advanceTimersByTimeAsync(1); });
    expect(screen.getByText('Browser open (last device report)')).toBeTruthy();
    expect(screen.queryByText('Save status on this computer')).toBeNull();

    vi.mocked(getCoordinator).mockResolvedValue(coordinator('uncertain', 2));
    await act(async () => { await vi.advanceTimersByTimeAsync(5_100); });
    expect(screen.getByText('Cloud ownership requires recovery. Check Save status on this computer.')).toBeTruthy();
    expect(screen.queryByText(/Open requested/)).toBeNull();
    fireEvent.click(screen.getByRole('button', { name: 'Open browser for Status test' }));
    expect(screen.getByRole('button', { name: 'Save status for Status test on this computer' })).toBeTruthy();
    await act(async () => { await vi.advanceTimersByTimeAsync(180_001); });
    expect(screen.queryByText(/Previous launch outcome/)).toBeNull();
    expect(dispatchOpen).toHaveBeenCalledTimes(1);
    expect(openProfileSaveStatus).not.toHaveBeenCalled();
  });

  it('resumes a paused Open observation when Save status is requested', async () => {
    vi.useFakeTimers();
    const before = { ...profile, displayName: 'Status test', canOperate: true };
    vi.mocked(getProfile).mockResolvedValue(before);
    vi.mocked(getCoordinator).mockResolvedValue(coordinator('uncertain'));
    const dispatchOpen = vi.fn();
    function RecoveryAction() {
      const observation = useProfileObservation({ tenantId: 'tenant_test', profile: before });
      return <ProfileOpenAction compact showSaveStatus tenantId="tenant_test" actorId="actor_test"
        profile={before} observation={observation} dispatchOpen={dispatchOpen} onError={vi.fn()} />;
    }
    const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
    render(<QueryClientProvider client={client}><RecoveryAction /></QueryClientProvider>);
    fireEvent.click(screen.getByRole('button', { name: 'Open browser for Status test' }));
    await act(async () => { await vi.advanceTimersByTimeAsync(180_001); });
    expect(screen.getByText('Automatic checks paused. Use Check status to continue.')).toBeTruthy();
    fireEvent.click(screen.getByRole('button', { name: 'Save status for Status test on this computer' }));
    await act(async () => { await vi.advanceTimersByTimeAsync(1); });
    expect(openProfileSaveStatus).toHaveBeenCalledTimes(1);
    expect(screen.getByText('Cloud ownership requires recovery. Check Save status on this computer.')).toBeTruthy();
    expect(screen.queryByText(/Open requested/)).toBeNull();

    vi.mocked(getProfile).mockResolvedValue({ ...before, version: 4, activeGenerationId: 'generation_recovered' });
    vi.mocked(getCoordinator).mockResolvedValue(coordinator('idle', 2));
    await act(async () => { await vi.advanceTimersByTimeAsync(5_100); });
    expect(screen.getByText('Cloud ownership available at last check')).toBeTruthy();
    expect(screen.getByRole('button', { name: 'Open browser for Status test' })).toBeTruthy();
    expect(dispatchOpen).toHaveBeenCalledTimes(1);
    expect(openProfileSaveStatus).toHaveBeenCalledTimes(1);
  });

  it('pauses checks after three minutes and resumes on focus without any native Open replay', async () => {
    vi.useFakeTimers();
    vi.setSystemTime(new Date('2026-12-01T10:00:00Z'));
    vi.mocked(getProfile).mockResolvedValue({
      ...profile, displayName: 'Status test', linkedClientId: null, canOperate: true,
    });
    const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
    render(<QueryClientProvider client={client}><ObservationHarness /></QueryClientProvider>);
    expect(getProfile).not.toHaveBeenCalled();

    fireEvent.click(screen.getByRole('button', { name: 'Open request' }));
    await act(async () => { await vi.advanceTimersByTimeAsync(1); });
    expect(getProfile).toHaveBeenCalledTimes(1);
    expect(screen.getByText('Previous cloud copy available. Waiting for a profile update.')).toBeTruthy();

    await act(async () => { await vi.advanceTimersByTimeAsync(180_001); });
    expect(screen.getByText('Automatic checks paused. Use Check status to continue.')).toBeTruthy();
    const readsAtPause = vi.mocked(getProfile).mock.calls.length;
    await act(async () => { await vi.advanceTimersByTimeAsync(60_000); });
    expect(getProfile).toHaveBeenCalledTimes(readsAtPause);

    fireEvent.focus(window);
    await act(async () => { await vi.advanceTimersByTimeAsync(1); });
    expect(vi.mocked(getProfile).mock.calls.length).toBeGreaterThan(readsAtPause);
    expect(screen.getByText('Previous cloud copy available. Waiting for a profile update.')).toBeTruthy();
  });

  it('restarts periodic checks after a manual Check status without changing the generation baseline', async () => {
    vi.useFakeTimers();
    vi.setSystemTime(new Date('2026-12-01T11:00:00Z'));
    vi.mocked(getProfile).mockResolvedValue({
      ...profile, displayName: 'Status test', linkedClientId: null, canOperate: true,
    });
    const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
    render(<QueryClientProvider client={client}><ObservationHarness /></QueryClientProvider>);

    fireEvent.click(screen.getByRole('button', { name: 'Open request' }));
    await act(async () => { await vi.advanceTimersByTimeAsync(1); });
    await act(async () => { await vi.advanceTimersByTimeAsync(180_001); });
    expect(screen.getByText('Automatic checks paused. Use Check status to continue.')).toBeTruthy();
    const pausedReads = vi.mocked(getProfile).mock.calls.length;

    fireEvent.click(screen.getByRole('button', { name: 'Check status' }));
    await act(async () => { await vi.advanceTimersByTimeAsync(1); });
    expect(vi.mocked(getProfile).mock.calls.length).toBe(pausedReads + 1);
    expect(screen.getByText('Previous cloud copy available. Waiting for a profile update.')).toBeTruthy();

    await act(async () => { await vi.advanceTimersByTimeAsync(5_100); });
    expect(vi.mocked(getProfile).mock.calls.length).toBeGreaterThan(pausedReads + 1);
  });

  it('reads the new CURRENT during the bounded observation even while CRM is hidden', async () => {
    vi.useFakeTimers();
    vi.setSystemTime(new Date('2026-12-01T12:00:00Z'));
    vi.spyOn(document, 'visibilityState', 'get').mockReturnValue('hidden');
    focusManager.setFocused(false);
    const before = { ...profile, displayName: 'Status test', linkedClientId: null, canOperate: true };
    vi.mocked(getProfile).mockResolvedValue(before);
    vi.mocked(getCoordinator).mockResolvedValue(coordinator('idle'));
    const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
    render(<QueryClientProvider client={client}><ObservationHarness /></QueryClientProvider>);
    expect(getProfile).not.toHaveBeenCalled();

    fireEvent.click(screen.getByRole('button', { name: 'Open request' }));
    await act(async () => { await vi.advanceTimersByTimeAsync(1); });
    expect(getProfile).toHaveBeenCalledTimes(1);
    vi.mocked(getProfile).mockResolvedValue({ ...before, version: 4, activeGenerationId: 'generation_after' });
    await act(async () => { await vi.advanceTimersByTimeAsync(5_100); });
    expect(screen.getByText('Active cloud copy updated. This does not confirm which browser session saved it.')).toBeTruthy();
    const readsAtCommit = vi.mocked(getProfile).mock.calls.length;
    await act(async () => { await vi.advanceTimersByTimeAsync(60_000); });
    expect(getProfile).toHaveBeenCalledTimes(readsAtCommit);
  });

  it.each(['active', 'uncertain', 'offline', 'manual'] as const)(
    'does not reuse a completed Save when a later status check reports %s',
    async (next) => {
      vi.useFakeTimers();
      const before = { ...profile, displayName: 'Status test', canOperate: true };
      const saved = { ...before, version: 4, activeGenerationId: 'generation_saved' };
      vi.mocked(getProfile).mockResolvedValue(before);
      vi.mocked(getCoordinator).mockResolvedValue(coordinator('idle'));
      const dispatchOpen = vi.fn();
      function SelectedCard() {
        const observation = useProfileObservation({ tenantId: 'tenant_test', profile: before, observeSelected: true });
        return <ProfileOpenAction tenantId="tenant_test" actorId="actor_test"
          profile={before} observation={observation} dispatchOpen={dispatchOpen} onError={vi.fn()} />;
      }

      render(<QueryClientProvider client={new QueryClient()}><SelectedCard /></QueryClientProvider>);
      fireEvent.click(screen.getByRole('button', { name: 'Open browser for Status test' }));
      await act(async () => { await vi.advanceTimersByTimeAsync(10); });
      vi.mocked(getProfile).mockResolvedValue(saved);
      await act(async () => { await vi.advanceTimersByTimeAsync(5_100); });
      expect(screen.getByText(/Active cloud copy updated/)).toBeTruthy();

      // Another tab can open the same generation after the first Save has settled.
      if (next === 'offline') vi.mocked(getCoordinator).mockRejectedValue(new Error('offline'));
      else vi.mocked(getCoordinator).mockResolvedValue(coordinator(next === 'manual' ? 'active' : next, 2));
      const reads = vi.mocked(getProfile).mock.calls.length;
      if (next !== 'manual') {
        await act(async () => { await vi.advanceTimersByTimeAsync(15_100); });
        expect(getProfile).toHaveBeenCalledTimes(reads);
        expect(screen.queryByText(/cloud copy updated/i)).toBeNull();
      }
      fireEvent.click(screen.getByRole('button', { name: 'Check status for Status test' }));
      await act(async () => { await vi.advanceTimersByTimeAsync(10); });
      expect(screen.queryByText(/cloud copy updated/i)).toBeNull();
      expect(screen.getByText(next === 'active' || next === 'manual' ? /Profile reserved or in use;/
        : next === 'uncertain' ? 'Cloud ownership requires recovery' : 'Cloud ownership not confirmed')).toBeTruthy();
      if (next === 'uncertain') expect(screen.getByText(/Cloud save is unconfirmed/)).toBeTruthy();
      if (next === 'manual') {
        // A short second session can end before the next ownership poll.
        vi.mocked(getCoordinator).mockResolvedValue(coordinator('idle', 3));
      }
      await act(async () => { await vi.advanceTimersByTimeAsync(20_000); });
      expect(getProfile).toHaveBeenCalledTimes(reads + (next === 'manual' ? 2 : 1));
      expect(screen.queryByText(/cloud copy updated/i)).toBeNull();
      expect(dispatchOpen).toHaveBeenCalledTimes(1);
      expect(openProfileSaveStatus).not.toHaveBeenCalled();
    },
  );

  it.each([true, false])('retries a disconnected metadata read once, recovery=%s', async (recovers) => {
    vi.useFakeTimers();
    const read = vi.mocked(getProfile).mockRejectedValueOnce(new NetworkError());
    if (recovers) read.mockResolvedValueOnce({ ...profile, displayName: 'Status test', canOperate: true });
    else read.mockRejectedValueOnce(new NetworkError());
    vi.mocked(getCoordinator).mockResolvedValue(coordinator('idle'));
    render(<QueryClientProvider client={new QueryClient()}><ObservationHarness /></QueryClientProvider>);
    fireEvent.click(screen.getByRole('button', { name: 'Check status' }));
    await act(async () => { await vi.advanceTimersByTimeAsync(400); });
    expect(read).toHaveBeenCalledTimes(1);
    await act(async () => { await vi.advanceTimersByTimeAsync(5_000); });
    expect(read).toHaveBeenCalledTimes(2);
    expect(getCoordinator).toHaveBeenCalledTimes(recovers ? 1 : 0);
    expect(Boolean(screen.queryByText(/Status check failed/))).toBe(!recovers);
    expect(openProfileSaveStatus).not.toHaveBeenCalled();
  });

  it('does not project cached native ownership while a failed metadata read is being retried', async () => {
    vi.useFakeTimers();
    const row = { ...profile, displayName: 'Status test', canOperate: true };
    const active = coordinator('active');
    vi.mocked(getProfile).mockResolvedValue(row);
    vi.mocked(getCoordinator).mockResolvedValue({
      ...active, projection: { ...active.projection, native_activity: 'browser_open' },
    });
    function RetryHarness() {
      const observation = useProfileObservation({ tenantId: 'tenant_test', profile });
      return <div>
        <button type="button" onClick={observation.start}>Open request</button>
        <button type="button" onClick={() => { void observation.check(); }}>Check status</button>
        <p>{observation.ownershipLabel}</p>
        <p>{observation.activeDeviceId}</p>
        <p>{observation.feedback}</p>
      </div>;
    }
    render(<QueryClientProvider client={new QueryClient()}><RetryHarness /></QueryClientProvider>);
    fireEvent.click(screen.getByRole('button', { name: 'Open request' }));
    await act(async () => { await vi.advanceTimersByTimeAsync(10); });
    expect(screen.getByText('Browser open (last device report)')).toBeTruthy();
    expect(screen.getByText('device_test')).toBeTruthy();

    vi.mocked(getProfile).mockRejectedValueOnce(new NetworkError());
    vi.mocked(getCoordinator).mockResolvedValue(coordinator('idle', 2));
    fireEvent.click(screen.getByRole('button', { name: 'Check status' }));
    await act(async () => { await vi.advanceTimersByTimeAsync(100); });
    expect(screen.getByText('Cloud ownership not confirmed')).toBeTruthy();
    expect(screen.getByText(/Retrying status check/)).toBeTruthy();
    expect(screen.queryByText('device_test')).toBeNull();
    expect(screen.queryByText('Browser open (last device report)')).toBeNull();
    expect(getCoordinator).toHaveBeenCalledTimes(1);

    await act(async () => { await vi.advanceTimersByTimeAsync(500); });
    expect(screen.getByText('Cloud ownership available at last check')).toBeTruthy();
    expect(screen.queryByText(/Retrying status check/)).toBeNull();
    expect(getProfile).toHaveBeenCalledTimes(3);
    expect(getCoordinator).toHaveBeenCalledTimes(2);
    expect(openProfileSaveStatus).not.toHaveBeenCalled();
  });

  it.each([new AbortedError(), new TimeoutError()])('does not repeat %s', async (error) => {
    vi.useFakeTimers();
    vi.mocked(getProfile).mockRejectedValue(error);
    render(<QueryClientProvider client={new QueryClient()}><ObservationHarness /></QueryClientProvider>);
    fireEvent.click(screen.getByRole('button', { name: 'Check status' }));
    await act(async () => { await vi.advanceTimersByTimeAsync(2_000); });
    expect(getProfile).toHaveBeenCalledTimes(1);
    expect(screen.getByText(/Status check failed/)).toBeTruthy();
  });

  it('retires a completed Save when a later metadata check fails despite cached free ownership', async () => {
    vi.useFakeTimers();
    const before = { ...profile, displayName: 'Status test', canOperate: true };
    const saved = { ...before, version: 4, activeGenerationId: 'generation_saved' };
    vi.mocked(getProfile).mockResolvedValue(before);
    vi.mocked(getCoordinator).mockResolvedValue(coordinator('idle'));
    const dispatchOpen = vi.fn();
    function SelectedCard() {
      const observation = useProfileObservation({ tenantId: 'tenant_test', profile: before, observeSelected: true });
      return <ProfileOpenAction tenantId="tenant_test" actorId="actor_test"
        profile={before} observation={observation} dispatchOpen={dispatchOpen} onError={vi.fn()} />;
    }

    render(<QueryClientProvider client={new QueryClient()}><SelectedCard /></QueryClientProvider>);
    fireEvent.click(screen.getByRole('button', { name: 'Open browser for Status test' }));
    await act(async () => { await vi.advanceTimersByTimeAsync(10); });
    vi.mocked(getProfile).mockResolvedValue(saved);
    await act(async () => { await vi.advanceTimersByTimeAsync(5_100); });
    expect(screen.getByText(/Active cloud copy updated/)).toBeTruthy();

    // A newer ownership-only read can still say free when metadata fails.
    vi.mocked(getCoordinator).mockResolvedValue(coordinator('idle', 2));
    await act(async () => { await vi.advanceTimersByTimeAsync(15_100); });
    expect(screen.getByText('Cloud ownership available at last check')).toBeTruthy();
    expect(screen.getByText(/Active cloud copy updated/)).toBeTruthy();
    const reads = vi.mocked(getProfile).mock.calls.length;

    vi.mocked(getProfile).mockRejectedValueOnce(new Error('metadata offline'));
    fireEvent.click(screen.getByRole('button', { name: 'Check status for Status test' }));
    await act(async () => { await vi.advanceTimersByTimeAsync(10); });
    expect(screen.getByText(/Status check failed/)).toBeTruthy();
    expect(screen.queryByText(/cloud copy updated/i)).toBeNull();
    expect(getProfile).toHaveBeenCalledTimes(reads + 1);

    // A successful explicit read of the same generation must not resurrect Save.
    fireEvent.click(screen.getByRole('button', { name: 'Check status for Status test' }));
    await act(async () => { await vi.advanceTimersByTimeAsync(10); });
    expect(screen.queryByText(/Status check failed/)).toBeNull();
    expect(screen.queryByText(/cloud copy updated/i)).toBeNull();
    await act(async () => { await vi.advanceTimersByTimeAsync(20_000); });
    expect(getProfile).toHaveBeenCalledTimes(reads + 2);
    expect(dispatchOpen).toHaveBeenCalledTimes(1);
    expect(openProfileSaveStatus).not.toHaveBeenCalled();
  });

  it('keeps observing an intermediate CURRENT until ownership is released', async () => {
    vi.useFakeTimers();
    const before = { ...profile, displayName: 'Status test', linkedClientId: null, canOperate: true };
    vi.mocked(getProfile).mockResolvedValue(before);
    vi.mocked(getCoordinator).mockResolvedValue(coordinator('active'));
    const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
    render(<QueryClientProvider client={client}><ObservationHarness /></QueryClientProvider>);
    fireEvent.click(screen.getByRole('button', { name: 'Open request' }));
    await act(async () => { await vi.advanceTimersByTimeAsync(1); });
    expect(screen.getByText('Profile reserved or in use. Waiting for a profile update.')).toBeTruthy();

    vi.mocked(getProfile).mockResolvedValue({ ...before, version: 4, activeGenerationId: 'generation_intermediate' });
    const intermediate = coordinator('active', 2);
    vi.mocked(getCoordinator).mockResolvedValue({
      ...intermediate, projection: { ...intermediate.projection, native_activity: 'browser_open_during_save' },
    });
    await act(async () => { await vi.advanceTimersByTimeAsync(5_100); });
    expect(screen.getByText('Cloud copy updated. Final ownership release is not confirmed.')).toBeTruthy();
    const intermediateReads = vi.mocked(getProfile).mock.calls.length;

    // A real browser session may remain open much longer than the initial
    // request window; keep observing only this known held profile.
    await act(async () => { await vi.advanceTimersByTimeAsync(180_001); });
    expect(vi.mocked(getProfile).mock.calls.length).toBeGreaterThan(intermediateReads);
    expect(screen.getByText('Cloud copy updated. Final ownership release is not confirmed.')).toBeTruthy();

    // A manual read opens a new bounded window before testing loss of link.
    fireEvent.click(screen.getByRole('button', { name: 'Check status' }));
    await act(async () => { await vi.advanceTimersByTimeAsync(1); });
    vi.mocked(getCoordinator).mockRejectedValueOnce(new Error('offline'));
    await act(async () => { await vi.advanceTimersByTimeAsync(5_100); });
    expect(vi.mocked(getProfile).mock.calls.length).toBeGreaterThan(intermediateReads);
    expect(screen.getByText('Cloud copy updated. Final ownership release is not confirmed.')).toBeTruthy();

    vi.mocked(getProfile).mockResolvedValue({ ...before, version: 5, activeGenerationId: 'generation_final' });
    vi.mocked(getCoordinator).mockResolvedValue(coordinator('idle', 3));
    await act(async () => { await vi.advanceTimersByTimeAsync(5_100); });
    expect(screen.getByText('Active cloud copy updated. This does not confirm which browser session saved it.')).toBeTruthy();
    const finalReads = vi.mocked(getProfile).mock.calls.length;
    await act(async () => { await vi.advanceTimersByTimeAsync(60_000); });
    expect(getProfile).toHaveBeenCalledTimes(finalReads);
  });

  it('allows an explicit second Open before cloud observation completes', async () => {
    vi.useFakeTimers();
    const current = { ...profile, displayName: 'Status test', linkedClientId: null, canOperate: true };
    vi.mocked(getProfile).mockResolvedValue(current);
    const dispatchOpen = vi.fn();
    function RepeatAction() {
      const observation = useProfileObservation({ tenantId: 'tenant_test', profile: current });
      return <ProfileOpenAction compact tenantId="tenant_test" actorId="actor_test"
        profile={current} observation={observation} dispatchOpen={dispatchOpen} onError={vi.fn()} />;
    }
    const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
    render(<QueryClientProvider client={client}><RepeatAction /></QueryClientProvider>);
    const open = screen.getByRole('button', { name: 'Open browser for Status test' });
    fireEvent.click(open);
    fireEvent.click(open);
    expect(dispatchOpen).toHaveBeenCalledTimes(1);
    fireEvent.click(screen.getByRole('button', { name: 'Open Status test again on this computer' }));
    expect(dispatchOpen).toHaveBeenCalledTimes(2);
    expect(dispatchOpen).toHaveBeenLastCalledWith(
      'tenant_test', 'actor_test', profile.profileId, profile.version, 'READY',
    );
    await act(async () => { await vi.advanceTimersByTimeAsync(15_000); });
    expect(dispatchOpen).toHaveBeenCalledTimes(2);
  });

  it('exposes a manual status read when a compact row pauses without replaying Open', async () => {
    vi.useFakeTimers();
    vi.setSystemTime(new Date('2026-12-01T13:00:00Z'));
    const current = { ...profile, displayName: 'Status test', linkedClientId: null, canOperate: true };
    vi.mocked(getProfile).mockResolvedValue(current);
    const dispatchOpen = vi.fn();
    function CompactAction() {
      const observation = useProfileObservation({ tenantId: 'tenant_test', profile: current });
      return <ProfileOpenAction compact tenantId="tenant_test" actorId="actor_test"
        profile={current} observation={observation} dispatchOpen={dispatchOpen} onError={vi.fn()} />;
    }
    const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
    render(<QueryClientProvider client={client}><CompactAction /></QueryClientProvider>);
    expect(screen.queryByRole('button', { name: 'Check status for Status test' })).toBeNull();
    const open = screen.getByRole('button', { name: 'Open browser for Status test' });
    fireEvent.click(open);
    fireEvent.click(open);
    expect(dispatchOpen).toHaveBeenCalledTimes(1);
    await act(async () => { await vi.advanceTimersByTimeAsync(180_001); });
    expect(screen.getByText('Automatic checks paused. Use Check status to continue.')).toBeTruthy();
    expect(screen.queryByText(/Open requested/)).toBeNull();
    expect((screen.getByRole('button', { name: 'Retry opening Status test' }) as HTMLButtonElement).disabled).toBe(false);
    const reads = vi.mocked(getProfile).mock.calls.length;
    fireEvent.click(screen.getByRole('button', { name: 'Check status for Status test' }));
    await act(async () => { await vi.advanceTimersByTimeAsync(1); });
    expect(getProfile).toHaveBeenCalledTimes(reads + 1);
    expect(dispatchOpen).toHaveBeenCalledTimes(1);
  });
});
