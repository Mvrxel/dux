#!/bin/sh
set -eu
cd "$(dirname "$0")"

python3 scripts/check-workspace.py

if [ "${1:-}" = "--deps" ]; then
    if [ ! -s deny.toml ]; then
        echo "Dependency checks require a nonempty deny.toml." >&2
        exit 1
    fi
    cargo deny --workspace --locked --all-features check advisories bans sources
fi

cargo fmt --all --check
python3 scripts/setup-opentui.py
cargo clippy --workspace --locked --all-targets --all-features -- -D warnings
cargo test --workspace --locked --all-features
