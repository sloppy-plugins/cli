"""Verify a downloaded signed/notarized CLI installer without installing it."""

import argparse
import hashlib
import json
from pathlib import Path
import plistlib
import re
import subprocess
import tempfile
import xml.etree.ElementTree as ET

ROOT = Path(__file__).resolve().parents[1]


def command(*args):
    result = subprocess.run([str(arg) for arg in args], capture_output=True)
    if result.returncode:
        raise ValueError(f"{args[0]} failed: {result.stderr.decode(errors='replace').strip()}")
    return result


def package_identity(package, expected_version=None):
    match = re.fullmatch(r"sloppy-cli-(\d+\.\d+\.\d+)-macos-(arm64|x86_64)\.pkg", package.name)
    if not match or expected_version and match[1] != expected_version:
        raise ValueError("Installer name/version does not match the release")
    expected = f"{hashlib.sha256(package.read_bytes()).hexdigest()}  {package.name}\n"
    if package.with_suffix('.pkg.sha256').read_text() != expected:
        raise ValueError("Installer checksum does not match")
    return match[1], match[2]


def signed_code(path, team, architecture):
    command("codesign", "--verify", "--deep", "--strict", path)
    details = command("codesign", "--display", "--verbose=4", path).stderr.decode()
    flags = re.search(r"flags=0x([a-fA-F0-9]+)", details)
    if f"TeamIdentifier={team}" not in details or "Authority=Developer ID Application:" not in details:
        raise ValueError("Executable has the wrong signing identity")
    if not flags or not int(flags[1], 16) & 0x10000 or not re.search(r"^Timestamp=", details, re.MULTILINE):
        raise ValueError("Executable lacks hardened runtime or secure timestamp")
    claims = command("codesign", "--display", "--entitlements", "-", "--xml", path).stdout
    entitlements = plistlib.loads(claims) if claims.strip() else {}
    if entitlements.get("get-task-allow") or entitlements.get("com.apple.security.get-task-allow"):
        raise ValueError("Executable permits debugging")
    attrs = command("xattr", "-rs", path).stdout.decode()
    if any(line == "com.apple.quarantine" or line.endswith(": com.apple.quarantine") for line in attrs.splitlines()):
        raise ValueError("Executable contains quarantine metadata")
    binary = path / 'Contents/MacOS/SloppyPluginsManagement' if path.is_dir() else path
    if command("lipo", "-archs", binary).stdout.decode().split() != [architecture]:
        raise ValueError("Executable architecture does not match installer")


def verify(package, expected_version=None):
    settings = json.loads((ROOT / 'release.json').read_text())
    version, architecture = package_identity(package, expected_version)
    signature = command("pkgutil", "--check-signature", package).stdout.decode()
    if "Developer ID Installer:" not in signature or f"({settings['team_id']})" not in signature:
        raise ValueError("Installer has the wrong signing identity")
    command("xcrun", "stapler", "validate", package)
    command("spctl", "--assess", "--type", "install", "--verbose=2", package)
    with tempfile.TemporaryDirectory(prefix='sloppy-release-check-') as temporary:
        expanded = Path(temporary) / 'expanded'
        command("pkgutil", "--expand-full", package, expanded)
        payloads = list(expanded.glob('**/Payload'))
        if len(payloads) != 1:
            raise ValueError("Expected one installer payload")
        payload = payloads[0]
        apps = list(payload.glob('Applications/*.app'))
        if len(apps) != 1 or apps[0].name != settings['application']:
            raise ValueError("Installer must contain only the Plugins Management app")
        cli = payload / 'usr/local/bin' / settings['command']
        app = apps[0]
        for item in payload.rglob('*'):
            relative = item.relative_to(payload)
            if item.is_symlink() or item.is_file() and item != cli and not relative.is_relative_to(Path('Applications') / settings['application']):
                raise ValueError(f"Unexpected installer file: {relative}")
        identifiers = {ET.parse(file).getroot().get('identifier') for file in expanded.rglob('PackageInfo')}
        if identifiers != {settings['installer_id']}:
            raise ValueError("Unexpected installer receipt identifier")
        info = plistlib.loads((app / 'Contents/Info.plist').read_bytes())
        if info.get('CFBundleIdentifier') != settings['bundle_id'] or info.get('CFBundleShortVersionString') != version or info.get('LSUIElement'):
            raise ValueError("Companion identity/version is incorrect")
        signed_code(cli, settings['team_id'], architecture)
        signed_code(app, settings['team_id'], architecture)
        binary = (app / 'Contents/MacOS/SloppyPluginsManagement').read_bytes()
        if any(flag in binary for flag in (b'--validate-management', b'--validate-menu', b'--bubble-catalog')):
            raise ValueError("Companion contains development entrypoints")
        if command(cli, '--version').stdout.decode().strip() != 'sloppy ' + version:
            raise ValueError("CLI version differs from release")
    print(f"Verified signed, notarized {version} installer for {architecture}: {package}")


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('package', type=Path)
    parser.add_argument('--version')
    args = parser.parse_args()
    try:
        verify(args.package.resolve(), args.version)
    except (ValueError, OSError, KeyError) as error:
        parser.exit(1, f"Release validation: {error}\n")
