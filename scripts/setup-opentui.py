"""Install the OpenTUI release that matches the locked Rust bindings."""

import hashlib
import os
import subprocess
import tomllib
from io import BytesIO
from pathlib import Path
from tempfile import NamedTemporaryFile
from urllib.request import urlopen
from zipfile import ZipFile

ROOT = Path(__file__).resolve().parents[1]
RELEASE = "0.9.18"
ARCHIVES = {
    "x86_64-unknown-linux-gnu": ("linux-x64", "ccebd8979fd7c8eb1c24f106eb95265f2dfbab39e60dbcd4276f136d82c81e83"),
    "aarch64-unknown-linux-gnu": ("linux-arm64", "6622467ba8ac8310ffb8e545f83603b09fe435827477b483efc5ec5f2623c82c"),
    "x86_64-unknown-linux-musl": ("linux-x64-musl", "748c30ea9e8ba2b70685f39a87c68239d22ff3018d515fbaef32bf5f0382de66"),
    "aarch64-unknown-linux-musl": ("linux-arm64-musl", "d7bb29b80c3aa8c5e7bf202c6ecb7e3bc06be78710a518f09c5f46ae533d8d1e"),
    "x86_64-apple-darwin": ("darwin-x64", "f29c5a3dc4ee7ad86e421c12dc93e3225283980f73c75ee0286ac0d8a1bb0b98"),
    "aarch64-apple-darwin": ("darwin-arm64", "e74bc1f841cfeca95b7ca42530afeee2160b811a597988c579c082b1adfed24d"),
    "x86_64-pc-windows-msvc": ("windows-x64", "92cf1041e22471e77939a1ff0653d4f9b8efa19ecf224412505a5936621826d5"),
    "aarch64-pc-windows-msvc": ("windows-arm64", "53033e986c683a21e777e6f229135708c6c1160dd745b7b0d91d8784caa6755b"),
}


def install():
    if os.environ.get("OPENTUI_LIB_DIR"):
        return
    lock = tomllib.loads((ROOT / "Cargo.lock").read_text())
    version = next(p["version"] for p in lock["package"] if p["name"] == "opentui-sys")
    if version != RELEASE:
        raise SystemExit(f"Update OpenTUI native checksums for version {version}.")

    rust = subprocess.check_output(["rustc", "-vV"], text=True)
    host = next(line.split()[1] for line in rust.splitlines() if line.startswith("host:"))
    if host not in ARCHIVES:
        raise SystemExit(f"Set OPENTUI_LIB_DIR to the OpenTUI native library for {host}.")
    platform, digest = ARCHIVES[host]
    dest = ROOT / ".opentui"
    stamp = dest / ".sha256"
    library = "opentui-static.lib" if platform.startswith("windows") else "libopentui.a"
    if (
        (dest / library).is_file()
        and (dest / "opentui.h").is_file()
        and stamp.is_file()
        and stamp.read_text() == digest
    ):
        return

    filename = f"opentui-native-v{version}-{platform}.zip"
    cache = Path(os.getenv("XDG_CACHE_HOME", Path.home() / ".cache")) / "dux"
    archive = cache / filename
    cached = archive.is_file()
    if cached:
        data = archive.read_bytes()
    else:
        print(f"Downloading {filename}")
        url = f"https://github.com/anomalyco/opentui/releases/download/v{version}/{filename}"
        with urlopen(url, timeout=60) as response:
            data = response.read()
    if hashlib.sha256(data).hexdigest() != digest:
        raise SystemExit(f"SHA-256 mismatch for {filename}. Check the release and cache at {cache}.")

    if not cached:
        cache.mkdir(parents=True, exist_ok=True)
        with NamedTemporaryFile(dir=cache, delete=False) as tmp:
            tmp.write(data)
        Path(tmp.name).replace(archive)

    with ZipFile(BytesIO(data)) as bundle:
        bundle.extractall(dest)
    stamp.write_text(digest)


if __name__ == "__main__":
    install()
