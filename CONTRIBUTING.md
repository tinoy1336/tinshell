# Contributing

Read [`AGENTS.md`](AGENTS.md) first. It carries the layout, the launch path, the
config model, the build and freshness gates, and the binding gaps. Every app has
its own spec beside its sources at `apps/<app>/AGENTS.md`; work in an app starts
from that file plus the root one.

## Scope

This is a desktop shell for one machine and one compositor: Hyprland on Arch,
running the AGS (Astal/GTK4) stack on gjs. It is published so the code can be read
and learned from. Issues and pull requests are welcome where they fix something
wrong — a bug, a crash, a stale document. A feature another setup wants is not
promised a merge, because every surface here serves this desktop's layout.

## Getting a machine to the point where checks run

```bash
git clone https://github.com/tinoy1336/tinshell.git
cd tinshell
./setup.sh
```

`setup.sh` installs packages, generates `@girs/` with `ags types`, generates
`shim-types/`, links the scripts and the promptd clients into `~/.local/bin`, and
installs the units. It also runs the steps that need root. It assumes it owns the
session, so read it before running it on a machine you care about.

## What CI checks

`.github/workflows/ci.yml` runs six jobs on a stock ubuntu runner, and its header
states what it cannot check and why. What each job enforces:

| Job | Command | What it proves |
| --- | --- | --- |
| `check` | `npm ci`, `npx biome check .`, `npm run check:schemas`, `npm run check:probes` | formatting and lint, the generated `config.schema.json` files match their sources, and every probe that needs no `gi://` passes under plain Node 22 |
| `palette` | fetches the pinned palette, then `COLOURWAY_PALETTE=… node scripts/check-palette.mjs` | both colour carriers and their records match what the pinned palette renders |
| `portability` | `node scripts/check-paths.mjs` | no tracked file names where this checkout lives |
| `shellcheck` | `git ls-files -z '*.sh' \| xargs -0 shellcheck --severity=error --format=gcc` | no shell script that cannot run at all |
| `secrets` | `gitleaks detect` over the history and `gitleaks dir` over the tree | no credential in the history or in the checkout |
| `commits` | a range check over the commits a push or pull request adds | the message conventions below |

Three things CI cannot do, because they resolve the Arch-only `ags` toolchain and
the typings generated from it: `npm run typecheck`, `npm run build:all` and
`npm run check:builds`. A job that pretended to run them on an ubuntu runner
would be a green badge over nothing.

The probe job ends with one coverage line:

```
PROBE COVERAGE: <ran> of <total> probes ran, <skipped> skipped.
```

A skip is never a pass. The runner names every probe it skipped. On a machine
that carries the toolchain, `PROBE_REQUIRE_FULL=1` turns a skip into a failure,
and `PROBE_AGS_VERSION=X` fails when the `ags` on PATH is not the version the
bundled tier is written against.

## What to run before you send a change

The tier CI cannot run, in this order:

```bash
npm ci
./setup.sh                  # once, to generate @girs and shim-types
npm run check               # biome, shim types, tsc, schemas, hypr rules, palette, probes
npm run build:all           # every shipped artifact, through the one bundler
npm run check:builds        # every artifact against the sources it was built from
```

The individual checks, when you want one of them alone:

```bash
npm run lint                # biome check .
npm run format              # biome format --write .
npm run typecheck           # both tsc programs
npm run check:schemas       # the committed config.schema.json files
npm run gen:schemas         # regenerate them after editing a config.schema.ts
npm run check:hypr-rules    # the generated compositor fragments
npm run gen:hypr-rules      # render them into ~/.config/hypr/rules/
npm run check:palette       # the generated colour carriers
npm run check:probes        # the probe tier
npm run check:builds        # artifact freshness
```

Read the exit code, not the last printed line. `npm run check` prints its own
summary, but a check that failed is the exit code.

The palette gate reads the palette from the standard configuration location and
holds it to the digest `scripts/palette/pin.json` records; CI fetches that exact
file into `COLOURWAY_PALETTE`. A different palette fails as `palette-mismatch`
rather than silently re-theming the desktop. A stale carrier is fixed by
`npm run check:palette -- --write` and a commit of the carriers and their
records. `COLOURWAY_BIN` points the gate at a local executable instead of the
published renderer.

## Verifying a change in the shape it ships in

A running instance serves the bundle it booted, so an edit under `apps/` or
`common/` is live only after that instance restarts:

```bash
systemctl --user restart tinshell-shell
ags -i shell request "dock ping"
```

During development run the app as an island, so a reload is targeted and a crash
stays out of the production shell:

```bash
tinshell-mode island <app>
tinshell-mode shell
```

## Style

Formatting and lint rules are committed as `biome.json` and enforced by
`npx biome check .`. There is no separate editor config, so run the formatter
rather than matching it by hand.

Prose in code, documents and commit messages states technical fact. No dates, no
discovery story, no record of what a module used to be.

Shared code has one implementation per primitive. A second name for a shared
helper — an alias re-export, a local pass-through — is a defect, not a
convenience: the copies drift and a fix lands in one of them.

## Paths

No tracked file may name where this checkout happens to live, and none may name a
runtime directory by a fixed uid. Write the reference for its reader: `~`,
`$HOME`, the `__TREE__` and `__HOME__` install-time tokens, the XDG directories,
`/etc`, `/usr`, `/var`, `/tmp`, or a path relative to the repository root. The
rule binds prose as it binds code, because the gates that select by extension
never open a markdown file.

```bash
node scripts/check-paths.mjs
```

- RIGHT: `` `common/shell/run.sh` ``, `` `${XDG_RUNTIME_DIR}/tinshell` ``.
- WRONG: an absolute path into one machine's home directory, a tilde path into a
  development checkout directory, or a runtime path with a uid spelled out.

A deliberate exception is one line in [`.portability-allow.txt`](.portability-allow.txt),
in the same diff as the reference it excuses, because the reason has to be
reviewable beside it:

```
<path>:<line>|<detector>|<reason>
```

An entry that matches nothing is reported stale and goes away with the reference.

## Commits

One commit per landing change: a change that stands on its own, passes the
checks, and can be reverted without dragging something unrelated with it. Commit
it in the same pass that finishes and verifies it.

- RIGHT: one commit that resolves the tree from its own location, carrying the
  scripts, the templates and the fixtures that follow from that one decision,
  plus the documents that described the old behaviour.
- WRONG: one commit holding a bug fix, a lint sweep and an unrelated rewrite.
- WRONG: a fix spread over three commits where only the third one works.

Before committing:

1. `git status` — read the list. Every entry should belong in the commit. A
   `git add -A` that swept up an artifact, an editor file or a runtime file is
   undone before the commit, not after it.
2. The checks have actually run.
3. The change works in the shape it ships in — a verified edit that has not
   restarted its instance is not a verified change.
4. Nothing from [Never committed](#never-committed) is staged.

### Message shape

```
type(scope): imperative subject

Why the code changed, stated in terms of the code: the constraint that was
violated, the failure the change removes, and the decision taken instead.
Wrap the body at 72 columns. Name the files and symbols that moved.
```

| Part | Rule |
| --- | --- |
| type | one of `feat`, `fix`, `docs`, `style`, `refactor`, `perf`, `test`, `build`, `ci`, `chore`, `revert` |
| scope | the app or subsystem (`dock`, `launcher`, `config`, `ci`, `portability`); omitted only for a genuinely repo-wide change |
| subject | imperative, lowercase after the colon, no trailing period, at most 100 columns |
| body | required; the reasoning, never a restatement of the diff |
| co-authorship trailer | at most one, and only where machine assistance applies: `Co-Authored-By: Pi (<model-id>)` |

The `commits` job enforces exactly these: the subject pattern, the column limit,
the absence of a trailing period, a body that is more than trailers, one
`Co-Authored-By` at most and in the form `Co-Authored-By: Pi (deepseek-flash)`,
and no home path in the message. It reads only the commits a push or pull request
adds and skips merge commits, whose messages are generated.

RIGHT:

```
fix(dock): keep the panel open when the release lands outside the applet

A press inside an applet and a release outside it delivered no leave event,
because the compositor's implicit grab held the pointer focus on the surface
for the whole gesture. A latched "cursor inside" then kept the panel open with
nothing left to close it.

Re-run the crossing at the release point and replay a leave from that
geometry. A release still never opens a panel.
```

WRONG, one line each:

- `fix: stuff` — no scope, and a subject that names nothing.
- `fix(dock): fixed the thing.` — past tense, a trailing period, no body.
- `Update AGENTS.md` — not a conventional subject.
- a body that walks the diff file by file and leaves the reason out.
- two `Co-Authored-By` lines, or a `Generated with …` line: one model, one line,
  never a roster.

### Never in a message

- An absolute home path (`/home/…`, `/Users/…`), a hostname, or an account other
  than the org in the remote. The portability gate covers tracked files; a commit
  message is not covered, so there the rule is on the author.
- A credential of any kind, including a partial or redacted-looking prefix.
- A date, a story of how the problem was found, or a phase number.

## Never committed

A file is committed when it is a source of truth. Anything a build, an install or
a running session derives stays out, and [`.gitignore`](.gitignore) is that rule's
executable form.

| Not committed | Because | It lives in |
| --- | --- | --- |
| `node_modules/` | installed from the lockfile | the working tree |
| `@girs/`, `apps/greeter/@girs` | generated by `ags types` from the installed toolchain | the working tree |
| `dist/`, `*-tinshell.js`, `*-tinshell.wrapper.sh`, stamp sidecars | built artifacts: a snapshot of the sources | the bundle store under `~/.cache/tinshell-bundle/`, and `/etc/greetd/` for the deployed greeter |
| an app's live `config.json` | the values the running desktop holds | `~/.config/tinshell/<app>.json` |
| `$XDG_RUNTIME_DIR` state, `~/.local/state/tinshell/`, `/tmp` output | re-created by the next boot or session | where it already is |
| editor and tool state (`.pi/`, `.pi-subagents/`, `.zcode/`, `*.log`) | local to the machine that produced it | untracked |

The generated `apps/<app>/config.schema.json` is the deliberate exception. The
schema generator writes it and it is committed, so a checkout restores a complete
config trio without a regeneration step. It is never edited by hand: edit
`config.schema.ts`, run `npm run gen:schemas`, and let `npm run check:schemas`
prove the pair matches.

A file that is wanted but ignored, or ignored but wanted, is fixed in
`.gitignore` in the same commit as the change that made it so — never by
`git add -f`.

## Branches and releases

`main` is the only long-lived branch. This working copy is the deployable: the
installer renders the checkout's own path into every unit and desktop entry it
writes, so there is no artifact to version, tag or publish. A pull request may
come from a short-lived branch or a fork; it lands on `main` and the branch goes
away.

## Licence

Contributions are accepted under the MIT licence in [`LICENSE`](LICENSE).
