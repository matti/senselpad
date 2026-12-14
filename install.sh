#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
BIN_SRC="${1:-$SCRIPT_DIR/target/release/senselpad}"
BIN_DST="${HOME}/.local/bin/senselpad"

if [[ ! -x "$BIN_SRC" ]]; then
    echo "ERROR: release binary not found at $BIN_SRC" >&2
    exit 1
fi

mkdir -p "$(dirname "$BIN_DST")"
install -m 0755 "$BIN_SRC" "$BIN_DST"
echo "Installed $BIN_DST"
echo "Run: senselpad"
echo "     senselpad web"
