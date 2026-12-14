#!/bin/bash
set -euo pipefail
cd "$(dirname "$0")/.."
if [[ "$(uname -s)" != Darwin ]]; then
  echo "Build the macOS installer on a Mac with Rust and Xcode command line tools." >&2
  exit 1
fi
id="$(cargo pkgid --locked -p mynote)"
version="${id##*@}"
display="V${version%%-*}"
host="$(uname -m)"
arch="${1:-$host}"
case "$arch" in
  arm64) target=aarch64-apple-darwin ;;
  x86_64) target=x86_64-apple-darwin ;;
  *) echo "Unsupported macOS architecture: $arch" >&2; exit 1 ;;
esac
mkdir -p target dist
stage="$(mktemp -d "$PWD/target/pkg.XXXXXXXX")"
trap 'rm -rf -- "$stage"' EXIT
out="$PWD/dist/MyNote-$version-macos-$arch.pkg"
rustc --edition=2024 --test scripts/installer_assets.rs -o "$stage/version-tests"
"$stage/version-tests"
rustc --edition=2024 -O scripts/installer_assets.rs -o "$stage/assets"
build="$("$stage/assets" "$version" "$stage/MyNote.iconset")"
cargo test --locked --workspace
if [[ "$host" == "$arch" ]]; then
  cargo build --locked --release -p mynote -p mynote-mcp
  binaries=target/release
else
  export SDKROOT="$(xcrun --sdk macosx --show-sdk-path)"
  cargo build --locked --release --target "$target" -p mynote -p mynote-mcp
  binaries="target/$target/release"
fi
bundle="$stage/root/Applications/MyNote.app"
contents="$bundle/Contents"
mkdir -p "$contents/MacOS" "$contents/Resources/docs" "$stage/resources" "$stage/packages"
for file in mynote mynote-mcp; do
  lipo "$binaries/$file" -verify_arch "$arch"
  install -m 755 "$binaries/$file" "$contents/MacOS/$file"
done
cp docs/{SECURITY,SYNC_PROTOCOL,CLOUD_DEPLOYMENT,VALIDATION,API_AND_MCP,V0.4.0,UPDATES}.md "$contents/Resources/docs/"
iconutil -c icns "$stage/MyNote.iconset" -o "$contents/Resources/MyNote.icns"
cat >"$contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CFBundleName</key><string>MyNote</string>
<key>CFBundleDisplayName</key><string>MyNote</string>
<key>CFBundleExecutable</key><string>mynote</string>
<key>CFBundleIdentifier</key><string>app.mynote.desktop</string>
<key>CFBundlePackageType</key><string>APPL</string>
<key>CFBundleIconFile</key><string>MyNote</string>
<key>CFBundleShortVersionString</key><string>${version%%-*}</string>
<key>CFBundleVersion</key><string>$build</string>
<key>CFBundleGetInfoString</key><string>MyNote $display</string>
<key>NSHighResolutionCapable</key><true/>
</dict></plist>
PLIST
plutil -lint "$contents/Info.plist"
app_identity="${MYNOTE_APP_SIGN:-}"
pkg_identity="${MYNOTE_INSTALLER_SIGN:-}"
profile="${MYNOTE_NOTARY_PROFILE:-}"
if [[ -n "$app_identity$pkg_identity$profile" && ( -z "$app_identity" || -z "$pkg_identity" ) ]]; then
  echo "Provide both Developer ID Application and Developer ID Installer identities." >&2
  exit 1
fi
sign_code() {
  if [[ -n "$app_identity" ]]; then
    codesign --force --options runtime --timestamp --sign "$app_identity" "$1"
  else
    codesign --force --sign - "$1"
  fi
}
sign_code "$contents/MacOS/mynote-mcp"
sign_code "$bundle"
codesign --verify --deep --strict "$bundle"

# Only this application bundle belongs to the package. Never relocate into a backup.
cat >"$stage/components.plist" <<'PLIST'
<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><array><dict>
<key>RootRelativeBundlePath</key><string>Applications/MyNote.app</string>
<key>BundleIsRelocatable</key><false/>
<key>BundleIsVersionChecked</key><true/>
<key>BundleHasStrictIdentifier</key><true/>
<key>BundleOverwriteAction</key><string>upgrade</string>
</dict></array></plist>
PLIST
plutil -lint "$stage/components.plist"
pkgbuild --root "$stage/root" --component-plist "$stage/components.plist" \
  --identifier app.mynote.desktop.pkg --version "$build" --install-location / \
  "$stage/packages/MyNoteCore.pkg"
cat >"$stage/resources/welcome.html" <<HTML
<!DOCTYPE html><html lang="zh-CN"><meta charset="UTF-8">
<style>body{font:14px -apple-system;line-height:1.6}h1{font-size:21px}</style>
<h1>欢迎安装 MyNote</h1><p>版本 $display · $arch</p>
<p>安装向导会将 MyNote 和配套的 MCP 工具安装到“应用程序”文件夹。</p>
<p>请先保存笔记并退出 MyNote 和正在使用 MCP 的工具。升级会替换应用程序，保留笔记和个人设置。</p>
<p>点击“继续”开始。</p></html>
HTML
cat >"$stage/resources/finish.html" <<HTML
<!DOCTYPE html><html lang="zh-CN"><meta charset="UTF-8">
<style>body{font:14px -apple-system;line-height:1.6}</style>
<h2>MyNote $display 已安装</h2>
<p>在访达的“应用程序”中打开 MyNote。你可以直接使用本地笔记库。</p>
<p>打开“设置 → 账号与同步”，登录后自动同步云端笔记。原来的本地笔记不会上传。</p></html>
HTML
cat >"$stage/Distribution.xml" <<XML
<?xml version="1.0" encoding="UTF-8"?>
<installer-gui-script minSpecVersion="2">
  <title>MyNote $display</title>
  <welcome file="welcome.html" mime-type="text/html"/>
  <conclusion file="finish.html" mime-type="text/html"/>
  <options customize="never" require-scripts="false" hostArchitectures="$arch"/>
  <domains enable_anywhere="false" enable_currentUserHome="false" enable_localSystem="true"/>
  <choices-outline><line choice="desktop"/></choices-outline>
  <choice id="desktop" title="MyNote" visible="false">
    <pkg-ref id="app.mynote.desktop.pkg"/>
  </choice>
  <pkg-ref id="app.mynote.desktop.pkg" version="$build" onConclusion="none">MyNoteCore.pkg</pkg-ref>
  <pkg-ref id="app.mynote.desktop.pkg"><must-close><app id="app.mynote.desktop"/></must-close></pkg-ref>
</installer-gui-script>
XML
args=(--distribution "$stage/Distribution.xml" --resources "$stage/resources" --package-path "$stage/packages")
if [[ -n "$pkg_identity" ]]; then args+=(--sign "$pkg_identity" --timestamp); fi
productbuild "${args[@]}" "$stage/MyNote.pkg"
if [[ -n "$pkg_identity" ]]; then pkgutil --check-signature "$stage/MyNote.pkg"; fi
if [[ -n "$profile" ]]; then
  xcrun notarytool submit "$stage/MyNote.pkg" --keychain-profile "$profile" --wait
  xcrun stapler staple "$stage/MyNote.pkg"
  xcrun stapler validate "$stage/MyNote.pkg"
  spctl --assess --type install --verbose "$stage/MyNote.pkg"
else
  echo "Local test package only. No Apple notarization requested." >&2
fi
pkgutil --expand-full "$stage/MyNote.pkg" "$stage/expanded"
for file in mynote mynote-mcp; do
  extracted="$(find "$stage/expanded" -path "*/Applications/MyNote.app/Contents/MacOS/$file" -type f -print -quit)"
  cmp "$contents/MacOS/$file" "$extracted"
done
mv "$stage/MyNote.pkg" "$out"
(cd dist && shasum -a 256 "${out##*/}" > "${out##*/}.sha256")
portable="MyNote-$version-macos-$arch-portable.zip"
printf '%s\n' "$version macos-$arch" > "$contents/Resources/MyNote.portable"
sign_code "$bundle"
codesign --verify --deep --strict "$bundle"
ditto -c -k --keepParent "$bundle" "$stage/$portable"
if [[ -n "$profile" ]]; then
  xcrun notarytool submit "$stage/$portable" --keychain-profile "$profile" --wait
  xcrun stapler staple "$bundle"
  xcrun stapler validate "$bundle"
  ditto -c -k --keepParent "$bundle" "$stage/stapled.zip"
  mv "$stage/stapled.zip" "$stage/$portable"
fi
ditto -x -k "$stage/$portable" "$stage/check"
codesign --verify --deep --strict "$stage/check/MyNote.app"
cmp "$contents/Resources/MyNote.portable" "$stage/check/MyNote.app/Contents/Resources/MyNote.portable"
for file in mynote mynote-mcp; do
  cmp "$contents/MacOS/$file" "$stage/check/MyNote.app/Contents/MacOS/$file"
done
mv "$stage/$portable" "dist/$portable"
(cd dist && shasum -a 256 "$portable" > "$portable.sha256")
echo "$out"
