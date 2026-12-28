use super::*;
use std::cell::RefCell;
use std::rc::Rc;

fn pipeline(duration_ns: Option<u64>) -> (Pipeline, Rc<RefCell<SimulatedBackend>>) {
    let backend = Rc::new(RefCell::new(SimulatedBackend::new(duration_ns)));
    let shared = Rc::clone(&backend);
    let proxy = Box::new(SharedBackend(backend));
    (Pipeline::new(proxy, "/home/user"), shared)
}

struct SharedBackend(Rc<RefCell<SimulatedBackend>>);

impl PlaybackBackend for SharedBackend {
    fn load(&mut self, uri: &str) -> Result<(), String> {
        self.0.borrow_mut().load(uri)
    }
    fn set_playing(&mut self, playing: bool) {
        self.0.borrow_mut().set_playing(playing);
    }
    fn stop(&mut self) {
        self.0.borrow_mut().stop();
    }
    fn seek(&mut self, position_ns: u64, rate: f64) {
        self.0.borrow_mut().seek(position_ns, rate);
    }
    fn set_volume(&mut self, volume: f64) {
        self.0.borrow_mut().set_volume(volume);
    }
    fn set_mute(&mut self, muted: bool) {
        self.0.borrow_mut().set_mute(muted);
    }
    fn query_position_ns(&self) -> Option<u64> {
        self.0.borrow().query_position_ns()
    }
    fn query_duration_ns(&self) -> Option<u64> {
        self.0.borrow().query_duration_ns()
    }
    fn poll(&mut self) -> Vec<BackendEvent> {
        self.0.borrow_mut().poll()
    }
    fn shutdown(&mut self) {
        self.0.borrow_mut().shutdown();
    }
}

#[test]
fn poll_period_clamps_to_the_minimum_and_reads_config() {
    let store = tinshell_config::ConfigStore::new(
        "/nonexistent/media.json",
        crate::config::schema(),
        crate::config::defaults(),
    );
    assert_eq!(PipelineConfig::from_store(&store).poll_interval_ms, 1000.0);
    assert_eq!(PipelineConfig::new(100.0).poll_interval_ms, 250.0);
    assert_eq!(
        PipelineConfig::new(f64::NAN).poll_interval_ms,
        DEFAULT_POLL_MS
    );
    assert!(GST_DECODER_RANK.contains("nvh264dec:0"));
    assert_eq!(PIPELINE_FACTORY, "playbin3");
    assert_eq!(VIDEO_SINK_FACTORY, "appsink");
}

#[test]
fn open_loads_file_uri_sets_playlist_and_reports_status() {
    let (mut pipeline, backend) = pipeline(Some(60_000_000_000));
    let events = Rc::new(RefCell::new(Vec::new()));
    let queue = Rc::clone(&events);
    pipeline.on_event(move |event| queue.borrow_mut().push(event.clone()));
    pipeline.open("/tmp/user/clip.mp4");
    assert_eq!(
        backend.borrow().loads,
        vec!["file:///tmp/user/clip.mp4".to_string()]
    );
    pipeline.pump();
    let status = pipeline.status();
    assert_eq!(status.title, "clip");
    assert_eq!(status.duration, Some(60.0));
    assert_eq!(status.time_pos, Some(0.0));
    assert!(!status.pause);
    assert_eq!(status.playlist.len(), 1);
    assert!(status.playlist[0].current);
    assert!(
        events
            .borrow()
            .iter()
            .any(|event| matches!(event, MediaEvent::Playlist { .. }))
    );
    assert!(pipeline.is_playing());
}

#[test]
fn open_applies_current_volume_and_mute_to_the_fresh_pipeline() {
    let (mut pipeline, backend) = pipeline(Some(60_000_000_000));
    pipeline.set_volume(40.0);
    pipeline.toggle_mute();
    pipeline.open("/tmp/a.mp3");
    pipeline.pump();
    assert!((backend.borrow().volume - 0.4).abs() < 1e-9);
    assert!(backend.borrow().muted);
}

#[test]
fn deferred_restore_keeps_paused_metadata_without_loading_the_backend() {
    let (mut pipeline, backend) = pipeline(Some(60_000_000_000));
    let entry = |filename: &str| PlaylistEntry {
        filename: filename.to_string(),
        title: Some(title_from_path(filename)),
        current: false,
        playing: false,
    };
    pipeline.restore_deferred(RestoreOptions {
        playlist: vec![entry("/tmp/user/a.mp3"), entry("/tmp/user/b.mp3")],
        playlist_pos: 1,
        time_pos: Some(7.5),
        volume: 42.0,
        muted: true,
        rate: 1.5,
    });
    assert!(pipeline.restore_pending());
    assert!(
        backend.borrow().loads.is_empty(),
        "deferred restore must not load the backend on the host loop"
    );
    let status = pipeline.status();
    assert!(status.pause);
    assert!(!pipeline.is_playing());
    assert!((status.time_pos.unwrap() - 7.5).abs() < 1e-6);
    assert!((status.volume - 42.0).abs() < 1e-6);
    assert!(status.mute);
    assert!((status.speed - 1.5).abs() < 1e-6);
    assert_eq!(pipeline.playlist_position(), 1);
    assert!(pipeline.playlist()[1].current);

    pipeline.finish_restore();
    assert!(!pipeline.restore_pending());
    assert_eq!(
        backend.borrow().loads,
        vec!["file:///tmp/user/b.mp3".to_string()]
    );
    assert!(!backend.borrow().playing);
    assert_eq!(backend.borrow().position_ns, 7_500_000_000);
    assert_eq!(backend.borrow().rate, 1.5);
    assert!((backend.borrow().volume - 0.42).abs() < 1e-9);
    assert!(backend.borrow().muted);
    let status = pipeline.status();
    assert!(!pipeline.is_playing());
    assert!(status.pause);
    assert!((status.time_pos.unwrap() - 7.5).abs() < 1e-6);
}

#[test]
fn toggle_pause_seek_volume_mute_and_speed_reach_the_backend() {
    let (mut pipeline, backend) = pipeline(Some(100_000_000_000));
    pipeline.open("https://example.com/live.mp4");
    pipeline.pump();
    assert_eq!(
        backend.borrow().uri.as_deref(),
        Some("https://example.com/live.mp4")
    );
    pipeline.toggle();
    pipeline.pump();
    assert!(!pipeline.is_playing());
    assert!(pipeline.status().pause);
    pipeline.toggle();
    pipeline.pump();
    assert!(pipeline.is_playing());

    pipeline.seek_seconds(12.5);
    assert_eq!(backend.borrow().position_ns, 12_500_000_000);
    pipeline.set_volume(150.0);
    assert_eq!(pipeline.volume(), 100.0);
    pipeline.set_volume(-5.0);
    assert_eq!(pipeline.volume(), 0.0);
    pipeline.toggle_mute();
    assert!(pipeline.muted());
    pipeline.set_speed(1.5);
    assert_eq!(pipeline.rate(), 1.5);
    assert_eq!(backend.borrow().rate, 1.5);

    pipeline.pause();
    pipeline.pump();
    assert!(!pipeline.is_playing());
    pipeline.play();
    pipeline.pump();
    assert!(pipeline.is_playing());
}

#[test]
fn playlist_edits_and_queue_navigation_stamp_current_entry() {
    let (mut pipeline, _backend) = pipeline(Some(10_000_000_000));
    pipeline.open("/tmp/a.mp3");
    pipeline.pump();
    pipeline.append("/tmp/b.mp3");
    pipeline.pump();
    let playlist = pipeline.playlist();
    assert_eq!(playlist.len(), 2);
    assert!(playlist[1].current);
    assert_eq!(pipeline.title(), "b");

    pipeline.prev();
    pipeline.pump();
    assert!(pipeline.playlist()[0].current);
    pipeline.next();
    pipeline.pump();
    assert!(pipeline.playlist()[1].current);

    pipeline.play_index(0);
    pipeline.pump();
    pipeline.remove_index(1);
    assert_eq!(pipeline.playlist().len(), 1);
    assert_eq!(pipeline.playlist()[0].filename, "/tmp/a.mp3");

    pipeline.append("/tmp/c.mp3");
    pipeline.append("/tmp/d.mp3");
    let mut before: Vec<String> = pipeline
        .playlist()
        .into_iter()
        .map(|entry| entry.filename)
        .collect();
    before.sort();
    pipeline.shuffle_with_seed(7);
    let mut after: Vec<String> = pipeline
        .playlist()
        .into_iter()
        .map(|entry| entry.filename)
        .collect();
    after.sort();
    assert_eq!(before, after);
    assert_eq!(pipeline.playlist().len(), 3);

    pipeline.clear_playlist();
    assert!(pipeline.playlist().is_empty());
    assert_eq!(pipeline.title(), "");
    assert!(pipeline.status().pause);
    assert_eq!(pipeline.status().time_pos, Some(0.0));
}

#[test]
fn end_of_stream_advances_or_stops_at_the_queue_end() {
    let (mut pipeline, _backend) = pipeline(Some(10_000_000_000));
    pipeline.open("/tmp/a.mp3");
    pipeline.append("/tmp/b.mp3");
    pipeline.pump();
    pipeline.play_index(0);
    pipeline.pump();
    pipeline.dispatch_backend_event(BackendEvent::EndOfStream);
    pipeline.pump();
    assert!(pipeline.playlist()[1].current);
    pipeline.dispatch_backend_event(BackendEvent::EndOfStream);
    pipeline.pump();
    assert!(pipeline.is_ended());
    assert!(!pipeline.is_playing());
    assert_eq!(pipeline.status().time_pos, Some(0.0));
    pipeline.toggle();
    pipeline.pump();
    assert!(!pipeline.is_ended());
    assert!(pipeline.is_playing());
}

#[test]
fn tags_frames_and_errors_update_status_and_dedupe_art() {
    let (mut pipeline, _backend) = pipeline(Some(10_000_000_000));
    let events = Rc::new(RefCell::new(Vec::new()));
    let queue = Rc::clone(&events);
    pipeline.on_event(move |event| queue.borrow_mut().push(event.clone()));
    pipeline.open("/tmp/a.flac");
    pipeline.pump();
    pipeline.dispatch_backend_event(BackendEvent::Tags(StreamTags {
        title: Some("Real Title".into()),
        artist: Some("Artist".into()),
        album: Some("Album".into()),
        art: Some(Frame::solid(2, 2, [0, 255, 0, 255])),
    }));
    let status = pipeline.status();
    assert_eq!(status.title, "Real Title");
    assert_eq!(status.artist, "Artist");
    assert_eq!(status.album, "Album");
    let art_count = events
        .borrow()
        .iter()
        .filter(|event| matches!(event, MediaEvent::Art(Some(_))))
        .count();
    assert_eq!(art_count, 1);
    pipeline.dispatch_backend_event(BackendEvent::Tags(StreamTags {
        art: Some(Frame::solid(2, 2, [0, 0, 255, 255])),
        ..Default::default()
    }));
    let art_count = events
        .borrow()
        .iter()
        .filter(|event| matches!(event, MediaEvent::Art(Some(_))))
        .count();
    assert_eq!(art_count, 1);

    pipeline.dispatch_backend_event(BackendEvent::VideoFrame(Frame::solid(4, 2, [1, 2, 3, 255])));
    assert_eq!(
        pipeline.frame().map(|frame| (frame.width, frame.height)),
        Some((4, 2))
    );
    pipeline.dispatch_backend_event(BackendEvent::VideoFrame(Frame::solid(0, 2, [0, 0, 0, 0])));
    assert_eq!(pipeline.frame().map(|frame| frame.width), Some(4));

    pipeline.dispatch_backend_event(BackendEvent::Error("boom".into()));
    assert!(!pipeline.is_playing());
    assert!(
        events
            .borrow()
            .iter()
            .any(|event| matches!(event, MediaEvent::Error(message) if message == "boom"))
    );
}

#[test]
fn stale_positions_past_a_known_duration_read_as_unknown() {
    let (mut pipeline, backend) = pipeline(Some(10_000_000_000));
    pipeline.open("/tmp/a.mp3");
    pipeline.pump();
    backend.borrow_mut().position_ns = 15_000_000_000;
    assert_eq!(pipeline.status().time_pos, None);
    assert_eq!(pipeline.status().duration, Some(10.0));
}

#[test]
fn uri_conversion_title_and_time_formatting_match_the_old_helpers() {
    assert_eq!(
        to_uri_with_home("~/Music/a b.mp3", "/tmp/user"),
        "file:///tmp/user/Music/a%20b.mp3"
    );
    assert_eq!(
        to_uri_with_home("https://example.com/a.mp4", "/tmp/user"),
        "https://example.com/a.mp4"
    );
    assert_eq!(title_from_path("/tmp/a.b.mp3"), "a.b");
    assert_eq!(title_from_path("/tmp/.hidden"), ".hidden");
    assert_eq!(format_time(None), "0:00");
    assert_eq!(format_time(Some(125.9)), "2:05");
    assert_eq!(format_time(Some(-4.0)), "0:00");
    assert!(is_stream_url("RTSP://host/stream"));
    assert!(!is_stream_url("/tmp/a.mp4"));
}
