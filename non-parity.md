# Non-parity list

These are framework and host mechanisms from tinshell v1 that tinshell v2
replaces rather than carries over. The resulting user-visible behaviour,
command operations, config file locations and keys, state contents, external
names and rendered output must still match `parity.md`.

The UI stack is custom Rust on Wayland and layer-shell with `cairo-rs` and
`pangocairo` drawing and no GTK dependency; see `AGENTS.md` for the evidence
and rendering limits. Tinshell v2 designs new CLI syntax and IPC, and every
in-repo caller is updated to it.

User-facing config keys, state files and data formats stay compatible at
switchover, so tinshell v2 reads existing user files in place. Their paths and
formats are listed in `parity.md`. Internal framework files are replaced with
tinshell v2 equivalents. While live tinshell v1 runs beside a development
instance, those files use distinct development names under isolated
configuration, state, data, runtime and cache directories.

| Old mechanism | Replacement | Call sites to update |
| --- | --- | --- |
| AGS command bus, `io.Astal.<instance>` instance names, `ags list`, `ags -i <instance> request`, default `ags` instance and `ags request` exit-code-0 behaviour | New Rust IPC service and client protocol with explicit failure results; instance names remain for diagnostics but no bus name is needed by internal callers | Every script, keybind handler, desktop action, promptd client wrapper, polkit agent call, dock action, launcher bang and probe that invokes `ags` or parses `ags request` replies |
| `tinshell-route.sh` CLI syntax and its probe, cold-start, flock and exit-code shell logic | New tinshell v2 router with new documented CLI syntax and IPC, keeping the equivalent routing order, cold-start wait, no-start miss and error mapping; every caller uses the new CLI | `common/shell/ensure-*.sh`, `apps/*/ensure-*.sh`, `apps/notes/ensure-new.sh`, promptd client library and wrappers, polkit prompt spawn, launcher bang spawns, hypr bind commands, tests and docs |
| gjs host entry `common/host/entry.ts`, static import registry `common/host/registry.ts`, `registry-exports`, module-cache lazy loader `common/app/lazy.ts`, per-app `app.ts` debug entries and `run.sh` shims | Rust host binary with an app registry, per-instance and combined host selection, lazy loading and restore semantics, and a dev subcommand in place of each `app.ts`; the gjs import map, export-name checks and promise-based loader internals go | `tinshell-host`, `tinshell-boot`, `tinshell-mode`, router, `tinshell-warm.service`, dev units, `common/shell/new-app.sh`, app debug docs, probes, docs |
| AGS, Astal, GTK4, Gnim reactivity, JSX, Cairo bindings and their widget trees in every app and applet | Custom Rust UI on Wayland and layer-shell (`layershellev` or `wayland-client`, `sessionlockev`) with `cairo-rs` 0.22.11 and `pangocairo` 0.22.9 drawing against system Cairo and Pango. Layout, widgets, styles and input are Rust with no GTK dependency. `wgpu` 27.0.1 is limited to texture caching and compositing where pixels stay identical to Cairo. Geometry, glyphs, colours, opacity, blur requests, focus and animation frames stay identical | All `apps/*` and `common/applets/**` UI modules, dock surface and row engine, greeter login, lock and strip, card substrate, window and layer adapters, style sheets, layout and style engine |
| esbuild bundles, `common/shell/run.sh`, `bundle-guard.sh`, `bundle-stamp.sh`, `scripts/artifacts.sh`, `scripts/build-all.sh`, `scripts/check-builds.sh`, stamp sidecars, bundle cache under the old cache store, build receipt and wrapper scripts | Cargo workspace builds and install scripts with a new artifact freshness check for installed binaries and generated files; boot warm and freshness probe keep their timing and verdict behaviour | `tinshell-boot.sh` warm and probe steps, `tinshell-host.sh` warm, `tinshell-warm.service`, greeter build and install scripts, `debug build` equivalent, CI and docs |
| Greeter login and lock bundle wrapping, `/etc/greetd/tinshell-greeter.sh.stamp.json` stamping, `dist/` shell wrappers and `bundle.sh` | Rust binaries built by the workspace and installed by the new deploy script; deploy still refuses a payload that does not match its build and keeps the same deployed paths and config files | greetd `config.toml` command, `greeter.lua`, `greeter-handoff.sh`, lock launch command, `setup.sh` equivalent, boot warm, docs |
| npm workspaces, `package.json` scripts, `npm install`, `node_modules` shim links, `@girs`, `shim-types`, TypeScript, Biome, `tsc` and `scripts/gen-shim-types.ts` | Cargo workspace, `cargo fmt`, `cargo clippy`, `cargo test`, and the new repository check scripts | Installer, CI, docs, contributor commands, editor and agent instructions |
| TypeBox `config.schema.ts`, `scripts/gen-config-schemas.ts`, generated `config.schema.json` files and the JSON-schema validation subset in `common/config/loader.ts` | Rust config types, validation and defaults; keep file paths, keys, bounds, enums, closed-schema rule, tiers, seed-write reconciliation and reload atomicity. The approved `keyboard.enabled` default is false. Greeter live config files keep their paths and keys; old generated greeter schema artifacts need not ship. The C boot splash keeps its build-time config inputs under `/usr/local/src/tinshell-splash/` | Config loaders, `config get\|set\|reload\|all\|update` commands, migrations and prune code, greeter deploy files, boot splash build, docs and tests |
| `scripts/gen-hypr-rules.ts` rule data format, Lua fragment text writer and placeholder mechanics | `scripts/gen-hypr-rules.py` renders fragments from `scripts/hypr-rules.json`; the `tinshell-rules` binary provides the same generate and check operations. Keep the installed fragment directory contract expected by the compositor config, fragment ownership, numeric ordering, duplicate-key refusal, live size reading and identical `hl.*` rules and binds | Hyprland config wildcard require, `setup.sh` integration check, rule generator, docs |
| `scripts/gen-emoji.ts`, committed `common/emoji/data.ts` and Node scripts that derive it | The `tinshell-emoji` binary generates and checks the emoji table from the same Unicode and CLDR inputs; `scripts/check-emoji.sh` forwards the inputs and exit codes. Keep entries, names, keywords, ordering, recency ranking, pinned inputs and digest and drift gates | Emoji search, grid, insert flow, launcher tests, docs |
| Palette templates `scripts/palette/theme.template.ts` and `tokens.template.ts`, `scripts/check-palette.mjs`, pinned renderer package and record files | The `tinshell-palette` binary renders and checks the carriers from the pinned palette repository and revision; `scripts/check-palette.sh` validates the pin and forwards exit codes. Committed carriers and records live under `crates/tinshell-cli/assets/palette/`. Keep the exact colour and geometry token values, theme rules, token module values, pinned digest check and drift failure behaviour | Theme stylesheet consumers, Cairo and font consumers, shell scripts using colours, boot-refresh colour reads, CI and docs |
| `scripts/check-paths.mjs`, `.portability-allow.txt`, `scripts/check-probes.sh`, `scripts/audit-dead-code.ts` and the 56 `*.probe.*` files | `scripts/check-paths.py` checks tracked text files for home paths and portability hits; Rust unit and integration tests, the deterministic pixel comparison harness and script gates cover the old probes. Probe coverage moves into these suites | CI, contributor docs, agent instructions, app tests and pixel scenarios |
| `common/shell/*.sh` host, mode, boot, route, bus-wait, notify, restart, ensure, new-app and deploy helper scripts | Rust binaries and install scripts, with the same user-facing commands, instance naming, environment block, duplicate guard, stop order, fallback fleet, deploy outcome names and safe config write rules | Units, keybinds, desktop entries, promptd clients, installer, docs, tests |
| `tinshell-host.sh` and `tinshell-mode.sh` shell CLI implementations | New Rust CLI binaries with new documented syntax and IPC, keeping the operations, instance naming, duplicate guard, stop order, fallback fleet, deploy outcome names and safe config write rules; internal shell logic is not copied and every in-repo caller uses the new syntax | `tinshell-shell.service`, `tinshell-warm.service`, dev units, setup, keybinds, scripts, clients, probes, generated rules, docs |
| `setup.sh` internal structure, package loops, root step shell bodies and systemd template substitution | New repository installer with the same ordered, idempotent machine steps and the same installed files, adding `loginctl enable-linger` for the session user; template tokens and rendered unit lines use the new layout | Unit templates, desktop entries, tmpfiles, pacman hook, portal files, sudoers, modprobe and udev lines, greeter deploy, docs |
| `common/shell/deploy-config.sh` helper bodies and `TINSHELL_DEPLOY_*` shell plumbing | New install code with the same seed, payload and line semantics, md5 reporting and force behaviour; environment names may change only with call sites updated | Greeter install, setup root steps, tests, docs |
| Node-based dev harness: `apps/greeter/dev/*`, `greetd-dummy.py`, `preview.sh` Node assumptions, probe launch wrappers and test-only debug hooks | Rust test harness, fake greetd session server and the deterministic pixel comparison harness. The greeter keeps preview as a development mode accepting `1`, `login` and `lock`; the old harness mode is replaced | Greeter dev scripts, docs, test commands |
| Applet request framing `base64(JSON)` tokens, `common/applets/backend-protocol.ts`, `socket-protocol.ts`, the `/run/tinshell/applets.sock` line protocol and transport module scan | New typed IPC messages and socket framing with both ends updated. No external software consumes the old line protocol. The socket path, directory mode 2750, group `tinshell-greeter`, socket mode 0660, envelope error categories, owner-only mutators and member access rules stay | Applets backend server, backend client, socket client, greeter strip, dock action code, transport and socket tests, docs |
| AGS signal, timer, GLib/Gio asynchronous binding wrappers and Gnim cleanup helpers | Rust event-loop primitives chosen with the stack; behaviour such as timer clamping, main-context ordering, file monitors, cancellable async work and teardown order is preserved in Rust tests | Every app and shared module that uses timers, file monitors, subprocesses or signal subscriptions |
| gjs `GdkFrameClock`-driven measurement in `common/host/frame-log.ts` (`after-paint` intervals and `gdk.get_fps`) | Host-side `<instance> debug frames [seconds] [window-label-prefix]` measurement in `tinshell-cli` and `tinshell-app::frame_log`; it forces repaints at the fastest output refresh while active, records presented frame timestamps, reports the same interval stats and missed deadlines, applies the 1.5 s stall guard and appends the same TSV row atomically under the configured state directory. `tinshell-ipc` selects a 75 s timeout for `debug frames` requests up to the 60 s cap while ordinary requests keep 30 s. The GDK own estimate line is omitted because the Rust host has no `GdkFrameClock`. | Host debug command docs, `frame-runs.tsv` consumers, tests and docs |
| Live tinshell v1 paths, names and internal runtime files used by development runs (config, state, data, runtime directories, D-Bus names, layer namespaces, app ids, lazy loaded sets, restore claims, stamps, caches, IPC runtime files) | Development and test instances use isolated `XDG_*` directories or explicit `TINSHELL_*` path overrides, distinct IPC, D-Bus, layer namespace and app id names, and tinshell v2 internal files under distinct development names; only final switchover uses the installed paths and names | Development launcher, test harness, boot script, greeter deploy and contributor docs |

## Replacement status

All replacements above are present in the workspace: the Rust CLI binaries
under `crates/tinshell-cli/src/bin/`, the launcher scripts under `scripts/`,
the install and switchover scripts, the C boot splash sources under
`scripts/boot-splash/`, and the deterministic pixel harness under `harness/`.
The workspace test suite passes 1689 tests across 81 suites, with 3 harness
crate tests. The 369 captured harness scenarios pass zero-diff pixel
comparison through `harness/tests/pixel-oracle.sh`: 361 through production-path
renderers and tests (dock, applets, menus and clocks 232 through production
scene and menu painters; launcher 13 and notifications 26 through production
window, popup and centre renderers plus ten crate reference tests against
committed live popup references; portal 11 through production request,
pointer and chooser paths; annotate 11, clipboard 9, files 10, greeter 6,
keyboard 7, media 4, notes 5, promptd 24 and polkit 3 through production draw
paths) and 8 through the
development slice crate (7 slice clocks and `files-card-default`). The other
156 manifest rows carry explicit dispositions: 21 `covered-by-feature-test`,
134 `non-v1-parity`, 1 `v2-only` and 0 `remaining-live-only`, with per-row
evidence in `harness/README.md` and `parity.md`. The generator scripts and the
Rust
`tinshell-rules`, `tinshell-palette` and `tinshell-emoji` binaries exist.
Palette carriers are current and `scripts/check-palette.sh` exits 0. Release
binaries and their source stamp are current over 457 source files
(`b30d33fc5222d147743fb1d36a97385b74e51f1e83b3f6aae7c24a121da04e1e`), so
`scripts/check-builds.sh` exits 0 after `scripts/build-all.sh`, which must
rerun after any crate source change. `scripts/check-emoji.sh` exits 2 without
an external Unicode emoji source and `scripts/check-boot-splash.sh` exits 1
without the external frame asset or a prepared staging sysroot. Every app,
including portal, uses the shared media preview store, attaches through
`WindowApplication` and routes pointer and touch input through the bridge.

Final live and staging verification fixed the host surface scale, dynamic
output hotplug and per-output session-lock cards, notification D-Bus partial
reads and popup layer content height, dock layer geometry, explicit input
regions and focus state, clipboard development capture and write isolation,
root install preflight and snapshot v2 metadata rollback. Remaining gaps are
real PAM password authentication, system-bus polkit authentication, live
synthetic pointer and keyboard delivery, production host install and
switchover, distinct-resolution lock cards in nested multi-output metadata,
and the external emoji and boot splash frame assets.

Approved divergences kept in the contract: `keyboard.enabled` defaults to false
while the tinshell v1 effective default was true; promptd renders approve
payload error text and blocks Escape during the final cache re-check; masked
polkit ask dialogs suppress the placeholder hint to match the captured
reference while masked approvals keep it; annotate save-as and custom colour
dialogs are custom Cairo windows with no v1 pixel references; notes window
movement stays with the compositor move binding; greeter strip and preview
fixtures are generated without live sysfs, proc or session socket reads.

## Not replaced

These remain part of the product contract and stay in `parity.md`:

- The user-facing `tinshell-mode`, `tinshell-host` and `tinshell-route` operations
  and results, the boot orchestrator behaviour, fallback fleet and lazy restore
  rules. Their CLI syntax and IPC are new in tinshell v2 and every in-repo call
  site is updated. Installed promptd wrapper names keep their contracts for
  external tools.
- The config file locations and keys, state file locations and data contents,
  clipboard storage layout, note storage and history data, local index data,
  greeter deployed config paths and last-user file, read in place at switchover.
- The external D-Bus names, layer namespaces, app ids, MPRIS name, portal
  backend id, polkit agent interface, applets socket path, directory
  permissions, group and member access rules, PAM stack, greetd socket
  protocol and desktop entry ids. The lock screen links system libpam, the
  polkit helper socket stays at `/run/polkit/agent-helper.socket`, and the
  `/etc/pam.d/greetd` stack including `pam_gnome_keyring` stays unchanged.
- The C boot splash program, its dracut module, units, drop-ins, config inputs
  and external asset contract. Asset prerequisites are listed in `parity.md`.
- The palette colours and tokens, including the pinned palette repository,
  revision and digest, the emoji Unicode and CLDR inputs, and the digest and
  drift gates; compositor rule effects and keybinds; and the installed package
  list and root machine settings.
