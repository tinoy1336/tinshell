# Changelog

All notable changes to tinshell are recorded in this file. Versions follow
semantic versioning.

## [2.0.0]

The 2.0.0 release ships the Rust Hyprland shell, its resident apps and the
greeter as one workspace with shared runtime and UI crates.

### Shell and host

- One process hosts the dock, launcher, notifications, keyboard, clipboard,
  promptd, polkit agent, portal file chooser and the lazy notes, files, annotate
  and media apps over a length-prefixed JSON IPC socket; the islands shape runs
  one process per app with its own socket and unit.
- Host restore mounts persistent apps in fixed order with lazy restore claims,
  per-owner loaded sets and placement tracking, preserving window sessions
  across shell restarts and unmounts.
- Layer-shell, XDG card and `ext-session-lock-v1` windows share one Wayland host
  with output scale tracking, hotplug handling, input regions, drag-and-drop,
  cursor shapes and a Vulkan image scaling path with a Cairo fallback.
- External app launches detach through transient systemd user scopes, and the
  boot, warm, restart and fallback fleet paths keep the shell recoverable.

### Applications

- **Dock**: per-output layer band with clock, volume, brightness, battery, CPU,
  RAM, network, Bluetooth, media, power profile, workspace, screengrab and
  tablet applets, panels, overflow, move mode and applet backend domains.
- **Launcher**: app, path, URL, calculator, unit, time, bang and emoji query
  sources with recent history, preview, insertion and isolated development
  testing.
- **Notifications**: freedesktop notification daemon, stacked popup layer and
  notification centre with DND, actions, persistence and rounded blur regions.
- **Keyboard**: on-screen keyboard, disabled by default, with layout, show mode,
  tablet handling and key injection.
- **Clipboard**: history capture, thumbnails, pinned entries, file offers and
  picker window; development identities disable capture and selection writes.
- **Promptd**: password, approve, input, confirm, choice and form dialogs with
  PAM validation and cached approval support.
- **Polkit**: system-bus authentication agent with active-session resolution and
  deferred promptd authentication.
- **Portal**: `org.freedesktop.impl.portal.FileChooser` `OpenFile`, `SaveFile`
  and `SaveFiles` with a Files-style chooser card.
- **Notes**: live Markdown editor with checkboxes, links, syntax reveal, block
  images, animated GIFs, drag-and-drop, history and session restore.
- **Files**: column browser with places rail, preview pane, path navigator,
  multi-selection, clipboard file paste, drag-and-drop, trash, rename and
  overwrite confirmation.
- **Annotate**: image editor with strokes, unified undo/redo, GIF animation,
  portal file chooser save-as and reopen-last restore.
- **Media**: image, video, audio and GIF viewer with playlists, zoom, MPRIS
  identity, drag-and-drop and paused session restore.
- **Greeter**: greetd login screen and `ext-session-lock-v1` lock screen with an
  applet strip, preview mode, PAM authentication and multi-output lock cards.

### Shared crates, configuration and integration

- Shared crates cover XDG paths, schema-driven JSON config, versioned app
  state, theme and palette checks, Cairo/Pango drawing, window descriptors,
  IPC protocol, external service clients, the UI widget toolkit and the app
  runtime.
- Persistent app window sessions restore geometry, workspace and output identity
  through shared placement tracking, with title and workspace clamping rules.
- Hyprland rule fragments, systemd user units, desktop entries, portal files,
  greeter templates, install scripts and snapshot-based switchover rollback are
  generated and checked from the tree.
- Development runs isolate XDG directories, IPC and D-Bus names, layer
  namespaces, clipboard access and runtime files from the installed shell.
- CI runs formatting, clippy, workspace tests, tokenless `cargo-llvm-cov`
  coverage reporting with lcov and summary artifacts, script gates, Hyprland
  rule checks and portability checks. Tagged `v*` releases verify the tag
  against the workspace version, repeat the checks, build the release binaries,
  package them with checksums and publish release notes from this changelog.
