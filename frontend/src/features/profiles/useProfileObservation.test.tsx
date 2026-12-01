import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { act, fireEvent, render, screen } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { getProfile } from './api';
import { useProfileObservation } from './useProfileObservation';

vi.mock('./api', () => ({ getProfile: vi.fn() }));

const profile = {
  profileId: 'profile_observation_test', status: 'READY' as const,
  version: 3, metadataVersion: 2, activeGenerationId: 'generation_before',
};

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
    vi.useRealTimers();
    vi.resetAllMocks();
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
});
