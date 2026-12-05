#!/usr/bin/env python3
"""greetd-dummy.py — a fake greetd IPC server for testing the greeter's login
flow without a real greetd/PAM (no lockout risk, no session teardown).

Mirrors greetd-ipc(7): 4-byte native-endian length prefix + JSON payload.
IMPORTANT (verified against AstalGreet's model.vala): the client opens a NEW
socket connection per request and closes it after the response, so the server
accepts one connection per request. It also sends an extra CancelSession
request (new connection) after any error response.

Behaviour mirrors greetd's real auth flow:
  create_session → auth_message(visible "Login:") → post_auth (username)
                → auth_message(secret "Password:") → post_auth (password)
                → terminal passwords below  → error(auth_error)  [client: cancelled]
                → anything else            → success            [client: authenticated]
start_session is logged, never executed.

The failure strings are greetd's OWN: `"<pam function>: <PamReturnCode>"`
(`format!("{prefix}: {rc:?}")` in greetd/src/pam/mod.rs). One password drives
the two-message lock sequence pam_faillock really produces — an error-typed
conversation message, then the AUTH_ERR that follows it — so the card's
message handling is exercised over the wire it uses in production.

Usage:
  python3 greetd-dummy.py > /tmp/greetd-dummy.log 2>&1 &
  GREETD_SOCK=/tmp/greetd-dummy.sock TINSHELL_GREETER_HARNESS=1 <greeter bundle>
"""
import json
import os
import socket
import struct

SOCK = os.environ.get("GREETD_DUMMY_SOCK", "/tmp/greetd-dummy.sock")
# The one "correct" password — anything else fails like a real login.
PW = "789"
# Terminal passwords → the greetd error string they produce.
AUTH_ERRORS = {
    "wrong": "pam_authenticate: AUTH_ERR",
    "expired": "new auth token required: pam_chauthtok: NEW_AUTHTOK_REQD",
    "broken": "pam_start: SERVICE_ERR",
}
LOCK_PW = "locked"
LOCK_NOTICE = "The account is locked due to 9 failed logins."


def send(conn: socket.socket, obj: dict) -> None:
    payload = json.dumps(obj).encode()
    conn.sendall(struct.pack("<I", len(payload)) + payload)


def recv(conn: socket.socket) -> dict | None:
    head = conn.recv(4)
    if not head:
        return None
    (ln,) = struct.unpack("<I", head)
    body = b""
    while len(body) < ln:
        chunk = conn.recv(ln - len(body))
        if not chunk:
            return None
        body += chunk
    try:
        return json.loads(body)
    except (ValueError, TypeError):
        return None


def main() -> None:
    try:
        os.unlink(SOCK)
    except FileNotFoundError:
        pass
    srv = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
    srv.bind(SOCK)
    srv.listen(4)
    print(f"[dummy] listening on {SOCK}", flush=True)

    # Session state persists across the per-request connections.
    phase: str | None = None  # None | "visible" | "secret"
    username = ""

    while True:
        conn, _ = srv.accept()
        req = recv(conn)
        if req is None:
            conn.close()
            continue
        t = req.get("type")
        print(f"[dummy] request: {t} {req}", flush=True)
        if t == "create_session":
            username = req.get("username", "")
            phase = "visible"
            send(conn, {"type": "auth_message", "auth_message_type": "visible", "auth_message": "Login:"})
        elif t == "post_auth_message_response":
            if phase == "visible":
                username = req.get("response", "") or username
                phase = "secret"
                send(conn, {"type": "auth_message", "auth_message_type": "secret", "auth_message": "Password:"})
            elif phase == "secret":
                password = req.get("response") or ""
                if password == LOCK_PW:
                    # pam_faillock's order: the account notice first, as an
                    # error-typed conversation message...
                    send(
                        conn,
                        {
                            "type": "auth_message",
                            "auth_message_type": "error",
                            "auth_message": LOCK_NOTICE,
                        },
                    )
                    phase = "locked"
                    print(f"[dummy] LOCKED user={username!r}", flush=True)
                elif password == PW:
                    phase = None
                    send(conn, {"type": "success"})
                    print(f"[dummy] AUTH OK user={username!r}", flush=True)
                else:
                    phase = None
                    send(
                        conn,
                        {
                            "type": "error",
                            "error_type": "auth_error",
                            "description": AUTH_ERRORS.get(password, AUTH_ERRORS["wrong"]),
                        },
                    )
                    print(f"[dummy] FAILED password={password!r}", flush=True)
            elif phase == "locked":
                # ...and the AUTH_ERR that follows it once the greeter
                # acknowledges the message with post_auth(null).
                phase = None
                send(
                    conn,
                    {
                        "type": "error",
                        "error_type": "auth_error",
                        "description": AUTH_ERRORS["wrong"],
                    },
                )
            else:
                send(conn, {"type": "error", "error_type": "error", "description": "unexpected response"})
        elif t == "start_session":
            # Client expects one response; the app quits right after.
            send(conn, {"type": "success"})
            print(f"[dummy] start_session cmd={req.get('cmd')} env={req.get('env')}", flush=True)
        elif t == "cancel_session":
            # The client sends this on a fresh connection after an error;
            # its callback ignores the response body (only success/error/
            # auth_message parse cleanly).
            send(conn, {"type": "success"})
            print("[dummy] cancel_session", flush=True)
        else:
            print(f"[dummy] unhandled request: {t}", flush=True)
            send(conn, {"type": "error", "error_type": "error", "description": f"unhandled {t}"})
        conn.close()


if __name__ == "__main__":
    main()
