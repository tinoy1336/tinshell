# tinshell v2 project contract

This repository is tinshell v2, the Rust rewrite of the tinshell v1 Hyprland
desktop shell. tinshell v1 is the old TypeScript, GTK4 and AGS tree, also called
the old tree. It is a read-only reference for behaviour. Its path is supplied by
the task brief and is never recorded in this repository.

Use `tinshell v2` where a project name is needed. Use `tinshell v1` or `the old
tree` for the reference implementation.

## Current state

Milestone 0 is discovery. This repository holds project documents and the
derived checklists only. No crates exist yet. The Rust UI stack is not chosen:
a spike in milestone 1 evaluates `iced` with `iced_layershell` and
`exwlweventloop`, renders through `wgpu`, and checks glyphs, strokes, gradients,
rounded shapes and opacity against the GTK/Cairo baseline. If that stack
cannot meet the pixel comparison, evaluate `gpui` and record the decision here
before app code starts.

## Development isolation

During development the live tinshell v1 shell keeps running from its real paths.
A tinshell v2 development or test instance never reads or writes those paths.
Only the final switchover points tinshell v2 at the real paths and installed
names.

- Run development and test instances with isolated `XDG_CONFIG_HOME`,
  `XDG_STATE_HOME`, `XDG_DATA_HOME`, `XDG_RUNTIME_DIR` and `XDG_CACHE_HOME`
  directories, or with explicit `TINSHELL_*` path overrides for a path that does
  not derive from XDG.
- Development instances use distinct IPC names, D-Bus names, layer namespaces
  and app ids. They never claim a name that live tinshell v1 holds, such as
  `org.freedesktop.Notifications`, the polkit agent registration slot,
  `org.freedesktop.impl.portal.desktop.tinshell-portal`,
  `org.mpris.MediaPlayer2.player`, a layer namespace or an app id.
- Development and test runs never write machine-global paths:
  `/var/lib/tinshell`, `/run/tinshell`, `/etc/greetd`, `/etc/pam.d/greetd`,
  `/usr/local/src/tinshell-splash`, `/usr/local/sbin/tinshell-boot-refresh`
  or shared `/tmp/tinshell-*` files. Fixtures use temporary directories and
  test overrides.
- Internal framework files are not user data. Lazy loaded sets, restore claims,
  build stamps and caches, and IPC runtime files use tinshell v2 equivalents
  with distinct development names while tinshell v1 is live.

## Switchover data compatibility

At switchover tinshell v2 reads existing user files in place. User-facing config
keys, state files and data formats stay compatible with tinshell v1, so existing
user data is not converted.

- Config files keep their paths, keys, defaults, bounds, tiers, open or closed
  schema rule and save behaviour. A key tinshell v1 migrates or prunes keeps the
  same result.
- User state and data files keep their paths and formats: per-app `state.json`
  files, notes session and history files, clipboard history, image blobs,
  thumbnails and pinned ids, note storage, local index data, greeter config and
  last-user files.
- Migrate a user-facing format only where the mechanism genuinely changes, and
  document the change in `parity.md` and here.

## Reference rules

- The old tree is read-only. Do not edit it, run `setup.sh`, run
  `apps/greeter/install.sh`, switch modes, or run any script that changes the
  installed system.
- Read the old root `AGENTS.md`, `CONTRIBUTING.md`, every app `AGENTS.md` and
  the shared specs before using that area as a reference. Cross-check claims
  against the old source. Record conflicts in `parity-open-questions.md`.
- Do not copy the old tree's prose, comments, names for internal mechanisms or
  generated framework files.
- Bound every shell command that could run without end. Never start a GUI app
  in the foreground. Keep scratch files under a temporary directory and delete
  them when done.
- Never read or print credentials, clipboard payloads, session history or
  other user content. Tests use generated fixtures.

## Repository documents

- `AGENTS.md`: this contract.
- `parity.md`: every user-visible feature, app, applet, command, config key,
  state file, generated artifact and machine integration, with a status column.
- `non-parity.md`: old framework and host mechanisms that are replaced, the
  replacement mechanism and the call sites that change.
- `parity-open-questions.md`: conflicts between old docs and old code, and
  decisions that need the user before implementation.
- `progress.md`: what is done, in flight and blocked.

Update `parity.md` only with a test name and evidence. Update `progress.md` at
each milestone boundary and when a blocker appears.

## Layout and interfaces

No workspace layout is frozen until the stack spike chooses the UI layer. The
interfaces that must be frozen before app work starts are the config store,
command and IPC protocol, state directories, logging, theme tokens, drawing
primitives, window and layer-shell abstractions, and service clients.

Preserve these contracts from the old system:

- Config files live at `~/.config/tinshell/<app>.json` with the same keys,
  defaults, validation rules, tiers and seed behaviour. Each schema keeps its
  open or closed rule: the root is closed for every user app except annotate
  and notes, which are open at the root, and map objects accept unknown child
  keys. Closed schemas reject unknown keys. Saves write only keys already in
  the file plus keys the session set. The greeter keeps its config under
  `/etc/greetd/tinshell-greeter/`.
- State lives under `~/.local/state/tinshell/apps/<app>/state.json`. User data
  also lives at `~/.local/share/clipboard/`, the notes storage directory,
  `~/.local/share/notes/` by default, and
  `~/.local/share/tinshell/local-index/`. Machine files
  `/var/lib/tinshell/charge-cap` and `/var/lib/tinshell/plugged-since` stay
  world-readable and keep their scoped write rules. Exact paths and formats are
  in `parity.md`.
- One app owns each name: `org.freedesktop.Notifications`, the polkit agent
  slot, `org.freedesktop.impl.portal.desktop.tinshell-portal`, and each layer
  namespace or app id. Names that other software owns or calls stay unchanged.
- Every app command is prefixed with the app name. Promptd client wrappers keep
  their installed names and their fallback behaviour.
- Window and layer names used by compositor rules stay unchanged.
- Lazy apps keep the 60 s unload grace, per-owner loaded-set memory, exclusive
  restore claim and failure drop behaviour. Loaded-set files and restore claims
  are internal framework files with tinshell v2 equivalents under distinct
  development names. Keep the rest of the invariants recorded in `parity.md`.

For details, use `parity.md`, `non-parity.md` and `parity-open-questions.md`.

## Writing style

Write plain, short sentences. One idea per sentence. In docs, contractions are
fine. In code comments, state what the code does or the one non-obvious reason
or trap. Do not write a comment longer than about three lines; move the rest to
this file or the owning document. Do not restate a function name in a comment.

Do not use inflated labels for important pieces, joinery metaphors for
connections, claims that one place is the only authority, intensifiers that
justify a choice, bug-group phrasing, the word from this project's
`parity.md` filename inside code comments, ALL-CAPS emphasis, bold labels
inside comments, or long em-dash chains. Name parts of the system by what they
do. The milestone brief carries the exact banned-word list and applies it to
every committed file; do not reproduce those words in a rule list. Do not put a
manifesto at the top of a file.

Comments and docs never record history, dates, reviewers, workers, sessions,
plans, discovery stories or removed code. State the constraint in the code's
own terms instead.

Use Canadian English: colour, behaviour, favour, honour, neighbour, centre,
grey, cancelled, labelled, dialogue, catalogue, defence, licence; use -ize
endings, never -ise. Write "artifact". Keep API names, protocol names, CSS and
GTK keys, and identifiers exactly as their owners define them.

Commit messages use `type(scope): lowercase imperative subject`, at most 100
columns, no trailing period. The body explains why the change is needed in
terms of the code. One trailer only: `Co-Authored-By: deepseek-flash`. Never
include a date, home path, hostname, credential or how the problem was found.

## Verification

Once crates exist, every change runs:

```bash
cargo fmt --check
cargo clippy -- -D warnings
cargo test
```

Rendered work also runs the pixel comparison harness against the old renderer
and the feature tests for the affected app or applet. Compare raw pixels and
accept zero differing pixels. Do not use model vision as pass or fail
evidence. Run script and installation checks in the new repository before
claiming an integration works.

Milestone 0 has no code, so its verification is document review against the
old tree and the cleanliness of this repository.
