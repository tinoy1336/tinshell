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
  for file in "${scripts[@]}"; do
    if is_shell_script "$file"; then
      if ! shellcheck -x -S warning "$file"; then
        failures=$((failures + 1))
      fi
    fi
  done
fi

if [ "$failures" -ne 0 ]; then
  printf 'check-scripts: %d failure(s)\n' "$failures" >&2
  exit 1
fi
printf 'check-scripts: %d script(s) checked\n' "${#scripts[@]}"
