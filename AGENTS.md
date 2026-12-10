# AGENTS.md — the tinshell operating contract

Read this file before touching anything in the tree, then the spec of the app or
the subtree you are about to work in. Every app spec assumes the rules here.

## What this is

A Hyprland desktop shell written as AGS (Astal/GTK4) apps on gjs. `apps/*` are
npm workspaces; `common/` is cross-app infrastructure imported through the
`@common/*` alias.

One codebase runs in two shapes:

- **Shell** — the production shape. One process, bus `io.Astal.shell`, started by
  `tinshell-shell.service`. The set is the preset `TINSHELL_HOST_SET=shell`.
- **Islands** — the development shape. One process per app, each under its own
  bus name, so a reload is targeted and a crash stays local.

Both are served by ONE static bundle built from `common/host/entry.ts`. The app
set is chosen at runtime, so no code is generated per shape.

## The two sources of truth for hosting

1. `common/shell/apps.json` — the manifest. Per app: the `css` and `mount`
   export names, `unmount` where the app has one, `unit` for a dev systemd unit,
   and `lazy: true` for an on-demand desktop app. `tinshell-host`, `tinshell-mode`
   and the boot fleet all read it, and `setup.sh` installs every unit it names.
2. `common/host/registry.ts` — the static import map, with constant import
   specifiers because the bundler statically resolves them. It holds
   `CANONICAL_ORDER`, `LAZY_APPS` (`notes`, `files`, `annotate`, `media`) and the
   per-app `restoreIf` predicates.

An app missing from the manifest is not hostable. An app missing from the
registry registers no namespace and every request answers
`error: unknown command`. `common/shell/new-app.sh <name> [--desktop]` writes
both, plus the app directory.

A declared export name that the module does not actually export fails by name:
`RegistryExportError` names the app and the missing exports, the app is skipped,
and the instance still boots with every other app working. It is not a silent
`undefined`.

## Environment the launch path sets

`tinshell-host.sh` is the one place these are applied, so every shape gets the
same values:

| Variable | Meaning |
| --- | --- |
| `TINSHELL_HOST_SET` | comma-separated app set of this instance |
| `TINSHELL_HOST_INSTANCE` | the instance name (default `shell` for the preset, otherwise the sorted set joined with `.`) |
| `TINSHELL_HOST_ENTRY` | `common/host/entry.ts` |
| `TINSHELL_HOST_NAME` | `universal`, the bundle name |
| `TINSHELL_SHELL` | `1` when the set has an eager member; unset for a pure-lazy set |
| `TINSHELL_HOME` | the tree root, so an app resolves the tree it was launched from |
| `TINSHELL_CRASH_LOG` | the crash tee target, default `/tmp/tinshell-crashes.log` |
| `TINSHELL_BUNDLE_CACHE` | `0` skips the cache read |
| `TINSHELL_BUNDLE_FORCE` | `1` rebuilds even on a cache hit |
| `TINSHELL_BUNDLE_WARM` | `1` builds and exits without launching |
| `TINSHELL_BUILD_RECEIPT` | the per-run warm/probe receipt (see Artifacts) |

The same function also exports the session identity block: `WAYLAND_DISPLAY`,
`DISPLAY=:0`, `XDG_CURRENT_DESKTOP=Hyprland`, `XDG_SESSION_TYPE`,
`XDG_SESSION_DESKTOP`, `DESKTOP_SESSION`, `MOZ_ENABLE_WAYLAND`,
`_JAVA_AWT_WM_NONREPARENTING`, the Mesa EGL vendor pin, the AMD Vulkan ICD pin
and `GSK_RENDERER=gl`.

`tinshell-host env` prints that block. Anything that spawns an app without going
through `tinshell-host start` must apply it first — the boot fleet does exactly
that, and the reason is that a gjs app started with a missing `DISPLAY` dies
about a second into Gtk init with exit code 0 and no error message.

`TINSHELL_SHELL` is not "this is the shell". It is "this instance is resident",
which is true of every instance hosting an eager member, islands included. The
production shell is the instance named `shell`.

## Lazy apps

`notes`, `files`, `annotate` and `media` load on the first request naming them
and unload after their last window closes.

- A resident instance registers the lazy apps that are NOT in its own set
  (`registerLazyApps(lazyNotInSet)`), so a dock island lazy-loads notes on the
  first routed request exactly as the shell does.
- `<app> quit` in a host that lazy-hosts the app unloads the app. It never quits
  the host process.
- The loaded set is remembered per owner in `$XDG_RUNTIME_DIR/tinshell/`: the
  shell writes `lazy-loaded.json`, every other resident instance writes
  `lazy-loaded-<instance>.json`. Islands never read each other's set.
- Each app also has a durable `restoreIf` signal, which reads state that is
  global to the machine (notes' session file names the same open windows to every
  instance). It is the backstop for a missing memory file: unconditional in the
  shell, and in a resident island only when that island's own memory file is
  absent.
- Because that signal is global, every restore candidate takes an exactly-once
  claim: `$XDG_RUNTIME_DIR/tinshell/restore-claim-<app>`, created exclusively,
  carrying the owner instance and pid. A claim whose pid is dead is reclaimed, a
  genuine unload releases it, and a failed load keeps none. Without it, two
  resident instances booting with no memory file each adopt the same open note
  and you get two windows and two writers on one file.
- Two consecutive load failures drop the app from restore for that boot.

Two invariants hold in the shared path (`common/app/lazy.ts`):

1. The grace period is clamped to the uint32 range. A larger value overflows
   GLib's timeout interval, `timeout_add` throws inside the window's
   close-request handler, and the close aborts mid-teardown. Non-finite or zero
   means never unload.
2. The in-flight unload promise lives in a module map, never in the lazy state.
   A settled promise kept in the state re-arms `.then` on every `ensureLoaded`,
   which recurses through microtasks until the heap is gone.

CSS providers are applied once per lazy app and never removed while the process
lives. Removing one after a window closes triggers a GTK restyle storm.

## Config

Each app owns a schema-driven trio in its own directory:
`config.defaults.json`, `config.schema.ts` (the authored source) and the
generated `config.schema.json`. `config.ts` creates the store with
`createConfigStore(appConfigDir("<app>"))` and exposes it. The live file is
`~/.config/tinshell/<app>.json`.

Never edit `config.schema.json` by hand. Edit `config.schema.ts` and run
`npm run gen:schemas`; `npm run check:schemas` fails when the pair has drifted.

Cross-surface reads import the owning app rather than duplicating a rule — the
dock's Keyboard applet reads `keyboardEnabled()` from `@apps/keyboard/config`.

A setting shared by several apps is not any app's config. The media/film preview
preference lives in its own state store (app id `media-preview`), because two
hosts reading two config files would be two owners of one setting.

Per-instance state belongs in the closure a mount function creates, never at
module scope: one shell process hosts every app, so module-scope state collides
between them.

The promptd app declares no config keys at all, so its closed schema rejects
every write. Anything new that reads a config value needs a key in
`config.schema.ts` first.

## Commands

Every app registers its commands prefixed with its own name, in both shapes:
`notes ping`, `files open <path>`, `promptd askpass <b64>`, `polkit status`,
`media toggle`, `annotate save`, and the surfaces `dock …`, `launcher …`,
`notifications …`, `keyboard …`, `clipboard …`.

That prefix exists because the registry is process-global in the shell: without
it, files' `open` and media's `open` would be the same path.

`<instance> quit` is registered for every instance unless the app owns that path
itself (the dock's fading `dock quit`). `tinshell-host stop` and every mode
switch stop an instance by sending it, so an instance without a quit path cannot
be stopped cleanly.

## Launch path

```bash
tinshell-host start <set> [--name N] [--foreground] [--force] [--if-absent]
tinshell-host warm <set>        # build the bundle cache, spawn nothing
tinshell-host stop <instance>
tinshell-host list
tinshell-host status
tinshell-host env
```

`start` spawns a transient systemd user unit `tinshell-<name>` with
`Restart=on-failure`, so every shape is supervised and logs to
`journalctl --user -u tinshell-<name>`. A set given as `shell` expands to
`dock,launcher,notifications,keyboard,clipboard,promptd,portal,polkit`; the four
lazy apps ride along as lazy registrations. Extra argv after the set is forwarded
to the entry's `main()`, which is what makes `tinshell-host start notes open foo`
work.

Before spawning, `start` snapshots live instances once and refuses any app a live
instance already serves, exiting 2:

```
tinshell-host: app 'launcher' already hosted by live instance 'shell' — refusing to double-claim (use --force to override)
```

`--if-absent` turns that refusal into a no-op success, which the resident dev
units use so a unit whose app is already served goes inactive instead of
crash-looping.

One exception: a **single-app shim** — an instance serving exactly one app, as
`tinshell-mode island <app>` creates — is retired when the incoming set is
larger, because a host serving the app as part of a set supersedes it. Without
that exception, a leftover portal shim made every `tinshell-host start shell`
refuse and the desktop could never leave island mode.

`stop` sends `<instance> quit` first, because that is where an app's teardown
runs; a SIGTERM runs no app code. It then waits briefly and stops the unit
regardless, so a wedged instance still stops.

### Boot

`tinshell-shell.service` runs `tinshell-boot.sh boot`:

1. Warm the universal bundle. A failure here means the spawn will fail.
2. Spawn the shell as a foreground child.
3. Probe for the `dock` namespace within `PROBE_WINDOW_S=45` (a ceiling, not a
   timeout: a dead child breaks the loop immediately, and a cold boot can spend
   25 s inside Gtk init waiting on `org.freedesktop.portal.Settings`).
4. Healthy: block on the child and propagate its exit code to
   `Restart=on-failure`.

Unhealthy: kill the child, engage the fallback island fleet, and **exit 0**. That
exit is load-bearing. A boot script left alive as the unit's MainPID leaves the
unit reading `active` with no shell in it, so every later
`systemctl --user start tinshell-shell` is a silent no-op — and `tinshell-mode
shell` has already stopped the islands by then, leaving no surface at all. Exit 0
is a success result, so `Restart=on-failure` does not re-run boot, the unit goes
`inactive`, and the fleet stands in its own units.

Every fleet app runs in its own unit — the manifest's `unit` where it has one,
otherwise a transient `tinshell-<app>` — never a forked child of the boot script,
which would sit in the shell unit's cgroup and be killed with it.

Restart exhaustion (3 failures inside `StartLimitIntervalSec=60`) fires
`OnFailure=tinshell-islands-fallback.service`, which runs
`tinshell-boot.sh fleet` after waiting one probe window, so a shell that is merely
recovering is left alone. A unit stuck in `start-limit-hit` needs
`systemctl --user reset-failed tinshell-shell.service` before the next start.

`tinshell-warm.service` is a oneshot that runs
`scripts/build-all.sh --quiet` at boot, so the login start is a cache hit. It
needs `loginctl enable-linger` so the user manager runs before login.

### Crash log

Every instance's stderr tees into `/tmp/tinshell-crashes.log`, applied on both
spawn paths (the foreground exec and the transient unit's wrapper), and re-emits
to stderr so the journal keeps its copy. gjs uncaught exceptions land there as
`JS ERROR:` lines.

Two paths are not covered: a bare `ags run apps/<app>/app.ts`, which only reaches
the journal, and the greeter, which is a different user and compositor. The file
is on `/tmp` and is truncated at reboot.

## Addressing

```bash
ags list                                    # live instances
ags -i shell request ""                     # namespaces that instance serves
ags -i shell request "launcher toggle"
ags -i notes request "notes open foo"       # an island, same prefixed path
```

Bare `ags request` and `ags quit` target the default `ags` instance, which
nothing here uses. They answer `instance "ags" is not runnning` — every app is
addressed explicitly.

`tinshell-route.sh [--no-start] <app> <command…>` routes to the first live
instance hosting that app: `common/shell/route-map.conf` in map order first, so a
dev island never hijacks a keybind while the shell is up, then any other live
instance, so a dynamic combination routes with no map edit. Only when nothing
serves the app does it cold-start the map's first entry, `flock`-serialized and
waited on for up to 15 s.

An app with no map entry (`applets`, which rides whichever instance hosts the
dock) is live-scan only and is never cold-started: a brightness keybind must
never spawn a dock.

Exit codes are part of the contract. `ags … request` exits 0 for every reply,
`error: …` included, so the router maps a reply whose first line starts with
`error:` to exit 1. Every other reply keeps the CLI's own exit code. A JSON
envelope is deliberately not mapped: `tinshell-route applets …` answers
`{"ok":true,…}` or `{"ok":false,…}` and its clients read the envelope only on
exit 0. `--no-start` exits 2 when nothing live serves the app.

Keybinds, the `ensure-*.sh` wrappers and the promptd clients all go through the
router.

## Modes

```bash
tinshell-mode                 # status: per-app host instance and unit state
tinshell-mode shell           # stop islands, start the shell unit
tinshell-mode island          # stop the shell, start every long-running island
tinshell-mode island <app>    # stop the shell, start one island
tinshell-mode toggle          # shell live ? island : shell
```

`tinshell-mode shell` reports `shell up` only after the instance answers, so a
refused switch reads as a failure instead of a success. The status table is
probe-based: an app hosted by several live instances lists all of them, and a
lazy app appears only when it is actually loaded somewhere (`lazy status` is the
side-effect-free probe; any other request naming the app would load it).

Before development work, switch to island mode. A change under `apps/` or
`common/` reaches a running instance only when that instance restarts, because
the process serves the bundle it booted:

```bash
systemctl --user restart tinshell-shell
ags -i shell request "dock ping"     # and confirm the surface still answers
```

## Artifacts and the freshness gate

Artifacts are snapshots: the universal bundle in
`~/.cache/tinshell-bundle/universal/`, one cache per app in the same store, the
greeter login and lock bundles in `apps/greeter/dist/`, and the deployed
`/etc/greetd/tinshell-greeter.sh`.

The store root is resolved in exactly one place, `bundle_store_dir` in
`common/shell/bundle-stamp.sh`. Never spell that path anywhere else: a second
spelling is a second store, so the build fills one, the gate reads the other, and
every artifact reads stale however often it is rebuilt.

```bash
npm run build:all      # every artifact, through the one bundler; no-op when current
npm run check:builds   # every artifact against the sources it was built from
```

`build:all` takes `--force` to rebuild regardless and `--quiet` for the boot warm.
`check:builds` names every changed, added or removed source, the store it read,
and its reason per artifact: `STALE` for moved inputs, `payload` for a payload
replaced after its build, `unbuilt` or `missing` when that store never held it.

Each artifact carries a stamp sidecar (`<artifact>.stamp.json`) with the
fingerprint, the per-file source list, the payload sha256, the ags version and the
stamp format, and the wrapper itself carries `TINSHELL_BUILD_STAMP` and
`TINSHELL_BUILD_STORE`. The cache-hit test in `run.sh` is the gate's own question
over the same two values, so a build and `check:builds` cannot disagree about
whether an artifact is current. Every instance logs the artifact and store it
booted from, and `<instance> debug build` reports the same stamp.

The input set is the source set (for the universal bundle, `apps/` plus
`common/`; for a per-app bundle, the app directory plus `common/` plus every app
directory whose modules it names through `@apps/<app>/…`), the root build files,
the build path's own scripts, the ags version and the stamp format — all by
content. A `touch` rebuilds nothing; an edit always does.

`tinshell-boot.sh` mints one receipt (`TINSHELL_BUILD_RECEIPT`) for the boot run
and hands the same path to that run's warm and to its freshness probe, removing
it when the probe returns. The probe honours a receipt only while the tree's own
universal fingerprint still matches, so a source edited after the warm voids it.
No receipt means no skip: a standalone `npm run check:builds` always re-derives.

Every build runs `common/shell/bundle-guard.sh` first. A source file with no code
aborts it, and every esbuild diagnostic is promoted to a failure. esbuild exits 0
on a named import it cannot resolve, satisfies it with `undefined` and emits
`(void 0)(...)`, so a zero-byte module ships a bundle that throws
`TypeError: (void 0) is not a function` at mount and leaves a whole surface dead
with no build error.

The `/etc/greetd` deploy is gated the same way: `apps/greeter/install.sh` verifies
its stamp and refuses (exit 3) a payload that does not match the sources,
`--no-build` included. Build as the invoking user and deploy with `sudo`, so no
root-owned artifacts land in the checkout.

## Generated compositor rules

A rule, a keybind or a session-start command that belongs to a surface is data
beside that surface, never a literal in the compositor config:

- `apps/<app>/identity.ts` owns the names the compositor matches — the app_id a
  card window sets and the layer-shell namespace a surface passes. A rule imports
  the constant and never repeats the literal.
- `apps/<app>/hypr-rules.ts` owns the rules and the binds.
  `common/shell-rules.ts` owns the shell's own restart key and start hook;
  `common/session-rules.ts` owns the session-transition scrim.
- `npm run gen:hypr-rules` renders one Lua fragment per owner into
  `~/.config/hypr/rules/`. `npm run check:hypr-rules` is the gate and is part of
  `npm run check`.

Current binds, all declared in that data:

| Key | Fires |
| --- | --- |
| `SUPER + Space` | `common/shell/ensure-launcher-toggle.sh` |
| `SUPER + period` | `common/shell/ensure-launcher-emoji.sh` |
| `SUPER + TAB` | `tinshell-route notifications toggle-centre` |
| `SUPER + SHIFT + V` | `tinshell-route clipboard toggle` |
| `SUPER + N` | `apps/notes/ensure-new.sh fresh` |
| `SUPER + SHIFT + N` | `apps/notes/ensure-new.sh new` |
| `Print` | `common/shell/ensure-screengrab.sh` |
| `SUPER + 0` / `SUPER + MINUS` | focus workspace 10 / 11 |
| `SUPER + SHIFT + 0` / `SUPER + SHIFT + MINUS` | move the window to workspace 10 / 11 |
| `SUPER + SHIFT + B` | `common/shell/restart-shell.sh` |

The pieces that bite:

- A fragment is required with a wildcard `require`, so `00-placeholder.lua`
  exists to keep the pattern matching a directory that has no other fragment.
  Numeric prefixes are fixed-width three digits; the generator's ORDER table
  assigns them, and a fragment this build no longer produces is deleted.
- A bind is a top-level `hl.bind` (parse-time registration, exactly what the
  config did inline). A session-start command is NOT: it is emitted inside
  `hl.on("hyprland.start", …)`, because a top-level `hl.exec_cmd` would run while
  the config is being read.
- Keybind exec has no `~/.local/bin` on PATH, so a `cmd` is a path relative to
  the tree root and the fragment prefixes it with the tree it derives from
  `$HOME`.
- A key declared twice anywhere in the tree is a hard failure, compared
  normalized: `SHIFT + SUPER + V` collides with `SUPER + SHIFT + V`. Hyprland
  keys a bind by (modmask, key) and the later registration wins, so the earlier
  command would simply never run.
- A blur layer rule only selects the surface. The frost itself is the
  `backdrop-filter: blur(var(--tinshell-blur))` line in the surface's own
  stylesheet beside the translucent fill. A glass element that omits it is
  painted translucent with a sharp background behind it.
- Decoration is not a rule's business. `rounding`, `decorate` and `border_size`
  belong to the session config; a window rule pinning them out-ranks the
  workspace rule and keeps matching after the window is tiled.
- A size pinned in a rule is read from the app's live config at config-load
  time, falling back to its shipped defaults. A fresh float can lose a start-up
  race and receive the compositor's half-monitor default configure, and GTK4 has
  no way to resize a mapped window.

## Palette and generated carriers

The colours are not authored here. Two carriers are rendered from the house
palette: `common/shell/theme.css` and `common/css/tokens.ts`, each from a
template under `scripts/palette/` with a committed `*.record.json`.
`scripts/palette/pin.json` pins the renderer package and version, and the palette
file's repository, path, revision and digest.

```bash
npm run check:palette              # re-render in memory and compare
npm run check:palette -- --write   # re-render both carriers and their records
```

Exit 0 is current, 1 is drift, 2 means the render could not happen — a missing
palette checkout, an unreadable pin, a template that throws. Exit 2 is never
current. A palette that is not the pinned digest fails as `palette-mismatch`,
which makes taking an upstream palette move a deliberate act rather than a silent
re-theme.

A carrier is committed and never hand-edited. Both live under `common/`, which is
in the bundle's source set, so a re-rendered carrier invalidates the stamp and the
next start rebuilds from it.

## Path references

No tracked file may name where this checkout happens to live. A reference is
written for its reader: `~`, `$HOME`, the `__TREE__` and `__HOME__` install-time
tokens, the XDG directories, `/etc`, `/usr`, `/var`, `/tmp`, or a path relative to
the repository root.

```bash
node scripts/check-paths.mjs
```

The gate reads `git ls-files` and scans prose and code alike, because the gates
that select by extension never open a markdown file. A deliberate exception is a
line in `.portability-allow.txt`:

```
<path>:<line>|<detector>|<reason>
```

An entry that matches nothing is reported stale and goes away with the reference
it excused.

## setup.sh

`setup.sh` bootstraps a machine, is idempotent, and operates on the tree it lives
in (`TINSHELL_HOME` overrides that). Order of operations:

1. Preflight: Arch or EndeavourOS, and `common/` present.
2. Official packages, then AUR packages (`aylurs-gtk-shell`, `libastal-git`,
   `ttf-jetbrains-mono-nerd`, `hyprshutdown`, …) through `yay` or `paru`, or a
   printed list when neither exists.
3. GLib version check (`gi://GioUnix` needs 2.84), and the Nerd Font check, which
   self-heals with `fc-cache -f` before reporting a failure.
4. `npm install`, then re-link the `ags` and `gnim` shims into `node_modules`.
   The order matters: npm prunes undeclared links and walks inside in-project
   symlink targets, so links created before an install are removed.
5. `ags types` for `@girs/`, then `npm run gen:shim-types`.
6. `chmod +x` on every shipped script, and the `~/.local/bin` links:
   `tinshell-mode`, `tinshell-host`, `tinshell-route`, and the six promptd client
   wrappers under their bare names (`prompt`, `zenity`, `pinentry-promptd`,
   `ssh-askpass-promptd`, `sudo-approve-askpass`, `sudo-approve-password-cat`).
7. Desktop entries: every `apps/*/tinshell-*.desktop` is rendered and installed,
   and each mime type the entry declares is pointed at it. An entry that still
   carries `__TREE__` or `__HOME__` after substitution is not installed at all.
   The check for `inode/directory` is done by result, through
   `xdg-mime query default`.
8. Units: `tinshell-shell.service`, `tinshell-islands-fallback.service`,
   `tinshell-warm.service`, `amdgpu-watch.service`, plus every manifest `unit`.
   Only `tinshell-shell` and `tinshell-warm` are enabled; the per-app units are
   installed for development and explicitly disabled.
9. `hyprpolkitagent.service` is disabled, because two polkit agents race one
   (subject, locale) registration slot and the second silently replaces the
   first.
10. Portal: the `.portal` file and the `portals.conf` `[preferred]` line are
    merged in without clobbering existing keys. No session-bus activation file is
    installed for the impl name — at login that name is momentarily unowned,
    D-Bus would spawn a second claimant racing the shell, and the session stalls
    for the full 25 s D-Bus timeout.
11. Hyprland integration verification: every blur rule, float rule, keybind and
    the shell start hook must be present in either the config or a generated
    fragment, and the live compositor is asked for duplicate (modmask, key) pairs
    when it is running.
12. Root steps, one at a time: the `input` group, the `asus_nb_wmi`
    `tablet_mode_sw=2` option, the charge-threshold udev rule, the machine-level
    charge-cap intent file `/var/lib/tinshell/charge-cap`, the plugged-since
    stamp, and the scoped `sudo` rules that write them.
13. Greeter: `greetd`, `libastal-greetd-git`, `libastal-auth-git`, the login and
    lock bundles, the deploy, the compositor config check, and the DM switch.
14. The applets socket group `tinshell-greeter` and the tmpfiles entry for
    `/run/tinshell`.
15. The hyprland session-log redirect: a pacman hook plus its script, re-applied
    on every run because a hyprland package upgrade reinstalls the bare `Exec`
    line and the compositor's startup logs return to VT 1.
16. The Mesa EGL ICD check, `XDG_RUNTIME_DIR`, and `systemctl --user start
    tinshell-shell`.

The greeter deploy is refreshed on every run, never skipped: the deployed set
includes files no bundle fingerprint covers (both config trios, the compositor
templates, `/etc/pam.d/greetd`), so "the bundle exists" answers nothing about
whether the rest is current.

## Deploy writes

A deploy never silently reverts a config that is already set. Source
`common/shell/deploy-config.sh`; never copy its logic into a script.

| Destination | Rule | Helper |
| --- | --- | --- |
| a live config whose shipped file is only a seed (`/etc/greetd/tinshell-greeter/config.json`) | seeded when absent, preserved when present — the loader merges the defaults under the live file, so overwriting buys nothing | `deploy_seed_config <src> <dst>` |
| a config a daemon reads directly (`/etc/greetd/config.toml`, `/etc/greetd/greeter.lua`, `/etc/pam.d/greetd`) | always replaced, and the line names the md5 it superseded — there is no merge channel, so preserving it would silently stop shipping a fix | `deploy_payload_config <src> <dst>` |
| one line in a file edited in place (`/etc/modprobe.d`, `/etc/udev/rules.d`, `/etc/sudoers.d`) | marker-gated append; the file is never truncated, and a validator such as `visudo -c -f` runs against the merged file before install | `deploy_config_line <file> <line> <marker> [mode] [validator …]` |

`TINSHELL_DEPLOY_FORCE=1` is the only way `deploy_seed_config` replaces an
existing live config, and it prints the md5 of what it replaced.
`TINSHELL_DEPLOY_SUDO=""` writes without a privilege prefix, for a destination
the calling user owns.

## Ownership boundaries inside `common/`

A `common/` module is host-agnostic: no app's widget tree, no app's chrome, no
app's config.

- Shared code must not import an app. The universal entry names apps by design,
  and a few applet seams read an app's own facility — the keyboard applet reads
  `@apps/keyboard/config`, the screengrab applet notifies through the
  notifications app's in-process daemon, the battery applet does the same at its
  low threshold, the applet backend takes the dock's screengrab signatures
  type-only, and three shared surfaces import `@apps/dock/identity` for the
  namespace names they must land on. Those are the exceptions; do not add
  another casually.
- The consumer owns its config, transport and state. A shared module is handed
  what it needs and comes up empty.
- Reach `common/` only through `@common/*`. Relative up-walks encode a depth that
  breaks on the first move. The exception is the plain-Node path:
  `apps/*/config.schema.ts`, `common/applets/config.schema.ts` and
  `apps/*/hypr-rules.ts` import with explicit `.ts` paths, because the schema
  generator and the rule generator run under plain `node` with no tsconfig paths.
- `common/` is not an npm workspace, so it has no dependencies of its own and no
  `node_modules` link.
- One implementation per primitive. A second name for a shared helper is a defect
  of its own: no alias re-export, no local pass-through. Call the shared name.

## gjs binding gaps

These cost real time when rediscovered:

- `GLib.idle_add` takes both arguments: `GLib.idle_add(priority, fn)`. The
  single-argument form throws `At least 2 arguments required`.
- `GtkGestureClick` has no `clicked` signal; connect `released`. `Gtk.Window` has
  no `is_destroyed`; track teardown with your own flag set from the destroy
  signal.
- `GtkGestureDrag.get_last_event()` is null at drag-begin — use `get_device()`.
  Grouping a click and a drag gesture does not stop `released` firing when the
  drag wins, so a drag pushes twice; gate the click handler on a flag set in
  `drag-begin`.
- Cairo from gjs is camelCase only (`moveTo`, `setSourceRGB`, `writeToPNG`) and
  `new Cairo.Context(surface)`. `ImageSurface.createFromPNG` works;
  `createForData` and `getData` do not.
- GDK cannot put an image on the clipboard here.
  `Gdk.ContentProvider.new_for_bytes("image/png", bytes)` plus
  `clipboard.set_content(provider)` leaves the clipboard with no selection owner
  — `wl-paste --list-types` lists nothing, though the provider is built without
  error. Text through `new_for_value` is fine; images go out through
  `wl-copy -t image/png < file`.
- `AstalNotifd`'s daemon has no `notify()`. Build
  `new AstalNotifd.Notification()`, add actions with
  `new AstalNotifd.Action({ id, label })`, then
  `AstalNotifd.send_notification(n, cb)`. The action constructor takes a
  properties object; positional arguments throw and abort the whole notification.
- `Gio.InputStream.read` and `read_all` are not callable from gjs — both abort
  with `argument 'buffer' is not introspectable`. `read_bytes` is the only
  synchronous byte read, and a `GLib.Bytes` it returns is retained: a per-read
  transport over a large file grows the heap and a collection does not return it,
  while a `GLib.MappedFile` stays flat. Never call `unref()` on a `GLib.Bytes`
  the JS side still holds; it segfaults.
- Gio async calls are callback-only in this binding. `enumerate_children_async`
  needs 5 arguments, `next_files_async` 4, and
  `launch_default_for_uri_finish` is not `..._async_finish`.
- `GLib.KeyFile.get_keys` returns an `[array, length]` tuple, there is no
  `has_key`, and `get_string` throws on a missing key.
- `Graphene.Rect` has no `x`/`y`/`width`/`height` properties. Construct with
  `init(x, y, w, h)` or `{origin, size}`.
- `GLib.dir_open` is not a function. Use `listDirChildren` from
  `common/fs/files`, which also closes the enumerator: an unclosed
  `Gio.FileEnumerator` holds a file descriptor until a collection finalizes it.
- GOutputStream `write_async` allows one outstanding write. Serialize write
  chains by starting the next in the previous write's finish callback.
- Nerd Font glyphs are literal escapes plus a name comment —
  `"\ue73c" // dev-python` — and never an imported glyph dataset, because the
  ~290 KB table would be inlined into every bundle. A codepoint above the BMP
  needs the brace form: `"\u{f024b}"`. Unbraced, JavaScript consumes four hex
  digits and renders the rest as text.
- A glyph button is not centred by padding. GTK centres a label's logical box
  and MDI artwork overflows the 0.6 em cell (md-eye by 27% of the advance), so
  `common/card/header.ts`'s `glyphButton()` measures ink with Pango at map time
  and adds a trailing margin.
- `Gtk.MediaFile` is not usable here: this GTK build has no media-file backend
  and constructing one aborts the process. Use `common/media/animated` and the
  playbin3 pipeline.
- GTK CSS has no `max-height` and no `@import`. A height cap is
  `max-content-height` on the widget; a stylesheet is one bundled text module.

## Memory behaviour

gjs does not report C-side widget memory to the collector. A discarded image is
not reclaimed on its own, and a widget tree is retained until an explicit
collection:

- `common/app/collect.ts` arms ONE deferred `PRIORITY_LOW` collection per burst
  of closes, so a run of closing windows costs one collection rather than one
  each. It collects garbage only; releasing references is still your job.
- Widget trees cost roughly 0.3 to 0.5 MB per open and close of a card window.
  Reusing one window is the lever on the app side.
- Accessibility was retaining entire row trees in the file browser. With it
  enabled, one directory-listing cycle over ~390 entries leaked about 17,000
  objects.

## Committing

One commit per landing change, made in the same pass that verifies it. The
normative rule set is in [`CONTRIBUTING.md`](CONTRIBUTING.md); the parts that bite
most:

- Subject: `type(scope): imperative subject`, lowercase after the colon, no
  trailing period, at most 100 columns.
- Body required, stating why the code changed in terms of the code.
- At most one trailer, and only where machine assistance applies:
  `Co-Authored-By: Pi (<model-id>)`.
- Never in a message: an absolute home path, a hostname, an account outside the
  org in the remote, a credential, a date, or the story of how the change was
  found.

Never stage build artifacts, bundle caches, `node_modules/`, `@girs/`, an app's
live `config.json`, or anything under `$XDG_RUNTIME_DIR` or
`~/.local/state/tinshell/`. The exceptions are the generated
`apps/<app>/config.schema.json` and the palette carriers with their records,
which are committed and regenerated.

`main` is the only long-lived branch. Nothing is tagged or versioned: the
installer renders the checkout's own path into the units it writes, so the
checkout is the deployable.

## Onboarding an app

Run `common/shell/new-app.sh <name> [--desktop]`. It scaffolds the directory and
wires the manifest and the registry. The manual steps it performs, in order:

1. `apps/<app>/mount.ts` exporting `mount()`, and `css` when the app has a
   stylesheet; a lazy app also exports `unmount` under the alias `unmount`. A thin
   `app.ts` calls `createApp({ instanceName, css, main })` and is the debug entry
   only, never the launch path.
2. The manifest entry in `common/shell/apps.json`, and the registry entry in
   `common/host/registry.ts` with a constant import specifier; `lazy: true` apps
   also go into `LAZY_APPS`.
3. `config.defaults.json`, the authored `config.schema.ts`, the generated
   `config.schema.json` (`npm run gen:schemas`), and a `config.ts` that owns the
   store.
4. Commands registered with the app prefix.
5. Lifecycle gated on residency: quit-on-close only for a standalone island, and
   the per-app log sink skipped in the production shell.
6. A dev unit in `systemd/` only when the app needs one, and a manifest `unit`
   entry so `setup.sh` installs it.
7. `apps/<app>/identity.ts` for every name the compositor matches, and
   `apps/<app>/hypr-rules.ts` for the rules, float size and binds, with an ORDER
   entry for the generator.

Names are single-owner: `org.freedesktop.Notifications`, the polkit agent slot,
the portal impl name, and each surface's window namespace prefix.
