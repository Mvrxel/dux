# Follow a workflow

The chat follows the latest task while an offline author drafts a handoff.

## Sub-features

- `empty` shows a connected chat before any runs exist.
- `reviewed` adds a missing verification step.
- `solo` sends the first draft for approval.

## How to get to it (user POV)

Open `dux`, write a task and press Enter. Another client in the same profile
can also submit tasks to `POST /v1/runs`. Press Ctrl+T for a run's updates
and Ctrl+O for its draft.

## Driving it with verify-dux

Run `./scripts/verify-dux.py` with the default terminal size.

- **Connect.** Check `empty.png` for the welcome prompt and `actions.txt` for a successful health check.
- **Settings.** Check `settings.png` for the theme, mode and chat controls. Compare `preview.png` with `themes.png` for the new colors and `restored.png` with `settings.png` after Escape.
- **Save a theme.** Run `./scripts/verify-dux.py --size 32x8 --press /theme "Quit dux" --press Enter "Choose theme" --press nor "› Nord" --press Enter "What should" --press F2 "Nord"`. Check that the selected theme fits in `step-5.png`.
- **Review.** `reviewed-pending.png` shows the task sent from the chat and dux asking for approval. Look in `reviewed-updates.png` for the reviewer's request and the author's revision, and in `reviewed-draft.png` for the added verification checkbox.
- **Switch runs.** Check that `solo-pending.png` shows the second task awaiting approval and that `solo-updates.png` has no reviewer revision.

## Gotchas

The server can advance between frames. Use the history for completed steps.
The Activity panel lists only updates received by this terminal.
