//! Music's enzui-center functions, behind the `center` feature.

use enzui_agent::center::background::{
    BackgroundApp, BackgroundExit, DEFAULT_IDLE_EXIT, Disposition, run as run_background_loop,
};
use enzui_agent::center::task_host::{TaskHost, TaskHostError};
use enzui_agent::center::{
    AppFunction, AppFunctionRegistry, AppMetadata, CenterFailure, CenterHost, CenterOutcome,
    CenterProvision, CenterStatus, CenterTurn, ConnectorEvent, ConsentScope, FunctionRisk,
    FunctionSpec,
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::sync::Arc;
use std::time::{Instant, SystemTime};

use super::*;

pub(crate) const CENTER_APP_ID: &str = "dev.enzim.Music";
pub(crate) const LIST_LIMIT_MAX: usize = 200;

#[derive(Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum PlaybackAction {
    Play,
    Pause,
    Next,
    Previous,
}

#[derive(Debug, PartialEq)]
pub(crate) enum CenterCall {
    SearchTracks { query: Option<String>, limit: usize },
    NowPlaying,
    PlayTrack { track_id: u64 },
    PlaybackControl { action: PlaybackAction },
    QueueTrack { track_id: u64, play_next: bool },
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SearchArgs {
    #[serde(default)]
    query: Option<String>,
    #[serde(default)]
    limit: Option<usize>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TrackArgs {
    track_id: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ControlArgs {
    action: PlaybackAction,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct QueueArgs {
    track_id: u64,
    #[serde(default)]
    play_next: bool,
}

fn object(properties: Value, required: &[&str]) -> Value {
    json!({
        "type": "object",
        "additionalProperties": false,
        "required": required,
        "properties": properties,
    })
}

fn track_schema() -> Value {
    object(
        json!({
            "track_id": {"type": "integer"},
            "title": {"type": "string"},
            "artist": {"type": "string"},
            "album": {"type": "string"},
            "duration_secs": {"type": "number"}
        }),
        &["track_id", "title", "artist", "album", "duration_secs"],
    )
}

pub(crate) fn registry() -> AppFunctionRegistry<CenterCall> {
    let once_or_session = vec![ConsentScope::Once, ConsentScope::Session];
    let search = FunctionSpec::new(
        "search_tracks",
        "List or search tracks",
        "Lists library tracks or searches by title, artist, or album, returning track_ids.",
        object(
            json!({
                "query": {"type": "string", "maxLength": 200},
                "limit": {"type": "integer", "minimum": 1, "maximum": LIST_LIMIT_MAX}
            }),
            &[],
        ),
        object(
            json!({
                "tracks": {"type": "array", "items": track_schema()},
                "total": {"type": "integer"}
            }),
            &["tracks", "total"],
        ),
        FunctionRisk::SensitiveRead,
        once_or_session.clone(),
    );
    let now_playing = FunctionSpec::new(
        "now_playing",
        "Now playing",
        "Reports whether playback is running and which library track is current.",
        object(json!({}), &[]),
        object(
            json!({
                "playing": {"type": "boolean"},
                "track": {"anyOf": [track_schema(), {"type": "null"}]},
                "position_secs": {"type": "number"}
            }),
            &["playing", "track", "position_secs"],
        ),
        FunctionRisk::SensitiveRead,
        once_or_session.clone(),
    );
    let play = FunctionSpec::new(
        "play_track",
        "Play a track",
        "Starts playing the library track with this track_id from search_tracks.",
        object(
            json!({"track_id": {"type": "integer", "minimum": 0}}),
            &["track_id"],
        ),
        object(
            json!({"track_id": {"type": "integer"}, "playing": {"type": "boolean"}}),
            &["track_id", "playing"],
        ),
        FunctionRisk::Mutating,
        once_or_session.clone(),
    );
    let control = FunctionSpec::new(
        "playback_control",
        "Control playback",
        "Controls Music playback: play, pause, next, or previous track.",
        object(
            json!({"action": {"type": "string", "enum": ["play", "pause", "next", "previous"]}}),
            &["action"],
        ),
        object(
            json!({
                "playing": {"type": "boolean"},
                "track": {"anyOf": [track_schema(), {"type": "null"}]}
            }),
            &["playing", "track"],
        ),
        FunctionRisk::Mutating,
        once_or_session.clone(),
    );
    let queue_track = FunctionSpec::new(
        "queue_track",
        "Queue a track",
        "Adds a library track (by track_id from search_tracks) to the queue. Set play_next=true to play next.",
        object(
            json!({
                "track_id": {"type": "integer", "minimum": 0},
                "play_next": {"type": "boolean"}
            }),
            &["track_id"],
        ),
        object(
            json!({
                "track_id": {"type": "integer"},
                "queued": {"type": "boolean"}
            }),
            &["track_id", "queued"],
        ),
        FunctionRisk::Mutating,
        once_or_session,
    );
    AppFunctionRegistry::from_functions(vec![
        AppFunction::typed(control, |args: ControlArgs| CenterCall::PlaybackControl {
            action: args.action,
        })
        .expect("playback_control spec"),
        AppFunction::typed(search, |args: SearchArgs| CenterCall::SearchTracks {
            query: args.query.filter(|q| !q.trim().is_empty()),
            limit: args.limit.unwrap_or(50).clamp(1, LIST_LIMIT_MAX),
        })
        .expect("search_tracks spec"),
        AppFunction::new(now_playing, |_| CenterCall::NowPlaying).expect("now_playing spec"),
        AppFunction::typed(play, |args: TrackArgs| CenterCall::PlayTrack {
            track_id: args.track_id,
        })
        .expect("play_track spec"),
        AppFunction::typed(queue_track, |args: QueueArgs| CenterCall::QueueTrack {
            track_id: args.track_id,
            play_next: args.play_next,
        })
        .expect("queue_track spec"),
    ])
    .expect("the music registry is valid")
}

pub(crate) fn metadata() -> AppMetadata {
    AppMetadata {
        id: CENTER_APP_ID.into(),
        name: "Music".into(),
        description: "Local music library and player".into(),
        version: env!("CARGO_PKG_VERSION").into(),
    }
}

fn track_json(track: &domain::Track) -> Value {
    json!({
        "track_id": track.id,
        "title": track.title,
        "artist": track.artist,
        "album": track.album,
        "duration_secs": track.duration_secs,
    })
}

impl MusicApp {
    pub(crate) fn start_center(&mut self) {
        let Some(provision) = CenterProvision::discover(CENTER_APP_ID) else {
            return;
        };
        match CenterHost::spawn(provision, metadata(), registry()) {
            Ok(host) => self.center = Some(host),
            Err(error) => eprintln!("enzim-music: center connector disabled: {error}"),
        }
    }

    pub(crate) fn center_subscription(&self) -> Subscription<Message> {
        self.center
            .as_ref()
            .map_or_else(Subscription::none, |host| {
                host.subscription(Message::Center)
            })
    }

    pub(crate) fn shutdown_center(&mut self) {
        if let Some(host) = self.center.take() {
            host.shutdown();
        }
    }

    pub(crate) fn center_event(&mut self, event: ConnectorEvent) -> Task<Message> {
        let Some(host) = self.center.as_mut() else {
            return Task::none();
        };
        let CenterTurn::Call(call, request) = host.receive_with_ends(event).turn else {
            return Task::none();
        };
        let (task, outcome) = self.apply_center_call(request);
        if let Some(host) = self.center.as_mut() {
            host.answer(call, outcome);
        }
        task
    }

    fn current_track_json(&self) -> Value {
        self.playback
            .current_track_id
            .and_then(|id| self.library.tracks.get(&id))
            .map_or(Value::Null, track_json)
    }

    fn apply_center_call(&mut self, request: CenterCall) -> (Task<Message>, CenterOutcome) {
        match request {
            CenterCall::SearchTracks { query, limit } => {
                let ids: Vec<u64> = match &query {
                    Some(query) => self.library.search(query).tracks,
                    None => self.library.track_order.clone(),
                };
                let tracks: Vec<Value> = ids
                    .iter()
                    .filter_map(|id| self.library.tracks.get(id))
                    .take(limit)
                    .map(track_json)
                    .collect();
                (
                    Task::none(),
                    Ok(json!({ "tracks": tracks, "total": ids.len() })),
                )
            }
            CenterCall::NowPlaying => (
                Task::none(),
                Ok(json!({
                    "playing": self.playback.playing,
                    "track": self.current_track_json(),
                    "position_secs": self.playback.position_secs,
                })),
            ),
            CenterCall::PlayTrack { track_id } => {
                if !self.library.tracks.contains_key(&track_id) {
                    return (
                        Task::none(),
                        Err(CenterFailure::new("not_found", "no track has that id")),
                    );
                }
                let task = self.update(Message::PlayTrack(track_id));
                let outcome = if self.playback.current_track_id == Some(track_id) {
                    Ok(json!({ "track_id": track_id, "playing": self.playback.playing }))
                } else {
                    Err(CenterFailure::new(
                        "unavailable",
                        "the track could not be started",
                    ))
                };
                (task, outcome)
            }
            CenterCall::PlaybackControl { action } => match action {
                PlaybackAction::Play | PlaybackAction::Pause => {
                    let want = matches!(action, PlaybackAction::Play);
                    if self.playback.current_track_id.is_none()
                        && self.playback.current_stream.is_none()
                    {
                        return (
                            Task::none(),
                            Err(CenterFailure::new(
                                "unavailable",
                                "nothing is loaded to play",
                            )),
                        );
                    }
                    let task = if self.playback.playing == want {
                        Task::none()
                    } else {
                        self.update(Message::TogglePlayPause)
                    };
                    let outcome = if self.playback.playing == want {
                        Ok(json!({ "playing": want, "track": self.current_track_json() }))
                    } else {
                        Err(CenterFailure::new("unavailable", "playback did not change"))
                    };
                    (task, outcome)
                }
                PlaybackAction::Next => {
                    let task = self.update(Message::NextTrack);
                    (
                        task,
                        Ok(json!({
                            "playing": self.playback.playing,
                            "track": self.current_track_json(),
                        })),
                    )
                }
                PlaybackAction::Previous => {
                    let task = self.update(Message::PreviousTrack);
                    (
                        task,
                        Ok(json!({
                            "playing": self.playback.playing,
                            "track": self.current_track_json(),
                        })),
                    )
                }
            },
            CenterCall::QueueTrack {
                track_id,
                play_next,
            } => {
                if !self.library.tracks.contains_key(&track_id) {
                    return (
                        Task::none(),
                        Err(CenterFailure::new("not_found", "no track has that id")),
                    );
                }
                let msg = if play_next {
                    Message::PlayTrackNext(track_id)
                } else {
                    Message::AddTrackToQueue(track_id)
                };
                let task = self.update(msg);
                (task, Ok(json!({ "track_id": track_id, "queued": true })))
            }
        }
    }
}

struct Background {
    app: MusicApp,
    present: bool,
    pending_intents: Vec<enzui_core::activation::ApplicationIntent>,
    tasks: Arc<TaskHost<Message>>,
    #[cfg(test)]
    run_test_query: bool,
    #[cfg(test)]
    test_reply: Option<Result<serde_json::Value, CenterFailure>>,
    #[cfg(test)]
    test_stop_on_track_loaded: bool,
}

impl MusicApp {
    pub(crate) fn background_tasks_subscription(&self) -> Subscription<Message> {
        self.background_tasks
            .as_ref()
            .map_or_else(Subscription::none, |tasks| {
                tasks.subscription(1, |res| res.unwrap_or(Message::BackgroundTaskRefused))
            })
    }

    pub(crate) fn present_task(
        &mut self,
        intents: Vec<enzui_core::activation::ApplicationIntent>,
    ) -> Task<Message> {
        let deferred = self
            .background_tasks
            .as_ref()
            .map_or_else(Task::none, |tasks| tasks.take_deferred());
        let open = self.desktop_intents(intents);
        Task::batch([deferred, open])
    }
}

impl BackgroundApp for Background {
    type Message = Message;

    fn update(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::DesktopWake => {
                if let Some(inst) = self.app.desktop_instance.as_mut() {
                    let (intents, _raise) = inst.drain::<()>(None);
                    if !intents.is_empty() {
                        self.pending_intents.extend(intents);
                        self.present = true;
                    }
                }
                Task::none()
            }
            Message::BackgroundTaskRefused => {
                #[cfg(test)]
                if self.run_test_query && self.test_reply.is_none() {
                    self.run_test_query = false;
                    let (task, reply) = self.app.apply_center_call(CenterCall::SearchTracks {
                        query: Some("Horizon".to_owned()),
                        limit: 10,
                    });
                    self.test_reply = Some(reply);
                    return task;
                }
                Task::none()
            }
            msg => self.app.update(msg),
        }
    }

    fn subscription(&self) -> Subscription<Message> {
        Subscription::batch([
            self.app.center_subscription(),
            self.app
                .desktop_instance
                .as_ref()
                .map_or_else(Subscription::none, |inst| {
                    inst.subscription(|_| Message::DesktopWake)
                }),
            self.tasks
                .subscription(1, |res| res.unwrap_or(Message::BackgroundTaskRefused)),
        ])
    }

    fn disposition(&self) -> Disposition {
        if self.present {
            return Disposition::Present;
        }
        #[cfg(test)]
        if self.test_stop_on_track_loaded
            && !self.app.boot_load_worker_spawned
            && self.app.desktop_paths.is_empty()
            && self.app.playback.current_track(&self.app.library).is_some()
        {
            return Disposition::Exit;
        }
        let live_calls = self.app.center.as_ref().map_or(0, CenterHost::live_calls);
        if live_calls > 0 || self.tasks.has_work() || self.app.playback.playing {
            return Disposition::Working;
        }
        let Some(host) = self.app.center.as_ref() else {
            return Disposition::Idle;
        };
        match host.status() {
            CenterStatus::Stopped(_) | CenterStatus::Disconnected(_) => Disposition::Exit,
            _ => Disposition::Idle,
        }
    }

    fn wake_at(&self) -> Option<Instant> {
        let deadline = self.app.center.as_ref()?.next_deadline()?;
        let wait = deadline
            .duration_since(SystemTime::now())
            .unwrap_or_default();
        Some(Instant::now() + wait)
    }

    fn wake(&mut self) -> Task<Message> {
        if let Some(host) = self.app.center.as_mut() {
            let _ = host.poll_ended();
        }
        Task::none()
    }

    fn refused(&mut self, _error: TaskHostError) -> Task<Message> {
        Task::none()
    }
}

pub(crate) fn run_background(
    instance: enzui_widgets::single_instance::SingleInstance,
) -> Result<Option<(MusicApp, Vec<enzui_core::activation::ApplicationIntent>)>, String> {
    let tasks =
        Arc::new(TaskHost::spawn().map_err(|error| format!("task host did not start: {error}"))?);
    let (mut app, boot) = MusicApp::boot_persisting();
    app.desktop_instance = Some(instance);
    app.background_tasks = Some(Arc::clone(&tasks));
    match run_background_loop(
        Background {
            app,
            present: false,
            pending_intents: Vec::new(),
            tasks: Arc::clone(&tasks),
            #[cfg(test)]
            run_test_query: false,
            #[cfg(test)]
            test_reply: None,
            #[cfg(test)]
            test_stop_on_track_loaded: false,
        },
        boot,
        &tasks,
        DEFAULT_IDLE_EXIT,
    )
    .map_err(|error| error.to_string())?
    {
        BackgroundExit::Present(bg) => Ok(Some((bg.app, bg.pending_intents))),
        BackgroundExit::Idle(mut bg) | BackgroundExit::Exit(mut bg) => {
            bg.app.shutdown_center();
            Ok(None)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn music_registry_exposes_five_flat_core_controls() {
        let reg = registry();
        for id in [
            "search_tracks",
            "now_playing",
            "play_track",
            "playback_control",
            "queue_track",
        ] {
            let desc = reg.descriptor(id).expect("registered");
            assert!(desc.input_schema.get("oneOf").is_none());
        }
        assert!(reg.descriptor("list_tracks").is_none());
    }

    #[test]
    fn background_worker_delivers_tasks_serves_call_and_exits_on_idle() {
        let tasks = Arc::new(TaskHost::spawn().expect("task host"));
        let (mut app, boot) = MusicApp::boot_persisting();
        app.seed_demo_library();
        let check = Task::perform(async {}, |()| Message::BackgroundTaskRefused);
        let exit = run_background_loop(
            Background {
                app,
                present: false,
                pending_intents: Vec::new(),
                tasks: Arc::clone(&tasks),
                run_test_query: true,
                test_reply: None,
                test_stop_on_track_loaded: false,
            },
            Task::batch([boot, check]),
            &tasks,
            Duration::from_millis(80),
        )
        .expect("background loop");
        let BackgroundExit::Idle(bg) = exit else {
            panic!("expected BackgroundExit::Idle");
        };
        let reply = bg
            .test_reply
            .expect("call delivered via task subscription")
            .expect("search_tracks succeeded");
        let tracks = reply["tracks"].as_array().expect("tracks array");
        assert!(!tracks.is_empty(), "seeded tracks must be returned");
        assert!(tracks.iter().any(|t| t["artist"] == "Horizon Collective"));
        assert!(!tasks.has_work());
    }

    #[test]
    fn handoff_carries_task_host_settles_boot_and_opens_forwarded_track() {
        let root = std::env::temp_dir().join(format!(
            "enzim-music-handoff-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("create temp dir");
        // Minimal valid 44-byte silent PCM WAV (16-bit mono 8000 Hz, 4 samples).
        let wav_path = root.join("handoff_song.wav");
        let mut wav = Vec::new();
        wav.extend_from_slice(b"RIFF");
        wav.extend_from_slice(&44u32.to_le_bytes());
        wav.extend_from_slice(b"WAVEfmt ");
        wav.extend_from_slice(&16u32.to_le_bytes());
        wav.extend_from_slice(&1u16.to_le_bytes());
        wav.extend_from_slice(&1u16.to_le_bytes());
        wav.extend_from_slice(&8000u32.to_le_bytes());
        wav.extend_from_slice(&16000u32.to_le_bytes());
        wav.extend_from_slice(&2u16.to_le_bytes());
        wav.extend_from_slice(&16u16.to_le_bytes());
        wav.extend_from_slice(b"data");
        wav.extend_from_slice(&8u32.to_le_bytes());
        wav.extend_from_slice(&[0u8; 8]);
        std::fs::write(&wav_path, &wav).expect("write wav");
        let song_uri = url::Url::from_file_path(&wav_path)
            .expect("file uri")
            .to_string();

        let tasks = Arc::new(TaskHost::spawn().expect("task host"));
        let (mut app, boot) = MusicApp::boot_persisting();
        app.background_tasks = Some(Arc::clone(&tasks));
        // Present immediately while boot_persisting is still in flight.
        let exit = run_background_loop(
            Background {
                app,
                present: true,
                pending_intents: vec![enzui_core::activation::ApplicationIntent::Open(vec![
                    song_uri,
                ])],
                tasks: Arc::clone(&tasks),
                run_test_query: false,
                test_reply: None,
                test_stop_on_track_loaded: false,
            },
            boot,
            &tasks,
            Duration::from_millis(80),
        )
        .expect("background loop");
        let BackgroundExit::Present(mut bg) = exit else {
            panic!("expected BackgroundExit::Present");
        };
        let present_task = bg.app.present_task(bg.pending_intents);
        let settled = run_background_loop(
            Background {
                app: bg.app,
                present: false,
                pending_intents: Vec::new(),
                tasks: Arc::clone(&tasks),
                run_test_query: false,
                test_reply: None,
                test_stop_on_track_loaded: true,
            },
            present_task,
            &tasks,
            Duration::from_millis(120),
        )
        .expect("presented drain");
        let (BackgroundExit::Exit(final_bg) | BackgroundExit::Idle(final_bg)) = settled else {
            panic!("expected BackgroundExit::Exit or Idle");
        };
        assert!(
            !final_bg.app.boot_load_worker_spawned,
            "BootStateSettled must be delivered across handoff"
        );
        assert!(
            final_bg.app.desktop_paths.is_empty(),
            "queued desktop_paths must be pumped once boot settles"
        );
        assert!(
            final_bg
                .app
                .library
                .tracks
                .values()
                .any(|t| t.path == wav_path)
                || final_bg
                    .app
                    .playback
                    .current_track(&final_bg.app.library)
                    .is_some(),
            "forwarded audio file must be opened and loaded"
        );
        let _ = std::fs::remove_dir_all(&root);
    }
}
