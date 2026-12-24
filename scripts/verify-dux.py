#!/usr/bin/env python3
"""Exercise the local dux server and desktop or terminal in a disposable profile."""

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

from desktop_review import evidence, review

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
        if result := probe():
            return result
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

    def launch(self, binary, cols, rows, personal=False):
        mode = "Main" if personal else "project"
        self.log(f"Launch {binary} --tui in {mode} at {cols}x{rows}")
        subprocess.run([
            *self.tmux, "new-session", "-d", "-x", str(cols), "-y", str(rows),
            "env", f"DUX_HOME={self.endpoint.parent}", binary, "--tui", *([] if personal else ["."]),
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
        self.capture("main" if personal else "empty", "What should we work on?", "dux")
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

    def api(self, path, payload=None, expected=200, *, quiet=False, method=None):
        endpoint = json.loads(self.endpoint.read_text())
        method = method or ("POST" if payload is not None else "GET")
        headers = {"Authorization": f"Bearer {endpoint['token']}", "Content-Type": "application/json"}
        connection = HTTPConnection("127.0.0.1", endpoint["port"], timeout=5)
        try:
            body = json.dumps(payload) if payload is not None else None
            connection.request(method, f"/v1/{path}", body, headers)
            response = connection.getresponse()
            result = response.read().decode()
            if not quiet:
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
            self.stop_server()

    def stop_server(self):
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
    session.api("profile/approvals", {"approvals": "ask"}, method="PUT")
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


def desktop(binary, baseline):
    """Drive the default UI through Rune, then check the results on the server."""
    output = Path(mkdtemp(prefix="verify-dux-desktop-", dir=ROOT / "target"))
    print(f"Evidence in {output}", flush=True)
    # dux runs no commands inside its own profile, so the project lives beside it.
    with TemporaryDirectory(prefix="dux-") as home, TemporaryDirectory(prefix="dux-") as work:
        session = Session(Path(home), output, True)
        project = Path(work) / "atlas"
        project.mkdir()
        # The server resolves the folder picker's ~ at first launch.
        env = dict(os.environ, DUX_HOME=home, HOME=work)

        def capture(name, *keys, steps=(), size="1120x760", absent=(), at=1.1, personal=False):
            png = output / f"{name}.png"
            tree = output / f"{name}.json"
            args = [binary, *([] if personal else ["."]), "--size", size, "--snap", png, "--tree", tree]
            if steps:
                path = output / f"{name}.input.json"
                path.write_text(json.dumps(steps, indent=2))
                args.extend(["--script", path, "--at", str(at)])
            session.log(f"Capture {name} at {size} with {', '.join(keys)}")
            subprocess.run(args, cwd=project, env=env, check=True, timeout=30)
            snapshot = json.loads(tree.read_text())
            # Rune keeps outgoing controls in the tree until the last frame of the fade.
            visible = {e.get("key") for e in snapshot["elements"] if not e.get("exiting")}
            if not png.stat().st_size or not set(keys) <= visible:
                raise SystemExit(f"Missing desktop controls in {tree}: {set(keys) - visible}")
            if set(absent) & visible:
                raise SystemExit(f"Unexpected desktop controls in {tree}: {set(absent) & visible}")
            return snapshot

        def tap(key, at=0.1):
            return {"t": at, "type": "tap", "key": key}

        def write(text, at=0.21):
            return {"t": at, "type": "type", "text": text, "every": 0.002}

        def key(name, at):
            return {"t": at, "type": "key", "name": name}

        def check_composer():
            capture("commands", "command-list", "command-model", "command-work", "command-focus",
                    steps=[write("/")])
            capture("filtered", "command-focus", absent=["command-model", "command-work"],
                    steps=[tap("commands"), write("fo", 0.35)], size="390x620")
            capture("keyboard", "work-panel", "open-2", absent=["command-list"],
                    steps=[write("/"), key("Down", 0.35), key("Enter", 0.45)])
            result = capture("keyboard-return", "details", absent=["work-panel"], steps=[
                write("/work"), key("Enter", 0.34), key("Escape", 0.67), write("Back", 0.8)])
            if not any(e.get("key") == "composer" and e.get("text") == "Back"
                       for e in result["elements"]):
                raise SystemExit("Escape did not return typing to the composer")
            capture("focused", "latest", "toggle-1", steps=[
                tap("commands"), tap("command-focus", 0.35), write("1", 0.5), key("Enter", 0.6)])
            capture("details", "details-view", "model", "work", "appearance", steps=[tap("details")])
            capture("models", "models", "local", "model-info", steps=[tap("details"), tap("model", 0.4)])
            capture("narrow-models", "models", "local", "model-info", size="360x400",
                    steps=[write("/model"), key("Enter", 0.4)])
            draft = "Check on both platforms"
            result = capture("selected", "composer", absent=["models", "work-panel"], steps=[
                write(draft, 0.05), tap("details", 0.18), tap("model", 0.49), tap("local", 0.75)])
            field = next(e for e in result["elements"] if e.get("key") == "composer")
            if field["text"] != draft or not field["focused"] or field["inert"]:
                raise SystemExit("Choosing a model lost the draft or focus")

        def check_themes(system_dark):
            draft = "Keep this draft"

            def selected(node):
                if "selected" in node.get("states", []) and node.get("key", "").startswith("theme-"):
                    yield node["key"]
                for child in node.get("children", []):
                    yield from selected(child)

            # Switch back to System from the opposite palette so a missed tap is visible.
            modes = ("dark", "light") if system_dark else ("light", "dark")
            for mode in (*modes, "system"):
                size = "390x620" if mode == "dark" else "1120x760"
                result = capture(mode, "desktop", "theme-system", "theme-light", "theme-dark",
                                 size=size, steps=[write(draft, 0.04), tap("details", 0.2),
                                                   tap(f"theme-{mode}", 0.55)])
                if list(selected(result["accessibility"])) != [f"theme-{mode}"]:
                    raise SystemExit(f"Wrong theme selection for {mode}")
                elements = {e.get("key"): e for e in result["elements"]}
                dark = result["dark_system"] if mode == "system" else mode == "dark"
                color = "#0c0c0cff" if dark else "#f0f0efff"
                if elements["desktop"]["fill"] != color or elements["composer"]["text"] != draft:
                    raise SystemExit(f"Wrong palette or lost draft in {mode}")
                restored = capture(f"{mode}-restored", "desktop", "logo")
                if not any(e.get("key") == "desktop" and e["fill"] == color
                           for e in restored["elements"]):
                    raise SystemExit(f"Theme did not survive a restart in {mode}")
                if mode != "system":
                    capture(f"{mode}-narrow", "desktop", "composer", size="390x620")

        def check_work():
            work = [tap("work", 0.05)]
            panel = capture("work", "work-panel", "open-1", "open-2", "search-tasks",
                            steps=work)
            rects = {e["key"]: e["rect"] for e in panel["elements"] if e.get("key")}
            if not 0 <= rects["work-panel"][0] - sum(rects["chat"][::2]) <= 12:
                raise SystemExit("Work should open to the right of the conversation")
            search = [*work, tap("search-tasks", 0.45), write("release", 0.55)]
            capture("search", "open-2", absent=["open-1"], steps=search)
            capture("detail", "work-panel", "events-2", "work-back",
                    steps=[*search, tap("open-2", 0.7)])
            capture("narrow-work", "work-panel", "events-2", size="390x620",
                    steps=[*work, tap("open-2", 0.48)])
            for name, size, close in [
                ("closed", "1120x760", tap("close-work", 0.98)),
                ("narrow-closed", "390x620", key("Escape", 0.98)),
            ]:
                draft = "Keep this draft"
                result = capture(name, "composer", "details", size=size, absent=["work-panel"], at=1.4,
                                 steps=[tap("reply-2"), write(draft), tap("details", 0.32),
                                        tap("work", 0.62), tap("search-tasks", 0.74),
                                        write("release", 0.85), close])
                fields = {e.get("key"): e for e in result["elements"]}
                if (not any(e.get("text") == "Adding instructions to run #2" for e in result["elements"])
                        or fields["composer"]["text"] != draft
                        or not fields["composer"]["focused"]):
                    raise SystemExit(f"Closing Work lost reply text, target or focus in {name}")

        def check_viewers():
            def clear_pointer(at):
                return {"t": at, "type": "move", "x": 1, "y": 1}

            subprocess.run(["git", "init", "--quiet"], cwd=project, env=env, check=True)
            (project / "README.md").write_text(
                "# Launch checklist\n\n- Restore the saved chat\n- Check keyboard focus\n"
            )
            draft = "Keep this draft"
            files = [write(draft, 0.05), tap("work", 0.25), tap("work-files", 0.5)]
            capture("changes", "change-list", "file-README.md",
                    steps=[*files, clear_pointer(0.7)], at=1.5)
            docs = [*files, tap("files-documents", 0.9)]
            capture("documents", "document-list", "read-README.md", steps=docs, at=1.9)
            capture("narrow-documents", "read-README.md", "close-work", size="390x620",
                    absent=["expand-work"], steps=docs, at=1.9)
            pull = [*files, tap("open-pull-request", 0.85)]
            capture("pull-request", "pull-request", "refresh-pull-request",
                    steps=[*pull, clear_pointer(1.0)], at=1.5)
            preview = [*pull, tap("open-preview", 1.15), tap("expand-work", 1.45)]
            result = capture("web-preview", "preview-url", "preview-desktop", "composer",
                             absent=["pull-request", "files"], steps=[*preview, clear_pointer(1.6)], at=2.0)
            panel = next(e for e in result["elements"] if e.get("key") == "work-panel")
            if abs(panel["rect"][2] - 1120 * 0.56) > 1:
                raise SystemExit("Web preview did not expand")
            result = capture("viewers-closed", "composer", absent=["work-panel"],
                             steps=[*preview, tap("expand-work", 1.85), tap("close-work", 2.2)], at=2.8)
            if not any(e.get("key") == "composer" and e.get("text") == draft
                       for e in result["elements"]):
                raise SystemExit("Switching viewers lost the draft")

        def check_task():
            path = f"spaces/{space['id']}"
            goal = "Check login"
            summary = "Internal check passed"
            replies = ["Login works again.", "Safari passed too."]
            run = json.loads(session.api(f"{path}/code", {
                "op": "eval", "request_id": str(uuid.uuid4()), "input": {},
                "source": 'await tasks.create({goal:"Check login"}); '
                          'return tasks.complete({summary:"Internal check passed", '
                          'reply:["Login works again.", "Safari passed too."]})',
            }))
            wait_run(run["id"], "completed")
            page = json.loads(session.api(path))
            task = next(t for t in page["tasks"] if t["goal"] == goal)
            parts = [m for m in page["messages"] if m["reply_to"] == task["origin"]]
            if [m["text"] for m in parts] != replies:
                raise SystemExit("Missing public reply parts on the server")
            quote = f"quote-{parts[-1]['id']}"
            chat = capture("task-chat", quote)
            lines = [e.get("text", "") for e in chat["elements"]]
            if any(lines.count(t) != 1 for t in replies) or any(summary in t for t in lines):
                raise SystemExit("The chat mixed public replies with private activity")
            capture("quoted", "stop-reply", steps=[tap(quote), write("Which version?")])
            capture("topics", f"topic-{task['topics'][0]}", steps=[tap("details")])
            open_task = f"task-open-{task['id']}"
            work = [tap("work", 0.39)]
            capture("tasks", open_task, steps=work, absent=[f"open-{run['id']}"])
            steps = [*work, tap(open_task, 0.6)]
            summary_view = capture("task-summary", "toggle-activity", steps=steps)
            if any(e.get("key", "").startswith("task-event-") for e in summary_view["elements"]):
                raise SystemExit("Task events should be collapsed until requested")
            detail = capture("task-activity", f"task-activity-{task['id']}",
                             steps=[*steps, tap("toggle-activity", 0.85)], at=1.4)
            if (not any(e.get("text") == summary for e in detail["elements"])
                    or not any(e.get("key", "").startswith("task-event-") for e in detail["elements"])):
                raise SystemExit("Missing task summary or events in Activity")

        def check_quote_jump(main):
            # Hold one reply for approval so the other arrives first.
            def start(source):
                return json.loads(session.api(f"spaces/{main}/code", {
                    "op": "eval", "request_id": str(uuid.uuid4()), "source": source,
                }))["id"]

            first = start('await tasks.create({goal:"Check login"}); await shell.exec("printf verified"); '
                          'return tasks.complete({summary:"Login ready", reply:"Safari login works again."})')
            pending = wait_run(first, "awaiting_approval")
            second = start('await tasks.create({goal:"Test the build"}); '
                           'return tasks.complete({summary:"Tests passed", reply:"The build is green."})')
            wait_run(second, "completed")
            session.api(f"runs/{first}/decision", {"approval": pending["approval"], "allow": True})
            wait_run(first, "completed")
            page = json.loads(session.api(f"spaces/{main}"))
            reply = next(m for m in page["messages"] if m["text"] == "Safari login works again.")
            origin = f"origin-{reply['id']}"
            capture("resumed", origin, personal=True)
            jump = [tap(origin, 0.3)]
            capture("quote-jump", "return-to-reply", steps=jump, personal=True)
            capture("quote-return", origin, absent=["return-to-reply"], personal=True,
                    steps=[*jump, tap("return-to-reply", 0.85)], at=1.5)

        def wait_run(number, state):
            def ready():
                run = json.loads(session.api(f"runs/{number}", quiet=True))
                if run["state"] == "failed":
                    error = (run.get("chat") or {}).get("error") or run["history"][-1]
                    raise SystemExit(f"Task {number} failed while waiting for {state}: {error}")
                return run if run["state"] == state else None
            run = wait_for(ready, f"task {number} to reach {state}")
            session.log(f"Task {number} reached {state}")
            return run

        try:
            session.log(f"Launch {binary} in a private desktop profile")
            capture("welcome", "guide", "guide-scene", "sign-in", "welcome-connect", personal=True,
                    # The preview conversation needs six seconds to arrive.
                    steps=[{"t": 0.01, "type": "move", "x": 1, "y": 1}], at=6.6,
                    absent=["composer", "personal-spaces"])
            capture("welcome-small", "guide", "sign-in", "welcome-connect", personal=True, size="360x400")
            ssh = Path(work) / ".ssh"
            ssh.mkdir()
            (ssh / "config").write_text("Host personal-vm\nHost *\n")
            capture("connection", "ssh-host", "saved-host-0", "connect", "scene-server", personal=True,
                    steps=[tap("welcome-connect")], absent=["saved-host-1", "sign-in"])
            # With something to return to, being signed out leaves the conversations open.
            session.api("spaces", {"request_id": str(uuid.uuid4()), "name": "Notes"})
            capture("main", "composer", "personal-spaces", "space-filter", "signed-out", "idea-0",
                    personal=True, absent=["guide"])
            capture("sign-in-again", "guide", "sign-in", "guide-close", personal=True,
                    steps=[tap("sign-in-again")])
            capture("main-settings", "choose-folder", "appearance", "model", "connection",
                    steps=[tap("details")], personal=True)
            capture("connection-small", "connect", "ssh-host", personal=True, size="390x620",
                    steps=[tap("details"), tap("connection", 0.45), tap("saved-host-0", 0.8)],
                    at=1.3, absent=["saved-host-0"])
            capture("main-small", "composer", "switch-space", "sign-in-again", personal=True,
                    size="390x700", absent=["personal-spaces"])
            capture("personal-space", "composer", "space-1", "space-filter", "add-project", personal=True,
                    steps=[tap("space-filter"), write("Ideas"), tap("create-space", 0.5)])
            picker = capture("folder-picker", "folder-browser", "folder-path", "folder-up", "use-folder",
                             steps=[tap("add-project")], personal=True)
            if not any(e.get("text") == project.name for e in picker["elements"]):
                raise SystemExit("Folder picker did not show the disposable project")
            session.api("projects", {"request_id": str(uuid.uuid4()), "directory": str(project), "name": None})
            capture("projects", "project-0", "add-to-0", "new-name", personal=True,
                    steps=[tap("add-to-0")])
            main = json.loads(session.api("profile"))["main_space_id"]
            capture("agent-small", "robot-dialog", "agent-name", "agent-instructions",
                    "create-robot", "shuffle-robot", personal=True, size="390x620",
                    steps=[tap("switch-space"), tap("new-robot", 0.35), tap("shuffle-robot", 0.6)])
            agent = [tap("new-robot"), write("Nova"), tap("chassis-1", 0.35),
                     tap("paint-1", 0.45), tap("agent-instructions", 0.55),
                     write("Review changes for regressions. Include a suggested test.", 0.65)]
            capture("agent-picker", "robot-dialog", "create-robot", personal=True, steps=agent)
            capture("agent-created", "composer", "agent-folder", "agent-write", personal=True, absent=["robot-dialog"],
                    steps=[*agent, tap("create-robot", 0.95)], at=1.8)
            spaces = json.loads(session.api(f"spaces/{main}"))["spaces"]
            if not any(s["name"] == "Nova" and s.get("robot") == 9 for s in spaces):
                raise SystemExit("The server did not save the selected robot")
            session.api(f"spaces/{main}/folder", {"directory": str(project)}, method="PUT")
            chosen = capture("folder", "clear-folder", "choose-folder", "approvals", personal=True,
                             steps=[tap("details")])
            if not any("atlas" in e.get("text", "") for e in chosen["elements"]):
                raise SystemExit("The chosen folder is missing from settings")
            capture("empty", "composer", "commands", "example", "details",
                    absent=["work-panel", "model", "models", "command-list"])
            check_viewers()
            if session.api("health") != "dux":
                raise SystemExit("Unexpected response from the dux health check")
            space = json.loads(session.api("spaces", {"directory": str(project), "name": "default"}))
            goal = "Fix the startup flicker; Reproduce on a slow connection"
            capture("send", "composer", steps=[tap("composer"), write(goal),
                    {"t": 0.48, "type": "key", "name": "Enter"}])
            prior = wait_run(1, "awaiting_approval")
            capture("pending", f"approve-1-{prior['approval']}", f"reject-1-{prior['approval']}",
                    "reply-1", "draft-1")
            extra = "Keep keyboard focus on the active thread"
            capture("reply", "composer", steps=[tap("reply-1"), write(extra), tap("send", 0.5)])
            revised = wait_run(1, "awaiting_approval")
            if extra not in revised["draft"] or revised["approval"] == prior["approval"]:
                raise SystemExit("Steering did not produce a fresh approval")
            session.api("runs/1/decision", {"approval": prior["approval"], "allow": True}, expected=409)
            approve = f"approve-1-{revised['approval']}"
            capture("activity", "work-panel", "events-1", approve, steps=[
                tap("details"), tap("work", 0.4), tap("open-1", 0.6)])
            capture("approved", "toggle-1", steps=[tap(approve)], absent=["updates-1"])
            wait_run(1, "approved")
            if session.api("runs/1/handoff") != revised["draft"]:
                raise SystemExit("The approved handoff did not match the revised draft")
            session.api(f"spaces/{space['id']}/runs", {
                "task": "Check the release build; Run the smoke test",
                "workflow": "solo", "request_id": str(uuid.uuid4()),
            })
            second = wait_run(2, "awaiting_approval")
            reject = f"reject-2-{second['approval']}"
            chat = capture("conversation", f"approve-2-{second['approval']}", reject, "toggle-1",
                           "draft-2", absent=["contents-1"])
            if any(e.get("text", "").startswith("Awaiting approval") or
                   e.get("text", "").endswith(" updates") for e in chat["elements"]):
                raise SystemExit("Redundant task metadata in the conversation")
            capture("expanded", "contents-1", steps=[tap("toggle-1")])
            capture("narrow", reject, "composer", size="390x620")
            check_themes(chat["dark_system"])
            check_composer()
            check_work()
            capture("rejected", "toggle-2", steps=[tap(reject)], absent=["updates-2"])
            wait_run(2, "rejected")
            session.api("runs/2/handoff", expected=409)
            if sys.platform == "linux":
                if json.loads(session.api("profile"))["approvals"] != "auto":
                    raise SystemExit("A new profile should start in Auto")
                session.api("profile/approvals", {"approvals": "ask"}, method="PUT")
                operation = json.loads(session.api(f"spaces/{space['id']}/code", {
                    "op": "eval", "request_id": str(uuid.uuid4()), "input": {},
                    "source": 'return (await shell.exec("printf verified")).stdout',
                }))
                number = operation["id"]
                pending = wait_run(number, "awaiting_approval")
                allow = f"approve-{number}-{pending['approval']}"
                preview = capture("operation", allow, f"draft-{number}")
                if not any("printf verified" in e.get("text", "") for e in preview["elements"]):
                    raise SystemExit("Missing operation details before approval")
                capture("completed", f"task-{number}", steps=[tap(allow)],
                        absent=[allow, f"updates-{number}"])
                wait_run(number, "completed")
                check_task()
                check_quote_jump(main)
        finally:
            session.stop_server()
    review(output, baseline)
    print(f"Passed. Evidence in {output}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--desktop", action="store_true", help="drive the Rune desktop headlessly")
    parser.add_argument("--compare", type=evidence, metavar="DIR",
                        help="compare desktop screenshots with an earlier evidence directory")
    parser.add_argument("--text-only", action="store_true", help="skip PNGs and X11")
    parser.add_argument("--size", default="110x25", help="terminal COLSxROWS (default 110x25)")
    parser.add_argument("--press", nargs=2, action="append", metavar=("KEY", "EXPECT"),
                        help="replace the demo with a key and expected screen text, repeatable")
    parser.add_argument("--inside-xvfb", action="store_true", help=argparse.SUPPRESS)
    args = parser.parse_args()
    if args.compare and not args.desktop:
        parser.error("--compare requires --desktop")
    if args.desktop:
        if args.text_only or args.press or args.size != "110x25":
            parser.error("--desktop cannot be combined with terminal options")
        os.chdir(ROOT)
        binary = Path(build())
        subprocess.run(["cargo", "build", "--locked", "--manifest-path", "packages/desktop/Cargo.toml",
                        "--target-dir", binary.parent.parent], check=True)
        (ROOT / "target").mkdir(exist_ok=True)
        return desktop(binary, args.compare)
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
    if not args.press:
        with TemporaryDirectory(prefix="dux-") as home:
            session = Session(Path(home), output, not args.text_only)
            try:
                session.launch(binary, cols, rows, personal=True)
                session.send("/space Ideas")
                session.capture("main-space", "Ideas", "Help me plan my week")
                session.send("Keep this draft")
                session.capture("setup-required", "Keep this draft", "Sign in")
                session.press("C-c")
                wait_for(lambda: not session.running(), "Ctrl+C to close Main")
            finally:
                session.close()
    print(f"Passed. Evidence in {output}")


if __name__ == "__main__":
    main()
