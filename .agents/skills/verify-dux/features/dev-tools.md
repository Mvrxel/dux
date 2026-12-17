# Use dev tools

Inspect performance and recent updates alongside the live workflow.

## Sub-features

- `panels` opens, switches and closes dev tools.
- `layout` docks the tools beside or above the workflow when they fit.

## How to get to it (user POV)

In dux, press Ctrl+D, switch tabs with the left and right arrows and press
Esc to close. Cmd+D also works in terminals that forward it.

## Driving it with verify-dux

- **Wide.** Run `./scripts/verify-dux.py`. Check `performance.png` for FPS, `activity.png` for recent updates on the right and `closed.png` for the full-width workflow.
- **Narrow.** Run `./scripts/verify-dux.py --size 70x28 --press C-d 'FPS:' --press Right 'Latest updates' --press Escape 'Ctrl+D'`. In `step-2.png` the panel sits above the workflow. In `step-3.png` the panel is gone.
- **Too short.** Run `./scripts/verify-dux.py --size 42x17 --press C-d 'Need 42 × 18'`. Check `step-1.png` for the size warning and visible quit shortcut.

## Gotchas

Use `C-d` for Ctrl+D in tmux. The scripted check does not exercise Cmd+D.
