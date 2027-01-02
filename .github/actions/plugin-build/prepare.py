"""Apply CI-only path overrides without changing the locked dependency versions."""

import json
import os
from pathlib import Path
import subprocess
import tomllib


host = Path(os.environ['HOST']).resolve(strict=True)
revision = subprocess.check_output(['git', '-C', host, 'rev-parse', 'HEAD'], text=True).strip()
manifest = tomllib.loads(Path('Cargo.toml').read_text())
lock = Path('Cargo.lock')
original = lock.read_text()
packages = tomllib.loads(original)['package']
url = 'https://github.com/BeeRealm/WaterMelon.git'
source = f'git+{url}?rev={revision}#{revision}'
config = []

# Include transitive dependencies (e.g. a second plugin using the same host).
# Changing a Git source to a path only removes its source line in Cargo.lock.
git_packages = [p for p in packages if p.get('source', '').startswith(f'git+{url}')]
if git_packages:
    pins = {dep.get('rev') for dep in manifest['dependencies'].values()
            if isinstance(dep, dict) and dep.get('git') == url}
    if pins != {revision}:
        raise SystemExit(f'Manifest host revisions {pins} do not match {revision}')
    config.append(f'[patch."{url}"]')
    for package in git_packages:
        if package['source'] != source:
            raise SystemExit(f"Host revision mismatch: {package['source']} vs {revision}")
        name = package['name']
        path = (host / 'crates' / name).resolve(strict=True)
        config.append(f'{name} = {{ path = {json.dumps(str(path))} }}')
    lock.write_text(original.replace(f'source = "{source}"\n', ''))
elif not any('path' in dep and Path(dep['path']).resolve().is_relative_to(host)
             for dep in manifest['dependencies'].values() if isinstance(dep, dict)):
    raise SystemExit('No pinned WaterMelon dependency found')

profile = os.environ['PRESET']
if profile not in ('development', 'release'):
    raise SystemExit('Unknown plugin build profile')
plugin = manifest['package']['name']
for name in [plugin] + [p['name'] for p in packages if p['name'].startswith('pumpkin-')]:
    config.append(f'[profile.release.package.{name}]')
    if profile == 'development':
        config.extend(['opt-level = 1', 'codegen-units = 256'])
    else:
        config.append('codegen-units = 128')

Path('.cargo').mkdir(exist_ok=True)
with Path('.cargo/config.toml').open('x') as file:
    file.write('\n' + '\n'.join(config) + '\n')

cache = Path(os.environ['CARGO_TARGET_DIR'])
cache.mkdir(parents=True, exist_ok=True)
previous = cache / f'last-host-{profile}'
old = previous.read_text().strip() if previous.exists() else 'cold'
with open(os.environ['GITHUB_STEP_SUMMARY'], 'a') as summary:
    print(f'### {plugin} ({profile})\nLast compiled host: `{old}` → `{revision}`', file=summary)
with open(os.environ['GITHUB_ENV'], 'a') as env:
    print(f'WATERMELON_REVISION={revision}', file=env)
    print(f'WATERMELON_LAST_HOST={previous}', file=env)
