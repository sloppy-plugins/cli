"""Import only CLI Developer ID credentials into an ephemeral GitHub runner Keychain."""

import argparse
import base64
import hashlib
import json
import os
from pathlib import Path
import secrets
import shlex
import shutil
import subprocess
from urllib.request import urlopen

DIRECTORY = Path(os.environ.get('RUNNER_TEMP', '/tmp')) / 'sloppy-cli-signing'
STATE = DIRECTORY / 'state.json'
APPLE_CHAIN = 'https://www.apple.com/certificateauthority/DeveloperIDG2CA.cer'
APPLE_CHAIN_SHA256 = 'f16cd3c54c7f83cea4bf1a3e6a0819c8aaa8e4a1528fd144715f350643d2df3a'


def run(*args, check=True):
    result = subprocess.run([str(a) for a in args], capture_output=True, text=True)
    if check and result.returncode:
        # Do not include arguments: several contain credential material.
        raise ValueError(f'{args[0]} failed: {result.stderr.strip()}')
    return result


def install():
    if not os.environ.get('GITHUB_ACTIONS') or not os.environ.get('GITHUB_ENV'):
        raise ValueError('This helper is only for an ephemeral GitHub-hosted runner')
    DIRECTORY.mkdir(mode=0o700)
    keychain = DIRECTORY / 'release.keychain-db'
    previous = shlex.split(run('security', 'list-keychains', '-d', 'user').stdout)
    STATE.write_text(json.dumps({'keychain': str(keychain), 'previous': previous}))
    password = secrets.token_urlsafe(32)
    run('security', 'create-keychain', '-p', password, keychain)
    run('security', 'set-keychain-settings', '-lut', '21600', keychain)
    run('security', 'unlock-keychain', '-p', password, keychain)
    run('security', 'list-keychains', '-d', 'user', '-s', keychain, *previous)
    for name in ['APPLICATION', 'INSTALLER']:
        certificate = DIRECTORY / (name.lower() + '.p12')
        certificate.write_bytes(base64.b64decode(''.join(os.environ[f'{name}_P12_BASE64'].split()), validate=True))
        certificate.chmod(0o600)
        run('security', 'import', certificate, '-k', keychain, '-P', os.environ[f'{name}_P12_PASSWORD'],
            '-T', '/usr/bin/codesign', '-T', '/usr/bin/productsign')
        certificate.unlink()
    with urlopen(APPLE_CHAIN, timeout=30) as response:
        chain = response.read(65537)
    if hashlib.sha256(chain).hexdigest() != APPLE_CHAIN_SHA256:
        raise ValueError('Apple Developer ID G2 certificate checksum differs')
    public_certificate = DIRECTORY / 'DeveloperIDG2CA.cer'
    public_certificate.write_bytes(chain)
    run('security', 'import', public_certificate, '-k', keychain)
    run('security', 'set-key-partition-list', '-S', 'apple-tool:,apple:,codesign:', '-s', '-k', password, keychain)
    key = DIRECTORY / 'AuthKey.p8'
    key.write_text(os.environ['NOTARY_KEY_P8'])
    key.chmod(0o600)
    run('xcrun', 'notarytool', 'store-credentials', 'sloppy-notary', '--key', key,
        '--key-id', os.environ['NOTARY_KEY_ID'], '--issuer', os.environ['NOTARY_ISSUER_ID'], '--keychain', keychain)
    key.unlink()
    with Path(os.environ['GITHUB_ENV']).open('a') as output:
        output.write(f'SLOPPY_SIGNING_KEYCHAIN={keychain}\nSIGNING_KEYCHAIN={keychain}\n')
    print('CLI Developer ID credentials imported into a temporary Keychain.')


def cleanup():
    if STATE.exists():
        state = json.loads(STATE.read_text())
        run('security', 'list-keychains', '-d', 'user', '-s', *state['previous'], check=False)
        run('security', 'delete-keychain', state['keychain'], check=False)
    if DIRECTORY.exists():
        shutil.rmtree(DIRECTORY)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('operation', choices=['install', 'cleanup'])
    args = parser.parse_args()
    try:
        install() if args.operation == 'install' else cleanup()
    except (ValueError, KeyError, OSError) as error:
        parser.exit(1, f'CI signing setup: {error}\n')
