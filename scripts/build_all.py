import argparse
import hashlib
import json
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
PLATFORMS = {
    'windows-x64': ('windows-x64-Setup.exe', '@WINDOWS@'),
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


def artifacts(run_id, sha):
    files = api(f'actions/runs/{run_id}/artifacts')['artifacts']
    result = {}
    for platform in PLATFORMS:
        matches = [item for item in files if item['name'] == f'mynote-{platform}' and not item['expired']]
        if len(matches) != 1:
            return None
        item = matches[0]
        if (item['workflow_run']['head_sha'] != sha or item['workflow_run']['id'] != run_id
                or not re.fullmatch('sha256:[0-9a-f]{64}', item.get('digest') or '')):
            raise ValueError(f'{platform} 归档与本次构建不匹配')
        result[platform] = item
    return result


def build(sha, ref, native):
    workflow = f'actions/workflows/{WORKFLOW}'
    runs = api(f'{workflow}/runs?head_sha={sha}')['workflow_runs']
    pending = None
    for run in runs:
        if run['event'] not in ('push', 'workflow_dispatch') or run['head_sha'] != sha:
            continue
        if run['conclusion'] == 'success':
            files = artifacts(run['id'], sha)
            if files:
                print('复用已完成的构建：', run['html_url'])
                return run['id'], files
        elif run['status'] != 'completed' and pending is None:
            pending = run['id']
    if pending is None:
        if api(f'commits/{ref}')['sha'] != sha:
            raise ValueError('远端与本地提交不一致。请先同步 main，再重新打包。')
        args = ['-f', f'ref={ref}']
        if 'intel_host:' in output('git', 'show', f'{sha}:.github/workflows/{WORKFLOW}'):
            args += ['-F', f'inputs[intel_host]={str(not native).lower()}']
        pending = api(f'{workflow}/dispatches', *args)['workflow_run_id']
    print(f'等待三平台打包：https://github.com/{REPO}/actions/runs/{pending}')
    deadline = time.monotonic() + 7200
    previous = None
    while time.monotonic() < deadline:
        run = api(f'actions/runs/{pending}')
        if run['head_sha'] != sha or run['path'] != f'.github/workflows/{WORKFLOW}':
            raise ValueError('构建提交或工作流发生变化，已停止。')
        if run['status'] == 'completed':
            if run['conclusion'] == 'success':
                files = artifacts(pending, sha)
                if files:
                    return pending, files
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


def bundle(version, sha, run_id, archives, dist):
    label = f'MyNote-{version}-All-{sha[:8]}-{run_id}'
    dist.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=dist) as temp:
        stage = Path(temp)
        folder = stage / label
        folder.mkdir()
        replacements = {'@VERSION@': version}
        for platform, (suffix, token) in PLATFORMS.items():
            name = f'MyNote-{version}-{suffix}'
            replacements[token] = extract(archives[platform], name, folder)
            print('SHA-256 OK ', name)
        for name in ('Install-Windows.cmd', 'Install-Mac.command'):
            content = (ROOT / 'scripts' / name).read_text('utf-8')
            for token, value in replacements.items():
                content = content.replace(token, value)
            (folder / name).write_text(content, encoding='utf-8', newline='\r\n' if name.endswith('.cmd') else '\n')
            (folder / name).chmod(0o755)
        (folder / '安装说明.txt').write_text(
            f'MyNote {version}（含桌面应用与 MCP）\n请先完整解压，保存笔记并退出旧版。\n'
            'Windows x64：双击 Install-Windows.cmd。\nMac：双击 Install-Mac.command，自动选择芯片架构。\n'
            '也可直接选择对应的 Setup.exe 或 .pkg。校验值用于检查完整性，不代表操作系统签名或公证。\n'
            f'提交：{sha}\n构建：https://github.com/{REPO}/actions/runs/{run_id}\n', encoding='utf-8-sig')
        archive = stage / (label + '.zip')
        with ZipFile(archive, 'w') as result:
            for path in sorted(folder.iterdir()):
                entry = ZipInfo(f'{label}/{path.name}', time.localtime()[:6])
                entry.create_system = 3
                entry.external_attr = (0o100755 if path.suffix == '.command' else 0o100644) << 16
                with path.open('rb') as source, result.open(entry, 'w') as target:
                    shutil.copyfileobj(source, target)
        with ZipFile(archive) as result:
            if result.testzip() is not None:
                raise ValueError('合集读取校验失败')
        checksum = stage / (archive.name + '.sha256')
        checksum.write_text(f'{digest(archive)}  {archive.name}\n', encoding='ascii')
        for path in (archive, checksum):
            path.replace(dist / path.name)
        return dist / archive.name


def main():
    parser = argparse.ArgumentParser(description='一键生成 MyNote 离线安装合集，不发布')
    parser.add_argument('--tag', help='打包已有版本标签，例如 v0.4.3')
    parser.add_argument('--native', action='store_true', help='新构建使用原生 Apple Silicon 主机')
    args = parser.parse_args()
    if args.tag and not re.fullmatch(r'v\d+\.\d+\.\d+', args.tag):
        parser.error('标签应为 vX.Y.Z')
    if output('git', 'status', '--porcelain'):
        raise ValueError('工作区尚有未提交的改动。请先提交并推送，避免漏打包。')
    ref = args.tag or 'main'
    sha = output('git', 'rev-parse', '--verify', f'refs/tags/{ref}^{{commit}}' if args.tag else 'HEAD')
    version = tomllib.loads(output('git', 'show', f'{sha}:Cargo.toml'))['workspace']['package']['version']
    if not re.fullmatch(r'\d+\.\d+\.\d+', version) or (args.tag and args.tag != f'v{version}'):
        raise ValueError('版本号或标签不匹配')
    print(f'MyNote {version} · {sha[:8]} · 仅打包，不发布')
    run_id, files = build(sha, ref, args.native)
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
    result = bundle(version, sha, run_id, archives, ROOT / 'dist')
    print('打包完成，请完整解压：', result)


if __name__ == '__main__':
    try:
        main()
    except (OSError, subprocess.SubprocessError, ValueError, KeyError, BadZipFile) as error:
        sys.exit(f'打包失败：{error}')
