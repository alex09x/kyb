/*
 * KYB — isolated TanStack AI smoke test
 * Copyright (c) 2026 Alexander Panasenko
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/kyb
 * SPDX-License-Identifier: MIT
 */
import { spawn } from 'node:child_process';
import { mkdtemp, rm } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { createServer } from 'node:net';
import { once } from 'node:events';
import { expect, it } from 'vitest';
import { kybMemory } from './index.js';

it('round-trips approved synthetic facts against a fresh isolated real KYB server', async () => {
  if (!process.env.KYB_SMOKE_BINARY) throw Error('Set KYB_SMOKE_BINARY to an absolute kyb-server executable');
  const root = await mkdtemp(join(tmpdir(), 'kyb-tanstack-smoke-'));
  const socket = createServer();
  socket.listen(0, '127.0.0.1');
  await once(socket, 'listening');
  const address = socket.address();
  if (!address || typeof address === 'string') throw Error('No isolated test port');
  const port = address.port;
  await new Promise<void>((resolve, reject) => socket.close((e) => e ? reject(e) : resolve()));
  const child = spawn(process.env.KYB_SMOKE_BINARY, [], {
    cwd: root,
    // Do not inherit KYB credentials, .env files, model paths, or live data configuration.
    env: { PATH: process.env.PATH, HOME: root, KYB_AUTH: 'off', KYB_ADDR: `127.0.0.1:${port}`,
      KYB_DATA: join(root, 'data'), KYB_INDEX: join(root, 'index'),
      KYB_AUDIT: join(root, 'audit.jsonl'), KYB_MODEL: join(root, 'no-model') },
    stdio: 'ignore',
  });
  let spawnError: Error | undefined;
  child.on('error', (error) => { spawnError = error; });
  const exited = new Promise<void>((resolve) => {
    child.once('close', () => resolve());
  });
  const url = `http://127.0.0.1:${port}`;
  try {
    let ready = false;
    for (let n = 0; n < 100; n++) {
      if (spawnError) throw spawnError;
      if (child.exitCode !== null) throw Error('Isolated KYB exited before readiness');
      try { ready = (await fetch(`${url}/healthz`, { signal: AbortSignal.timeout(200) })).ok; } catch { /* starting */ }
      if (ready) break;
      await new Promise((r) => setTimeout(r, 100));
    }
    expect(ready).toBe(true);
    const adapter = kybMemory({ url, application: 'synthetic-smoke', consent: () => ['Synthetic preference: TypeScript'] });
    const scope = { threadId: 'synthetic-thread', tenantId: 'synthetic-tenant', namespace: 'synthetic' };
    expect(await adapter.save(scope, { user: 'Never persist this transcript', assistant: 'Nor this one' })).toEqual([{ ok: true }]);
    const recalled = await adapter.recall(scope, 'TypeScript');
    expect(recalled.systemPrompt).toBe('');
    expect(recalled.fragments?.[0].text).toBe('Synthetic preference: TypeScript');
    for (const other of [{ ...scope, userId: 'different' }, { ...scope, tenantId: undefined },
      { ...scope, threadId: 'other' }, { ...scope, namespace: undefined }]) {
      expect((await adapter.recall(other, 'TypeScript')).fragments).toEqual([]);
    }
    const rows = await (await fetch(`${url}/search?q=&deadlines=false`)).json();
    expect(rows.hits).toHaveLength(1);
    expect(rows.hits[0].body).toBe('Synthetic preference: TypeScript');
  } finally {
    child.kill('SIGTERM');
    const timer = setTimeout(() => child.kill('SIGKILL'), 2000);
    await exited;
    clearTimeout(timer);
    await rm(root, { recursive: true, force: true });
  }
}, 20000);
