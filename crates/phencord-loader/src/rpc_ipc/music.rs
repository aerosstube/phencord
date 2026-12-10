//! `MusicRichPresence` external API polling with SSRF URL validation and bounded HTTP reads.

#[cfg(not(test))]
use std::time::Duration;

#[cfg(not(test))]
use serde_json::{json, Value};

#[cfg(not(test))]
use super::MusicRpcSnapshot;

#[cfg(not(test))]
const MAX_HTTP_RESPONSE_BYTES: usize = 256 * 1024;

/// Validates external HTTPS API URLs for `MusicRichPresence` (blocks non-HTTPS, loopback,
/// private, link-local, CGNAT, ULA, IPv4-mapped IPv6, `.localhost`/`.local`/`.internal`,
/// single-label internal hosts, userinfo, and obfuscated numeric IPv4 host literals).
pub fn is_safe_music_api_url(url: &str) -> bool {
    crate::gpui::validate_public_https_url(url.trim()).is_ok()
}

#[cfg(not(test))]
pub(super) fn poll_music_now_playing(cfg: &MusicRpcSnapshot) -> Option<Value> {
    let agent = crate::gpui::hardened_http_agent_with_timeout(Duration::from_secs(6));

    let (title, artist, album) = match cfg.backend.as_str() {
        "lastfm" => {
            if cfg.api_key.trim().is_empty() {
                return None;
            }
            let url = format!(
                "https://ws.audioscrobbler.com/2.0/?method=user.getrecenttracks&user={}&api_key={}&format=json&limit=1",
                percent_encode(&cfg.username),
                percent_encode(&cfg.api_key),
            );
            let val = fetch_json_bounded(&agent, &url)?;
            let track = val
                .get("recenttracks")
                .and_then(|r| r.get("track"))
                .and_then(|t| t.as_array().and_then(|a| a.first()).or(Some(t)))?;
            let now_playing = track
                .get("@attr")
                .and_then(|a| a.get("nowplaying"))
                .and_then(Value::as_str)
                == Some("true");
            if cfg.hide_when_paused && !now_playing {
                return None;
            }
            let title = track.get("name").and_then(Value::as_str)?.trim().to_owned();
            let artist = track
                .get("artist")
                .and_then(|a| a.get("#text").or(Some(a)))
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim()
                .to_owned();
            let album = track
                .get("album")
                .and_then(|a| a.get("#text").or(Some(a)))
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim()
                .to_owned();
            (title, artist, album)
        }
        _ => {
            let base = if cfg.backend == "listenbrainz-compatible"
                && is_safe_music_api_url(&cfg.custom_endpoint)
            {
                cfg.custom_endpoint.trim_end_matches('/').to_owned()
            } else {
                "https://api.listenbrainz.org".to_owned()
            };
            let url = format!(
                "{base}/1/user/{}/playing-now",
                percent_encode(&cfg.username)
            );
            let val = fetch_json_bounded(&agent, &url)?;
            let meta = val
                .get("payload")
                .and_then(|p| p.get("listens"))
                .and_then(Value::as_array)
                .and_then(|a| a.first())
                .and_then(|l| l.get("track_metadata"))?;
            let title = meta
                .get("track_name")
                .and_then(Value::as_str)?
                .trim()
                .to_owned();
            let artist = meta
                .get("artist_name")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim()
                .to_owned();
            let album = meta
                .get("release_name")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim()
                .to_owned();
            (title, artist, album)
        }
    };

    if title.is_empty() {
        return None;
    }

    let name = match cfg.name_format.as_str() {
        "artist-first" if !artist.is_empty() => format!("{artist} - {title}"),
        "song-first" if !artist.is_empty() => format!("{title} - {artist}"),
        "artist" if !artist.is_empty() => artist.clone(),
        "song" => title.clone(),
        _ if !cfg.app_name.trim().is_empty() => cfg.app_name.trim().to_owned(),
        _ => "Music".to_owned(),
    };
    let act_type: u64 = if cfg.use_listening_status { 2 } else { 0 };
    let mut act = serde_json::Map::new();
    act.insert("name".to_owned(), Value::String(name));
    act.insert("type".to_owned(), Value::from(act_type));
    act.insert("details".to_owned(), Value::String(title));
    if !artist.is_empty() {
        act.insert("state".to_owned(), Value::String(format!("by {artist}")));
    }
    if !album.is_empty() {
        act.insert("assets".to_owned(), json!({ "large_text": album }));
    }
    Some(Value::Object(act))
}

#[cfg(not(test))]
fn fetch_json_bounded(agent: &ureq::Agent, url: &str) -> Option<Value> {
    if !is_safe_music_api_url(url) {
        return None;
    }
    let resp = agent.get(url).set("User-Agent", "Phencord/1.0").call().ok()?;
    if resp.status() != 200 {
        return None;
    }
    let mut buf = Vec::new();
    use std::io::Read;
    resp.into_reader()
        .take(MAX_HTTP_RESPONSE_BYTES as u64)
        .read_to_end(&mut buf)
        .ok()?;
    serde_json::from_slice(&buf).ok()
}

#[cfg(not(test))]
fn percent_encode(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for b in input.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}
