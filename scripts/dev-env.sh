#!/usr/bin/env bash
# Run a command under isolated development directories and names.
set -euo pipefail

dir=""
instance="v2dev"
print_env=0
while [ "$#" -gt 0 ]; do
  case "$1" in
    --dir)
      [ "$#" -ge 2 ] || { printf 'dev-env: --dir needs a value\n' >&2; exit 1; }
      dir="$2"
      shift 2
      ;;
    --dir=*) dir="${1#*=}"; shift ;;
    --instance)
      [ "$#" -ge 2 ] || { printf 'dev-env: --instance needs a value\n' >&2; exit 1; }
      instance="$2"
      shift 2
      ;;
    --instance=*) instance="${1#*=}"; shift ;;
    --print) print_env=1; shift ;;
    --)
      shift
      break
      ;;
    *)
      break
      ;;
  esac
done

script_dir="$(cd -- "$(dirname -- "$(readlink -f "${BASH_SOURCE[0]}")")" && pwd)"
root="$(cd -- "$script_dir/.." && pwd)"
if [ -z "$dir" ]; then
  dir="${TMPDIR:-/tmp}/tinshell-v2-dev-${instance}"
fi
case "$dir" in
  /*) ;;
  *) printf 'dev-env: --dir must be absolute\n' >&2; exit 1 ;;
esac

base="${TINSHELL_DEV_BASE:-$dir}"
# TINSHELL_DEV=1 also disables clipboard live capture and selection writes in development.
vars=(
  "TINSHELL_DEV=1"
  "TINSHELL_HOME=$root"
  "TINSHELL_HOST_INSTANCE=$instance"
  "TINSHELL_CRASH_LOG=$base/tinshell-crashes.log"
  "TINSHELL_ROUTE_MAP=$root/scripts/route-map.conf"
  "TINSHELL_DEBUG_LOG_DIR=$base/logs"
  "XDG_CONFIG_HOME=$base/config"
  "XDG_STATE_HOME=$base/state"
  "XDG_DATA_HOME=$base/data"
  "XDG_CACHE_HOME=$base/cache"
  "XDG_RUNTIME_DIR=$base/run"
)

if [ "$print_env" -eq 1 ] || [ "$#" -eq 0 ]; then
  for pair in "${vars[@]}"; do
    printf 'export %s=%q\n' "${pair%%=*}" "${pair#*=}"
  done
  exit 0
fi

mkdir -p \
  "$base/config" "$base/state" "$base/data" "$base/cache" "$base/run" "$base/logs"
chmod 700 "$base/run"
for pair in "${vars[@]}"; do
  export "${pair?}"
done
exec "$@"
