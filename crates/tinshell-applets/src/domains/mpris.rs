//! MPRIS player state and transport actions.

use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::{Map, Value, json};
use tinshell_ipc::applets::{AppletError, AppletErrorKind};

use super::fs::run_bounded;
use super::probe::AsyncProbe;
use super::{Domain, DomainEvent, unknown};

pub const MPRIS_PREFIX: &str = "org.mpris.MediaPlayer2.";

/// Player entry used to choose the active player.
#[derive(Debug, Clone, PartialEq)]
pub struct PlayerEntry {
    pub unique: String,
    pub name: String,
    pub playing: bool,
    pub position_us: i64,
    pub length_us: i64,
    pub title: String,
    pub artist: String,
    pub last_seen_us: i64,
}

/// Snapshot published to applet consumers.
#[derive(Debug, Clone, PartialEq)]
pub struct MprisState {
    pub playing: bool,
    pub no_player: bool,
    pub position_us: i64,
    pub length_us: i64,
    pub player: String,
    pub title: String,
    pub artist: String,
    pub sampled_at_us: i64,
}

impl MprisState {
    pub fn to_json(&self) -> Value {
        let mut object = Map::new();
        object.insert("playing".to_string(), json!(self.playing));
        object.insert("noPlayer".to_string(), json!(self.no_player));
        object.insert("positionUs".to_string(), json!(self.position_us));
        object.insert("lengthUs".to_string(), json!(self.length_us));
        object.insert("player".to_string(), json!(self.player));
        object.insert("title".to_string(), json!(self.title));
        object.insert("artist".to_string(), json!(self.artist));
        object.insert("sampledAtUs".to_string(), json!(self.sampled_at_us));
        Value::Object(object)
    }
}

/// State reported when no MPRIS player owns a bus name.
pub fn no_player_state(sampled_at_us: i64) -> MprisState {
    MprisState {
        playing: false,
        no_player: true,
        position_us: 0,
        length_us: 0,
        player: String::new(),
        title: String::new(),
        artist: String::new(),
        sampled_at_us,
    }
}

/// Bus-name suffix for an MPRIS player.
pub fn player_suffix(well_known: &str) -> &str {
    well_known.strip_prefix(MPRIS_PREFIX).unwrap_or(well_known)
}

/// Active player: the most recent playing entry, else the most recent seen.
pub fn select_active_player(players: &[PlayerEntry]) -> Option<&PlayerEntry> {
    let mut active: Option<&PlayerEntry> = None;
    let mut seen: Option<&PlayerEntry> = None;
    for entry in players {
        if entry.playing && active.is_none_or(|current| entry.last_seen_us > current.last_seen_us) {
            active = Some(entry);
        }
        if seen.is_none_or(|current| entry.last_seen_us > current.last_seen_us) {
            seen = Some(entry);
        }
    }
    active.or(seen)
}

/// Build the snapshot from the current player list.
pub fn state_from_players(players: &[PlayerEntry], sampled_at_us: i64) -> MprisState {
    let Some(entry) = select_active_player(players) else {
        return no_player_state(sampled_at_us);
    };
    MprisState {
        playing: entry.playing,
        no_player: players.is_empty(),
        position_us: entry.position_us,
        length_us: entry.length_us,
        player: entry.name.clone(),
        title: entry.title.clone(),
        artist: entry.artist.clone(),
        sampled_at_us,
    }
}

/// Parse one line of playerctl metadata format output.
pub fn parse_playerctl_line(line: &str, seen_order: i64) -> Option<PlayerEntry> {
    let fields: Vec<&str> = line.split('\u{1f}').collect();
    if fields.len() < 6 {
        return None;
    }
    let name = fields[0].trim();
    if name.is_empty() {
        return None;
    }
    let status = fields[1].trim();
    let position_us = fields[2].trim().parse::<i64>().unwrap_or(0);
    let length_us = fields[3].trim().parse::<i64>().unwrap_or(0);
    Some(PlayerEntry {
        unique: format!("{MPRIS_PREFIX}{name}"),
        name: name.to_string(),
        playing: status == "Playing",
        position_us: position_us.max(0),
        length_us: length_us.max(0),
        title: fields[4].to_string(),
        artist: fields[5].to_string(),
        last_seen_us: seen_order,
    })
}

fn now_us() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_micros() as i64)
        .unwrap_or(0)
}

fn parse_playerctl_output(stdout: &str) -> Vec<PlayerEntry> {
    stdout
        .lines()
        .enumerate()
        .filter_map(|(index, line)| parse_playerctl_line(line, index as i64 + 1))
        .collect()
}

fn read_players() -> Vec<PlayerEntry> {
    let format = "{{playerName}}\u{1f}{{status}}\u{1f}{{position}}\u{1f}{{mpris:length}}\u{1f}{{xesam:title}}\u{1f}{{xesam:artist}}";
    let args = ["--all-players", "metadata", "--format", format];
    let Ok(output) = run_bounded("playerctl", &args, 1000) else {
        return Vec::new();
    };
    if output.stdout.is_empty() {
        return Vec::new();
    }
    // One unresponsive player can make playerctl exit non-zero after printing
    // lines for the healthy players; keep every complete line it emitted.
    parse_playerctl_output(&output.stdout)
}

fn command_name(member: &str) -> &'static str {
    match member {
        "playPause" => "play-pause",
        "next" => "next",
        "previous" => "previous",
        _ => "",
    }
}

fn bad_arg(message: &str) -> AppletError {
    AppletError {
        kind: AppletErrorKind::BadArg,
        message: message.to_string(),
    }
}

/// Match rules for the session-bus MPRIS signal watch.
pub fn mpris_monitor_rules() -> Vec<String> {
    vec![
        "type='signal',sender='org.freedesktop.DBus',interface='org.freedesktop.DBus',member='NameOwnerChanged',arg0namespace='org.mpris.MediaPlayer2'".to_string(),
        "type='signal',path='/org/mpris/MediaPlayer2',interface='org.freedesktop.DBus.Properties',member='PropertiesChanged'".to_string(),
        "type='signal',path='/org/mpris/MediaPlayer2',interface='org.mpris.MediaPlayer2.Player',member='Seeked'".to_string(),
    ]
}

/// Member name from one decoded `dbus-monitor` signal header line.
pub fn mpris_signal_member(line: &str) -> Option<String> {
    let line = line.trim();
    if !line.starts_with("signal ") {
        return None;
    }
    let (_, rest) = line.split_once("member=")?;
    let member = rest.split_whitespace().next()?;
    matches!(member, "NameOwnerChanged" | "PropertiesChanged" | "Seeked")
        .then(|| member.to_string())
}

/// Operations against MPRIS players behind the mpris domain.
pub trait MprisProvider: Send {
    fn read_players(&mut self) -> Vec<PlayerEntry>;
    fn transport(&mut self, command: &str);
}

/// Default provider calling `playerctl`.
pub struct SystemMprisProvider;

impl MprisProvider for SystemMprisProvider {
    fn read_players(&mut self) -> Vec<PlayerEntry> {
        read_players()
    }

    fn transport(&mut self, command: &str) {
        let _ = run_bounded("playerctl", &[command], 1000);
    }
}

struct MprisInner {
    provider: Arc<Mutex<Box<dyn MprisProvider>>>,
    probe: AsyncProbe<Value>,
}

impl MprisInner {
    fn new(provider: Box<dyn MprisProvider>) -> Self {
        let provider: Arc<Mutex<Box<dyn MprisProvider>>> = Arc::new(Mutex::new(provider));
        let probe_provider = Arc::clone(&provider);
        let probe = AsyncProbe::new("mpris-probe", move || {
            let players = probe_provider.lock().unwrap().read_players();
            let state = state_from_players(&players, now_us());
            json!({"event": [state.to_json()]})
        });
        Self { provider, probe }
    }
}

#[derive(Default)]
struct MprisDomainState {
    inner: Option<MprisInner>,
    events: Option<super::events::DbusWatch>,
    wake: Option<super::events::WakeFlag>,
}

impl MprisDomainState {
    fn state(&mut self) -> &mut MprisInner {
        let wake = self.wake.clone();
        let inner = self
            .inner
            .get_or_insert_with(|| MprisInner::new(Box::new(SystemMprisProvider)));
        if let Some(wake) = wake {
            inner.probe.set_wake(wake);
        }
        inner
    }
}

#[derive(Default)]
pub struct MprisDomain {
    state: MprisDomainState,
}

#[allow(non_upper_case_globals)]
pub const MprisDomain: MprisDomain = MprisDomain {
    state: MprisDomainState {
        inner: None,
        events: None,
        wake: None,
    },
};

impl MprisDomain {
    /// Build a domain backed by an explicit provider.
    pub fn with_provider(provider: Box<dyn MprisProvider>) -> Self {
        Self {
            state: MprisDomainState {
                inner: Some(MprisInner::new(provider)),
                events: None,
                wake: None,
            },
        }
    }
}

impl Domain for MprisDomain {
    fn name(&self) -> &'static str {
        "mpris"
    }

    fn members(&self) -> &'static [&'static str] {
        &["mprisState", "playPause", "next", "previous"]
    }

    fn take_events(&mut self) -> Vec<DomainEvent> {
        if self.state.events.is_none() {
            let wake = self.state.wake.clone();
            self.state.events = super::events::spawn_session_dbus_watch(
                &mpris_monitor_rules(),
                "mprisState",
                |line| mpris_signal_member(line).map(|_| json!({"event": [true]})),
                wake,
            );
        }
        let triggered = !self
            .state
            .events
            .as_ref()
            .map(super::events::DbusWatch::drain)
            .unwrap_or_default()
            .is_empty();
        let probe = &self.state.state().probe;
        if triggered {
            probe.request_now();
        }
        let mut events = Vec::new();
        if probe.take_completed()
            && let Some(value) = probe.cached()
        {
            events.push(DomainEvent::new("mprisState", value));
        }
        events
    }

    fn call(&mut self, member: &str, args: &[Value]) -> Result<Value, AppletError> {
        if !self.members().contains(&member) {
            return unknown("mpris", member);
        }
        match member {
            "mprisState" => {
                if args.first().is_some_and(|value| !value.is_null()) {
                    return Err(bad_arg("mprisState takes no arguments"));
                }
                Ok(self
                    .state
                    .state()
                    .probe
                    .get(Duration::from_millis(200))
                    .unwrap_or_else(|| {
                        let state = no_player_state(now_us());
                        json!({"event": [state.to_json()]})
                    }))
            }
            "playPause" | "next" | "previous" => {
                if args.first().is_some_and(|value| !value.is_null()) {
                    return Err(bad_arg("transport action takes no arguments"));
                }
                let command = command_name(member);
                let inner = self.state.state();
                if let Ok(mut provider) = inner.provider.lock() {
                    provider.transport(command);
                }
                inner.probe.request_now();
                Ok(Value::Null)
            }
            _ => unreachable!(),
        }
    }

    fn attach_wake(&mut self, wake: super::events::WakeFlag) {
        self.state.wake = Some(wake.clone());
        if let Some(inner) = &mut self.state.inner {
            inner.probe.set_wake(wake);
        }
    }

    fn needs_poll(&self) -> bool {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn entry(name: &str, playing: bool, seen: i64) -> PlayerEntry {
        PlayerEntry {
            unique: format!("{MPRIS_PREFIX}{name}"),
            name: name.to_string(),
            playing,
            position_us: 10,
            length_us: 100,
            title: format!("{name} title"),
            artist: "artist".to_string(),
            last_seen_us: seen,
        }
    }

    #[test]
    fn active_player_prefers_latest_playing_then_latest_seen() {
        let players = vec![
            entry("a", true, 1),
            entry("b", true, 3),
            entry("c", false, 5),
        ];
        let active = select_active_player(&players).unwrap();
        assert_eq!(active.name, "b");
        let paused = vec![entry("a", false, 1), entry("c", false, 5)];
        assert_eq!(select_active_player(&paused).unwrap().name, "c");
        assert!(select_active_player(&[]).is_none());
    }

    #[test]
    fn state_json_has_camel_case_fields_and_no_player_shape() {
        let empty = no_player_state(42);
        assert_eq!(
            empty.to_json(),
            json!({
                "playing": false,
                "noPlayer": true,
                "positionUs": 0,
                "lengthUs": 0,
                "player": "",
                "title": "",
                "artist": "",
                "sampledAtUs": 42
            })
        );
        let state = state_from_players(&[entry("spotify", true, 1)], 99);
        assert!(!state.no_player);
        assert_eq!(state.player, "spotify");
        assert_eq!(state.title, "spotify title");
        assert_eq!(state.position_us, 10);
        assert_eq!(state.length_us, 100);
    }

    #[test]
    fn player_suffix_and_playerctl_line_parsing() {
        assert_eq!(player_suffix("org.mpris.MediaPlayer2.chromium"), "chromium");
        assert_eq!(player_suffix("chromium"), "chromium");
        let line = "spotify\u{1f}Playing\u{1f}123\u{1f}456\u{1f}Title\u{1f}Artist One, Artist Two";
        let parsed = parse_playerctl_line(line, 4).unwrap();
        assert_eq!(parsed.name, "spotify");
        assert!(parsed.playing);
        assert_eq!(parsed.position_us, 123);
        assert_eq!(parsed.length_us, 456);
        assert_eq!(parsed.title, "Title");
        assert_eq!(parsed.artist, "Artist One, Artist Two");
        assert_eq!(parsed.last_seen_us, 4);
        assert!(parse_playerctl_line("missing", 1).is_none());
        assert!(parse_playerctl_line("\u{1f}\u{1f}0\u{1f}0\u{1f}t\u{1f}a", 1).is_none());
    }

    #[test]
    fn partial_playerctl_output_keeps_healthy_players() {
        let output = "chromium\u{1f}Playing\u{1f}10\u{1f}20\u{1f}Song\u{1f}Artist\nplayer\u{1f}Stopped\u{1f}0\u{1f}0\u{1f}\u{1f}\nbroken\u{1f}";
        let players = parse_playerctl_output(output);
        assert_eq!(players.len(), 2);
        assert_eq!(players[0].name, "chromium");
        assert!(players[0].playing);
        assert!(!players[1].playing);
        let state = state_from_players(&players, 42);
        assert!(!state.no_player);
        assert_eq!(state.player, "chromium");
        assert_eq!(state.title, "Song");
    }

    #[test]
    fn domain_rejects_arguments_and_unknown_members() {
        let mut domain = MprisDomain;
        assert_eq!(
            domain.call("mprisState", &[json!(1)]).unwrap_err().kind,
            AppletErrorKind::BadArg
        );
        assert_eq!(
            domain.call("next", &[json!("x")]).unwrap_err().kind,
            AppletErrorKind::BadArg
        );
        assert_eq!(
            domain.call("nope", &[]).unwrap_err().kind,
            AppletErrorKind::UnknownPath
        );
        assert_eq!(command_name("playPause"), "play-pause");
        assert_eq!(command_name("previous"), "previous");
    }
    struct FakeMprisProvider {
        players: std::sync::Arc<std::sync::Mutex<Vec<PlayerEntry>>>,
    }

    impl MprisProvider for FakeMprisProvider {
        fn read_players(&mut self) -> Vec<PlayerEntry> {
            self.players.lock().unwrap().clone()
        }
        fn transport(&mut self, _command: &str) {}
    }

    #[test]
    fn monitor_parser_accepts_mpris_signals_and_ignores_bodies() {
        let owner = "signal time=1 sender=org.freedesktop.DBus -> destination=:1 path=/org/freedesktop/DBus; interface=org.freedesktop.DBus; member=NameOwnerChanged";
        assert_eq!(
            mpris_signal_member(owner).as_deref(),
            Some("NameOwnerChanged")
        );
        let props = "signal time=2 sender=:1.2 -> destination=:1.5 serial=2 path=/org/mpris/MediaPlayer2; interface=org.freedesktop.DBus.Properties; member=PropertiesChanged";
        assert_eq!(
            mpris_signal_member(props).as_deref(),
            Some("PropertiesChanged")
        );
        let seeked = "signal time=3 sender=:1.2 -> destination=:1.5 serial=3 path=/org/mpris/MediaPlayer2; interface=org.mpris.MediaPlayer2.Player; member=Seeked";
        assert_eq!(mpris_signal_member(seeked).as_deref(), Some("Seeked"));
        assert!(mpris_signal_member("   string \"org.mpris.MediaPlayer2.spotify\"").is_none());
        assert!(
            mpris_signal_member(
                "signal time=4 sender=org.freedesktop.DBus -> destination=:1 path=/org/freedesktop/DBus; interface=org.freedesktop.DBus; member=NameAcquired"
            )
            .is_none()
        );
        let rules = mpris_monitor_rules();
        assert_eq!(rules.len(), 3);
        assert!(rules[0].contains("NameOwnerChanged"));
        assert!(rules[1].contains("PropertiesChanged"));
        assert!(rules[2].contains("Seeked"));
    }

    #[test]
    fn scripted_dbus_signal_refreshes_mpris_state_and_reports_no_player() {
        let players = std::sync::Arc::new(std::sync::Mutex::new(vec![entry("spotify", false, 1)]));
        let mut domain = MprisDomain::with_provider(Box::new(FakeMprisProvider {
            players: std::sync::Arc::clone(&players),
        }));
        domain.state.events = Some(
            super::super::events::spawn_test_filtered_watch(
                "sleep 0.06; printf 'signal time=1 sender=org.freedesktop.DBus -> destination=:1 path=/org/freedesktop/DBus; interface=org.freedesktop.DBus; member=NameOwnerChanged\\n'; sleep 0.15; printf 'signal time=2 sender=org.freedesktop.DBus -> destination=:1 path=/org/freedesktop/DBus; interface=org.freedesktop.DBus; member=NameOwnerChanged\\n'",
                "mprisState",
                |line| mpris_signal_member(line).map(|_| json!({"event": [true]})),
            )
            .expect("fake dbus monitor spawns"),
        );
        let _ = domain.call("mprisState", &[]);
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        let mut events = Vec::new();
        while !events
            .iter()
            .any(|event: &DomainEvent| event.value["event"][0]["player"] == "spotify")
            && std::time::Instant::now() < deadline
        {
            events.extend(domain.take_events());
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(
            events.iter().any(|event| {
                event.value["event"][0]["player"] == "spotify"
                    && event.value["event"][0]["playing"] == false
            }),
            "initial mpris state missing: {events:?}"
        );
        *players.lock().unwrap() = Vec::new();
        let mut no_player = false;
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        while !no_player && std::time::Instant::now() < deadline {
            for event in domain.take_events() {
                if event.value["event"][0]["noPlayer"] == true {
                    no_player = true;
                }
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(no_player, "no-player state was not published");
    }

    struct BlockingMprisProvider {
        started: std::sync::mpsc::Sender<()>,
        release: std::sync::Mutex<std::sync::mpsc::Receiver<()>>,
    }

    impl MprisProvider for BlockingMprisProvider {
        fn read_players(&mut self) -> Vec<PlayerEntry> {
            let _ = self.started.send(());
            let _ = self.release.lock().unwrap().recv();
            Vec::new()
        }
        fn transport(&mut self, _command: &str) {}
    }

    #[test]
    fn mpris_state_call_returns_without_waiting_for_a_blocked_probe() {
        let (started_tx, started_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let mut domain = MprisDomain::with_provider(Box::new(BlockingMprisProvider {
            started: started_tx,
            release: std::sync::Mutex::new(release_rx),
        }));
        let started = std::time::Instant::now();
        let value = domain.call("mprisState", &[]).unwrap();
        assert!(
            started.elapsed() < Duration::from_millis(100),
            "mprisState waited on the probe worker: {:?}",
            started.elapsed()
        );
        assert_eq!(value["event"][0]["noPlayer"], json!(true));
        started_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("probe worker started");
        let started = std::time::Instant::now();
        let value = domain.call("mprisState", &[]).unwrap();
        assert!(
            started.elapsed() < Duration::from_millis(100),
            "follow-up mprisState waited on the probe worker: {:?}",
            started.elapsed()
        );
        assert_eq!(value["event"][0]["noPlayer"], json!(true));
        let _ = release_tx.send(());
    }
}
