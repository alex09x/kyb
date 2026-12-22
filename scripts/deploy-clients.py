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


def mac_release(tmp, version):
    tag = 'v' + version
    name = f'kyb-{tag}-aarch64-apple-darwin'
    repo = 'alex09x/kyb'
    release = json.loads(output('gh', 'release', 'view', tag, '-R', repo, '--json', 'tagName,isDraft,assets'))
    if release['isDraft'] or release['tagName'] != tag:
        raise RuntimeError('expected published KYB release ' + tag)
    asset, = [a for a in release['assets'] if a['name'] == name + '.tar.gz']
    command('gh', 'release', 'download', tag, '-R', repo, '-p', asset['name'], '-D', tmp)
    archive = tmp / asset['name']
    if 'sha256:' + digest(archive) != asset['digest']:
        raise RuntimeError('macOS archive digest mismatch')
    command('tar', '-xzf', archive, '-C', tmp)
    model = tmp / name / 'share/kyb/granite-97m-r2-int8'
    command('bash', 'scripts/journal-model.sh', model, '--verify')
    return tmp / name


def linux_client(tmp, tag):
    # The host's glibc can be older than the Docker image. Link the build
    # node's compatible ONNX runtime relative to the installed executable.
    node = os.environ.get('KYB_LINUX_NODE', '')
    ort = os.environ.get('KYB_LINUX_ORT', '')
    if not node or not ort.startswith('/'):
        raise ValueError('set KYB_LINUX_NODE and KYB_LINUX_ORT in scripts/fleet.local.sh')
    archive = 'target/' + tmp.name + '.tgz'
    sources = output('git', 'ls-tree', '-r', tag, '--', 'src', 'build.rs', 'Cargo.toml', 'Cargo.lock')
    manifest = {line.split('\t', 1)[1]: line.split()[2] for line in sources.splitlines()}
    cmd = r'''
set -eu
test "$(uname -sm)" = "Linux x86_64"
export ORT_LIB_LOCATION="$KYB_LINUX_ORT/lib" ORT_SKIP_DOWNLOAD=1 ORT_PREFER_DYNAMIC_LINK=1
export RUSTFLAGS='-C link-arg=-Wl,-rpath,$ORIGIN/../lib'
dir=$(mktemp -d)
trap 'rm -rf "$dir"' EXIT
python3 - "$dir" "$2" <<'PY'
import hashlib, json, sys
from pathlib import Path
for name, oid in json.loads(sys.argv[2]).items():
    data = Path(name).read_bytes()
    if hashlib.sha1(b"blob " + str(len(data)).encode() + b"\0" + data).hexdigest() != oid:
        sys.exit("Linux build node differs from release tag: " + name)
    copy = Path(sys.argv[1]) / "source" / name
    copy.parent.mkdir(parents=True, exist_ok=True)
    copy.write_bytes(data)
PY
(cd "$dir/source" && mitts build --release --locked --bin kyb-server)
mkdir "$dir/bin" "$dir/lib"
cp "$dir/source/target/release/kyb-server" "$dir/bin/"
cp -L "$ORT_LIB_LOCATION"/libonnxruntime.so.1 "$ORT_LIB_LOCATION"/libonnxruntime_providers_shared.so "$dir/lib/"
cp "$KYB_LINUX_ORT"/{LICENSE,ThirdPartyNotices.txt} "$dir/lib/"
"$dir/bin/kyb-server" journal help >/dev/null
tar -C "$dir" -czf "$1" bin lib
sha256sum "$1"
'''
    result = command('prod-code', 'exec', '--pin-node', node, '--no-pull', '--env',
                     'KYB_LINUX_ORT=' + ort, '--', 'bash', '-lc', cmd, 'build', archive, json.dumps(manifest),
                     stdout=subprocess.PIPE, text=True).stdout
    expected, = re.findall(r'^([0-9a-f]{64})  ' + re.escape(archive) + r'$', result, re.MULTILINE)
    command('prod-code', 'pull', '--pin-node', node, archive)
    path = Path(archive)
    try:
        if digest(path) != expected:
            raise RuntimeError('Linux archive digest mismatch')
        dst = tmp / 'linux'
        dst.mkdir()
        command('tar', '-xzf', path, '-C', dst)
        return dst
    finally:
        path.unlink(missing_ok=True)


def package(tmp, machine, files, mac, version):
    archive = tmp / (machine + '.tgz')
    with tarfile.open(archive, 'w:gz', compresslevel=1) as stream:
        stream.add(files / 'bin/kyb-server', 'client/bin/kyb-server')
        if files != mac:
            stream.add(files / 'lib', 'client/lib')
        stream.add(mac / 'share/kyb/granite-97m-r2-int8', 'client/share/kyb/granite-97m-r2-int8')
        stream.add(mac / 'LICENSE', 'client/LICENSE')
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


def deploy(hosts):
    version = re.search(r'^version = "([0-9.]+)"', Path('Cargo.toml').read_text(), re.MULTILINE)[1]
    tag = 'v' + version
    # Never pair an older release on the Mac with unreleased Linux code.
    command('git', 'diff', '--exit-code', '--quiet', tag, '--', 'src', 'Cargo.toml', 'Cargo.lock', 'build.rs')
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
        mac = mac_release(tmp, version)
        builds = {'Darwin arm64': mac}
        if 'Linux x86_64' in machines.values():
            builds['Linux x86_64'] = linux_client(tmp, tag)
        packages = {m: package(tmp, m, src, mac, version) for m, src in builds.items()}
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
    sys.exit(deploy(sys.argv[1:]))
