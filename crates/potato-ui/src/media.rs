//! Now playing + transport control for any app that reports to Windows' media controls
//! (Spotify, browsers, Apple Music, VLC...): the documented GlobalSystemMediaTransportControls API.
use serde::Serialize;
use windows::Media::Control::{
    GlobalSystemMediaTransportControlsSession as Session,
    GlobalSystemMediaTransportControlsSessionManager as Manager,
    GlobalSystemMediaTransportControlsSessionPlaybackStatus as Status,
};

type Res<T> = Result<T, String>;

fn e(err: windows::core::Error) -> String {
    err.message()
}

#[derive(Serialize, Clone, Debug)]
pub struct MediaItem {
    /// Source app id (the key for `command`).
    pub id: String,
    pub app: String,
    pub title: String,
    pub artist: String,
    pub playing: bool,
}

fn manager() -> Res<Manager> {
    Manager::RequestAsync().map_err(e)?.join().map_err(e)
}

/// "Spotify.exe" / "308046B0AF4A39CB" / "Microsoft.ZuneMusic_8wekyb3d8bbwe!Microsoft.ZuneMusic"
/// -> a readable name.
fn app_name(id: &str) -> String {
    let base = id.split('!').next_back().unwrap_or(id);
    let base = base.strip_suffix(".exe").unwrap_or(base);
    let base = base.rsplit('.').next().unwrap_or(base);
    match base.to_lowercase().as_str() {
        "msedge" => "Microsoft Edge".into(),
        "chrome" => "Google Chrome".into(),
        "zunemusic" => "Media Player".into(),
        "308046b0af4a39cb" => "Firefox".into(),
        _ => crate::winaudio::pretty(base),
    }
}

fn item(s: &Session) -> Option<MediaItem> {
    let id = s.SourceAppUserModelId().ok()?.to_string();
    let props = s.TryGetMediaPropertiesAsync().ok()?.join().ok();
    let playing = s
        .GetPlaybackInfo()
        .and_then(|p| p.PlaybackStatus())
        .is_ok_and(|st| st == Status::Playing);
    Some(MediaItem {
        app: app_name(&id),
        title: props
            .as_ref()
            .and_then(|p| p.Title().ok())
            .map(|t| t.to_string())
            .unwrap_or_default(),
        artist: props
            .as_ref()
            .and_then(|p| p.Artist().ok())
            .map(|t| t.to_string())
            .unwrap_or_default(),
        playing,
        id,
    })
}

/// Media sessions, the one Windows considers current first.
pub fn list() -> Res<Vec<MediaItem>> {
    let m = manager()?;
    let current = m
        .GetCurrentSession()
        .ok()
        .and_then(|s| s.SourceAppUserModelId().ok())
        .map(|h| h.to_string());
    let mut v: Vec<MediaItem> = m
        .GetSessions()
        .map_err(e)?
        .into_iter()
        .filter_map(|s| item(&s))
        .collect();
    v.sort_by_key(|i| Some(&i.id) != current.as_ref());
    Ok(v)
}

/// `cmd`: "play_pause" | "next" | "prev". `id` None = the current session.
pub fn command(id: Option<&str>, cmd: &str) -> Res<()> {
    let m = manager()?;
    let s = match id {
        None => m
            .GetCurrentSession()
            .map_err(|_| "nothing is playing".to_string())?,
        Some(id) => m
            .GetSessions()
            .map_err(e)?
            .into_iter()
            .find(|s| s.SourceAppUserModelId().is_ok_and(|h| h == id))
            .ok_or_else(|| format!("{} is not playing anymore", app_name(id)))?,
    };
    let op = match cmd {
        "play_pause" => s.TryTogglePlayPauseAsync(),
        "next" => s.TrySkipNextAsync(),
        "prev" => s.TrySkipPreviousAsync(),
        _ => return Err(format!("unknown media command {cmd:?}")),
    };
    match op.map_err(e)?.join().map_err(e)? {
        true => Ok(()),
        false => Err(format!(
            "{} refused the command",
            app_name(
                &s.SourceAppUserModelId()
                    .map(|h| h.to_string())
                    .unwrap_or_default()
            )
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names() {
        assert_eq!(app_name("Spotify.exe"), "Spotify");
        assert_eq!(
            app_name("Microsoft.ZuneMusic_8wekyb3d8bbwe!Microsoft.ZuneMusic"),
            "Media Player"
        );
        assert_eq!(app_name("MSEdge"), "Microsoft Edge");
    }

    /// Read-only on the live system.
    #[test]
    fn lists_sessions() {
        list().unwrap();
    }
}
