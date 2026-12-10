# AGENTS.md — keyboard

The on-screen keyboard: thumb and compact layouts, shown by tablet mode or by the
dock applet. A real standalone app: inside the shell in production, island
`keyboard` (`io.Astal.keyboard`) in development. Read the root
[`AGENTS.md`](../../AGENTS.md) first.

## Identity

| | |
| --- | --- |
| Instance / bus | in shell: inside `shell`; dev island: `keyboard` (`io.Astal.keyboard`) |
| Unit | none; production is `tinshell-shell.service` |
| Layer namespace | `keyboard-main`, under the `keyboard-` prefix, owned by `identity.ts` |
| Compositor rule | blur `keyboard-.*` (`ignore_alpha 0.2`) in `hypr-rules.ts` |
| Router | `keyboard=shell,keyboard` |
| Keybind | none — touch-first by design; it comes up on tablet mode or from the dock applet |

## The gate

`keyboard.enabled` decides whether the app exists in the process, and it is read
at startup: editing it needs a restart. The default is `true`; the app's schema
default is `false`.

When the gate is off, `mount.ts` registers a stub at `["keyboard"]` that answers
`keyboard: disabled (keyboard.enabled=false)`, and no keyboard module is imported
at all. The dynamic imports defer under the bundler, so the keyboard's GI imports,
widget trees and module bodies never execute. That is the memory guarantee: a
disabled keyboard costs nothing.

## Sources

- `Main.tsx` — the surface window and its control object (show, hide, rebuild),
  plus the layout state store.
- `keys/` — key definitions and `repeat.ts`, the client-side key repeat, whose
  `stopRepeat()` runs on shutdown.
- `layouts/` — layout sets.
- `tablet.ts` — the tablet watcher: a long-lived helper child in poll mode that
  re-reads `EVIOCGSW` and the accelerometer every 500 ms and emits on change. The
  child is refcounted per request, so a shell that also hosts the dock runs one
  poll loop for the machine switch. The shared `createTabletWatchdog` core runs
  with `fallback: "never-enter"`, so garbage accelerometer data never latches
  tablet mode.
- `style.ts` — the CSS builder, whose `refreshCss()` rebuilds the `appearance.*`
  tokens.
- `commands.ts`, `config.ts`, `log.ts` — request surface, store and gate, logger.

## Config

| Key | Purpose |
| --- | --- |
| `enabled` | the gate (startup-read) |
| `keyScale` | key size scaling |
| `repeat.delayMs`, `repeat.rateHz` | key repeat |
| `showMode` | show policy, default `hide` |
| `autoTextApps` | apps that auto-show the keyboard |
| `appearance.*` | panel, key and text colours, all rebuilt by `refreshCss()` |

## Runtime state

The active layout is not configuration. The surface switches it itself (the
`layout` keycap, the dock applet's mode step, `keyboard layout set|next`), so
storing it as config would rewrite the tracked live config file on every toggle.
It lives in the app's state store instead, at
`~/.local/state/tinshell/apps/keyboard/state.json`, under the key `layout`
(`standard` or `thumbs`).

There is no `layout` config key. A value left over in the live config from before
the store existed is adopted on mount, in the order state, then the leftover key,
then `standard`, and the key is then pruned from the live tree — the closed root
schema would make the next `keyboard config reload` refuse the file.

## Command surface

All prefixed `["keyboard", …]`:

| Path | Answers |
| --- | --- |
| `keyboard toggle`, `show`, `hide` | surface visibility |
| `keyboard ping` | `pong` |
| `keyboard rebuild` | rebuild the key rows after a layout or scale change |
| `keyboard status` | layout, show mode, visibility, shift and caps |
| `keyboard key <key>` | inject a key |
| `keyboard repeat get` | repeat state |
| `keyboard layout get\|set\|next` | the layout; `get` reads the state store |
| `keyboard show-mode get\|set` | show policy |
| `keyboard tablet get\|set` | tablet-mode override |
| `keyboard config get\|set\|reload`, `config all` | live config |
| `keyboard debug css`, `debug tree` | introspection |

## Lifecycle

`keyboardMount()`, in order:

1. Ensure the `ydotool` daemon is up before any key goes out:
   `systemctl --user is-active ydotoold`, otherwise
   `systemd-run --user --unit=ydotoold --collect ydotoold`.
2. `kbRefreshCss()` for the appearance tokens.
3. Build the window once and expose its control to the dispatcher.
4. `startTabletWatchdog()`.
5. On live config changes, rebuild the rows and refresh the CSS. The facade
   filters the change, so only a keyboard subtree edit fires it.

Shutdown stops the key repeat.

## Gotchas

- `ydotoold` must never be killed mid-press: the input device vanishes under the
  application that was typing. It is managed as a systemd user unit for that
  reason, not started per press.
- Tablet mode needs membership of the `input` group for `EVIOCGSW` reads, and a
  re-login before the group applies. `setup.sh` adds it; `keyboard tablet set
  on|off|auto` overrides the reading.
- The gate is evaluated when `mount.ts` is imported, so the island and the shell
  respect it identically.
