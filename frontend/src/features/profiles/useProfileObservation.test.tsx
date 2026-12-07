import { focusManager, QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { act, fireEvent, render, screen } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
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
    fencing_token: null, epoch: null,
    projection: {
      tenant_id: 'tenant_test', profile_id: profile.profileId, status, version: sequence + 1,
      sequence, next_epoch: 1, active_session_id: status === 'active' ? 'session_test' : null,
      active_device_id: status === 'active' ? 'device_test' : null,
      active_epoch: status === 'active' ? 1 : null, idle_expires_at_ms: null,
      hard_expires_at_ms: null, drain_deadline_ms: null,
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

  it('lets an operator inspect unsaved changes without launching the browser', () => {
    const pending = { ...profile, status: 'DIRTY_LOCAL' as const, displayName: 'Status test', canOperate: true };
    const dispatchOpen = vi.fn();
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
    expect(getProfile).not.toHaveBeenCalled();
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
    vi.mocked(getCoordinator).mockResolvedValue(coordinator('active', 2));
    await act(async () => { await vi.advanceTimersByTimeAsync(5_100); });
    expect(screen.getByText('Cloud copy updated. Final ownership release is not confirmed.')).toBeTruthy();
    const intermediateReads = vi.mocked(getProfile).mock.calls.length;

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
