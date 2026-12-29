# tinshell

tinshell is a Hyprland desktop shell written in Rust. Its windows are Wayland
layer-shell surfaces and XDG windows drawn with Cairo and Pango. The tree uses
no GTK widgets, CSS or AGS; `libgtk-4` is linked only to rasterize SVG icons.

The workspace builds the shell, its apps and the greetd login and session-lock
screens from one set of crates. A resident shell process hosts the apps on an
IPC socket. The islands shape runs one process per app with its own socket and
systemd unit.

## Applications

tinshell provides:

- **dock**: per-output layer band with applets for clock, volume, brightness,
  battery, CPU, RAM, network, Bluetooth, media, power profile, workspaces and
  screengrab, plus move mode.
- **launcher**: app, path, URL, calculator, unit, time, bang and emoji query
  sources.
- **notifications**: daemon, popup layer and notification centre.
- **keyboard**: on-screen keyboard, disabled by default until enabled in
  config.
- **clipboard**: history capture and picker window.
- **promptd**: dialog windows for passwords, approvals, inputs, confirms,
  choices and forms, plus PAM validation.
- **polkit**: polkit authentication agent.
- **portal**: `org.freedesktop.impl.portal.FileChooser` file chooser.
- **notes**, **files**, **annotate** and **media**: card-window apps with
  session and placement restore.
- **greeter**: shared greetd login and `ext-session-lock-v1` lock screen
  (per-user wallpaper keyed to the typed login user or lock owner, shared
  text-input/caret rendering and auth outcome handling).

The developer guide in `AGENTS.md` documents each crate, app command and
behaviour contract.

## Build

The installer targets Arch or EndeavourOS. `scripts/install-packages.sh`
installs the system packages, including Rust, Cairo, Pango, GStreamer, GTK 4
for SVG icon rasterization and the reference path, greetd and the compositor
tools; `--dry-run` prints the list.

Build all release binaries and write the source stamp:

```bash
bash scripts/build-all.sh
```

`scripts/build-all.sh --dry-run` reports the plan without building. The release
artifacts and stamp live under `target/release`. `scripts/check-builds.sh`
verifies that the stamp matches the current sources.

Run the checks from `AGENTS.md`:

```bash
cargo fmt --all -- --check
cargo clippy --offline --all-targets -- -D warnings
cargo check --offline --workspace --all-targets
cargo test --offline --workspace --no-fail-fast
bash scripts/check-scripts.sh
bash scripts/tests/run.sh
python3 scripts/check-paths.py
bash scripts/check-hypr-rules.sh --target /tmp/tinshell-rules-check
bash scripts/build-all.sh --dry-run
bash scripts/check-builds.sh --dry-run
bash scripts/check-palette.sh
```

`scripts/check-palette.sh` needs a built `tinshell-palette` binary. It reads
`COLOURWAY_PALETTE` or the user's palette config, and falls back to the committed
`scripts/palette/palette.json` copy when neither exists.
`scripts/check-emoji.sh` and `scripts/check-boot-splash.sh` are optional gates
that need external inputs; `scripts/check-boot-splash.sh --installed` also
checks installed boot files.

The CI workflow in `.github/workflows/ci.yml` runs formatting, clippy,
workspace tests, coverage reporting, shell script checks, script tests,
Hyprland rule checks and the path check.

Coverage uses `cargo-llvm-cov` with the `llvm-tools-preview` component:

```bash
cargo llvm-cov --offline --workspace --lcov --output-path coverage/lcov.info
cargo llvm-cov report --summary-only
```

The CI `coverage` job writes `coverage/lcov.info` and `coverage/summary.txt` as
build artifacts and appends the summary to the workflow summary. Coverage needs
no repository secret or external upload service.

## Install

`setup.sh` at the repository root runs the full bootstrap:

```bash
bash setup.sh
```

It checks for Arch or EndeavourOS, installs packages, runs
`scripts/build-all.sh`, runs `scripts/install-user.sh`, enables linger for the
session user, runs `scripts/install-root.sh` through `sudo`, and starts
`tinshell-shell.service`. Use `--dry-run` to print the steps without writing.
Other flags skip stages: `--no-packages`, `--no-root`, `--no-greeter`,
`--no-boot` and `--no-start`; `--force` replaces differing config files.

The install steps are separate scripts:

- `scripts/install-user.sh` links the CLI entry points, `tinshell-perf` and
  promptd clients into `~/.local/bin`, installs desktop entries and the portal
  file, renders the systemd user units, writes the Hyprland rule fragments and
  reloads the user manager. Flags: `--dry-run`, `--force`, `--skip-xdg`.
- `scripts/install-root.sh` runs as root, or under `TINSHELL_SYSROOT` for a
  staging root. It preflights the greeter artifact and `/etc/pam.d/astal-auth`
  before writing anything. Flags: `--dry-run`, `--force`, `--no-greeter`,
  `--no-boot`, `--preflight`.
- `scripts/install-greeter.sh` verifies the greeter binary and workspace stamp,
  then deploys `/etc/greetd/tinshell-greeter/config.json`, the greetd and
  greeter templates, the rendered lock launcher and `/etc/pam.d/greetd`. It
  creates the greeter-owned `users` wallpaper directory on a live host; the
  lock launcher checks deployed versus workspace build stamps and selects the
  current binary. Flags: `--dry-run`, `--force`,
  `--no-build`, `--no-boot`, `--preflight`.
- `scripts/switchover.sh plan|apply|rollback` snapshots installed files before
  applying the install and can restore them later. Backups live under
  `$XDG_STATE_HOME/tinshell-v2/switchover/<timestamp>` with `manifest.json`
  and file blobs. Flags: `--dry-run`, `--user-only`, `--root-only`,
  `--backup-dir`, `--force`, `--no-build`, `--no-boot`.
- `scripts/install-boot-splash.sh` installs the C boot splash program,
  dracut module and boot units, then runs the refresh step to rebuild the boot
  images. It refuses to install when `scripts/check-boot-splash.sh` reports
  missing prerequisites.

## Run

Installed entry points under `~/.local/bin` route app commands and host
instances:

```bash
tinshell-route <app> <command> [args...]
tinshell-host env|start|warm|stop|list|status|namespaces|restart
tinshell-mode status|shell|island [app...]|toggle
tinshell-boot boot|fleet
tinshell-perf probe
tinshell-perf scan [seconds] [--out PATH] [--headless] [--no-html]
                  [--format json|text] [--unit NAME] [--route PATH] [--latency]
                  [--samples]
```

`tinshell-perf` reports process RSS from `/proc/<pid>/status` separately from
cgroup memory from `memory.current` and `memory.stat` of the cgroup containing
that pid. Cgroup `memory.current` counts pages charged to the unit, so it can
sit below process RSS when shared libraries or page cache are charged to
another cgroup.

`tinshell-shell.service` runs `scripts/tinshell-boot boot`. It starts the
resident shell when the build artifacts are current and falls back to the
per-app islands fleet when the host is unhealthy. `tinshell-warm.service` runs
the build warm step, and `tinshell-islands-fallback.service` starts the
fallback fleet.

App commands use `tinshell-route`, for example `tinshell-route dock config get`,
`tinshell-route launcher toggle` and `tinshell-route notes fresh`. The full
command list is in `AGENTS.md`.

For an isolated development instance, `scripts/dev-env.sh` runs a command with
`TINSHELL_DEV=1`, separate XDG config, state, data, cache and runtime
directories, a distinct instance name and the tree route map. Development
instances never claim production service names and do not write live paths or
clipboard selections.

## Configuration and state

User config is JSON under `~/.config/tinshell/<app>.json` for annotate,
clipboard, dock, files, keyboard, launcher, media, notes, notifications, portal
and promptd. The greeter config is `/etc/greetd/tinshell-greeter/config.json`,
with a dock mirror at `/etc/greetd/tinshell-greeter/dock/config.json`.

Per-app state lives under `~/.local/state/tinshell/apps/<app>/state.json` for
apps that keep state, such as dock, keyboard, files, annotate, notes, media,
notifications, emoji, portal, battery, power and power-profile. Window sessions
and placement records are stored in these state files. Runtime files such as
the lazy loaded set and restore claims live under `$XDG_RUNTIME_DIR/tinshell/`.
The applets socket is `/run/tinshell/applets.sock`.

`AGENTS.md` lists the full config and state tables, user data paths, service
names and Hyprland rule fragments.

## Development

`AGENTS.md` is the contract for the workspace. It covers the shared app runtime,
the UI framework, per-app behaviour, install and switchover rules, and the
writing style for code and docs.

Changes to crate sources need `scripts/build-all.sh` run before installing so
the release stamp matches the tree.

## Releases

The workspace version is set in `[workspace.package] version` in `Cargo.toml`
(currently `2.1.1`); crate manifests inherit it and `Cargo.lock` records the
matching package versions. `CHANGELOG.md` holds the release notes.

Releases are cut from tags named `v<version>` that match the workspace version.
Pushing such a tag runs `.github/workflows/release.yml`, which verifies the tag,
runs the formatting, clippy, workspace test, script, rule and portability
checks, builds the release binaries with `scripts/build-all.sh`, verifies them
with `scripts/check-builds.sh`, packages the eight CLI binaries with checksums
and publishes a GitHub Release whose notes come from the matching `CHANGELOG.md`
section.

To prepare a release:

1. Update `[workspace.package] version` in `Cargo.toml`, refresh `Cargo.lock`
   with `cargo check --offline --workspace`, and add the matching entry to
   `CHANGELOG.md`.
2. Run the checks listed under Build and `bash scripts/build-all.sh`.
3. Commit the version and changelog changes, tag that commit as `v<version>`,
   and push the tag.

Major and minor version bumps, tags and release publication need explicit
approval. Pushing a tag is the only step that publishes a release.

## Licence

MIT. The full text is in `LICENSE`, and the workspace and crate manifests set
`license = "MIT"`.
