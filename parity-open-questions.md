# Open questions

Each entry records a conflict between the tinshell v1 documentation and code, or
a decision that needs the user before the affected tinshell v2 behaviour is
implemented. Evidence uses paths relative to the tinshell v1 tree.

## Q1: Notification popup default timeouts

- Evidence: `apps/notifications/AGENTS.md:32-33` lists `popup.timeout` = 10 and
  `popup.timeoutLow` = 5. `apps/notifications/config.defaults.json:4-5` ships
  `"timeout": 15` and `"timeoutLow": 8`. `apps/notifications/config.schema.ts`
  places both under the baked `popup` tier.
- Options: use the shipped values (15 and 8) and fix the AGENTS table, or use
  the AGENTS values (10 and 5) and change the shipped defaults.
- Recommendation: use the shipped 15 and 8 values, because the running daemon
  reads `config.defaults.json`.

## Q2: Notification centre geometry

- Evidence: `apps/notifications/AGENTS.md:54` calls `Centre.tsx` the 500×600
  layer surface. `apps/notifications/AGENTS.md:80-82` and
  `apps/notifications/config.defaults.json:11-13` instead make the height
  follow content between `centre.minHeight` 220 and `centre.maxHeight` 600,
  with fixed width 500. The schema removed `centre.height`
  (`apps/notifications/AGENTS.md:91`).
- Options: content height bounded by 220 to 600 at width 500, or a fixed
  500×600 window.
- Recommendation: content height bounded by 220 to 600 at width 500, matching
  the defaults, schema and detail lines.

## Q3: Keyboard enabled default

- Evidence: `apps/keyboard/AGENTS.md:22-23` says the default is `true` and the
  app's schema default is `false`. `apps/keyboard/config.schema.ts:37` declares
  `enabled: Type.Boolean()` with no default, and
  `apps/keyboard/config.defaults.json:29` sets `"enabled": true`. The schema
  generator prunes `default` (`scripts/gen-config-schemas.ts:39-50`).
- Options: effective default `true` from `config.defaults.json`, or default
  `false`.
- Recommendation: keep `true` and delete the documented "schema default false"
  claim rather than porting it.

## Q4: Greeter local applet domains

- Evidence: `apps/greeter/AGENTS.md:65-69` lists local domains as battery,
  brightness, cpu, system, power-profile, tlp and a narrow fs, and says the
  session domains are MPRIS and the media window over the socket.
  `apps/greeter/strip/backend.ts:87-110` also binds `powerSupplyEvents` and
  `volume` locally. `common/applets/AGENTS.md:121-123` says the greeter binds
  `volume` in process for the lock screen, while `apps/greeter/AGENTS.md` does
  not mention volume at all. Pre-login volume reports no sink
  (`apps/greeter/strip/backend.ts:22-28`).
- Options: bind volume and power-supply events locally in the greeter with the
  documented pre-login no-sink state, or keep the narrower documented domain
  list.
- Recommendation: bind both locally as the code does, keep the no-sink state
  pre-login, and update the greeter spec.

## Q5: Greeter config seed versus state comment

- Evidence: `apps/greeter/state.ts:7-8` says `install.sh` overwrites
  `config.json` with defaults each time. `apps/greeter/install.sh:20-25,84,176`
  uses `deploy_seed_config`, which seeds only when absent and preserves an
  existing file unless `--force` is passed (`common/shell/deploy-config.sh`).
- Options: seed on first deploy and preserve after, or overwrite with defaults
  on every deploy.
- Recommendation: seed and preserve, matching `install.sh` and the greeter
  deployment table; delete the stale state comment.

## Q6: Polkit reply subject kind

- Evidence: `apps/polkit/AGENTS.md:31-32` says the subject kind is
  `unix-session` with a `session-id` detail and the old `session` kind is
  rejected. `apps/polkit/commands.ts:23-24` reports
  `subject=unix-session:<id>` in `polkit status`, but `apps/polkit/commands.ts:31`
  reports `registered (subject=session:<id>)` from `polkit register`.
- Options: preserve both old messages as written, or unify both commands on
  `unix-session` (or on the old `session` spelling).
- Recommendation: unify both on `unix-session` and update any tests that match
  the reply text.

## Q7: User linger for the boot warm service

- Evidence: `AGENTS.md:225-229` says `tinshell-shell.service` and
  `tinshell-warm.service` rely on the user manager, and that
  `tinshell-warm.service` needs `loginctl enable-linger`. `setup.sh` installs
  and enables the unit at lines 362-381 but never runs
  `loginctl enable-linger` (no occurrence in the file).
- Options: have the installer run `loginctl enable-linger` for the session user
  and document it, or keep it a manual documented step and report it as missing.
- Recommendation: have the installer enable linger, so the warm service works
  at boot as documented.

## Q8: Greeter preview and harness modes

- Evidence: `apps/greeter/AGENTS.md:8-16` lists login, lock and preview modes.
  `apps/greeter/mode.ts:7-29` defines a fourth development mode,
  `TINSHELL_GREETER_HARNESS=1`, against `dev/greetd-dummy.py`, and accepts
  `TINSHELL_GREETER_PREVIEW=1|login|lock`; `apps/greeter/preview.sh` only
  accepts the arguments `login` and `lock` and sets
  `TINSHELL_GREETER_PREVIEW=$MODE`.
- Options: keep preview as a development tool and replace the harness and
  dummy greetd server with the tinshell v2 test harness, or carry both
  development modes into tinshell v2 as product features. Decide whether
  `TINSHELL_GREETER_PREVIEW=1` stays accepted.
- Recommendation: keep the preview tool and accept both `1` and `login` for it,
  and replace the harness with the Rust test harness.

## Q10: External CLI compatibility at switchover

- Development isolation is decided: dev and test instances use isolated XDG
  directories or explicit `TINSHELL_*` path overrides, distinct IPC names,
  D-Bus names, layer namespaces and app ids, and never touch live tinshell v1
  files.
- Evidence: `common/shell/tinshell-route.sh:13-36`,
  `common/shell/tinshell-host.sh:13-29` and `common/shell/tinshell-mode.sh:1-30`
  document the installed command lines and exit rules. `setup.sh:229-285`
  installs those three commands plus the promptd wrappers `prompt`, `zenity`,
  `pinentry-promptd`, `ssh-askpass-promptd`, `sudo-approve-askpass` and
  `sudo-approve-password-cat`. The tinshell v1 router and tools also accept
  `ags -i <instance> request`, which tinshell v2 replaces.
- Options: (a) keep the installed command names and documented arguments,
  replies, fallback behaviour and exit codes for the three router and host
  commands and the promptd wrapper names, while replacing the old AGS request
  syntax with the tinshell v2 IPC client; or (b) design new command-line syntax
  for those tools and update every call site in this repository.
- Recommendation: option (a). Keep the installed CLI names, their subcommands
  and their promptd fallback contracts so keybinds, scripts and other software
  keep working; replace only the internal transport and `ags` invocations.

## Q12: Boot splash and machine assets

- Evidence: `apps/greeter/boot/AGENTS.md:1-35` describes a C program,
  `tinshell-boot-refresh`, a dracut module, two units and dracut drop-ins.
  `apps/greeter/boot/tinshell-boot-refresh:70-97,183-214` reads the mark from
  `/usr/local/src/tinshell-splash/mark.svg`, the frame from
  `/efi/grub/bgrt-splash.bmp`, the theme from
  `/boot/grub/themes/house/theme.txt` and the palette from the invoking user's
  colourway configuration. Those assets are not in the tinshell v1 tree.
- Options: keep the C program and the same external assets, or rewrite the
  splash in Rust; state where the mark, frame, theme and palette come from on a
  fresh machine, and whether the installer still rebuilds initramfs, the
  unified kernel image and the GRUB menu.
- Recommendation: keep the C program and its asset contract for the rewrite
  milestone, and record the external asset prerequisites for a fresh machine.

## Q13: Palette and emoji data sources

- Evidence: `scripts/palette/pin.json:1-13` pins the external package
  `@tinoy/colourway` 0.1.0 and a palette file in the dotfiles repository at
  revision `2575377` with sha256
  `15322952c371949710ae4648cc4e1feb64c5ff750451bc8f85113e1aa3b2127a`.
  `scripts/check-palette.mjs:22-32` resolves that palette from
  `COLOURWAY_PALETTE` or the standard configuration location.
  `scripts/gen-emoji.ts:1-34` needs a Unicode `emoji-test.txt` source and
  optional CLDR annotations; the committed `common/emoji/data.ts` is generated
  from them.
- Options: keep the same palette pin, renderer source and emoji
  Unicode/CLDR sources at build time, or vendor the resulting palette tokens
  and emoji table so builds need no external files. Decide whether the check
  still fails on palette drift.
- Recommendation: keep the pinned external palette and emoji inputs, keep the
  digest gate, and vendor only if offline builds are required.

## Q15: PAM and polkit helper dependencies

- Evidence: `apps/polkit/AGENTS.md:37-56` says polkit 127 requires the
  `polkit-agent-helper-1` socket at `/run/polkit/agent-helper.socket` for PAM
  and that the setuid helper is not installed. `apps/greeter/AGENTS.md:13-15`
  says the lock uses `Gtk4SessionLock` and `AstalAuth.Pam`, while login
  authenticates through greetd and the deployed `/etc/pam.d/greetd` file
  (`apps/greeter/AGENTS.md:107-140`), including `pam_gnome_keyring`.
- Options: link a PAM library directly for the lock screen and keep the helper
  socket conversation for polkit, or use a different PAM integration. Decide
  whether the deployed PAM stack and gnome-keyring lines stay unchanged.
- Recommendation: link PAM for the lock screen, keep the polkit helper socket
  conversation, and keep the deployed PAM stack unchanged.

## Q16: External consumers of the applets socket and request protocol

- Socket path, group, directory permissions and the installed D-Bus names stay
  at switchover. The socket wire syntax and the `applets` request framing are
  internal IPC and are replaced in tinshell v2 with both ends updated. Dev
  instances use distinct socket names under the isolated runtime directory.
- Evidence: `common/applets/AGENTS.md:112-140` describes the
  `/run/tinshell/applets.sock` line protocol, the `tinshell-greeter` group and
  owner-only mutators. `common/applets/socket-protocol.ts:1-70` defines
  `TINSHELL_APPLETS_SOCKET` as the socket path override and version 1 of the
  protocol. `common/shell/route-map.conf` has no `applets` entry.
- Question: does any software outside this repository speak the old applets
  socket line protocol or the `applets` request syntax directly? If yes, name it
  and include it in the call-site update.
- Recommendation: confirm there is no external consumer and replace the wire
  syntax together with the greeter client.

## Resolved questions

- Q9: Rust UI stack choice. No user decision is needed. Milestone 1 runs the
  spike described in `AGENTS.md` and records the stack decision there before
  app code starts.
- Q11: Migration of existing user data. Resolved by project decision:
  user-facing config keys, state and data formats stay compatible so tinshell
  v2 reads existing files in place after switchover; migrate only where the
  mechanism genuinely changes. Internal framework files (lazy loaded sets,
  restore claims, stamps and caches, IPC runtime files) are not user data and
  get tinshell v2 equivalents under distinct development names.
- Q14: Deployed greeter config schema artifacts. Resolved by project decision:
  live greeter config files keep their paths and keys
  (`/etc/greetd/tinshell-greeter/config.json` and
  `/etc/greetd/tinshell-greeter/dock/config.json`). The generated
  `config.defaults.json` and `config.schema.json` files belong to the replaced
  schema mechanism, so tinshell v2 embeds its schema and defaults and does not
  need to ship the old JSON schema files.
