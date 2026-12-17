# Follow a workflow

The terminal follows the latest task while an offline author drafts a handoff.

## Sub-features

- `empty` shows a connected terminal before any runs exist.
- `reviewed` adds a missing verification step.
- `solo` sends the first draft for approval.

## How to get to it (user POV)

Open `dux` and submit tasks to `POST /v1/runs` from another client in the same profile.

## Driving it with verify-dux

Run `./scripts/verify-dux.py` with the default terminal size.

- **Connect.** Check `empty.png` for `Live` and `Local workflows`.
- **Review.** In `reviewed-pending.png`, look for the reviewer's request, the author's revision and the added verification checkbox.
- **Switch runs.** Check that `solo-pending.png` shows the second task awaiting approval without a reviewer revision.

## Gotchas

The server can advance between frames. Use the history for completed steps.
The Activity panel lists only updates received by this terminal.
