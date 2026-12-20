#!/usr/bin/env bash
# Run from the repository root after building the target's release CLI.
set -euo pipefail
target=${1:?expected a Rust target triple}
case "$target" in
  x86_64-unknown-linux-gnu)  platform=linux-x64 ;;
  x86_64-unknown-linux-musl) platform=linux-x64-musl ;;
  aarch64-unknown-linux-gnu) platform=linux-arm64 ;;
  aarch64-apple-darwin)      platform=darwin-arm64 ;;
  x86_64-apple-darwin)       platform=darwin-x64 ;;
  x86_64-pc-windows-msvc)    platform=win32-x64 ;;
  *) echo "No npm package for $target" >&2; exit 1 ;;
esac

# Keep the installed packages and the launcher together for the Alpine run.
work=$(mktemp -d "$PWD/target/cli-check.XXXXXXXX")
trap 'rm -rf "$work"' EXIT
mkdir "$work/archive"
cp -R "packages/npm/$platform" "$work/platform"
cp -R packages/npm/meta "$work/meta"
cp scripts/release/smoke-cli.cjs examples/.fonts/NotoSansJP-Regular.otf examples/image/icon.png "$work/"
if [[ $platform == linux-x64 ]]; then
  cp target/blitz-only "$work/"
fi

cd "$work"
mkdir -p platform/bin
if [[ $platform == win32-x64 ]]; then
  cp "../$target/release/fulgur.exe" platform/bin/
  pwsh -NoProfile -Command '$ErrorActionPreference = "Stop"; Compress-Archive platform/bin/fulgur.exe cli.zip; Expand-Archive cli.zip archive -Force'
else
  cp "../$target/release/fulgur" platform/bin/
  tar -czf cli.tar.gz -C platform/bin fulgur
  tar -xzf cli.tar.gz -C archive
fi

version=$(node -p "require('./meta/package.json').version")
(cd platform && npm version "$version" --ignore-scripts --no-git-tag-version --allow-same-version)
npm pack --offline --ignore-scripts --silent ./platform ./meta
echo '{"private":true}' > package.json
npm install --offline --ignore-scripts --no-audit --no-fund --no-save ./*.tgz
if [[ $platform == linux-x64-musl ]]; then
  # Let the actual npm launcher detect musl. Alpine has no host font setup.
  docker run --rm --network none --user "$(id -u):$(id -g)" \
    -v "$PWD:/check" -w /check -e SOURCE_DATE_EPOCH node:24-alpine node smoke-cli.cjs
else
  node smoke-cli.cjs
fi
