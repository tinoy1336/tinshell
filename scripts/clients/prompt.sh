#!/usr/bin/env bash
# yad-compatible dialog CLI routed through promptd windows.
set -u

# shellcheck source=promptd-client.sh
. "$(cd -- "$(dirname -- "$(readlink -f "${BASH_SOURCE[0]}")")" && pwd)/promptd-client.sh"

orig_args=("$@")

title=""
text=""
entry=0
hide_text=0
question=0
list=0
form=0
fields=()
opts=()

while [ $# -gt 0 ]; do
  case "$1" in
    --title=*) title="${1#--title=}" ;;
    --text=*) text="${1#--text=}" ;;
    --width=*) : ;;
    --entry) entry=1 ;;
    --hide-text) hide_text=1 ;;
    --question) question=1 ;;
    --list) list=1 ;;
    --form) form=1 ;;
    --field=*) fields+=("${1#--field=}") ;;
    --column=*) : ;;
    --button=*) : ;;
    --) shift; opts+=("$@"); break ;;
    --*) : ;;
    *) opts+=("$1") ;;
  esac
  shift
done

route_rc=0
reply=""
if [ "$form" -eq 1 ]; then
  json_fields=""
  sep=""
  i=1
  for f in "${fields[@]}"; do
    json_fields+="$sep{\"key\":\"field$i\",\"label\":\"$(promptd_json_str "$f")\"}"
    sep=","
    i=$((i + 1))
  done
  payload="{\"title\":\"$(promptd_json_str "$title")\",\"body\":\"$(promptd_json_str "$text")\",\"fields\":[$json_fields]}"
  reply="$(promptd_request form "$payload")"
  route_rc=$?
  if [ -n "$reply" ] && [ "${reply#error:}" = "$reply" ]; then
    reply="$(printf '%s' "$reply" | python3 -c 'import json,sys
d=json.load(sys.stdin)
print("|".join(str(d.get(k,"")) for k in d))' 2>/dev/null)" || true
  fi
elif [ "$list" -eq 1 ]; then
  json_opts=""
  sep=""
  for o in "${opts[@]}"; do
    json_opts+="$sep\"$(promptd_json_str "$o")\""
    sep=","
  done
  payload="{\"title\":\"$(promptd_json_str "$title")\",\"body\":\"$(promptd_json_str "$text")\",\"options\":[$json_opts]}"
  reply="$(promptd_request choice "$payload")"
  route_rc=$?
elif [ "$question" -eq 1 ]; then
  payload="{\"title\":\"$(promptd_json_str "${title:-Question}")\",\"body\":\"$(promptd_json_str "$text")\"}"
  reply="$(promptd_request confirm "$payload")"
  route_rc=$?
elif [ "$entry" -eq 1 ]; then
  mode="text"
  [ "$hide_text" -eq 1 ] && mode="masked"
  payload="{\"mode\":\"$mode\",\"title\":\"$(promptd_json_str "${title:-Input}")\",\"body\":\"$(promptd_json_str "$text")\",\"placeholder\":\"\"}"
  reply="$(promptd_request input "$payload")"
  route_rc=$?
else
  printf 'prompt: no mode flag (--entry/--question/--list/--form)\n' >&2
  exit 2
fi

if [ "$reply" = "error: cancelled" ]; then
  exit 1
fi
if [ "$route_rc" -ne 0 ] || [ "${reply#error:}" != "$reply" ]; then
  if [ "$question" -eq 1 ]; then
    exec yad --text="${text:-Question}" --title="$title" --button=OK:0 --button=Cancel:1
  fi
  exec yad "${orig_args[@]}"
fi

if [ "$question" -eq 1 ]; then
  exit 0
fi
printf '%s\n' "$reply"
exit 0
