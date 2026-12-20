// KYB (Know Your Business) — exercise the installed Pi extension offline
// Copyright (c) 2026 Alexander Panasenko
// Contact: alex@prod.codes
// Author: https://prod.codes/about/
// Project: https://github.com/alex09x/kyb
// SPDX-License-Identifier: MIT

import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import { join } from "node:path";
import { pathToFileURL } from "node:url";

const cwd = process.cwd();
const extension = join(cwd, ".pi/extensions/kyb-journal.ts");
let current = "pi-example-one";
const sessions = { getSessionId: () => current };
const errors = [];
let input, tool, finish;
if (process.env.KYB_PI_SDK) {
    // Exercise discovery and the real Pi event dispatcher without starting an agent.
    const sdk = await import(pathToFileURL(process.env.KYB_PI_SDK).href);
    const loaded = await sdk.discoverAndLoadExtensions([], cwd, join(process.env.HOME, ".pi/agent"));
    assert.deepEqual(loaded.errors, []);
    assert.equal(loaded.extensions.length, 1);
    const runner = new sdk.ExtensionRunner(loaded.extensions, loaded.runtime, cwd, sessions, {});
    runner.onError(err => errors.push(err));
    for (const event of ["input", "tool_result", "agent_end"]) assert(runner.hasHandlers(event));
    input = async event => assert.equal((await runner.emitInput(event.text, [], "interactive")).action, "continue");
    tool = event => runner.emitToolResult(event);
    finish = event => runner.emit(event);
} else {
    // The extension uses the JavaScript subset of TypeScript. Test the identical
    // file on runners where the Pi SDK is not installed.
    const source = await readFile(extension);
    const plugin = await import("data:text/javascript;base64," + source.toString("base64"));
    const callbacks = new Map();
    plugin.default({ on: (event, fn) => callbacks.set(event, fn) });
    const emit = event => callbacks.get(event.type)(event, { cwd, sessionManager: sessions });
    input = tool = finish = emit;
}

await input({ type: "input", text: "Create the meteor report" });
const edit = {
    type: "tool_result", toolCallId: "pi-tool", toolName: "edit",
    input: { path: "sample.txt", edits: [{ oldText: "before", newText: "meteor change" }] },
    content: [{ type: "text", text: "Edited sample.txt" }, { type: "image", data: "ignore-this-image" }],
    isError: false
};
const original = structuredClone(edit);
assert.equal(await tool(edit), undefined);
assert.deepEqual(edit, original);
await finish({ type: "agent_end", messages: [
    { role: "user", content: "earlier request" },
    { role: "assistant", content: [
        { type: "thinking", thinking: "ignore-this-field" },
        { type: "text", text: "Finished the meteor report." },
    ] },
    { role: "assistant", content: [{ type: "toolCall", name: "edit" }] },
] });
current = "pi-example-two";
await input({ type: "input", text: "Try a write" });
await tool({ ...edit, toolName: "write", input: { path: "bad.txt", content: "text" }, isError: true });
await finish({ type: "agent_end", messages: [] });
assert.deepEqual(errors, []);
console.log(process.env.KYB_PI_SDK ? "Pi SDK discovery and dispatch passed" : "Pi extension event contract passed");
