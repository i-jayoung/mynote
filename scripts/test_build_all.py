import hashlib
import io
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch
from zipfile import ZipFile, ZipInfo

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
            name = 'MyNote-0.4.4-' + suffix
            with ZipFile(archive, 'w') as package:
                package.writestr(name, platform)
                package.writestr(name + '.sha256', hashlib.sha256(platform.encode()).hexdigest() + '  ' + name)
                package.writestr('../outside', 'ignored')
                portable = f'MyNote-0.4.4-{platform}-portable.zip'
                data = self.portable(platform)
                package.writestr(portable, data)
                package.writestr(portable + '.sha256', hashlib.sha256(data).hexdigest() + '  ' + portable)

    @staticmethod
    def portable(platform):
        buffer = io.BytesIO()
        windows = platform.startswith('windows')
        arm = platform.endswith('arm64')
        with ZipFile(buffer, 'w') as package:
            marker = '' if windows else 'MyNote.app/Contents/Resources/'
            package.writestr(marker + 'MyNote.portable', '0.4.4 ' + platform)
            for name in ('mynote', 'mynote-mcp'):
                if windows:
                    header = b'MZ' + bytes(58) + (64).to_bytes(4,'little') + b'PE\0\0'
                    package.writestr(name + '.exe', header + (b'\x64\xaa' if arm else b'\x64\x86'))
                else:
                    entry = ZipInfo('MyNote.app/Contents/MacOS/' + name)
                    entry.external_attr = 0o100755 << 16
                    package.writestr(entry, b'\xcf\xfa\xed\xfe' + (b'\x0c' if arm else b'\x07') + b'\0\0\x01')
        return buffer.getvalue()

    def bundle(self):
        return build_all.bundle('0.4.4', 'b' * 40, 555, self.archives, self.dist)

    def test_complete_offline_kit(self):
        kit = self.bundle()
        self.assertTrue(kit.with_suffix('.zip.sha256').read_text().startswith(build_all.digest(kit)))
        with ZipFile(kit) as package:
            self.assertEqual(len(package.namelist()), 19)
            self.assertFalse((self.dist / 'outside').exists())
            mac = kit.stem + '/Install-Mac.command'
            windows = kit.stem + '/Install-Windows.cmd'
            self.assertEqual(package.getinfo(mac).external_attr >> 16, 0o100755)
            self.assertNotIn(b'\r', package.read(mac))
            self.assertIn(b'\r\n', package.read(windows))
            for platform in build_all.PLATFORMS:
                launcher = windows if platform.startswith('windows') else mac
                self.assertIn(hashlib.sha256(platform.encode()).hexdigest().encode(), package.read(launcher))
                self.assertIn(b'0.4.4', package.read(launcher))
        self.assertEqual(len(list(self.dist.iterdir())), 18)
        original = build_all.digest(kit)
        self.assertEqual(build_all.digest(self.bundle()), original)

    def test_daily_kit_contains_only_the_two_requested_platforms(self):
        names = ('macos-arm64', 'windows-x64')
        archives = {key: self.archives[key] for key in names}
        kit = build_all.bundle('0.4.4', 'b' * 40, 555, archives, self.dist, daily=True)
        self.assertIn('-Daily-', kit.name)
        with ZipFile(kit) as package:
            self.assertEqual(len(package.namelist()), 11)
            self.assertFalse(any('windows-arm64' in p or 'macos-x86_64' in p for p in package.namelist()))
            for name in ('Install-Mac.command', 'Install-Windows.cmd'):
                launcher = package.read(kit.stem + '/' + name)
                self.assertNotIn(b'@INTEL@', launcher)
                self.assertNotIn(b'@WINARM@', launcher)
            for key in names:
                self.assertIn(kit.stem + '/MyNote-0.4.4-' + key + '-portable.zip', package.namelist())

    def test_limited_release_is_version_specific(self):
        self.assertEqual(set(build_all.platforms('0.6.4')), {'windows-x64', 'macos-arm64'})
        self.assertEqual(build_all.platforms('0.6.5'), build_all.platforms('0.6.4'))
        self.assertEqual(set(build_all.platforms('0.6.6')), {'windows-x64', 'macos-arm64'})
        self.assertEqual(set(build_all.platforms('0.6.7')), {'windows-x64', 'macos-arm64'})
        self.assertEqual(set(build_all.platforms('0.6.8')), {'windows-x64', 'macos-arm64'})
        self.assertEqual(set(build_all.platforms('0.7.0')), {'windows-x64', 'macos-arm64'})
        self.assertEqual(set(build_all.platforms('0.7.3')), {'windows-x64', 'macos-arm64'})
        self.assertEqual(set(build_all.platforms('0.7.2')), {'windows-x64', 'macos-arm64'})
        self.assertEqual(set(build_all.platforms('0.7.1')), {'windows-x64', 'macos-arm64'})
        self.assertEqual(set(build_all.platforms('0.6.9')), {'windows-x64', 'macos-arm64'})
        for version in ('0.6.3', '0.6.10'):
            self.assertEqual(build_all.platforms(version), build_all.PLATFORMS)

    def test_wrong_machine_rejected(self):
        for platform in build_all.PLATFORMS:
            path = self.root / 'invalid.zip'
            arm = platform.endswith('arm64')
            if platform.startswith('windows'):
                correct, wrong = (b'\x64\xaa', b'\x64\x86') if arm else (b'\x64\x86', b'\x64\xaa')
            else:
                correct, wrong = (b'\x0c\0\0\x01', b'\x07\0\0\x01') if arm else (b'\x07\0\0\x01', b'\x0c\0\0\x01')
            with ZipFile(io.BytesIO(self.portable(platform))) as original, ZipFile(path, 'w') as changed:
                for item in original.infolist():
                    data = original.read(item)
                    changed.writestr(item, data.replace(correct, wrong) if 'mynote-mcp' in item.filename else data)
            with self.assertRaisesRegex(ValueError, 'mynote-mcp'):
                build_all.verify_portable(path, platform, '0.4.4')

    def test_missing_or_corrupt_package_preserves_previous_zip(self):
        kit = self.bundle()
        original = build_all.digest(kit)
        for corrupt in (False, True):
            name = 'MyNote-0.4.4-macos-arm64.pkg'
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
            build_all.artifacts(555, 'expected', build_all.PLATFORMS)


if __name__ == '__main__':
    unittest.main()
