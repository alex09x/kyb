# KYB (Know Your Business) — session journal prototype: optional local embeddings (the KYB recipe)
# Copyright (c) 2026 Alexander Panasenko
#
# Contact: alex@prod.codes
# Author: https://prod.codes/about/
# Project: https://github.com/alex09x/kyb
# SPDX-License-Identifier: MIT
"""bge-base-en-v1.5 int8 ONNX, the same recipe as the KYB server (src/embed.rs): queries take the
BGE retrieval prefix, passages none, 512 tokens at most, CLS pooling, L2-normalized.

Optional: needs onnxruntime, tokenizers<1 (1.0 replaced the encode/truncation API) and numpy, and a model directory with model.onnx and
tokenizer.json in KYB_JOURNAL_MODEL (or ~/.local/share/kyb/model). Without them search is
lexical only. Vectors are computed at search time for events not embedded yet, never in a hook."""

from __future__ import annotations

import os
from pathlib import Path

QUERY_PREFIX = "Represent this sentence for searching relevant passages: "
MAX_TOKENS = 512


def model_dir() -> Path | None:
    for d in (os.environ.get("KYB_JOURNAL_MODEL"), str(Path.home() / ".local/share/kyb/model")):
        if d and (Path(d) / "model.onnx").is_file() and (Path(d) / "tokenizer.json").is_file():
            return Path(d)
    return None


class Embedder:
    def __init__(self, d: Path) -> None:
        import numpy as np
        import onnxruntime as ort
        from tokenizers import Tokenizer

        self.np = np
        self.tok = Tokenizer.from_file(str(d / "tokenizer.json"))
        self.tok.enable_truncation(MAX_TOKENS)
        self.tok.enable_padding()
        self.sess = ort.InferenceSession(str(d / "model.onnx"), providers=["CPUExecutionProvider"])
        self.inputs = {i.name for i in self.sess.get_inputs()}
        # which model and recipe made a stored vector: a change invalidates the cache
        st = (d / "model.onnx").stat()
        self.fingerprint = f"{(d / 'model.onnx').resolve()}|{st.st_size}|{int(st.st_mtime)}|cls|{MAX_TOKENS}|{QUERY_PREFIX}"

    def _embed(self, texts: list[str]):
        np = self.np
        out = []
        for i in range(0, len(texts), 32):
            enc = self.tok.encode_batch(texts[i:i + 32])
            ids = np.array([e.ids for e in enc], dtype=np.int64)
            mask = np.array([e.attention_mask for e in enc], dtype=np.int64)
            feed = {"input_ids": ids, "attention_mask": mask}
            if "token_type_ids" in self.inputs:
                feed["token_type_ids"] = np.zeros_like(ids)
            cls = self.sess.run(None, feed)[0][:, 0, :]
            out.append(cls / np.linalg.norm(cls, axis=1, keepdims=True))
        return np.vstack(out).astype(np.float32) if out else np.zeros((0, 768), np.float32)

    def passages(self, texts: list[str]):
        return self._embed(texts)

    def query(self, text: str):
        return self._embed([QUERY_PREFIX + text])[0]


_cached: Embedder | None = None
_tried = False


def get() -> Embedder | None:
    """The embedder, or None when the model or the packages are missing."""
    global _cached, _tried
    if not _tried:
        _tried = True
        d = model_dir()
        if d is not None:
            try:
                _cached = Embedder(d)
            except (ImportError, AttributeError):  # missing packages, or tokenizers >= 1.0
                _cached = None
    return _cached
