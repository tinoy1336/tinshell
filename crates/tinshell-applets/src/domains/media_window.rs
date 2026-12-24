//! Match an MPRIS player to a Hyprland client window.

use serde_json::{Map, Value};
use tinshell_ipc::applets::{AppletError, AppletErrorKind};

use super::{Domain, unknown};

const CLASS_MAP: [(&str, &[&str]); 6] = [
    (
        "chromium",
        &["chromium", "youtube music desktop", "ytmdesktop"],
    ),
    ("firefox", &["firefox"]),
    ("spotify", &["spotify"]),
    ("mpv", &["mpv"]),
    ("discord", &["discord"]),
    ("vlc", &["vlc"]),
];

/// Window workspace and address for one media match.
#[derive(Debug, Clone, PartialEq)]
pub struct MediaWindow {
    pub ws: Option<Value>,
    pub addr: Option<Value>,
}

impl MediaWindow {
    pub fn to_json(&self) -> Value {
        let mut object = Map::new();
        if let Some(ws) = &self.ws {
            object.insert("ws".to_string(), ws.clone());
        }
        if let Some(addr) = &self.addr {
            object.insert("addr".to_string(), addr.clone());
        }
        Value::Object(object)
    }
}

fn text_field<'a>(client: &'a Value, key: &str) -> &'a str {
    client.get(key).and_then(Value::as_str).unwrap_or("")
}

/// Find the window whose title or class matches the current track or player.
pub fn find_media_window(
    clients_json: &str,
    player: &str,
    title: &str,
    artist: &str,
) -> Option<MediaWindow> {
    let clients = serde_json::from_str::<Value>(clients_json).ok()?;
    let clients = clients.as_array()?;
    let title = title.trim().to_lowercase();
    let artist = artist.trim().to_lowercase();

    let result = |client: &Value| -> MediaWindow {
        let ws = client
            .get("workspace")
            .and_then(|workspace| workspace.get("id"))
            .cloned();
        let addr = client
            .get("address")
            .filter(|value| !value.is_null())
            .cloned();
        MediaWindow { ws, addr }
    };

    if title.chars().count() >= 4 {
        for client in clients {
            if text_field(client, "title").to_lowercase().contains(&title) {
                return Some(result(client));
            }
        }
    }
    if artist.chars().count() >= 4 {
        for client in clients {
            if text_field(client, "title").to_lowercase().contains(&artist) {
                return Some(result(client));
            }
        }
    }
    let base = player.split('.').next().unwrap_or("").to_lowercase();
    if let Some((_, classes)) = CLASS_MAP.iter().find(|(key, _)| *key == base) {
        for client in clients {
            let class = text_field(client, "class").to_lowercase();
            if classes.iter().any(|candidate| class.contains(candidate)) {
                return Some(result(client));
            }
        }
    }
    None
}

fn bad_arg(message: &str) -> AppletError {
    AppletError {
        kind: AppletErrorKind::BadArg,
        message: message.to_string(),
    }
}

fn optional_str(args: &[Value], index: usize) -> Result<&str, AppletError> {
    match args.get(index) {
        None | Some(Value::Null) => Ok(""),
        Some(Value::String(text)) => Ok(text.as_str()),
        Some(_) => Err(bad_arg(&format!("argument {index} must be a string"))),
    }
}

pub struct MediaWindowDomain;

impl Domain for MediaWindowDomain {
    fn name(&self) -> &'static str {
        "media-window"
    }

    fn members(&self) -> &'static [&'static str] {
        &["findMediaWindow"]
    }

    fn needs_poll(&self) -> bool {
        false
    }

    fn call(&mut self, member: &str, args: &[Value]) -> Result<Value, AppletError> {
        if !self.members().contains(&member) {
            return unknown("media-window", member);
        }
        let clients_json = args
            .first()
            .and_then(Value::as_str)
            .ok_or_else(|| bad_arg("findMediaWindow expects clients JSON"))?;
        let player = optional_str(args, 1)?;
        let title = optional_str(args, 2)?;
        let artist = optional_str(args, 3)?;
        Ok(
            match find_media_window(clients_json, player, title, artist) {
                Some(window) => window.to_json(),
                None => Value::Null,
            },
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const CLIENTS: &str = r#"[
        {"address":"0x1","class":"kitty","title":"Terminal","workspace":{"id":2}},
        {"address":"0x2","class":"Chromium","title":"YouTube Music - Song Title","workspace":{"id":5}},
        {"address":"0x3","class":"Spotify","title":"Now Playing","workspace":{"id":7}}
    ]"#;

    #[test]
    fn title_match_wins_over_class_and_requires_four_characters() {
        let hit = find_media_window(CLIENTS, "spotify", "song title", "").unwrap();
        assert_eq!(hit.addr, Some(json!("0x2")));
        assert_eq!(hit.ws, Some(json!(5)));
        let short = find_media_window(CLIENTS, "spotify", "new", "").unwrap();
        assert_eq!(short.addr, Some(json!("0x3")));
    }

    #[test]
    fn artist_match_comes_before_class_and_short_artist_is_ignored() {
        let hit = find_media_window(CLIENTS, "spotify", "", "song title").unwrap();
        assert_eq!(hit.addr, Some(json!("0x2")));
        let short = find_media_window(CLIENTS, "chromium", "", "abc").unwrap();
        assert_eq!(short.addr, Some(json!("0x2")));
    }

    #[test]
    fn class_map_uses_first_player_segment_and_contains() {
        let clients =
            r#"[{"address":"0x9","class":"YouTube Music Desktop App","workspace":{"id":3}}]"#;
        let hit = find_media_window(clients, "chromium", "", "").unwrap();
        assert_eq!(hit.addr, Some(json!("0x9")));
        assert!(find_media_window(clients, "vlc", "", "").is_none());
        assert!(find_media_window("not json", "spotify", "title", "").is_none());
        assert!(find_media_window("{}", "spotify", "title", "").is_none());
    }

    #[test]
    fn domain_returns_null_without_match_and_rejects_bad_arguments() {
        let mut domain = MediaWindowDomain;
        assert_eq!(
            domain
                .call(
                    "findMediaWindow",
                    &[json!(CLIENTS), json!("spotify"), json!("song"), json!("")]
                )
                .unwrap(),
            json!({"ws": 5, "addr": "0x2"})
        );
        assert_eq!(
            domain
                .call(
                    "findMediaWindow",
                    &[json!("[]"), json!("spotify"), json!("title"), json!("")]
                )
                .unwrap(),
            Value::Null
        );
        assert_eq!(
            domain.call("findMediaWindow", &[]).unwrap_err().kind,
            AppletErrorKind::BadArg
        );
        assert_eq!(
            domain
                .call("findMediaWindow", &[json!("[]"), json!(1)])
                .unwrap_err()
                .kind,
            AppletErrorKind::BadArg
        );
        assert_eq!(
            domain.call("nope", &[]).unwrap_err().kind,
            AppletErrorKind::UnknownPath
        );
    }
}
