import { afterEach, describe, expect, it, vi } from 'vitest';
import { createProfile } from './api';

const tenantId = 'tenant_profile_create_test';
const profileId = 'profile_atomic_create_test';
const clientId = 'client_atomic_create_test';
const idempotencyKey = 'idempotency_profile_create_test';
const receipt = { resultCode: 'created', resourceId: profileId, aggregateVersion: 2 };

afterEach(() => vi.unstubAllGlobals());

describe('generated Profile create HTTP contract', () => {
  it.each([201, 200])('creates and links with one request and decodes HTTP %i including exact replay', async (status) => {
    const fetch = vi.fn(async (_path: string, _init: RequestInit) => new Response(JSON.stringify(receipt), {
      status,
      headers: { 'content-type': 'application/json' },
    }));
    vi.stubGlobal('fetch', fetch);

    await expect(createProfile(tenantId, profileId, 'Sales mailbox', idempotencyKey, clientId)).resolves.toEqual(receipt);

    expect(fetch).toHaveBeenCalledTimes(1);
    const [path, init] = fetch.mock.calls[0]!;
    expect(path).toBe(`/api/v1/tenants/${tenantId}/profiles`);
    expect(init.method).toBe('POST');
    expect(new Headers(init.headers).get('Idempotency-Key')).toBe(idempotencyKey);
    expect(JSON.parse(new TextDecoder().decode(init.body as ArrayBuffer))).toEqual({ profileId, displayName: 'Sales mailbox', clientId });
  });

  it('keeps standalone Profile creation free of a Client relationship', async () => {
    const fetch = vi.fn(async (_path: string, _init: RequestInit) => new Response(JSON.stringify({ ...receipt, aggregateVersion: 1 }), {
      status: 201,
      headers: { 'content-type': 'application/json' },
    }));
    vi.stubGlobal('fetch', fetch);

    await expect(createProfile(tenantId, profileId, 'Standalone', idempotencyKey)).resolves.toMatchObject({ resourceId: profileId });
    expect(JSON.parse(new TextDecoder().decode(fetch.mock.calls[0]![1].body as ArrayBuffer))).toEqual({ profileId, displayName: 'Standalone' });
  });
});
