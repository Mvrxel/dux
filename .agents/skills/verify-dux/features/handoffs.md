# Decide a handoff

The person reviewing a draft controls whether a client can export it.

## Sub-features

- `approve` releases the reviewed Markdown.
- `reject` keeps export disabled.

## How to get to it (user POV)

A client reads the pending run, posts a decision to `/v1/runs/{id}/decision`
and requests `/v1/runs/{id}/handoff`. Watch the decision appear in dux.

## Driving it with verify-dux

Run `./scripts/verify-dux.py` and follow each run ID in `actions.txt`.

- **Before deciding.** Both handoff requests return HTTP 409 while pending.
- **Approve.** Compare `approved.png` and `handoff.md`. The export returns HTTP 200 and matches the pending draft, including the new verification step.
- **Reject.** Check `rejected.png` for `Rejected` and confirm that the second export still returns HTTP 409.

## Gotchas

A rejected draft remains visible in history. Its visibility alone says nothing about export access.
