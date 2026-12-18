#!/bin/bash
# Tests the dashboard in a headless Chrome or Chromium. Set CHROME to pick one.
cd "$(dirname "$0")/.." || exit 1
cargo build --release -q || exit 1
browser=${CHROME:-}
for b in google-chrome chromium chromium-browser ~/.cache/ms-playwright/chromium_headless_shell-*/chrome-*/chrome-headless-shell; do
  [ -n "$browser" ] && break
  command -v "$b" > /dev/null && browser=$(command -v "$b")
done
[ -n "$browser" ] || { echo "No Chrome or Chromium found. Set CHROME to one." >&2; exit 1; }
exec node tests/ui.mjs "$browser" target/release/slowfinder
