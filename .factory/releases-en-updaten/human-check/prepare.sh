#!/bin/bash
# Makes two test versions of Datadam (0.1.0 and 0.2.0) with a throwaway key, and serves them on this Mac only.
# Touches nothing outside the test folder. Stop it with Ctrl+C.
set -euo pipefail
REPO=/Users/suard/Code/datadam
COMMIT=${DATADAM_CHECK_COMMIT:-0347c8700174b98a327176ead787cceb3d105415}
DIR=${DATADAM_CHECK_DIR:-$HOME/datadam-check}
PORT=${DATADAM_CHECK_PORT:-8765}
if [ ! -d "$DIR/site" ]; then
  [ ! -e "$DIR" ] || { echo "$DIR exists but is not complete. Remove it and start again."; exit 1; }
  git clone -q --no-hardlinks "$REPO" "$DIR/source"
  cd "$DIR/source"
  git -c advice.detachedHead=false checkout -q "$COMMIT"
  export CARGO_TARGET_DIR="$DIR/target" CARGO_INCREMENTAL=0
  tool="$CARGO_TARGET_DIR/debug/datadam-release"
  echo "Building; this takes a few minutes."
  cargo build -q --locked -p datadam-release
  "$tool" keygen --out "$DIR/key" | tail -1 >> crates/datadam-infra/update-key.pub
  for version in 0.1.0 0.2.0; do
    sed -i '' "s/^version = \".*\"/version = \"$version\"/" Cargo.toml
    [ "$version" = 0.1.0 ] || printf '\n## %s\n\n- A test version, for trying the update.\n' "$version" >> CHANGELOG.md
    cargo build -q -p datadam-release
    DATADAM_UPDATE_URL="http://127.0.0.1:$PORT" MACOSX_DEPLOYMENT_TARGET=13.0 cargo build -q --release -p datadam
    "$tool" bundle --binary "$CARGO_TARGET_DIR/release/datadam" --out "$DIR/dist-$version" --test
    DATADAM_UPDATE_KEY=$(cat "$DIR/key/datadam-update.key") "$tool" sign --dist "$DIR/dist-$version"
  done
  mkdir -p "$DIR/new/latest/download" "$DIR/new/download/v0.2.0"
  cp "$DIR/dist-0.1.0/Datadam-0.1.0-macos-arm64.zip" "$DIR/new/"
  cp "$DIR/dist-0.2.0/datadam-macos-arm64.update" "$DIR/new/latest/download/"
  cp "$DIR/dist-0.2.0/Datadam-0.2.0-macos-arm64.zip" "$DIR/new/download/v0.2.0/"
  mv "$DIR/new" "$DIR/site"
fi
echo "Ready. Download: http://127.0.0.1:$PORT/Datadam-0.1.0-macos-arm64.zip"
echo "Leave this window open. Ctrl+C stops the server."
exec python3 -m http.server "$PORT" --bind 127.0.0.1 --directory "$DIR/site"
