# KYB for Microsoft Agent Framework Python

Recall project knowledge before each agent run. The provider uses KYB's `/context`
endpoint and Microsoft Agent Framework's Python `ContextProvider.before_run` API.
It targets the released `agent-framework-core==1.29.0`; older preview APIs and the
.NET SDK are unsupported.

## Install

Python 3.11 or newer is required. Install from a checkout:

```sh
pip install ./plugins/microsoft-agent-framework
```

Or install through pip's Git subdirectory support, replacing `REF` with a reviewed
commit or tag containing this plugin:

```sh
pip install 'kyb-agent-framework @ git+https://github.com/alex09x/kyb.git@REF#subdirectory=plugins/microsoft-agent-framework'
```

The package includes the MIT license. Its distribution name is
`kyb-agent-framework`; its import name is `kyb_agent_framework`.

## Use

Start a KYB server using the main repository's setup instructions. It must support
`GET /context` and `POST /knowledge`. Configure a canonical lowercase project slug
explicitly; the provider never infers scope from the current directory or session.
Remote origins require HTTPS. Use a KYB token with read access for recall and write
access if the application calls `remember`.

This complete example uses the real SDK with a local chat client, so it needs no
model account. With KYB running locally, it writes one approved fact, recalls it,
and runs an agent. Save it as `example.py` and run `python example.py`:

```python
import asyncio
import os

from agent_framework import Agent, BaseChatClient, ChatResponse, Message
from kyb_agent_framework import KYBContextProvider


class LocalClient(BaseChatClient):
    async def _inner_get_response(self, *, messages, stream, options, **kwargs):
        recalled = next((m.text for m in messages if "project fact" in m.text), "No fact recalled")
        return ChatResponse(messages=[Message("assistant", [recalled])])


async def main():
    memory = KYBContextProvider(
        workspace="demo",
        base_url=os.getenv("KYB_URL", "http://127.0.0.1:9310"),
        token=os.getenv("KYB_TOKEN"),
        topic="deployment",
        max_chars=2400,
    )
    # Application approval happens before this explicit write.
    await memory.remember(
        key="deployment", title="Deployment project fact",
        body="Deployments require an owner-approved change window.",
    )
    agent = Agent(LocalClient(), context_providers=[memory])
    print((await agent.run("What do we know about deployments?")).text)


asyncio.run(main())
```

Replace `LocalClient()` with your configured Microsoft Agent Framework chat client
for model-backed use. This example client implements the non-streaming path only.

## Scope and failure behavior

The workspace is fixed when constructing a provider. Writes receive a
`<workspace>-<key>` prefix and exactly that workspace tag. Reusing a key updates
that fact through KYB's existing upsert API; writes are unconditional, so coordinate
concurrent editors in the application. There is no automatic extraction,
after-run upload, or registered memory-writing tool. Conversation messages and
responses are never sent to KYB. `topic` is an optional application-supplied string
sent to KYB for ranking; do not put secrets in it.

KYB selects project facts and applicable project/global lessons. The provider
checks the returned workspace and structured fact/lesson scopes, then adds the
rendered text as a user reference message attributed to `kyb:<workspace>`.
Treat the server and its rendered text as trusted data sources; these checks are
not tenant authorization or a defense against a compromised server. Use separate
KYB instances and credentials for security boundaries. KYB can match projects by
shared tags or key prefixes, so choose distinct slugs and avoid overlapping keys.

The injected message, including its reference preface, is bounded by `max_chars`
(400–8000 characters, default 2400). `limit` is 1–20 facts (default 8). HTTP responses
are limited to 256 KiB and HTTP operations have a two-second I/O timeout by default. Redirects,
proxy environment settings, and implicit environment token discovery are disabled.

Connection and timeout failures omit recall by default and set provider state
`recall_status` to `unavailable`. Set `offline_ok=False` to fail the run instead.
Successful recall sets it to `ok`. HTTP authorization failures, malformed responses,
and scope mismatches always raise `KYBError`. Explicit writes always raise on
failure; they are never silently queued or retried. Requests use per-operation
clients and require no application shutdown hook.

## Focused verification

Run from the repository root:

```sh
uv run --with ./plugins/microsoft-agent-framework python -m unittest discover -s plugins/microsoft-agent-framework/tests -p test_provider.py -v
```

For the isolated smoke test, supply an absolute path to a built KYB server:

```sh
KYB_SMOKE_BINARY=/absolute/path/to/kyb-server uv run --with ./plugins/microsoft-agent-framework python -m unittest discover -s plugins/microsoft-agent-framework/tests -p test_smoke.py -v
```

The smoke test launches that binary on a temporary loopback port with temporary
canon, index, audit, and model paths. It writes facts for two projects, verifies
recall isolation, terminates the child, and deletes its data. It does not contact
an existing KYB service. Model credentials, remote model calls, streaming runs,
and SDK versions other than 1.29.0 are outside these checks.

API references: [released Python package](https://pypi.org/project/agent-framework-core/1.29.0/)
and [upstream context providers](https://github.com/microsoft/agent-framework/blob/main/python/packages/core/agent_framework/_sessions.py).
