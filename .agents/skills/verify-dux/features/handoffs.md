# Decide a handoff

The person reviewing a draft controls whether a client can export it.

## Sub-features

- `approve` releases the reviewed Markdown.
- `reject` keeps export disabled.

## How to get to it (user POV)

Reply `y` or `n` in the chat while dux asks for approval. Another client can
read the pending run and post a decision to `/v1/runs/{id}/decision`. Either
way, request `/v1/runs/{id}/handoff` and watch the decision appear in dux.

## Driving it with verify-dux

Run `./scripts/verify-dux.py` and follow each run ID in `actions.txt`.

- **Before deciding.** Both handoff requests return HTTP 409 while pending.
- **Approve.** The driver replies `y` in the chat. Compare `approved.png` and `handoff.md`. The export returns HTTP 200 and matches the pending draft, including the new verification step.
- **Reject.** The driver posts the decision as another client. Check `rejected.png` for `Rejected` and confirm that the second export still returns HTTP 409.

## Gotchas

A rejected draft remains visible in history. Its visibility alone says nothing about export access.
