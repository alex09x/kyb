# Lessons, decisions and feedback

Follow the [shared access rules](../SKILL.md#shared-mcp-tools). Skip writes with read-only access.

## Confident: lessons and decisions

Confident is what the owner wants from agents, kept where every agent sees it. It has two parts.

**Lessons — the main part.** When the owner corrects you, refuses, redirects, explains why, or
says how agents should work ("stop asking, just release after a green gate", "never deploy prod
unasked"), write it **right away**, here and **not in your provider's local memory**. Claude's
memory folder, Codex's, Gemini's and Qwen's notes are read by that one provider in that one folder;
nobody else ever sees them. Keep at most a pointer to the lesson's key there. **A plain "yes"
teaches nothing: record nothing for it.**

```bash
kyb confident learn --template               # the shape: lesson, the owner's words, why, how to apply
kyb confident learn --key lesson-no-prod-deploy-unasked \
  --title "Never deploy to production without the owner's OK" \
  --scope all < lesson.md                    # all | here (this repo's folder) | orders-api,billing
kyb confident lessons                        # the lessons for this project, as the brief lists them
kyb confident lessons --all                  # every lesson in the base
kyb confident lint                           # lessons no brief shows (a scope naming no project
                                             # anyone writes from) and retired ones still shown
kyb confident retire lesson-old --into lesson-new --why "..."     # a duplicate, folded in
kyb confident retire lesson-old --withdrawn-by <key> --why "..."  # a rule that no longer holds
```

Retiring keeps the lesson as a record: the title gets `[merged into X]` or `[withdrawn]`, a
note goes on top of the original text, and `lesson-retired` replaces `lesson` and its scope.
When you learn a lesson close to a retired one, the answer names it under `retired_similar`
with why it was retired: read that before keeping both.

**Notes already in your local memory.** When you read your provider's memory (Claude:
`~/.claude/projects/<project>/memory/`) and it holds the owner's preferences, rules, corrections
or lessons other agents would need, check each against KYB (`kyb confident lessons --all`,
`kyb query "..."`). Missing, or thinner here → write it as a lesson (a fact about our systems as
a knowledge entry instead), then leave a pointer to the key in the local note. Never copy
secrets or personal matters that are not about how agents work.

A lesson is an ordinary knowledge entry: key `lesson-<slug>`, tag `lesson` plus its scope tags
(`--tags` adds topic tags). The **title is the lesson itself in one line** - it is what the brief
shows every session. English like every entry: translate the owner's words, keep their meaning,
and put the date they were said in the body. To change a lesson, write the same key again; to
drop one, `kyb rm` it with the reason. Over MCP: `kyb_add` with that key and those tags.

A lesson that only exists as text in the brief is advice: an agent can skip it, and nothing
stops it. When a hook or a check enforces a lesson, write that hook down as an entry (what it
blocks, where it is installed, a ref to its source) and name it: `--enforced-by
hook-no-web-merge` (MCP: `enforced_by`). Brief marks those lessons `[enforced: ...]` and counts
the rest as advice; `kyb confident lint` reports a name that points at no entry. A rewrite that
leaves `--enforced-by` out keeps what the lesson already names; `--enforced-by ""` clears it.

**Before you ask the owner to decide anything — check.** A release, a deploy, a push, a
deletion, a public post, a design choice: `kyb confident check` shows the lessons about such a
step and the decisions recorded before. **If a lesson already answers your question, follow it
and report what you did instead of asking.**

```bash
kyb confident check "orders-api: release patch 0.3.29 vs minor 0.4.0 after a bug fix" --target orders-api \
  --question "Release 0.3.29? And roll it out to every machine?"
```

The **gist** is how a step finds what was said about it: **one English line, at most 15 words:
action, object, options**. Good: `orders-api: release patch 0.3.29 vs minor 0.4.0 after a bug fix`.
Bad: the whole question pasted.

**Decision records — optional.** For a question whose answer is worth keeping in full (a hard
trade-off, a choice others will face again), open a record when you ask and close it with the
answer. A routine yes/no needs no record. **Every field is in English**, the owner's words
translated faithfully and short; the server refuses Cyrillic or any other non-Latin script and
names the word it found.

```bash
kyb confident ask --gist "orders-api: release patch 0.3.29 vs minor 0.4.0 after a bug fix" --target orders-api \
  --options "0.3.29|0.4.0" --proposed 0.3.29 --tradeoff "a minor signals features that are not there" \
  --checked "tests and CI green" --unchecked "not tried on the arm build node"
kyb confident decided conf-20261108-orders-api-release-patch-0-3-29-vs-minor-0-4-0-a1b2 \
  --by owner --verdict choose_option --chosen 0.4.0 --quote "a minor, we changed the CLI" --ref orders-api@v0.4.0
kyb confident outcome <id> --result reverted --ref "PR #61" --why "broke the x86 build"
kyb confident open                       # records still waiting for an answer (stale after 48 h)
```

Verdicts: `approve_plain`, `approve_with_additions` (yes, and also…), `choose_option` (he picked
one, possibly one you did not list), `defer`, `correction` (the plan or premise was wrong),
`reject`, `confused` (he did not understand the question), `counter_question` (he asked for facts
first), `redirect` (he answered about something else).

How to read a check:

- **Lessons** are standing guidance from the owner related to the step. They bind you: when one
  answers the question, do not ask it.
- **Precedents** are earlier decisions from other sessions, best match first, with the owner's
  words and the outcome. They are **evidence for you to judge, never permission**: decide whether
  the earlier answer really applies, and say so when you ask ("last time you chose the patch").
- **Hazards** are earlier decisions on the same target that were corrected, rejected, reverted,
  dropped or never answered. Come with evidence, or do not ask the same thing the same way again.
- **Lint** flags a question that bundles several decisions, and facts you list as unchecked:
  check what you can yourself before you ask.

Only the main agent records — never a sub-agent or a background worker. When a decision's answer
teaches something general, write the lesson too: the record is one case, the lesson is what every
agent reads. No secrets in any field;
quote the owner briefly, in English, and leave out swearing.

## Proposing a lesson and recording feedback

Use a draft for a proposed lesson supported by evidence. A draft does not become
standing guidance until promoted. Record an owner's direct instruction as a lesson
using the lesson workflow in this guide. Keep drafts, observations about a revision and personal
session history separate.

```bash
kyb draft list --workspace example --status draft --json
kyb draft get retry-policy --workspace example --json
kyb feedback list --workspace example --source-key retry-policy --current-only --json
```

For writes, pass JSON on stdin. Substitute real keys, references, workspace and
revision IDs. Never invent an approval or a check result.

- `kyb draft create` takes `key`, `workspace`, `title`, `body`, a nonempty array of
  `evidence_refs` and `proposed_by`. Tags are optional. Omit `base_sha` to create.
  To edit a draft, submit the full proposal with the current draft SHA as `base_sha`.
  On a conflict, reread and reconcile the proposal. List statuses are `draft`,
  `promoted`, `rejected` and `all`.
- `kyb draft promote KEY` requires admin access and explicit owner approval. Send
  `workspace`, `base_sha`, `confirm_owner_promotion: true` and `approved_by`. You may
  supply `lesson_key`. To reject, `kyb draft reject KEY` takes `workspace`, `base_sha`,
  `reason` and `rejected_by`.
- `kyb feedback add` requires `workspace`, `source_key`, the corresponding `source_sha`
  and an `outcome` of `helpful`, `unhelpful` or `misleading`. Add an optional `note`
  or `run_ref` explaining what happened. This feedback describes that revision.
- The corresponding endpoints are `/lessons/drafts`, `/lessons/drafts/{key}`,
  `/lessons/drafts/{key}/promote`, `/lessons/drafts/{key}/reject` and `/context/feedback`.
  These writes accept an optional `idempotency_key` of 1–128 ASCII letters, digits,
  dots, underscores, colons or hyphens. Reuse it only for retries of the same request
  in that workspace. Check `kyb health` for `lesson_drafts` and `context_feedback`.
