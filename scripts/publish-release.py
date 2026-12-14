"""Publish the two verified installers in this public repository; no cross-repository token."""

import argparse
import hashlib
import json
from pathlib import Path
import re
import subprocess
import tomllib

ROOT = Path(__file__).resolve().parents[1]
REPOSITORY = json.loads((ROOT / 'release.json').read_text())['repository']


def run(*args):
    result = subprocess.run([str(a) for a in args], capture_output=True, text=True)
    if result.returncode:
        raise ValueError(f'{args[0]} failed: {result.stderr.strip()}')
    return result.stdout


def artifacts(directory, tag):
    version = tomllib.loads((ROOT / 'Cargo.toml').read_text())['workspace']['package']['version']
    if tag != 'v' + version or not re.fullmatch(r'v\d+\.\d+\.\d+', tag):
        raise ValueError('Tag must match the stable workspace version')
    assets = []
    for arch in ['arm64', 'x86_64']:
        package = directory / f'sloppy-cli-{version}-macos-{arch}.pkg'
        checksum = package.with_suffix('.pkg.sha256')
        expected = f'{hashlib.sha256(package.read_bytes()).hexdigest()}  {package.name}\n'
        if checksum.read_text() != expected:
            raise ValueError(f'{arch} checksum differs')
        assets += [package, checksum]
    return assets


def publish(directory, tag):
    assets = artifacts(directory, tag)
    if json.loads(run('gh', 'repo', 'view', REPOSITORY, '--json', 'isPrivate'))['isPrivate']:
        raise ValueError('CLI release repository must be public')
    result = subprocess.run(['gh', 'release', 'view', tag, '--repo', REPOSITORY, '--json', 'isDraft'], capture_output=True, text=True)
    if result.returncode:
        run('gh', 'release', 'create', tag, '--repo', REPOSITORY, '--verify-tag', '--draft', '--title', 'Sloppy CLI ' + tag[1:],
            '--notes', 'Signed and notarized CLI and Plugins Management installers. Sloppy.app is installed separately. See the installation and pairing instructions in README.md.')
    elif not json.loads(result.stdout)['isDraft']:
        raise ValueError('This release is already public; published installers are immutable. Bump the version.')
    run('gh', 'release', 'upload', tag, '--repo', REPOSITORY, '--clobber', *assets)
    run('gh', 'release', 'edit', tag, '--repo', REPOSITORY, '--draft=false', '--latest')
    print(f'Published https://github.com/{REPOSITORY}/releases/tag/{tag}')


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('tag')
    parser.add_argument('--directory', type=Path, default=ROOT / 'dist')
    args = parser.parse_args()
    try:
        publish(args.directory, args.tag)
    except (ValueError, KeyError, OSError) as error:
        parser.exit(1, f'Release publication: {error}\n')
