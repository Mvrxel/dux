"""Ensure every workspace member inherits the project's Rust lints."""

import json
import subprocess
import tomllib
from pathlib import Path

root = Path(__file__).resolve().parents[1]
metadata = subprocess.check_output(
    ["cargo", "metadata", "--locked", "--no-deps", "--format-version", "1"],
    cwd=root,
)
for package in json.loads(metadata)["packages"]:
    manifest = Path(package["manifest_path"])
    with manifest.open("rb") as file:
        settings = tomllib.load(file)
    if settings.get("lints", {}).get("workspace") is not True:
        raise SystemExit(f"{manifest}: add 'workspace = true' under [lints].")
