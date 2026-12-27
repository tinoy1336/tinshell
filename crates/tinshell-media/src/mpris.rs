//! MPRIS identity, property mapping, method handling and bus server.

use std::time::Duration;

use tinshell_services::dbus::{
    DbusError, DbusValue, HEADER_INTERFACE, HEADER_MEMBER, HEADER_PATH, HEADER_SENDER, Message,
    NameOwner, SessionBus, TYPE_METHOD_CALL,
};

use crate::types::{MediaStatus, PlaylistEntry};

/// Object path exported by the MPRIS server.
pub const MPRIS_OBJECT_PATH: &str = "/org/mpris/MediaPlayer2";
/// Root MPRIS interface.
pub const MPRIS_ROOT_INTERFACE: &str = "org.mpris.MediaPlayer2";
/// Player MPRIS interface.
pub const MPRIS_PLAYER_INTERFACE: &str = "org.mpris.MediaPlayer2.Player";
/// Properties interface.
pub const PROPERTIES_INTERFACE: &str = "org.freedesktop.DBus.Properties";
/// Root interface name.
pub const MPRIS_IDENTITY: &str = "player";
/// Minimum playback rate reported to MPRIS.
pub const MPRIS_MINIMUM_RATE: f64 = 0.5;
/// Maximum playback rate reported to MPRIS.
pub const MPRIS_MAXIMUM_RATE: f64 = 2.0;
/// Service description XML.
pub const MPRIS_XML: &str = r#"<node>
  <interface name="org.mpris.MediaPlayer2">
    <method name="Raise"/>
    <method name="Quit"/>
    <property name="CanQuit" type="b" access="read"/>
    <property name="CanRaise" type="b" access="read"/>
    <property name="Identity" type="s" access="read"/>
    <property name="DesktopEntry" type="s" access="read"/>
    <property name="SupportedUriSchemes" type="as" access="read"/>
    <property name="SupportedMimeTypes" type="as" access="read"/>
    <property name="HasTrackList" type="b" access="read"/>
  </interface>
  <interface name="org.mpris.MediaPlayer2.Player">
    <method name="Next"/>
    <method name="Previous"/>
    <method name="Pause"/>
    <method name="PlayPause"/>
    <method name="Stop"/>
    <method name="Play"/>
    <method name="Seek">
      <arg type="x" direction="in" name="Offset"/>
    </method>
    <method name="SetPosition">
      <arg type="o" direction="in" name="TrackId"/>
      <arg type="x" direction="in" name="Position"/>
    </method>
    <method name="OpenUri">
      <arg type="s" direction="in" name="Uri"/>
    </method>
    <property name="PlaybackStatus" type="s" access="read"/>
    <property name="LoopStatus" type="s" access="read"/>
    <property name="Rate" type="d" access="readwrite"/>
    <property name="Shuffle" type="b" access="read"/>
    <property name="Metadata" type="a{sv}" access="read"/>
    <property name="Volume" type="d" access="readwrite"/>
    <property name="Position" type="x" access="read"/>
    <property name="MinimumRate" type="d" access="read"/>
    <property name="MaximumRate" type="d" access="read"/>
    <property name="CanGoNext" type="b" access="read"/>
    <property name="CanGoPrevious" type="b" access="read"/>
    <property name="CanPlay" type="b" access="read"/>
    <property name="CanPause" type="b" access="read"/>
    <property name="CanSeek" type="b" access="read"/>
    <property name="CanControl" type="b" access="read"/>
    <signal name="Seeked">
      <arg type="x" name="Position"/>
    </signal>
  </interface>
</node>"#;

/// MPRIS playback status string for one transport status.
pub fn playback_status(status: &MediaStatus) -> &'static str {
    if status.pause {
        if status.duration.is_none() {
            "Stopped"
        } else {
            "Paused"
        }
    } else {
        "Playing"
    }
}

/// Current playlist index, or None when no entry is marked current.
pub fn current_index(playlist: &[PlaylistEntry]) -> Option<usize> {
    playlist.iter().position(|entry| entry.current)
}

/// MPRIS metadata dictionary for one status.
pub fn metadata(status: &MediaStatus) -> DbusValue {
    let length = (status.duration.unwrap_or(0.0).max(0.0) * 1_000_000.0).round() as i64;
    let artists = if status.artist.is_empty() {
        Vec::new()
    } else {
        vec![DbusValue::String(status.artist.clone())]
    };
    let entries = vec![
        (
            DbusValue::String("mpris:trackid".into()),
            DbusValue::Variant(
                "o".into(),
                Box::new(DbusValue::ObjectPath(format!(
                    "{MPRIS_OBJECT_PATH}/TrackList/NoTrack"
                ))),
            ),
        ),
        (
            DbusValue::String("mpris:length".into()),
            DbusValue::Variant("x".into(), Box::new(DbusValue::Int64(length))),
        ),
        (
            DbusValue::String("xesam:title".into()),
            DbusValue::Variant(
                "s".into(),
                Box::new(DbusValue::String(status.title.clone())),
            ),
        ),
        (
            DbusValue::String("xesam:artist".into()),
            DbusValue::Variant("as".into(), Box::new(DbusValue::Array(artists))),
        ),
        (
            DbusValue::String("xesam:album".into()),
            DbusValue::Variant(
                "s".into(),
                Box::new(DbusValue::String(status.album.clone())),
            ),
        ),
    ];
    DbusValue::Dict(entries)
}

/// One player property as a D-Bus signature and value.
pub fn player_property(status: &MediaStatus, name: &str) -> Option<(&'static str, DbusValue)> {
    let current = current_index(&status.playlist);
    let value = match name {
        "PlaybackStatus" => ("s", DbusValue::String(playback_status(status).into())),
        "LoopStatus" => ("s", DbusValue::String("None".into())),
        "Rate" => ("d", DbusValue::Double(status.speed)),
        "Shuffle" => ("b", DbusValue::Bool(false)),
        "Metadata" => ("a{sv}", metadata(status)),
        "Volume" => ("d", DbusValue::Double(status.volume / 100.0)),
        "Position" => {
            let position = (status.time_pos.unwrap_or(0.0).max(0.0) * 1_000_000.0).round() as i64;
            ("x", DbusValue::Int64(position))
        }
        "MinimumRate" => ("d", DbusValue::Double(MPRIS_MINIMUM_RATE)),
        "MaximumRate" => ("d", DbusValue::Double(MPRIS_MAXIMUM_RATE)),
        "CanGoNext" => {
            let can = !status.playlist.is_empty()
                && current.is_some_and(|index| index + 1 < status.playlist.len());
            ("b", DbusValue::Bool(can))
        }
        "CanGoPrevious" => ("b", DbusValue::Bool(current.is_some_and(|index| index > 0))),
        "CanPlay" | "CanPause" | "CanSeek" | "CanControl" => ("b", DbusValue::Bool(true)),
        _ => return None,
    };
    Some(value)
}

/// One root property as a D-Bus signature and value.
pub fn root_property(name: &str) -> Option<(&'static str, DbusValue)> {
    let value = match name {
        "CanQuit" | "CanRaise" => ("b", DbusValue::Bool(true)),
        "Identity" => ("s", DbusValue::String(MPRIS_IDENTITY.into())),
        "DesktopEntry" => ("s", DbusValue::String(String::new())),
        "SupportedUriSchemes" | "SupportedMimeTypes" => ("as", DbusValue::Array(Vec::new())),
        "HasTrackList" => ("b", DbusValue::Bool(false)),
        _ => return None,
    };
    Some(value)
}

fn property_for(
    interface: &str,
    name: &str,
    status: &MediaStatus,
) -> Option<(&'static str, DbusValue)> {
    if interface == MPRIS_ROOT_INTERFACE {
        root_property(name)
    } else if interface == MPRIS_PLAYER_INTERFACE {
        player_property(status, name)
    } else {
        None
    }
}

/// Command a bus call asks the app to perform.
#[derive(Debug, Clone, PartialEq)]
pub enum MprisCommand {
    Play,
    Pause,
    Toggle,
    Next,
    Previous,
    SeekOffset(i64),
    SetPosition(i64),
    OpenUri(String),
    SetSpeed(f64),
    SetVolume(f64),
    Raise,
    Quit,
}

/// Reply message and optional app command produced for one incoming call.
#[derive(Debug, Clone, PartialEq)]
pub struct MprisReply {
    pub message: Message,
    pub command: Option<MprisCommand>,
    pub seeked_us: Option<i64>,
}

fn error_reply(serial: u32, reply_serial: u32, name: &str, text: &str) -> Message {
    Message::error_message(serial, reply_serial, name, text)
        .unwrap_or_else(|_| Message::new(3, serial))
}

fn empty_reply(serial: u32, reply_serial: u32) -> Message {
    Message::method_return(serial, reply_serial, "", &[])
        .unwrap_or_else(|_| Message::new(2, serial))
}

fn single_reply(serial: u32, reply_serial: u32, signature: &str, value: DbusValue) -> Message {
    Message::method_return(serial, reply_serial, signature, &[value])
        .unwrap_or_else(|_| Message::new(2, serial))
}

/// Handle one incoming MPRIS method call against `status`.
pub fn handle_message(message: &Message, status: &MediaStatus, serial: u32) -> MprisReply {
    let reply_serial = message.serial;
    let interface = message
        .header_string(HEADER_INTERFACE)
        .unwrap_or_default()
        .to_string();
    let member = message
        .header_string(HEADER_MEMBER)
        .unwrap_or_default()
        .to_string();
    let path = message.header_string(HEADER_PATH).unwrap_or_default();
    if path != MPRIS_OBJECT_PATH {
        return MprisReply {
            message: error_reply(
                serial,
                reply_serial,
                "org.freedesktop.DBus.Error.UnknownObject",
                &format!("No such object {path}"),
            ),
            command: None,
            seeked_us: None,
        };
    }
    let values = message.body_values().unwrap_or_default();

    if interface == PROPERTIES_INTERFACE {
        return handle_properties(serial, reply_serial, &member, &values, status);
    }

    let (message, command, seeked) = match (interface.as_str(), member.as_str()) {
        (MPRIS_ROOT_INTERFACE, "Raise") => (
            empty_reply(serial, reply_serial),
            Some(MprisCommand::Raise),
            None,
        ),
        (MPRIS_ROOT_INTERFACE, "Quit") => (
            empty_reply(serial, reply_serial),
            Some(MprisCommand::Quit),
            None,
        ),
        (MPRIS_PLAYER_INTERFACE, "Play") => (
            empty_reply(serial, reply_serial),
            Some(MprisCommand::Play),
            None,
        ),
        (MPRIS_PLAYER_INTERFACE, "Pause") => (
            empty_reply(serial, reply_serial),
            Some(MprisCommand::Pause),
            None,
        ),
        (MPRIS_PLAYER_INTERFACE, "PlayPause") => (
            empty_reply(serial, reply_serial),
            Some(MprisCommand::Toggle),
            None,
        ),
        (MPRIS_PLAYER_INTERFACE, "Stop") => (
            empty_reply(serial, reply_serial),
            Some(MprisCommand::Pause),
            None,
        ),
        (MPRIS_PLAYER_INTERFACE, "Next") => (
            empty_reply(serial, reply_serial),
            Some(MprisCommand::Next),
            None,
        ),
        (MPRIS_PLAYER_INTERFACE, "Previous") => (
            empty_reply(serial, reply_serial),
            Some(MprisCommand::Previous),
            None,
        ),
        (MPRIS_PLAYER_INTERFACE, "Seek") => {
            let offset = match values.first() {
                Some(DbusValue::Int64(value)) => *value,
                _ => 0,
            };
            (
                empty_reply(serial, reply_serial),
                Some(MprisCommand::SeekOffset(offset)),
                Some(offset),
            )
        }
        (MPRIS_PLAYER_INTERFACE, "SetPosition") => {
            let position = match values.get(1) {
                Some(DbusValue::Int64(value)) => *value,
                _ => 0,
            };
            (
                empty_reply(serial, reply_serial),
                Some(MprisCommand::SetPosition(position)),
                Some(position),
            )
        }
        (MPRIS_PLAYER_INTERFACE, "OpenUri") => {
            let target = match values.first() {
                Some(DbusValue::String(value)) => value.clone(),
                _ => String::new(),
            };
            (
                empty_reply(serial, reply_serial),
                Some(MprisCommand::OpenUri(target)),
                None,
            )
        }
        _ => (
            error_reply(
                serial,
                reply_serial,
                "org.freedesktop.DBus.Error.UnknownMethod",
                &format!("No such method {member}"),
            ),
            None,
            None,
        ),
    };
    MprisReply {
        message,
        command,
        seeked_us: seeked,
    }
}

fn handle_properties(
    serial: u32,
    reply_serial: u32,
    member: &str,
    values: &[DbusValue],
    status: &MediaStatus,
) -> MprisReply {
    match member {
        "Get" => {
            let interface = match values.first() {
                Some(DbusValue::String(value)) => value.as_str(),
                _ => "",
            };
            let name = match values.get(1) {
                Some(DbusValue::String(value)) => value.as_str(),
                _ => "",
            };
            let message = match property_for(interface, name, status) {
                Some((signature, value)) => single_reply(
                    serial,
                    reply_serial,
                    "v",
                    DbusValue::Variant(signature.into(), Box::new(value)),
                ),
                None => error_reply(
                    serial,
                    reply_serial,
                    "org.freedesktop.DBus.Error.UnknownProperty",
                    &format!("No such property {name}"),
                ),
            };
            MprisReply {
                message,
                command: None,
                seeked_us: None,
            }
        }
        "GetAll" => {
            let interface = match values.first() {
                Some(DbusValue::String(value)) => value.as_str(),
                _ => "",
            };
            let names: &[&str] = if interface == MPRIS_ROOT_INTERFACE {
                &[
                    "CanQuit",
                    "CanRaise",
                    "Identity",
                    "DesktopEntry",
                    "SupportedUriSchemes",
                    "SupportedMimeTypes",
                    "HasTrackList",
                ]
            } else if interface == MPRIS_PLAYER_INTERFACE {
                &[
                    "PlaybackStatus",
                    "LoopStatus",
                    "Rate",
                    "Shuffle",
                    "Metadata",
                    "Volume",
                    "Position",
                    "MinimumRate",
                    "MaximumRate",
                    "CanGoNext",
                    "CanGoPrevious",
                    "CanPlay",
                    "CanPause",
                    "CanSeek",
                    "CanControl",
                ]
            } else {
                &[]
            };
            let entries: Vec<(DbusValue, DbusValue)> = names
                .iter()
                .filter_map(|name| {
                    let (signature, value) = property_for(interface, name, status)?;
                    Some((
                        DbusValue::String((*name).to_string()),
                        DbusValue::Variant(signature.into(), Box::new(value)),
                    ))
                })
                .collect();
            MprisReply {
                message: single_reply(serial, reply_serial, "a{sv}", DbusValue::Dict(entries)),
                command: None,
                seeked_us: None,
            }
        }
        "Set" => {
            let interface = match values.first() {
                Some(DbusValue::String(value)) => value.as_str(),
                _ => "",
            };
            let name = match values.get(1) {
                Some(DbusValue::String(value)) => value.as_str(),
                _ => "",
            };
            let inner = match values.get(2) {
                Some(DbusValue::Variant(_, inner)) => inner.as_ref(),
                _ => {
                    return MprisReply {
                        message: error_reply(
                            serial,
                            reply_serial,
                            "org.freedesktop.DBus.Error.InvalidArgs",
                            "property value is not a variant",
                        ),
                        command: None,
                        seeked_us: None,
                    };
                }
            };
            let command = if interface == MPRIS_PLAYER_INTERFACE && name == "Rate" {
                let rate = match inner {
                    DbusValue::Double(value) => *value,
                    _ => 0.0,
                };
                (rate > 0.0).then_some(MprisCommand::SetSpeed(rate))
            } else if interface == MPRIS_PLAYER_INTERFACE && name == "Volume" {
                let volume = match inner {
                    DbusValue::Double(value) => (*value).clamp(0.0, 1.0) * 100.0,
                    _ => 0.0,
                };
                Some(MprisCommand::SetVolume(volume))
            } else {
                return MprisReply {
                    message: error_reply(
                        serial,
                        reply_serial,
                        "org.freedesktop.DBus.Error.UnknownProperty",
                        &format!("No such settable property {name}"),
                    ),
                    command: None,
                    seeked_us: None,
                };
            };
            MprisReply {
                message: empty_reply(serial, reply_serial),
                command,
                seeked_us: None,
            }
        }
        _ => MprisReply {
            message: error_reply(
                serial,
                reply_serial,
                "org.freedesktop.DBus.Error.UnknownMethod",
                &format!("No such method {member}"),
            ),
            command: None,
            seeked_us: None,
        },
    }
}

/// Build a `PropertiesChanged` signal on the player interface.
pub fn properties_changed_message(
    serial: u32,
    changed: &[(&str, (&str, DbusValue))],
) -> Result<Message, DbusError> {
    let entries: Vec<(DbusValue, DbusValue)> = changed
        .iter()
        .map(|(name, (signature, value))| {
            (
                DbusValue::String((*name).to_string()),
                DbusValue::Variant((*signature).into(), Box::new(value.clone())),
            )
        })
        .collect();
    Message::signal_message(
        serial,
        MPRIS_OBJECT_PATH,
        PROPERTIES_INTERFACE,
        "PropertiesChanged",
        "sa{sv}as",
        &[
            DbusValue::String(MPRIS_PLAYER_INTERFACE.into()),
            DbusValue::Dict(entries),
            DbusValue::Array(Vec::new()),
        ],
    )
}

/// Build a `Seeked` signal on the player interface.
pub fn seeked_message(serial: u32, position_us: i64) -> Result<Message, DbusError> {
    Message::signal_message(
        serial,
        MPRIS_OBJECT_PATH,
        MPRIS_PLAYER_INTERFACE,
        "Seeked",
        "x",
        &[DbusValue::Int64(position_us.max(0))],
    )
}

/// Live MPRIS bus connection. Failures are reported to the caller and never
/// stop media playback.
pub struct MprisServer {
    bus: SessionBus,
    bus_name: String,
    next_serial: u32,
}

impl MprisServer {
    /// Connect the session bus and request the media player name.
    pub fn start(bus_name: &str) -> Result<Self, String> {
        let mut bus = SessionBus::connect_session().map_err(|error| error.to_string())?;
        bus.set_read_timeout(Duration::from_millis(2));
        match bus.request_name(bus_name) {
            Ok(NameOwner::PrimaryOwner | NameOwner::AlreadyOwner | NameOwner::InQueue) => {}
            Ok(NameOwner::Exists) => {
                return Err(format!("mpris name {bus_name} already owned"));
            }
            Err(error) => return Err(error.to_string()),
        }
        Ok(Self {
            bus,
            bus_name: bus_name.to_string(),
            next_serial: 1,
        })
    }

    pub fn bus_name(&self) -> &str {
        &self.bus_name
    }

    /// Clone the bus socket for a host loop readiness watch.
    pub fn try_clone_stream(&self) -> Result<std::os::unix::net::UnixStream, DbusError> {
        self.bus.try_clone_stream()
    }

    fn serial(&mut self) -> u32 {
        let serial = self.next_serial.max(1);
        self.next_serial = self.next_serial.wrapping_add(1).max(1);
        serial
    }

    /// Read pending method calls without blocking.
    pub fn poll_calls(&mut self) -> Vec<Message> {
        let mut calls = Vec::new();
        loop {
            match self.bus.read_message() {
                Ok(Some(message)) if message.msg_type == TYPE_METHOD_CALL => {
                    calls.push(message);
                }
                Ok(Some(_)) => {}
                Ok(None) | Err(_) => break,
            }
        }
        calls
    }

    pub fn send(&mut self, message: Message) -> Result<(), DbusError> {
        self.bus.write_message(&message)
    }

    pub fn reply_to(&mut self, call: &Message, status: &MediaStatus) -> Option<MprisReply> {
        let serial = self.serial();
        let reply = handle_message(call, status, serial);
        let _ = self.bus.write_message(&reply.message);
        Some(reply)
    }

    /// Emit a `Seeked` signal.
    pub fn emit_seeked(&mut self, position_us: i64) {
        let serial = self.serial();
        if let Ok(message) = seeked_message(serial, position_us) {
            let _ = self.bus.write_message(&message);
        }
    }

    /// Emit a `PropertiesChanged` signal with player properties.
    pub fn emit_changed(&mut self, status: &MediaStatus, names: &[&str]) {
        let changed: Vec<(&str, (&str, DbusValue))> = names
            .iter()
            .filter_map(|name| {
                let (signature, value) = player_property(status, name)?;
                Some((*name, (signature, value)))
            })
            .collect();
        let serial = self.serial();
        if let Ok(message) = properties_changed_message(serial, &changed) {
            let _ = self.bus.write_message(&message);
        }
    }

    pub fn caller_sender(call: &Message) -> Option<&str> {
        call.header_string(HEADER_SENDER)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn status() -> MediaStatus {
        MediaStatus {
            time_pos: Some(12.5),
            duration: Some(100.0),
            title: "track".into(),
            artist: "artist".into(),
            album: "album".into(),
            pause: false,
            volume: 60.0,
            mute: false,
            speed: 1.25,
            playlist: vec![
                PlaylistEntry {
                    filename: "/tmp/a.mp3".into(),
                    title: Some("a".into()),
                    current: false,
                    playing: false,
                },
                PlaylistEntry {
                    filename: "/tmp/b.mp3".into(),
                    title: Some("b".into()),
                    current: true,
                    playing: false,
                },
            ],
        }
    }

    fn property_value(status: &MediaStatus, interface: &str, name: &str) -> DbusValue {
        let call = Message::method_call(
            7,
            "org.mpris.MediaPlayer2.player",
            MPRIS_OBJECT_PATH,
            PROPERTIES_INTERFACE,
            "Get",
            "ss",
            &[
                DbusValue::String(interface.into()),
                DbusValue::String(name.into()),
            ],
        )
        .unwrap();
        let reply = handle_message(&call, status, 1);
        let values = reply.message.body_values().unwrap();
        match values.first() {
            Some(DbusValue::Variant(_, inner)) => (**inner).clone(),
            other => panic!("expected variant, got {other:?}"),
        }
    }

    #[test]
    fn playback_status_maps_from_transport_state() {
        let mut status = MediaStatus::empty();
        assert_eq!(playback_status(&status), "Stopped");
        status.duration = Some(10.0);
        assert_eq!(playback_status(&status), "Paused");
        status.pause = false;
        assert_eq!(playback_status(&status), "Playing");
        assert_eq!(MPRIS_OBJECT_PATH, "/org/mpris/MediaPlayer2");
        assert_eq!(MPRIS_ROOT_INTERFACE, "org.mpris.MediaPlayer2");
        assert_eq!(MPRIS_PLAYER_INTERFACE, "org.mpris.MediaPlayer2.Player");
        assert_eq!(MPRIS_IDENTITY, "player");
    }

    #[test]
    fn properties_map_from_status() {
        let status = status();
        assert_eq!(
            property_value(&status, MPRIS_ROOT_INTERFACE, "Identity"),
            DbusValue::String("player".into())
        );
        assert_eq!(
            property_value(&status, MPRIS_PLAYER_INTERFACE, "PlaybackStatus"),
            DbusValue::String("Playing".into())
        );
        assert_eq!(
            property_value(&status, MPRIS_PLAYER_INTERFACE, "Rate"),
            DbusValue::Double(1.25)
        );
        assert_eq!(
            property_value(&status, MPRIS_PLAYER_INTERFACE, "Volume"),
            DbusValue::Double(0.6)
        );
        assert_eq!(
            property_value(&status, MPRIS_PLAYER_INTERFACE, "Position"),
            DbusValue::Int64(12_500_000)
        );
        assert_eq!(
            property_value(&status, MPRIS_PLAYER_INTERFACE, "CanGoNext"),
            DbusValue::Bool(false)
        );
        assert_eq!(
            property_value(&status, MPRIS_PLAYER_INTERFACE, "CanGoPrevious"),
            DbusValue::Bool(true)
        );
        let metadata = property_value(&status, MPRIS_PLAYER_INTERFACE, "Metadata");
        let DbusValue::Dict(entries) = metadata else {
            panic!("expected metadata dictionary");
        };
        let map: std::collections::BTreeMap<String, DbusValue> = entries
            .into_iter()
            .map(|(key, value)| match (key, value) {
                (DbusValue::String(key), DbusValue::Variant(_, inner)) => (key, *inner),
                _ => panic!("unexpected metadata entry"),
            })
            .collect();
        assert_eq!(map["mpris:length"], DbusValue::Int64(100_000_000));
        assert_eq!(map["xesam:title"], DbusValue::String("track".into()));
        assert_eq!(
            map["xesam:artist"],
            DbusValue::Array(vec![DbusValue::String("artist".into())])
        );
    }

    #[test]
    fn methods_map_to_commands_and_errors() {
        let status = status();
        let play = Message::method_call(
            3,
            "org.mpris.MediaPlayer2.player",
            MPRIS_OBJECT_PATH,
            MPRIS_PLAYER_INTERFACE,
            "PlayPause",
            "",
            &[],
        )
        .unwrap();
        let reply = handle_message(&play, &status, 10);
        assert_eq!(reply.command, Some(MprisCommand::Toggle));
        assert_eq!(reply.message.msg_type, 2);
        assert_eq!(
            reply
                .message
                .header_u32(tinshell_services::dbus::HEADER_REPLY_SERIAL),
            Some(3)
        );

        let seek = Message::method_call(
            4,
            "org.mpris.MediaPlayer2.player",
            MPRIS_OBJECT_PATH,
            MPRIS_PLAYER_INTERFACE,
            "Seek",
            "x",
            &[DbusValue::Int64(-2_000_000)],
        )
        .unwrap();
        let reply = handle_message(&seek, &status, 11);
        assert_eq!(reply.command, Some(MprisCommand::SeekOffset(-2_000_000)));
        assert_eq!(reply.seeked_us, Some(-2_000_000));

        let open = Message::method_call(
            5,
            "org.mpris.MediaPlayer2.player",
            MPRIS_OBJECT_PATH,
            MPRIS_PLAYER_INTERFACE,
            "OpenUri",
            "s",
            &[DbusValue::String("file:///tmp/a.mp3".into())],
        )
        .unwrap();
        let reply = handle_message(&open, &status, 12);
        assert_eq!(
            reply.command,
            Some(MprisCommand::OpenUri("file:///tmp/a.mp3".into()))
        );

        let unknown = Message::method_call(
            6,
            "org.mpris.MediaPlayer2.player",
            MPRIS_OBJECT_PATH,
            MPRIS_PLAYER_INTERFACE,
            "Bogus",
            "",
            &[],
        )
        .unwrap();
        let reply = handle_message(&unknown, &status, 13);
        assert_eq!(reply.message.msg_type, 3);
        assert_eq!(
            reply.message.header_string(4),
            Some("org.freedesktop.DBus.Error.UnknownMethod")
        );
    }

    #[test]
    fn set_properties_map_to_volume_and_rate_commands() {
        let status = status();
        let set_volume = Message::method_call(
            8,
            "org.mpris.MediaPlayer2.player",
            MPRIS_OBJECT_PATH,
            PROPERTIES_INTERFACE,
            "Set",
            "ssv",
            &[
                DbusValue::String(MPRIS_PLAYER_INTERFACE.into()),
                DbusValue::String("Volume".into()),
                DbusValue::Variant("d".into(), Box::new(DbusValue::Double(1.5))),
            ],
        )
        .unwrap();
        let reply = handle_message(&set_volume, &status, 20);
        assert_eq!(reply.command, Some(MprisCommand::SetVolume(100.0)));

        let set_rate = Message::method_call(
            9,
            "org.mpris.MediaPlayer2.player",
            MPRIS_OBJECT_PATH,
            PROPERTIES_INTERFACE,
            "Set",
            "ssv",
            &[
                DbusValue::String(MPRIS_PLAYER_INTERFACE.into()),
                DbusValue::String("Rate".into()),
                DbusValue::Variant("d".into(), Box::new(DbusValue::Double(1.5))),
            ],
        )
        .unwrap();
        let reply = handle_message(&set_rate, &status, 21);
        assert_eq!(reply.command, Some(MprisCommand::SetSpeed(1.5)));

        let set_loop = Message::method_call(
            10,
            "org.mpris.MediaPlayer2.player",
            MPRIS_OBJECT_PATH,
            PROPERTIES_INTERFACE,
            "Set",
            "ssv",
            &[
                DbusValue::String(MPRIS_PLAYER_INTERFACE.into()),
                DbusValue::String("LoopStatus".into()),
                DbusValue::Variant("s".into(), Box::new(DbusValue::String("Playlist".into()))),
            ],
        )
        .unwrap();
        let reply = handle_message(&set_loop, &status, 22);
        assert_eq!(reply.message.msg_type, 3);
    }

    #[test]
    fn signals_and_get_all_encode_on_the_bus_codec() {
        let status = status();
        let changed = properties_changed_message(
            4,
            &[("PlaybackStatus", ("s", DbusValue::String("Playing".into())))],
        )
        .unwrap();
        assert_eq!(changed.msg_type, 4);
        let values = changed.body_values().unwrap();
        assert_eq!(values[0], DbusValue::String(MPRIS_PLAYER_INTERFACE.into()));
        let seeked = seeked_message(5, 42).unwrap();
        assert_eq!(seeked.body_values().unwrap(), vec![DbusValue::Int64(42)]);

        let call = Message::method_call(
            6,
            "org.mpris.MediaPlayer2.player",
            MPRIS_OBJECT_PATH,
            PROPERTIES_INTERFACE,
            "GetAll",
            "s",
            &[DbusValue::String(MPRIS_PLAYER_INTERFACE.into())],
        )
        .unwrap();
        let reply = handle_message(&call, &status, 30);
        let values = reply.message.body_values().unwrap();
        match values.first() {
            Some(DbusValue::Dict(entries)) => assert_eq!(entries.len(), 15),
            other => panic!("expected dict, got {other:?}"),
        }
    }
}
