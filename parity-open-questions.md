# Open questions

Each entry records a conflict between the old documentation and the old code,
or a decision that needs the user before the affected behaviour is implemented.
Evidence uses paths relative to the old tree.

## Q1: Notification popup default timeouts

- Evidence: `apps/notifications/AGENTS.md:32-33` lists `popup.timeout` = 10 and
  `popup.timeoutLow` = 5. `apps/notifications/config.defaults.json:4-5` ships
  `"timeout": 15` and `"timeoutLow": 8`. `apps/notifications/config.schema.ts`
  places both under the baked `popup` tier.
- Decision needed: Should the Rust defaults use the shipped config values
  (15 and 8), or the AGENTS table values (10 and 5)?

## Q2: Notification centre geometry

- Evidence: `apps/notifications/AGENTS.md:54` calls `Centre.tsx` the 500×600
  layer surface. `apps/notifications/AGENTS.md:80-82` and
  `apps/notifications/config.defaults.json:11-13` instead make the height
  follow content between `centre.minHeight` 220 and `centre.maxHeight` 600,
  with fixed width 500. The old schema removed `centre.height`
  (`apps/notifications/AGENTS.md:91`).
- Decision needed: Confirm the centre uses width 500 and content height
  bounded by 220 to 600, not a fixed 500×600 window.

## Q3: Keyboard enabled default

- Evidence: `apps/keyboard/AGENTS.md:22-23` says the default is `true` and the
  app schema default is `false`. `apps/keyboard/config.schema.ts:37` declares
  `enabled: Type.Boolean()` with no default, and
  `apps/keyboard/config.defaults.json:29` sets `"enabled": true`. The schema
  generator prunes `default` (`scripts/gen-config-schemas.ts:39-50`).
- Decision needed: Confirm the effective default is `true` from
  `config.defaults.json` and that the documented "schema default false" is
  removed rather than ported.

## Q4: Greeter local applet domains

- Evidence: `apps/greeter/AGENTS.md:65-69` lists local domains as battery,
  brightness, cpu, system, power-profile, tlp and a narrow fs, and says the
  session domains are MPRIS and the media window over the socket.
  `apps/greeter/strip/backend.ts:87-110` also binds `powerSupplyEvents` and
  `volume` locally. `common/applets/AGENTS.md:121-123` says the greeter binds
  `volume` in process for the lock screen, while `apps/greeter/AGENTS.md` does
  not mention volume at all. Pre-login volume reports no sink
  (`apps/greeter/strip/backend.ts:22-28`).
- Decision needed: Confirm the Rust greeter binds volume and power-supply
  events locally for lock, reports no sink pre-login, and reads only MPRIS and
  media window over the socket.

## Q5: Greeter config seed versus state comment

- Evidence: `apps/greeter/state.ts:7-8` says `install.sh` overwrites
  `config.json` with defaults each time. `apps/greeter/install.sh:20-25,84,176`
  uses `deploy_seed_config`, which seeds only when absent and preserves an
  existing file unless `--force` is passed (`common/shell/deploy-config.sh`).
- Decision needed: Confirm the seed-and-preserve behaviour is the required one
  and the state comment is stale.

## Q6: Polkit reply subject kind

- Evidence: `apps/polkit/AGENTS.md:31-32` says the subject kind is
  `unix-session` with a `session-id` detail and the old `session` kind is
  rejected. `apps/polkit/commands.ts:23-24` reports
  `subject=unix-session:<id>` in `polkit status`, but line 31 reports
  `registered (subject=session:<id>)` from `polkit register`.
- Decision needed: Choose the single reply wording the Rust `polkit register`
  and `polkit status` commands return; preserve the old messages or unify them
  on `unix-session`?

## Q7: User linger for the boot warm service

- Evidence: `AGENTS.md:225-229` says `tinshell-shell.service` and
  `tinshell-warm.service` rely on the user manager, and that
  `tinshell-warm.service` needs `loginctl enable-linger`. `setup.sh` installs
  and enables the unit at lines 362-381 but never runs `loginctl
  enable-linger` (no occurrence in the file).
- Decision needed: Should the new installer enable linger itself or leave it
  as a documented manual step?

## Q8: Greeter preview and harness modes

- Evidence: `apps/greeter/AGENTS.md:8-16` lists login, lock and preview modes.
  `apps/greeter/mode.ts:7-11` defines a fourth dev mode,
  `TINSHELL_GREETER_HARNESS=1`, against `dev/greetd-dummy.py`. `mode.ts:22-26`
  accepts `TINSHELL_GREETER_PREVIEW=1`, while `preview.sh` only accepts the
  arguments `login` and `lock`.
- Decision needed: Is the harness mode part of the required product parity or
  replaced developer tooling? Should `TINSHELL_GREETER_PREVIEW=1` remain
  accepted?

## Q9: Rust UI stack choice

- Evidence: The milestone brief requires a spike before committing the stack,
  starting with `iced` plus `iced_layershell` or `exwlshelleventloop` on
  `wgpu`, then `gpui` if needed. No Rust source exists yet.
- Decision needed: Record the spike result and stack choice in `AGENTS.md`
  before any app or service crate starts. The spike must prove identical
  glyph, stroke, gradient, rounded-shape and opacity rasterization against the
  GTK/Cairo baseline.

## Q10: External CLI and IPC compatibility

- Evidence: The milestone brief lists the AGS bus, `ags request` and `ags list`,
  instance addressing and the route script CLI syntax as replaced, while also
  saying every command reply, exit code and state format is designed fresh and
  all call sites are updated. The old tree exposes `tinshell-route`, `tinshell-host`,
  `tinshell-mode`, promptd client wrappers such as `zenity` and `prompt`, and
  `io.Astal.<instance>` names that external scripts could call.
- Decision needed: Which interfaces outside this repository must remain
  compatible: the `tinshell-route` command line, the `tinshell-host` and
  `tinshell-mode` command lines, the promptd wrapper names and their yad or
  zenity fallback semantics, or only the installed desktop and system names?
  Should the new router CLI accept a new syntax or keep the old one?

## Q11: Migration of existing user data

- Evidence: Old state and data live in `~/.config/tinshell/<app>.json`,
  `~/.local/state/tinshell/apps/<app>/state.json`, `~/.local/share/clipboard/`,
  `~/.local/share/notes/` and `/var/lib/tinshell/`. The brief asks for the same
  config locations, schema semantics and user state, and also allows fresh
  state formats with updated call sites.
- Decision needed: Must the Rust shell read the existing old files in place
  with the same JSON fields and migrate nothing, or may it convert to new
  formats on first start? If it converts, must clipboard history, pins, note
  sessions, edit histories, dock and keyboard state, greeter last user and
  machine charge-cap files survive the first start?

## Q12: Boot splash and machine assets

- Evidence: `apps/greeter/boot/AGENTS.md` describes a C program,
  `tinshell-boot-refresh`, dracut module, two units and dracut drop-ins.
  `apps/greeter/boot/tinshell-boot-refresh:70-97,183-214` reads the mark from
  `/usr/local/src/tinshell-splash/mark.svg`, the frame from
  `/efi/grub/bgrt-splash.bmp`, the theme from `/boot/grub/themes/house/theme.txt`
  and the palette from the invoking user's colourway configuration. Those
  assets are not in the old tree.
- Decision needed: Should the boot screen stay the C program with the same
  assets, or be rewritten in Rust? Should the new installer still rebuild
  initramfs, unified kernel image and GRUB menu, and where do the mark, frame,
  theme and palette assets come from on a fresh machine?

## Q13: Palette and emoji data sources

- Evidence: `scripts/palette/pin.json` pins the external package
  `@tinoy/colourway` 0.1.0 and a palette file in the dotfiles repository at
  revision `2575377` with sha256 `15322952c371949710ae4648cc4e1feb64c5ff750451bc8f85113e1aa3b2127a`.
  `scripts/check-palette.mjs` resolves that palette from `COLOURWAY_PALETTE` or
  the standard config location. `scripts/gen-emoji.ts` needs a Unicode
  `emoji-test.txt` source and optional CLDR annotations; the committed
  `common/emoji/data.ts` is generated from them.
- Decision needed: Should the new repo keep the same palette pin, renderer
  source and emoji Unicode/CLDR source, or vendor the resulting palette tokens
  and emoji table so builds do not depend on those external files? Does the
  style check still need to fail on palette drift?

## Q14: Deployed greeter config schema artifacts

- Evidence: `apps/greeter/install.sh:84-95` installs
  `/etc/greetd/tinshell-greeter/config.defaults.json`,
  `config.schema.json` and the dock trio. The old app's loader consumes those
  JSON files. The non-parity list allows replacing the generated schema
  mechanism while keeping config file locations and semantics.
- Decision needed: Must the Rust deploy keep installing `config.defaults.json`
  and `config.schema.json` under `/etc/greetd/tinshell-greeter/` for
  compatibility, or may the greeter embed its schema and install only the live
  config and defaults it actually reads?

## Q15: PAM and polkit helper dependencies

- Evidence: `apps/polkit/AGENTS.md:37-56` says polkit 127 requires the
  `polkit-agent-helper-1` socket at `/run/polkit/agent-helper.socket` for PAM
  and that the setuid helper is not installed. `apps/greeter/AGENTS.md:107-140`
  says the lock uses `AstalAuth.Pam`, while login authenticates through greetd
  and the deployed `/etc/pam.d/greetd` file, including `pam_gnome_keyring`.
- Decision needed: May the Rust shell link a PAM library directly for the lock
  screen and keep the helper socket conversation for polkit, or is a different
  PAM integration required? Must the deployed PAM stack and gnome-keyring lines
  stay unchanged?

## Q16: Applet socket and D-Bus external consumers

- Evidence: `common/applets/AGENTS.md:112-119,134-140` gives the applets backend
  a unix socket at `/run/tinshell/applets.sock` with a line protocol and
  owner-only mutator rules. `common/shell/route-map.conf` has no `applets`
  entry. The old D-Bus names `org.freedesktop.Notifications`,
  `org.freedesktop.impl.portal.desktop.tinshell-portal`,
  `org.mpris.MediaPlayer2.player` and `org.freedesktop.PolicyKit1.AuthenticationAgent`
  are used by other software.
- Decision needed: Confirm that D-Bus names, the socket path and the group
  permission rules stay, while the socket wire syntax may change together with
  the greeter client. Are there consumers outside this repo that speak the old
  `applets` request or socket protocol directly?
