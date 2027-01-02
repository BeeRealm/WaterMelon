"""Fetch the matching release host and exercise its native loader before packaging."""

import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
from zipfile import ZipFile


revision = os.environ['WATERMELON_REVISION']
api = 'https://api.github.com/repos/BeeRealm/WaterMelon/actions'
binary = 'watermelon-X64-v3-Linux'
cache = Path(os.environ['CARGO_TARGET_DIR']).parent / 'smoke-host'
metadata = '\n'.join([revision, 'nightly', os.environ['RUSTFLAGS'],
                      os.environ['CARGO_PROFILE_RELEASE_LTO'], ''])
metadata += subprocess.check_output(['rustc', '-Vv'], text=True)


def download(endpoint, path):
    # curl drops Authorization on redirects to the artifact storage domain.
    auth = 'header = "Authorization: Bearer ' + os.environ['GH_TOKEN'] + '"\n'
    subprocess.run(['curl', '-fsSL', '--retry', '2', '--max-time', '120', '--config', '-',
                    '--proto', '=https', '-o', path, f'{api}/{endpoint}'],
                   input=auth, text=True, check=True)


def query(endpoint):
    path = Path(os.environ['RUNNER_TEMP']) / 'watermelon.json'
    download(endpoint, path)
    return json.loads(path.read_text())


def verify(directory):
    if (directory / 'build.txt').read_text() != metadata:
        raise SystemExit('Unexpected host revision, preset, native flags or Rust toolchain')
    with (directory / binary).open('rb') as file:
        digest = hashlib.file_digest(file, 'sha256').hexdigest()
    if (directory / f'{binary}.sha256').read_text().strip() != f'{digest}  {binary}':
        raise SystemExit('WaterMelon binary checksum mismatch')


def fetch():
    runs = query(f'workflows/watermelon-release.yml/runs?branch=master&event=push&status=success&head_sha={revision}')
    for run in runs['workflow_runs']:
        if (run['head_sha'] != revision or run['head_branch'] != 'master' or run['event'] != 'push'
                or run['conclusion'] != 'success' or run['head_repository']['full_name'] != 'BeeRealm/WaterMelon'):
            continue
        name = f"watermelon-{revision}-nightly-{run['run_attempt']}"
        for artifact in query(f"runs/{run['id']}/artifacts")['artifacts']:
            if artifact['name'] != name or artifact['expired']:
                continue
            archive = Path(os.environ['RUNNER_TEMP']) / 'host.zip'
            download(f"artifacts/{artifact['id']}/zip", archive)
            with archive.open('rb') as file:
                if 'sha256:' + hashlib.file_digest(file, 'sha256').hexdigest() != artifact['digest']:
                    raise SystemExit('WaterMelon artifact digest mismatch')
            staging = cache.with_suffix('.tmp')
            shutil.rmtree(staging, ignore_errors=True)
            with ZipFile(archive) as data:
                for entry in [binary, binary + '.sha256', 'build.txt']:
                    data.extract(entry, staging)
            verify(staging)
            shutil.rmtree(cache, ignore_errors=True)
            staging.rename(cache)
            print(f"Verified {name} from run {run['id']}")
            return True
    return False


if (cache / 'build.txt').exists() and (cache / 'build.txt').read_text() == metadata:
    verify(cache)
    print(f'Reused verified WaterMelon {revision}')
else:
    if not fetch():
        raise SystemExit(f'No successful WaterMelon push artifact for {revision}')

(cache / binary).chmod(0o700)
plugin = Path(sys.argv[1]).resolve(strict=True)
subprocess.run([cache / binary, '--check-native-plugin', plugin], check=True, timeout=30,
               env={key: value for key, value in os.environ.items() if key != 'GH_TOKEN'})
print(f'Loaded {plugin.name} with WaterMelon {revision}')
with open(os.environ['GITHUB_ENV'], 'a') as env:
    print(f'SMOKE_HOST={cache / binary}', file=env)
