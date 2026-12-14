import hashlib
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch
from zipfile import ZipFile

import build_all


class PackagingTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.dist = self.root / '安装 合集'
        self.archives = {}
        for platform, (suffix, _) in build_all.PLATFORMS.items():
            archive = self.root / (platform + '.zip')
            self.archives[platform] = archive
            name = 'MyNote-0.4.3-' + suffix
            with ZipFile(archive, 'w') as package:
                package.writestr(name, platform)
                package.writestr(name + '.sha256', hashlib.sha256(platform.encode()).hexdigest() + '  ' + name)
                package.writestr('../outside', 'ignored')

    def bundle(self):
        return build_all.bundle('0.4.3', 'b' * 40, 555, self.archives, self.dist)

    def test_complete_offline_kit(self):
        kit = self.bundle()
        self.assertTrue(kit.with_suffix('.zip.sha256').read_text().startswith(build_all.digest(kit)))
        with ZipFile(kit) as package:
            self.assertEqual(len(package.namelist()), 9)
            self.assertFalse((self.dist / 'outside').exists())
            mac = kit.stem + '/Install-Mac.command'
            windows = kit.stem + '/Install-Windows.cmd'
            self.assertEqual(package.getinfo(mac).external_attr >> 16, 0o100755)
            self.assertNotIn(b'\r', package.read(mac))
            self.assertIn(b'\r\n', package.read(windows))
            for platform in build_all.PLATFORMS:
                launcher = windows if platform.startswith('windows') else mac
                self.assertIn(hashlib.sha256(platform.encode()).hexdigest().encode(), package.read(launcher))
                self.assertIn(b'0.4.3', package.read(launcher))

    def test_missing_or_corrupt_package_preserves_previous_zip(self):
        kit = self.bundle()
        original = build_all.digest(kit)
        for corrupt in (False, True):
            name = 'MyNote-0.4.3-macos-arm64.pkg'
            with ZipFile(self.archives['macos-arm64'], 'w') as package:
                package.writestr(name, 'damaged')
                if corrupt:
                    package.writestr(name + '.sha256', '0' * 64 + '  ' + name)
            with self.assertRaises(ValueError):
                self.bundle()
            self.assertEqual(build_all.digest(kit), original)

    @patch('build_all.api')
    def test_wrong_commit_is_rejected(self, api):
        api.return_value = {'artifacts': [{'name': 'mynote-windows-x64', 'expired': False,
                                         'workflow_run': {'head_sha': 'other', 'id': 555}}]}
        with self.assertRaises(ValueError):
            build_all.artifacts(555, 'expected')


if __name__ == '__main__':
    unittest.main()
