# Use dev tools

Inspect performance and recent updates alongside the chat.

## Sub-features

- `panels` opens, switches and closes dev tools.
- `layout` docks the tools beside or above the chat when they fit.

## How to get to it (user POV)

In dux, press F12, switch tabs with the left and right arrows and press Esc
to close.

## Driving it with verify-dux

- **Wide.** Run `./scripts/verify-dux.py`. Check `performance.png` for FPS, `activity.png` for recent updates on the right and `closed.png` for the full-width chat.
- **Narrow.** Run `./scripts/verify-dux.py --size 70x28 --press F12 'FPS:' --press Right 'Latest updates' --press Escape '✦'`. In `step-2.png` the panel sits above the chat. In `step-3.png` the panel is gone and the landscape returns.
- **Too short.** Run `./scripts/verify-dux.py --size 42x17 --press F12 'Need 42 × 18'`. Check `step-1.png` for the size warning and visible composer.

## Gotchas

Use `F12` as the tmux key name.
