#!/bin/bash
# All tests, as `cargo test --workspace` runs them, but several test programs at
# the same time. That takes less than half the time:
#
#     scripts/test.sh
#
# TEST_PROGRAMS=2 runs two programs at a time instead of six.
set -euo pipefail

# Cargo starts this for each test program, in the right folder and with the right
# variables, such as those of .cargo/config.toml. It only writes down how.
if [ "${1-}" = --note ]; then
    shift
    note=$TEST_NOTES/$(printf %03d "$(find "$TEST_NOTES" -type f | wc -l)")
    { printf 'cd %q\n' "$PWD"; export -p; printf 'exec'; printf ' %q' "$@"; echo; } > "$note"
    exit
fi

# Runs one of them. All that it says comes at once, and only when it fails.
if [ "${1-}" = --run ]; then
    note=$2
    name=$(tail -1 "$note" | sed 's/^exec //; s/ .*//; s/.*\///; s/-[0-9a-f]*$//')
    start=$SECONDS
    code=0
    bash "$note" > "$note.out" 2>&1 || code=$?
    if [ $code != 0 ]; then
        { echo "=== $name failed ($code):"; cat "$note.out"; } > "$note.failed"
        cat "$note.failed"
    else
        echo "$name: $(sed -n 's/^test result: //p' "$note.out" | sed 's/; 0 measured.*//') ($((SECONDS - start)) s)"
    fi
    exit
fi

cd "$(dirname "$0")/.."
TEST_NOTES=$(mktemp -d)
export TEST_NOTES
trap 'rm -rf "$TEST_NOTES"' EXIT

# One test reads the licenses of all crates in the app, which is for a Mac. On a
# Mac they are all there already.
cargo fetch --locked --quiet --target aarch64-apple-darwin

note="target.'cfg(all())'.runner = ['bash', '$PWD/scripts/test.sh', '--note']"
cargo test --workspace --locked --tests --quiet --config "$note"

# What is in the documentation runs beside them.
{ cargo test --workspace --locked --doc --quiet > "$TEST_NOTES/doc.out" 2>&1 \
    || { echo "=== the documentation failed:"; cat "$TEST_NOTES/doc.out"; } | tee "$TEST_NOTES/doc.failed"; } &
printf '%s\0' "$TEST_NOTES"/[0-9][0-9][0-9] \
    | xargs -0 -n 1 -P "${TEST_PROGRAMS:-6}" bash scripts/test.sh --run
wait

ran=$(cat "$TEST_NOTES"/*.out | sed -n 's/^test result: .* \([0-9]*\) passed.*/\1/p' | paste -sd + - | bc)
if compgen -G "$TEST_NOTES/*.failed" > /dev/null; then
    echo "$ran tests passed, but not all"
    exit 1
fi
echo "All $ran tests passed"
