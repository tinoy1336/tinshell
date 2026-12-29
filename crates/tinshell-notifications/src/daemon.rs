//! `org.freedesktop.Notifications` interface mapping and transport loop.

use std::time::Duration;

use tinshell_services::NotificationAction;
use tinshell_services::dbus::{
    DbusError, DbusValue, HEADER_DESTINATION, HEADER_INTERFACE, HEADER_MEMBER, HEADER_PATH,
    HEADER_SENDER, IncomingCall, Message, NameOwner, SessionBus, TYPE_METHOD_CALL,
};

use crate::app::NotificationsApp;
use crate::notifd::{DaemonSignal, HintValue, NotificationInput};

pub const NOTIFICATIONS_BUS: &str = "org.freedesktop.Notifications";
pub const NOTIFICATIONS_PATH: &str = "/org/freedesktop/Notifications";
pub const NOTIFICATIONS_INTERFACE: &str = "org.freedesktop.Notifications";
pub const SERVER_NAME: &str = "AstalNotifd";
pub const SERVER_VENDOR: &str = "Astal";
pub const SERVER_VERSION: &str = "0.1";
pub const SERVER_SPEC_VERSION: &str = "1.2";

pub const CAPABILITIES: [&str; 9] = [
    "action-icons",
    "actions",
    "body",
    "body-hyperlinks",
    "body-images",
    "body-markup",
    "icon-static",
    "persistence",
    "sound",
];

/// Method failure mapped to a D-Bus error reply.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DaemonFailure {
    pub error_name: String,
    pub message: String,
}

impl DaemonFailure {
    pub fn unknown_method(member: &str) -> Self {
        Self {
            error_name: "org.freedesktop.DBus.Error.UnknownMethod".into(),
            message: format!("unknown method: {member}"),
        }
    }

    pub fn unknown_interface(interface: &str) -> Self {
        Self {
            error_name: "org.freedesktop.DBus.Error.UnknownInterface".into(),
            message: format!("unknown interface: {interface}"),
        }
    }

    pub fn unknown_object(path: &str) -> Self {
        Self {
            error_name: "org.freedesktop.DBus.Error.UnknownObject".into(),
            message: format!("unknown object: {path}"),
        }
    }

    pub fn invalid_args(message: impl Into<String>) -> Self {
        Self {
            error_name: "org.freedesktop.DBus.Error.InvalidArgs".into(),
            message: message.into(),
        }
    }
}

/// Transport used by the daemon loop. Production uses [`SessionBus`]; tests
/// use an in-memory fake.
pub trait BusTransport {
    fn acquire_name(&mut self, bus_name: &str) -> Result<NameOwner, DbusError>;
    fn next_call(&mut self, timeout: Duration) -> Result<Option<IncomingCall>, DbusError>;
    fn reply(
        &mut self,
        call: &IncomingCall,
        signature: &str,
        values: &[DbusValue],
    ) -> Result<(), DbusError>;
    fn reply_error(
        &mut self,
        call: &IncomingCall,
        error_name: &str,
        message: &str,
    ) -> Result<(), DbusError>;
    fn signal(
        &mut self,
        interface: &str,
        member: &str,
        signature: &str,
        values: &[DbusValue],
    ) -> Result<(), DbusError>;
}

/// Incoming call decoded from one message.
pub fn incoming_call(message: &Message) -> Option<IncomingCall> {
    if message.msg_type != TYPE_METHOD_CALL {
        return None;
    }
    let values = message.body_values().ok()?;
    Some(IncomingCall {
        serial: message.serial,
        sender: message.header_string(HEADER_SENDER).map(str::to_string),
        path: message
            .header_string(HEADER_PATH)
            .unwrap_or(NOTIFICATIONS_PATH)
            .to_string(),
        interface: message
            .header_string(HEADER_INTERFACE)
            .unwrap_or("")
            .to_string(),
        member: message.header_string(HEADER_MEMBER)?.to_string(),
        signature: message.body_signature.clone(),
        values,
    })
}

/// Server information tuple.
pub fn server_information() -> (&'static str, &'static str, &'static str, &'static str) {
    (
        SERVER_NAME,
        SERVER_VENDOR,
        SERVER_VERSION,
        SERVER_SPEC_VERSION,
    )
}

/// Map one D-Bus method call onto the app state.
pub fn dispatch_call(
    app: &mut NotificationsApp,
    call: &IncomingCall,
    now_ms: i64,
) -> Result<(String, Vec<DbusValue>), DaemonFailure> {
    if !call.path.is_empty() && call.path != NOTIFICATIONS_PATH {
        return Err(DaemonFailure::unknown_object(&call.path));
    }
    if !call.interface.is_empty() && call.interface != NOTIFICATIONS_INTERFACE {
        return Err(DaemonFailure::unknown_interface(&call.interface));
    }
    match call.member.as_str() {
        "GetCapabilities" => {
            if !call.values.is_empty() {
                return Err(DaemonFailure::invalid_args(
                    "GetCapabilities takes no arguments",
                ));
            }
            let capabilities = CAPABILITIES
                .iter()
                .map(|cap| DbusValue::String((*cap).to_string()))
                .collect();
            Ok(("as".into(), vec![DbusValue::Array(capabilities)]))
        }
        "GetServerInformation" => {
            if !call.values.is_empty() {
                return Err(DaemonFailure::invalid_args(
                    "GetServerInformation takes no arguments",
                ));
            }
            let (name, vendor, version, spec) = server_information();
            Ok((
                "ssss".into(),
                vec![
                    DbusValue::String(name.into()),
                    DbusValue::String(vendor.into()),
                    DbusValue::String(version.into()),
                    DbusValue::String(spec.into()),
                ],
            ))
        }
        "Notify" => {
            let input = parse_notify(&call.values, call.sender.clone())?;
            let accepted = app.accept_notification(input, now_ms);
            Ok(("u".into(), vec![DbusValue::UInt32(accepted.id)]))
        }
        "CloseNotification" => {
            let id = match call.values.as_slice() {
                [DbusValue::UInt32(id)] => *id,
                _ => {
                    return Err(DaemonFailure::invalid_args(
                        "CloseNotification expects one uint32 id",
                    ));
                }
            };
            app.close_notification(id);
            Ok(("".into(), Vec::new()))
        }
        "GetNotifications" => {
            if !call.values.is_empty() {
                return Err(DaemonFailure::invalid_args(
                    "GetNotifications takes no arguments",
                ));
            }
            let records: Vec<DbusValue> = app
                .store
                .live_entries()
                .into_iter()
                .map(notification_record)
                .collect();
            Ok(("aa{sv}".into(), vec![DbusValue::Array(records)]))
        }
        other => Err(DaemonFailure::unknown_method(other)),
    }
}

fn parse_notify(
    values: &[DbusValue],
    sender: Option<String>,
) -> Result<NotificationInput, DaemonFailure> {
    let [
        DbusValue::String(app_name),
        DbusValue::UInt32(replaces_id),
        DbusValue::String(app_icon),
        DbusValue::String(summary),
        DbusValue::String(body),
        DbusValue::Array(actions),
        DbusValue::Dict(hints),
        DbusValue::Int32(expire_timeout),
    ] = values
    else {
        return Err(DaemonFailure::invalid_args(
            "Notify expects (susssasa{sv}i)",
        ));
    };
    let mut action_list = Vec::new();
    for pair in actions.chunks(2) {
        let id = match pair.first() {
            Some(DbusValue::String(id)) => id.clone(),
            _ => {
                return Err(DaemonFailure::invalid_args(
                    "Notify actions must be an even string array",
                ));
            }
        };
        let label = match pair.get(1) {
            Some(DbusValue::String(label)) => label.clone(),
            _ => id.clone(),
        };
        action_list.push(NotificationAction { id, label });
    }
    let mut hint_map = std::collections::BTreeMap::new();
    for (key, value) in hints {
        let DbusValue::String(key) = key else {
            return Err(DaemonFailure::invalid_args(
                "Notify hint keys must be strings",
            ));
        };
        let DbusValue::Variant(_, inner) = value else {
            return Err(DaemonFailure::invalid_args(
                "Notify hint values must be variants",
            ));
        };
        if let Some(hint) = hint_from_value(inner) {
            hint_map.insert(key.clone(), hint);
        }
    }
    Ok(NotificationInput {
        app_name: app_name.clone(),
        replaces_id: *replaces_id,
        app_icon: app_icon.clone(),
        summary: summary.clone(),
        body: body.clone(),
        actions: action_list,
        hints: hint_map,
        expire_timeout: *expire_timeout,
        sender,
    })
}

fn hint_from_value(value: &DbusValue) -> Option<HintValue> {
    match value {
        DbusValue::Byte(byte) => Some(HintValue::Byte(*byte)),
        DbusValue::Bool(flag) => Some(HintValue::Bool(*flag)),
        DbusValue::Int16(number) => Some(HintValue::Int(i64::from(*number))),
        DbusValue::UInt16(number) => Some(HintValue::Int(i64::from(*number))),
        DbusValue::Int32(number) => Some(HintValue::Int(i64::from(*number))),
        DbusValue::UInt32(number) => Some(HintValue::UInt(u64::from(*number))),
        DbusValue::Int64(number) => Some(HintValue::Int(*number)),
        DbusValue::UInt64(number) => Some(HintValue::UInt(*number)),
        DbusValue::Double(number) => Some(HintValue::Double(*number)),
        DbusValue::String(text) => Some(HintValue::String(text.clone())),
        DbusValue::Array(items) => {
            let bytes: Option<Vec<u8>> = items
                .iter()
                .map(|item| match item {
                    DbusValue::Byte(byte) => Some(*byte),
                    _ => None,
                })
                .collect();
            bytes.map(HintValue::Bytes)
        }
        _ => None,
    }
}

fn notification_record(entry: &crate::notifd::NotificationEntry) -> DbusValue {
    let field = |key: &str, signature: &str, value: DbusValue| {
        (
            DbusValue::String(key.to_string()),
            DbusValue::Variant(signature.to_string(), Box::new(value)),
        )
    };
    DbusValue::Dict(vec![
        field("id", "u", DbusValue::UInt32(entry.id)),
        field("app-name", "s", DbusValue::String(entry.app_name.clone())),
        field("app-icon", "s", DbusValue::String(entry.app_icon.clone())),
        field("summary", "s", DbusValue::String(entry.summary.clone())),
        field("body", "s", DbusValue::String(entry.body.clone())),
        field("urgency", "y", DbusValue::Byte(entry.urgency.hint_byte())),
        field("time", "x", DbusValue::Int64(entry.time)),
    ])
}

pub(crate) fn emit_signals<B: BusTransport>(
    transport: &mut B,
    app: &mut NotificationsApp,
) -> Result<(), DbusError> {
    for signal in app.store.take_signals() {
        match signal {
            DaemonSignal::ActionInvoked { id, action_key } => transport.signal(
                NOTIFICATIONS_INTERFACE,
                "ActionInvoked",
                "us",
                &[DbusValue::UInt32(id), DbusValue::String(action_key)],
            )?,
            DaemonSignal::NotificationClosed { id, reason } => transport.signal(
                NOTIFICATIONS_INTERFACE,
                "NotificationClosed",
                "uu",
                &[DbusValue::UInt32(id), DbusValue::UInt32(reason.code())],
            )?,
        }
    }
    Ok(())
}

pub(crate) fn handle_call<B: BusTransport>(
    transport: &mut B,
    app: &mut NotificationsApp,
    call: &IncomingCall,
    now_ms: i64,
) -> Result<(), DbusError> {
    match dispatch_call(app, call, now_ms) {
        Ok((signature, values)) => transport.reply(call, &signature, &values)?,
        Err(failure) => transport.reply_error(call, &failure.error_name, &failure.message)?,
    }
    emit_signals(transport, app)
}

/// Serve one transport until `max_calls` calls are answered. Production uses
/// `None` to serve until the transport fails.
pub fn serve_daemon<B: BusTransport>(
    transport: &mut B,
    bus_name: &str,
    app: &mut NotificationsApp,
    mut now_ms: impl FnMut() -> i64,
    max_calls: Option<usize>,
) -> Result<usize, DbusError> {
    match transport.acquire_name(bus_name)? {
        NameOwner::PrimaryOwner | NameOwner::AlreadyOwner => {}
        NameOwner::InQueue | NameOwner::Exists => {
            return Err(DbusError::NameNotOwned(bus_name.to_string()));
        }
    }
    let mut handled = 0usize;
    loop {
        if max_calls.is_some_and(|limit| handled >= limit) {
            return Ok(handled);
        }
        match transport.next_call(Duration::from_millis(500))? {
            Some(call) => {
                handle_call(transport, app, &call, now_ms())?;
                handled += 1;
            }
            None => {
                if max_calls.is_some() {
                    return Ok(handled);
                }
            }
        }
    }
}

/// Connect the session bus, claim the app's notification name and serve.
pub fn run_session_daemon(app: &mut NotificationsApp) -> Result<(), DbusError> {
    let bus_name = app.daemon_bus_name().to_string();
    let mut session = SessionBus::connect_session()?;
    serve_daemon(
        &mut session,
        &bus_name,
        app,
        tinshell_app::localtime::now_ms,
        None,
    )
    .map(|_| ())
}

impl BusTransport for SessionBus {
    fn acquire_name(&mut self, bus_name: &str) -> Result<NameOwner, DbusError> {
        self.request_name(bus_name)
    }

    fn next_call(&mut self, timeout: Duration) -> Result<Option<IncomingCall>, DbusError> {
        self.set_read_timeout(timeout);
        loop {
            let Some(message) = self.read_message()? else {
                return Ok(None);
            };
            if message.msg_type != TYPE_METHOD_CALL {
                continue;
            }
            if let Some(call) = incoming_call(&message) {
                return Ok(Some(call));
            }
        }
    }

    fn reply(
        &mut self,
        call: &IncomingCall,
        signature: &str,
        values: &[DbusValue],
    ) -> Result<(), DbusError> {
        let serial = self.allocate_serial();
        let mut message = Message::method_return(serial, call.serial, signature, values)?;
        if let Some(sender) = &call.sender {
            message = message.set_header(HEADER_DESTINATION, DbusValue::String(sender.clone()));
        }
        self.write_message(&message)
    }

    fn reply_error(
        &mut self,
        call: &IncomingCall,
        error_name: &str,
        message: &str,
    ) -> Result<(), DbusError> {
        let serial = self.allocate_serial();
        let mut reply = Message::error_message(serial, call.serial, error_name, message)?;
        if let Some(sender) = &call.sender {
            reply = reply.set_header(HEADER_DESTINATION, DbusValue::String(sender.clone()));
        }
        self.write_message(&reply)
    }

    fn signal(
        &mut self,
        interface: &str,
        member: &str,
        signature: &str,
        values: &[DbusValue],
    ) -> Result<(), DbusError> {
        let serial = self.allocate_serial();
        let message = Message::signal_message(
            serial,
            NOTIFICATIONS_PATH,
            interface,
            member,
            signature,
            values,
        )?;
        self.write_message(&message)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::persistence::MemoryPersistence;
    use tinshell_app::{AppEnv, AppIdentity};
    use tinshell_paths::{MapEnv, Paths};
    use tinshell_services::Urgency;

    fn test_app(name: &str) -> NotificationsApp {
        let dir = std::env::temp_dir().join(format!(
            "tinshell-notifications-daemon-{}-{name}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let env = MapEnv::new()
            .with("HOME", dir.join("home").to_string_lossy())
            .with("XDG_CONFIG_HOME", dir.join("config").to_string_lossy())
            .with("XDG_STATE_HOME", dir.join("state").to_string_lossy())
            .with("XDG_DATA_HOME", dir.join("data").to_string_lossy())
            .with("XDG_CACHE_HOME", dir.join("cache").to_string_lossy())
            .with("XDG_RUNTIME_DIR", dir.join("runtime").to_string_lossy())
            .with("TINSHELL_DEV", "1")
            .with("TINSHELL_VAR_DIR", dir.join("var").to_string_lossy())
            .with("TINSHELL_RUN_DIR", dir.join("run").to_string_lossy())
            .with(
                "TINSHELL_GREETER_DIR",
                dir.join("greeter").to_string_lossy(),
            )
            .with("TINSHELL_SPLASH_DIR", dir.join("splash").to_string_lossy())
            .with(
                "TINSHELL_CRASH_LOG",
                dir.join("crash.log").to_string_lossy(),
            );
        let paths = Paths::resolve(&env).unwrap();
        let app_env = AppEnv {
            identity: AppIdentity::development("notifications", "notifications"),
            paths,
        };
        NotificationsApp::mount_with(app_env, &[], Box::new(MemoryPersistence::default()), 1_000)
            .unwrap()
    }

    #[derive(Default)]
    struct FakeBus {
        acquired: Vec<String>,
        incoming: std::collections::VecDeque<IncomingCall>,
        replies: Vec<(u32, String, Vec<DbusValue>)>,
        errors: Vec<(u32, String, String)>,
        signals: Vec<(String, String, Vec<DbusValue>)>,
    }

    impl BusTransport for FakeBus {
        fn acquire_name(&mut self, bus_name: &str) -> Result<NameOwner, DbusError> {
            self.acquired.push(bus_name.to_string());
            Ok(NameOwner::PrimaryOwner)
        }

        fn next_call(&mut self, _timeout: Duration) -> Result<Option<IncomingCall>, DbusError> {
            Ok(self.incoming.pop_front())
        }

        fn reply(
            &mut self,
            call: &IncomingCall,
            signature: &str,
            values: &[DbusValue],
        ) -> Result<(), DbusError> {
            self.replies
                .push((call.serial, signature.to_string(), values.to_vec()));
            Ok(())
        }

        fn reply_error(
            &mut self,
            call: &IncomingCall,
            error_name: &str,
            message: &str,
        ) -> Result<(), DbusError> {
            self.errors
                .push((call.serial, error_name.to_string(), message.to_string()));
            Ok(())
        }

        fn signal(
            &mut self,
            _interface: &str,
            member: &str,
            _signature: &str,
            values: &[DbusValue],
        ) -> Result<(), DbusError> {
            self.signals
                .push((member.to_string(), String::new(), values.to_vec()));
            Ok(())
        }
    }

    fn call(serial: u32, member: &str, values: Vec<DbusValue>) -> IncomingCall {
        IncomingCall {
            serial,
            sender: Some(":1.5".into()),
            path: NOTIFICATIONS_PATH.into(),
            interface: NOTIFICATIONS_INTERFACE.into(),
            member: member.into(),
            signature: String::new(),
            values,
        }
    }

    fn notify_values() -> Vec<DbusValue> {
        vec![
            DbusValue::String("Chat".into()),
            DbusValue::UInt32(0),
            DbusValue::String("chat-icon".into()),
            DbusValue::String("Hello".into()),
            DbusValue::String("Body <b>bold</b>".into()),
            DbusValue::Array(vec![
                DbusValue::String("open".into()),
                DbusValue::String("Open".into()),
                DbusValue::String("default".into()),
                DbusValue::String("Default".into()),
            ]),
            DbusValue::Dict(vec![
                (
                    DbusValue::String("urgency".into()),
                    DbusValue::Variant("y".into(), Box::new(DbusValue::Byte(2))),
                ),
                (
                    DbusValue::String("resident".into()),
                    DbusValue::Variant("b".into(), Box::new(DbusValue::Bool(true))),
                ),
                (
                    DbusValue::String("image-path".into()),
                    DbusValue::Variant(
                        "s".into(),
                        Box::new(DbusValue::String("/tmp/x.png".into())),
                    ),
                ),
            ]),
            DbusValue::Int32(-1),
        ]
    }

    #[test]
    fn capabilities_and_server_information_match_the_old_daemon() {
        let mut app = test_app("caps");
        let mut bus = FakeBus::default();
        bus.incoming.push_back(call(1, "GetCapabilities", vec![]));
        bus.incoming
            .push_back(call(2, "GetServerInformation", vec![]));
        let served =
            serve_daemon(&mut bus, NOTIFICATIONS_BUS, &mut app, || 1_000, Some(2)).unwrap();
        assert_eq!(served, 2);
        assert_eq!(bus.acquired, vec![NOTIFICATIONS_BUS.to_string()]);
        assert_eq!(
            bus.replies[0],
            (
                1,
                "as".into(),
                vec![DbusValue::Array(
                    CAPABILITIES
                        .iter()
                        .map(|cap| DbusValue::String((*cap).into()))
                        .collect()
                )]
            )
        );
        assert_eq!(
            bus.replies[1].2,
            vec![
                DbusValue::String("AstalNotifd".into()),
                DbusValue::String("Astal".into()),
                DbusValue::String("0.1".into()),
                DbusValue::String("1.2".into()),
            ]
        );
    }

    #[test]
    fn notify_maps_arguments_hints_and_persists() {
        let mut app = test_app("notify");
        let mut bus = FakeBus::default();
        bus.incoming.push_back(call(10, "Notify", notify_values()));
        serve_daemon(&mut bus, NOTIFICATIONS_BUS, &mut app, || 2_000, Some(1)).unwrap();
        assert_eq!(bus.replies[0], (10, "u".into(), vec![DbusValue::UInt32(1)]));
        let entry = app.store.live_entry(1).unwrap();
        assert_eq!(entry.app_name, "Chat");
        assert_eq!(entry.app_icon, "chat-icon");
        assert_eq!(entry.summary, "Hello");
        assert_eq!(entry.body, "Body <b>bold</b>");
        assert_eq!(entry.urgency, Urgency::Critical);
        assert!(entry.resident);
        assert_eq!(entry.image.as_deref(), Some("/tmp/x.png"));
        assert_eq!(entry.actions.len(), 2);
        assert_eq!(entry.actions[0].id, "open");
        assert_eq!(entry.sender.as_deref(), Some(":1.5"));
        assert_eq!(app.store.popup_ids(), &[1]);
        // Client timeout is ignored; critical stays sticky.
        assert_eq!(app.store.expiry_deadline(1), None);
        let persisted = app.persistence.load();
        assert_eq!(persisted.len(), 1);
        assert_eq!(persisted[0].id, 1);
    }

    #[test]
    fn close_notification_emits_closed_signal_and_keeps_history() {
        let mut app = test_app("close");
        let mut bus = FakeBus::default();
        bus.incoming.push_back(call(1, "Notify", notify_values()));
        bus.incoming
            .push_back(call(2, "CloseNotification", vec![DbusValue::UInt32(1)]));
        serve_daemon(&mut bus, NOTIFICATIONS_BUS, &mut app, || 2_000, Some(2)).unwrap();
        assert_eq!(bus.replies[1], (2, String::new(), vec![]));
        assert_eq!(bus.signals[0].0, "NotificationClosed");
        assert_eq!(
            bus.signals[0].2,
            vec![DbusValue::UInt32(1), DbusValue::UInt32(3)]
        );
        assert!(app.store.live_entry(1).is_none());
        assert_eq!(app.store.history().len(), 1);
        assert!(app.persistence.load().is_empty());
    }

    #[test]
    fn action_invocation_emits_action_invoked_signal() {
        let mut app = test_app("invoke");
        let mut bus = FakeBus::default();
        bus.incoming.push_back(call(1, "Notify", notify_values()));
        serve_daemon(&mut bus, NOTIFICATIONS_BUS, &mut app, || 2_000, Some(1)).unwrap();
        let outcome = app.invoke(1, Some("open"));
        assert_eq!(outcome, crate::notifd::InvokeOutcome::Signalled);
        let mut second = FakeBus::default();
        let mut app2 = test_app("invoke-signal");
        second
            .incoming
            .push_back(call(1, "Notify", notify_values()));
        serve_daemon(&mut second, NOTIFICATIONS_BUS, &mut app2, || 2_000, Some(1)).unwrap();
        app2.invoke(1, Some("open"));
        // The signal queue is drained by the next transport call.
        let mut bus2 = FakeBus::default();
        bus2.incoming
            .push_back(call(9, "CloseNotification", vec![DbusValue::UInt32(99)]));
        serve_daemon(&mut bus2, NOTIFICATIONS_BUS, &mut app2, || 2_000, Some(1)).unwrap();
        assert!(bus2.signals.iter().any(|(member, _, values)| {
            member == "ActionInvoked"
                && values == &vec![DbusValue::UInt32(1), DbusValue::String("open".into())]
        }));
    }

    #[test]
    fn unknown_methods_objects_and_bad_args_return_dbus_errors() {
        let mut app = test_app("errors");
        let mut bus = FakeBus::default();
        bus.incoming.push_back(call(1, "Bogus", vec![]));
        let mut wrong_path = call(2, "GetCapabilities", vec![]);
        wrong_path.path = "/wrong".into();
        bus.incoming.push_back(wrong_path);
        let mut wrong_iface = call(3, "GetCapabilities", vec![]);
        wrong_iface.interface = "org.example.Other".into();
        bus.incoming.push_back(wrong_iface);
        bus.incoming.push_back(call(
            4,
            "CloseNotification",
            vec![DbusValue::String("x".into())],
        ));
        serve_daemon(&mut bus, NOTIFICATIONS_BUS, &mut app, || 1_000, Some(4)).unwrap();
        assert_eq!(bus.errors[0].1, "org.freedesktop.DBus.Error.UnknownMethod");
        assert_eq!(bus.errors[1].1, "org.freedesktop.DBus.Error.UnknownObject");
        assert_eq!(
            bus.errors[2].1,
            "org.freedesktop.DBus.Error.UnknownInterface"
        );
        assert_eq!(bus.errors[3].1, "org.freedesktop.DBus.Error.InvalidArgs");
    }

    #[test]
    fn name_in_queue_is_reported_as_not_owned() {
        struct BusyBus;
        impl BusTransport for BusyBus {
            fn acquire_name(&mut self, _name: &str) -> Result<NameOwner, DbusError> {
                Ok(NameOwner::InQueue)
            }
            fn next_call(&mut self, _: Duration) -> Result<Option<IncomingCall>, DbusError> {
                Ok(None)
            }
            fn reply(
                &mut self,
                _: &IncomingCall,
                _: &str,
                _: &[DbusValue],
            ) -> Result<(), DbusError> {
                Ok(())
            }
            fn reply_error(&mut self, _: &IncomingCall, _: &str, _: &str) -> Result<(), DbusError> {
                Ok(())
            }
            fn signal(
                &mut self,
                _: &str,
                _: &str,
                _: &str,
                _: &[DbusValue],
            ) -> Result<(), DbusError> {
                Ok(())
            }
        }
        let mut app = test_app("busy");
        let error =
            serve_daemon(&mut BusyBus, NOTIFICATIONS_BUS, &mut app, || 1_000, Some(1)).unwrap_err();
        assert!(matches!(error, DbusError::NameNotOwned(_)));
    }

    #[test]
    fn idle_poll_emits_signals_for_state_changes_outside_dbus_calls() {
        let mut app = test_app("idle-signals");
        let accepted = app.accept_notification(
            crate::notifd::NotificationInput::new("chat", "one", "body"),
            1_000,
        );
        app.dismiss(accepted.id);
        let mut bus = FakeBus::default();
        assert!(!app.poll_daemon_with(&mut bus, 0).unwrap());
        assert!(bus.signals.iter().any(|(member, _, values)| {
            member == "NotificationClosed"
                && values == &vec![DbusValue::UInt32(accepted.id), DbusValue::UInt32(2)]
        }));
        assert!(!app.poll_daemon_with(&mut bus, 0).unwrap());
        assert_eq!(bus.signals.len(), 1);
    }

    #[test]
    fn zero_timeout_poll_drains_queued_method_calls() {
        let mut app = test_app("drain");
        let mut bus = FakeBus::default();
        bus.incoming.push_back(call(1, "GetCapabilities", vec![]));
        bus.incoming
            .push_back(call(2, "GetServerInformation", vec![]));
        assert!(app.poll_daemon_with(&mut bus, 0).unwrap());
        assert_eq!(bus.replies.len(), 2);
        assert_eq!(bus.replies[0].0, 1);
        assert_eq!(bus.replies[1].0, 2);
        assert!(!app.poll_daemon_with(&mut bus, 0).unwrap());
    }

    #[test]
    fn notify_round_trips_through_wire_message_into_incoming_call() {
        let message = Message::method_call(
            4,
            NOTIFICATIONS_BUS,
            NOTIFICATIONS_PATH,
            NOTIFICATIONS_INTERFACE,
            "Notify",
            "susssasa{sv}i",
            &notify_values(),
        )
        .unwrap();
        let decoded = Message::decode(&message.encode().unwrap()).unwrap();
        let call = incoming_call(&decoded).unwrap();
        let mut app = test_app("wire");
        let (signature, values) = dispatch_call(&mut app, &call, 3_000).unwrap();
        assert_eq!(signature, "u");
        assert_eq!(values, vec![DbusValue::UInt32(1)]);
    }
}
