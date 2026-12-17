#!/usr/bin/env python3
# KYB (Know Your Business) — tests for the offline Obsidian export
# Copyright (c) 2026 Alexander Panasenko
#
# Contact: alex@prod.codes
# Author: https://prod.codes/about/
# Project: https://github.com/alex09x/kyb
# SPDX-License-Identifier: MIT
"""Synthetic fixtures only. Run: python3 -m unittest tests/test_export_obsidian.py"""
import json
import os
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent.parent / "scripts"))
import export_obsidian as ex  # noqa: E402


def entry(key, **kw):
    row = {"type": "entry", "key": key, "title": kw.pop("title", key.title()), "kind": "knowledge",
           "state": "active", "tags": [], "refs": [], "updated_at": "2026-01-01T00:00:00Z",
           "body": "plain body", "versions": 1, "version": {"sha": "v" + key, "committed_at": "x"}}
    row.update(kw)
    return row


class ExportTest(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.dir = Path(self.tmp.name)
        self.addCleanup(self.tmp.cleanup)

    def write(self, rows, name="snap.jsonl"):
        p = self.dir / name
        p.write_text("".join(json.dumps(r) + "\n" for r in rows), encoding="utf-8")
        return str(p)

    def run_export(self, rows, **kw):
        out = str(self.dir / "vault")
        return out, ex.export(self.write(rows), out, "abc123", **kw)

    def test_default_exports_only_active_clean_entries(self):
        rows = [entry("alpha", body="see [[bravo]] and [[missing]]"), entry("bravo", title='Say "hi": x'),
                entry("gone", state="retracted"), entry("inc-old", kind="incident", state="archived"),
                entry("hush", tags=["Private"]), entry("keys", body="password = hunter2hunter2"),
                entry("old", tags=["retired"]),
                entry("lesson-retired-x", tags=["lesson-retired"]),
                entry("withdrawn-x", title="[withdrawn] Old rule")]
        out, summary = self.run_export(rows)
        self.assertEqual(summary["notes"], 2)
        self.assertEqual(sorted(os.listdir(out)), ["entries", "export-manifest.json", "index.md"])
        self.assertEqual(sorted(os.listdir(out + "/entries")), ["alpha.md", "bravo.md"])
        alpha = Path(out, "entries/alpha.md").read_text()
        self.assertIn('key: "alpha"', alpha)
        self.assertIn('source_snapshot: "abc123"', alpha)
        self.assertIn('version: "valpha"', alpha)
        self.assertIn("[[bravo]]", alpha)
        self.assertIn("\\[\\[missing\\]\\]", alpha)
        self.assertIn('title: "Say \\"hi\\": x"', Path(out, "entries/bravo.md").read_text())
        index = Path(out, "index.md").read_text()
        self.assertIn("[[alpha]]", index)
        self.assertIn("not a privacy boundary", index)
        manifest = json.loads(Path(out, "export-manifest.json").read_text())
        self.assertEqual(manifest["completeness_verified"], False)
        self.assertEqual(manifest["left_out"]["retracted"], 1)
        self.assertEqual(manifest["left_out"]["private-tag"], 1)
        self.assertEqual(manifest["left_out"]["looks-like-credential"], 1)
        self.assertEqual(manifest["left_out"]["retired"], 3)
        all_text = "".join(p.read_text() for p in Path(out).rglob("*") if p.is_file())
        for secret_or_skipped in ("hunter2", "hush", "gone", "lesson-retired-x", "withdrawn-x"):
            self.assertNotIn(secret_or_skipped, all_text)

    def test_include_archived_never_brings_back_retracted(self):
        _, s = self.run_export([entry("a"), entry("task-x", kind="task", state="archived"),
                                entry("gone", state="retracted")], include_archived=True)
        self.assertEqual(s["notes"], 2)

    def test_body_is_made_inert(self):
        body = ("![[secret-note]]\n![pic](https://example.com/x.png)\n<script>alert(1)</script>\n"
                "<iframe src=x></iframe>\n```dataviewjs\ndv.view()\n```\n`$= dv.pages()` `= this.file`\n<% tp.x %>")
        out, _ = self.run_export([entry("a", body=body)])
        note = Path(out, "entries/a.md").read_text()
        for bad in ("![[", "![pic]", "<script", "<iframe", "```dataviewjs", "`$=", "`=", "<%"):
            self.assertNotIn(bad, note)
        self.assertIn("```text", note)

    def test_tags_and_frontmatter_escaping(self):
        out, _ = self.run_export([entry("a", tags=["Has Space", "123", "ok/sub", "!!"], title="a\nb: c")])
        note = Path(out, "entries/a.md").read_text()
        self.assertIn('  - "has-space"', note)
        self.assertIn('  - "t-123"', note)
        self.assertIn('  - "ok/sub"', note)
        self.assertIn('title: "a\\nb: c"', note)

    def test_refuses_bad_input(self):
        good = entry("a")
        cases = {
            "duplicate": [good, dict(good)],
            "unsafe key": [entry("../etc")],
            "upper key": [entry("Abc")],
            "bad state": [entry("a", state="weird")],
            "missing body": [{k: v for k, v in good.items() if k != "body"}],
            "empty": [],
            "other type": [good, {"type": "page"}],
            "incomplete": [good, {"type": "end", "complete": False}],
        }
        for name, rows in cases.items():
            with self.subTest(name):
                out = str(self.dir / f"v-{name.replace(' ', '')}")
                with self.assertRaises(ex.ExportError):
                    ex.export(self.write(rows), out)
                self.assertFalse(os.path.lexists(out))
        bad = self.dir / "bad.jsonl"
        bad.write_text('{"type": "entry"\n')
        with self.assertRaises(ex.ExportError):
            ex.export(str(bad), str(self.dir / "v2"))
        self.assertEqual([p for p in os.listdir(self.dir) if p.startswith(".kyb-export")], [])

    def test_header_total_must_match(self):
        rows = [{"type": "snapshot", "snapshot": "sha1", "total": 3}, entry("a")]
        with self.assertRaises(ex.ExportError):
            ex.export(self.write(rows), str(self.dir / "v"))
        rows[0]["total"] = 1
        out, s = self.run_export(rows)
        self.assertEqual(s["source_snapshot"], "sha1")
        manifest = json.loads(Path(out, "export-manifest.json").read_text())
        self.assertEqual(manifest["completeness_verified"], True)

    def test_never_overwrites_or_merges(self):
        src = self.write([entry("a")])
        existing = self.dir / "existing"
        existing.mkdir()
        (existing / "mine.md").write_text("keep")
        with self.assertRaises(ex.ExportError):
            ex.export(src, str(existing))
        self.assertEqual(os.listdir(existing), ["mine.md"])
        link = self.dir / "link"
        link.symlink_to(existing)
        with self.assertRaises(ex.ExportError):
            ex.export(src, str(link))
        with self.assertRaises(ex.ExportError):
            ex.export(src, str(self.dir / "no-parent" / "vault"))
        with self.assertRaises(ex.ExportError):
            ex.export(src, str(self.dir))  # would contain the source

    def test_source_is_untouched_and_cli_exit_codes(self):
        src = self.write([entry("a")])
        before = Path(src).read_bytes()
        self.assertEqual(ex.main([src, str(self.dir / "v"), "--snapshot", "s"]), 0)
        self.assertEqual(ex.main([src, str(self.dir / "v")]), 2)
        self.assertEqual(Path(src).read_bytes(), before)


if __name__ == "__main__":
    unittest.main()
