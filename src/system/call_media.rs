//! Only an incoming call can start an interruption. Keep it through answer,
//! device changes and overlapping calls until the last call has ended.
use std::sync::{
    atomic::{AtomicBool, Ordering},
    OnceLock,
};
use tokio::sync::watch;

static HELD: AtomicBool = AtomicBool::new(false);
static REQUEST: OnceLock<watch::Sender<Option<bool>>> = OnceLock::new();

pub fn held() -> bool {
    HELD.load(Ordering::Acquire)
}

fn should_hold(previous: bool, states: [Option<&str>; 2]) -> bool {
    states
        .into_iter()
        .flatten()
        .any(|s| s == "incoming" || (previous && !matches!(s, "ended" | "incoming-ended" | "")))
}

pub fn update(direct: Option<&str>, group: Option<&str>) {
    let next = should_hold(held(), [direct, group]);
    if HELD.swap(next, Ordering::AcqRel) == next {
        return;
    }
    REQUEST
        .get_or_init(|| {
            let (tx, rx) = watch::channel(Some(false));
            drop(crate::app::spawn_bg(run(
                rx,
                platform::pause,
                platform::resume,
            )));
            tx
        })
        .send_replace(Some(next));
}

pub fn exit_delay_ms(normal: u64) -> u64 {
    if REQUEST.get().is_some_and(|tx| !tx.is_closed()) {
        2600
    } else {
        normal
    }
}

pub async fn shutdown() {
    if let Some(tx) = REQUEST.get().filter(|tx| !tx.is_closed()) {
        HELD.store(false, Ordering::Release);
        tx.send_replace(None);
        let _ = crate::app::spawn_bg(async move {
            // A stopped voice player must not survive its parent process.
            let _ = tokio::task::spawn_blocking(super::sound::stop_preview).await;
            let _ = tokio::time::timeout(std::time::Duration::from_secs(2), tx.closed()).await;
        })
        .await;
    }
}

async fn run<T, P, R>(
    mut rx: watch::Receiver<Option<bool>>,
    mut pause: impl FnMut() -> P,
    mut resume: impl FnMut(T) -> R,
) where
    P: std::future::Future<Output = Option<T>>,
    R: std::future::Future<Output = Option<T>>,
{
    // One worker serializes commands, including hangup during a slow pause.
    let mut paused = None;
    while rx.changed().await.is_ok() {
        let active = *rx.borrow_and_update();
        if active == Some(true) {
            if paused.is_none() {
                paused = pause().await;
            }
        } else {
            if let Some(item) = paused.take() {
                paused = resume(item).await;
            }
            if active.is_none() {
                break;
            }
        }
    }
}

#[cfg(unix)]
async fn command(bin: &str, args: &[&str]) -> Option<String> {
    use std::process::Stdio;
    let mut cmd = tokio::process::Command::new(bin);
    cmd.args(args)
        .kill_on_drop(true)
        .stdin(Stdio::null())
        .stderr(Stdio::null());
    let output = tokio::time::timeout(std::time::Duration::from_secs(2), cmd.output())
        .await
        .ok()?
        .ok()?;
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).trim().to_owned())
}

#[cfg(target_os = "macos")]
mod platform {
    use super::*;
    #[derive(serde::Deserialize, PartialEq, Debug)]
    #[serde(rename_all = "camelCase")]
    pub(super) struct Item {
        bundle_identifier: String,
        process_identifier: u64,
        title: Option<String>,
        artist: Option<String>,
        content_item_identifier: Option<String>,
    }

    #[derive(serde::Deserialize)]
    struct Now {
        playing: bool,
        #[serde(flatten)]
        item: Item,
    }

    async fn control(action: &str) -> Option<String> {
        // Finder launches do not normally inherit Homebrew's PATH.
        for bin in [
            "/opt/homebrew/bin/media-control",
            "/usr/local/bin/media-control",
        ] {
            if tokio::fs::try_exists(bin).await.unwrap_or(false) {
                return command(bin, &[action]).await;
            }
        }
        None
    }
    fn parse(json: &str, playing: bool) -> Option<Item> {
        let now: Now = serde_json::from_str(json).ok()?;
        let item = now.item;
        (now.playing == playing
            && !item.bundle_identifier.is_empty()
            && [
                item.title.as_deref(),
                item.content_item_identifier.as_deref(),
            ]
            .into_iter()
            .flatten()
            .any(|v| !v.is_empty()))
        .then_some(item)
    }
    pub(super) async fn pause() -> Option<Item> {
        let item = parse(&control("get").await?, true)?;
        if !held() {
            return None;
        }
        control("pause").await?;
        Some(item)
    }
    pub(super) async fn resume(item: Item) -> Option<Item> {
        let json = control("get").await?;
        if parse(&json, false).as_ref() == Some(&item) {
            if held() {
                return Some(item);
            }
            control("play").await;
        }
        None
    }
    #[test]
    fn only_restore_same_paused_item() {
        let initial = r#"{"playing":true,"bundleIdentifier":"browser","processIdentifier":1,"title":"video"}"#;
        let paused = initial.replace("true", "false");
        let item = parse(initial, true).unwrap();
        assert!(parse(&paused, true).is_none());
        assert!(parse(initial, false).is_none());
        assert_eq!(parse(&paused, false), Some(item));
        assert_ne!(
            parse(initial, true),
            parse(&paused.replace("video", "other"), false)
        );
        assert!(parse("{}", true).is_none());
    }
}

#[cfg(target_os = "linux")]
mod platform {
    use super::*;
    async fn query(player: &str, field: &str) -> Option<String> {
        command(
            "playerctl",
            &["--player", player, "metadata", "--format", field],
        )
        .await
    }
    async fn current(player: &str, status: &str) -> Option<String> {
        let info = query(player, "{{status}}|{{mpris:trackid}}|{{title}}|{{artist}}").await?;
        let (state, track) = info.split_once('|')?;
        (state == status && !track.trim_matches('|').is_empty()).then(|| track.to_owned())
    }
    pub(super) async fn pause() -> Option<Vec<(String, String)>> {
        let mut items = Vec::new();
        for player in command("playerctl", &["--list-all"]).await?.lines() {
            if !held() {
                break;
            }
            if let Some(track) = current(player, "Playing").await {
                if held()
                    && command("playerctl", &["--player", player, "pause"])
                        .await
                        .is_some()
                {
                    items.push((player.to_owned(), track));
                }
            }
        }
        Some(items)
    }
    pub(super) async fn resume(items: Vec<(String, String)>) -> Option<Vec<(String, String)>> {
        let mut pending = Vec::new();
        for (player, track) in items {
            if current(&player, "Paused").await == Some(track.clone()) {
                if held() {
                    pending.push((player, track));
                } else {
                    command("playerctl", &["--player", &player, "play"]).await;
                }
            }
        }
        (!pending.is_empty()).then_some(pending)
    }
}

#[cfg(target_os = "windows")]
mod platform {
    use super::*;
    use windows::Media::Control::{
        GlobalSystemMediaTransportControlsSession as Session,
        GlobalSystemMediaTransportControlsSessionManager as Manager,
        GlobalSystemMediaTransportControlsSessionPlaybackStatus as Status,
    };
    type Item = (Session, String, String);
    async fn bounded<T>(
        op: impl std::future::IntoFuture<Output = windows::core::Result<T>>,
    ) -> Option<T> {
        tokio::time::timeout(std::time::Duration::from_secs(2), op.into_future())
            .await
            .ok()?
            .ok()
    }
    async fn track(session: &Session) -> Option<(String, String)> {
        let props = bounded(session.TryGetMediaPropertiesAsync().ok()?).await?;
        let title = props.Title().ok()?.to_string();
        let artist = props.Artist().ok()?.to_string();
        (!title.is_empty()).then_some((title, artist))
    }
    pub(super) async fn pause() -> Option<Item> {
        let manager = bounded(Manager::RequestAsync().ok()?).await?;
        let session = manager.GetCurrentSession().ok()?;
        let (title, artist) = track(&session).await?;
        if session.GetPlaybackInfo().ok()?.PlaybackStatus().ok()? != Status::Playing || !held() {
            return None;
        }
        bounded(session.TryPauseAsync().ok()?)
            .await?
            .then_some((session, title, artist))
    }
    pub(super) async fn resume((session, title, artist): Item) -> Option<Item> {
        if track(&session).await == Some((title.clone(), artist.clone()))
            && session
                .GetPlaybackInfo()
                .and_then(|p| p.PlaybackStatus())
                .ok()
                == Some(Status::Paused)
        {
            if held() {
                return Some((session, title, artist));
            }
            bounded(session.TryPlayAsync().ok()?).await;
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn hangup_while_pause_is_pending_resumes_once() {
        let (tx, rx) = watch::channel(Some(false));
        let (ready, mut started) = tokio::sync::mpsc::unbounded_channel();
        let (play, mut played) = tokio::sync::mpsc::unbounded_channel();
        let gate = std::sync::Arc::new(tokio::sync::Notify::new());
        let wait = gate.clone();
        let worker = tokio::spawn(run(
            rx,
            move || {
                ready.send(()).unwrap();
                let wait = wait.clone();
                async move {
                    wait.notified().await;
                    Some(42)
                }
            },
            move |item| {
                play.send(item).unwrap();
                async { None }
            },
        ));
        tx.send_replace(Some(true));
        started.recv().await.unwrap();
        tx.send_replace(Some(false));
        gate.notify_one();
        assert_eq!(played.recv().await, Some(42));
        tx.send_replace(None);
        worker.await.unwrap();
        assert_eq!(played.recv().await, None);
    }

    #[tokio::test]
    async fn interrupted_resume_retains_original_item() {
        let (tx, rx) = watch::channel(Some(false));
        let (steps, mut events) = tokio::sync::mpsc::unbounded_channel();
        let started = steps.clone();
        let mut retry = true;
        let worker = tokio::spawn(run(
            rx,
            move || {
                started.send("pause").unwrap();
                async { Some(42) }
            },
            move |item| {
                assert_eq!(item, 42);
                let interrupted = std::mem::take(&mut retry);
                steps
                    .send(if interrupted { "interrupted" } else { "play" })
                    .unwrap();
                async move { interrupted.then_some(item) }
            },
        ));
        tx.send_replace(Some(true));
        assert_eq!(events.recv().await, Some("pause"));
        tx.send_replace(Some(false));
        assert_eq!(events.recv().await, Some("interrupted"));
        tx.send_replace(Some(true));
        tokio::task::yield_now().await;
        tx.send_replace(Some(false));
        assert_eq!(events.recv().await, Some("play"));
        tx.send_replace(None);
        worker.await.unwrap();
    }

    #[test]
    fn incoming_through_answer_and_hangup() {
        assert!(!should_hold(false, [Some("calling"), None]));
        assert!(should_hold(false, [Some("incoming"), None]));
        for state in ["incoming", "connecting", "connected"] {
            assert!(should_hold(true, [Some(state), None]));
        }
        for state in [None, Some("ended"), Some("incoming-ended")] {
            assert!(!should_hold(true, [state, None]));
        }
    }
    #[test]
    fn group_and_overlapping_calls() {
        assert!(should_hold(false, [None, Some("incoming")]));
        assert!(should_hold(true, [Some("ended"), Some("connected")]));
        assert!(!should_hold(true, [None, None]));
    }
}
