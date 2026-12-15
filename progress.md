# Progress

## Milestone 0: discovery

### Done

- Read the milestone brief and the old tree's root contract, contributing guide,
  app specs, shared specs, scripts, units, desktop entries, greeter deploy
  files, promptd clients, palette files, generators and config defaults.
- Inventoried every app, applet, command, config key, state file, generated
  artifact and machine integration from the old tree.
- Wrote the repository contract, parity checklist, non-parity list and open
  questions in the new repository root.
- Created the new repository and initialized Git with a Rust build ignore file.
- Applied the project decisions: the project is tinshell v2, the reference tree
  is tinshell v1, development instances use isolated XDG directories and
  distinct names, and user config, state and data formats stay compatible at
  switchover.
- Audited the config and state inventory for exact paths and formats.

### In flight

- Nothing. Milestone 0 authoring is complete.

### Blocked

- Rust UI stack selection waits for the milestone 1 spike (recorded in
  `AGENTS.md`, not an open question).
- Q10, Q12, Q13, Q15 and Q16 need user decisions before the affected
  interfaces, boot screen, build dependencies and socket protocol are frozen.
- Q1 to Q8 need confirmation of tinshell v1 documentation versus code before
  those behaviours are implemented.
- Q11 and Q14 are resolved by the switchover data compatibility decision.

## Next milestone

Milestone 1 starts with the UI stack spike, the deterministic pixel comparison
harness and the shared interface freeze. No crate exists yet.
