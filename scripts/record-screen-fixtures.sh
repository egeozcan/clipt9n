#!/usr/bin/env bash
# Development tool: render the pages in tests/fixtures/screen/pages at 1x and 2x
# and record what Tesseract reads in them. Needs Chromium, Tesseract with eng,
# deu, tur and jpn, and the fonts named in the README next to the pages.
set -euo pipefail

cd "$(dirname "$0")/.."
browser="${CHROMIUM:-chromium}"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
mkdir "$work/shots"

for page in tests/fixtures/screen/pages/*.html; do
  name="$(basename "$page" .html)"
  width=900
  # Centred in a window of this width.
  [ "$name" = subs ] && width=820
  for scale in 1 2; do
    "$browser" --headless --disable-gpu --no-sandbox --hide-scrollbars \
      --user-data-dir="$work/profile" --default-background-color=FFFFFFFF \
      --force-device-scale-factor="$scale" --window-size="$width,640" \
      --screenshot="$work/shots/$name@$scale.png" "file://$PWD/$page" \
      >/dev/null 2>&1
  done
done

CLIPT9N_SCREEN_SHOTS="$work/shots" \
  cargo test --locked --lib screen_text::page_tests::record_pages -- --ignored --nocapture
# Fails if a page is read worse than before, but writes all texts and scores.
CLIPT9N_UPDATE_SCREEN_TEXTS=1 \
  cargo test --locked --lib screen_text::page_tests:: -- --nocapture
