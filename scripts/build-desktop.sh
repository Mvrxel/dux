#!/bin/sh
set -eu
cd "$(dirname "$0")/.."
python3 scripts/setup-opentui.py
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$PWD/target}"
cargo build --locked -p dux "$@"
cargo build --locked --manifest-path packages/desktop/Cargo.toml "$@"
