# AGENTS.md — promptd

The prompt service: one centred modal window that serves any caller able to send
it a request. It is the sanctioned UI for sudo askpass, for command approvals, and
for scriptable input. Read the root [`AGENTS.md`](../../AGENTS.md) first.

## Identity

| | |
| --- | --- |
| Instance / bus | in shell: inside `shell`; dev island: `promptd` (`io.Astal.promptd`) |
| Unit | `tinshell-promptd.service`, installed for development and not enabled |
| Layer namespace | `promptd`, owned by `identity.ts` |
| Compositor rule | blur `promptd`, plus a window rule for the `yad` fallback class |
| Launch path | `tinshell-host.sh start promptd --foreground`; this app has no `run.sh` |

## Request API

Every payload is base64-encoded, because the request tokenizer splits the command
on whitespace. Replies come back on stdout, and `error: <msg>` is the failure
convention — the exit code stays 0, so a caller must check the prefix.

Every path is prefixed with `promptd` in both shapes:

| Path | Payload | Answers |
| --- | --- | --- |
| `ping` | — | `pong` |
| `askpass <b64>` | sudo's prompt string | the password, or `error: cancelled` |
| `approve <b64>` | `{title?, commands:[{command, justification?}], justification?, error?, cacheValid?}` | `{decision:"approve", passwordFile}` or `{decision:"deny"}`, or `{decision:"auth-failed", error, attempts}` |
| `input <b64>` | `{mode: masked\|text\|number, title, body?, placeholder?}` | the entered text, or `error: cancelled` |
| `confirm <b64>` | `{title, body?, okLabel?, cancelLabel?}` | `ok`, or `error: cancelled` |
| `choice <b64>` | `{title, body?, options: string[]}` | the chosen option, or `error: cancelled` |
| `form <b64>` | `{title, body?, fields:[{key, label, masked?}]}` | JSON `{key: value}`, or `error: cancelled` |
| `config get\|set\|reload`, `config all` | — | live config |
| `close` | — | dismiss the open prompt |

The approve payload writes the password to a 0600 temporary file and returns only
its path. The caller owns deleting that file.

## Window behaviour

One window, created at startup and shown on demand.

- The entry takes focus on the window's `map` signal. Calling `grab_focus()`
  right after setting `visible` races the compositor focus, and the result looks
  like a popup that cannot be typed into while its Escape still works. Ask and
  approve grab the entry; form grabs the first field.
- The grab is guarded with the entry's parent. In cache-mode approve the entry has
  been removed, and grabbing a parentless entry poisons pointer input for the
  whole window.
- Action glyphs are rebuilt on every placement. Reusing module-level glyph widgets
  let a cached approve re-parent them mid-gesture, which left the gesture stuck on
  the shared widgets and killed pointer input for every later window: window one
  works, window two onward has no hover and no clicks while the keyboard still
  works. The window itself is still reused; only the glyphs are fresh.
- The window is a centred overlay layer with keymode EXCLUSIVE while visible, and
  there is no auto-hide on focus loss. Answering or cancelling is the only exit.
- Return submits and Escape cancels. For ask and approve the entry owns Return;
  for confirm, choice and form the window controller does.
- A path-shaped placeholder seeds the entry as real text, so notes' save-as
  default path and zenity's `--entry-text` land in the field with the caret at the
  end. Any other placeholder stays a hint, and masked or number modes never seed.
- A path-shaped entry runs the shared Tab-cycling autofill: Tab fills the next
  completion as a selected ghost, Shift+Tab cycles back, Right locks it in, and
  Enter submits the text as shown. A `*` or `?` last segment previews that
  directory's matches instead. The cycle resets on close, and each form field owns
  its own instance.
- `confirm` renders optional `okLabel` and `cancelLabel` as text beside the glyph
  they name. They are labels, not buttons; the glyph stays the click target.
- The note line belongs to cache-mode approve, and every other kind must clear it.
  It was set once and never reset, so a single cached approval leaked
  `Sudo credentials are cached — no password needed` into the next confirm.
- Approve and choice lists scroll inside a scroller capped by
  `max-content-height` (320 px). GTK CSS has no `max-height`; the declaration is
  inert and GTK logs a CSS critical at every start.

## Approving sudo commands

The caller probes its own sudo slot (`sudo -n -v` in the caller's process) and
passes `cacheValid`, and promptd trusts it. sudo caches credentials per terminal,
or per parent pid when there is no tty, so promptd's own probe measures a
different slot — trusting it showed "cached" while the caller needed a password.

- `cacheValid: true` — no password field, the muted note, no watch, and ✓ commits
  directly.
- `cacheValid: false` — password field, no watch.
- No `cacheValid` (a direct caller) — promptd's local `sudo -n -v` decides, and a
  cached slot also gets a watch that re-probes before the final ✓.

Validation runs `sudo -S -k -v` with the password on stdin, inside promptd. `-k`
makes it independent of any cached credential, so a warm slot cannot silently
accept a wrong password. A wrong password turns the entry and its mask dots red,
keeps the window open, and after three attempts closes it once with
`{decision:"auth-failed", error, attempts}`. The caller then sends the critical
notification.

During validation the window is fully locked and a spinner glyph appears; the lock
is bounded by an 8 s force-exit. Both the spinner and the sensitivity flag must be
reset on every placement and in the finish and fail paths, or the next password
window shows a spinner that never stops or an entry that cannot be typed into.

## Password hygiene

- `Gio.File.new_tmp` returns a `GFileIOStream`. Unwrap `output_stream` before
  `put_string`; the automatic conversion does not exist, and the throw leaves the
  window open with a dead password path.
- The temporary file is created 0600 through `unix::mode` and gets a trailing
  newline for the askpass protocol.
- Approve requires a non-empty password, and number mode validates on submit.

## Config

The app ships the usual trio, and the schema declares no keys: nothing in promptd
reads a config value, so `additionalProperties: false` rejects every write.

## Clients

`clients/*.sh` are the installed dialog wrappers, one script per name, plus
`clients/promptd-client.sh`, the shared library they source and never execute.
`setup.sh` links only the wrappers into `~/.local/bin` under their bare names,
because every caller reaches them by name:

| Name | Reached by |
| --- | --- |
| `prompt` | yad-compatible dialogs |
| `zenity` | anything calling zenity; shadows `/usr/bin/zenity` on PATH |
| `pinentry-promptd` | gpg-agent's `pinentry-program` |
| `ssh-askpass-promptd` | `SSH_ASKPASS` |
| `sudo-approve-askpass` | `SUDO_ASKPASS` |
| `sudo-approve-password-cat` | the approve flow, printing the file `SUDO_APPROVE_PASSWORD_FILE` names |

A wrapper resolves its own path through `readlink -f` before sourcing the library
beside it, so one file serves a call from the tree and a call through the
installed symlink. Anything promptd cannot represent faithfully — `--file-selection`,
`--progress`, `--scale`, multi-column lists — execs the real binary with the
original argv, as does an unreachable promptd.

## Lifecycle

The window is reused across prompts, and it accumulates broken state across many
show and hide cycles. If a prompt misbehaves, restart the app rather than
reasoning about the accumulated state.
