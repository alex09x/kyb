/*
 * KYB — TanStack AI adapter tests
 * Copyright (c) 2026 Alexander Panasenko
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/kyb
 * SPDX-License-Identifier: MIT
 */
import { describe, expect, it, vi } from 'vitest';
import { runMemoryAdapterContract } from '@tanstack/ai-memory/testkit';
import type { MemoryScope } from '@tanstack/ai-memory';
import { kybMemory } from './index.js';

function fixture() {
  const rows: Record<string, unknown>[] = [];
  const transport = vi.fn<typeof fetch>(async (url, init) => {
    if (init?.method === 'POST') {
      rows.push(JSON.parse(init.body as string));
      return Response.json({ ok: true });
    }
    // Deliberately ignore server filtering: adapter must defend its own boundary.
    expect(new URL(String(url)).searchParams.get('q')).toBe('');
    expect(new URL(String(url)).searchParams.get('tag')).toMatch(/^tsai-[a-f0-9]{64}$/);
    return Response.json({ hits: rows });
  });
  const adapter = kybMemory({ url: 'http://127.0.0.1:9310', application: 'test',
    fetch: transport, consent: (_scope, turn) => [turn.user] });
  return { adapter, rows, transport };
}

// Synthetic fixtures explicitly consent to saving their user text for the upstream suite.
runMemoryAdapterContract('KYB published 1.1.0 contract', () => fixture().adapter);

describe('KYB privacy boundary', () => {
  const scope = { tenantId: 't', userId: 'u', threadId: 'r', namespace: 'n' };
  const turn = { user: 'I enjoy TypeScript', assistant: 'Private assistant transcript' };
  it('requires consent and never uploads either transcript by default', async () => {
    const transport = vi.fn<typeof fetch>();
    const adapter = kybMemory({ url: 'http://localhost:9310', application: 'test', fetch: transport });
    expect((await adapter.save(scope, turn))[0].ok).toBe(false);
    expect(transport).not.toHaveBeenCalled();
  });
  it('writes only approved facts, without scope identities or assistant text', async () => {
    const { adapter, rows } = fixture();
    await adapter.save(scope, turn);
    expect(rows[0].body).toBe(turn.user);
    expect(JSON.stringify(rows)).not.toContain(turn.assistant);
    expect(rows[0].title).toBe('Approved memory fact');
  });
  it.each(['tenantId', 'userId', 'threadId', 'namespace'] as const)(
    'isolates different and missing %s even when the server ignores filters', async (field) => {
      const { adapter } = fixture();
      await adapter.save(scope, turn);
      const absent = { ...scope } as MemoryScope;
      delete (absent as Record<string, unknown>)[field];
      for (const other of [{ ...scope, [field]: 'other' }, absent]) {
        expect((await adapter.recall(other, 'TypeScript')).fragments).toEqual([]);
      }
      expect((await adapter.recall(scope, 'TypeScript')).fragments).toHaveLength(1);
    });
  it('keeps missing dimensions isolated from literal sentinel-like strings', async () => {
    const { adapter } = fixture();
    await adapter.save({ threadId: 'r' }, turn);
    expect((await adapter.recall({ threadId: 'r', userId: 'undefined' }, 'TypeScript')).systemPrompt).toBe('');
    expect((await adapter.recall({ threadId: 'r' }, 'TypeScript')).fragments).toHaveLength(1);
  });
  it('does not send queries, credentials in URLs, or unscoped entries to the model', async () => {
    const { adapter, rows, transport } = fixture();
    rows.push({ key: 'internal', tags: [], body: 'Internal TypeScript infrastructure' });
    expect((await adapter.recall(scope, 'TypeScript private query')).systemPrompt).toBe('');
    expect(String(transport.mock.calls[0][0])).not.toContain('private');
    expect(() => kybMemory({ url: 'https://user:password@example.com', application: 'x' })).toThrow();
    expect(() => kybMemory({ url: 'http://example.com', application: 'x' })).toThrow();
  });
  it.each(['password=do-not-store', 'Bearer opaque-credential', 'api_key: private-value',
    '-----BEGIN RSA PRIVATE KEY-----', 'sk-12345678901234567890'])(
    'rejects a credential-shaped approved fact', async (user) => {
      const { adapter, transport } = fixture();
      expect((await adapter.save(scope, { ...turn, user }))[0].ok).toBe(false);
      expect(transport).not.toHaveBeenCalled();
    });
  it('denial and callback failure make no network request', async () => {
    const transport = vi.fn<typeof fetch>();
    for (const consent of [() => null, () => { throw Error('private details'); }]) {
      const adapter = kybMemory({ url: 'http://localhost:9310', application: 'x', fetch: transport, consent });
      const receipts = await adapter.save(scope, turn);
      expect(receipts[0].ok).toBe(false);
      expect(JSON.stringify(receipts)).not.toContain('private details');
    }
    expect(transport).not.toHaveBeenCalled();
  });
  it('forwards cancellation and hides network diagnostics', async () => {
    const controller = new AbortController();
    controller.abort();
    const adapter = kybMemory({ url: 'http://localhost:9310', application: 'x',
      fetch: async (_url, init) => {
        expect(init?.signal?.aborted).toBe(true);
        throw Error('server secret');
      } });
    await expect(adapter.recall(scope, 'x', { signal: controller.signal })).rejects.toThrow('KYB request failed');
  });
});
