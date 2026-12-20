//! Command, framing and routing protocol for tinshell v2.
//!
//! Every request and reply is one length-prefixed JSON frame on a Unix socket.
//! Requests carry a
//! version, a correlation id and a call; replies carry the same id and one of
//! text, JSON or a structured error.
//!
//! Exit-code rules for CLI clients:
//! - `Reply::Text` and `Reply::Json` exit 0. A JSON envelope keeps exit 0
//!   even when its `ok` field is false.
//! - `Reply::Error` prints `error: <message>` and exits 1.
//! - Router misses: no live instance with `--no-start` exits 2; an unknown app
//!   with no route-map entry exits 1 without spawning; cold-start failure,
//!   transport failure and usage errors exit 1.
//!
//! The applets backend shares the framing and carries typed request and reply
//! frames in [`applets`].

pub mod applets;
pub mod client;
pub mod frame;
pub mod protocol;
pub mod router;

#[cfg(test)]
mod test_support;

pub use client::{
    ClientError, DEBUG_FRAMES_MAX_SECONDS, DEBUG_FRAMES_TIMEOUT, PROMPTD_INTERACTIVE_COMMANDS,
    REQUEST_TIMEOUT, RequestTimeouts, SOCKET_TIMEOUT, exchange, is_debug_frames_request,
    is_promptd_interactive_request, send_call, send_request, send_request_with_bounds,
    send_request_with_timeout, timeout_for_request, timeout_for_request_with,
};
pub use frame::{MAX_FRAME_BYTES, PROTOCOL_VERSION, read_frame, write_frame};
pub use protocol::{
    Call, ErrorKind, Reply, Request, Response, exit_code_for_reply, validate_namespace,
};
pub use router::{
    RouteError, RouteMap, RouteMapError, RouteOutcome, RouterIo, TransportError, route,
};
