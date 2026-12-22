#!/usr/bin/env python3
# KYB (Know Your Business) — CLI write modes against a real server
# Copyright (c) 2026 Alexander Panasenko
# Contact: alex@prod.codes
# Author: https://prod.codes/about/
# Project: https://github.com/alex09x/kyb
# SPDX-License-Identifier: MIT
"""Usage: test-cli-write-modes.py path/to/kyb-server. An empty server on a free port, invented facts."""
import json
import os
import socket
import subprocess
import sys
import tempfile
import time
import urllib.request
from pathlib import Path

CLI = Path(__file__).resolve().parent.parent / 'skills/kyb/bin/kyb'


def main(server, tmp):
    with socket.socket() as probe:
        probe.bind(('127.0.0.1', 0))
        port = probe.getsockname()[1]
    env = {k: v for k, v in os.environ.items() if not k.startswith('KYB_')}
    env.update(HOME=tmp, KYB_DATA=tmp + '/data', KYB_INDEX=tmp + '/index', KYB_AUDIT=tmp + '/audit.jsonl',
               KYB_AUTH='off', KYB_AUTH_FILE=tmp + '/auth.json', KYB_ADDR=f'127.0.0.1:{port}',
               KYB_MODEL=tmp + '/none', KYB_URL=f'http://127.0.0.1:{port}', KYB_TOKEN='')
    process = subprocess.Popen([server], cwd=tmp, env=env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    try:
        for _ in range(100):
            try:
                urllib.request.urlopen(env['KYB_URL'] + '/healthz', timeout=2).read()
                break
            except OSError:
                time.sleep(.1)

        def kyb(*args, body='', ok=True):
            p = subprocess.run(['bash', str(CLI), *args], input=body, text=True, env=env, capture_output=True, timeout=30)
            assert (p.returncode == 0) == ok, (args, p.stdout, p.stderr)
            return p.stdout if ok else p.stdout + p.stderr

        fact = ['--key', 'orders-api-timeout', '--title', 'orders-api request timeout is 30 seconds']
        twin = ['--key', 'gateway-deadline', '--title', 'The orders-api request timeout is 10 seconds']
        first = json.loads(kyb('add', '--create', *fact, '--tags', 'orders-api', '--refs', 'gateway.toml',
                               body='The gateway gives up on a request after 30 seconds.'))
        # the refusal has to reach the agent with what it needs for the next step
        said = kyb('add', '--create', *twin, '--tags', 'orders-api', body='The gateway cuts it off after 10 seconds.', ok=False)
        assert 'orders-api-timeout' in said and first['sha'] in said and 'mode=update' in said, said
        verdict = json.loads(kyb('add', '--check', *twin, '--tags', 'orders-api', body='Cut off after 10 seconds.'))
        assert verdict['verdict'] == 'candidates', verdict
        assert '--base' in kyb('add', '--update', *fact, body='10 seconds.', ok=False)
        kyb('add', '--update', '--base', first['sha'], *fact, body='10 seconds. It was 30 before.')
        now = json.loads(kyb('get', 'orders-api-timeout'))
        assert now['tags'] == ['orders-api'] and now['refs'] == ['gateway.toml'], now
        kyb('add', '--update', '--base', first['sha'], *fact, body='A late write.', ok=False)
        kyb('add', '--create', *twin, '--distinct-from', 'orders-api-timeout', body='Another gateway altogether.')
        print('PASS: create refuses a held fact, check writes nothing, update needs its base and keeps tags and refs')
    finally:
        process.terminate()
        process.wait(timeout=20)


with tempfile.TemporaryDirectory(prefix='kyb-write-modes-') as directory:
    main(str(Path(sys.argv[1]).resolve()), directory)
