#!/usr/bin/env bash
# Search quality, measured instead of guessed.
#
#   scripts/eval-search.sh
#       The committed evaluation: eval/search/base.jsonl (70 notes of an invented
#       company) and eval/search/questions.tsv (85 questions with the keys that
#       answer them). Prints top-1 and recall@5 for lexical, vector and fused
#       search, then the fusion sweep the shipped constants were chosen from.
#       Needs the embedding model: KYB_MODEL=<dir with model.onnx and
#       tokenizer.json>, ./model by default.
#
#   scripts/eval-search.sh --server ADDR QUESTIONS.tsv
#       The same scores for your own base: questions in the same TSV format
#       (kind<TAB>question<TAB>key[,key...]), asked of a running server, lexical
#       against hybrid. Your numbers say nothing about the committed ones, and
#       the other way round. KYB_TOKEN is sent when the server asks for one.
set -euo pipefail

cd "$(dirname "$0")/.."

if [ "${1:-}" != "--server" ]; then
  export KYB_MODEL="${KYB_MODEL:-$PWD/model}"
  if [ ! -f "$KYB_MODEL/model.onnx" ]; then
    echo "eval-search: no model.onnx in $KYB_MODEL; set KYB_MODEL" >&2
    exit 2
  fi
  exec cargo test --release search_eval -- --nocapture
fi

ADDR="${2:?usage: scripts/eval-search.sh --server ADDR QUESTIONS.tsv}"
FILE="${3:?usage: scripts/eval-search.sh --server ADDR QUESTIONS.tsv}"
python3 -I - "$ADDR" "$FILE" <<'EOF'
import json, os, sys, urllib.parse, urllib.request

addr, path = sys.argv[1], sys.argv[2]
rows = [l.rstrip("\n").split("\t") for l in open(path, encoding="utf-8")
        if l.strip() and not l.startswith("#")]

token = os.environ.get("KYB_TOKEN", "")
headers = {"authorization": f"Bearer {token}"} if token else {}

def keys(q, extra):
    url = f"http://{addr}/search?q={urllib.parse.quote(q)}&limit=5{extra}"
    with urllib.request.urlopen(urllib.request.Request(url, headers=headers), timeout=15) as r:
        return [h["key"] for h in json.load(r)["hits"]]

for name, extra in (("lexical", "&semantic=false"), ("hybrid", "")):
    top1 = at5 = 0
    for kind, q, want in rows:
        want = {k.strip() for k in want.split(",")}
        got = keys(q, extra)
        top1 += bool(got) and got[0] in want
        at5 += any(k in want for k in got)
    print(f"{name:<8} top-1 {top1}/{len(rows)}   recall@5 {at5}/{len(rows)}   ({addr})")
EOF
