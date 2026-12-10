//! OS-native Spotify playback controller & Now Playing bridge for `SpotifyControls`.
//!
//! Strictly lazy: performs zero OS calls when `SpotifyControls` is disabled.
//! - macOS: queries & controls `Spotify.app` via AppleScript (`osascript`), only if running.
//! - Windows: inspects the Spotify top-level window title and sends Win32 `WM_APPCOMMAND`
//!   media transport commands (`Play/Pause`, `Next`, `Previous`).

#[cfg(not(test))]
use std::sync::{LazyLock, Mutex, PoisonError};
#[cfg(not(test))]
use std::time::{Duration, Instant};

#[cfg(not(test))]
use crate::plugins::permissions_rpc_dev::{set_spotify_track_state, SpotifyTrackState};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SpotifyCommand {
    Previous,
    PlayPause,
    Next,
}

#[cfg(not(test))]
static LAST_POLL: LazyLock<Mutex<Option<Instant>>> = LazyLock::new(|| Mutex::new(None));

/// Refreshes the cached Spotify Now Playing snapshot at most once every 3 seconds
/// (non-blocking background thread so GPUI settings render never stalls).
pub fn refresh_async_if_stale() {
    #[cfg(test)]
    {}
    #[cfg(not(test))]
    {
        let should_poll = {
            let mut guard = LAST_POLL.lock().unwrap_or_else(PoisonError::into_inner);
            let stale = guard
                .map(|t| t.elapsed() >= Duration::from_secs(3))
                .unwrap_or(true);
            if stale {
                *guard = Some(Instant::now());
            }
            stale
        };
        if !should_poll {
            return;
        }
        let _ = std::thread::Builder::new()
            .name("phencord-spotify-poll".to_owned())
            .spawn(|| {
                let state = poll_os_spotify();
                set_spotify_track_state(state);
            });
    }
}

/// Sends a playback transport command (`Previous`, `PlayPause`, `Next`) to the local Spotify app.
pub fn send_command(cmd: SpotifyCommand) {
    #[cfg(test)]
    {
        let _ = cmd;
    }
    #[cfg(not(test))]
    {
        let _ = std::thread::Builder::new()
            .name("phencord-spotify-cmd".to_owned())
            .spawn(move || {
                send_os_command(cmd);
                std::thread::sleep(Duration::from_millis(250));
                set_spotify_track_state(poll_os_spotify());
                crate::native_input::schedule_ui_refresh();
            });
    }
}

#[cfg(all(target_os = "macos", not(test)))]
fn poll_os_spotify() -> Option<SpotifyTrackState> {
    use std::process::Command;
    const SCRIPT: &str = r#"
if application "Spotify" is running then
    tell application "Spotify"
        set st to player state as string
        if st is "stopped" then
            return ""
        end if
        set tname to name of current track
        set tartist to artist of current track
        set tid to id of current track
        set pos to (player position * 1000) as integer
        set dur to duration of current track
        return st & "|||" & tname & "|||" & tartist & "|||" & tid & "|||" & pos & "|||" & dur
    end tell
end if
"#;
    let out = Command::new("/usr/bin/osascript")
        .args(["-e", SCRIPT])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let line = String::from_utf8_lossy(&out.stdout).trim().to_owned();
    if line.is_empty() {
        return None;
    }
    let parts: Vec<&str> = line.split("|||").collect();
    if parts.len() < 6 {
        return None;
    }
    let is_playing = parts[0].eq_ignore_ascii_case("playing");
    let track_id = parts[3]
        .rsplit(':')
        .next()
        .unwrap_or("")
        .to_owned();
    Some(SpotifyTrackState {
        track_id,
        album_id: String::new(),
        artist_id: String::new(),
        title: parts[1].to_owned(),
        artist: parts[2].to_owned(),
        position_ms: parts[4].parse().unwrap_or(0),
        duration_ms: parts[5].parse().unwrap_or(0),
        is_playing,
    })
}

#[cfg(all(target_os = "macos", not(test)))]
fn send_os_command(cmd: SpotifyCommand) {
    use std::process::Command;
    let action = match cmd {
        SpotifyCommand::Previous => "previous track",
        SpotifyCommand::PlayPause => "playpause",
        SpotifyCommand::Next => "next track",
    };
    let script = format!(
        r#"if application "Spotify" is running then tell application "Spotify" to {action}"#
    );
    let _ = Command::new("/usr/bin/osascript")
        .args(["-e", &script])
        .status();
}

#[cfg(all(target_os = "windows", not(test)))]
mod win_spotify {
    use std::ffi::c_void;

    use super::{SpotifyCommand, SpotifyTrackState};

    const WM_APPCOMMAND: u32 = 0x0319;
    const APPCOMMAND_MEDIA_NEXTTRACK: isize = 11 << 16;
    const APPCOMMAND_MEDIA_PREVIOUSTRACK: isize = 12 << 16;
    const APPCOMMAND_MEDIA_PLAY_PAUSE: isize = 14 << 16;

    type EnumWindowsProc = unsafe extern "system" fn(*mut c_void, isize) -> i32;

    #[link(name = "user32")]
    unsafe extern "system" {
        fn EnumWindows(lp_enum_func: EnumWindowsProc, lparam: isize) -> i32;
        fn GetWindowTextW(hwnd: *mut c_void, lp_string: *mut u16, n_max_count: i32) -> i32;
        fn GetClassNameW(hwnd: *mut c_void, lp_class_name: *mut u16, n_max_count: i32) -> i32;
        fn IsWindowVisible(hwnd: *mut c_void) -> i32;
        fn SendMessageW(hwnd: *mut c_void, msg: u32, wparam: usize, lparam: isize) -> isize;
    }

    struct FoundSpotify {
        hwnd: *mut c_void,
        title: String,
    }

    unsafe extern "system" fn enum_cb(hwnd: *mut c_void, lparam: isize) -> i32 {
        if hwnd.is_null() || lparam == 0 {
            return 1;
        }
        unsafe {
            if IsWindowVisible(hwnd) == 0 {
                return 1;
            }
            let mut cls = [0u16; 64];
            let clen = GetClassNameW(hwnd, cls.as_mut_ptr(), cls.len() as i32);
            if clen <= 0 {
                return 1;
            }
            let cls_str = String::from_utf16_lossy(&cls[..clen as usize]);
            if !cls_str.starts_with("Chrome_WidgetWin_") {
                return 1;
            }
            let mut buf = [0u16; 256];
            let tlen = GetWindowTextW(hwnd, buf.as_mut_ptr(), buf.len() as i32);
            if tlen <= 0 {
                return 1;
            }
            let title = String::from_utf16_lossy(&buf[..tlen as usize]);
            if title == "Spotify" || title == "Spotify Free" || title == "Spotify Premium" {
                let out = &mut *(lparam as *mut FoundSpotify);
                out.hwnd = hwnd;
                out.title = title;
                return 0;
            }
            if title.contains(" - ") && !title.contains("Discord") && !title.contains("Chrome") {
                let out = &mut *(lparam as *mut FoundSpotify);
                if out.hwnd.is_null() {
                    out.hwnd = hwnd;
                    out.title = title;
                }
            }
        }
        1
    }

    fn find_window() -> FoundSpotify {
        let mut found = FoundSpotify {
            hwnd: std::ptr::null_mut(),
            title: String::new(),
        };
        unsafe {
            EnumWindows(enum_cb, (&raw mut found) as isize);
        }
        found
    }

    pub fn poll() -> Option<SpotifyTrackState> {
        let found = find_window();
        if found.hwnd.is_null() || found.title.is_empty() {
            return None;
        }
        if found.title.starts_with("Spotify") {
            return Some(SpotifyTrackState {
                title: "Paused".to_owned(),
                artist: "Spotify".to_owned(),
                is_playing: false,
                ..Default::default()
            });
        }
        let (artist, title) = found.title.split_once(" - ")?;
        Some(SpotifyTrackState {
            title: title.trim().to_owned(),
            artist: artist.trim().to_owned(),
            is_playing: true,
            ..Default::default()
        })
    }

    pub fn send(cmd: SpotifyCommand) {
        let found = find_window();
        if found.hwnd.is_null() {
            return;
        }
        let lparam = match cmd {
            SpotifyCommand::Previous => APPCOMMAND_MEDIA_PREVIOUSTRACK,
            SpotifyCommand::PlayPause => APPCOMMAND_MEDIA_PLAY_PAUSE,
            SpotifyCommand::Next => APPCOMMAND_MEDIA_NEXTTRACK,
        };
        unsafe {
            let _ = SendMessageW(found.hwnd, WM_APPCOMMAND, 0, lparam);
        }
    }
}

#[cfg(all(target_os = "windows", not(test)))]
fn poll_os_spotify() -> Option<SpotifyTrackState> {
    win_spotify::poll()
}

#[cfg(all(target_os = "windows", not(test)))]
fn send_os_command(cmd: SpotifyCommand) {
    win_spotify::send(cmd);
}

#[cfg(all(not(any(target_os = "macos", target_os = "windows")), not(test)))]
fn poll_os_spotify() -> Option<SpotifyTrackState> {
    None
}

#[cfg(all(not(any(target_os = "macos", target_os = "windows")), not(test)))]
fn send_os_command(_cmd: SpotifyCommand) {}
