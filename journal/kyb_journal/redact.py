# KYB (Know Your Business) — session journal prototype: secret redaction before anything is written
# Copyright (c) 2026 Alexander Panasenko
#
# Contact: alex@prod.codes
# Author: https://prod.codes/about/
# Project: https://github.com/alex09x/kyb
# SPDX-License-Identifier: MIT
"""Mask secrets in text before it reaches git. Git objects outlive refs, so redaction
must happen before the write, never after."""

from __future__ import annotations

import re

MASK = "[redacted]"

# (name, pattern); a group named "s" masks only that part
PATTERNS: list[tuple[str, re.Pattern[str]]] = [
    # key = "value": masked whole, spaces and punctuation included; runs first so a token at the
    # start of a quoted secret cannot leave the rest of it behind
    ("quoted_assignment", re.compile(
        r"(?i)\b(?:[a-z0-9_]*(?:password|passwd|secret|token|api[_-]?key|access[_-]?key|private[_-]?key|client[_-]?secret))"
        r"\s*[=:]\s*(?P<q>[\"'])(?!\[redacted\](?P=q))(?P<s>(?:\\.|(?!(?P=q))[^\\\n])+?)(?P=q)")),
    # an opening quote that never closes on its line: mask through the end of the line
    ("unterminated_quote", re.compile(
        r"(?im)\b(?:[a-z0-9_]*(?:password|passwd|secret|token|api[_-]?key|access[_-]?key|private[_-]?key|client[_-]?secret))"
        r"\s*[=:]\s*(?P<q>[\"'])(?!\[redacted\](?P=q))(?P<s>(?:\\.|(?!(?P=q))[^\\\n]|\\$)+)$")),
    ("private_key", re.compile(r"-----BEGIN [A-Z ]*PRIVATE KEY-----.*?-----END [A-Z ]*PRIVATE KEY-----", re.S)),
    ("github", re.compile(r"\b(?:gh[pousr]_[A-Za-z0-9]{30,}|github_pat_[A-Za-z0-9_]{40,})\b")),
    ("openai_anthropic", re.compile(r"\bsk-(?:ant-|proj-)?[A-Za-z0-9_\-]{20,}\b")),
    ("aws_key_id", re.compile(r"\b(?:AKIA|ASIA)[A-Z0-9]{16}\b")),
    ("slack", re.compile(r"\bxox[abprs]-[A-Za-z0-9\-]{10,}\b")),
    ("google_api", re.compile(r"\bAIza[0-9A-Za-z_\-]{35}\b")),
    ("jwt", re.compile(r"\beyJ[A-Za-z0-9_\-]{8,}\.[A-Za-z0-9_\-]{8,}\.[A-Za-z0-9_\-]{8,}\b")),
    ("bearer", re.compile(r"(?i)\bbearer\s+(?P<s>[A-Za-z0-9._~+/\-]{16,}=*)")),
    ("url_credentials", re.compile(r"(?i)\b[a-z][a-z0-9+.\-]*://[^\s/:@]+:(?P<s>[^\s/@]+)@")),
    # key = value without quotes (quoted values are handled above); a value that is exactly the
    # mask is skipped
    ("assignment", re.compile(
        r"(?i)\b(?:[a-z0-9_]*(?:password|passwd|secret|token|api[_-]?key|access[_-]?key|private[_-]?key|client[_-]?secret))"
        r"\s*[=:]\s*(?![\"']|\[redacted\](?:[\s,;]|$))(?P<s>[^\s\"'`,;]{6,})")),
]


def redact(text: str) -> tuple[str, int]:
    """Return (masked text, number of masked spans)."""
    count = 0
    for _, pat in PATTERNS:
        def repl(m: re.Match[str]) -> str:
            nonlocal count
            count += 1
            if "s" in pat.groupindex and m.group("s"):
                # replace the captured span only: the same text may also occur in the key
                a, b = m.start("s") - m.start(), m.end("s") - m.start()
                return m.group(0)[:a] + MASK + m.group(0)[b:]
            return MASK
        text = pat.sub(repl, text)
    return text, count


def redact_obj(obj):
    """Redact every string inside a JSON-like value; returns (value, count)."""
    if isinstance(obj, str):
        return redact(obj)
    if isinstance(obj, list):
        total, out = 0, []
        for x in obj:
            v, n = redact_obj(x)
            out.append(v)
            total += n
        return out, total
    if isinstance(obj, dict):
        total, out = 0, {}
        for k, x in obj.items():
            v, n = redact_obj(x)
            out[k] = v
            total += n
        return out, total
    return obj, 0
