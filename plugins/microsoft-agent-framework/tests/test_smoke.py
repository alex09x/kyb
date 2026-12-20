# KYB — Microsoft Agent Framework Python integration
# Copyright (c) 2026 Alexander Panasenko
# Contact: alex@prod.codes
# Author: https://prod.codes/about/
# Project: https://github.com/alex09x/kyb
# SPDX-License-Identifier: MIT
"""Real KYB server smoke test; requires KYB_SMOKE_BINARY, never a live service."""

import asyncio
import os
import socket
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

import httpx
from agent_framework import AgentSession, SessionContext
from kyb_agent_framework import KYBContextProvider


class IsolatedSmoke(unittest.IsolatedAsyncioTestCase):
    async def test_real_kyb_loopback(self):
        binary = Path(os.environ["KYB_SMOKE_BINARY"]).resolve(strict=True)
        with tempfile.TemporaryDirectory(prefix="kyb-maf-smoke-") as directory:
            root = Path(directory)
            with socket.socket() as sock:
                sock.bind(("127.0.0.1", 0))
                port = sock.getsockname()[1]
            env = {
                **os.environ,
                "KYB_DATA": str(root / "data"),
                "KYB_INDEX": str(root / "index"),
                "KYB_AUDIT": str(root / "audit"),
                "KYB_MODEL": str(root / "missing-model"),
                "KYB_AUTH": "off",
                "KYB_ADDR": f"127.0.0.1:{port}",
            }
            with (root / "server.log").open("w+") as log:
                process = await asyncio.to_thread(
                    subprocess.Popen, [str(binary)], cwd=root, env=env, stdout=log, stderr=log
                )
                try:
                    url = f"http://127.0.0.1:{port}"
                    async with httpx.AsyncClient(trust_env=False) as client:
                        for _ in range(100):
                            if process.poll() is not None:
                                log.seek(0)
                                self.fail("isolated KYB exited: " + log.read()[-2000:])
                            try:
                                if (await client.get(url + "/healthz")).is_success:
                                    break
                            except httpx.TransportError:
                                pass
                            await asyncio.sleep(0.1)
                        else:
                            self.fail("isolated KYB readiness timed out")
                    alpha = KYBContextProvider(workspace="alpha", base_url=url)
                    beta = KYBContextProvider(workspace="alpha-beta", base_url=url)
                    await alpha.remember(
                        key="beta-config",
                        title="Alpha deployment",
                        body="alpha-only-marker",
                    )
                    await beta.remember(
                        key="config",
                        title="Beta deployment",
                        body="beta-only-marker",
                    )
                    for provider, own, other in (
                        (alpha, "alpha-only-marker", "beta-only-marker"),
                        (beta, "beta-only-marker", "alpha-only-marker"),
                    ):
                        context = SessionContext(input_messages=[])
                        state = {}
                        await provider.before_run(
                            agent=None,
                            session=AgentSession(),
                            context=context,
                            state=state,
                        )
                        text = context.get_messages()[0].text
                        self.assertIn(own, text)
                        self.assertNotIn(other, text)
                        self.assertEqual(state["recall_status"], "ok")
                    for workspace in ("inc", "task", "retired", "withdrawn", "superseded", "lesson", "w" * 80):
                        provider = KYBContextProvider(workspace=workspace, base_url=url)
                        await provider.remember(key="x" * 100, title="Scoped fact", body="reserved-scope-marker")
                        context = SessionContext(input_messages=[])
                        await provider.before_run(agent=None, session=None, context=context, state={})
                        self.assertIn("reserved-scope-marker", context.get_messages()[0].text)
                    async with httpx.AsyncClient(trust_env=False) as client:
                        response = await client.post(url + "/knowledge", json={
                            "key": "legacy-approved", "title": "Existing approved fact",
                            "body": "pre-existing-marker", "tags": [alpha.scope_tag],
                        })
                        response.raise_for_status()
                    context = SessionContext(input_messages=[])
                    await alpha.before_run(agent=None, session=None, context=context, state={})
                    self.assertIn("pre-existing-marker", context.get_messages()[0].text)
                    readme = Path(__file__).resolve().parents[1] / "README.md"
                    example = (
                        readme.read_text().split("```python\n", 1)[1].split("```", 1)[0]
                    )
                    example_env = {**env, "KYB_URL": url}
                    example_env.pop("KYB_TOKEN", None)
                    result = await asyncio.to_thread(
                        subprocess.run,
                        [sys.executable, "-c", example],
                        check=False,
                        env=example_env,
                        cwd=root,
                        capture_output=True,
                        text=True,
                        timeout=15,
                    )
                    self.assertEqual(result.returncode, 0, result.stderr)
                    self.assertIn("owner-approved change window", result.stdout)
                finally:
                    process.terminate()
                    try:
                        await asyncio.to_thread(process.wait, timeout=5)
                    except subprocess.TimeoutExpired:
                        process.kill()
                        await asyncio.to_thread(process.wait, timeout=5)
