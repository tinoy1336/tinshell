//! Minimal D-Bus client and agent method transport.

pub mod bus;
pub mod wire;

pub use bus::{
    BusConnection, BusError, IncomingCall, MethodInvocation, parse_bus_address, system_bus_address,
};
pub use wire::{
    MSG_ERROR, MSG_METHOD_CALL, MSG_METHOD_RETURN, Message, Value, WireError, decode_message,
    parse_signature,
};
