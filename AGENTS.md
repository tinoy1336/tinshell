# tinshell-rs project contract

This repository is the Rust rewrite of the tinshell Hyprland desktop shell. The
old TypeScript, GTK4 and AGS tree is a read-only reference for behaviour. Its
path is supplied by the task brief and is never recorded in this repository.

## Current state

Milestone 0 is discovery. This repository holds project documents and the
derived checklists only. No crates exist yet. The Rust UI stack is not chosen:
a spike in milestone 1 evaluates `iced` with `iced_layershell` and
`exwlweventloop`, renders through `wgpu`, and checks glyphs, strokes, gradients,
rounded shapes and opacity against the GTK/Cairo baseline. If that stack
cannot meet the pixel comparison, evaluate `gpui` and record the decision here
before app code starts.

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
  defaults, validation rules, tiers and seed behaviour. Closed schemas reject
  unknown keys. Saves write only keys already in the file plus keys the session
  set. The greeter keeps its config under `/etc/greetd/tinshell-greeter/`.
- State lives under `~/.local/state/tinshell/apps/<app>/state.json`. Machine
  files `/var/lib/tinshell/charge-cap` and `/var/lib/tinshell/plugged-since`
  stay world-readable and keep their scoped write rules.
- One app owns each name: `org.freedesktop.Notifications`, the polkit agent
  slot, `org.freedesktop.impl.portal.desktop.tinshell-portal`, and each layer
  namespace or app id. Names that other software owns or calls stay unchanged.
- Every app command is prefixed with the app name. Promptd client wrappers keep
  their installed names and their fallback behaviour.
- Window and layer names used by compositor rules stay unchanged.
- Lazy apps keep the 60 s unload grace, per-owner loaded-set memory, exclusive
  restore claim and failure drop behaviour. Keep the rest of the invariants
  recorded in `parity.md`.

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
