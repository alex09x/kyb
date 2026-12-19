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

# a credential-like key name, bare (password=) or quoted as in JSON ("password":)
_KEY_NAME = (r"[a-z0-9_\-]*(?:password|passwd|secret|token|api[_-]?key|access[_-]?key|private[_-]?key|"
             r"client[_-]?secret|authorization|cookie)")
_KEY = r"(?i)(?<![a-z0-9_])[\"']?" + _KEY_NAME + r"[\"']?\s*[=:]\s*"
SENSITIVE_KEY = re.compile(r"(?i)^" + _KEY_NAME + r"s?$")

# (name, pattern); a group named "s" masks only that part
PATTERNS: list[tuple[str, re.Pattern[str]]] = [
    # a whole PEM block first: the line-based assignment patterns below would otherwise mask
    # only its first line and leave the key body behind
    ("private_key", re.compile(r"-----BEGIN [A-Z ]*PRIVATE KEY-----.*?-----END [A-Z ]*PRIVATE KEY-----", re.S)),
    # an HTTP Authorization header in text, any scheme (Basic credentials match no token shape)
    ("authorization_header", re.compile(r"(?i)\bauthorization[\"']?\s*[:=]\s*[\"']?(?:basic|bearer|token|digest|negotiate)\s+(?P<s>[^\s\"']+)")),
    # key = "value": masked whole, spaces and punctuation included; runs first so a token at the
    # start of a quoted secret cannot leave the rest of it behind
    ("quoted_assignment", re.compile(
        _KEY + r"(?P<q>[\"'])(?!\[redacted\](?P=q))(?P<s>(?:\\.|(?!(?P=q))[^\\\n])+?)(?P=q)")),
    # an opening quote that never closes on its line: mask through the end of the line
    ("unterminated_quote", re.compile(
        _KEY + r"(?P<q>[\"'])(?!\[redacted\](?P=q))(?P<s>(?:\\.|(?!(?P=q))[^\\\n]|\\$)+)$", re.M)),
    ("github", re.compile(r"\b(?:gh[pousr]_[A-Za-z0-9]{30,}|github_pat_[A-Za-z0-9_]{40,})\b")),
    ("openai_anthropic", re.compile(r"\bsk-(?:ant-|proj-)?[A-Za-z0-9_\-]{20,}\b")),
    ("aws_key_id", re.compile(r"\b(?:AKIA|ASIA)[A-Z0-9]{16}\b")),
    ("slack", re.compile(r"\bxox[abprs]-[A-Za-z0-9\-]{10,}\b")),
    ("google_api", re.compile(r"\bAIza[0-9A-Za-z_\-]{35}\b")),
    ("jwt", re.compile(r"\beyJ[A-Za-z0-9_\-]{8,}\.[A-Za-z0-9_\-]{8,}\.[A-Za-z0-9_\-]{8,}\b")),
    ("bearer", re.compile(r"(?i)\bbearer\s+(?P<s>[A-Za-z0-9._~+/\-]{16,}=*)")),
    ("url_credentials", re.compile(r"(?i)\b[a-z][a-z0-9+.\-]*://[^\s/:@]+:(?P<s>[^\s/@]+)@")),
    # key = value without quotes, any length; a value that is exactly the mask is skipped
    ("assignment", re.compile(
        _KEY + r"(?![\"']|\[redacted\](?:[\s,;]|$)|(?i:basic|bearer|token|digest|negotiate)\s)(?P<s>[^\s\"'`,;}\]]+)")),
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


def redact_obj(obj, key: str | None = None):
    """Redact every string inside a JSON-like value; a value under a credential-like key is
    masked whole whatever it looks like. Returns (value, count)."""
    if key is not None and SENSITIVE_KEY.match(key) and obj not in (None, "", [], {}) and not isinstance(obj, bool):
        return MASK, 1  # whatever its shape: a nested object or a list of tokens goes whole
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
            v, n = redact_obj(x, str(k))
            out[k] = v
            total += n
        return out, total
    return obj, 0
