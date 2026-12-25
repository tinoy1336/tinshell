#!/usr/bin/env bash
# Parse and lint every script in the repository.
set -euo pipefail

script_dir="$(cd -- "$(dirname -- "$(readlink -f "${BASH_SOURCE[0]}")")" && pwd)"
root="$(cd -- "$script_dir/.." && pwd)"
repos=("$root/scripts" "$root/systemd")

failures=0
scripts=()
while IFS= read -r file; do
  scripts+=("$file")
done < <(find "${repos[@]}" -type f \( -name '*.sh' -o -name 'tinshell-*' \) -print | sort)
if [ -f "$root/setup.sh" ]; then
  scripts+=("$root/setup.sh")
fi

is_shell_script() {
  local file="$1" first
  first="$(head -n1 "$file")"
  [[ "$first" =~ ^#!.*(bash|sh)$ ]] || [[ "$file" == *.sh ]]
}

for file in "${scripts[@]}"; do
  if is_shell_script "$file"; then
    if ! bash -n "$file"; then
      printf 'check-scripts: syntax error: %s\n' "$file" >&2
      failures=$((failures + 1))
    fi
  fi
done

if command -v shellcheck >/dev/null 2>&1; then
  shell_scripts=()
  for file in "${scripts[@]}"; do
    if is_shell_script "$file"; then
      shell_scripts+=("$file")
    fi
  done
  if [ "${#shell_scripts[@]}" -gt 0 ]; then
    sc_tmp="$(mktemp -d "${TMPDIR:-/tmp}/tinshell-check-scripts.XXXXXX")"
    trap 'rm -rf "$sc_tmp"' EXIT INT TERM
    max_jobs=8
    total="${#shell_scripts[@]}"
    for ((base = 0; base < total; base += max_jobs)); do
      pids=()
      for ((offset = 0; offset < max_jobs && base + offset < total; offset++)); do
        idx=$((base + offset))
        file="${shell_scripts[$idx]}"
        (
          rc=0
          shellcheck -x -S warning "$file" >"$sc_tmp/$idx.out" 2>"$sc_tmp/$idx.err" || rc=$?
          printf '%s\n' "$rc" >"$sc_tmp/$idx.rc"
        ) &
        pids+=("$!")
      done
      for pid in "${pids[@]}"; do
        wait "$pid"
      done
      for ((offset = 0; offset < max_jobs && base + offset < total; offset++)); do
        idx=$((base + offset))
        if [ -s "$sc_tmp/$idx.out" ]; then
          cat "$sc_tmp/$idx.out"
        fi
        if [ -s "$sc_tmp/$idx.err" ]; then
          cat "$sc_tmp/$idx.err" >&2
        fi
        rc="$(cat "$sc_tmp/$idx.rc" 2>/dev/null || true)"
        if [ "$rc" != "0" ]; then
          failures=$((failures + 1))
        fi
      done
    done
    rm -rf "$sc_tmp"
    trap - EXIT INT TERM
  fi
fi

if [ "$failures" -ne 0 ]; then
  printf 'check-scripts: %d failure(s)\n' "$failures" >&2
  exit 1
fi
printf 'check-scripts: %d script(s) checked\n' "${#scripts[@]}"
