<img src="assets/icon.svg" width="64" height="64" alt="">

# dux

**One conversation for questions and work that takes time.**

Open `dux` to talk in Main. Ask a second question while the first is running.
The server keeps working when you close the window and brings the answer back
to the original request. Create a Space to keep a subject separate, or run
`dux .` to work in a project.

![The first screen of dux. Someone asks for a fix, asks about a file while dux works, and the fix arrives under a quote of the first message.](assets/welcome.png)

dux is an early experiment. Commands, the protocol and the database can change
between commits, and there are no prebuilt downloads yet.

## Quick start

On Linux or macOS you need an [eligible ChatGPT plan](https://developers.openai.com/siwc/token-sharing-open-source),
stable Rust, a C compiler and Python 3.11 or newer.

```sh
git clone https://github.com/Mvrxel/dux.git
cd dux
./scripts/build-desktop.sh
./target/debug/dux
```

The first run signs you in, asks for a folder and lets you choose when dux
needs your permission. Prefer the terminal? Run `./target/debug/dux --tui`.

| The server runs on | What works |
| --- | --- |
| Linux | Everything |
| macOS | Chat. Reading and editing files, running commands and splitting up work need a Linux server. [Connect to one over SSH](CONNECTION.md) and keep using the app on your Mac. |

## Before you give it a folder

- Commands run as your user. They can reach files outside the folder and use
  the network. dux does not put them in a sandbox.
- **Auto** is the default. Routine edits run right away and a model checks riskier
  actions first. It can miss something. Choose **Ask** for a folder you don't trust.
- What dux reads to answer you goes to OpenAI through your ChatGPT plan. Your
  history and sign-in stay in a private profile on the computer that runs the server.

[Folders and approvals](DEVELOPMENT.md#folders-and-approvals) explains each mode.

## Read more

- [Using dux](DEVELOPMENT.md#personal-conversations), with conversations, projects and Spaces
- [Connect a Mac to a Linux server](CONNECTION.md)
- [How dux splits up work](ORCHESTRATION.md)
- [Write a plugin](packages/codemode/sdk/README.md)
- [Contribute](CONTRIBUTING.md) or [report a vulnerability](SECURITY.md)

## License

[MIT](LICENSE). The terminal UI links a prebuilt library that includes FFmpeg under
the LGPL. Read [the distribution notes](DEVELOPMENT.md#terminal) before you share a binary.
