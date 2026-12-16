# KYB (Know Your Business) — git-backed knowledge base and incident tracker for AI agent fleets
# Copyright (c) 2026 Alexander Panasenko
#
# Contact: alex@prod.codes
# Author: https://prod.codes/about/
# Project: https://github.com/alex09x/kyb
# SPDX-License-Identifier: MIT

"""Minimal Python stdlib HTTP client for KYB (Know Your Business)."""

from __future__ import annotations

import json
import urllib.error
import urllib.parse
import urllib.request
from typing import Any

MAX_RESPONSE_BYTES = 2 * 1024 * 1024


class KybError(RuntimeError):
    """Raised when a KYB HTTP request fails or returns a non-2xx status."""

    def __init__(self, message: str, *, status: int | None = None) -> None:
        super().__init__(message)
        self.status = status


class KybClient:
    """Direct HTTP client for a KYB server using only Python's standard library."""

    def __init__(
        self,
        base_url: str,
        *,
        token: str = "",
        timeout: float = 3.0,
        workspace: str = "hermes",
    ) -> None:
        self._base_url = base_url.rstrip("/")
        self._token = token
        self._timeout = timeout
        self._workspace = workspace

    def _headers(self, *, json_body: bool = False) -> dict[str, str]:
        headers = {
            "Accept": "application/json",
            "X-Kyb-Agent": "hermes",
            "X-Kyb-Workspace": self._workspace,
        }
        if json_body:
            headers["Content-Type"] = "application/json"
        if self._token:
            headers["Authorization"] = f"Bearer {self._token}"
        return headers

    def _request(self, method: str, path: str, payload: dict[str, Any] | None = None) -> dict[str, Any]:
        url = f"{self._base_url}{path}"
        data = json.dumps(payload).encode("utf-8") if payload is not None else None
        req = urllib.request.Request(
            url,
            data=data,
            headers=self._headers(json_body=payload is not None),
            method=method,
        )
        try:
            with urllib.request.urlopen(req, timeout=self._timeout) as resp:
                raw = resp.read(MAX_RESPONSE_BYTES)
        except urllib.error.HTTPError as exc:
            detail = _extract_error(exc)
            raise KybError(f"KYB HTTP {exc.code}: {detail}", status=exc.code) from exc
        except (urllib.error.URLError, TimeoutError, OSError) as exc:
            reason = getattr(exc, "reason", exc)
            raise KybError(f"KYB unreachable: {reason}") from exc

        if not raw:
            return {}
        try:
            parsed = json.loads(raw.decode("utf-8"))
        except (UnicodeDecodeError, json.JSONDecodeError) as exc:
            raise KybError("KYB returned invalid JSON") from exc
        if not isinstance(parsed, dict):
            raise KybError("KYB returned unexpected response shape")
        return parsed

    def healthz(self) -> dict[str, Any]:
        return self._request("GET", "/healthz")

    def search(
        self,
        query: str,
        *,
        limit: int = 5,
        tags: list[str] | None = None,
    ) -> dict[str, Any]:
        params: dict[str, str] = {
            "q": query,
            "limit": str(limit),
            "deadlines": "false",
        }
        clean_tags = [t.strip() for t in (tags or []) if t and t.strip()]
        if clean_tags:
            params["tag"] = ",".join(clean_tags)
        qs = urllib.parse.urlencode(params)
        return self._request("GET", f"/search?{qs}")

    def get_entry(self, key: str) -> dict[str, Any]:
        quoted = urllib.parse.quote(key, safe="")
        return self._request("GET", f"/knowledge/{quoted}")

    def upsert_entry(
        self,
        *,
        key: str,
        title: str,
        body: str,
        tags: list[str] | None = None,
        refs: list[str] | None = None,
    ) -> dict[str, Any]:
        payload: dict[str, Any] = {
            "key": key,
            "title": title,
            "body": body,
            "tags": tags or [],
            "refs": refs or [],
        }
        return self._request("POST", "/knowledge", payload)


def _extract_error(exc: urllib.error.HTTPError) -> str:
    try:
        raw = exc.read(4096)
        data = json.loads(raw.decode("utf-8", errors="replace"))
        if isinstance(data, dict) and data.get("error"):
            return str(data["error"])
    except Exception:
        pass
    finally:
        try:
            exc.close()
        except Exception:
            pass
    return exc.reason or "request failed"
