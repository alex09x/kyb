# KYB memory adapter for TanStack AI

This Node.js TypeScript adapter implements the published `MemoryAdapter` from
`@tanstack/ai-memory@1.1.0`. That release includes
`@tanstack/ai-memory/testkit`; `adapter.test.ts` invokes its
`runMemoryAdapterContract` directly. Dependencies are pinned in `package-lock.json`.
No changes to KYB core or other integrations are required.

## Install from this repository

Use Node.js 22 or later. From a KYB checkout at the revision you want to deploy:

```sh
npm --prefix plugins/tanstack-ai ci --ignore-scripts --legacy-peer-deps
npm --prefix plugins/tanstack-ai run build
npm pack ./plugins/tanstack-ai --pack-destination plugins/tanstack-ai
```

Install the resulting `plugins/tanstack-ai/kyb-tanstack-ai-memory-0.1.0.tgz` into your application,
alongside `@tanstack/ai-memory@1.1.0` and its `@tanstack/ai@1.1.0` peer. The package
is private to prevent accidental npm publication. Building before packing is
required; installation does not execute a build hook.

```ts
import { kybMemory } from '@kyb/tanstack-ai-memory';
import { memoryMiddleware } from '@tanstack/ai-memory';

const adapter = kybMemory({
  url: 'http://127.0.0.1:9310',
  application: 'my-app',
  token: process.env.KYB_TOKEN,
  // Read a one-use approval from your authenticated application state.
  // Return approved fact strings, or null when the user has not approved a save.
  consent: async (scope, turn) => takeApprovedFacts(scope, turn),
});

const middleware = memoryMiddleware({
  adapter,
  scope: () => trustedScopeForThisRequest(),
});
```

`takeApprovedFacts` and `trustedScopeForThisRequest` are application code you supply.
The approval callback must check explicit user
approval for that turn and return only the text the user approved. Do not replace
it with a callback that always returns the transcript. Without `consent`, every
save returns a failed receipt and performs no request. Assistant messages are
never selected automatically. Use the resulting adapter with TanStack's
`memoryMiddleware` according to the pinned API, or call `save(scope, turn)` and
`recall(scope, query)` directly.

Resolve scope identities from trusted server session state. The scope digest
includes application, tenantId, userId, threadId, and namespace. Missing fields
occupy distinct slots: they never mean “all users” or match a present field.
Empty strings, nulls, and non-string identities are rejected. Missing userId
cannot distinguish two anonymous users with the same remaining scope; allocate
a trusted, unique threadId for each anonymous session. Runtime scope mutation
during an asynchronous consent callback does not change the write scope.

## Privacy and isolation

Use a dedicated KYB database for application memory. This adapter uses a scoped
tag on every search and checks both the tag and key prefix on every result.
These filters are application isolation, not a server authorization boundary:
any client with broad KYB access can read or forge entries. Separate databases
and credentials are needed across mutually untrusted tenants. Never point this
adapter at a store containing internal operational knowledge.

Recall fetches at most 1,000 current knowledge entries in the exact scope, ranks
them locally by query-word overlap, and returns at most five facts. The query
and conversation are not sent to KYB during recall. There is no semantic search,
pagination, deduplication, TTL, deletion API, transcript capture, or background
task. More than 1,000 facts can reduce recall completeness. Fact order breaks
ties. Recalled text enters the model context as untrusted data; prompt injection
remains an application concern.

Approved facts are stored in KYB's git history. Deleting a current entry does not
erase historical copies or backups. Use your retention and erasure policy before
collecting personal data. Do not approve secrets or internal data. A conservative
pattern filter rejects common credential forms on writes and recall, but cannot
recognize every secret or determine whether arbitrary text is confidential.
The approval callback is the primary content boundary.

Only the configured origin receives requests. HTTPS is required except for
loopback HTTP; URL credentials and redirects are rejected. Tokens are supplied
explicitly in options and sent only in an Authorization header. No credential
files, global configuration, or environment files are read by the adapter.
KYB may audit HTTP requests and persist approved facts in its data/index stores.
The default request timeout is five seconds. Recall propagates a sanitized
error on transport failure or cancellation. Save returns sanitized per-write
receipts; a multi-fact save can partially succeed and is not transactional.
There are no automatic retries. Optional inspection methods are omitted.

## Focused verification

```sh
npm --prefix plugins/tanstack-ai test
KYB_SMOKE_BINARY=/absolute/path/to/kyb-server npm --prefix plugins/tanstack-ai run smoke
```

The smoke test requires a real KYB binary. It creates a temporary data repository,
index, audit file, and model path, starts its own loopback server on a temporary
port, and removes the test data after terminating the process. It sends synthetic
facts only and does not inherit KYB settings or authentication. It never connects
to a pre-existing KYB service. A missing binary fails the test rather than skipping.
The released KYB `v0.9.2` binary is available for Apple Silicon from the repository
release page; other platforms can supply a compatible locally built binary.

The upstream suite uses synthetic user-text approvals in its test-only factory;
that factory is not the production default. Additional tests cover missing scope
dimensions, unscoped server results, consent, common secrets, and cancellation.

License: MIT. Upstream API source is included in the published
[`@tanstack/ai-memory@1.1.0` tarball](https://registry.npmjs.org/@tanstack/ai-memory/-/ai-memory-1.1.0.tgz).
