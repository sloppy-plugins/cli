"""Restore notarization artifacts only from the same public release commit/workflow."""

import argparse
import json
from pathlib import Path
import subprocess

REPOSITORY = 'sloppy-plugins/cli'


def validate(run, commit):
    if (run.get('path', '').split('@')[0] != '.github/workflows/release.yml'
            or run.get('head_sha') != commit
            or run.get('head_repository', {}).get('full_name') != REPOSITORY
            or run.get('event') not in {'push', 'workflow_dispatch'}
            or run.get('status') != 'completed'):
        raise ValueError('Resume requires a completed release workflow run from this exact public source commit')


def restore(run_id, architecture):
    if not run_id.isdecimal():
        raise ValueError('Run ID must be numeric')
    run = json.loads(subprocess.check_output(['gh', 'api', f'repos/{REPOSITORY}/actions/runs/{run_id}']))
    commit = subprocess.check_output(['git', 'rev-parse', 'HEAD'], text=True).strip()
    validate(run, commit)
    subprocess.run(['gh', 'run', 'download', run_id, '--repo', REPOSITORY, '--name', f'notary-{architecture}', '--dir', 'dist'], check=True)
    receipt = Path('dist/notary') / (architecture + '.json')
    report = json.loads(receipt.read_text())
    package = Path('dist') / Path(report['artifact']).name
    if not package.is_file() or not package.name.endswith(f'-macos-{architecture}.pkg'):
        raise ValueError('Saved submission has the wrong package architecture')
    print(f'Restored submission {report["id"]} from matching release source {commit}')


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('run_id')
    parser.add_argument('architecture', choices=['arm64', 'x86_64'])
    args = parser.parse_args()
    try:
        restore(args.run_id, args.architecture)
    except (ValueError, KeyError, OSError, subprocess.CalledProcessError) as error:
        parser.exit(1, f'Notarization resume: {error}\n')
