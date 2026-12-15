# Progress

## Architecture

- UI stack: custom Rust on Wayland and layer-shell with `cairo-rs` 0.22.11 and
  `pangocairo` 0.22.9 drawing against system Cairo and Pango. No GTK
  dependency.
- Wayland integration: `layershellev` or `wayland-client` with
  `wayland-protocols` for layer-shell surfaces, XDG windows and popups, input
  panel, virtual keyboard, text input and IME. `sessionlockev` handles
  `ext-session-lock-v1`.
- Rendering evidence: Rust Cairo/Pango matched the gjs/Pango/Cairo baseline on
  all 352,000 compared pixels at scale 2. `tiny-skia` differed on 23,468 of
  80,000 pixels and `cosmic-text` on 17,479 of 240,000 pixels. `wgpu` 27.0.1
  offscreen rendering works on the AMD iGPU and is limited to texture caching
  and compositing where pixels stay identical to Cairo. Animated elements avoid
  per-frame CPU rasterization where a GPU path or cached texture stays
  pixel-identical.
- Layout and styles: implemented in Rust without GTK. The style and layout
  engine must reproduce measured geometry, colours, text metrics and
  decorations from the tinshell v1 surfaces.
- Reference capture harness: deterministic renders from the old Cairo/Pango
  path, `gtk4-broadwayd` offscreen snapshots, or a headless or nested
  compositor. Production `GSK_RENDERER=gl` still needs a baseline comparison.
  Probes stay off the active workspace, use isolated environment directories and
  distinct names, and clean up by exact process id.
- Data compatibility: existing user config, state and data paths and formats
  are read in place at switchover. Internal framework files use tinshell v2
  equivalents under distinct development names.

## Milestone 0: discovery

### Done

- Read the milestone brief and the tinshell v1 root contract, contributing
  guide, app specs, shared specs, scripts, units, desktop entries, greeter
  deploy files, promptd clients, palette files, generators and config defaults.
- Inventoried every app, applet, command, config key, state file, generated
  artifact and machine integration from the tinshell v1 tree.
- Wrote the repository contract, parity checklist, non-parity list and open
  questions in the new repository root.
- Created the new repository and initialized Git with a Rust build ignore file.
- Applied the project decisions: the project is tinshell v2, the reference tree
  is tinshell v1, development instances use isolated XDG directories and
  distinct names, and user config, state and data formats stay compatible at
  switchover.
- Audited the config and state inventory for exact paths and formats.
- Recorded the UI stack decision, pixel evidence, GPU limits and reference
  harness approach in `AGENTS.md`.
- Recorded requester decisions Q1 to Q8, Q10, Q12, Q13, Q15 and Q16, resolved
  Q9, Q11 and Q14, and applied every ruling in `AGENTS.md`, `parity.md`,
  `non-parity.md` and `progress.md`.
- `parity-open-questions.md` has zero open questions.

### In flight

- Nothing. Milestone 0 authoring is complete.

### Blocked

- No user blockers remain.
- No technical blockers. Milestone 1 still needs the production
  `GSK_RENDERER=gl` baseline comparison, the deterministic harness
  implementation and the shared interface freeze.

## Milestone plan

1. Foundations: workspace layout, config store, new CLI and IPC, theme, drawing
   primitives, window and layer-shell abstractions, the deterministic pixel
   comparison harness, and one vertical slice proving the dock pill, one
   applet, a menu and a floating card window.
2. Horizontal parity: all applets, launcher, notifications, clipboard,
   keyboard, promptd, polkit and portal, with feature tests and pixel
   comparisons.
3. Lazy apps and greeter: notes, files, annotate, media and greeter login,
   lock, preview and applet strip.
4. Machine integration: installers, scripts, systemd units, desktop entries,
   Hyprland rules, palette and emoji generators, boot splash prerequisites and
   migration, with every in-repo caller updated to the new CLI and IPC.
5. Full audit: every row in `parity.md` checked with feature tests and a
   zero-diff pixel matrix, full visual regression pass, clean build and full
   test suite.

## Next milestone

Milestone 1 starts with the deterministic pixel comparison harness, the
production `GSK_RENDERER=gl` baseline comparison, the workspace layout and the
shared interface freeze. No crate exists yet.
