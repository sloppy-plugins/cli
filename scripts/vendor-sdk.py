"""Refresh the small SDK setup bootstraps from an immutable public SDK commit."""

import argparse
import hashlib
import json
from pathlib import Path
import re
from urllib.request import urlopen

ROOT = Path(__file__).resolve().parents[1] / 'vendor/sdk'


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--check', action='store_true')
    parser.add_argument('--commit', help='Full public sloppy-plugins/sdk commit SHA')
    args = parser.parse_args()
    metadata = json.loads((ROOT / 'source.json').read_text())
    if args.check:
        for name, entry in metadata['files'].items():
            if hashlib.sha256((ROOT / name).read_bytes()).hexdigest() != entry['sha256']:
                parser.exit(1, f'SDK bootstrap changed: {name}; refresh from the pinned SDK commit\n')
        print('Pinned public SDK bootstrap checksums match.')
    elif args.commit and re.fullmatch('[a-f0-9]{40}', args.commit):
        downloads = {}
        for name, entry in metadata['files'].items():
            url = f'https://raw.githubusercontent.com/sloppy-plugins/sdk/{args.commit}/{entry["path"]}'
            with urlopen(url, timeout=30) as response:
                downloads[name] = response.read(2_000_001)
            if len(downloads[name]) > 2_000_000:
                parser.exit(1, 'Unexpected SDK source size\n')
        for name, content in downloads.items():
            (ROOT / name).write_bytes(content)
            metadata['files'][name]['sha256'] = hashlib.sha256(content).hexdigest()
        metadata['commit'] = args.commit
        (ROOT / 'source.json').write_text(json.dumps(metadata, indent=2) + '\n')
    else:
        parser.error('Choose --check or --commit FULL_PUBLIC_COMMIT_SHA')


if __name__ == '__main__':
    main()
