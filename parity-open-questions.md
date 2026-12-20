# Open questions

No open questions remain. Every conflict between tinshell v1 documentation and
code, and every design decision behind the contract, is resolved below. The
rulings are applied in `AGENTS.md`, `parity.md`, `non-parity.md` and
`progress.md`.

## Current verification status

No conflict remains between tinshell v1 documentation and code. All 369
captured reference scenarios compare with zero differing pixels against
`harness/expected/v1/` through `harness/tests/pixel-oracle.sh`; 361 have
production-path oracle renderers and pixel tests and 8 are slice-crate
previews. The workspace test suite passes 1689 tests across 81 suites, with 3
harness crate tests. The 156 manifest rows without a reference image carry an
explicit disposition: 21 `covered-by-feature-test`, 134 `non-v1-parity`, 1
`v2-only` and 0 `remaining-live-only`, with per-row evidence in
`harness/README.md` and `parity.md`. `<instance> debug frames` and the state
`frame-runs.tsv` log have host IPC, `tinshell-ipc` client and
`tinshell-app::frame_log` tests for option parsing, reply fields, percentile
and missed-deadline boundaries, stall handling, atomic append, isolated
development state paths, 60 s cap timeout selection (75 s for `debug frames`
requests, 30 s for ordinary requests) and bounded timeout failure. An isolated
v2 dev dock on the real Hyprland session measured 56 frames over 1.0 s at 56.0
fps through the route path, wrote the TSV header and row, measured 1.33% idle
CPU over 3 s, and left zero dev layers while the production shell stayed
active. Release binaries and their source stamp are current over 457 source
files (`b30d33fc5222d147743fb1d36a97385b74e51f1e83b3f6aae7c24a121da04e1e`), and
palette carriers are current at revision 2575377. The rulings below stay as
recorded.

Resolved status and remaining open items:

- Resolved: Q1 to Q20 below, including the approved `keyboard.enabled` default
  of false, promptd `astal-auth` PAM validation, approve payload error text and
  cache re-check lock, greeter config seeding, and the emoji, palette and boot
  splash input contracts. The intentional polkit masked-ask placeholder
  divergence and other approved divergences remain recorded in `parity.md` and
  `non-parity.md`.
- Verified live in isolation: development instances on the real Hyprland
  compositor mapped dock layers with settled geometry, explicit input regions
  and live focus state, served live applet, hover, touch, overflow, menu and
  clock debug paths while the production shell stayed active, sent 2x buffer
  scale requests and doubled buffers, answered notification D-Bus calls and
  mapped the popup layer, and enforced clipboard development isolation. A
  private nested compositor passed `wl-copy`/`wl-paste` text and image round
  trips, `grim` still capture, bounded `wf-recorder` video, private session
  `gdbus monitor`, read-only system-bus monitors for NetworkManager, BlueZ and
  UPower, `ext-session-lock-v1` single and two-output surfaces without null
  commits, hotplug adding a second lock card, and greeter preview mapping. A
  fake Wayland compositor and private D-Bus covered notification, promptd
  input and portal `OpenFile` flows; isolated staging rehearsal passed user
  install, greeter deploy, boot splash install, setup dry-run, root install
  preflight and switchover apply and rollback.
- Open gap: real PAM password authentication for greeter login and lock,
  system-bus polkit registration and authentication, the fresh pi session sudo
  approval dialog, live pointer and keyboard hand tests on the user session and
  real production session lock have not run.
- Verified on this host: full host service installation, compositor reload,
  host switchover and shell restart onto rebuilt release binaries. The host
  has `/etc/pam.d/astal-auth`; a staging sysroot needs that file supplied for
  the root install check.
- Open gap: distinct-resolution lock cards were not proven in the nested
  compositor because it reported both outputs with the same `WAYLAND-1`
  metadata; output removal and live scale updates after removal have
  fake-Wayland coverage.
- Blocked external inputs: the Unicode emoji source and CLDR annotations make
  `scripts/check-emoji.sh` exit 2, and the missing `/efi/grub/bgrt-splash.bmp`
  makes `scripts/check-boot-splash.sh` exit 1 on this host.

## Resolved questions

### Q1: Notification popup default timeouts

Ruling: use the shipped defaults, 15 s for normal urgency and 8 s for low
urgency. The tinshell v1 notifications table is stale and its values are not
carried into tinshell v2.

Evidence: `apps/notifications/config.defaults.json:4-5` ships `"timeout": 15`
and `"timeoutLow": 8`, and `apps/notifications/config.schema.ts` places both
under the baked `popup` tier. `apps/notifications/AGENTS.md:32-33` listed 10 and
5.

### Q2: Notification centre geometry

Ruling: the notification centre uses width 500 and content height between 220
and 600, following the content.

Evidence: `apps/notifications/AGENTS.md:80-82` and
`apps/notifications/config.defaults.json:11-13` define `centre.width` 500 with
`centre.minHeight` 220 and `centre.maxHeight` 600. The schema removed
`centre.height` (`apps/notifications/AGENTS.md:91`). The fixed 500×600 wording
at `apps/notifications/AGENTS.md:54` is stale.

### Q3: Keyboard enabled default

Ruling: `keyboard.enabled` defaults to false in tinshell v2. Tinshell v2 sets
`enabled` to false in its config defaults and starts the keyboard gate disabled.
This is an approved intentional divergence from the tinshell v1 effective
default of true.

Evidence: tinshell v1 `apps/keyboard/config.schema.ts:37` declares
`enabled: Type.Boolean()` with no default, and
`apps/keyboard/config.defaults.json:29` sets `"enabled": true`. The schema
generator prunes `default` (`scripts/gen-config-schemas.ts:39-50`), so the old
effective default was true despite the contrary claim in
`apps/keyboard/AGENTS.md:22-23`.

### Q4: Greeter local applet domains

Ruling: the greeter binds volume and power-supply events locally. Volume reports
the no-sink state before login.

Evidence: `apps/greeter/strip/backend.ts:87-110` binds `powerSupplyEvents` and
`volume` locally, and `apps/greeter/strip/backend.ts:22-28` reports no sink
before login. `common/applets/AGENTS.md:121-123` also records volume bound in
process for the lock screen. `apps/greeter/AGENTS.md:65-69` omitted both.

### Q5: Greeter config seed versus overwrite

Ruling: greeter config deployment seeds an absent file and preserves an
existing live file. Tinshell v2 docs do not claim an overwrite on deploy.

Evidence: `apps/greeter/install.sh:20-25,84,176` uses `deploy_seed_config`,
which seeds only when absent and preserves the live file unless `--force` is
passed (`common/shell/deploy-config.sh`). The overwrite comment at
`apps/greeter/state.ts:7-8` is stale.

### Q6: Polkit reply subject kind

Ruling: both `polkit status` and `polkit register` report subject kind
`unix-session`.

Evidence: `apps/polkit/AGENTS.md:31-32` requires the `unix-session` kind with a
`session-id` detail and rejects the old `session` kind.
`apps/polkit/commands.ts:23-24` reports
`subject=unix-session:<id>` from `polkit status`, while line 31 reports
`subject=session:<id>` from `polkit register`.

### Q7: User linger for the boot warm service

Ruling: the tinshell v2 installer runs `loginctl enable-linger` for the session
user.

Evidence: `AGENTS.md:225-229` states that `tinshell-warm.service` needs user
linger. `setup.sh:362-381` installs and enables the warm unit but never runs
`loginctl enable-linger`.

### Q8: Greeter preview and harness modes

Ruling: the greeter keeps preview as a development mode and accepts `1`,
`login` and `lock`. The old `TINSHELL_GREETER_HARNESS` mode and dummy greetd
server are replaced by the Rust test and pixel harness.

Evidence: `apps/greeter/mode.ts:7-29` accepts
`TINSHELL_GREETER_PREVIEW=1|login|lock` and defines the fourth harness mode
against `dev/greetd-dummy.py`. `apps/greeter/preview.sh` accepts only `login`
and `lock`.

### Q9: Rust UI stack and reference capture harness

Ruling: tinshell v2 is a custom Rust shell on Wayland and layer-shell with
`layershellev` or `wayland-client` plus `sessionlockev`, drawn with `cairo-rs`
0.22.11 and `pangocairo` 0.22.9. It has no GTK dependency. `wgpu` 27.0.1 is
limited to texture caching and compositing where rendered pixels stay identical
to the Cairo reference. Avoid per-frame CPU rasterization for animated elements
where a GPU path or cached texture remains pixel-identical.

Evidence: the stack evaluation rendered the same 800×440 image at scale 2
through the gjs/Pango/Cairo baseline and Rust `cairo-rs` plus `pangocairo`. The
Rust result had 0 differing pixels of 352,000. `tiny-skia` 0.12 differed on
23,468 of 80,000 pixels, and `cosmic-text` 0.19 differed on 17,479 of 240,000
pixels. `iced_layershell` 0.19.1 needs a `winit-core` version pin to compile and
its renderers use non-Cairo rasterization. The `wgpu` 27.0.1 offscreen pass ran
on the AMD Radeon 890M iGPU and completed a cached texture upload.

Reference capture ruling: headless or nested compositor capture is approved.
`gtk4-broadwayd` offscreen widget snapshots are validated. The canonical pixel
comparison reference is the GTK Cairo renderer capture baseline, not the
production GTK OpenGL renderer (`GSK_RENDERER=gl`). Tinshell v2 Cairo/Pango
output must match the Cairo baseline with zero differing pixels and no
tolerances. Probes stay off the active workspace, use isolated environment
directories and distinct names, and clean up by exact process id.

Reference capture evidence: `harness/capture/compare-gsk.sh` compared
`Gsk.CairoRenderer` with `Gsk.GLRenderer` on the files card header at 320x165.
The GL render differed on 16,411 of 52,800 pixels, from antialiasing and
alpha rounding (`128` in Cairo, `127` in GL) on the translucent background,
text, button edges and glyphs. This is an internal GTK rendering difference.
The GL comparison is informational only and is not an acceptance baseline.

### Q10: CLI and IPC compatibility at switchover

Ruling: tinshell v2 designs new CLI syntax and IPC. Changing every in-repo
caller is in scope for this migration: scripts, keybinds, clients, probes, unit
files and generated rules. Operations, routing order, fallback paths, timing and
exit-code meanings are preserved. Installed promptd wrapper names keep their
contracts for external tools that call them.

Evidence: `common/shell/tinshell-route.sh:13-36`,
`common/shell/tinshell-host.sh:13-29` and
`common/shell/tinshell-mode.sh:1-30` define the old command lines and exit
rules. `setup.sh:229-285` installs those commands and the promptd wrappers
`prompt`, `zenity`, `pinentry-promptd`, `ssh-askpass-promptd`,
`sudo-approve-askpass` and `sudo-approve-password-cat`. The old
`ags -i <instance> request` transport is replaced.

### Q11: Migration of existing user data

Ruling: user-facing config keys, state and data formats stay compatible so
tinshell v2 reads existing files in place after switchover. Migrate only where
the mechanism genuinely changes. Internal framework files (lazy loaded sets,
restore claims, stamps, caches and IPC runtime files) are not user data and get
tinshell v2 equivalents under distinct development names.

Evidence: user files keep their paths and formats in `parity.md`.
`AGENTS.md` and `non-parity.md` record the development isolation rules.

### Q12: Boot splash and machine assets

Ruling: keep the existing C boot splash program, its dracut module, units,
drop-ins, config inputs and external asset contract. Document the asset
prerequisites for a fresh machine. The required assets are external inputs and
are not in the tinshell v1 tree:
`/usr/local/src/tinshell-splash/mark.svg`,
`/efi/grub/bgrt-splash.bmp`, `/boot/grub/themes/house/theme.txt`, the invoking
user's colourway palette configuration and `/run/systemd/ask-password` at boot.
The build-time config inputs under `/usr/local/src/tinshell-splash/` stay
available for the C program.

Status: ported. The C source and refresh script live at
`scripts/boot-splash/tinshell-splash.c` and
`scripts/boot-splash/tinshell-boot-refresh`. The source copies of the
build-time config files live at
`crates/tinshell-greeter/boot-config.defaults.json` and
`crates/tinshell-greeter/boot-config.schema.json`. The external paths, dracut
module, units, drop-ins and refresh flow stay unchanged. Static tests check
script syntax, compile the C source when `gcc` is present, and check deployed
files in a temporary sysroot; they do not run the refresh on the host.

Evidence: `apps/greeter/boot/AGENTS.md:1-35` describes the C program,
`tinshell-boot-refresh`, the dracut module, two units and drop-ins.
`apps/greeter/boot/tinshell-boot-refresh:70-97,183-214` reads the mark, frame,
theme and palette from those external paths.

### Q13: Palette and emoji data sources

Ruling: keep the pinned external palette repository, revision and digest. Keep
the emoji Unicode and CLDR inputs. Keep the digest and drift gates. Do not
vendor either input unless offline builds become a requirement.

Evidence: `scripts/palette/pin.json:1-13` pins `@tinoy/colourway` 0.1.0 and a
palette file in the dotfiles repository at revision `2575377` with sha256
`15322952c371949710ae4648cc4e1feb64c5ff750451bc8f85113e1aa3b2127a`.
`scripts/check-palette.mjs:22-32` resolves the palette from
`COLOURWAY_PALETTE` or the standard configuration location.
`scripts/gen-emoji.ts:1-34` needs Unicode `emoji-test.txt` and optional CLDR
annotations.

### Q14: Deployed greeter config schema artifacts

Ruling: live greeter config files keep their paths and keys
(`/etc/greetd/tinshell-greeter/config.json` and
`/etc/greetd/tinshell-greeter/dock/config.json`). The generated
`config.defaults.json` and `config.schema.json` artifacts belong to the replaced
schema mechanism, so tinshell v2 embeds its schema and defaults and does not
ship the old greeter JSON schema artifacts.

Evidence: `apps/greeter/install.sh` deploys the live config and generated
schema files from the tinshell v1 schema generator. The C boot splash keeps its
own build-time config inputs under `/usr/local/src/tinshell-splash/`.

### Q15: PAM and polkit helper dependencies

Ruling: the lock screen links system libpam. The polkit agent keeps the helper
socket contract at `/run/polkit/agent-helper.socket`. The
`/etc/pam.d/greetd` stack, including `pam_gnome_keyring`, stays unchanged.

Evidence: `apps/polkit/AGENTS.md:37-56` requires the
`polkit-agent-helper-1` socket at `/run/polkit/agent-helper.socket` for PAM.
`apps/greeter/AGENTS.md:13-15` uses `AstalAuth.Pam` for lock, while login
authenticates through greetd and the deployed `/etc/pam.d/greetd` stack
(`apps/greeter/AGENTS.md:107-140`).

### Q16: External consumers of the applets socket and request protocol

Ruling: no external software consumes the old applets socket line protocol or
the `applets` request syntax. Tinshell v2 replaces the wire syntax and updates
every in-repo caller, including the greeter strip, backend server and client,
socket client, dock action code, transport tests and docs. The socket path
`/run/tinshell/applets.sock`, directory mode 2750, group `tinshell-greeter`,
socket mode 0660, owner-only mutators, member access rules and installed D-Bus
names stay.

Evidence: `common/applets/AGENTS.md:112-140` describes the socket, group and
owner-only mutators. `common/applets/socket-protocol.ts:1-70` defines
`TINSHELL_APPLETS_SOCKET` and version 1 of the line protocol.
`common/shell/route-map.conf` has no `applets` entry, so the applet backend is
reached over the socket rather than an external route.

### Q17: Promptd password validation path

Ruling: promptd approval password validation uses libpam directly through the
`astal-auth` service. The `sudo -S -k -v` wording in tinshell v1
`apps/promptd/AGENTS.md` is stale and is not carried over.

Evidence: `apps/promptd/Prompt.tsx:360-400` validates with
`AstalAuth.Pam.authenticate` and records that `sudo -S -k -v` re-prompts after a
rejection and counts a second failure in `pam_faillock`.
`apps/promptd/AGENTS.md:90` instead says validation runs `sudo -S -k -v`.
Tinshell v2 `crates/tinshell-promptd/src/system.rs:108-140` calls
`tinshell_services::pam` with service `astal-auth`.

### Q18: Promptd path placeholder seeding

Ruling: only text mode seeds a path-shaped placeholder as entry text. Masked
and number modes never seed.

Evidence: `apps/promptd/Prompt.tsx:665-666` excludes only masked mode, while
`apps/promptd/AGENTS.md:62` says masked and number modes never seed. Tinshell v2
`crates/tinshell-promptd/src/state.rs:424-429` seeds only `InputMode::Text`,
covered by `path_placeholder_seeds_text_mode_only` at
`crates/tinshell-promptd/src/state.rs:1442`.

### Q19: Promptd approve payload error text

Ruling: tinshell v2 renders the approve payload `error` field as visible error
text when provided. Tinshell v1 accepted and ignored the field.

Evidence: `apps/promptd/AGENTS.md:29` lists `error?` in the `approve` payload
shape, but `apps/promptd/Prompt.tsx:677-720` never reads `req.error`.
Tinshell v2 parses the field in `crates/tinshell-promptd/src/dialog.rs`, stores
it in `DialogState::approve_error` at
`crates/tinshell-promptd/src/state.rs:510`, and draws it under the body in
`crates/tinshell-promptd/src/render.rs:705`. Covered by
`approve_payload_error_is_kept_and_cleared_between_dialogs` at
`crates/tinshell-promptd/src/state.rs:1463` and
`approve_payload_error_renders_as_visible_text` at
`crates/tinshell-promptd/src/render.rs:1242`.

### Q20: Promptd cache re-check lock

Ruling: the dialog stays locked during the cache re-check before approval, and
Escape does not cancel it while the probe runs.

Evidence: `apps/promptd/Prompt.tsx:439` calls `setValidatingUI(true)` for the
final cache re-check without setting the `validating` latch, so `cancel` at
line 506 still runs past the `validating` check at line 512. Tinshell v2 sets `validating`, `locked` and
`spinner_visible` before emitting `CacheProbePurpose::Submit` at
`crates/tinshell-promptd/src/state.rs:916-922`, covered by
`cache_recheck_locks_dialog_and_blocks_escape` at
`crates/tinshell-promptd/src/state.rs:1753`.
