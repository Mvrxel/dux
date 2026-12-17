import json
import subprocess
import sys
from pathlib import Path

root = Path(__file__).resolve().parents[1]


def changed(*paths):
    return subprocess.check_output(
        ["git", "status", "--porcelain", "--untracked-files=all", "--", *paths],
        cwd=root,
    )


event = json.load(sys.stdin)
command = ["./check.sh"]
if changed(":(glob)**/Cargo.toml", "Cargo.lock", "deny.toml", "scripts/setup-opentui.py"):
    command.append("--deps")
elif not changed(
    "*.rs",
    ":(glob)**/clippy.toml",
    "check.sh",
    "scripts/check-workspace.py",
    ".cargo",
    "rust-toolchain*",
):
    sys.exit(0)

try:
    subprocess.run(command, cwd=root, stdout=sys.stderr, check=True)
except (OSError, subprocess.CalledProcessError):
    failure = f"Rust checks failed. Run {' '.join(command)} to see the errors."
    if event["stop_hook_active"]:
        response = {"systemMessage": failure}
    else:
        response = {
            "decision": "block",
            "reason": failure + " Fix failures caused by your edits and recheck. "
            "Report unrelated failures without changing them.",
        }
    print(json.dumps(response))
