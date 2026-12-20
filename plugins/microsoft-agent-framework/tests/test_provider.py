# KYB — Microsoft Agent Framework Python integration
# Copyright (c) 2026 Alexander Panasenko
# Contact: alex@prod.codes
# Author: https://prod.codes/about/
# Project: https://github.com/alex09x/kyb
# SPDX-License-Identifier: MIT
import unittest
from unittest.mock import AsyncMock, patch

import httpx
from agent_framework import (
    Agent,
    AgentSession,
    BaseChatClient,
    ChatResponse,
    Message,
    SessionContext,
)
from kyb_agent_framework import KYBContextProvider, KYBError


class RecordingClient(BaseChatClient):
    async def _inner_get_response(self, *, messages, stream, options, **kwargs):
        self.seen = list(messages)
        return ChatResponse(messages=[Message("assistant", ["ok"])])


class ProviderTests(unittest.IsolatedAsyncioTestCase):
    async def test_real_sdk_agent_lifecycle_no_automatic_write(self):
        p = KYBContextProvider(workspace="alpha")
        p._request = AsyncMock(
            return_value={"workspace": "alpha", "text": "project fact"}
        )
        client = RecordingClient()
        agent = Agent(client, context_providers=[p])
        await agent.run("private conversation")
        self.assertTrue(any("project fact" in m.text for m in client.seen))
        self.assertEqual(p._request.await_count, 1)
        self.assertEqual(p._request.call_args.args, ("GET", "/context"))
        self.assertNotIn("private conversation", str(p._request.call_args))

    async def test_scope_bound_and_explicit_write(self):
        p = KYBContextProvider(workspace="alpha", max_chars=400)
        ctx = SessionContext(input_messages=[])
        p._request = AsyncMock(return_value={"workspace": "alpha", "text": "x" * 10000})
        await p.before_run(agent=None, session=AgentSession(), context=ctx, state={})
        self.assertLessEqual(len(ctx.get_messages()[0].text), 400)
        await p.remember(key="decision", title="A decision", body="Approved fact")
        payload = p._request.call_args.kwargs["json"]
        self.assertEqual(payload["key"], "alpha-decision")
        self.assertEqual(payload["tags"], ["alpha"])
        for result in (
            {"workspace": "beta", "text": "secret"},
            {"workspace": "alpha", "text": "secret", "facts": [{"key": "beta-x"}]},
            {"workspace": "alpha", "text": "secret", "lessons": [{"scope": "beta"}]},
            {"workspace": "alpha", "text": "secret", "facts": None},
            {
                "workspace": "alpha",
                "text": "secret",
                "facts": [{"key": "alpha-x", "tags": [None]}],
            },
        ):
            p._request.return_value = result
            with self.assertRaises(KYBError):
                await p.before_run(agent=None, session=None, context=ctx, state={})
            self.assertEqual(ctx.get_messages(), [])

    async def test_transport_offline_strict_auth_redirect_and_limit(self):
        p = KYBContextProvider(workspace="alpha", token="secret")
        ctx = SessionContext(input_messages=[])
        original = httpx.AsyncClient

        def transport(request):
            if request.headers.get("Authorization") != "Bearer secret":
                raise httpx.ConnectError("no token")
            raise httpx.ConnectError("sensitive network detail")

        with patch(
            "httpx.AsyncClient",
            side_effect=lambda **kw: original(
                **kw, transport=httpx.MockTransport(transport)
            ),
        ):
            state = {}
            await p.before_run(agent=None, session=None, context=ctx, state=state)
            self.assertEqual(state["recall_status"], "unavailable")
            with self.assertRaises(KYBError):
                await p.remember(key="x", title="X", body="X")
            strict = KYBContextProvider(workspace="alpha", offline_ok=False)
            with self.assertRaises(KYBError):
                await strict.before_run(agent=None, session=None, context=ctx, state={})
        for response in (
            httpx.Response(401),
            httpx.Response(302, headers={"Location": "https://example.com"}),
            httpx.Response(200, content=b"x" * 262145),
            httpx.Response(200, content=b"not json"),
        ):
            with patch(
                "httpx.AsyncClient",
                side_effect=lambda response=response, **kw: original(
                    **kw, transport=httpx.MockTransport(lambda req, response=response: response)
                ),
            ), self.assertRaises(KYBError):
                await p.before_run(agent=None, session=None, context=ctx, state={})

    def test_validation(self):
        for ws in ("", "all", "../alpha", "/a/alpha", "Alpha", "alpha/beta"):
            with self.assertRaises(ValueError):
                KYBContextProvider(workspace=ws)
        for kwargs in (
            {"limit": 21},
            {"max_chars": 399},
            {"timeout": float("nan")},
            {"base_url": "http://example.com"},
            {"base_url": "https://u:p@example.com"},
        ):
            with self.assertRaises(ValueError):
                KYBContextProvider(workspace="alpha", **kwargs)
