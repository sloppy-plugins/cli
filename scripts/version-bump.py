"""Bump the shared CLI/companion release version and Cargo's local package records."""

import argparse
from pathlib import Path
import re
import subprocess
import tomllib

ROOT = Path(__file__).resolve().parents[1]
STABLE = r'(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)'


def numbers(version):
    if not isinstance(version, str) or not re.fullmatch(STABLE, version):
        raise ValueError(f'Expected a stable X.Y.Z version, received {version!r}')
    return tuple(map(int, version.split('.')))


def workspace_members(root, manifest):
    names = set()
    for member in manifest['workspace']['members']:
        directory = (root / member).resolve()
        if not directory.is_relative_to(root.resolve()):
            raise ValueError(f'Workspace member escapes the CLI repository: {member}')
        package = tomllib.loads((directory / 'Cargo.toml').read_text())['package']
        if package.get('version') != {'workspace': True}:
            raise ValueError(f'{member} must inherit version.workspace = true')
        if package['name'] in names:
            raise ValueError(f'Duplicate workspace package: {package["name"]}')
        names.add(package['name'])
    return names


def check_lock(lock, members, version):
    local = [p for p in lock['package'] if p['name'] in members and not p.get('source')]
    if {p['name'] for p in local} != members or any(p['version'] != version for p in local):
        raise ValueError('Workspace and lockfile versions differ; synchronize Cargo.lock first')


def dependencies(lock, members):
    return [p for p in lock['package'] if p['name'] not in members or p.get('source')]


def bump_version(root=ROOT, part='patch', version=None, *, toolchain):
    root = Path(root)
    manifest_path, lock_path = root / 'Cargo.toml', root / 'Cargo.lock'
    original_manifest, original_lock = manifest_path.read_bytes(), lock_path.read_bytes()
    manifest, lock = tomllib.loads(original_manifest.decode()), tomllib.loads(original_lock.decode())
    current = manifest['workspace']['package']['version']
    previous = numbers(current)
    if version is None:
        components = list(previous)
        index = ('major', 'minor', 'patch').index(part)
        components[index] += 1
        components[index + 1:] = [0] * (2 - index)
        version = '.'.join(map(str, components))
    if numbers(version) <= previous:
        raise ValueError(f'New version {version} must be greater than {current}')
    members = workspace_members(root, manifest)
    check_lock(lock, members, current)
    text, count = re.subn(
        r'(?ms)(^\[workspace\.package\][ \t]*\r?\n.*?^version[ \t]*=[ \t]*")[^"]+(\")',
        lambda match: match[1] + version + match[2], original_manifest.decode(), count=1)
    if count != 1:
        raise ValueError('Expected version = "X.Y.Z" in [workspace.package]')
    try:
        manifest_path.write_bytes(text.encode())
        result = subprocess.run(['sh', str(ROOT / 'scripts/cargo.sh'), toolchain, 'update', '--workspace', '--offline'],
                                cwd=root, capture_output=True, text=True)
        if result.returncode:
            raise ValueError('Could not update workspace versions: ' + (result.stderr.strip() or result.stdout.strip()))
        updated = tomllib.loads(lock_path.read_text())
        check_lock(updated, members, version)
        if dependencies(updated, members) != dependencies(lock, members):
            raise ValueError('Cargo changed dependency records; refusing a version-only bump')
    except BaseException:
        manifest_path.write_bytes(original_manifest)
        lock_path.write_bytes(original_lock)
        raise
    return current, version


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--part', choices=['patch', 'minor', 'major'], default='patch')
    parser.add_argument('--version')
    parser.add_argument('--toolchain', required=True)
    args = parser.parse_args()
    try:
        old, new = bump_version(part=args.part, version=args.version, toolchain=args.toolchain)
        print(f'CLI and companion version: {old} → {new}. Review Cargo.toml and Cargo.lock before committing.')
    except (ValueError, KeyError, OSError) as error:
        parser.exit(1, f'Version bump: {error}\n')
