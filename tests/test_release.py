import hashlib
import importlib.util
from pathlib import Path
import tempfile
import unittest

spec = importlib.util.spec_from_file_location('release', Path(__file__).resolve().parents[1] / 'scripts/verify-release.py')
release = importlib.util.module_from_spec(spec)
spec.loader.exec_module(release)


class ReleaseTests(unittest.TestCase):
    def test_checksum_and_version_bind_the_exact_artifact(self):
        with tempfile.TemporaryDirectory() as temporary:
            package = Path(temporary) / 'sloppy-cli-0.1.0-macos-arm64.pkg'
            package.write_bytes(b'fixture')
            package.with_suffix('.pkg.sha256').write_text(f'{hashlib.sha256(package.read_bytes()).hexdigest()}  {package.name}\n')
            self.assertEqual(release.package_identity(package, '0.1.0'), ('0.1.0', 'arm64'))
            with self.assertRaises(ValueError):
                release.package_identity(package, '0.2.0')
            package.write_bytes(b'changed')
            with self.assertRaisesRegex(ValueError, 'checksum'):
                release.package_identity(package)

    def test_unexpected_asset_names_are_rejected(self):
        for name in ('sloppy-cli-latest-macos-arm64.pkg', 'Sloppy.app', 'sloppy-cli-0.1.0-macos-any.pkg'):
            with self.subTest(name=name), self.assertRaises(ValueError):
                release.package_identity(Path(name))


if __name__ == '__main__':
    unittest.main()
