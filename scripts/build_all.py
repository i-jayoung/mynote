import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile
import time
from zipfile import BadZipFile, ZipFile, ZipInfo

if sys.version_info < (3, 11):
    sys.exit('Python 3.11+ is required.')
import tomllib

ROOT = Path(__file__).resolve().parents[1]
REPO = 'i-jayoung/mynote'
WORKFLOW = 'build-desktop.yml'
DAILY_WORKFLOW = 'build-daily.yml'
LIMITED_RELEASES = json.loads((ROOT / 'scripts/release-targets.json').read_text('utf-8'))
PLATFORMS = {
    'windows-x64': ('windows-x64-Setup.exe', '@WINDOWS@'),
    'windows-arm64': ('windows-arm64-Setup.exe', '@WINARM@'),
    'macos-arm64': ('macos-arm64.pkg', '@ARM@'),
    'macos-x86_64': ('macos-x86_64.pkg', '@INTEL@'),
}


def output(*command):
    return subprocess.check_output(command, cwd=ROOT, timeout=60).decode('utf-8').strip()


def api(endpoint, *args):
    for attempt in range(3):
        try:
            return json.loads(output('gh', 'api', '-H', 'X-GitHub-Api-Version: 2026-03-10',
                                     f'repos/{REPO}/{endpoint}', *args))
        except (subprocess.SubprocessError, json.JSONDecodeError):
            if args or attempt == 2:
                raise
            time.sleep(3)


def platforms(version):
    if version in LIMITED_RELEASES:
        return {key: PLATFORMS[key] for key in LIMITED_RELEASES[version]}
    if tuple(map(int, version.split('.'))) < (0, 4, 4):
        return {key: value for key, value in PLATFORMS.items() if key != 'windows-arm64'}
    return PLATFORMS


def artifacts(run_id, sha, targets):
    files = api(f'actions/runs/{run_id}/artifacts')['artifacts']
    result = {}
    for platform in targets:
        matches = [item for item in files if item['name'] == f'mynote-{platform}' and not item['expired']]
        if len(matches) != 1:
            return None
        item = matches[0]
        if (item['workflow_run']['head_sha'] != sha or item['workflow_run']['id'] != run_id
                or not re.fullmatch('sha256:[0-9a-f]{64}', item.get('digest') or '')):
            raise ValueError(f'{platform} 归档与本次构建不匹配')
        result[platform] = item
    return result


def build(sha, ref, native, targets, release=False, daily=False):
    filename = DAILY_WORKFLOW if daily else WORKFLOW
    workflow = f'actions/workflows/{filename}'
    runs = api(f'{workflow}/runs?head_sha={sha}')['workflow_runs']
    pending = None
    for run in runs:
        if run['event'] not in ('push', 'workflow_dispatch') or run['head_sha'] != sha:
            continue
        if release and (run['event'] != 'push' or run['head_branch'] != ref):
            continue
        if run['conclusion'] == 'success':
            files = artifacts(run['id'], sha, targets)
            if files:
                print('复用已完成的构建：', run['html_url'])
                return run['id'], files
        elif run['status'] != 'completed' and pending is None and (
                not daily or run['display_title'] == 'Daily desktop packages (both)'):
            pending = run['id']
        elif release and pending is None:
            pending = run['id']
    if pending is None:
        if release:
            raise ValueError('未找到标签构建，请检查标签和 Actions 后重试。')
        if api(f'commits/{ref}')['sha'] != sha:
            raise ValueError('远端与本地提交不一致。请先同步 main，再重新打包。')
        args = ['-f', f'ref={ref}']
        if daily:
            args += ['-f', 'inputs[platform]=both']
        if 'intel_host:' in output('git', 'show', f'{sha}:.github/workflows/{filename}'):
            args += ['-F', f'inputs[intel_host]={str(not native).lower()}']
        pending = api(f'{workflow}/dispatches', *args)['workflow_run_id']
    print(f'等待构建：https://github.com/{REPO}/actions/runs/{pending}')
    deadline = time.monotonic() + 7200
    previous = None
    while time.monotonic() < deadline:
        run = api(f'actions/runs/{pending}')
        if run['head_sha'] != sha or run['path'] != f'.github/workflows/{filename}':
            raise ValueError('构建提交或工作流发生变化，已停止。')
        if run['status'] == 'completed':
            if run['conclusion'] == 'success':
                files = artifacts(pending, sha, targets)
                if files:
                    return pending, files
            elif run['run_attempt'] < 5:
                jobs = api(f'actions/runs/{pending}/jobs')['jobs']
                failed = [job for job in jobs if job['conclusion'] != 'success']
                if failed and all(job['conclusion'] == 'cancelled' and any(
                        'not acquired by Runner' in item['message']
                        for item in api(f"check-runs/{job['id']}/annotations")) for job in failed):
                    print('构建机未分配，重试未完成的任务。')
                    output('gh', 'run', 'rerun', str(pending), '--failed', '-R', REPO)
                    time.sleep(30)
                    continue
            raise ValueError('构建未成功或缺少有效安装包，请查看构建链接。没有生成不完整合集。')
        jobs = api(f'actions/runs/{pending}/jobs')['jobs']
        status = ' | '.join(f"{job['name']}: {job['conclusion'] or job['status']}" for job in jobs)
        if status != previous:
            print(status)
            previous = status
        time.sleep(30)
    raise ValueError('等待超过两小时，重新运行即可接续。')


def digest(path):
    with path.open('rb') as stream:
        return hashlib.file_digest(stream, 'sha256').hexdigest()


def download(item, archive):
    expected = item['digest'].removeprefix('sha256:')
    if archive.is_file() and digest(archive) == expected:
        return
    for attempt in range(3):
        with tempfile.NamedTemporaryFile(dir=archive.parent, delete=False) as stream:
            part = Path(stream.name)
            try:
                subprocess.run(['gh', 'api', f"repos/{REPO}/actions/artifacts/{item['id']}/zip"],
                               cwd=ROOT, stdout=stream, timeout=240, check=True)
            except (subprocess.CalledProcessError, subprocess.TimeoutExpired):
                pass
        try:
            if digest(part) == expected:
                part.replace(archive)
                return
        finally:
            part.unlink(missing_ok=True)
        time.sleep(2 ** attempt)
    raise ValueError(f'{archive.name} 下载或 GitHub 归档校验失败，请重试')


def extract(archive, name, folder):
    with ZipFile(archive) as package:
        for entry, limit in ((name, 256 * 1024 * 1024), (name + '.sha256', 512)):
            if package.namelist().count(entry) != 1 or not 0 < package.getinfo(entry).file_size <= limit:
                raise ValueError(f'归档中缺少唯一有效文件：{entry}')
            with package.open(entry) as source, (folder / entry).open('xb') as target:
                shutil.copyfileobj(source, target)
    value = digest(folder / name)
    if (folder / (name + '.sha256')).read_text('ascii').strip() != f'{value}  {name}':
        raise ValueError(f'安装包校验失败：{name}')
    return value


def verify_portable(path, platform, version):
    windows = platform.startswith('windows-')
    arm = platform.endswith('arm64')
    prefix = '' if windows else 'MyNote.app/Contents/'
    marker = prefix + ('MyNote.portable' if windows else 'Resources/MyNote.portable')
    with ZipFile(path) as package:
        names = package.namelist()
        if (len(names) != len(set(names)) or sum(item.file_size for item in package.infolist()) > 512 * 1024**2
                or any(name.startswith('/') or '..' in name.split('/') or '\\' in name or ':' in name for name in names)
                or package.testzip() is not None):
            raise ValueError(f'便携包目录或内容无效：{platform}')
        if package.read(marker).decode('ascii').strip() != f'{version} {platform}':
            raise ValueError(f'便携版标记不符：{platform}')
        for program in ('mynote', 'mynote-mcp'):
            name = program + '.exe' if windows else prefix + 'MacOS/' + program
            with package.open(name) as stream:
                header = stream.read(4096)
            if windows:
                offset = int.from_bytes(header[60:64], 'little')
                expected = b'PE\0\0' + (b'\x64\xaa' if arm else b'\x64\x86')
                valid = header.startswith(b'MZ') and header[offset:offset+6] == expected
            else:
                expected = b'\xcf\xfa\xed\xfe' + (b'\x0c' if arm else b'\x07') + b'\0\0\x01'
                valid = header.startswith(expected) and package.getinfo(name).external_attr >> 16 & 0o111
            if not valid:
                raise ValueError(f'程序架构或执行权限不匹配：{platform} {name}')


def bundle(version, sha, run_id, archives, dist, daily=False):
    kind = 'Daily' if daily else 'Desktop' if version in LIMITED_RELEASES else 'All'
    label = f'MyNote-{version}-{kind}-{sha[:8]}-{run_id}'
    dist.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=dist) as temp:
        stage = Path(temp)
        folder = stage / label
        folder.mkdir()
        replacements = {'@VERSION@': version}
        targets = platforms(version)
        modern = tuple(map(int, version.split('.'))) >= (0, 4, 4)
        if daily:
            if not modern:
                raise ValueError('日常构建需要 v0.4.4 或更新版本')
            targets = {key: targets[key] for key in ('windows-x64', 'macos-arm64')}
        replacements['@INTEL@'] = ''
        replacements['@WINARM@'] = ''
        for platform, (suffix, token) in targets.items():
            name = f'MyNote-{version}-{suffix}'
            replacements[token] = extract(archives[platform], name, folder)
            print('SHA-256 OK ', name)
            if modern:
                portable = f'MyNote-{version}-{platform}-portable.zip'
                extract(archives[platform], portable, folder)
                verify_portable(folder / portable, platform, version)
                print('SHA-256 + 架构 OK ', portable)
        for name in ('Install-Windows.cmd', 'Install-Mac.command'):
            content = (ROOT / 'scripts' / name).read_text('utf-8')
            for token, value in replacements.items():
                content = content.replace(token, value)
            (folder / name).write_text(content, encoding='utf-8', newline='\r\n' if name.endswith('.cmd') else '\n')
            (folder / name).chmod(0o755)
        (folder / '安装说明.txt').write_text(
            f'MyNote {version}（含桌面应用与 MCP）\n请先完整解压，保存笔记并退出旧版。\n'
            '安装版：双击 Install-Windows.cmd 或 Install-Mac.command，自动选择架构。\n'
            + ('仅适用于 Windows x64 和 Mac Apple Silicon。\n' if len(targets) == 2 else '')
            + ('免安装：解压对应的 portable.zip，保留整个目录，直接运行 mynote.exe 或 MyNote.app。配置保存在用户目录。\n' if modern else '') +
            '也可直接选择对应的 Setup.exe 或 .pkg。校验值用于检查完整性，不代表操作系统签名或公证。\n'
            f'提交：{sha}\n构建：https://github.com/{REPO}/actions/runs/{run_id}\n', encoding='utf-8-sig')
        archive = stage / (label + '.zip')
        with ZipFile(archive, 'w') as result:
            for path in sorted(folder.iterdir()):
                entry = ZipInfo(f'{label}/{path.name}', (2026, 1, 1, 0, 0, 0))
                entry.create_system = 3
                entry.external_attr = (0o100755 if path.suffix == '.command' else 0o100644) << 16
                with path.open('rb') as source, result.open(entry, 'w') as target:
                    shutil.copyfileobj(source, target)
        with ZipFile(archive) as result:
            if result.testzip() is not None:
                raise ValueError('合集读取校验失败')
        checksum = stage / (archive.name + '.sha256')
        checksum.write_text(f'{digest(archive)}  {archive.name}\n', encoding='ascii')
        for path in (*folder.glob(f'MyNote-{version}-*'), archive, checksum):
            path.replace(dist / path.name)
        return dist / archive.name


def publish(version, sha, kit, powershell):
    tag = 'v' + version
    if api(f'commits/{tag}')['sha'] != sha:
        raise ValueError('远端标签已变更')
    log = output('git', 'show', f'{sha}:docs/CHANGELOG.md')
    section = log.split(f'## V{version}\n', 1)
    if len(section) != 2:
        raise ValueError('缺少当前版本更新说明')
    notes = section[1].split('\n## ', 1)[0].strip()
    if not 0 < len(notes) <= 2000:
        raise ValueError('更新说明必须为 1 至 2000 字')
    folder = kit.parent
    note_file = ROOT / 'target' / f'notes-{version}.txt'
    note_file.write_text(notes, encoding='utf-8')
    command = [powershell, '-NoProfile', '-File', 'scripts/Release-Desktop.ps1',
               '-Version', version, '-Notes', str(note_file), '-PackageDir', str(folder)]
    subprocess.run(command, cwd=ROOT, check=True)
    assets = [kit, kit.with_suffix('.zip.sha256')]
    for platform, (installer, _) in platforms(version).items():
        for suffix in (installer, platform + '-portable.zip'):
            path = folder / f'MyNote-{version}-{suffix}'
            assets.extend([path, path.with_suffix(path.suffix + '.sha256')])
    expected = {path.name: 'sha256:' + digest(path) for path in assets}
    release = next((item for item in api('releases?per_page=100') if item['tag_name'] == tag), None)
    if release is None:
        output('gh', 'release', 'create', tag, '--verify-tag', '--draft', '--title', 'MyNote ' + tag,
               '--notes-file', str(note_file), '-R', REPO)
        for _ in range(10):
            release = next((item for item in api('releases?per_page=100') if item['tag_name'] == tag), None)
            if release is not None:
                break
            time.sleep(2)
        if release is None:
            raise ValueError('已创建 GitHub 草稿但未能立即读取，请稍后重试')
    remote = {item['name']: item.get('digest') for item in release['assets']}
    if any(expected.get(name) != value or not value for name, value in remote.items()):
        raise ValueError('GitHub 已有不同内容，拒绝覆盖')
    for path in assets:
        if path.name not in remote:
            if not release['draft']:
                raise ValueError('不修改已发布的 GitHub Release')
            print('上传草稿：', path.name)
            subprocess.run(['gh', 'release', 'upload', tag, str(path), '-R', REPO], cwd=ROOT, check=True)
    checked = api(f"releases/{release['id']}")
    if checked['tag_name'] != tag or {item['name']: item.get('digest') for item in checked['assets']} != expected:
        raise ValueError('GitHub 上传摘要不匹配')
    if any('sha256:' + digest(path) != expected[path.name] for path in assets):
        raise ValueError('本地文件已变化，停止分发')
    subprocess.run([*command, '-Publish'], cwd=ROOT, check=True)
    subprocess.run(['node', 'scripts/publish-updates.mjs', 'verify', version], cwd=ROOT, check=True)
    if checked['draft']:
        output('gh', 'release', 'edit', tag, '--draft=false', '--latest', '--verify-tag', '-R', REPO)
    if api(f"releases/{release['id']}")['draft']:
        raise ValueError('生产更新已验证，但 GitHub 草稿尚未公开')
    print('生产与 GitHub 已发布：', checked['html_url'])


def main():
    parser = argparse.ArgumentParser(description='构建并核对 MyNote 离线安装合集，默认不发布')
    parser.add_argument('--tag', help='打包已有版本标签，例如 v0.4.3')
    parser.add_argument('--native', action='store_true', help='新构建使用原生 Apple Silicon 主机')
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument('--daily', action='store_true', help='只打包 main 的 Windows x64 和 Mac ARM64，不发布')
    mode.add_argument('--publish', action='store_true', help='仅在可信 Windows 发布机执行：发布当前版本标签')
    mode.add_argument('--release-only', action='store_true', help='只接受推送标签触发的构建')
    args = parser.parse_args()
    if args.daily and args.tag:
        parser.error('日常构建使用 main，不指定标签')
    if args.publish and args.tag:
        parser.error('发布只能使用当前版本，不能指定历史标签')
    if args.tag and not re.fullmatch(r'v\d+\.\d+\.\d+', args.tag):
        parser.error('标签应为 vX.Y.Z')
    if output('git', 'status', '--porcelain'):
        raise ValueError('工作区尚有未提交的改动。请先提交并推送，避免漏打包。')
    head = output('git', 'rev-parse', 'HEAD')
    current = tomllib.loads((ROOT / 'Cargo.toml').read_text('utf-8'))['workspace']['package']['version']
    tag = args.tag or f'v{current}'
    if not re.fullmatch(r'v\d+\.\d+\.\d+', tag):
        raise ValueError('只支持正式版本')
    tagged = not args.daily and bool(output('git', 'tag', '--list', tag))
    if args.tag and not tagged:
        raise ValueError('找不到指定的本地标签')
    if args.publish:
        powershell = shutil.which('pwsh')
        if os.name != 'nt' or not powershell or not shutil.which('node'):
            raise ValueError('需要 Windows 发布机、PowerShell 7.4+ 和 Node.js')
        if output('git', 'branch', '--show-current') != 'main' or api('commits/main')['sha'] != head:
            raise ValueError('请先同步本地和远端 main')
        if tag != f'v{current}' or not (Path(os.environ['LOCALAPPDATA']) / 'MyNote-Release/desktop-ed25519.dpapi').is_file():
            raise ValueError('只能发布当前版本，且需要本机已配置签名密钥')
        if not tagged:
            if output('git', 'ls-remote', 'origin', f'refs/tags/{tag}'):
                raise ValueError('请先执行 git fetch origin --tags，避免重复创建远端标签')
            output('git', 'tag', tag, head)
            tagged = True
    sha = output('git', 'rev-parse', '--verify', f'refs/tags/{tag}^{{commit}}') if tagged else head
    if tagged and sha != head and not args.tag:
        changed = output('git', 'diff', '--name-only', sha, head).splitlines()
        tooling = {'README.md', 'docs/RELEASE.md', 'docs/ARCHITECTURE.md', 'Build-All.cmd', 'Publish-All.cmd',
                   '.github/workflows/build-daily.yml', 'Build-Daily.cmd',
                   'scripts/build_all.py', 'scripts/test_build_all.py', 'scripts/Release-Desktop.ps1',
                   'scripts/publish-updates.mjs', 'scripts/publish-updates.test.mjs',
                   'scripts/Install-Windows.cmd', 'scripts/Install-Mac.command'}
        if not set(changed).issubset(tooling):
            if args.publish:
                raise ValueError('桌面或安装包源码已不同于标签，请先升级版本号')
            tagged, sha = False, head
    ref = tag if tagged else 'main'
    if args.publish:
        if output('git', 'remote', 'get-url', '--push', 'origin').removesuffix('.git') not in (
                f'https://github.com/{REPO}', f'git@github.com:{REPO}'):
            raise ValueError('origin 与目标仓库不一致')
        output('git', 'push', 'origin', f'refs/tags/{tag}')
        time.sleep(5)
    version = tomllib.loads(output('git', 'show', f'{sha}:Cargo.toml'))['workspace']['package']['version']
    if not re.fullmatch(r'\d+\.\d+\.\d+', version) or (args.tag and args.tag != f'v{version}'):
        raise ValueError('版本号或标签不匹配')
    print(f'MyNote {version} · {sha[:8]} ·', '生产分发' if args.publish else '仅打包，不发布')
    targets = ('windows-x64', 'macos-arm64') if args.daily else platforms(version)
    run_id, files = build(sha, ref, args.native, targets, args.publish or args.release_only, args.daily)
    cache = ROOT / 'target' / 'desktop-builds' / str(run_id)
    cache.mkdir(parents=True, exist_ok=True)
    archives = {}
    for platform, item in files.items():
        archive = cache / f'{platform}.zip'
        print('正在核对归档：', platform)
        release = ROOT / 'target' / 'desktop-release' / f'v{version}' / archive.name
        if not archive.exists() and release.is_file() and digest(release) == item['digest'].removeprefix('sha256:'):
            shutil.copyfile(release, archive)
        download(item, archive)
        archives[platform] = archive
    dest = ROOT / 'dist' / 'daily' if args.daily else ROOT / 'dist'
    result = bundle(version, sha, run_id, archives, dest / f'v{version}' / str(run_id), args.daily)
    print('打包完成，请完整解压：', result)
    if args.publish:
        publish(version, sha, result, powershell)
    if args.release_only:
        print(run_id)


if __name__ == '__main__':
    try:
        main()
    except (OSError, subprocess.SubprocessError, ValueError, KeyError, BadZipFile) as error:
        sys.exit(f'打包失败：{error}')
