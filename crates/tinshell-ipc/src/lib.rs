//! Command, framing and routing protocol for tinshell v2.
//! Requests and replies are length-prefixed JSON frames on a Unix socket; CLI
//! exits are 0 for text/JSON, 1 for errors or router misses, 2 for --no-start.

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
