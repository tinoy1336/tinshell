# AGENTS.md — the build path

`common/shell/` holds the scripts the whole home is launched and built through.
Read the root [`AGENTS.md`](../../AGENTS.md) first for the launch path, the
addressing rules and the artifact model; this sheet is what the code here must
satisfy.

## Scripts

| Script | What it does |
| --- | --- |
| `tinshell-host.sh` | the one distributor — `start`, `warm`, `stop`, `list`, `status`, `env`. Applies the session env union and the `TINSHELL_SHELL` rule to every shape |
| `tinshell-boot.sh` | `boot` (the shell unit's ExecStart) and `fleet` (the OnFailure path) |
| `tinshell-mode.sh` | the preset layer over `tinshell-host`: `shell`, `island [app]`, `toggle`, status |
| `tinshell-route.sh` | the request router, with `--no-start` for keybind handlers |
| `route-map.conf` | `<app>=<instance>[,<instance>…]`. First entry is the production instance and the cold-start target; later entries are dev fallbacks that are tried while live and never started |
| `run.sh` | the bundler: `ags bundle`, the guard, the cache and the stamp |
| `bundle-guard.sh` | the build's refusal check, sourced by `run.sh` |
| `bundle-stamp.sh` | the input set, the fingerprint and the stamp: one implementation, shared by every build path and both gates |
| `deploy-config.sh` | the config-safe write helpers, sourced by `setup.sh` and every `install.sh` |
| `tinshell-bus-wait.sh` | ExecStartPre waiter for a bus name to be released, parameterized by name |
| `ensure-launcher-toggle.sh`, `ensure-launcher-emoji.sh`, `ensure-screengrab.sh`, `restart-shell.sh` | keybind wrappers, each routing to the live instance |
| `notify-failed.sh` | the dual-channel failure notice (`notify-send` plus `hyprctl notify`) |
| `new-app.sh` | scaffolds an app and wires the manifest and the registry |
| `apps.json` | the app manifest |
| `theme.css` | the generated shared stylesheet, rendered from the house palette |

## The one store

The artifact store root is resolved in exactly one place: `bundle_store_dir` in
`bundle-stamp.sh` — `${XDG_CACHE_HOME:-$HOME/.cache}/tinshell-bundle`. `run.sh`
writes through it, `scripts/artifacts.sh` locates rows in it, and both gates read
it.

Never spell that path anywhere else. A second spelling is a second store: the
build fills one, the gate reads the other, and every artifact then reads stale
however often it is rebuilt while the cause looks like a source problem. A
verdict names the store it used, so the two are distinguishable.

A stamped wrapper carries its own store: `bundle_stamp_inject` exports
`TINSHELL_BUILD_STORE` beside `TINSHELL_BUILD_STAMP`, and `<instance> debug build`
reads the sidecar from that value instead of resolving the store again. A wrapper
built before that export names no store and says so.

## One recorded identity

`build-stamp.json` is an artifact's only recorded identity: `fingerprint`,
`sources` (the input list per file, which is what lets a verdict name what moved),
`payloadSha256`, `builtAt`, the ags version and the stamp format.

`run.sh`'s cache-hit test IS the gate's question — `bundle_stamp_verify` over the
recorded fingerprint and the payload's sha256 — so there is no second fingerprint
file to disagree with the first. A build interrupted between writing the payload
and the sidecar leaves an artifact that is rebuilt next time, never one the cache
calls current while the gate calls it stale.

One instant: the input list is captured before the bundle is produced, the
fingerprint is that capture's hash, and the sidecar is written from the same
capture plus the payload's hash. A source edited during a build therefore leaves
the artifact correctly marked stale rather than silently accepted.

## The gates

`scripts/build-all.sh` builds every artifact through the one bundler and prints
artifact → source fingerprint → destination plus the store. `scripts/check-builds.sh`
re-derives each fingerprint, names the store, and exits non-zero naming every
changed, added and removed source. `--quiet` is the boot probe: no table, but the
store, the per-artifact reason and the summary still print.

A verdict is never weakened to go green. Over-invalidating costs a rebuild;
under-invalidating ships the wrong code.

## The same-run receipt

`tinshell-boot.sh` mints one receipt file for the boot run and hands the same path
to that run's warm and to its freshness probe, removing it when the probe is done.
`build-all.sh` records the artifacts it left current with the fingerprint each was
verified against, plus the universal fingerprint of the tree it built from.
`check-builds.sh` honours the receipt only while its own universal fingerprint
still equals that one, and says so when a source edit has voided it.

No receipt, no skip: a standalone `npm run check:builds` always re-derives. The
probe always states how many artifacts it verified rather than re-derived, so the
boot log never implies a check that did not happen.

## App config writes

The live config of an app (`common/config/loader.ts`) is a record of deliberate
choices, not a dump of the live tree. The live tree always carries every shipped
default, so serializing it whole writes keys the file never had the first time
any other value is saved — the trap is a tracked config that shows churn nobody
chose.

`queueWrite(source, setPaths?)` reconciles its source against the document on
disk at write time: a path reaches the file when the document already records
it, or when the session set it. `set()` records its own path; a writer that
stages a detached clone and commits it (`dock config set`, the screengrab menu)
names the paths it changed through `setPaths`. A path the source dropped is gone
from the result, which is how a prune deletes a key; a no-op save reproduces the
same bytes, and a save with nothing documented and nothing set writes no file.

An unparseable document is the one exception: it records no key set to preserve,
so the live tree is written to repair it. Never add a second write path that
stringifies the tree directly — the reconciliation is the only place that decides
what the file carries.

The loader keeps the closed schema and the defaults fallback as they are: a save
writes less than the live tree, and the first read still merges the defaults
under the file.

## Router contract

`tinshell-route.sh` probes with the empty request, which lists the command
namespaces, so one call answers "does this instance serve this app". A misspelled
app name must not spawn anything: an app with no map entry is refused with
`no live instance serves '<app>' (no route-map entry in route-map.conf)`.

A cold start is `flock`-serialized on a per-instance lock file and waited on for
up to 15 s, because a cold start that includes a bundle rebuild exceeds 6 s.

The exit mapping is narrow on purpose: a reply whose first line starts with
`error:` becomes exit 1, and every other reply keeps the CLI's own exit code.
`--no-start` exits 2 when nothing live serves the app.

## Deploy helpers

Source `deploy-config.sh`; never copy one of its bodies into a script. Three
destination classes, three implementations: `deploy_seed_config` (seeded when
absent, preserved when present), `deploy_payload_config` (always replaced, naming
the md5 it superseded) and `deploy_config_line` (marker-gated append, with an
optional validator run against the merged file). The header states why a seed and
a payload are different things rather than an asymmetry to fix.

`TINSHELL_DEPLOY_OUTCOME` reports `created`, `appended`, `already-set` or
`failed`, which is how `setup.sh` turns a root step into a skip.
