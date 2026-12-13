#!/usr/bin/env bash
# Puts one kaeawc tool from its GitHub release on PATH in CI, after checking the archive's SHA-256.
#
#   scripts/install-tool.sh <tool> <version> <sha256 of the x86_64-unknown-linux-musl archive>
set -euo pipefail

tool=$1 version=$2 sha256=$3
archive="$tool-x86_64-unknown-linux-musl-v$version.tar.gz"
curl --proto '=https' --tlsv1.2 -fsSL --retry 3 --max-time 60 -o "$RUNNER_TEMP/$archive" \
  "https://github.com/kaeawc/$tool/releases/download/v$version/$archive"
echo "$sha256  $RUNNER_TEMP/$archive" | sha256sum --check --quiet
tar -xzf "$RUNNER_TEMP/$archive" -C "$HOME/.cargo/bin" "$tool"
