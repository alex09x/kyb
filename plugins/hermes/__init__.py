# KYB (Know Your Business) — git-backed knowledge base and incident tracker for AI agent fleets
# Copyright (c) 2026 Alexander Panasenko
#
# Contact: alex@prod.codes
# Author: https://prod.codes/about/
# Project: https://github.com/alex09x/kyb
# SPDX-License-Identifier: MIT

"""KYB (Know Your Business) memory provider plugin for Hermes Agent."""

from __future__ import annotations

import json
import logging
import threading
from typing import Any, Optional

from agent.memory_provider import (
    MemoryProvider,
    RecallStatus,
    is_trivial_prompt,
    spawn_context_thread,
)

from .client import KybClient, KybError
from .config import (
    DEFAULT_KYB_URL,
    KybConfig,
    get_scoped_secret,
    load_config,
    profile_scope_tag,
    sanitize_key_slug,
    save_config_values,
)

logger = logging.getLogger(__name__)

MAX_SNIPPET_CHARS = 400
MAX_PREFETCH_CHARS = 2400

_SYSTEM_PROMPT = (
    "You have access to a KYB (Know Your Business) knowledge base via kyb_search, "
    "kyb_get, and kyb_remember. Conversations are not automatically uploaded to KYB. "
    "Use kyb_remember explicitly to store durable facts, decisions, or infrastructure notes "
    "(English text; re-saving the same key adds a new git version). Use kyb_search and "
    "kyb_get to look up previously stored facts."
)


class KybMemoryProvider(MemoryProvider):
    """Direct-HTTP KYB memory provider with per-profile isolation by default."""

    def __init__(self) -> None:
        self._hermes_home: str = ""
        self._session_id: str = ""
        self._agent_context: str = "primary"
        self._config: KybConfig = KybConfig()
        self._scope_tag: str = ""
        self._client: Optional[KybClient] = None
        self._lock = threading.Lock()
        self._prefetch_cache: dict[tuple[str, str], tuple[str, Optional[RecallStatus]]] = {}
        self._prefetch_thread: Optional[threading.Thread] = None
        self._last_recall: Optional[RecallStatus] = None

    @property
    def name(self) -> str:
        return "kyb"

    def is_available(self) -> bool:
        """Check config validity without making any network calls."""
        try:
            cfg = load_config(self._hermes_home or None)
            return bool(cfg.url)
        except ValueError:
            return False

    def unavailable_reason(self) -> str:
        return "KYB server URL is invalid. Configure a valid http:// or https:// URL via `hermes memory setup`."

    def initialize(self, session_id: str, **kwargs: Any) -> None:
        hermes_home = str(kwargs.get("hermes_home") or "")
        self._hermes_home = hermes_home
        self._session_id = session_id
        self._agent_context = str(kwargs.get("agent_context") or "primary")
        self._config = load_config(hermes_home or None)
        if self._config.shared:
            self._scope_tag = self._config.scope_tag
        else:
            self._scope_tag = profile_scope_tag(hermes_home or "default")

        token = get_scoped_secret("KYB_TOKEN")
        workspace = self._scope_tag or "hermes-shared"
        self._client = KybClient(
            self._config.url,
            token=token,
            timeout=self._config.timeout_seconds,
            workspace=workspace,
        )
        with self._lock:
            self._prefetch_cache.clear()
            self._last_recall = None

    def system_prompt_block(self) -> str:
        return _SYSTEM_PROMPT

    def _query_tags(self, extra_tag: str = "") -> list[str]:
        tags: list[str] = []
        if self._scope_tag:
            tags.append(self._scope_tag)
        if extra_tag and extra_tag.strip():
            for part in extra_tag.split(","):
                cleaned = part.strip()
                if cleaned and cleaned not in tags:
                    tags.append(cleaned)
        return tags

    def _scoped_key(self, raw_key: str) -> str:
        slug = sanitize_key_slug(raw_key)
        if not slug:
            return ""
        if self._scope_tag and not self._config.shared:
            prefix = f"{self._scope_tag}-"
            if not slug.startswith(prefix):
                return f"{prefix}{slug}"
        return slug

    def _entry_in_scope(self, entry: dict[str, Any]) -> bool:
        if not self._scope_tag:
            return True
        tags = entry.get("tags")
        if isinstance(tags, list) and self._scope_tag in tags:
            return True
        key = str(entry.get("key") or "")
        return not self._config.shared and key.startswith(f"{self._scope_tag}-")

    def _run_prefetch_query(self, query: str) -> tuple[str, Optional[RecallStatus]]:
        if not self._client or not self._config.prefetch_enabled or is_trivial_prompt(query):
            return "", None
        try:
            resp = self._client.search(
                query,
                limit=self._config.prefetch_limit,
                tags=self._query_tags(),
            )
        except KybError as exc:
            logger.debug("KYB prefetch skipped: %s", exc)
            return "", None

        hits = resp.get("hits")
        if not isinstance(hits, list) or not hits:
            return "", None

        lines = ["<kyb-memory>"]
        total = len(lines[0])
        included = 0
        for hit in hits:
            if not isinstance(hit, dict):
                continue
            key = str(hit.get("key") or "")
            title = str(hit.get("title") or "")
            body = str(hit.get("body") or "").strip().replace("\n", " ")
            if len(body) > MAX_SNIPPET_CHARS:
                body = body[: MAX_SNIPPET_CHARS - 3].rstrip() + "..."
            line = f"- [{key}] {title}: {body}" if body else f"- [{key}] {title}"
            if total + len(line) + 16 > MAX_PREFETCH_CHARS:
                break
            lines.append(line)
            total += len(line) + 1
            included += 1

        if included == 0:
            return "", None
        lines.append("</kyb-memory>")
        return "\n".join(lines), RecallStatus(provider_label="KYB", count=included)

    def prefetch(self, query: str, *, session_id: str = "") -> str:
        if is_trivial_prompt(query) or not self._config.prefetch_enabled:
            with self._lock:
                self._last_recall = None
            return ""

        cache_key = (session_id or self._session_id, query.strip())
        with self._lock:
            cached = self._prefetch_cache.pop(cache_key, None)
        if cached is not None:
            text, status = cached
            with self._lock:
                self._last_recall = status
            return text

        text, status = self._run_prefetch_query(query.strip())
        with self._lock:
            self._last_recall = status
        return text

    def queue_prefetch(self, query: str, *, session_id: str = "") -> None:
        if (
            self._agent_context != "primary"
            or not self._config.prefetch_enabled
            or is_trivial_prompt(query)
        ):
            return
        sid = session_id or self._session_id
        q = query.strip()

        def _worker() -> None:
            result = self._run_prefetch_query(q)
            with self._lock:
                if len(self._prefetch_cache) >= 8:
                    self._prefetch_cache.clear()
                self._prefetch_cache[(sid, q)] = result

        thread = spawn_context_thread(_worker, name="kyb-prefetch")
        self._prefetch_thread = thread
        thread.start()

    def recall_status(self) -> Optional[RecallStatus]:
        with self._lock:
            return self._last_recall

    def sync_turn(
        self,
        user_content: str,
        assistant_content: str,
        *,
        session_id: str = "",
        messages: Optional[list[dict[str, Any]]] = None,
        turn_author: Optional[dict[str, Any]] = None,
    ) -> None:
        # Deliberately a no-op: never auto-upload conversation transcripts to KYB.
        return None

    def on_session_switch(
        self,
        new_session_id: str,
        *,
        parent_session_id: str = "",
        reset: bool = False,
        rewound: bool = False,
        **kwargs: Any,
    ) -> None:
        self._session_id = new_session_id
        with self._lock:
            self._prefetch_cache.clear()
            self._last_recall = None

    def shutdown(self) -> None:
        thread = self._prefetch_thread
        if thread is not None and thread.is_alive():
            thread.join(timeout=1.0)
        self._prefetch_thread = None
        with self._lock:
            self._prefetch_cache.clear()
            self._last_recall = None

    def get_tool_schemas(self) -> list[dict[str, Any]]:
        return [
            {
                "name": "kyb_search",
                "description": (
                    "Search the KYB knowledge base (hybrid lexical + semantic). "
                    "Scoped to the active Hermes profile unless shared mode is enabled."
                ),
                "parameters": {
                    "type": "object",
                    "properties": {
                        "query": {
                            "type": "string",
                            "description": "English search query.",
                        },
                        "limit": {
                            "type": "integer",
                            "description": "Maximum number of hits (1-20, default 5).",
                            "default": 5,
                        },
                        "tag": {
                            "type": "string",
                            "description": "Optional additional tag filter.",
                        },
                    },
                    "required": ["query"],
                },
            },
            {
                "name": "kyb_get",
                "description": "Fetch a single KYB knowledge entry by key.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "key": {
                            "type": "string",
                            "description": "Entry key or slug.",
                        },
                    },
                    "required": ["key"],
                },
            },
            {
                "name": "kyb_remember",
                "description": (
                    "Save or update a durable fact, note, or decision in KYB (English text). "
                    "Reusing an existing key appends a new git-backed version."
                ),
                "parameters": {
                    "type": "object",
                    "properties": {
                        "key": {
                            "type": "string",
                            "description": "Short lowercase slug identifying this fact (e.g. 'db-port').",
                        },
                        "title": {
                            "type": "string",
                            "description": "Concise English title.",
                        },
                        "body": {
                            "type": "string",
                            "description": "Verified fact or note body in English.",
                        },
                        "tags": {
                            "type": "array",
                            "items": {"type": "string"},
                            "description": "Optional tags to attach.",
                        },
                    },
                    "required": ["key", "title", "body"],
                },
            },
        ]

    def handle_tool_call(self, tool_name: str, args: dict[str, Any], **kwargs: Any) -> str:
        if not self._client:
            return json.dumps({"ok": False, "error": "KYB provider is not initialized"})

        try:
            if tool_name == "kyb_search":
                return self._handle_search(args)
            if tool_name == "kyb_get":
                return self._handle_get(args)
            if tool_name == "kyb_remember":
                return self._handle_remember(args)
            return json.dumps({"ok": False, "error": f"Unknown tool: {tool_name}"})
        except KybError as exc:
            return json.dumps({"ok": False, "error": str(exc)})

    def _handle_search(self, args: dict[str, Any]) -> str:
        assert self._client is not None
        query = str(args.get("query") or "").strip()
        if not query:
            return json.dumps({"ok": False, "error": "query is required"})
        try:
            limit = max(1, min(20, int(args.get("limit", 5))))
        except (TypeError, ValueError):
            limit = 5
        extra_tag = str(args.get("tag") or "").strip()
        resp = self._client.search(query, limit=limit, tags=self._query_tags(extra_tag))
        hits = []
        for h in resp.get("hits") or []:
            if isinstance(h, dict):
                hits.append(
                    {
                        "key": h.get("key"),
                        "title": h.get("title"),
                        "body": h.get("body"),
                        "tags": h.get("tags", []),
                        "sha": h.get("sha"),
                    }
                )
        return json.dumps({"ok": True, "count": len(hits), "hits": hits})

    def _handle_get(self, args: dict[str, Any]) -> str:
        assert self._client is not None
        raw_key = str(args.get("key") or "").strip()
        if not raw_key:
            return json.dumps({"ok": False, "error": "key is required"})
        key = self._scoped_key(raw_key)
        try:
            resp = self._client.get_entry(key)
        except KybError as exc:
            if exc.status == 404:
                return json.dumps({"ok": False, "error": "entry not found"})
            raise
        entry = resp.get("entry") if isinstance(resp.get("entry"), dict) else resp
        if not self._entry_in_scope(entry):
            return json.dumps({"ok": False, "error": "entry not found"})
        return json.dumps({"ok": True, "entry": entry})

    def _handle_remember(self, args: dict[str, Any]) -> str:
        assert self._client is not None
        raw_key = str(args.get("key") or "").strip()
        title = str(args.get("title") or "").strip()
        body = str(args.get("body") or "").strip()
        if not raw_key or not title or not body:
            return json.dumps({"ok": False, "error": "key, title, and body are required"})
        key = self._scoped_key(raw_key)
        if not key:
            return json.dumps({"ok": False, "error": "key must contain alphanumeric characters"})

        raw_tags = args.get("tags")
        tags: list[str] = ["hermes"]
        if self._scope_tag:
            tags.append(self._scope_tag)
        if isinstance(raw_tags, list):
            for item in raw_tags:
                cleaned = str(item).strip()
                if cleaned and cleaned not in tags:
                    tags.append(cleaned)

        resp = self._client.upsert_entry(key=key, title=title, body=body, tags=tags)
        return json.dumps(
            {
                "ok": True,
                "key": resp.get("key", key),
                "sha": resp.get("sha"),
                "scope_tag": self._scope_tag or None,
            }
        )

    def get_config_schema(self) -> list[dict[str, Any]]:
        return [
            {
                "key": "url",
                "description": "KYB server base URL (http:// or https://)",
                "default": DEFAULT_KYB_URL,
                "required": True,
            },
            {
                "key": "token",
                "description": "Optional KYB Bearer token (needed when KYB_AUTH=required)",
                "secret": True,
                "required": False,
                "env_var": "KYB_TOKEN",
            },
            {
                "key": "shared",
                "description": "Share one KYB store across Hermes profiles instead of isolating each profile",
                "type": "boolean",
                "default": False,
                "required": False,
            },
        ]

    def save_config(self, values: dict[str, Any], hermes_home: str) -> None:
        save_config_values(values, hermes_home)


def register(ctx: Any) -> None:
    """Register the KYB memory provider with Hermes Agent."""
    ctx.register_memory_provider(KybMemoryProvider())
