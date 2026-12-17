<!--
KYB (Know Your Business) — guide to the offline Obsidian export
Copyright (c) 2026 Alexander Panasenko
Contact: alex@prod.codes
Author: https://prod.codes/about/
Project: https://github.com/alex09x/kyb
SPDX-License-Identifier: MIT
-->

# Export KYB to an Obsidian vault

A first, offline way to read a KYB snapshot in Obsidian. A script turns the file written by `kyb export` into a new folder of Markdown notes. It is not a plugin and does not sync.

## Export

```sh
kyb export --out kyb-snapshot.jsonl            # complete, verified snapshot
python3 scripts/export_obsidian.py kyb-snapshot.jsonl ~/Documents/kyb-vault-2026-12-16
```

The CLI file has no header line, so pass `--snapshot <sha>` (the `snapshot` value `kyb export` prints) to record it in each note. Without it the notes say `unspecified`.

The target folder must not exist. The script never overwrites or merges into a folder, and it builds in a hidden staging folder first, so a failed run leaves nothing behind. It refuses input that is not valid JSON lines, has a missing field, an unsafe key, a duplicate key, or says it is incomplete. It only reads the snapshot file: no network, no server, no changes to the source.

Layout:

- `index.md` — separate index with links to every note, counts, and a reminder about review.
- `entries/<key>.md` — one note per entry. The stable KYB key is the file name, so `[[key]]` links work.
- `export-manifest.json` — key to file mapping and the keys left out, with reasons.

Each note has properties `key`, `title`, `kind`, `tags`, `source_snapshot`, `version`, `updated_at` and `kyb_tags` (the original tags). Keys named in `refs`, `knowledge`, `enforced_by` and `parent_task` become wiki links when that entry is in the vault.

## What is left out

By default only active entries are exported. Never exported: retracted entries, and entries tagged `private`, `secret`, `credential(s)`, `confidential`, `retired`, `retracted` or `deprecated`, and entries whose text looks like a credential (key blocks, tokens, `password=...`). Archived incidents and tasks come in only with `--include-archived`.

Generated notes carry no executable content: embeds (`![[...]]`) become plain links, images become links that are never fetched, raw HTML and template tags are escaped, and dataview, templater and similar code blocks are downgraded to plain text. Obsidian community plugins you have installed are your own responsibility.

## Review before you share

The vault is a copy for reading, not a privacy boundary. The filters above are a best effort and will miss things. Read the notes and the manifest before putting the folder in sync, backup, git or cloud storage, and do not share a vault with people who may not see the whole KYB base. Edits in Obsidian do not go back to KYB.

## Open the folder

In Obsidian choose "Open folder as vault" and pick the new folder, then open `index.md`.

## Refresh

Export again to a new folder name (for example with a new date), check it, open it, and delete the old one when you no longer need it. The script will not update a vault in place.

## Delete

Close the vault in Obsidian, then delete the folder. The vault holds only copies; the KYB base is untouched. Remove it from any sync or backup tool you added.

## Limitations

- No reverse sync, no incremental update, no plugin.
- Credential detection is heuristic.
- Wiki links come from entry fields and `[[...]]` in bodies that point at an exported key; others are shown as plain text.

## Tests

```sh
python3 -m unittest tests/test_export_obsidian.py
```
