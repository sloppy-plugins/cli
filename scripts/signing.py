"""Developer ID signing and resumable notarization of standalone CLI installers."""

import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess
import sys

ROOT = Path(__file__).resolve().parents[1]
SETTINGS = json.loads((ROOT / 'release.json').read_text())


def run(*args, check=True):
    result = subprocess.run([str(a) for a in args], capture_output=True)
    if check and result.returncode:
        raise ValueError(f'{args[0]} failed: {result.stderr.decode(errors="replace").strip()}')
    return result


def keychain_args():
    keychain = os.environ.get('SLOPPY_SIGNING_KEYCHAIN')
    return ['--keychain', keychain] if keychain else []


def identity(installer=False):
    team = os.environ.get('SLOPPY_TEAM_ID', SETTINGS['team_id'])
    if team != SETTINGS['team_id']:
        raise ValueError('Signing team must match release.json')
    prefix = 'Developer ID Installer:' if installer else 'Developer ID Application:'
    selected = os.environ.get('SLOPPY_DEVELOPER_INSTALLER_CERT' if installer else 'SLOPPY_DEVELOPER_APPLICATION_CERT', '')
    command = ['security', 'find-identity', '-v']
    if not installer:
        command += ['-p', 'codesigning']
    if keychain_args():
        command += [keychain_args()[1]]
    entries = re.findall(r'([A-Fa-f0-9]{40}) "([^"]+)"', run(*command).stdout.decode())
    candidates = [(sha, name) for sha, name in entries if name.startswith(prefix) and name.endswith(f'({team})')
                  and (not selected or selected.upper() == sha.upper() or selected == name)]
    if len(candidates) != 1:
        raise ValueError(f'Expected one valid {prefix} identity with a private key for team {team}; found {len(candidates)}')
    sha, name = candidates[0]
    if installer and sum(n == name for _, n in entries) != 1:
        raise ValueError('Installer certificate names are duplicated; use a dedicated signing Keychain')
    return name if installer else sha


def signed():
    value = os.environ.get('SLOPPY_RELEASE', '0')
    if value not in {'0', '1'}:
        raise ValueError('SLOPPY_RELEASE must be 0 or 1')
    return value == '1'


def sign(path):
    run('xattr', '-drs', 'com.apple.quarantine', path)
    args = ['codesign', '--force', '--sign', identity() if signed() else '-', '--options', 'runtime']
    if signed():
        args += ['--timestamp', *keychain_args()]
    run(*args, path)
    run('codesign', '--verify', '--deep', '--strict', path)


def sign_installer(source, destination):
    if signed():
        run('productsign', '--sign', identity(True), *keychain_args(), '--timestamp', source, destination)
    else:
        import shutil
        shutil.copy2(source, destination)
        print('Development installer: unsigned. Use make release for distribution.')


def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def checksum(path):
    path.with_suffix('.pkg.sha256').write_text(f'{digest(path)}  {path.name}\n')


def save(path, data):
    path.parent.mkdir(parents=True, exist_ok=True)
    temporary = path.with_suffix('.tmp')
    temporary.write_text(json.dumps(data, indent=2) + '\n')
    temporary.replace(path)


def read_receipt(path):
    value = json.loads(path.read_text())
    if not all(value.get(key) for key in ('id', 'artifact', 'sha256', 'team_id', 'status')):
        raise ValueError('Invalid notarization receipt')
    if value['team_id'] != SETTINGS['team_id']:
        raise ValueError('Notarization receipt belongs to a different team')
    return value


def notary(*args):
    result = run('xcrun', 'notarytool', *args, '--keychain-profile', os.environ.get('SLOPPY_NOTARY_PROFILE', 'sloppy-notary'),
                 *keychain_args(), '--output-format', 'json', check=False)
    for output in (result.stdout, result.stderr):
        try:
            value = json.loads(output)
            if isinstance(value, dict):
                return value
        except ValueError:
            pass
    raise ValueError(f'Apple notarytool failed ({result.returncode}): {result.stderr.decode(errors="replace").strip()}')


def preflight(receipt):
    if receipt.exists():
        value = read_receipt(receipt)
        if not value.get('completed') and value['status'] not in {'Invalid', 'Rejected'}:
            raise ValueError(f'Submission {value["id"]} is unfinished; use make notary-finish before rebuilding')
    identity()
    identity(True)
    result = notary('history')
    if 'history' not in result:
        raise ValueError(f'Notarization credentials failed: {result.get("message", "Apple returned an error")}')
    if receipt.exists():
        previous = read_receipt(receipt)
        receipt.replace(receipt.with_name(receipt.stem + '-' + previous['id'] + '.json'))


def notarize(package, receipt):
    if receipt.exists():
        report = read_receipt(receipt)
        # Only the basename and digest matter: a saved CI artifact can be resumed on a fresh runner.
        if Path(report['artifact']).name != package.name or report['sha256'] != digest(package):
            raise ValueError('Installer differs from the saved submission; refusing to resubmit changed bytes')
    else:
        signature = run('pkgutil', '--check-signature', package).stdout.decode()
        if 'Developer ID Installer:' not in signature or f'({SETTINGS["team_id"]})' not in signature:
            raise ValueError('Notarization requires the signed Developer ID installer')
        result = notary('submit', package, '--no-wait')
        if not result.get('id'):
            raise ValueError(f'Apple did not return a submission ID: {result.get("message", "unknown error")}')
        report = dict(result, artifact=package.name, sha256=digest(package), team_id=SETTINGS['team_id'],
                      completed=False, status=result.get('status', 'In Progress'))
        save(receipt, report)
    if report.get('completed'):
        run('xcrun', 'stapler', 'validate', package)
        checksum(package)
        return
    if report['status'] not in {'Accepted', 'Invalid', 'Rejected'}:
        print(f'Waiting for Apple submission {report["id"]} (receipt: {receipt})', flush=True)
        result = notary('wait', report['id'], '--timeout', os.environ.get('SLOPPY_NOTARY_TIMEOUT', '30m'))
        report['status'] = result.get('status', report['status'])
        save(receipt, report)
    if report['status'] != 'Accepted':
        raise ValueError(f'Submission {report["id"]}: {report["status"]}. Resume with make notary-finish; use make notary-status or scripts/signing.py log for details.')
    run('xcrun', 'stapler', 'staple', package)
    report['sha256'] = digest(package)
    save(receipt, report)
    run('xcrun', 'stapler', 'validate', package)
    run('spctl', '--assess', '--type', 'install', '--verbose=2', package)
    checksum(package)
    report.update(completed=True)
    save(receipt, report)
    print(f'Notarized and stapled: {package}')


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('operation', choices=['preflight', 'notarize', 'status', 'log'])
    parser.add_argument('package', type=Path, nargs='?')
    parser.add_argument('--receipt', type=Path, required=True)
    args = parser.parse_args()
    try:
        if args.operation == 'preflight':
            preflight(args.receipt)
        elif args.operation == 'notarize':
            if not args.package:
                raise ValueError('Installer path required')
            notarize(args.package, args.receipt)
        else:
            report = read_receipt(args.receipt)
            result = notary('log' if args.operation == 'log' else 'info', report['id'])
            if args.operation == 'status' and result.get('status'):
                report['status'] = result['status']
                save(args.receipt, report)
            print(json.dumps(result, indent=2))
    except (ValueError, OSError, KeyError) as error:
        parser.exit(1, f'Signing: {error}\n')


if __name__ == '__main__':
    main()
