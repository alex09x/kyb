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


class BadCompressedStream(httpx.AsyncByteStream):
    async def __aiter__(self):
        yield b"bad gzip"


class ProviderTests(unittest.IsolatedAsyncioTestCase):
    @staticmethod
    def response(p):
        return {"workspace": p.scope_tag, "isolated": True, "text": "unchecked secret",
                "facts": [{"key": "existing", "tags": [p.scope_tag],
                           "title": "project fact", "snippet": "approved body"}], "lessons": []}

    async def test_collision_reserved_and_final_key(self):
        keys = []
        for ws, key in (("alpha", "beta-config"), ("alpha-beta", "config"),
                        ("inc", "config"), ("task", "config"),
                        ("retired", "config"), ("lesson", "config"),
                        ("withdrawn", "config"), ("superseded", "x" * 100),
                        ("w" * 80, "x" * 100)):
            p = KYBContextProvider(workspace=ws)
            p._request = AsyncMock(return_value={})
            await p.remember(key=key, title="Approved", body="Body")
            payload = p._request.call_args.kwargs["json"]
            self.assertRegex(payload["key"], r"^maf-[a-f0-9]{64}$")
            self.assertEqual(payload["tags"], [p.scope_tag])
            keys.append(payload["key"])
        self.assertEqual(len(keys), len(set(keys)))
        for key in ("_", "a_", "a-", "a" * 101):
            with self.assertRaises(ValueError):
                await p.remember(key=key, title="X", body="X")

    async def test_structured_only_exact_scope_and_whole_entries(self):
        p = KYBContextProvider(workspace="alpha", max_chars=400)
        ctx = SessionContext(input_messages=[])
        response = self.response(p)
        p._request = AsyncMock(return_value=response)
        await p.before_run(agent=None, session=None, context=ctx, state={})
        text = ctx.get_messages()[0].text
        self.assertIn("approved body", text)
        self.assertNotIn("unchecked secret", text)
        response["facts"][0]["snippet"] = "qualification " * 100
        await p.before_run(agent=None, session=None, context=ctx, state={})
        text = ctx.get_messages()[0].text
        self.assertLessEqual(len(text), 400)
        self.assertIn("truncated", text)
        self.assertNotIn("qualification", text)
        response["facts"][0]["tags"] = [KYBContextProvider(workspace="alpha-beta").scope_tag]
        with self.assertRaises(KYBError):
            await p.before_run(agent=None, session=None, context=ctx, state={})
        self.assertEqual(ctx.get_messages(), [])

    async def test_scoped_lessons_precede_facts_and_global_lessons(self):
        p = KYBContextProvider(workspace="alpha", max_chars=800)
        response = self.response(p)
        response["lessons"] = [
            {"key": "global", "title": "global rule", "scope": "all"},
            {"key": "local", "title": "workspace rule", "scope": p.scope_tag},
        ]
        p._request = AsyncMock(return_value=response)
        ctx = SessionContext(input_messages=[])
        await p.before_run(agent=None, session=None, context=ctx, state={})
        text = ctx.get_messages()[0].text
        self.assertLess(text.index('"key": "local"'), text.index('"key": "existing"'))
        self.assertLess(text.index('"key": "existing"'), text.index('"key": "global"'))
        self.assertNotIn("truncated", text)

        p = KYBContextProvider(workspace="alpha", max_chars=400)
        p._request = AsyncMock(return_value=response)
        await p.before_run(agent=None, session=None, context=ctx, state={})
        text = ctx.get_messages()[0].text
        self.assertIn('"key": "local"', text)
        self.assertNotIn('"key": "existing"', text)
        self.assertLessEqual(len(text), 400)
        self.assertTrue(text.endswith("(truncated; retrieve full entries from KYB)"))

    async def test_overlong_entries_allow_later_shorter_rows(self):
        p = KYBContextProvider(workspace="alpha", max_chars=800)
        response = self.response(p)
        response["lessons"] = [
            {"key": "long-global", "title": "x" * 1000, "scope": "all"},
            {"key": "global", "title": "global rule", "scope": "all"},
            {"key": "long-local", "title": "x" * 1000, "scope": p.scope_tag},
            {"key": "local", "title": "workspace rule", "scope": p.scope_tag},
        ]
        response["facts"].insert(0, {
            "key": "long-fact", "title": "large fact", "snippet": "x" * 1000,
            "tags": [p.scope_tag],
        })
        p._request = AsyncMock(return_value=response)
        ctx = SessionContext(input_messages=[])
        await p.before_run(agent=None, session=None, context=ctx, state={})
        text = ctx.get_messages()[0].text
        self.assertLessEqual(len(text), 800)
        self.assertNotIn("long-", text)
        self.assertLess(text.index('"key": "local"'), text.index('"key": "existing"'))
        self.assertLess(text.index('"key": "existing"'), text.index('"key": "global"'))
        self.assertTrue(text.endswith("(truncated; retrieve full entries from KYB)"))

    async def test_metadata_mismatch(self):
        p = KYBContextProvider(workspace="alpha")
        ctx = SessionContext(input_messages=[])
        for change in (
            {"workspace": "alpha"}, {"isolated": False}, {"facts": None},
            {"facts": [{"key": "alpha-beta-config", "tags": ["alpha-beta"]}]},
            {"facts": [{"key": "x", "tags": [p.scope_tag, None]}]},
            {"facts": [{"key": "x", "tags": [p.scope_tag, "lesson"]}]},
            {"facts": [{"key": "x", "tags": [p.scope_tag], "title": "X"}]},
            {"lessons": [{"key": "x", "title": "X", "scope": "alpha"}]},
            {"lessons": [{"key": "x", "scope": "all"}]},
        ):
            p._request = AsyncMock(return_value={**self.response(p), **change})
            with self.assertRaises(KYBError):
                await p.before_run(agent=None, session=None, context=ctx, state={})
            self.assertEqual(ctx.get_messages(), [])

    async def test_real_sdk_agent_lifecycle_no_automatic_write(self):
        p = KYBContextProvider(workspace="alpha")
        p._request = AsyncMock(
            return_value=self.response(p)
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
        p._request = AsyncMock(return_value=self.response(p))
        await p.before_run(agent=None, session=AgentSession(), context=ctx, state={})
        self.assertLessEqual(len(ctx.get_messages()[0].text), 400)
        await p.remember(key="decision", title="A decision", body="Approved fact")
        payload = p._request.call_args.kwargs["json"]
        self.assertRegex(payload["key"], r"^maf-[a-f0-9]{64}$")
        self.assertEqual(payload["tags"], [p.scope_tag])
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
            httpx.Response(200, headers={"Content-Encoding": "gzip"}, stream=BadCompressedStream()),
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
