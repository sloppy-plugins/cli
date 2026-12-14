"""Enforce that every local source/dependency belongs to this public repository."""

from pathlib import Path
import tomllib
import unittest

ROOT = Path(__file__).resolve().parents[1]


class SourceBoundaryTests(unittest.TestCase):
    def test_workspace_has_no_private_or_external_source_dependencies(self):
        workspace = tomllib.loads((ROOT / 'Cargo.toml').read_text())
        self.assertNotIn('crates/sloppy-service', workspace['workspace']['members'])
        for member in workspace['workspace']['members']:
            package = ROOT / member
            self.assertTrue(package.resolve().is_relative_to(ROOT.resolve()))
            manifest = tomllib.loads((package / 'Cargo.toml').read_text())
            for section in ['dependencies', 'dev-dependencies', 'build-dependencies']:
                for name, dependency in manifest.get(section, {}).items():
                    self.assertNotEqual(name, 'sloppy-service')
                    if isinstance(dependency, dict) and 'path' in dependency:
                        target = (package / dependency['path']).resolve()
                        self.assertTrue(target.is_relative_to(ROOT.resolve()), str(target))
                        self.assertTrue((target / 'Cargo.toml').is_file())
            for source in (package / 'src').rglob('*'):
                self.assertTrue(source.resolve().is_relative_to(ROOT.resolve()), str(source))
        for source in (ROOT / 'native/Sources').rglob('*'):
            self.assertTrue(source.resolve().is_relative_to(ROOT.resolve()), str(source))
        self.assertFalse((ROOT / 'native/Sources/SloppyAssistant').exists())


if __name__ == '__main__':
    unittest.main()
