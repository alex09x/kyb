// KYB (Know Your Business) — per-project OpenCode journal
// Copyright (c) 2026 Alexander Panasenko
// Contact: alex@prod.codes
// Author: https://prod.codes/about/
// Project: https://github.com/alex09x/kyb
// SPDX-License-Identifier: MIT

import { spawn } from "node:child_process";
import { randomUUID } from "node:crypto";

// Global and project extensions may receive the same event object. Share its
// ID, never the text. Two submissions with identical text remain distinct.
function dispatchID(event) {
    const slot = Symbol.for("kyb.journal.event.ids");
    const ids = globalThis[slot] ??= new WeakMap();
    if (!ids.has(event)) ids.set(event, randomUUID());
    return ids.get(event);
}

const executable = "__KYB_EXECUTABLE__";

async function record(cwd, session_id, event, fields) {
    if (!cwd || !session_id) return;
    try {
        const data = JSON.stringify({ session_id, cwd, ...fields });
        await new Promise(resolve => {
            const child = spawn(executable, ["journal", "hook", "opencode", event], {
                cwd, stdio: ["pipe", "ignore", "ignore"], detached: true
            });
            // the agent waits at most four seconds; the recorder is never killed, so an event
            // on its way to git (a busy index) still arrives
            const timer = setTimeout(() => { child.unref(); resolve(); }, 4000);
            timer.unref?.();
            child.once("close", () => clearTimeout(timer));
            child.once("error", resolve);
            child.once("close", resolve);
            child.stdin.on("error", () => {});
            child.stdin.end(data);
        });
    } catch {
        // A journal failure must not block the agent.
    }
}

function normalize(input) {
    if (!input || typeof input !== "object") return input ?? {};
    const { filePath, oldString, newString, patchText, edits, ...rest } = input;
    if (typeof filePath === "string") rest.file_path = filePath;
    if (typeof oldString === "string") rest.old_string = oldString;
    if (typeof newString === "string") rest.new_string = newString;
    if (typeof patchText === "string") rest.patch = patchText;
    if (Array.isArray(edits)) rest.edits = edits.map(normalize);
    return rest;
}

// Events of one session reach the recorder one at a time, in order.
function queue(directory) {
    const pending = new Map();
    return function append(id, event, fields) {
        const next = (pending.get(id) ?? Promise.resolve()).then(() => record(directory, id, event, fields));
        pending.set(id, next);
        return next.finally(() => {
            if (pending.get(id) === next) pending.delete(id);
        });
    };
}

function text(content) {
    if (typeof content === "string") return content;
    if (!Array.isArray(content)) return "";
    return content.filter(c => c?.type === "text" && typeof c.text === "string").map(c => c.text).join("\n");
}

// OpenCode 2: the prompt and tool calls come from hooks, the reply from the text of the
// last assistant message that had any, recorded once the execution succeeds. A turn opens
// and closes only on events of the one ordered stream, so a prompt that arrives before the
// previous execution's success has been read cannot be mixed into that execution.
async function setup(context) {
    const directory = context.location?.directory;
    const append = queue(directory);
    const turns = new Map();
    const writes = new Set();
    const registrations = await Promise.all([
        context.session.hook("prompt", async ({ sessionID, prompt }) => {
            const said = typeof prompt?.text === "string" ? prompt.text : "";
            if (said.trim()) await append(sessionID, "UserPromptSubmit", { prompt: said, event_id: prompt.id ?? dispatchID(prompt) });
        }),
        context.tool.hook("execute.after", async call => {
            const failed = call.status === "error";
            const result = call.result ?? {};
            await append(call.sessionID, "PostToolUse", {
                tool_name: call.tool, tool_use_id: call.id, tool_input: normalize(call.input),
                tool_response: failed ? String(call.error?.message ?? "") :
                    text(result.content) || (typeof result.output === "string" ? result.output : ""),
                is_error: failed
            });
        })
    ]);
    const events = context.event.subscribe({ types: [
        "session.execution.started", "session.text.ended", "session.execution.succeeded",
        "session.execution.failed", "session.execution.interrupted", "session.deleted"
    ] })[Symbol.asyncIterator]();
    (async () => {
        for (;;) {
            const { value: event, done } = await events.next();
            if (done) return;
            const data = event?.data ?? {};
            // a prompt steered into a running execution joins it: no new start arrives
            if (event.type === "session.execution.started") {
                turns.set(data.sessionID, { assistant: null, parts: new Map() });
                continue;
            }
            const turn = turns.get(data.sessionID);
            if (!turn) continue;
            if (event.type === "session.text.ended") {
                if (data.assistantMessageID !== turn.assistant) {
                    turn.assistant = data.assistantMessageID;
                    turn.parts = new Map();
                }
                if (typeof data.text === "string") turn.parts.set(data.ordinal ?? turn.parts.size, data.text);
                continue;
            }
            turns.delete(data.sessionID);
            if (event.type !== "session.execution.succeeded") continue;
            const answer = [...turn.parts].sort(([a], [b]) => a - b).map(([, part]) => part).join("\n");
            // queued, not awaited: a slow write must not hold up the events of other sessions
            const write = append(data.sessionID, "Stop", answer.trim() ? { last_assistant_message: answer, event_id: event.id ?? dispatchID(event) } : {});
            writes.add(write);
            write.finally(() => writes.delete(write));
        }
    })().catch(() => {
        // A journal failure must not block the agent.
    });
    return async () => {
        await events.return?.();
        await Promise.all(registrations.map(r => r.dispose()));
        await Promise.allSettled([...writes]);
    };
}

// OpenCode 1 and earlier: hook handlers returned by the plugin function.
async function legacy({ directory }) {
    // The part stream contains snapshots. Keep only the latest public text
    // for this turn and emit it once at idle. Never store reasoning parts.
    const active = new Map();
    const append = queue(directory);
    function start(id, user) {
        const state = { user, prompts: new Map(), parts: new Map(), args: new Map(), assistant: null, done: false };
        active.set(id, state);
        return state;
    }
    function submit(id, turn, prompt, dispatch) {
        if (prompt.trim() && !turn.pending) {
            turn.pending = append(id, "UserPromptSubmit", { prompt, event_id: turn.user ?? dispatchID(dispatch) });
            turn.prompts.clear();
        }
        return turn.pending;
    }
    return {
        "chat.message": async (input, output) => {
            const id = input.sessionID ?? output.message?.sessionID;
            if (!id) return;
            const prompt = (output.parts ?? []).filter(p =>
                p.type === "text" && !p.synthetic && !p.ignored && typeof p.text === "string"
            ).map(p => p.text).join("\n");
            const user = output.message?.id ?? input.messageID;
            const turn = user && active.get(id)?.user === user ? active.get(id) : start(id, user);
            await submit(id, turn, prompt, input);
        },
        "tool.execute.before": async ({ sessionID, callID }, { args }) => {
            // OpenCode 0.9 only sends arguments on the before event.
            active.get(sessionID)?.args.set(callID, args);
        },
        "tool.execute.after": async (input, output) => {
            const { sessionID, callID, tool } = input;
            const turn = active.get(sessionID);
            const args = input.args ?? turn?.args.get(callID);
            turn?.args.delete(callID);
            await append(sessionID, "PostToolUse", {
                tool_name: tool, tool_use_id: callID, tool_input: normalize(args),
                tool_response: typeof output.output === "string" ? output.output : "",
                is_error: output.isError === true
            });
        },
        event: async ({ event }) => {
            const { info, part, sessionID } = event.properties ?? {};
            const id = sessionID ?? part?.sessionID ?? info?.sessionID ?? info?.id;
            if (!id) return;
            // Older OpenCode releases publish the user message and its parts
            // on the event bus without calling chat.message.
            if (event.type === "message.updated" && info?.role === "user") {
                const current = active.get(id);
                if (!current || (current.user && info.id !== current.user)) start(id, info.id);
                else current.user = info.id;
                return;
            }
            const turn = active.get(id) ?? (event.type === "message.updated" && info?.role === "assistant" ?
                start(id, null) : undefined);
            if (!turn) return;
            if (event.type === "message.updated" && info?.role === "assistant" && info.id !== turn.assistant) {
                turn.assistant = info.id;
                turn.parts.clear();
                turn.done = Boolean(info.time?.completed);
                await submit(id, turn, [...turn.prompts.values()].join("\n"), event);
            } else if (event.type === "message.updated" && info?.role === "assistant" && info.id === turn.assistant) {
                turn.done = Boolean(info.time?.completed);
            } else if (event.type === "message.part.updated" && part?.type === "text" &&
                       !part.synthetic && !part.ignored && !turn.pending && turn.user && part.messageID === turn.user) {
                turn.prompts.set(part.id, part.text);
            } else if (event.type === "message.part.updated" && part?.type === "text" &&
                       !part.synthetic && !part.ignored && turn.assistant && part.messageID === turn.assistant) {
                turn.parts.set(part.id, part.text);
            } else if (event.type === "message.part.removed") {
                if (event.properties.messageID === turn.assistant) turn.parts.delete(event.properties.partID);
                if (event.properties.messageID === turn.user) turn.prompts.delete(event.properties.partID);
            } else if (event.type === "session.deleted" || event.type === "session.error") {
                active.delete(id);
            } else if (event.type === "session.idle" ||
                       (event.type === "session.status" && event.properties.status?.type === "idle")) {
                // an idle that arrives late (`session.idle` after `session.status` idle, once the
                // next answer has begun) would store that answer half written: only a finished
                // answer is the turn's reply
                if (turn.assistant && !turn.done) return;
                active.delete(id);
                const answer = [...turn.parts.values()].join("\n");
                await append(id, "Stop", answer.trim() ? { last_assistant_message: answer, event_id: turn.assistant ?? dispatchID(event) } : {});
            }
        }
    };
}

// OpenCode 2 loads `setup`; OpenCode 1 loads `server` (checked with 2.5.1 and 1.19.6).
// A release that only calls a default-exported function cannot load this object.
export default { id: "kyb-journal", setup, server: legacy };
