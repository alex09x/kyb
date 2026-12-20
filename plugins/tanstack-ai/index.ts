/*
 * KYB — TanStack AI memory adapter
 * Copyright (c) 2026 Alexander Panasenko
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/kyb
 * SPDX-License-Identifier: MIT
 */
import { createHash, randomUUID } from 'node:crypto';
import type { MemoryAdapter, MemoryFragment, MemoryScope, MemoryTurn, SaveReceipt } from '@tanstack/ai-memory';

export interface KybOptions {
  /** Dedicated KYB base origin. HTTPS required except on loopback. */
  url: string;
  token?: string;
  /** Distinguishes applications using the same database. */
  application: string;
  /** Return only facts explicitly approved for this save, or null to deny. */
  consent?: (scope: Readonly<MemoryScope>, turn: Readonly<MemoryTurn>) =>
    Promise<readonly string[] | null> | readonly string[] | null;
  /** Trusted application code only; do not promote arbitrary facts into instructions. */
  renderSystemPrompt?: (fragments: readonly Readonly<MemoryFragment>[]) => string;
  timeoutMs?: number;
  fetch?: typeof globalThis.fetch;
}

function digest(value: string): string {
  return createHash('sha256').update(value).digest('hex');
}

function scopeTag(application: string, scope: MemoryScope): string {
  const fields = ['tenantId', 'userId', 'threadId', 'namespace'] as const;
  const values = fields.map((field) => {
    const value = scope[field];
    if (value === undefined && field !== 'threadId') return null;
    if (typeof value !== 'string' || !value.trim() || value.length > 1024) {
      throw new Error('Invalid memory scope');
    }
    return value;
  });
  // Missing is a distinct slot, never a wildcard; serialization is unambiguous.
  return `tsai-${digest(JSON.stringify([application, ...values]))}`;
}

function safeFact(value: unknown): value is string {
  return typeof value === 'string' && value.trim().length > 0 && value.length <= 8000 &&
    !/ghp_[A-Za-z0-9]{20,}|github_pat_[A-Za-z0-9_]{20,}|xox[baprs]-[A-Za-z0-9-]{10,}|-----BEGIN .*PRIVATE KEY-----|\b(?:sk-[a-zA-Z0-9_-]{12,}|kyb_[a-zA-Z0-9_-]+|AKIA[A-Z0-9]{16})\b|\b(?:password|api[_ -]?key|access[_ -]?token|secret)["']?\s*[:=]\s*\S+|Bearer\s+\S+|https?:\/\/[^\s/]+:[^\s/]+@/i.test(value);
}

type Hit = { key?: unknown; body?: unknown; tags?: unknown };

export function kybMemory(options: KybOptions): MemoryAdapter {
  const base = new URL(options.url);
  if (base.username || base.password || base.search || base.hash || base.pathname !== '/' ||
      !['http:', 'https:'].includes(base.protocol) ||
      (base.protocol === 'http:' && !['127.0.0.1', '[::1]', 'localhost'].includes(base.hostname))) {
    throw new Error('Use a KYB origin with HTTPS or loopback HTTP, without credentials');
  }
  if (!options.application?.trim()) throw new Error('application is required');
  const timeout = options.timeoutMs ?? 5000;
  if (!Number.isInteger(timeout) || timeout <= 0 || timeout > 60000) throw new Error('Invalid timeout');
  const request = options.fetch ?? globalThis.fetch;
  async function call(path: string, init: RequestInit = {}): Promise<unknown> {
    const signal = init.signal ? AbortSignal.any([init.signal, AbortSignal.timeout(timeout)]) : AbortSignal.timeout(timeout);
    try {
      signal.throwIfAborted();
      const response = await request(new URL(path, base), {
        ...init, signal, redirect: 'error',
        headers: { Accept: 'application/json', 'Content-Type': 'application/json',
          ...(options.token ? { Authorization: `Bearer ${options.token}` } : {}) },
      });
      if (!response.ok) {
        await response.body?.cancel();
        throw new Error('HTTP failure');
      }
      if (!response.body) throw new Error('Missing response');
      const reader = response.body.getReader();
      const chunks: Uint8Array[] = [];
      let size = 0;
      try {
        for (;;) {
          const { done, value } = await reader.read();
          if (done) break;
          size += value.byteLength;
          if (size > 2_000_000) {
            await reader.cancel();
            throw new Error('Response too large');
          }
          chunks.push(value);
        }
      } finally { reader.releaseLock(); }
      const bytes = new Uint8Array(size);
      let offset = 0;
      for (const chunk of chunks) { bytes.set(chunk, offset); offset += chunk.byteLength; }
      return JSON.parse(new TextDecoder().decode(bytes));
    } catch {
      // Never expose server responses, URLs, tokens, or transport diagnostics.
      throw new Error('KYB request failed');
    }
  }
  return {
    id: 'kyb',
    async save(scope, turn): Promise<SaveReceipt[]> {
      try {
        const tag = scopeTag(options.application, scope);
        if (!options.consent) return [{ ok: false, error: 'Persistence requires explicit consent' }];
        const approved = await options.consent(Object.freeze({ ...scope }), Object.freeze({ ...turn }));
        const facts = Array.isArray(approved) ? [...approved] : null;
        if (facts === null || facts.length === 0) return [{ ok: false, error: 'No approved facts' }];
        if (!Array.isArray(facts) || facts.length > 20 || !facts.every(safeFact)) {
          return [{ ok: false, error: 'Approved facts rejected by content policy' }];
        }
        const receipts: SaveReceipt[] = new Array(facts.length);
        const deadline = AbortSignal.timeout(timeout);
        let next = 0;
        async function write() {
          for (;;) {
            const index = next++;
            if (index >= facts!.length) return;
            const body = facts![index];
            try {
              await call('/knowledge', { method: 'POST', signal: deadline, body: JSON.stringify({
                key: `${tag}-${randomUUID().replaceAll('-', '').slice(0, 24)}`, title: 'Approved memory fact', body, tags: [tag], refs: [],
              }) });
              receipts[index] = { ok: true };
            } catch { receipts[index] = { ok: false, error: 'KYB write failed' }; }
          }
        }
        await Promise.all(Array.from({ length: Math.min(4, facts.length) }, () => write()));
        return receipts;
      } catch { return [{ ok: false, error: 'Memory save rejected' }]; }
    },
    async recall(scope, query, recallOptions) {
      const tag = scopeTag(options.application, scope);
      // Never send user queries or request unscoped internal knowledge.
      const params = new URLSearchParams({ q: '', tag, kind: 'knowledge', limit: '20', deadlines: 'false' });
      const data = await call(`/search?${params}`, { signal: recallOptions?.signal });
      if (!data || typeof data !== 'object' || !('hits' in data) || !Array.isArray(data.hits)) {
        throw new Error('Invalid KYB search response');
      }
      const words = query.toLowerCase().match(/[\p{L}\p{N}]+/gu) ?? [];
      const fragments = (data.hits as unknown[]).filter((hit): hit is Hit =>
        hit !== null && typeof hit === 'object' && !Array.isArray(hit),
      ).filter((hit) =>
        typeof hit.key === 'string' && hit.key.startsWith(`${tag}-`) &&
        Array.isArray(hit.tags) && hit.tags.includes(tag) && safeFact(hit.body),
      ).map((hit) => ({ text: hit.body as string, source: hit.key as string,
        score: words.reduce((n, word) => n + Number((hit.body as string).toLowerCase().includes(word)), 0),
      })).filter((hit) => hit.score > 0).sort((a, b) => b.score - a.score).slice(0, 5)
        .map(({ text, source }) => ({ text, source }));
      const dataFragments = Object.freeze(fragments.map((fragment) => Object.freeze({ ...fragment })));
      return { systemPrompt: options.renderSystemPrompt?.(dataFragments) ?? '', fragments };
    },
  };
}
