# AGENTS.md — greeter

The pre-login login screen, the in-session lock screen, and the strip of applets
they both draw. This app is not part of the shell: it runs as another user, before
any session exists, in its own compositor. Read the root
[`AGENTS.md`](../../AGENTS.md) first.

## Three modes

`apps/greeter/mode.ts` decides which one is running:

| Mode | Entered by | What it is |
| --- | --- | --- |
| login | no flag; started by greetd | the real login screen over `$GREETD_SOCK`, and hands the session to greetd |
| lock | `TINSHELL_GREETER_MODE=lock` | the in-session lock, launched by `hypridle`'s `lock_cmd`, using `Gtk4SessionLock` and `AstalAuth.Pam` |
| preview | `TINSHELL_GREETER_PREVIEW=1\|login\|lock` | a windowed prototype in the live session: no greetd IPC, no session lock, no PAM |

Preview mode exists so the card can be worked on without touching the machine's
only login path.

## Deployment

The deployed set is under `/etc/greetd/`:

| Path | Content |
| --- | --- |
| `/etc/greetd/tinshell-greeter.sh` | the bundle, with `tinshell-greeter.sh.stamp.json` beside it |
| `/etc/greetd/tinshell-greeter/config.json` | the live config, seeded on first deploy and preserved after |
| `/etc/greetd/tinshell-greeter/config.defaults.json`, `config.schema.json` | the shipped defaults and schema the live file merges over |
| `/etc/greetd/tinshell-greeter/dock/config.*` | the dock trio, because the strip renders dock applets with dock config |
| `/etc/greetd/config.toml` | greetd's own config |
| `/etc/greetd/greeter.lua` | the greeter compositor's config, including its blur rule and the brightness keys |
| `/etc/pam.d/greetd` | the PAM stack |

The live config is a seed, so it is created when absent and preserved when it
exists. The payload files are always replaced, because no merge channel exists for
them and preserving one would silently stop shipping a fix. `--force` re-seeds the
live config and prints the md5 it destroyed; `--no-build` deploys the bundle
already in `dist/` and is still refused when its stamp does not match the sources.

`install.sh` verifies the stamp before it touches anything under `/etc/greetd/` and
exits 3 on a payload that would not be the sources it claims.

## Build

```bash
apps/greeter/build.sh       # the login bundle
apps/greeter/build-lock.sh  # the lock bundle
apps/greeter/install.sh     # verify, then deploy (needs root)
```

Both bundles are built by the invoking user. A root build leaves root-owned
artifacts in the checkout.

The bundle must be self-contained: the greeter user cannot read the session
user's home, so everything, `common/` included, is inlined by the bundler and all
config comes from `/etc/greetd/`.

## The strip

The strip is the shared applet renderer mounted on an embedded container rather
than on a layer surface — the same renderer the dock uses, with the greeter's own
substrate. Its applets come from `dock.applets` in the greeter config.

The greeter binds the domains that need no session in process: battery,
brightness, cpu, system, power-profile, tlp, and a deliberately narrow `fs` whose
only permitted writes are the battery charge cap and its machine-level intent file.
The session domains it needs — MPRIS and the media window — come over the applets
socket, because no session bus exists yet. The Power applet's actions call logind
directly.

`apps/greeter/strip/backend.ts` owns that split, and it is the only place in the
tree that binds `storeRead: "transport"`.

## Config

`defaultUser`, `defaultSession`, `appearance.*` (clock and date format, clock and
picker visibility, card and field widths) and `dock.applets` with
`dock.marginBottom`.

## Compositor

`/etc/greetd/greeter.lua` belongs to the greeter's own compositor, and
`hyprland.lua` is not loaded there. It carries the `greeter` blur rule and the
`XF86MonBrightnessUp` and `XF86MonBrightnessDown` binds, which exist nowhere else:
those keys work at the login screen only through that file. A config deployed
before the binds existed passes a blur-rule check and still has no brightness keys,
so check for them separately.

```bash
sudo install -Dm644 apps/greeter/templates/greeter.lua /etc/greetd/greeter.lua
```

Copy the config alone when only the keys are missing. `install.sh` re-deploys the
bundle, both config schemas and PAM along with it, which a keybind change does not
need.

## The session start

Greetd reads the session environment before the PAM session opens, so
`XDG_SESSION_TYPE` and `XDG_CURRENT_DESKTOP` must come from the greeter's
`start_session` call and never from a profile wrapper.

One `AstalGreet.Greeter` object serves the whole app lifetime, and its signal
handlers read a mutable holder that every submit refreshes, so a retry posts the
current values rather than the first attempt's.

A failed authentication unlocks the card with the password text kept and the mask
red; the red clears on the first edit. There is no automatic retry — a retry is a
second submit.

The card never prints a PAM return code. `login/auth-failure.ts` maps what greetd
and PAM actually send onto a sentence a person can act on:

- A refused credential reads `Wrong username or password. Try again.`, or
  `Wrong password.` in lock mode.
- An expired password says to change it from a text console.
- A locked account says an administrator has to unlock it, and pam_faillock's own
  sentence is shown as written because it carries the attempt count.
- A stack failure reads `The login service is unavailable.` with the raw string on
  the line beneath it. This screen is the only interface the machine has, so the
  evidence an administrator needs stays visible.
- A `start_session` failure after a successful authentication says the login was
  accepted and the session could not start. Retyping the password cannot help.
- Caps Lock comes from the last key event on the password field and is appended to
  the failure line while it is on.

Greetd formats PAM failures as `<pam function>: <PamReturnCode>` and delivers them
on `cancelled`, not on `error-message`. An `error-message` carries only a PAM
conversation message.

## Gotchas

- `start-hyprland` passes everything after `--` to the compositor.
  `start-hyprland -- --verify-config -c <file>` syntax-checks a config without
  starting one.
- greetd ships the `greeter` user and `/etc/pam.d/greetd`. The PAM file is a
  payload: a fix reaches the machine only by deploying it.
- The setup script checks `/etc/greetd/greeter.lua` for the blur rule and, apart
  from it, for the brightness binds. A file that passes the first check can still
  lack the keys.
- The lock bundle runs as the session user from `dist/`, launched by `hypridle`.
  Its config is the same trio, and it carries no last-user state, because the lock
  authenticates the process owner.
