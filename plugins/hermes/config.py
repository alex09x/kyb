# KYB (Know Your Business) — git-backed knowledge base and incident tracker for AI agent fleets
# Copyright (c) 2026 Alexander Panasenko
#
# Contact: alex@prod.codes
# Author: https://prod.codes/about/
# Project: https://github.com/alex09x/kyb
# SPDX-License-Identifier: MIT

"""Profile-scoped configuration and secret resolution for the KYB Hermes plugin."""

from __future__ import annotations

import hashlib
import json
import os
import re
from dataclasses import dataclass
from pathlib import Path
from typing import Any
from urllib.parse import urlsplit

DEFAULT_KYB_URL = "http://127.0.0.1:9310"
DEFAULT_TIMEOUT_SECONDS = 3.0
DEFAULT_PREFETCH_LIMIT = 5
CONFIG_SUBDIR = "kyb"
CONFIG_FILENAME = "config.json"

_SLUG_RE = re.compile(r"[^a-z0-9]+")


@dataclass(frozen=True)
class KybConfig:
    """Resolved, immutable per-profile KYB plugin settings."""

    url: str = DEFAULT_KYB_URL
    shared: bool = False
    scope_tag: str = ""
    timeout_seconds: float = DEFAULT_TIMEOUT_SECONDS
    prefetch_limit: int = DEFAULT_PREFETCH_LIMIT
    prefetch_enabled: bool = True


def config_path(hermes_home: str | Path) -> Path:
    """Return the profile-scoped config file path under ``hermes_home``."""
    return Path(hermes_home) / CONFIG_SUBDIR / CONFIG_FILENAME


def profile_scope_tag(hermes_home: str | Path) -> str:
    """Derive a stable, profile-isolated KYB tag from the resolved ``hermes_home`` path."""
    real_home = os.path.realpath(str(hermes_home))
    digest = hashlib.sha256(real_home.encode("utf-8")).hexdigest()[:12]
    return f"hermes-profile-{digest}"


def validate_base_url(raw: str) -> str:
    """Validate and normalize a KYB HTTP(S) base URL."""
    url = str(raw or "").strip().rstrip("/")
    if not url:
        return ""
    parsed = urlsplit(url)
    if parsed.scheme not in ("http", "https") or not parsed.netloc:
        raise ValueError("KYB url must start with http:// or https:// and include a host")
    if parsed.username or parsed.password:
        raise ValueError("KYB url must not embed credentials; pass KYB_TOKEN via Hermes secrets")
    return url


def sanitize_key_slug(raw: str) -> str:
    """Normalize a user/model-supplied key into a safe KYB slug."""
    slug = _SLUG_RE.sub("-", str(raw or "").strip().lower()).strip("-")
    return slug[:96]


def _coerce_bool(value: Any, default: bool) -> bool:
    if isinstance(value, bool):
        return value
    if isinstance(value, str):
        lowered = value.strip().lower()
        if lowered in ("1", "true", "yes", "on"):
            return True
        if lowered in ("0", "false", "no", "off"):
            return False
    return default


def _coerce_float(value: Any, default: float, lo: float, hi: float) -> float:
    try:
        parsed = float(value)
    except (TypeError, ValueError):
        return default
    return max(lo, min(hi, parsed))


def _coerce_int(value: Any, default: int, lo: int, hi: int) -> int:
    try:
        parsed = int(value)
    except (TypeError, ValueError):
        return default
    return max(lo, min(hi, parsed))


def get_scoped_secret(name: str) -> str:
    """Read a secret through Hermes's scoped secret API (never from external files)."""
    try:
        from agent.secret_scope import get_secret

        value = get_secret(name)
        return str(value).strip() if value else ""
    except ImportError:
        return ""


def load_config(hermes_home: str | Path | None) -> KybConfig:
    """Load profile-scoped settings from ``<hermes_home>/kyb/config.json``."""
    raw: dict[str, Any] = {}
    if hermes_home:
        path = config_path(hermes_home)
        if path.is_file():
            try:
                loaded = json.loads(path.read_text(encoding="utf-8"))
                if isinstance(loaded, dict):
                    raw = loaded
            except (OSError, json.JSONDecodeError):
                raw = {}

    raw_url = raw.get("url") or get_scoped_secret("KYB_URL") or DEFAULT_KYB_URL
    url = validate_base_url(str(raw_url))
    shared = _coerce_bool(raw.get("shared"), False)
    scope_tag = sanitize_key_slug(str(raw.get("scope_tag") or ""))
    timeout = _coerce_float(raw.get("timeout_seconds"), DEFAULT_TIMEOUT_SECONDS, 0.5, 30.0)
    prefetch_limit = _coerce_int(raw.get("prefetch_limit"), DEFAULT_PREFETCH_LIMIT, 1, 20)
    prefetch_enabled = _coerce_bool(raw.get("prefetch_enabled"), True)
    return KybConfig(
        url=url,
        shared=shared,
        scope_tag=scope_tag,
        timeout_seconds=timeout,
        prefetch_limit=prefetch_limit,
        prefetch_enabled=prefetch_enabled,
    )


def save_config_values(values: dict[str, Any], hermes_home: str | Path) -> Path:
    """Persist non-secret KYB settings under ``<hermes_home>/kyb/config.json``."""
    path = config_path(hermes_home)
    existing: dict[str, Any] = {}
    if path.is_file():
        try:
            loaded = json.loads(path.read_text(encoding="utf-8"))
            if isinstance(loaded, dict):
                existing = loaded
        except (OSError, json.JSONDecodeError):
            existing = {}

    merged = dict(existing)
    if "url" in values and values["url"] is not None:
        merged["url"] = validate_base_url(str(values["url"]))
    if "shared" in values and values["shared"] is not None:
        merged["shared"] = _coerce_bool(values["shared"], False)
    if "scope_tag" in values:
        merged["scope_tag"] = sanitize_key_slug(str(values["scope_tag"] or ""))
    if "timeout_seconds" in values and values["timeout_seconds"] is not None:
        merged["timeout_seconds"] = _coerce_float(values["timeout_seconds"], DEFAULT_TIMEOUT_SECONDS, 0.5, 30.0)
    if "prefetch_limit" in values and values["prefetch_limit"] is not None:
        merged["prefetch_limit"] = _coerce_int(values["prefetch_limit"], DEFAULT_PREFETCH_LIMIT, 1, 20)
    if "prefetch_enabled" in values and values["prefetch_enabled"] is not None:
        merged["prefetch_enabled"] = _coerce_bool(values["prefetch_enabled"], True)

    # Never persist secrets into the plain JSON config file.
    merged.pop("token", None)

    path.parent.mkdir(parents=True, exist_ok=True)
    tmp = path.with_suffix(".json.tmp")
    tmp.write_text(json.dumps(merged, indent=2, sort_keys=True) + "\n", encoding="utf-8")
    os.replace(tmp, path)
    return path
