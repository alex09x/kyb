#!/usr/bin/env python3
# KYB (Know Your Business) — offline export of a KYB JSONL snapshot to a new Obsidian vault
# Copyright (c) 2026 Alexander Panasenko
#
# Contact: alex@prod.codes
# Author: https://prod.codes/about/
# Project: https://github.com/alex09x/kyb
# SPDX-License-Identifier: MIT
"""Convert the file written by `kyb export --out FILE` into a brand-new Obsidian vault.

Offline and read-only toward the source: Python standard library only, no network,
no vault discovery, no sync back. The target folder must not exist; it is built
in a hidden staging folder next to it and renamed into place only when complete.
The vault is a copy for reading. It is not a privacy boundary: review it first.
"""
import argparse
import json
import os
import re
import shutil
import sys
import tempfile
from collections import Counter

KINDS = ("knowledge", "incident", "task")
STATES = ("active", "archived", "retracted")
PRIVATE_TAGS = {"private", "secret", "secrets", "credential", "credentials", "confidential"}
RETIRED_TAGS = {"retired", "retracted", "deprecated", "lesson-retired", "withdrawn", "superseded"}
RETIRED_TITLE_PREFIXES = ("[withdrawn]", "[merged into ", "[superseded]")
SECRET_RES = [re.compile(p, re.I) for p in (
    r"-----BEGIN [A-Z ]*PRIVATE KEY-----", r"\bAKIA[0-9A-Z]{16}\b", r"\bgh[pousr]_[A-Za-z0-9]{30,}",
    r"\bsk-[A-Za-z0-9_-]{20,}", r"\bxox[abprs]-[A-Za-z0-9-]{10,}",
    r"\b(?:password|passwd|secret|api[_-]?key|token)\s*[:=]\s*['\"]?[^\s'\"]{8,}",
)]
EXEC_LANGS = {"dataview", "dataviewjs", "js", "javascript", "query", "button", "tasks", "templater",
              "meta-bind", "meta-bind-js-view", "jsengine", "ts", "typescript"}
ENTRY_KEYS = {"key": str, "title": str, "kind": str, "state": str, "body": str, "tags": list, "refs": list}


class ExportError(Exception):
    pass


def valid_key(k):
    return (isinstance(k, str) and 0 < len(k) <= 100 and not k.startswith("-") and not k.endswith("-")
            and all(c in "abcdefghijklmnopqrstuvwxyz0123456789-" for c in k))


def read_snapshot(path):
    """Parse and validate the JSONL file; returns (entries, header)."""
    if not os.path.isfile(path):
        raise ExportError(f"input is not a regular file: {path}")
    try:
        with open(path, encoding="utf-8") as f:
            text = f.read()
    except (OSError, UnicodeDecodeError) as e:
        raise ExportError(f"cannot read input: {e}")
    entries, header, end, seen = [], None, None, set()
    for n, line in enumerate(text.split("\n"), 1):
        if n == text.count("\n") + 1 and line == "":
            break
        try:
            row = json.loads(line)
        except json.JSONDecodeError as e:
            raise ExportError(f"line {n}: not valid JSON ({e.msg})")
        if not isinstance(row, dict):
            raise ExportError(f"line {n}: not a JSON object")
        t = row.get("type")
        if t == "snapshot" and header is None and not entries:
            header = row
        elif t == "end" and end is None:
            end = row
        elif t == "entry" and end is None:
            check_entry(row, n)
            if row["key"] in seen:
                raise ExportError(f"line {n}: duplicate key '{row['key']}'")
            seen.add(row["key"])
            entries.append(row)
        else:
            raise ExportError(f"line {n}: unexpected row type {t!r}")
    if not entries:
        raise ExportError("input has no entries")
    if end is not None and end.get("complete") is not True:
        raise ExportError("input says its export is not complete")
    if header is not None and header.get("total") != len(entries):
        raise ExportError(f"input announces {header.get('total')} entries, found {len(entries)}")
    return entries, header


def check_entry(row, n):
    for name, typ in ENTRY_KEYS.items():
        if not isinstance(row.get(name), typ):
            raise ExportError(f"line {n}: field '{name}' is missing or not a {typ.__name__}")
    if not valid_key(row["key"]):
        raise ExportError(f"line {n}: unsafe or invalid key {row['key'][:40]!r}")
    if not row["title"].strip():
        raise ExportError(f"line {n}: empty title")
    if row["kind"] not in KINDS or row["state"] not in STATES:
        raise ExportError(f"line {n}: unknown kind or state")
    if not all(isinstance(x, str) for x in row["tags"] + row["refs"]):
        raise ExportError(f"line {n}: tags and refs must be strings")


def skip_reason(e, include_archived):
    """Why an entry stays out of the vault, or None."""
    if e["state"] == "retracted":
        return "retracted"
    if e["state"] == "archived" and not include_archived:
        return "archived"
    tags = {t.strip().lower() for t in e["tags"]}
    if tags & PRIVATE_TAGS:
        return "private-tag"
    if tags & RETIRED_TAGS or str(e.get("status") or "").lower() == "retired":
        return "retired"
    title_lc = e["title"].strip().lower()
    if any(title_lc.startswith(p) for p in RETIRED_TITLE_PREFIXES):
        return "retired"
    if any(r.search(e["title"] + "\n" + e["body"]) for r in SECRET_RES):
        return "looks-like-credential"
    return None


def yq(s):
    """A YAML double-quoted scalar (JSON strings are valid YAML)."""
    out = json.dumps(str(s), ensure_ascii=False)
    for ch, esc in (("\u2028", "\\u2028"), ("\u2029", "\\u2029"), ("\x85", "\\u0085"), ("\x7f", "\\u007f")):
        out = out.replace(ch, esc)
    return out


def obsidian_tag(t):
    t = re.sub(r"[^a-z0-9_/-]+", "-", t.strip().lower()).strip("-/")
    t = re.sub(r"/{2,}", "/", t)
    if not t:
        return None
    return "t-" + t if t.replace("/", "").isdigit() else t


def inline(s):
    s = re.sub(r"\s+", " ", str(s)).strip()
    return s.replace("<", "&lt;").replace("[[", "\\[\\[").replace("]]", "\\]\\]")


def neutralize(body, stems):
    """Make the body inert: no embeds, no remote images, no executable blocks, no raw HTML."""
    out, fence = [], None
    for line in body.replace("\r\n", "\n").replace("\r", "\n").split("\n"):
        m = re.match(r"^(\s*)(`{3,}|~{3,})\s*([\w-]*)", line)
        if m and fence is None:
            fence = m.group(2)[0]
            if m.group(3).lower() in EXEC_LANGS:
                line = f"{m.group(1)}{m.group(2)}text"
        elif m and fence == m.group(2)[0] and not m.group(3):
            fence = None
        out.append(line)
    text = "\n".join(out)
    text = re.sub(r"!\[\[", "[[", text)                              # note/file embeds
    text = re.sub(r"!\[([^\]]*)\]\(([^)]*)\)", r"[\1](<\2>)", text)    # images: link, never fetched
    text = re.sub(r"<(?=[A-Za-z/!?%])", "&lt;", text)                # raw HTML, templater tags
    text = re.sub(r"`(\$?=)", r"` \1", text)                          # inline dataview(js)

    def link(m):
        target = m.group(1).split("|")[0].split("#")[0].strip()
        return m.group(0) if target in stems else "\\[\\[" + m.group(1) + "\\]\\]"
    return re.sub(r"\[\[([^\[\]\n]*)\]\]", link, text)


def link_list(label, values, stems):
    if not values:
        return []
    parts = [f"[[{v}]]" if v in stems else f"`{inline(v)}`" for v in values]
    return [f"- **{label}**: " + ", ".join(parts)]


def render_note(e, stems, snapshot):
    tags = [t for t in (obsidian_tag(x) for x in e["tags"]) if t]
    ver = (e.get("version") or {}).get("sha") if isinstance(e.get("version"), dict) else None
    fm = ["---", f"key: {yq(e['key'])}", f"title: {yq(e['title'])}", f"kind: {yq(e['kind'])}",
          "tags:"] + [f"  - {yq(t)}" for t in dict.fromkeys(["kyb", "kyb/" + e["kind"], *tags])]
    fm +=[f"source_snapshot: {yq(snapshot)}", f"version: {yq(ver) if ver else 'null'}",
           f"updated_at: {yq(e['updated_at']) if e.get('updated_at') else 'null'}",
           "kyb_tags:"] + ([f"  - {yq(t)}" for t in e["tags"]] or []) + ["---"]
    if not e["tags"]:
        fm[-2] = "kyb_tags: []"
    lines = fm + ["", f"# {inline(e['title'])}", ""]
    meta = []
    for f in ("event_date", "service", "severity", "status", "priority", "assignee", "resolution"):
        if e.get(f):
            meta.append(f"- **{f}**: {inline(e[f])}")
    meta += link_list("refs", e["refs"], stems)
    meta += link_list("knowledge", e.get("knowledge") or [], stems)
    meta += link_list("enforced by", e.get("enforced_by") or [], stems)
    meta += link_list("parent task", [e["parent_task"]] if e.get("parent_task") else [], stems)
    if meta:
        lines += meta + [""]
    lines += [neutralize(e["body"], stems).rstrip(), "", "---",
              "*Read-only copy exported from KYB. Edits here do not go back; refresh by exporting to a new folder.*", ""]
    return "\n".join(lines)


def render_index(kept, skipped, snapshot, total):
    lines = ["---", 'title: "KYB export index"', 'tags:', '  - "kyb"', f"source_snapshot: {yq(snapshot)}", "---", "",
             "# KYB export index", "",
             f"- Source snapshot: `{inline(snapshot)}`", f"- Notes: {len(kept)} of {total} entries in the snapshot",
             f"- Left out: {sum(skipped.values())} ({', '.join(f'{k}: {v}' for k, v in sorted(skipped.items())) or 'none'})",
             "", "> This vault is a copy, not a privacy boundary. Review it before you share, sync or publish it.", ""]
    for kind in KINDS:
        group = [e for e in kept if e["kind"] == kind]
        if group:
            lines += [f"## {kind.capitalize()} ({len(group)})", ""]
            lines += [f"- [[{e['key']}]] — {inline(e['title'])}" for e in group] + [""]
    return "\n".join(lines)


def check_target(out, source):
    if os.path.lexists(out):
        raise ExportError(f"target already exists, refusing to overwrite or merge: {out}")
    parent = os.path.dirname(os.path.abspath(out))
    if not os.path.isdir(parent):
        raise ExportError(f"parent folder does not exist: {parent}")
    src, dst = os.path.realpath(source), os.path.join(os.path.realpath(parent), os.path.basename(out))
    if os.path.basename(out) in ("", ".", ".."):
        raise ExportError("unsafe target name")
    if src == dst or src.startswith(dst + os.sep):
        raise ExportError("target would contain the source snapshot")


def export(source, out, snapshot_label=None, include_archived=False):
    entries, header = read_snapshot(source)
    snapshot = (header or {}).get("snapshot") or snapshot_label or "unspecified"
    check_target(out, source)
    kept, skipped = [], Counter()
    for e in entries:
        why = skip_reason(e, include_archived)
        if why:
            skipped[why] += 1
        else:
            kept.append(e)
    stems = {e["key"] for e in kept}
    parent = os.path.dirname(os.path.abspath(out))
    stage = tempfile.mkdtemp(prefix=".kyb-export-", dir=parent)
    try:
        os.mkdir(os.path.join(stage, "entries"))
        mapping = {}
        for e in kept:
            rel = f"entries/{e['key']}.md"
            mapping[e["key"]] = rel
            with open(os.path.join(stage, rel), "w", encoding="utf-8", newline="\n") as f:
                f.write(render_note(e, stems, snapshot))
        with open(os.path.join(stage, "index.md"), "w", encoding="utf-8", newline="\n") as f:
            f.write(render_index(kept, skipped, snapshot, len(entries)))
        manifest = {
            "source_snapshot": snapshot,
            "completeness_verified": header is not None,
            "exported": mapping,
            "left_out": dict(sorted(skipped.items())),
            "note": "Copy for reading, not a privacy boundary. Review before sharing.",
        }
        with open(os.path.join(stage, "export-manifest.json"), "w", encoding="utf-8") as f:
            json.dump(manifest, f, indent=2, ensure_ascii=False)
            f.write("\n")
        if os.path.lexists(out):
            raise ExportError(f"target appeared meanwhile, refusing: {out}")
        os.rename(stage, out)
    except BaseException:
        shutil.rmtree(stage, ignore_errors=True)
        raise
    return {"vault": out, "source_snapshot": snapshot, "notes": len(kept), "left_out": dict(skipped)}


def main(argv=None):
    ap = argparse.ArgumentParser(description="Export a KYB JSONL snapshot to a new Obsidian vault folder.")
    ap.add_argument("snapshot_file", help="file written by `kyb export --out FILE`")
    ap.add_argument("vault_dir", help="new folder to create; must not exist")
    ap.add_argument("--snapshot", help="snapshot sha to record when the file has no header line")
    ap.add_argument("--include-archived", action="store_true", help="also export archived incidents and tasks")
    a = ap.parse_args(argv)
    try:
        print(json.dumps(export(a.snapshot_file, a.vault_dir, a.snapshot, a.include_archived), indent=2))
    except ExportError as e:
        print(f"export_obsidian: {e}", file=sys.stderr)
        return 2
    return 0


if __name__ == "__main__":
    sys.exit(main())
