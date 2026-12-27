# Connect a server over SSH

SSH targets let Medousa work with servers without installing Medousa on them.
The connected workshop opens SSH connections; it must be able to reach the
server and authenticate as the account you choose.

## Add a server

1. Open **Settings → Connection → SSH targets → Add server**.
2. Enter a name, hostname or IP address, port, and SSH username.
3. Enter the absolute private-key path **on the workshop**, or leave it blank
   to use that workshop process's SSH agent. Keys remain on the workshop.
   An encrypted key must already be unlocked in its SSH agent; password login
   and password entry in chat are not supported.
4. Choose whether Medousa agents can use the server.
5. Select **Check server identity**. Compare the displayed fingerprints with
   the server's host keys, then select **Trust this server identity** and save.
   Checking retrieves public host keys; it does not authenticate your account.
6. Open the server's **More actions (⋯)** menu and select **Test connection**
   to check authentication. **Remove server** is in the same menu.
   On desktop, **Terminal** on the row opens the
   same saved connection in Medousa's existing terminal view. SSH terminals
   use the saved server access independently of coding projects; they do not
   require an undertaking or a sealed Forge environment.

The workshop needs `ssh` and `ssh-keyscan` available on its PATH. Targets use
explicit addresses and pinned host keys. Existing SSH config aliases,
ProxyCommand/ProxyJump rules, and port forwards are not imported in this version.
If the server's host key changes, the connection fails rather than silently
trusting the replacement. Remove and add the connection after verifying its new
identity. The first version supports up to 64 saved targets per workshop.

## Open terminals from Spotlight

On desktop, open Spotlight with **⌘K** (macOS) or **Ctrl+K** (Windows/Linux).
In **Actions**, choose **Open terminal** for a new shell on the connected
workshop, or **Open SSH terminal…** to pick a saved server. The regular shell
starts in the workshop's configured shell directory. Both open as terminal tabs
and follow **Connection**, independently of the worker selected in Code.

You can also search Spotlight directly for `ssh`, a server name, username, or
address and select **SSH · server name**. The SSH picker supports arrow keys
and Enter; Escape returns to the previous Spotlight view. If no servers are
saved, **Manage SSH servers** opens their settings.

## Take over a running SSH terminal

In the native desktop app, open **Terminal → Live SSH sessions**. Choose
**Take over** for the server you want. If several sessions share a name, match
the short ID to the start of the session ID. Use **Refresh** on the start screen
or **Refresh sessions** in the sidebar if the session just started.

This opens the existing terminal with its recent output and current prompt.
Choosing **Open** brings an attached tab back into view. The server shortcut
in Spotlight starts a separate login.

The terminal stays shared. An agent with access can still read output and
send input. To block further agent interaction, turn off **Agents** for that
server in **Settings → Connection**. This affects the entire server and leaves
your terminal open.

## Ask Medousa to work with the server

For example: “Check why the backup failed on Homelab.” Agents discover only SSH
targets enabled for their owning user. No coding project is required. The
runtime resolves the saved target and authentication settings; agents do not
supply new addresses, keys, or access grants.

Remote commands have durable receipts with status, bounded stdout/stderr, exit
code, and an execution ID. The runtime starts commands once for an exact
request key and polls the receipt afterward. Closing the app does not cancel
workshop-owned commands or terminals. Receipts persist after a workshop restart,
but an unfinished operation becomes **unknown**: SSH loss or timeout does not
prove that the remote command stopped. Medousa must inspect remote state before
issuing new changes; it does not automatically rerun the old command.

A terminal is interactive; it does not provide a reliable completion receipt for
each line typed. Tracked commands are preferable for agent work. Remote file
paths in a hosted SSH terminal do not open workshop-local files. SSH sessions do
not provide the Code view, remote file browsing, or remote job recovery across
an SSH disconnect.

Turn off **Agent access** to block new agent commands and terminal input. Managed file transfers have a separate permission.
Commands already dispatched may finish, and an operator's open terminal remains
usable. Removing the target prevents further connections; it does not undo
remote work or revoke the server account's SSH key. Setup requires workshop
operator access. A paired phone can manage targets through its connected
workshop with that access; opening a terminal view is desktop-only in this version.
## Managed file transfers

Managed file transfers are off by default, independently of terminal access.
The per-server transfer policy can allow both upload and download, or restrict
them to a whitelist of local and remote paths. An empty whitelist denies all
transfers. Full access uses the existing workshop and SSH account permissions;
it does not elevate privileges. Configure the policy with a compatible native
client or the owner-only API/SDK. Older clients must not be used to edit it.

Ask Medousa to upload or download a file by giving its source and destination.
There is no need to supply the size or SHA-256 in full access or whitelist mode.
The daemon verifies content automatically. Existing destination files are never
overwritten. Create the destination directory first.

- On a Linux or macOS SSH server, use an absolute path such as
  `/home/alex/project/archive.zip`. The server needs Python 3.
- On a Windows SSH server, use a drive path such as
  `C:/Users/Alex/project/archive.zip`. The server needs Windows PowerShell
  with permission to load the transfer helper. Use a Windows path even if you
  run your build inside WSL. If the transfer stalls for 60 seconds, the Windows
  helper exits and discards the unfinished upload. Check the destination before
  retrying if the final confirmation never arrives.
- On a Mac running the workshop, Medousa recognizes the system aliases
  `/tmp` and `/var/folders` for local files. Links within those folders are
  still blocked. With a path whitelist, use a private home directory because
  shared temporary folders can fail the ownership and write-access checks.

If Medousa rejects an invalid path before starting, the agent can correct it.
If the connection drops after starting, check the destination before repeating
an upload. For details on the protections and supported paths, see the
[managed SSH transfer tools](../engine/agent-tools.md#managed-file-transfers)
for current limitations. Turning transfers off blocks new transfers and requests
cancellation of in-flight transfers; a file already published is not undone. Wait
for active transfers on that target before enabling or changing a whitelist.
