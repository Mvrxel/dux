---
name: verify-dux
description: Run dux from this checkout, verify offline workflows and capture desktop or terminal interactions for UI changes, bug reports or demos.
---

# Verify dux

## Desktop

From the checkout on macOS or Linux, run `./scripts/verify-dux.py --desktop`.
It builds both binaries, uses a disposable profile and exercises the default
Rune interface headlessly. No display server or tmux session is needed.
Keep the evidence directory as a baseline. After each UI or harness change,
run `./scripts/verify-dux.py --desktop --compare "$BASELINE"` with BASELINE
set to that path. Open the printed local review page. Inspect changed, added
and missing scenes, fix regressions and recapture before integrating.
Run `./check.sh` separately. A concurrent Cargo build in the same target
directory can replace the running server's executable before it starts a worker.
Inspect `welcome.png`, `connection.png`, `main.png`, `folder-picker.png`, `projects.png`, `conversation.png`, `commands.png`, `details.png`, `models.png`, `work.png`,
`narrow-work.png`, the matching JSON trees and `actions.txt` in the printed
directory. The driver checks command filtering, keyboard selection, the
signed-out model picker, search and closing Work with an unsent reply.
Compare `agent-picker` with `agent-created` and check the selected robot.
Inspect `changes`, `documents`, `narrow-documents`, `pull-request`, `web-preview`
and `viewers-closed` for panel layout and draft retention. The offline run
uses a disposable Git repository with no origin and does not load web content.
Verify live checks and page rendering separately when those features change.
`welcome.png` is the first run of a new profile and `main.png` the same profile
once it has a Space. The steps after sign-in need an account, so
`cargo test --manifest-path packages/desktop/Cargo.toml guide` covers them.
Compare `light.png`, `dark.png` and `system.png` with their `-restored.png`
captures. Switching themes keeps the draft intact. Restarting restores the
theme, and System follows the desktop.
On Linux also compare `task-chat.png`, `quoted.png`, `task-summary.png` and
`task-activity.png`. Both public replies belong in the chat. Only the task
panel should show the internal summary. Events appear when Activity expands.
In `resumed`, `quote-jump` and `quote-return`, follow the late reply to
its original question and back.
Input scripts are saved alongside their captures. For custom captures and
the separate Cargo checks, see
[Verify the desktop](../../../DEVELOPMENT.md#verify-the-desktop).

## Terminal

Run from the repository root on Linux with stable Rust, Python 3.11+ and tmux.

```sh
./scripts/verify-dux.py
```

For PNGs the driver also needs Xvfb, xauth, xterm, a monospace font and
ImageMagick's `import`. On Debian or Ubuntu the packages are `tmux xvfb xauth
xterm fonts-dejavu-core imagemagick`. Use `--text-only` when you only need
terminal text and workflow checks.

The driver runs OpenTUI setup, builds the locked checkout and launches its
binary in a private tmux session. Each invocation gets a fresh `DUX_HOME`.
The author and reviewer use offline rules. Initial setup may download build
dependencies. No model account or API key is needed.

## Doctor

Check the printed evidence directory's `actions.txt` for the binary path,
terminal size and `GET /v1/health → 200`. The driver makes this authenticated
read after `empty.txt` shows `dux` and `What should we work on?`.
If a step times out, compare the last screen with the expected text.
Rerun with `--text-only` to isolate a display problem.

## Drive

The default run previews a theme in Settings, cancels it, then follows two tasks through
review, approval, export and rejection. It sends the first task and its
approval in the chat. Another client starts and rejects the second. The driver browses earlier tasks,
steers a task in another space and returns to the original space. For a
focused UI check, replace those tasks with a sequence of tmux key names
and the text expected after each key.

```sh
./scripts/verify-dux.py --size 70x28 \
  --press F12 'FPS:' --press Right 'Latest updates' --press Escape '✦'
```

Choose text that appears only after the action. The driver waits up to ten
seconds per screen. See the [feature map](features/README.md) for proof
by feature and the [development guide](../../../DEVELOPMENT.md) for manual use.

## Evidence and cleanup

Open the relevant PNGs in the printed `target/verify-dux-*/` directory.
Check clipping, colors and the position of the composer at the chosen size.
Compare the matching text files with `actions.txt` and the exported
`handoff.md`. Report the command, observed result and paths to the relevant
artifacts. A text-only run leaves visual appearance unverified.

The driver sends Ctrl+C, stops its private server and removes temporary state.
Evidence survives cleanup, including the last screen on an expectation
timeout. Keep profile files and bearer tokens out of reports.
