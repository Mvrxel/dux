#!/usr/bin/env python3
"""Exercise the local dux server and terminal in a disposable profile."""

import argparse
import json
import os
import shutil
import subprocess
import sys
import time
import uuid
from http.client import HTTPConnection
from pathlib import Path
from tempfile import TemporaryDirectory, mkdtemp

ROOT = Path(__file__).resolve().parents[1]


def build():
    subprocess.run([sys.executable, "scripts/setup-opentui.py"], check=True)
    messages = subprocess.check_output(
        ["cargo", "build", "--locked", "-p", "dux", "--message-format=json-render-diagnostics"]
    )
    for line in messages.splitlines():
        artifact = json.loads(line)
        if artifact.get("executable") and artifact["target"]["name"] == "dux":
            return artifact["executable"]
    raise SystemExit("Cargo did not report a dux executable")


def wait_for(probe, description):
    deadline = time.monotonic() + 10
    while time.monotonic() < deadline:
        if probe():
            return
        time.sleep(0.05)
    raise SystemExit(f"Timed out waiting for {description}")


class Session:
    def __init__(self, home, output, screenshots):
        self.endpoint = home / "server.json"
        self.output = output
        self.screenshots = screenshots
        self.tmux = ["tmux", "-u", "-f", "/dev/null", "-S", str(home / "tmux")]
        self.terminal = None

    def log(self, message):
        print(message, flush=True)
        with (self.output / "actions.txt").open("a") as log:
            print(message, file=log)

    def launch(self, binary, cols, rows):
        self.log(f"Launch {binary} in {cols}x{rows}")
        subprocess.run([
            *self.tmux, "new-session", "-d", "-x", str(cols), "-y", str(rows),
            "env", f"DUX_HOME={self.endpoint.parent}", binary,
            ";", "set", "status", "off",
            ";", "set", "-as", "terminal-features", ",xterm*:RGB",
        ], check=True, timeout=10)
        if self.screenshots:
            self.terminal = subprocess.Popen([
                "xterm", "-title", "verify-dux", "-xrm", "XTerm*allowTitleOps: false",
                "-geometry", f"{cols}x{rows}", "-fa", "DejaVu Sans Mono", "-fs", "13",
                "-bg", "#111318", "-fg", "#eeeeee", "-b", "10",
                "-e", *self.tmux, "attach-session",
            ])
            wait_for(lambda: self.pane("list-clients"), "xterm to attach")
        self.capture("empty", "What should we work on?", "dux")
        if self.api("health") != "dux":
            raise SystemExit("Unexpected response from the dux health check")

    def pane(self, *args):
        return subprocess.check_output([*self.tmux, *args], text=True, timeout=5)

    def press(self, key):
        self.log(f"Press {key}")
        self.pane("send-keys", "--", key)

    def send(self, message):
        self.log(f"Send {message!r} in the chat")
        self.pane("send-keys", "-l", "--", message)
        self.pane("send-keys", "--", "Enter")

    def capture(self, name, *expected, absent=None):
        criteria = ", ".join(expected)
        if absent:
            criteria += f" and without {absent}"
        self.log(f"Capture {name} with {criteria}")
        text = ""

        def matches():
            nonlocal text
            text = self.pane("capture-pane", "-p")
            return all(part in text for part in expected) and (not absent or absent not in text)

        try:
            wait_for(matches, criteria)
        finally:
            if self.screenshots and text:
                time.sleep(0.1)
                text = self.pane("capture-pane", "-p")
            (self.output / f"{name}.txt").write_text(text)
            if self.screenshots and text:
                subprocess.run(
                    ["import", "-window", "verify-dux", self.output / f"{name}.png"],
                    check=True, timeout=5,
                )

    def api(self, path, payload=None, expected=200):
        endpoint = json.loads(self.endpoint.read_text())
        method = "POST" if payload is not None else "GET"
        headers = {"Authorization": f"Bearer {endpoint['token']}", "Content-Type": "application/json"}
        connection = HTTPConnection("127.0.0.1", endpoint["port"], timeout=5)
        try:
            body = json.dumps(payload) if payload is not None else None
            connection.request(method, f"/v1/{path}", body, headers)
            response = connection.getresponse()
            result = response.read().decode()
            self.log(f"{method} /v1/{path} → {response.status}")
            if response.status != expected:
                raise SystemExit(f"Expected HTTP {expected}, got {response.status}: {result}")
            return result
        finally:
            connection.close()

    def running(self):
        return subprocess.run(
            [*self.tmux, "has-session"], stderr=subprocess.DEVNULL, timeout=5
        ).returncode == 0

    def close(self):
        try:
            if self.running():
                self.pane("kill-server")
            if self.terminal:
                self.terminal.wait(timeout=5)
        finally:
            if self.endpoint.exists():
                self.api("stop", {}, expected=204)
                wait_for(lambda: not self.endpoint.exists(), "the private server to stop")


def workflow(session, plugin, task, allow, run_id=None):
    """Follows one task to a decision, through the chat when `run_id` names the run it will start."""
    chat = run_id is not None
    session.log(f"Start {plugin} workflow with {task!r}")
    if chat:
        session.send(task)
    else:
        space = json.loads(session.api("spaces", {"directory": str(ROOT), "name": "default"}))
        run_id = json.loads(session.api(f"spaces/{space['id']}/runs", {
            "task": task, "workflow": plugin, "request_id": str(uuid.uuid4()),
        }))["id"]
    path = f"runs/{run_id}"
    session.capture(f"{plugin}-pending", f"#{run_id}", "Approve it?")
    pending = json.loads(session.api(path))
    if (pending["task"], pending["workflow"]) != (task, plugin):
        raise SystemExit(f"Run #{run_id} is not the {plugin} task that was sent")
    session.api(f"{path}/handoff", expected=409)

    revised = ["Reviewer requested a verification step"] if plugin == "reviewed" else []
    session.press("C-t")
    session.capture(f"{plugin}-updates", "Task accepted", "▾", "Ctrl+T", *revised)
    session.press("C-t")
    session.press("C-o")
    session.capture(f"{plugin}-draft", "☐", "▾  handoff.md", "Ctrl+O")
    session.press("C-o")

    if plugin == "reviewed":
        session.press("F12")
        session.capture("performance", "FPS:")
        session.press("Right")
        session.capture("activity", "Latest updates", f"#{run_id}  Awaiting approval")
        session.press("Escape")
        session.capture("closed", "Approve it?", absent="Dev Tools")

    decision = "Approved" if allow else "Rejected"
    session.log(f"Decision for #{run_id} → {decision}")
    if chat:
        session.send("y" if allow else "n")
    else:
        session.api(f"{path}/decision", {"approval": pending["approval"], "allow": allow})
    session.capture(decision.lower(), f"#{run_id}", decision)
    result = session.api(f"{path}/handoff", expected=200 if allow else 409)
    if allow:
        (session.output / "handoff.md").write_text(result)
        if result != pending["draft"] or "Verify the result" not in result:
            raise SystemExit("Export did not match the reviewed draft with a verification step")


def spaces(session):
    session.press("C-p")
    session.capture("earlier", "#1", "released for export", "Ctrl+L latest")
    session.press("C-l")
    session.capture("latest", "#2", "Rejected")
    session.send("/space qa")
    session.capture("qa-empty", "qa", "What should we work on?")
    session.send("Check login; Test storage")
    session.capture("qa-running", "#3", "Check login")
    session.press("C-r")
    session.capture("steering", "Steering #3")
    session.send("Check Safari")
    session.capture("steered", "Check Safari", "Approve it?")
    session.press("C-o")
    session.capture("updated-draft", "☐ Check Safari")
    session.press("C-o")
    session.press("C-t")
    session.capture("qa-activity", "Activity", "Check Safari", "Ctrl+R")
    session.press("Escape")
    session.capture("qa-chat", "▸", "Ctrl+T", absent="Ctrl+R")
    session.send("/spaces")
    session.capture("spaces", "default", "● qa")
    session.send("default")
    session.capture("restored", "default", "#2", "Rejected")
    if "Check Safari" in session.pane("capture-pane", "-p"):
        raise SystemExit("A follow-up leaked into another space")


def code_mode(session):
    session.send("/space automation")
    session.capture("code-space", "automation", "What should we work on?")
    space = json.loads(session.api("spaces", {"directory": str(ROOT), "name": "automation"}))
    route = f"spaces/{space['id']}/code"

    def execute(source):
        return json.loads(session.api(route, {
            "op": "eval", "request_id": str(uuid.uuid4()), "source": source, "input": {},
        }))["id"]

    run = execute('const file = await fs.read("README.md"); return { project: file.path }')
    session.capture("code-result", f"#{run}", "README.md", "Completed")
    session.press("C-t")
    session.capture("code-activity", "Activity", "fs.read", "Call completed")
    session.press("Escape")
    session.capture("code-closed", "README.md", "Ctrl+T", absent="Activity")
    session.send("/calls")
    session.capture("code-calls", "fs.read", "CALL_ID")
    session.press("Escape")
    session.capture("code-inspected", "README.md", "Ctrl+T", absent="Activity")
    session.send("/save readme")
    session.capture("code-save", "Saved readme@1")
    session.press("Escape")
    session.capture("code-saved", "README.md", "Ctrl+T", absent="Activity")
    session.send("/run readme@1")
    session.capture("code-start", "Started #")
    session.press("Escape")
    session.capture("code-rerun", "Run readme@1", "README.md", "Completed")
    command = execute('return (await shell.exec("printf verified")).stdout')
    session.capture("code-approval", f"#{command}", "shell.exec", "printf verified", "Approve")
    session.send("y")
    session.capture("code-approved", "Completed", "verified", absent="printf verified")

    task = execute('await tasks.create({goal:"Check login"}); '
                   'return tasks.complete({summary:"Internal check passed", '
                   'reply:["Login works again.", "Safari passed too."]})')
    session.capture("task-replies", f"#{task}", "Login works again.", "Safari passed too.",
                    absent="Internal check passed")
    session.press("C-t")
    session.capture("task-activity", "Activity", "Check login", "Internal check passed")
    session.press("Escape")
    session.capture("task-closed", "Safari passed too.", absent="Internal check passed")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--text-only", action="store_true", help="skip PNGs and X11")
    parser.add_argument("--size", default="110x25", help="terminal COLSxROWS (default 110x25)")
    parser.add_argument("--press", nargs=2, action="append", metavar=("KEY", "EXPECT"),
                        help="replace the demo with a key and expected screen text, repeatable")
    parser.add_argument("--inside-xvfb", action="store_true", help=argparse.SUPPRESS)
    args = parser.parse_args()
    try:
        cols, rows = map(int, args.size.split("x"))
        if not (1 <= cols <= 240 and 1 <= rows <= 100):
            raise ValueError
    except ValueError:
        parser.error("use --size COLSxROWS up to 240x100")

    required = ["tmux"]
    if not args.text_only:
        required += ["xvfb-run", "Xvfb", "xauth", "xterm", "import"]
    missing = [tool for tool in required if not shutil.which(tool)]
    if missing:
        parser.error(f"Missing {', '.join(missing)}. See the verify-dux skill for setup.")
    if not args.text_only and not args.inside_xvfb:
        screen = f"-screen 0 {cols * 16 + 64}x{rows * 32 + 64}x24"
        os.execvp("xvfb-run", ["xvfb-run", "-a", "-s", screen,
                              sys.executable, *sys.argv, "--inside-xvfb"])

    os.chdir(ROOT)
    binary = build()
    (ROOT / "target").mkdir(exist_ok=True)
    output = Path(mkdtemp(prefix="verify-dux-", dir=ROOT / "target"))
    print(f"Evidence in {output}", flush=True)
    os.environ.pop("TMUX", None)
    os.environ.pop("TMUX_PANE", None)
    with TemporaryDirectory(prefix="dux-") as home:
        session = Session(Path(home), output, not args.text_only)
        try:
            session.launch(binary, cols, rows)
            if args.press:
                for index, (key, expected) in enumerate(args.press, 1):
                    session.press(key)
                    session.capture(f"step-{index}", expected)
            else:
                session.press("F2")
                session.capture("settings", "Theme", "Sunset", "Mode", "Chat width")
                session.press("Enter")
                session.capture("themes", "Choose theme", "Sunset ✓", "Type to filter")
                session.press("Down")
                session.capture("preview", "› Aurora", "Sunset ✓")
                session.press("Escape")
                session.capture("theme-restored", "Sunset", "Chat width", absent="Choose theme")
                session.press("Escape")
                session.capture("home", "What should we work on?", absent="Chat width")
                # The chat starts the first run of this fresh profile. Another client starts the second.
                workflow(session, "reviewed", "Keep tasks alive; Save work locally", True, run_id=1)
                workflow(session, "solo", "Skip this change; Remove a shortcut", False)
                spaces(session)
                if sys.platform == "linux":
                    code_mode(session)
            session.press("C-c")
            wait_for(lambda: not session.running(), "Ctrl+C to close dux")
        finally:
            session.close()
    print(f"Passed. Evidence in {output}")


if __name__ == "__main__":
    main()
