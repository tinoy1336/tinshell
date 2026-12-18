#!/usr/bin/env bash
# Emoji data gate. Exit 0 current, 1 drift, 2 missing input or generator.
set -euo pipefail

usage() {
  printf 'usage: check-emoji.sh --source <path|url> [--annotations <path|url>] [--check]\n'
}

source_arg=""
annotations_arg=""
check=0
while [ "$#" -gt 0 ]; do
  case "$1" in
    --source)
      [ "$#" -ge 2 ] || { usage >&2; exit 2; }
      source_arg="$2"
      shift 2
      ;;
    --source=*)
      source_arg="${1#--source=}"
      shift
      ;;
    --annotations)
      [ "$#" -ge 2 ] || { usage >&2; exit 2; }
      annotations_arg="$2"
      shift 2
      ;;
    --annotations=*)
      annotations_arg="${1#--annotations=}"
      shift
      ;;
    --check)
      check=1
      shift
      ;;
    -h|--help)
      usage
      exit 0
      ;;
    *)
      printf 'check-emoji: unknown argument: %s\n' "$1" >&2
      usage >&2
      exit 2
      ;;
  esac
done

if [ -z "$source_arg" ]; then
  printf 'check-emoji: missing required --source input\n' >&2
  usage >&2
  printf 'check-emoji: pass the Unicode emoji-test file or URL\n' >&2
  exit 2
fi
case "$source_arg" in
  http://*|https://*|file://*) ;;
  *) [ -r "$source_arg" ] || { printf 'check-emoji: input unreadable: %s\n' "$source_arg" >&2; exit 2; } ;;
esac
if [ -n "$annotations_arg" ]; then
  case "$annotations_arg" in
    http://*|https://*|file://*) ;;
    *) [ -r "$annotations_arg" ] || { printf 'check-emoji: input unreadable: %s\n' "$annotations_arg" >&2; exit 2; } ;;
  esac
fi

dir="$(cd -- "$(dirname -- "$(readlink -f "${BASH_SOURCE[0]}")")" && pwd)"
binary="${TINSHELL_EMOJI_BIN:-}"
if [ -z "$binary" ]; then
  root="$(cd -- "$dir/.." && pwd)"
  # shellcheck source=lib/tinshell-bin.sh
  . "$dir/lib/tinshell-bin.sh"
  if ! binary="$(tin_find_bin "$root" tinshell-emoji)"; then
    if command -v tinshell-emoji >/dev/null 2>&1; then
      binary="$(command -v tinshell-emoji)"
    else
      binary=""
    fi
  fi
fi
if [ -z "$binary" ] || [ ! -x "$binary" ]; then
  printf 'check-emoji: tinshell-emoji binary missing; build the workspace\n' >&2
  exit 2
fi

args=(--source "$source_arg")
if [ -n "$annotations_arg" ]; then
  args+=(--annotations "$annotations_arg")
fi
if [ "$check" -eq 1 ]; then
  args+=(--check)
fi

set +e
"$binary" "${args[@]}"
rc=$?
set -e
case "$rc" in
  0|1|2) exit "$rc" ;;
  *) printf 'check-emoji: tinshell-emoji exited %s\n' "$rc" >&2; exit 2 ;;
esac
