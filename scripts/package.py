"""Package the standalone CLI and companion; no Sloppy.app inputs are accepted."""

import argparse
from pathlib import Path
import plistlib
import shutil
import tempfile
import tomllib

import signing

ROOT = Path(__file__).resolve().parents[1]


def package(binary_directory, output):
    version = tomllib.loads((ROOT / 'Cargo.toml').read_text())['workspace']['package']['version']
    output = output.resolve()
    output.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix='sloppy-cli-package-') as temporary:
        staging = Path(temporary)
        payload = staging / 'root'
        app = payload / 'Applications/Sloppy Plugins Management.app'
        (app / 'Contents/MacOS').mkdir(parents=True)
        (app / 'Contents/Resources').mkdir()
        shutil.copy2(binary_directory / 'SloppyPluginsManagement', app / 'Contents/MacOS/SloppyPluginsManagement')
        # A companion-specific icon is rendered from a system symbol; no receiver artwork is used.
        signing.run('sh', ROOT / 'scripts/swift.sh', 'swift', ROOT / 'scripts/icon.swift', app / 'Contents/Resources/Plugins.icns')
        info = dict(CFBundleExecutable='SloppyPluginsManagement', CFBundleIdentifier='dev.sloppy.plugins-management',
                    CFBundleName='Sloppy Plugins Management', CFBundleDisplayName='Sloppy Plugins Management',
                    CFBundleShortVersionString=version, CFBundleVersion=version, CFBundlePackageType='APPL',
                    CFBundleIconFile='Plugins.icns', LSMinimumSystemVersion='13.0', LSUIElement=False,
                    NSHighResolutionCapable=True, NSHumanReadableCopyright='Copyright © 2026 Marat Abdullin')
        (app / 'Contents/Info.plist').write_bytes(plistlib.dumps(info))
        binary = payload / 'usr/local/bin/sloppy'
        binary.parent.mkdir(parents=True)
        shutil.copy2(ROOT / 'target/release/sloppy', binary)
        signing.sign(app)
        signing.sign(binary)
        components = staging / 'components.plist'
        signing.run('pkgbuild', '--analyze', '--root', payload, components)
        entries = plistlib.loads(components.read_bytes())
        for entry in entries:
            entry.update(BundleIsRelocatable=False, BundleOverwriteAction='upgrade')
        components.write_bytes(plistlib.dumps(entries))
        unsigned = staging / 'unsigned.pkg'
        signing.run('pkgbuild', '--root', payload, '--component-plist', components, '--identifier', 'dev.sloppy.cli',
                    '--version', version, '--install-location', '/', unsigned)
        signing.sign_installer(unsigned, output)
    signing.checksum(output)
    print(f'Prepared {output}')


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--binary-directory', type=Path, required=True)
    parser.add_argument('--output', type=Path, required=True)
    args = parser.parse_args()
    try:
        package(args.binary_directory.resolve(), args.output)
    except (ValueError, OSError, KeyError) as error:
        parser.exit(1, f'Packaging: {error}\n')
