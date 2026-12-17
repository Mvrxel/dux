#!/bin/sh
set -eu
cd "$(dirname "$0")"

if [ "${1:-}" = "--deps" ]; then
    if [ ! -s deny.toml ]; then
        echo "Dependency checks require a nonempty deny.toml." >&2
        exit 1
    fi
    cargo deny --locked --all-features check advisories bans sources
fi

cargo fmt --all --check
python3 scripts/setup-opentui.py
cargo clippy --locked --all-targets --all-features -- -D warnings
cargo test --locked --all-features
