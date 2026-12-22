# KYB (Know Your Business) — prepare and verify complete local journal clients
# Copyright (c) 2026 Alexander Panasenko
# Contact: alex@prod.codes
# Author: https://prod.codes/about/
# Project: https://github.com/alex09x/kyb
# SPDX-License-Identifier: MIT
"""Ship a checked Mac release and a matching Linux build via private staging directories."""
import hashlib
import json
import os
import re
import shlex
import subprocess
import sys
import tarfile
import tempfile
from pathlib import Path


def command(*args, **kwargs):
    return subprocess.run(args, check=True, **kwargs)


def output(*args):
    return command(*args, capture_output=True, text=True).stdout.strip()


def digest(path):
    with path.open('rb') as stream:
        h = hashlib.sha256()
        for block in iter(lambda: stream.read(1024 * 1024), b''):
            h.update(block)
        return h.hexdigest()


TARGETS = {'Darwin arm64': 'aarch64-apple-darwin', 'Linux x86_64': 'x86_64-unknown-linux-gnu',
           'Linux aarch64': 'aarch64-unknown-linux-gnu'}


def published(tmp, version, machines):
    """The unpacked release archive of every platform in use, each checked against its digest."""
    tag = 'v' + version
    repo = 'alex09x/kyb'
    release = json.loads(output('gh', 'release', 'view', tag, '-R', repo, '--json', 'tagName,isDraft,assets'))
    if release['isDraft'] or release['tagName'] != tag:
        raise RuntimeError('expected published KYB release ' + tag)
    digests = {a['name']: a['digest'] for a in release['assets']}
    found = {}
    for machine in sorted(machines & TARGETS.keys()):
        name = f'kyb-{tag}-{TARGETS[machine]}'
        command('gh', 'release', 'download', tag, '-R', repo, '-p', name + '.tar.gz', '-D', tmp)
        archive = tmp / (name + '.tar.gz')
        if 'sha256:' + digest(archive) != digests[archive.name]:
            raise RuntimeError(archive.name + ' digest mismatch')
        command('tar', '-xzf', archive, '-C', tmp)
        command('bash', 'scripts/journal-model.sh', tmp / name / 'share/kyb/granite-97m-r2-int8', '--verify')
        found[machine] = tmp / name
    return found


def package(tmp, machine, files, version):
    archive = tmp / (machine + '.tgz')
    with tarfile.open(archive, 'w:gz', compresslevel=1) as stream:
        for name in ('bin/kyb-server', 'lib', 'share', 'LICENSE'):
            if (files / name).exists():
                stream.add(files / name, 'client/' + name)
        for name in output('git', 'ls-files', '--', 'skills').splitlines():
            stream.add(name, name, recursive=False)
        stream.add('scripts/install-fleet-client.py', 'install.py')
        for name, value in [('version', version), ('host', os.environ['KYB_SERVER'])]:
            (tmp / name).write_text(value)
            stream.add(tmp / name, name)
    return archive, digest(archive)


INSTALL = """
set -eu
umask 077
dir=$(mktemp -d)
trap 'rm -rf "$dir"' EXIT
cd "$dir"
cat > package.tgz
python3 -c 'import hashlib,sys
if hashlib.sha256(open("package.tgz","rb").read()).hexdigest()!=sys.argv[1]:
    sys.exit("client archive digest mismatch")' "$1"
tar -xzf package.tgz
python3 -B install.py
"""


def released():
    """The version of this checkout, once its release is out and nothing it ships has changed since."""
    version = re.search(r'^version = "([0-9.]+)"', Path('Cargo.toml').read_text(), re.MULTILINE)[1]
    tag = 'v' + version
    if output('gh', 'release', 'view', tag, '-R', 'alex09x/kyb', '--json', 'isDraft', '-q', '.isDraft') != 'false':
        raise RuntimeError(tag + ' is not published yet')
    changed = output('git', 'diff', '--name-only', tag, '--', 'src', 'skills', 'Cargo.toml', 'Cargo.lock',
                     'build.rs', 'scripts/install-fleet-client.py')
    if changed:
        raise RuntimeError(f'changed since {tag}: ' + ', '.join(changed.splitlines()))
    return version


def deploy(hosts):
    version = released()
    ssh = ['ssh', '-o', 'BatchMode=yes', '-o', 'ConnectTimeout=8']
    machines = {None: output('uname', '-sm')}
    skipped = failed = ok = 0
    for host in hosts:
        try:
            machines[host] = output(*ssh, host, 'uname -sm')
        except subprocess.CalledProcessError:
            print(f'{host} unreachable', flush=True)
            skipped += 1
    with tempfile.TemporaryDirectory(prefix='kyb-fleet-') as work:
        tmp = Path(work)
        packages = {m: package(tmp, m, files, version)
                    for m, files in published(tmp, version, set(machines.values())).items()}
        for host, machine in machines.items():
            print(f"Installing on {host or 'this machine'} ({machine})", flush=True)
            if machine not in packages:
                print('Unsupported client platform', file=sys.stderr)
                failed += 1
                continue
            archive, sha = packages[machine]
            with archive.open('rb') as data:
                # Send only a digest through the login shell. The script and
                # host config travel as files, including on fish hosts.
                cmd = ['bash', '-c', INSTALL, 'install', sha]
                if host:
                    cmd = [*ssh, host, shlex.join(cmd)]
                try:
                    command(*cmd, stdin=data)
                    ok += int(host is not None)
                except subprocess.CalledProcessError as exc:
                    print(f"Client installation failed on {host or 'this machine'} ({exc.returncode})", file=sys.stderr)
                    failed += 1
    print(f'deploy done: {ok} ok, {failed} failed, {skipped} unreachable')
    return int(bool(failed or skipped))


if __name__ == '__main__':
    try:
        sys.exit(released() and 0 if sys.argv[1:] == ['--check'] else deploy(sys.argv[1:]))
    except (RuntimeError, subprocess.CalledProcessError) as error:
        sys.exit(f'deploy: {error}')
