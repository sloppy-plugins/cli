import hashlib
import importlib.util
import json
from pathlib import Path
import tempfile
import tomllib
import unittest
from unittest.mock import patch

ROOT = Path(__file__).resolve().parents[1]


def load(name):
    spec = importlib.util.spec_from_file_location(name.replace('-', '_'), ROOT / 'scripts' / (name + '.py'))
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


signing = load('signing')
resume = load('restore-notary')
publish = load('publish-release')


class SigningTests(unittest.TestCase):
    def submission(self, root):
        package = root / 'sloppy-cli-0.1.0-macos-arm64.pkg'
        package.write_bytes(b'signed installer')
        receipt = root / 'notary.json'
        signing.save(receipt, dict(id='45f40ae6-4dd2-49eb-a0d6-272b4c7c5054', artifact=package.name,
                                   sha256=signing.digest(package), team_id='Z6CZAP47V9', status='Accepted', completed=False))
        return package, receipt

    def test_resume_staples_the_same_submission_without_another_upload(self):
        with tempfile.TemporaryDirectory() as temporary:
            package, receipt = self.submission(Path(temporary))
            def tool(*args):
                if args[:3] == ('xcrun', 'stapler', 'staple'):
                    package.write_bytes(b'signed installer with ticket')
            with patch.object(signing, 'notary') as apple, patch.object(signing, 'run', side_effect=tool):
                signing.notarize(package, receipt)
                report = json.loads(receipt.read_text())
                self.assertTrue(report['completed'])
                self.assertEqual(report['sha256'], signing.digest(package))
                self.assertIn(signing.digest(package), package.with_suffix('.pkg.sha256').read_text())
                signing.notarize(package, receipt)
                apple.assert_not_called()

    def test_changed_bytes_and_unfinished_submission_cannot_be_overwritten(self):
        with tempfile.TemporaryDirectory() as temporary:
            package, receipt = self.submission(Path(temporary))
            with patch.object(signing, 'notary') as apple:
                with self.assertRaisesRegex(ValueError, 'unfinished'):
                    signing.preflight(receipt)
                package.write_bytes(b'different installer')
                with self.assertRaisesRegex(ValueError, 'differs'):
                    signing.notarize(package, receipt)
                apple.assert_not_called()

    def test_artifacts_from_a_fork_wrong_commit_or_pr_cannot_be_resumed(self):
        run = dict(path='.github/workflows/release.yml', head_sha='a' * 40,
                   head_repository={'full_name': 'sloppy-plugins/cli'}, event='push', status='completed')
        resume.validate(run, 'a' * 40)
        for change in [dict(head_sha='b' * 40), dict(event='pull_request'), dict(path='.github/workflows/check.yml'),
                       dict(head_repository={'full_name': 'example/cli'}), dict(status='in_progress')]:
            with self.subTest(change=change), self.assertRaises(ValueError):
                resume.validate({**run, **change}, 'a' * 40)

    def test_release_requires_both_architectures_and_exact_checksums(self):
        version = tomllib.loads((ROOT / "Cargo.toml").read_text())["workspace"]["package"]["version"]
        tag = "v" + version
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            with self.assertRaises(OSError):
                publish.artifacts(root, tag)
            for arch in ['arm64', 'x86_64']:
                package = root / f'sloppy-cli-{version}-macos-{arch}.pkg'
                package.write_bytes(arch.encode())
                package.with_suffix('.pkg.sha256').write_text(f'{hashlib.sha256(package.read_bytes()).hexdigest()}  {package.name}\n')
            self.assertEqual(len(publish.artifacts(root, tag)), 4)
            package.write_bytes(b'changed after verification')
            with self.assertRaisesRegex(ValueError, 'checksum'):
                publish.artifacts(root, tag)


if __name__ == '__main__':
    unittest.main()
