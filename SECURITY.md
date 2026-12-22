# Security

## Report a vulnerability

[Report it privately on GitHub](https://github.com/Mvrxel/dux/security/advisories/new).
Please don't open a public issue. Include the commit, your operating system, the
steps to reproduce it and what an attacker gains. Leave out tokens, sign-in links and
files from your dux profile.

One person maintains dux, so there is no promised response time. Fixes land on `main`, which is the only supported version.

## What counts

These are vulnerabilities:

- An action runs without the decision that **Ask** mode requires, or one
  approval is used twice.
- A paired device does more than its access level allows, or keeps access after
  you revoke it.
- Another user or a website can reach the local server or read the profile.
- `fs.read` and the other file operations leave the project folder, or a script
  escapes its worker.
- OAuth tokens or device keys end up in logs, history or a message to the model.

These are known limits:

- Approved commands run as your user, with your files and your network. dux
  does not put them in a sandbox.
- **Auto** relies on a model to spot risky actions, and it can miss one. A
  repeatable way around the fixed rules in
  [review.rs](packages/agent/src/review.rs) is still worth reporting.
- **Full access** runs everything without a check.
- Anyone who can use your account on the computer can read the dux profile,
  including its unencrypted OAuth tokens.
