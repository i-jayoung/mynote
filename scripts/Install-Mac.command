#!/bin/bash
set -eu
cd "$(dirname "$0")"
if [[ "$(/usr/sbin/sysctl -n hw.optional.arm64 2>/dev/null || true)" == 1 ]]; then
  arch=arm64
  digest='@ARM@'
elif [[ "$(/usr/bin/uname -m)" == x86_64 && -n '@INTEL@' ]]; then
  arch=x86_64
  digest='@INTEL@'
else
  echo '此合集不支持当前 Mac，请下载对应架构的安装包。' >&2
  exit 1
fi
package="MyNote-@VERSION@-macos-$arch.pkg"
if ! printf '%s  %s\n' "$digest" "$package" | /usr/bin/shasum -a 256 -c -; then
  echo '安装包不完整或校验失败，请重新解压完整合集。' >&2
  exit 1
fi
/usr/bin/open "$package"
