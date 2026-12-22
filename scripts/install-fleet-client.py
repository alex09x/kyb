# KYB (Know Your Business) — install a staged journal and check it on the host
# Copyright (c) 2026 Alexander Panasenko
# Contact: alex@prod.codes
# Author: https://prod.codes/about/
# Project: https://github.com/alex09x/kyb
# SPDX-License-Identifier: MIT
import filecmp
import json
import os
import shutil
import sqlite3
import subprocess
import tempfile
from pathlib import Path

HOME = Path.home()
PREFIX = HOME / '.local/libexec/kyb-journal'
EXE = Path('bin/kyb-server')
CLI = HOME / '.local/bin/kyb'
TOOLS = {'journal_recent', 'journal_search', 'journal_digest', 'journal_show', 'journal_why'}


def journal_check(binary, expected):
    """Exercise the same journal CLI that agents use, outside any real checkout."""
    with tempfile.TemporaryDirectory() as scratch:
        cwd = Path(scratch).resolve()
        env = {'PATH': '/usr/bin:/bin', 'HOME': str(cwd), 'GIT_CONFIG_NOSYSTEM': '1', 'KYB_JOURNAL_IDLE_SECS': '2'}

        def run(*args, data=''):
            return subprocess.run(args, cwd=cwd, env=env, input=data, stdout=subprocess.PIPE,
                                  text=True, check=True, timeout=30).stdout

        run('git', 'init', '-q', '-b', 'main')
        run('git', '-c', 'user.name=Fixture', '-c', 'user.email=test@example.org', 'commit', '--allow-empty', '-qm', 'test')
        payload = {'session_id': 'client-check', 'cwd': str(cwd), 'prompt': 'violetlake installer check'}
        run(binary, 'journal', 'hook', 'codex', 'UserPromptSubmit', data=json.dumps(payload))
        status = json.loads(run(binary, 'journal', 'wait', '--timeout', '20'))
        if not status['ready'] or status['events'] != 1 or status['vectors'] != 1 or status['pending']:
            raise RuntimeError('journal failed to embed the test event')
        with sqlite3.connect(cwd / '.git/kyb/index.sqlite') as db:
            stamp = db.execute("SELECT value FROM meta WHERE key='embedding'").fetchone()
            if not stamp or '|granite-r2|' not in stamp[0]:
                raise RuntimeError('expected the local Granite embedding profile')
        calls = [('initialize', {}), ('tools/list', {}),
                 ('tools/call', {'name': 'journal_search', 'arguments': {'q': 'violetlake'}})]
        data = ''.join(json.dumps({'jsonrpc': '2.0', 'id': i, 'method': m, 'params': p}) + '\n'
                       for i, (m, p) in enumerate(calls))
        init, listed, search = [json.loads(line)['result'] for line in
                                run(binary, 'journal', 'mcp', data=data).splitlines()]
        if init['serverInfo']['version'] != expected:
            raise RuntimeError('journal version mismatch')
        if {t['name'] for t in listed['tools']} != TOOLS or not all(
                t['annotations']['readOnlyHint'] is True for t in listed['tools']):
            raise RuntimeError('unexpected journal MCP tools')
        if search.get('isError') or 'violetlake' not in search['content'][0]['text']:
            raise RuntimeError('journal MCP search did not find the test event')


def swap_files(stage, backup, changed):
    # Leave unrelated files in the prefix untouched. Put the runtime and
    # model in place before switching the executable, even on the first run.
    for relative in sorted((p.relative_to(stage) for p in stage.rglob('*') if p.is_file()),
                           key=lambda p: (p == EXE, str(p))):
        target = PREFIX / relative
        if target.resolve() != PREFIX.resolve() / relative:
            raise ValueError('unexpected symlink in the journal installation')
        target.parent.mkdir(parents=True, exist_ok=True)
        original = None
        if target.exists():
            if not target.is_file():
                raise ValueError('expected a regular journal file')
            if filecmp.cmp(target, stage / relative, shallow=False) and (relative != EXE or os.access(target, os.X_OK)):
                continue
            original = backup / relative
            original.parent.mkdir(parents=True, exist_ok=True)
            os.link(target, original)
        os.replace(stage / relative, target)
        changed.append((target, original))


def install():
    version = Path('version').read_text().strip()
    host = Path('host').read_text().strip()
    if not host or not version:
        raise ValueError('missing host or client version')
    if PREFIX.is_symlink() or PREFIX.parent.is_symlink():
        raise ValueError('unexpected journal installation directory')
    PREFIX.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=PREFIX.parent) as work:
        stage = Path(work) / 'new'
        backup = Path(work) / 'previous'
        shutil.copytree('client', stage)
        # Test the real loader and native libraries before touching the old binary.
        journal_check(stage / EXE, version)
        changed = []
        # A service outage must not leave a partially installed client.
        env = dict(os.environ, KYB_JOURNAL_BINARY=str(PREFIX / EXE), KYB_SERVER=host)
        health = json.loads(subprocess.check_output(['bash', 'skills/kyb/bin/kyb', 'health'],
                                                    env=dict(env, KYB_HOST=host), timeout=30))
        if health.get('ok') is not True:
            raise RuntimeError('shared service health failed')
        try:
            swap_files(stage, backup, changed)
            journal_check(PREFIX / EXE, version)
        except BaseException:
            for target, original in reversed(changed):
                if original:
                    os.replace(original, target)
                else:
                    target.unlink()
            raise
        # Once profile setup starts it may already have registered hooks.
        # Keep their verified executable even if another profile fails.
        subprocess.run(['bash', 'skills/install.sh'], check=True, env=env)
        link = HOME / '.local/libexec/kyb-agents/kyb-server'
        if not link.samefile(PREFIX / EXE):
            raise RuntimeError('hooks did not select the new journal')
        journal_check(CLI, version)
        if json.loads(subprocess.check_output([CLI, 'health'], timeout=30)).get('ok') is not True:
            raise RuntimeError('installed CLI health failed')
    print(f'KYB {version}: journal, embedding, MCP search and shared health passed')


if __name__ == '__main__':
    install()
