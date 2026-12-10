# tinshell

[![CI](https://github.com/tinoy1336/tinshell/actions/workflows/ci.yml/badge.svg)](https://github.com/tinoy1336/tinshell/actions/workflows/ci.yml)

A desktop shell for Hyprland. It is a set of AGS (Astal/GTK4) apps running on
gjs, built as one repository with `apps/*` npm workspaces.

Two deployment shapes share one codebase:

- **Shell** — the production shape. One process hosts every app under the bus
  name `io.Astal.shell`, started by `tinshell-shell.service` at login. One
  bundle, one warm cache.
- **Islands** — the development shape. Each app runs in its own process under
  its own bus name (`io.Astal.dock`, `io.Astal.notes`, …), so a reload is
  targeted and a broken app cannot take the rest down.

Both shapes run the same static bundle built from `common/host/entry.ts`. The
set of apps is chosen at runtime from `TINSHELL_HOST_SET`, so no code is
generated per shape.

## What is in here

| App | What it is |
| --- | --- |
| `dock` | the dock band: applet discs (performance, battery, media, volume, brightness, screengrab, wifi, bluetooth, workspaces, keyboard, lockSession, power) and the applet OS-call backend every other host reads state through |
| `launcher` | the launcher, including its `!` bang modes (`!p`, `!a`, `!code`, `!def`, `!epoch`, …) and emoji mode |
| `notifications` | the notification centre, the popup overlay, and the `org.freedesktop.Notifications` daemon |
| `keyboard` | the on-screen keyboard, gated on `keyboard.enabled` |
| `clipboard` | the cliphist capture loop and the clipboard picker |
| `promptd` | the prompt/input dialog service (askpass, approvals, forms, choices) and the dialog wrappers it installs |
| `portal` | an `xdg-desktop-portal` FileChooser backend |
| `polkit` | a polkit `AuthenticationAgent` that answers through promptd |
| `notes`, `files`, `annotate`, `media` | the desktop apps: floating notes, a file browser, a screenshot annotator, a player and image viewer |
| `greeter` | the greetd login screen, the in-session lock screen, and the boot passphrase screen, each in its own compositor |

`dock`, `launcher`, `notifications`, `keyboard` and `clipboard` are the five
interactive surfaces. The rest are services or desktop windows.

## Requirements

Arch or EndeavourOS. The stack is Hyprland, `gjs`, `gtk4-layer-shell`, the
Astal typelibs, and `ags` from the AUR package `aylurs-gtk-shell` (the older
official `ags` package will not do). `setup.sh` carries the full list and
installs it.

Beyond the base set:

- GLib 2.84 or newer — the launcher imports `gi://GioUnix`.
- `ttf-jetbrains-mono-nerd` — without the Nerd Font the dock icons and launcher
  glyphs render as boxes.
- `greetd`, `libastal-greetd-git` and `libastal-auth-git` for the login and
  lock screens.
- `hyprgrass` built through `hyprpm`. It is not packaged, so `setup.sh` prints
  the commands instead of running them.

Two generated typings trees are deliberately absent from the repository:
`@girs/` comes from `ags types`, and `shim-types/` from
`npm run gen:shim-types`. Both are functions of the installed toolchain and are
gitignored, so a fresh checkout cannot typecheck until they exist. `./setup.sh`
generates both.

## Install

```bash
git clone https://github.com/tinoy1336/tinshell.git
cd tinshell
./setup.sh
```

`setup.sh` is idempotent. It installs packages, runs `npm install`, regenerates
the typings, links `tinshell-mode`, `tinshell-host`, `tinshell-route` and the
promptd clients into `~/.local/bin`, installs every unit template, enables
`tinshell-shell.service` and `tinshell-warm.service`, disables
`hyprpolkitagent.service` (one agent per subject slot), and then runs the steps
that need root one at a time: the `input` group, the `asus_nb_wmi`
`tablet_mode_sw=2` option, the battery charge-threshold udev rule and its scoped
`sudo` rules, and the greeter deploy to `/etc/greetd/`.

The tree may live anywhere. Every script resolves itself from its own location,
`TINSHELL_HOME` overrides that when a caller has already resolved it, and the
installer renders `__TREE__` and `__HOME__` into the units and desktop entries
it writes. `node scripts/check-paths.mjs` enforces that, and CI runs it.

## Running it

```bash
systemctl --user start tinshell-shell        # the production shape
tinshell-mode                                # status: which instance hosts what
tinshell-mode island                         # every long-running app as its own island
tinshell-mode island launcher                # just one
tinshell-mode shell                          # back to one process
```

`tinshell-host` is the distributor underneath both shapes:

```bash
tinshell-host start shell                    # the shell preset
tinshell-host start dock,notes               # an ad-hoc combination
tinshell-host start launcher --name scratch  # a named single-app instance
tinshell-host status
```

## Talking to a running instance

Every app registers its commands prefixed with its own name, so the
process-global registry never collides (`files open` and `media open` are
different paths):

```bash
ags list                                          # live instances
ags -i shell request ""                           # the namespaces that instance serves
ags -i shell request "launcher toggle"
ags -i shell request "dock config get layout.position"
ags -i dock request "dock toggle"                 # an island, same prefixed path
```

Keybinds and scripts do not name an instance. They go through the router, which
finds the first live instance serving that app — `common/shell/route-map.conf`
first in map order, then any other live instance — and cold-starts the map's
first entry only when nothing serves it:

```bash
tinshell-route launcher toggle
tinshell-route --no-start clipboard toggle        # live instances only; exits 2 on a miss
```

Bare `ags request` (no `-i`) targets the default `ags` instance, which nothing
here uses. It answers `instance "ags" is not runnning`.

A change under `apps/` or `common/` reaches a running instance only when that
instance restarts: the process serves the bundle it booted.

## Checks

```bash
npm ci
npm run check                # biome, shim types, tsc, config schemas, hypr rules, palette, probes
npm run typecheck            # tsc alone, both programs
npm run lint                 # biome check alone
npm run check:schemas        # generated config.schema.json files match their sources
npm run check:hypr-rules     # generated compositor fragments match the rule data
npm run check:palette        # the generated colour carriers match the pinned palette
npm run build:all            # every shipped artifact, through the one bundler
npm run check:builds         # every artifact against the sources it was built from
```

`npm run check` resolves the `ags` toolchain through `@girs` and `shim-types`,
so it only runs on a machine that has them. CI cannot, and does not pretend to:
`.github/workflows/ci.yml` runs biome, the schema gate, the probes that need no
`gi://`, the palette gate, the path gate, shellcheck at the error tier, gitleaks,
and a commit-message check. The header of that file states what is missing and
why.

## Layout

| Path | Purpose |
| --- | --- |
| `apps/<app>/` | one directory per app: sources, `mount.ts`, a debug `app.ts`, the config trio, compositor rule data, and the app's spec sheet |
| `common/` | cross-app infrastructure: the card substrate, applet machinery, config loader, router, media and path layers. Not a workspace — imported through the `@common/*` alias |
| `common/host/` | `entry.ts` (the universal entry) and `registry.ts` (the static app import map) |
| `common/shell/` | the launch path: `tinshell-host.sh`, `tinshell-boot.sh`, `tinshell-route.sh`, `tinshell-mode.sh`, `run.sh` (the bundler), the bundle guard and stamp, and the route map |
| `common/applets/` | the shared applet substrate: the binding, the row renderer, the OS domains, and the backend the dock hosts |
| `scripts/` | the artifact registry, the generators (schemas, compositor rules, shim types, emoji), and the build and freshness gates |
| `systemd/` | unit templates, plus the tmpfiles and pacman hook files the root steps install (`__TREE__` and `__HOME__` are substituted at install time) |
| `setup.sh` | the machine bootstrap |

`apps/<app>/AGENTS.md` is the contract for that app. `common/applets/AGENTS.md`
and `common/shell/AGENTS.md` are the contracts for the shared substrate and the
build path.

## Where to read next

- [`AGENTS.md`](AGENTS.md) — the operational contract: launch path, addressing,
  config model, build and freshness gates, compositor rule generation, and the
  binding gaps that bite.
- [`CONTRIBUTING.md`](CONTRIBUTING.md) — branch and commit shape, what CI
  checks, how to verify locally, and what a reviewer applies.
- The app spec beside the app you are about to touch.

## Licence

MIT. See [LICENSE](LICENSE).
