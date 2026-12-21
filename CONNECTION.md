# Use your dux from a Mac

Your conversations, projects and running tasks stay on the Linux computer that
hosts dux. Closing your laptop leaves that work running. Connecting gives dux
no access to folders on your Mac.

## Connect

You need a working, trusted SSH connection to your server and the dux CLI
installed there. If someone manages your server, ask them for the saved SSH
name and have them complete [server setup](#server-setup) first.

1. Open dux. Choose **Connect a VM** on the first screen.
   If you're already using Main, open the panel in the top right and choose
   **Settings → Connection**.
2. Select your saved computer or type its SSH name or address. Choose **Connect**.
3. If dux offers **Set up and connect**, this starts the service on the
   server and enables it after reboot. Use this on your own server.
4. If that dux is signed out of ChatGPT, copy the command from the window, run it in
   a terminal on this computer and open the link it prints. Then choose **I signed in**.
5. Main opens with the conversations on that server. The desktop, terminal
   and CLI share this choice. Reopen other windows to use the new connection.

**Disconnect** returns you to the conversations on this computer. The server
keeps working and you can reconnect later. Finish or clear drafts before
switching. A lost connection never redirects your message to a local dux.

## Server setup

Install the [CLI](DEVELOPMENT.md#run) on the Linux VM. Put the executable
on the noninteractive SSH path, in `~/.local/bin` or in `~/.cargo/bin`.
For a new profile, run these commands as the account that will own dux.

```sh
dux service install
dux login --no-browser
```

The installer uses a systemd user unit and enables lingering for this user so
the service can start without an interactive login. If another dux process
already owns the profile, it can accept connections directly. To move it
to systemd, enable the unit and let it take over on the next reboot.
Use `dux service run` under your own supervisor when systemd isn't available.

On the Mac, confirm the SSH host key against a trusted fingerprint before
the first connection. The app uses system OpenSSH and your existing keys
in noninteractive mode. Unlock your key in your SSH agent first if needed.
The server must permit local TCP forwarding. No public dux port is required.

## Terminal controls

```sh
dux connect devbox --name "My Mac"
dux connection status
dux inbox
dux --tui
dux disconnect
```

Use `--install` to set up the service on the VM. With no host, `dux connect`
still starts ChatGPT sign-in. Use the VM for account changes. Enter full
server paths when attaching projects. To open a local directory, disconnect
first.

## Manage access

Run `dux devices list` and `dux devices revoke <id>` on the **server**.
Revocation closes the device's live connections. Reconnecting requires
explicit pairing with **Pair again** or `dux connect devbox --pair`.
Pairing again with the same saved address keeps the previous device name
and permissions unless you explicitly change them in the CLI.

If a laptop is lost, also remove its SSH access and close any existing SSH
sessions. A person with shell access to the owner's account can enroll a new
device. Device permissions apply to the dux API. Only use this setup on
computers trusted with that SSH account.

The desktop pairs with approval rights. From the CLI, choose
`--access read` to view conversations, `--access work` to also send messages
and manage work, or `--access approve` to also approve actions, choose folders
and switch between Ask, Auto and Full access. Outside **Ask**, a message can lead
to commands on the server without a decision from you, so a device with `work`
access can read and stop work but cannot start it. Pair it with `approve`, or run `dux mode ask` on the server. Device management, stopping the server, account changes and direct
script execution stay on the VM.

## What happens on reconnect

- SSH carries the public device certificate to the owner's local dux service.
  The invitation expires after five minutes. Its first authenticated TLS
  connection proves possession of the matching key and activates the device.
- The private key and the key for encrypted pending messages stay in macOS
  Keychain. Other platforms use a private file in the dux state directory.
- Both HTTP and live updates use mutual TLS inside the SSH tunnel. The
  client checks the saved server identity, profile generation and server
  certificate before resuming the conversation. A changed identity blocks
  the connection even when the SSH alias still works.
- After sleep or a server restart, the open desktop and TUI reconnect with
  increasing delays. Pending messages belong to the same device and profile
  and keep their original request IDs. A connection failure never approves
  an action on your behalf.
