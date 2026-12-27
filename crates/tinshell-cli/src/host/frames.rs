use super::*;

pub(super) struct FrameTarget {
    pub(super) app: String,
    pub(super) window: WindowId,
    pub(super) label: String,
}

pub(super) struct ActiveFrameRun {
    pub(super) target: FrameTarget,
    pub(super) seconds: u64,
    pub(super) started: Instant,
    pub(super) recorder: FrameRecorder,
    pub(super) next_due: Option<Instant>,
    pub(super) frame_period: Option<Duration>,
    pub(super) stall_note: Option<String>,
    pub(super) responder: CommandResponder,
}

impl ActiveFrameRun {
    pub(super) fn record_presented(
        &mut self,
        at: Instant,
        period: Duration,
        render_cost: Duration,
    ) {
        if let FrameRecord::Stalled(delta_us) = self.recorder.record(at) {
            self.stall_note = Some(frame_log::stall_note(delta_us));
        }
        // Start the next repaint early enough that render time does not add to
        // the display period once the instance keeps up.
        self.next_due = Some(at + period.saturating_sub(render_cost));
    }
}

fn select_frame_target(state: &HostState, prefix: &str) -> Option<FrameTarget> {
    for (app, bridge) in &state.window_bridges {
        for window in bridge.window_infos() {
            if !window.configured || (!prefix.is_empty() && !window.label.starts_with(prefix)) {
                continue;
            }
            return Some(FrameTarget {
                app: app.clone(),
                window: window.id,
                label: window.label,
            });
        }
    }
    None
}

pub(super) fn start_debug_frames(
    state: &mut HostState,
    args: &[String],
    responder: &CommandResponder,
) -> Result<(), Reply> {
    let request = frame_log::parse_frame_request(args)
        .map_err(|message| Reply::error(ErrorKind::Usage, message))?;
    let Some(target) = select_frame_target(state, &request.prefix) else {
        let message = if request.prefix.is_empty() {
            "no mapped window to measure".to_string()
        } else {
            format!(
                "no mapped window whose label starts with \"{}\"",
                request.prefix
            )
        };
        return Err(Reply::error(ErrorKind::Unavailable, message));
    };
    state.frame_runs.push(ActiveFrameRun {
        target,
        seconds: request.seconds,
        started: Instant::now(),
        recorder: FrameRecorder::default(),
        next_due: None,
        frame_period: None,
        stall_note: None,
        responder: responder.clone(),
    });
    Ok(())
}

fn finish_frame_run(state: &HostState, run: &ActiveFrameRun, finished_at: Instant) -> Reply {
    let elapsed = finished_at.saturating_duration_since(run.started);
    let intervals = run.recorder.intervals_us();
    let Some(stats) = frame_log::compute_stats(intervals, elapsed) else {
        let note = run
            .stall_note
            .as_deref()
            .unwrap_or(frame_log::NO_FRAME_NOTE);
        return Reply::text(frame_log::report_no_frames(
            &run.target.label,
            elapsed,
            note,
        ));
    };
    let now_ms = tinshell_clipboard::time::now_ms();
    let epoch_secs = now_ms.div_euclid(1000);
    let offset_secs = tinshell_app::localtime::local_offset_seconds(epoch_secs);
    let ts_iso = frame_log::format_iso_local(epoch_secs, offset_secs);
    let row = frame_log::format_row(&ts_iso, &run.target.label, run.seconds, &stats);
    let path = frame_log::results_path(&state.paths);
    let wrote = frame_log::append_tsv(&path, &row).is_ok();
    Reply::text(frame_log::report_with_stats(
        &run.target.label,
        elapsed,
        &stats,
        run.stall_note.as_deref(),
        &path,
        wrote,
    ))
}

pub(super) fn finish_frame_runs(state: &mut HostState, now: Instant) {
    let mut done = Vec::new();
    let mut kept = Vec::new();
    for run in state.frame_runs.drain(..) {
        let deadline = run.started + Duration::from_secs(run.seconds);
        if run.stall_note.is_some() || now >= deadline {
            done.push(run);
        } else {
            kept.push(run);
        }
    }
    state.frame_runs = kept;
    for run in done {
        let reply = finish_frame_run(state, &run, now);
        let _ = run.responder.respond_reply(reply);
    }
}
