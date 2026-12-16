# KYB (Know Your Business) — git-backed knowledge base and incident tracker for AI agent fleets
# Copyright (c) 2026 Alexander Panasenko
#
# Contact: alex@prod.codes
# Author: https://prod.codes/about/
# Project: https://github.com/alex09x/kyb
# SPDX-License-Identifier: MIT

"""Tests for the KYB memory provider plugin for Hermes Agent.

Exercises real HTTP interactions against an in-process KYB-compatible server
(and integrates with Hermes's MemoryManager when run inside a Hermes env).
"""

from __future__ import annotations

import http.server
import json
import os
import socket
import sys
import tempfile
import threading
import unittest
import urllib.parse
from pathlib import Path
from typing import Any

REPO_ROOT = Path(__file__).resolve().parent.parent
if str(REPO_ROOT) not in sys.path:
    sys.path.insert(0, str(REPO_ROOT))


class _FakeKybState:
    """In-memory KYB REST API matching KYB 0.4.1 /search, /knowledge, /healthz."""

    def __init__(self, *, required_token: str = "") -> None:
        self.required_token = required_token
        self.entries: dict[str, dict[str, Any]] = {}
        self.requests: list[tuple[str, str, dict[str, str]]] = []
        self.lock = threading.Lock()
        self._seq = 0

    def record(self, method: str, path: str, headers: dict[str, str]) -> None:
        with self.lock:
            self.requests.append((method, path, dict(headers)))

    def upsert(self, payload: dict[str, Any]) -> dict[str, Any]:
        with self.lock:
            self._seq += 1
            sha = f"{self._seq:040x}"
            key = str(payload["key"])
            entry = {
                "key": key,
                "title": str(payload["title"]),
                "body": str(payload["body"]),
                "tags": list(payload.get("tags") or []),
                "refs": list(payload.get("refs") or []),
                "sha": sha,
            }
            self.entries[key] = entry
            return {"key": key, "sha": sha, "status": "ok"}

    def search(self, query: str, tags: list[str], limit: int) -> list[dict[str, Any]]:
        tokens = [t.lower() for t in query.split() if t.strip()]
        with self.lock:
            hits = []
            for entry in self.entries.values():
                if tags and not all(t in entry["tags"] for t in tags):
                    continue
                haystack = f"{entry['key']} {entry['title']} {entry['body']}".lower()
                if tokens and not any(tok in haystack for tok in tokens):
                    continue
                hits.append(dict(entry))
            return hits[:limit]


def _start_fake_kyb(*, required_token: str = "") -> tuple[http.server.ThreadingHTTPServer, _FakeKybState, str]:
    state = _FakeKybState(required_token=required_token)

    class Handler(http.server.BaseHTTPRequestHandler):
        def log_message(self, format: str, *args: Any) -> None:
            return

        def _check_auth(self) -> bool:
            if not state.required_token:
                return True
            got = self.headers.get("Authorization", "")
            if got != f"Bearer {state.required_token}":
                self._send_json(401, {"error": "unauthorized"})
                return False
            return True

        def _send_json(self, code: int, body: dict[str, Any]) -> None:
            raw = json.dumps(body).encode("utf-8")
            self.send_response(code)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(raw)))
            self.end_headers()
            self.wfile.write(raw)

        def do_GET(self) -> None:
            state.record("GET", self.path, {k.lower(): v for k, v in self.headers.items()})
            if self.path == "/healthz":
                self._send_json(200, {"status": "ok", "version": "0.4.1"})
                return
            if not self._check_auth():
                return
            parsed = urllib.parse.urlsplit(self.path)
            if parsed.path == "/search":
                qs = urllib.parse.parse_qs(parsed.query)
                q = (qs.get("q") or [""])[0]
                limit = int((qs.get("limit") or ["10"])[0])
                raw_tag = (qs.get("tag") or [""])[0]
                tags = [t.strip() for t in raw_tag.split(",") if t.strip()]
                hits = state.search(q, tags, limit)
                self._send_json(200, {"count": len(hits), "hits": hits})
                return
            if parsed.path.startswith("/knowledge/"):
                key = urllib.parse.unquote(parsed.path[len("/knowledge/") :])
                with state.lock:
                    entry = state.entries.get(key)
                if entry is None:
                    self._send_json(404, {"error": "not found"})
                    return
                self._send_json(200, {"entry": dict(entry)})
                return
            self._send_json(404, {"error": "unknown route"})

        def do_POST(self) -> None:
            state.record("POST", self.path, {k.lower(): v for k, v in self.headers.items()})
            if not self._check_auth():
                return
            length = int(self.headers.get("Content-Length", "0"))
            raw = self.rfile.read(length)
            payload = json.loads(raw.decode("utf-8"))
            if self.path == "/knowledge":
                self._send_json(200, state.upsert(payload))
                return
            self._send_json(404, {"error": "unknown route"})

    server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
    port = server.server_address[1]
    thread = threading.Thread(target=server.serve_forever, daemon=True)
    thread.start()
    return server, state, f"http://127.0.0.1:{port}"


def _unused_port() -> int:
    with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as s:
        s.bind(("127.0.0.1", 0))
        return int(s.getsockname()[1])


class TestKybHermesPlugin(unittest.TestCase):
    def setUp(self) -> None:
        from plugins.hermes import KybMemoryProvider

        self.KybMemoryProvider = KybMemoryProvider

    def _close_server(self, server: http.server.ThreadingHTTPServer) -> None:
        server.shutdown()
        server.server_close()

    def test_save_and_recall_across_sessions(self) -> None:
        server, state, url = _start_fake_kyb()
        self.addCleanup(self._close_server, server)
        with tempfile.TemporaryDirectory() as home:
            p1 = self.KybMemoryProvider()
            p1.save_config({"url": url, "shared": False}, home)
            p1.initialize("session-1", hermes_home=home, platform="cli")

            res = json.loads(
                p1.handle_tool_call(
                    "kyb_remember",
                    {
                        "key": "deploy-port",
                        "title": "Billing service port",
                        "body": "Billing API listens on port 8443 behind TLS.",
                        "tags": ["infra"],
                    },
                )
            )
            self.assertTrue(res["ok"], res)
            p1.shutdown()

            # New session, new provider instance
            p2 = self.KybMemoryProvider()
            p2.initialize("session-2", hermes_home=home, platform="cli")
            prefetched = p2.prefetch("What port does billing listen on?", session_id="session-2")
            self.assertIn("Billing API listens on port 8443", prefetched)
            status = p2.recall_status()
            self.assertIsNotNone(status)
            self.assertEqual(status.count, 1)

            search_res = json.loads(p2.handle_tool_call("kyb_search", {"query": "billing 8443"}))
            self.assertTrue(search_res["ok"])
            self.assertEqual(search_res["count"], 1)

            get_res = json.loads(p2.handle_tool_call("kyb_get", {"key": "deploy-port"}))
            self.assertTrue(get_res["ok"])
            self.assertIn("8443", get_res["entry"]["body"])
            p2.shutdown()

    def test_sync_turn_never_uploads_transcript(self) -> None:
        server, state, url = _start_fake_kyb()
        self.addCleanup(self._close_server, server)
        with tempfile.TemporaryDirectory() as home:
            p = self.KybMemoryProvider()
            p.save_config({"url": url}, home)
            p.initialize("session-1", hermes_home=home, platform="cli")
            p.sync_turn("private user conversation", "assistant reply", session_id="session-1")
            p.shutdown()
            self.assertEqual(len(state.requests), 0)
            self.assertEqual(len(state.entries), 0)

    def test_unreachable_kyb_fails_open(self) -> None:
        closed_url = f"http://127.0.0.1:{_unused_port()}"
        with tempfile.TemporaryDirectory() as home:
            p = self.KybMemoryProvider()
            p.save_config({"url": closed_url, "timeout_seconds": 0.5}, home)
            self.assertTrue(p.is_available())
            p.initialize("session-down", hermes_home=home, platform="cli")

            self.assertEqual(p.prefetch("billing port", session_id="session-down"), "")
            self.assertIsNone(p.recall_status())

            res = json.loads(p.handle_tool_call("kyb_search", {"query": "billing"}))
            self.assertFalse(res["ok"])
            self.assertIn("unreachable", res["error"].lower())
            p.shutdown()

    def test_profile_isolation_by_default_and_explicit_shared_opt_in(self) -> None:
        server, _state, url = _start_fake_kyb()
        self.addCleanup(self._close_server, server)
        with tempfile.TemporaryDirectory() as home_a, tempfile.TemporaryDirectory() as home_b:
            pa = self.KybMemoryProvider()
            pa.save_config({"url": url}, home_a)
            pa.initialize("s-a", hermes_home=home_a, platform="cli")

            pb = self.KybMemoryProvider()
            pb.save_config({"url": url}, home_b)
            pb.initialize("s-b", hermes_home=home_b, platform="cli")

            saved = json.loads(
                pa.handle_tool_call(
                    "kyb_remember",
                    {
                        "key": "alpha-note",
                        "title": "Alpha profile secret note",
                        "body": "Only profile A should see alpha-token-991.",
                    },
                )
            )
            self.assertTrue(saved["ok"])
            full_key_a = saved["key"]

            # Profile B must NOT see Profile A's entry via prefetch, search, or direct get
            self.assertEqual(pb.prefetch("alpha-token-991", session_id="s-b"), "")
            search_b = json.loads(pb.handle_tool_call("kyb_search", {"query": "alpha-token-991"}))
            self.assertTrue(search_b["ok"])
            self.assertEqual(search_b["count"], 0)
            get_b_slug = json.loads(pb.handle_tool_call("kyb_get", {"key": "alpha-note"}))
            self.assertFalse(get_b_slug["ok"])
            get_b_full = json.loads(pb.handle_tool_call("kyb_get", {"key": full_key_a}))
            self.assertFalse(get_b_full["ok"])
            pa.shutdown()
            pb.shutdown()

            # Explicit shared opt-in allows sharing across profiles
            pa_shared = self.KybMemoryProvider()
            pa_shared.save_config({"url": url, "shared": True}, home_a)
            pa_shared.initialize("s-a2", hermes_home=home_a, platform="cli")

            pb_shared = self.KybMemoryProvider()
            pb_shared.save_config({"url": url, "shared": True}, home_b)
            pb_shared.initialize("s-b2", hermes_home=home_b, platform="cli")

            saved_shared = json.loads(
                pa_shared.handle_tool_call(
                    "kyb_remember",
                    {
                        "key": "team-runbook",
                        "title": "Shared team runbook",
                        "body": "Shared canary checklist 42.",
                    },
                )
            )
            self.assertTrue(saved_shared["ok"])
            search_shared = json.loads(pb_shared.handle_tool_call("kyb_search", {"query": "canary checklist 42"}))
            self.assertTrue(search_shared["ok"])
            self.assertEqual(search_shared["count"], 1)
            pa_shared.shutdown()
            pb_shared.shutdown()

    def test_auth_token_uses_hermes_secret_scope_only(self) -> None:
        server, _state, url = _start_fake_kyb(required_token="kyb-test-secret-123")
        self.addCleanup(self._close_server, server)
        from agent.secret_scope import reset_secret_scope, set_secret_scope

        with tempfile.TemporaryDirectory() as home:
            p = self.KybMemoryProvider()
            p.save_config({"url": url}, home)

            # Without token in secret_scope -> 401 cleanly reported
            tok = set_secret_scope({"UNRELATED_API_KEY": "should-not-leak"})
            try:
                p.initialize("s-noauth", hermes_home=home, platform="cli")
                res = json.loads(p.handle_tool_call("kyb_search", {"query": "anything"}))
                self.assertFalse(res["ok"])
                self.assertIn("401", res["error"])
                p.shutdown()
            finally:
                reset_secret_scope(tok)

            # With KYB_TOKEN in secret_scope -> succeeds
            tok2 = set_secret_scope({"KYB_TOKEN": "kyb-test-secret-123"})
            try:
                p2 = self.KybMemoryProvider()
                p2.initialize("s-auth", hermes_home=home, platform="cli")
                res2 = json.loads(p2.handle_tool_call("kyb_search", {"query": "anything"}))
                self.assertTrue(res2["ok"])
                p2.shutdown()
            finally:
                reset_secret_scope(tok2)


if __name__ == "__main__":
    unittest.main()
