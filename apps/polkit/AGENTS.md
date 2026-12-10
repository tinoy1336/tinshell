# AGENTS.md — polkit

The polkit authentication agent. It has no UI of its own: it catches polkitd's
`BeginAuthentication` calls and answers them through a themed promptd input
dialog, running the polkit-127 PAM handshake in the process. Read the root
[`AGENTS.md`](../../AGENTS.md) first.

## Identity

| | |
| --- | --- |
| Instance / bus | in shell: inside `shell`; dev island: `polkit` (`io.Astal.polkit`) |
| Unit | `tinshell-polkit.service`, installed for development and not enabled |
| Windows | none. All UI is promptd's, selected by its own `promptd` blur rule |
| Launch path | `tinshell-host.sh start polkit --foreground`; this app has no `run.sh` |
| Log | `/tmp/tinshell-polkit-debug.log` — a systemd launch has no tty |

## Protocol

The authority is `org.freedesktop.PolicyKit1` at
`/org/freedesktop/PolicyKit1/Authority` on the system bus, with
`RegisterAuthenticationAgent` and `UnregisterAuthenticationAgent`.

The agent object is `org.freedesktop.PolicyKit1.AuthenticationAgent`, exported at
`/org/freedesktop/PolicyKit1/AuthenticationAgent` on the same system-bus
connection that registered it. polkitd records the caller's bus name and path and
cannot reach a session-bus name, so a second connection would fail.

polkit 127 changed three things that matter here:

- The subject kind is `unix-session` with a `session-id` detail. The old
  `session` kind is rejected with `Unknown subject of kind`.
- The agent no longer answers with a secret. `AuthenticationAgentResponse`,
  `…Response2` and `…Response3` require a root caller (`Only uid 0 may invoke this
  method`) and carry no password.
- PAM runs in `polkit-agent-helper-1`, reached through the socket-activated
  `/run/polkit/agent-helper.socket`. The setuid helper is not installed on this
  machine, so the socket is the only path.

The conversation over that socket: the agent writes the user and then the cookie,
the helper answers `PAM_PROMPT_ECHO_OFF <escaped prompt>`, the agent writes the
password, and the helper answers `SUCCESS` or `FAILURE` and then calls
`AuthenticationAgentResponse3` itself as root. The helper reads the peer uid and
pidfd from the socket, so the agent must stay alive for the whole conversation.

Cancellation is a close without a password. The helper's PAM conversation fails,
polkitd ends the session deterministically, and the agent answers the held
invocation with a `Cancelled` error.

## The held reply

`BeginAuthentication`'s reply is held until the outcome is known. polkitd's
challenge callback fires on that reply, and its `gained_authorization` is set only
by the root helper's response — so replying eagerly ends the challenge as a
failure. The symptom is a `pkexec` that fails in about 30 ms while the dialog
stays open and orphaned.

The reply is sent exactly once: success after `SUCCESS`, otherwise a
`org.freedesktop.PolicyKit1.Error.Cancelled` (dismissed, timed out, promptd error,
or no `unix-user` identity) or a `…Error.Failed` (PAM failure).
`CancelAuthentication` replies too.

## State per cookie

1. Resolve the `unix-user` identity from the identities array. Password only;
   TOTP and fingerprint are out of scope.
2. Spawn `tinshell-route promptd "input <b64>"` with a masked payload whose title
   is the action's icon name or `Authentication required`, and hold the
   invocation.
3. On a password, resolve the user name with `id -un <uid>`, connect the helper
   socket, write the user, the cookie and the password, and watch for the outcome.
4. On cancel, error or timeout, run the same conversation with an empty password
   and answer dismissed.

A second `BeginAuthentication` while one is open fails the old cookie fast — the
prompt is killed, the helper closed and a `promptd close` sent — and then serves
the new one. promptd rejects a second window with
`error: busy: another prompt is open`.

The router, never `ags -i promptd`, is the call path: in production promptd is an
eager member of the shell instance and no `promptd` bus name exists, so a direct
instance call answers `instance "promptd" is not runnning` and the dialog never
opens.

## Command surface

`polkit status`, `polkit register`, `polkit unregister`, `polkit debug ping`.

## Integration

`setup.sh` installs the unit and disables `hyprpolkitagent.service`. Two agents
must never race the `(subject, locale)` registration slot: only one agent per
subject and locale can hold it, and a second registration silently replaces the
first.

## Gotchas

- The subject session must be the session polkitd derives for this process, or
  registration fails with `Passed session and the session the caller is in
  differs. They must be equal for now.` polkitd derives it from the caller's
  pidfd and cgroup, and when the process has no session scope, from the caller's
  uid to the user's active graphical session. A systemd user service — the dev
  unit and the production shell alike — lives in `user@.service`, so the display
  fallback is the one that answers. `resolveSessionId()` mirrors that order:
  `loginctl show-session self -p Id --value`, else
  `loginctl show-user <user> -p Display --value`.
- The first row of `loginctl list-sessions` is the lingering manager's session.
  Naming it is always wrong.
- `XDG_SESSION_ID` is not in the user manager's environment and is not what
  polkitd reads.
- The identity's `uid` arrives wrapped. `parameters.deep_unpack()` does not unpack
  variants recursively, so reading `.uid` yields a variant, `id -un` receives
  `[object variant of type "u"]`, and every authentication fails before the helper
  is dialled.
- `register_object` takes five arguments. `Gio.bus_get_sync` is used once rather
  than the async form, which is callback-only in this binding.
- Never log a password. Log cookie ids and outcomes.
- promptd's `input` returns the password on stdout with exit code 0 even on
  cancel. Check the `error:` prefix, never the exit code.
- The helper escapes prompts with `g_strescape`. Match the prefix only; never
  parse the prompt text.
- A PAM failure reports 127 `Not authorized`; a dismissed request reports 126
  `Request dismissed`.

## Testing

```bash
systemctl --user start tinshell-shell
ags -i polkit request "polkit status"
pkexec /usr/bin/whoami
busctl --system tree | grep AuthenticationAgent
```

The registered session id must be the active graphical session from
`loginctl show-user <user> -p Display --value`, not the manager session. A restart
of the app must re-register by itself; if it does not, it is not registered at all.
