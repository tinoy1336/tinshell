#!/usr/bin/env bash
# Assuan pinentry speaking to promptd windows.
set -u

# shellcheck source=promptd-client.sh
. "$(cd -- "$(dirname -- "$(readlink -f "${BASH_SOURCE[0]}")")" && pwd)/promptd-client.sh"

FALLBACK="${PINENTRY_FALLBACK:-pinentry-gnome3}"

pctdecode() {
  python3 -c 'import sys,urllib.parse; print(urllib.parse.unquote(sys.stdin.buffer.read().decode()), end="")'
}

pctencode() {
  python3 -c 'import sys,urllib.parse; print(urllib.parse.quote(sys.stdin.buffer.read().decode(), safe="-_.~"), end="")'
}

if ! promptd_ping; then
  exec "$FALLBACK"
fi

DESC=""
PROMPT="PIN:"
TITLE=""

while IFS= read -r line || [ -n "$line" ]; do
  line="${line%$'\r'}"
  case "$line" in
    SETDESC*) DESC="${line#SETDESC }" ;;
    SETPROMPT*) PROMPT="${line#SETPROMPT }" ;;
    SETTITLE*) TITLE="${line#SETTITLE }" ;;
    OPTION*) echo "OK" ;;
    GETPIN)
      resp="$(promptd_request input "{\"mode\":\"masked\",\"title\":\"$(promptd_json_str "${TITLE:-PIN entry}")\",\"body\":\"$(promptd_json_str "$(printf '%s' "$DESC" | pctdecode)")\",\"placeholder\":\"$(promptd_json_str "$PROMPT")\"}")"
      if [ "$resp" = "error: cancelled" ]; then
        echo "ERR 83886179 Operation cancelled"
      elif [ -z "$resp" ] || [ "${resp#error:}" != "$resp" ]; then
        echo "ERR 67109135 Unexpected failure"
      else
        printf '%s' "$resp" | pctencode | { read -r encoded; echo "D $encoded"; }
      fi
      ;;
    CONFIRM)
      resp="$(promptd_request confirm "{\"title\":\"$(promptd_json_str "${TITLE:-Confirmation}")\",\"body\":\"$(promptd_json_str "$(printf '%s' "$DESC" | pctdecode)")\"}")"
      if [ "$resp" = "ok" ]; then
        echo "OK"
      elif [ "$resp" = "error: cancelled" ]; then
        echo "ERR 83886179 Operation cancelled"
      else
        echo "ERR 67109135 Unexpected failure"
      fi
      ;;
    MESSAGE)
      resp="$(promptd_request confirm "{\"title\":\"$(promptd_json_str "${TITLE:-Message}")\",\"body\":\"$(promptd_json_str "$(printf '%s' "$DESC" | pctdecode)")\",\"okLabel\":\"OK\"}")"
      if [ "$resp" = "ok" ]; then echo "OK"; else echo "ERR 83886179 Operation cancelled"; fi
      ;;
    BYE)
      echo "OK"
      exit 0
      ;;
    "")
      : ;;
    *)
      echo "OK"
      ;;
  esac
done
