# Non-parity list

These are framework and host mechanisms from tinshell v1 that tinshell v2
replaces rather than carries over. The resulting user-visible behaviour,
command operations, config file locations and keys, state contents, external
names and rendered output must still match `parity.md`. Replacements marked
`stack spike` depend on the milestone 1 UI stack decision.

User-facing config keys, state files and data formats stay compatible at
switchover, so tinshell v2 reads existing user files in place. Their paths and
formats are listed in `parity.md`. Internal framework files are replaced with
tinshell v2 equivalents. While live tinshell v1 runs beside a development
instance, those files use distinct development names under isolated
configuration, state, data, runtime and cache directories.

| Old mechanism | Replacement | Call sites to update |
| --- | --- | --- |
| AGS command bus, `io.Astal.<instance>` instance names, `ags list`, `ags -i <instance> request`, default `ags` instance and `ags request` exit-code-0 behaviour | New Rust IPC service and client protocol with explicit failure results; instance names remain for diagnostics but no bus name is needed by internal callers | Every script, keybind handler, desktop action, promptd client wrapper, polkit agent call, dock action, launcher bang and probe that invokes `ags` or parses `ags request` replies |
| `tinshell-route.sh` CLI syntax and its probe, cold-start, flock and exit-code shell logic | New Rust or script router binary with its own documented CLI and equivalent routing order, cold-start wait, no-start miss and error mapping; callers use the new CLI | `common/shell/ensure-*.sh`, `apps/*/ensure-*.sh`, `apps/notes/ensure-new.sh`, promptd client library and wrappers, polkit prompt spawn, launcher bang spawns, hypr bind commands, tests and docs |
| gjs host entry `common/host/entry.ts`, static import registry `common/host/registry.ts`, `registry-exports`, module-cache lazy loader `common/app/lazy.ts`, per-app `app.ts` debug entries and `run.sh` shims | Rust host binary with an app registry, per-instance and combined host selection, lazy loading and restore semantics, and a dev subcommand in place of each `app.ts`; the gjs import map, export-name checks and promise-based loader internals go | `tinshell-host`, `tinshell-boot`, `tinshell-mode`, router, `tinshell-warm.service`, dev units, `common/shell/new-app.sh`, app debug docs, probes, docs |
| AGS, Astal, GTK4, Gnim reactivity, JSX, Cairo bindings and their widget trees in every app and applet | Rust UI stack chosen by the stack spike; custom drawing and layout primitives preserve geometry, glyphs, colours, opacity, blur requests, focus and animation frames | All `apps/*` and `common/applets/**` UI modules, dock surface and row engine, greeter login, lock and strip, card substrate, window and layer adapters, style sheets |
| esbuild bundles, `common/shell/run.sh`, `bundle-guard.sh`, `bundle-stamp.sh`, `scripts/artifacts.sh`, `scripts/build-all.sh`, `scripts/check-builds.sh`, stamp sidecars, bundle cache under the old cache store, build receipt and wrapper scripts | Cargo workspace builds and install scripts with a new artifact freshness check for installed binaries and generated files; boot warm and freshness probe keep their timing and verdict behaviour | `tinshell-boot.sh` warm and probe steps, `tinshell-host.sh` warm, `tinshell-warm.service`, greeter build and install scripts, `debug build` equivalent, CI and docs |
| Greeter login and lock bundle wrapping, `/etc/greetd/tinshell-greeter.sh.stamp.json` stamping, `dist/` shell wrappers and `bundle.sh` | Rust binaries built by the workspace and installed by the new deploy script; deploy still refuses a payload that does not match its build and keeps the same deployed paths and config files | greetd `config.toml` command, `greeter.lua`, `greeter-handoff.sh`, lock launch command, `setup.sh` equivalent, boot warm, docs |
| npm workspaces, `package.json` scripts, `npm install`, `node_modules` shim links, `@girs`, `shim-types`, TypeScript, Biome, `tsc` and `scripts/gen-shim-types.ts` | Cargo workspace, `cargo fmt`, `cargo clippy`, `cargo test`, and the new repository check scripts | Installer, CI, docs, contributor commands, editor and agent instructions |
| TypeBox `config.schema.ts`, `scripts/gen-config-schemas.ts`, generated `config.schema.json` files and the JSON-schema validation subset in `common/config/loader.ts` | Rust config types, validation and defaults; keep file paths, keys, bounds, enums, closed-schema rule, tiers, seed-write reconciliation and reload atomicity; schema JSON artifacts may be replaced unless the open question keeps them deployed | Config loaders, `config get\|set\|reload\|all\|update` commands, migrations and prune code, greeter deploy files, docs and tests |
| `scripts/gen-hypr-rules.ts` rule data format, Lua fragment text writer and placeholder mechanics | New rule generator from Rust or build data; keep the installed fragment directory contract expected by the compositor config, fragment ownership, numeric ordering, duplicate-key refusal, live size reading and identical `hl.*` rules and binds | Hyprland config wildcard require, `setup.sh` integration check, rule generator, docs |
| `scripts/gen-emoji.ts`, committed `common/emoji/data.ts` and Node scripts that derive it | Build-time emoji table generation in the new repository from the same Unicode and CLDR inputs; keep entries, names, keywords, ordering and recency ranking | Emoji search, grid, insert flow, launcher tests, docs |
| Palette templates `scripts/palette/theme.template.ts` and `tokens.template.ts`, `scripts/check-palette.mjs`, pinned renderer package and record files | New build-time renderer from the pinned palette file and revision; keep the exact colour and geometry token values, theme rules, token module values, pinned digest check and drift failure behaviour | Theme stylesheet consumers, Cairo and font consumers, shell scripts using colours, boot-refresh colour reads, CI and docs |
| `scripts/check-paths.mjs`, `.portability-allow.txt`, `scripts/check-probes.sh`, `scripts/audit-dead-code.ts` and the 56 `*.probe.*` files | New repository path check, Rust unit and integration tests, the deterministic pixel comparison harness and new dead-code or lint checks; probe coverage moves into these suites | CI, contributor docs, agent instructions, app tests and pixel scenarios |
| `common/shell/*.sh` host, mode, boot, route, bus-wait, notify, restart, ensure, new-app and deploy helper scripts | Rust binaries and install scripts, with the same user-facing commands, instance naming, environment block, duplicate guard, stop order, fallback fleet, deploy outcome names and safe config write rules | Units, keybinds, desktop entries, promptd clients, installer, docs, tests |
| `tinshell-host.sh` and `tinshell-mode.sh` shell CLI implementations | New Rust CLI binaries or scripts with the same user-facing subcommands and results where they are part of the workflow; internal shell logic is not copied | `tinshell-shell.service`, `tinshell-warm.service`, dev units, setup, keybinds, docs |
| `setup.sh` internal structure, package loops, root step shell bodies and systemd template substitution | New repository installer with the same ordered, idempotent machine steps and the same installed files; template tokens and rendered unit lines use the new layout | Unit templates, desktop entries, tmpfiles, pacman hook, portal files, sudoers, modprobe and udev lines, greeter deploy, docs |
| `common/shell/deploy-config.sh` helper bodies and `TINSHELL_DEPLOY_*` shell plumbing | New install code with the same seed, payload and line semantics, md5 reporting and force behaviour; environment names may change only with call sites updated | Greeter install, setup root steps, tests, docs |
| Node-based dev harness: `apps/greeter/dev/*`, `greetd-dummy.py`, `preview.sh` Node assumptions, probe launch wrappers and test-only debug hooks | Rust test harness, fake greetd session server and the pixel comparison harness; keep the greeter preview mode behaviour where the open question requires it | Greeter dev scripts, docs, test commands |
| Applet request framing `base64(JSON)` tokens, `common/applets/backend-protocol.ts`, `socket-protocol.ts`, the `/run/tinshell/applets.sock` line protocol and transport module scan | New typed IPC messages and socket framing, still cross-user for the greeter with the same socket path, directory permissions, group, envelope error categories and member access rules; the exact wire syntax changes with both ends updated | Applets backend server, backend client, socket client, greeter strip, dock action code, transport and socket tests, docs |
| AGS signal, timer, GLib/Gio asynchronous binding wrappers and Gnim cleanup helpers | Rust event-loop primitives chosen with the stack; behaviour such as timer clamping, main-context ordering, file monitors, cancellable async work and teardown order is preserved in Rust tests | Every app and shared module that uses timers, file monitors, subprocesses or signal subscriptions |
| Live tinshell v1 paths, names and internal runtime files used by development runs (config, state, data, runtime directories, D-Bus names, layer namespaces, app ids, lazy loaded sets, restore claims, stamps, caches, IPC runtime files) | Development and test instances use isolated `XDG_*` directories or explicit `TINSHELL_*` path overrides, distinct IPC, D-Bus, layer namespace and app id names, and tinshell v2 internal files under distinct development names; only final switchover uses the installed paths and names | Development launcher, test harness, boot script, greeter deploy and contributor docs |

## Not replaced

These remain part of the product contract and stay in `parity.md`:

- The user-facing `tinshell-mode`, `tinshell-host`, `tinshell-route` workflows
  and their results, the boot orchestrator behaviour, fallback fleet and lazy
  restore rules.
- The config file locations and keys, state file locations and data contents,
  clipboard storage layout, note storage and history data, local index data,
  greeter deployed config paths and last-user file, read in place at switchover.
- The external D-Bus names, layer namespaces, app ids, MPRIS name, portal
  backend id, polkit agent interface, PAM stack, greetd socket protocol and
  desktop entry ids.
- The palette colours and tokens, compositor rule effects and keybinds, and
  the installed package list and root machine settings.
