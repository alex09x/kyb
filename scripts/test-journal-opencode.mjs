// KYB (Know Your Business) — OpenCode plugin event test
// Copyright (c) 2026 Alexander Panasenko
// Contact: alex@prod.codes
// Author: https://prod.codes/about/
// Project: https://github.com/alex09x/kyb
// SPDX-License-Identifier: MIT

import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
const directory = process.cwd();
const source = await readFile(".opencode/plugin/kyb-journal.ts");
const { default: plugin } = await import("data:text/javascript;base64," + source.toString("base64"));
const hooks = await plugin({ directory });
const event = (type, properties) => hooks.event({ event: { type, properties } });
for (const version of ["legacy", "current"]) {
    const sessionID = "opencode-" + version;
    const message = { role: "user", id: "u1", sessionID };
    const parts = [{ type: "text", text: "Fix nebula" }, { type: "text", synthetic: true, text: "ignore-this-synthetic" }];
    if (version === "current") await hooks["chat.message"]({ sessionID }, { message, parts });
    await event("message.updated", { info: message });
    for (const [i, part] of parts.entries()) {
        await event("message.part.updated", { part: { ...part, sessionID, id: "u"+i, messageID: message.id } });
    }
    await event("message.part.updated", { part: { type: "text", text: "ignore-this-removed", sessionID, id: "bad", messageID: message.id } });
    await event("message.part.removed", { sessionID, partID: "bad", messageID: message.id });
    const info = { role: "assistant", id: "a1", sessionID };
    await event("message.updated", { info });
    const input = { sessionID, callID: "call1", tool: "edit" };
    const args = { filePath: "nebula.txt", oldString: "old", newString: "updated" };
    if (version === "legacy") await hooks["tool.execute.before"](input, { args });
    else input.args = args;
    const output = { output: "Wrote nebula", metadata: { extra: "ignore-this-metadata" } };
    assert.equal(await hooks["tool.execute.after"](input, output), undefined);
    const part = { type: "text", sessionID, messageID: "a1", id: "p", text: "Partial" };
    await event("message.part.updated", { part });
    await event("message.part.updated", { part: { ...part, type: "reasoning", id: "r", text: "ignore-this-reasoning" } });
    await event("message.part.updated", { part: { ...part, text: "Nebula finished" } });
    await event("message.updated", { info: { ...info, time: { completed: 1 } } });
    await event("session.status", { sessionID, status: { type: "idle" } });
    await event("session.idle", { sessionID });
    assert.equal(args.filePath, "nebula.txt");
    assert.equal(output.output, "Wrote nebula");
    if (version === "current") {
        await event("message.updated", { info: { role: "assistant", sessionID, id: "continued" } });
        await event("message.part.updated", { part: { ...part, messageID: "continued", text: "Resumed reply" } });
        await event("message.updated", { info: { role: "assistant", sessionID, id: "continued", time: { completed: 2 } } });
        const previous = event("session.idle", { sessionID });
        const next = hooks["chat.message"]({ sessionID }, {
            message: { sessionID, id: "u2" }, parts: [{ type: "text", text: "Next prompt" }]
        });
        await Promise.all([previous, next]);
        // the next answer has begun when a late idle arrives: nothing half written is stored
        await event("message.updated", { info: { role: "assistant", sessionID, id: "a2" } });
        await event("message.part.updated", { part: { ...part, messageID: "a2", text: "ignore-this-half-written" } });
        await event("session.idle", { sessionID });
    }
}
console.log("OpenCode plugin event contracts passed");
