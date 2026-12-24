#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")"
if [[ ${1:-} == --legacy ]]; then
    shift
    exec .venv/bin/python livesubs.py "$@"
fi
if ! command -v cargo >/dev/null && [[ -f "$HOME/.cargo/env" ]]; then
    source "$HOME/.cargo/env"
fi
if ! command -v cargo >/dev/null; then
    echo "Install Rust from https://rustup.rs/ to build LiveSubs, or use ./run.sh --legacy." >&2
    exit 1
fi
exec cargo run --quiet --locked --jobs "${CARGO_BUILD_JOBS:-3}" -- "$@"
