<img src="assets/icon.svg" width="64" height="64" alt="">

# dux

A Rust terminal app using the [official OpenTUI bindings](https://opentui.com/docs/bindings/rust).

## Run

Use stable Rust and Python 3.11 or newer. From a fresh checkout, run

```sh
python3 scripts/setup-opentui.py
cargo run
```

After setup, `cargo run` is enough. Press **p** to toggle performance stats
in a terminal of at least 42 columns by 18 rows. Press **q** to quit.

The setup script downloads the matching native library from the
[OpenTUI release](https://github.com/anomalyco/opentui/releases/tag/v0.9.18),
checks its SHA-256 digest and extracts it into `.opentui/`. It caches the
archive for the Git hook. To use your own matching library, set
`OPENTUI_LIB_DIR` to its absolute directory.

The prebuilt library includes LGPL-licensed FFmpeg. Before distributing a
binary, follow [OpenTUI's linking and distribution instructions](https://opentui.com/docs/bindings/rust/install)
and include the notices and relinking information from the native archive.

## Check changes

Run `./check.sh` for formatting, native setup, Clippy and tests. If the Rust tools are missing,
install them with `rustup component add rustfmt clippy`.

The compiler forbids unsafe code in this package and rejects ignored
must-use values such as `Result`. Release builds panic on integer overflow.
Clippy also flags common panic paths, lossy casts, unfinished code and
unnecessary allocations. Tests can use `.expect()` with a helpful message.

Use `./check.sh --deps` to include dependency checks before building.
This checks [RustSec advisories](https://rustsec.org/) and rejects wildcard
versions, unapproved Git sources and registries outside crates.io.
Install the tool with `cargo install --locked cargo-deny`.

## Automatic checks

- **Git** runs checks on a temporary copy of the staged files, even with
  `git commit --no-verify`. Changes to the setup script, `Cargo.toml`, `Cargo.lock` or `deny.toml`
  also trigger the dependency scan. In a new clone, enable the hook once with
  `git config --local core.hooksPath .githooks`.
- **Codex** checks uncommitted Rust changes at the end of a turn. In the
  Codex CLI, review and trust the project's [Stop hook](.codex/hooks.json)
  with `/hooks`. It needs Python 3. A failure prompts one fix attempt.
  If the checks still fail, Codex shows a warning and Git still checks the commit.
- **GitHub Actions** runs `./check.sh --deps` on pushes, pull requests and
  merge groups. To block merges on GitHub, require the **Rust checks** job
  in the branch rules and restrict who can change the workflow and checks.

The [agent instructions](AGENTS.md) follow the [Clippy lint guide](https://doc.rust-lang.org/stable/clippy/lints.html),
[ANSSI's secure Rust guidelines](https://anssi-fr.github.io/rust-guide/print.html#error-handling)
and [Microsoft's guidance on lint exceptions](https://microsoft.github.io/rust-guidelines/guidelines/universal/index.html#M-LINT-OVERRIDE-EXPECT).

Created in [T3 Code](https://t3.codes).
