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
import urllib.error
import urllib.request
from pathlib import Path

CLI = Path(__file__).resolve().parent.parent / 'skills/kyb/bin/kyb'


def strict(server, tmp):
    """KYB_LESSON_WRITERS=admin: a write token proposes lessons and cannot write, change or retract one."""
    with socket.socket() as probe:
        probe.bind(('127.0.0.1', 0))
        port = probe.getsockname()[1]
    env = {k: v for k, v in os.environ.items() if not k.startswith('KYB_')}
    env.update(HOME=tmp, KYB_DATA=tmp + '/data', KYB_INDEX=tmp + '/index', KYB_AUDIT=tmp + '/audit.jsonl',
               KYB_AUTH='required', KYB_AUTH_FILE=tmp + '/auth.json', KYB_ADDR=f'127.0.0.1:{port}', KYB_MODEL=tmp + '/none',
               KYB_LESSON_WRITERS='admin', KYB_WRITE_MODE='strict')

    def token(role):
        said = subprocess.run([server, 'auth', 'add', '--id', role, '--name', role, '--role', role], env=env, cwd=tmp, text=True,
                              capture_output=True, check=True)
        return next(w for w in (said.stdout + said.stderr).split() if w.startswith('kyb_'))

    def call(method, path, who, **body):
        request = urllib.request.Request(f'http://127.0.0.1:{port}{path}', json.dumps(body).encode(), method=method,
                                         headers={'content-type': 'application/json', 'authorization': 'Bearer ' + who})
        try:
            with urllib.request.urlopen(request, timeout=10) as reply:
                return reply.status, json.load(reply)
        except urllib.error.HTTPError as e:
            return e.code, json.load(e)

    admin, agent = token('admin'), token('write')
    process = subprocess.Popen([server], cwd=tmp, env=env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    try:
        for _ in range(100):
            try:
                urllib.request.urlopen(f'http://127.0.0.1:{port}/healthz', timeout=2).read()
                break
            except OSError:
                time.sleep(.1)
        rule = dict(mode='create', key='lesson-small-steps', title='Ship in small steps', body='Small steps.', tags=['lesson', 'all'])
        assert call('POST', '/knowledge', agent, **rule)[1]['reason'] == 'lesson_writers'
        status, made = call('POST', '/knowledge', admin, **rule)
        assert status == 200, made
        # dropping the tag would take the lesson away just as well
        gone = dict(rule, mode='update', base=made['sha'], tags=['orders-api'])
        assert call('POST', '/knowledge', agent, **gone)[0] == 403
        assert call('DELETE', '/knowledge/lesson-small-steps', agent)[0] == 403
        fact = dict(key='orders-port', title='orders-api listens on 8080', body='Read from its unit file.')
        assert call('POST', '/knowledge', agent, **fact)[1]['reason'] == 'mode'
        status, made = call('POST', '/knowledge', agent, mode='create', tags=['orders-api'], **fact)
        assert status == 200, made
        # a base alone is an update here, and one keeps what the command does not name
        said = subprocess.run(['bash', str(CLI), 'add', '--base', made['sha'], '--key', fact['key'], '--title', fact['title']],
                              input='Read from its unit file today.', text=True, capture_output=True, timeout=30,
                              env=dict(env, KYB_URL=f'http://127.0.0.1:{port}', KYB_TOKEN=agent))
        assert json.loads(said.stdout)['action'] == 'updated', said
        with urllib.request.urlopen(urllib.request.Request(f'http://127.0.0.1:{port}/knowledge/orders-port',
                                                           headers={'authorization': 'Bearer ' + agent}), timeout=10) as reply:
            assert json.load(reply)['tags'] == ['orders-api']
        print('PASS: only an admin token writes lessons, and a strict server asks what a write is')
    finally:
        process.terminate()
        process.wait(timeout=20)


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
        kyb('add', '--create', '--key', 'sale-limit', '--title', 'The sale lifts the request limit to 900', '--expires', '30d',
            '--origin', 'untrusted', body='Said in a vendor ticket.')
        held = json.loads(kyb('get', 'sale-limit'))
        assert held['origin'] == 'untrusted' and held['expires'] and not held['expired'], held
        assert 'past' in kyb('add', '--key', 'old', '--title', 'Old', '--expires', '2001-01-01', body='x', ok=False)
        # a decision under a new key takes the place of the old one, and nothing the old one says is lost unread
        old = json.loads(kyb('get', 'gateway-deadline'))
        new = ['add', '--create', '--key', 'gateway-streaming', '--title', 'The gateway streams and has no request timeout', '--distinct-from',
               'orders-api-timeout,gateway-deadline', '--supersedes', 'gateway-deadline@' + old['sha']]
        assert 'supersedes_in_doubt' in kyb(*new, body='Since the move to streams.', ok=False)
        kyb(*new, '--supersedes-anyway', 'gateway-deadline', body='Since the move to streams.')
        assert json.loads(kyb('get', 'gateway-deadline'))['superseded']['by'] == 'gateway-streaming'
        asked = json.loads(kyb('query', 'request timeout of the Zorbax gateway'))
        assert asked['verdict'] == 'near' and asked['unknown'] == ['Zorbax'], asked
        print('PASS: create refuses a held fact, check writes nothing, update needs its base and keeps tags and refs')
    finally:
        process.terminate()
        process.wait(timeout=20)


with tempfile.TemporaryDirectory(prefix='kyb-write-modes-') as directory:
    main(str(Path(sys.argv[1]).resolve()), directory)
with tempfile.TemporaryDirectory(prefix='kyb-lesson-writers-') as directory:
    strict(str(Path(sys.argv[1]).resolve()), directory)
