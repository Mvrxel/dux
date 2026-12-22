# Contribute to dux

Bug reports and small fixes are welcome. Open an issue before you start on
something larger, so we can agree on the approach before you write the code.
Report security problems [in private](SECURITY.md).

## Set up

Build dux with the [quick start](README.md#quick-start), then turn on the Git hook.

```sh
rustup component add rustfmt clippy
cargo install --locked cargo-deny --version 0.20.2
git config --local core.hooksPath .githooks
```

The hook runs `./check.sh` on your staged files before each commit. Work on Linux
if you can. Tests for file access and commands only run there.

## Make a change

- Read [AGENTS.md](AGENTS.md) first. It has the design principles and the Rust
  rules, and they apply to people as well as coding agents.
- Add a test that fails without your change. No test needs a model account.
- Run `./check.sh`, or `./check.sh --deps` when dependencies change. Explain
  each new dependency in the pull request.
- For the desktop, also run the [desktop checks](DEVELOPMENT.md#verify-the-desktop).
  GitHub Actions doesn't build it. Attach a screenshot of what changed.
- For the terminal, run `./scripts/verify-dux.py` and look at the captures.

## Open a pull request

Keep it to one change. Write the title as `type(scope): what is true now`, for
example `fix(chat): a stopped answer keeps its text`. Say what someone saw
before, what they see now and how you checked it.

Coding agents are fine. You are responsible for the result, so read the diff
and run the checks yourself before asking for a review.

Your contribution is covered by the [MIT license](LICENSE).
