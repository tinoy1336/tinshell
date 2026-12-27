//! BlueZ Agent1 object and system-bus link.

use std::sync::mpsc::{Sender, channel};
use std::time::Duration;

use tinshell_services::dbus::{
    DbusValue, HEADER_DESTINATION, HEADER_INTERFACE, HEADER_MEMBER, HEADER_PATH, HEADER_SENDER,
    Message, SessionBus, TYPE_METHOD_CALL,
};

use super::bluetooth::{BLUEZ, BLUEZ_ROOT};

pub const AGENT_PATH: &str = "/org/bluez/ags_agent";
pub const AGENT_MANAGER: &str = "org.bluez.AgentManager1";
pub const AGENT_CAPABILITY: &str = "NoInputNoOutput";

pub const AGENT_XML: &str = r#"<node>
  <interface name="org.bluez.Agent1">
    <method name="Release"/>
    <method name="Cancel"/>
    <method name="RequestPinCode"><arg type="o" direction="in" name="device"/><arg type="s" direction="out"/></method>
    <method name="DisplayPinCode"><arg type="o" direction="in" name="device"/><arg type="s" direction="in" name="pincode"/></method>
    <method name="RequestPasskey"><arg type="o" direction="in" name="device"/><arg type="u" direction="out"/></method>
    <method name="DisplayPasskey"><arg type="o" direction="in" name="device"/><arg type="u" direction="in" name="passkey"/><arg type="q" direction="in" name="entered"/></method>
    <method name="RequestConfirmation"><arg type="o" direction="in" name="device"/><arg type="u" direction="in" name="passkey"/></method>
    <method name="RequestAuthorization"><arg type="o" direction="in" name="device"/></method>
    <method name="AuthorizeService"><arg type="o" direction="in" name="device"/><arg type="s" direction="in" name="uuid"/></method>
  </interface>
</node>"#;
/// One incoming BlueZ agent method call.
#[derive(Debug, Clone, PartialEq)]
pub struct AgentCall {
    pub member: String,
    pub values: Vec<DbusValue>,
}

/// Transport behind the BlueZ Agent1 object.
pub trait AgentLink: Send {
    fn call(
        &mut self,
        member: &str,
        signature: &str,
        values: &[DbusValue],
    ) -> Result<Vec<DbusValue>, String>;
    fn read_call(&mut self, timeout: Duration) -> Result<Option<AgentCall>, String>;
    fn reply(
        &mut self,
        call: &AgentCall,
        signature: &str,
        values: &[DbusValue],
    ) -> Result<(), String>;
}

/// Reply for one Agent1 method under the NoInputNoOutput capability.
pub fn agent_reply(member: &str) -> Result<(&'static str, Vec<DbusValue>), String> {
    match member {
        "RequestPinCode" => Ok(("s", vec![DbusValue::String("0000".to_string())])),
        "RequestPasskey" => Ok(("u", vec![DbusValue::UInt32(0)])),
        "Release"
        | "Cancel"
        | "DisplayPinCode"
        | "DisplayPasskey"
        | "RequestConfirmation"
        | "RequestAuthorization"
        | "AuthorizeService" => Ok(("", Vec::new())),
        other => Err(format!("unknown agent method {other}")),
    }
}

struct AgentCallEnvelope {
    reply_serial: u32,
    sender: String,
}

/// System-bus link variant retaining call metadata for method returns.
pub struct SystemAgentBus {
    bus: SessionBus,
    pending: Option<AgentCallEnvelope>,
}

impl SystemAgentBus {
    pub fn connect() -> Result<Self, String> {
        let bus = SessionBus::connect_system().map_err(|error| error.to_string())?;
        Ok(Self { bus, pending: None })
    }
}

impl AgentLink for SystemAgentBus {
    fn call(
        &mut self,
        member: &str,
        signature: &str,
        values: &[DbusValue],
    ) -> Result<Vec<DbusValue>, String> {
        let serial = self.bus.allocate_serial();
        let message = Message::method_call(
            serial,
            BLUEZ,
            BLUEZ_ROOT,
            AGENT_MANAGER,
            member,
            signature,
            values,
        )
        .map_err(|error| error.to_string())?;
        self.bus.set_read_timeout(Duration::from_millis(500));
        let reply = self.bus.call(&message).map_err(|error| error.to_string())?;
        reply.body_values().map_err(|error| error.to_string())
    }

    fn read_call(&mut self, timeout: Duration) -> Result<Option<AgentCall>, String> {
        self.bus.set_read_timeout(timeout);
        let Some(message) = self.bus.read_message().map_err(|error| error.to_string())? else {
            return Ok(None);
        };
        if message.msg_type != TYPE_METHOD_CALL {
            return Ok(None);
        }
        let path = message.header_string(HEADER_PATH).unwrap_or("");
        let interface = message.header_string(HEADER_INTERFACE).unwrap_or("");
        if path != AGENT_PATH || interface != "org.bluez.Agent1" {
            return Ok(None);
        }
        let member = message
            .header_string(HEADER_MEMBER)
            .unwrap_or("")
            .to_string();
        let values = message.body_values().map_err(|error| error.to_string())?;
        let sender = message
            .header_string(HEADER_SENDER)
            .unwrap_or("")
            .to_string();
        self.pending = Some(AgentCallEnvelope {
            reply_serial: message.serial,
            sender,
        });
        Ok(Some(AgentCall { member, values }))
    }

    fn reply(
        &mut self,
        call: &AgentCall,
        signature: &str,
        values: &[DbusValue],
    ) -> Result<(), String> {
        let Some(envelope) = self.pending.take() else {
            return Ok(());
        };
        let _ = call;
        let serial = self.bus.allocate_serial();
        let mut message = Message::method_return(serial, envelope.reply_serial, signature, values)
            .map_err(|error| error.to_string())?;
        if !envelope.sender.is_empty() {
            message = message.set_header(
                HEADER_DESTINATION,
                DbusValue::String(envelope.sender.clone()),
            );
        }
        self.bus
            .write_message(&message)
            .map_err(|error| error.to_string())
    }
}

enum AgentCommand {
    Register,
    Unregister,
    Shutdown,
}

/// Background worker serving BlueZ AgentManager registration and callbacks.
pub struct BlueZAgent {
    sender: Sender<AgentCommand>,
    join: Option<std::thread::JoinHandle<()>>,
}

impl BlueZAgent {
    pub fn spawn(link: Box<dyn AgentLink>) -> Self {
        Self::spawn_lazy(move || Ok(link))
    }

    pub fn spawn_system() -> Self {
        Self::spawn_lazy(|| {
            SystemAgentBus::connect().map(|bus| Box::new(bus) as Box<dyn AgentLink>)
        })
    }

    fn spawn_lazy(
        build: impl FnOnce() -> Result<Box<dyn AgentLink>, String> + Send + 'static,
    ) -> Self {
        let (sender, receiver) = channel();
        let join = std::thread::Builder::new()
            .name("tinshell-bluez-agent".to_string())
            .spawn(move || {
                let mut builder = Some(build);
                let mut link: Option<Box<dyn AgentLink>> = None;
                loop {
                    // Without a bus link no callbacks can arrive, so block on
                    // commands instead of waking every 25 ms to poll nothing.
                    let command = if link.is_some() {
                        match receiver.try_recv() {
                            Ok(command) => Some(command),
                            Err(std::sync::mpsc::TryRecvError::Empty) => None,
                            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                                Some(AgentCommand::Shutdown)
                            }
                        }
                    } else {
                        match receiver.recv() {
                            Ok(command) => Some(command),
                            Err(_) => Some(AgentCommand::Shutdown),
                        }
                    };
                    match command {
                        Some(AgentCommand::Register) => {
                            if link.is_none()
                                && let Some(build) = builder.take()
                            {
                                link = build().ok();
                            }
                            if let Some(link) = link.as_mut() {
                                let _ = link.call(
                                    "RegisterAgent",
                                    "os",
                                    &[
                                        DbusValue::ObjectPath(AGENT_PATH.to_string()),
                                        DbusValue::String(AGENT_CAPABILITY.to_string()),
                                    ],
                                );
                                let _ = link.call(
                                    "RequestDefaultAgent",
                                    "o",
                                    &[DbusValue::ObjectPath(AGENT_PATH.to_string())],
                                );
                            }
                        }
                        Some(AgentCommand::Unregister) => {
                            if let Some(link) = link.as_mut() {
                                let _ = link.call(
                                    "UnregisterAgent",
                                    "o",
                                    &[DbusValue::ObjectPath(AGENT_PATH.to_string())],
                                );
                            }
                        }
                        Some(AgentCommand::Shutdown) => break,
                        None => {}
                    }
                    if let Some(link) = link.as_mut() {
                        match link.read_call(Duration::from_millis(100)) {
                            Ok(Some(call)) => {
                                if let Ok((signature, values)) = agent_reply(&call.member) {
                                    let _ = link.reply(&call, signature, &values);
                                }
                            }
                            Ok(None) => {}
                            Err(_) => std::thread::sleep(Duration::from_millis(50)),
                        }
                    }
                }
            })
            .ok();
        Self { sender, join }
    }

    pub fn register(&self) {
        let _ = self.sender.send(AgentCommand::Register);
    }

    pub fn unregister(&self) {
        let _ = self.sender.send(AgentCommand::Unregister);
    }
}

impl Drop for BlueZAgent {
    fn drop(&mut self) {
        let _ = self.sender.send(AgentCommand::Shutdown);
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
    }
}
