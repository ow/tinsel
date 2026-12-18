//! Rolling host-side observations. UDP cannot confirm reception or display.
//! Independent from state broadcasts and the first-20-seconds startup report.
use serde::Serialize;
use std::{
    collections::VecDeque,
    sync::{Arc, LazyLock, Mutex},
    time::{Duration, Instant},
};

const FRAME_LIMIT: usize = 7_200; // 120 s even at 60 fps
const EVENT_LIMIT: usize = 128;

// One wall-clock sample for the process, not a clock read on every frame.
// The signed offset also handles requests that predate the first observation.
static CLOCK: LazyLock<(Instant, i64)> =
    LazyLock::new(|| (Instant::now(), chrono::Utc::now().timestamp_micros()));

fn utc_us(at: Instant) -> i64 {
    let (anchor, unix) = *CLOCK;
    unix + at.saturating_duration_since(anchor).as_micros() as i64
        - anchor.saturating_duration_since(at).as_micros() as i64
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Outcome {
    NoToken,
    NoSocket,
    Sent,
    Failed,
}

#[derive(Clone, Copy, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Send {
    pub outcome: Outcome,
    pub packets_expected: usize,
    pub packets_sent: usize,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct Frame {
    // Start of tick; completion is atUs + renderUs + outputUs.
    at_us: i64,
    target_us: u64,
    interval_us: Option<u64>,
    render_us: u64,
    output_us: u64,
    lateness_us: u64,
    local_send_gap_us: Option<u64>,
    #[serde(flatten)]
    send: Send,
    mean_level: f32,
    mean_change: Option<f32>,
    peak_change: Option<u8>,
}

#[derive(Clone, Copy, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Entry {
    pub index: usize,
    pub started_at_ms: i64,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct Change {
    at_us: i64,
    requested_at_us: i64,
    fixture: String,
    effect: String,
    power: bool,
    playlist: Option<String>,
    entry: Option<Entry>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct Request {
    at_us: i64,
    phase: &'static str,
    duration_us: u64,
    error: Option<&'static str>,
}

#[derive(Default, Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Timeline {
    controller: String,
    captured_at_us: i64,
    changes: VecDeque<Change>,
    control: VecDeque<Request>,
    frames: VecDeque<Frame>,
}

#[derive(Default, Debug, Clone)]
pub struct Recorder(Arc<Mutex<Timeline>>);

fn append<T>(buffer: &mut VecDeque<T>, value: T, limit: usize) {
    if buffer.len() == limit {
        buffer.pop_front();
    }
    buffer.push_back(value);
}

impl Recorder {
    pub fn change(
        &self,
        at: Instant,
        fixture: &str,
        state: &crate::model::FixtureState,
        entry: Option<Entry>,
    ) {
        let change = Change {
            at_us: utc_us(Instant::now()),
            requested_at_us: utc_us(at),
            fixture: fixture.into(),
            effect: state.look.script_id.clone(),
            power: state.power,
            playlist: state.playlist_id.clone(),
            entry,
        };
        append(&mut self.0.lock().unwrap().changes, change, EVENT_LIMIT);
    }

    pub fn control(&self, phase: &'static str, start: Instant, error: Option<&str>) {
        let request = Request {
            at_us: utc_us(start),
            phase,
            duration_us: start.elapsed().as_micros() as u64,
            // Never persist a URL, response body, token or raw network error.
            error: error.map(|e| {
                let e = e.to_ascii_lowercase();
                if e.contains("timeout") || e.contains("timed out") {
                    "timeout"
                } else if e.starts_with("401") {
                    "unauthorized"
                } else if e.contains("connect") {
                    "connection"
                } else {
                    "response"
                }
            }),
        };
        append(&mut self.0.lock().unwrap().control, request, EVENT_LIMIT);
    }

    pub fn snapshot(&self, controller: String) -> Timeline {
        // Copy bounded records only. Release before serialization or any I/O.
        let mut snapshot = self.0.lock().unwrap().clone();
        snapshot.controller = controller;
        snapshot.captured_at_us = utc_us(Instant::now());
        snapshot
    }
}

/// Render-thread-only scratch. No pixels enter the recorder. One previous
/// frame is reused for deltas of the *encoded*, brightness-adjusted output.
#[derive(Default)]
pub struct Monitor {
    previous: Vec<u8>,
    last_tick: Option<Instant>,
    last_send: Option<Instant>,
}

pub struct Timing {
    pub tick: Instant,
    pub period: Duration,
    pub lateness: Duration,
    pub rendered: Instant,
    pub finished: Instant,
}

impl Monitor {
    pub fn pause(&mut self) {
        self.previous.clear();
        self.last_tick = None;
        self.last_send = None;
    }

    pub fn record(&mut self, recorder: &Recorder, timing: Timing, send: Send, bytes: &mut Vec<u8>) {
        let Timing {
            tick,
            period,
            lateness,
            rendered,
            finished,
        } = timing;
        let interval = |a: Instant, b: Instant| a.saturating_duration_since(b).as_micros() as u64;
        let count = bytes.len().max(1) as f32;
        let mean_level = bytes.iter().map(|&v| v as u64).sum::<u64>() as f32 / count;
        let delta = (!bytes.is_empty() && bytes.len() == self.previous.len()).then(|| {
            let (total, peak) = bytes
                .iter()
                .zip(&self.previous)
                .map(|(a, b)| a.abs_diff(*b))
                .fold((0u64, 0), |(sum, peak), d| (sum + d as u64, peak.max(d)));
            (total as f32 / count, peak)
        });
        std::mem::swap(bytes, &mut self.previous);
        let frame = Frame {
            at_us: utc_us(tick),
            target_us: period.as_micros() as u64,
            interval_us: self.last_tick.replace(tick).map(|t| interval(tick, t)),
            render_us: interval(rendered, tick),
            output_us: interval(finished, rendered),
            lateness_us: lateness.as_micros() as u64,
            local_send_gap_us: if send.outcome == Outcome::Sent {
                self.last_send
                    .replace(finished)
                    .map(|t| interval(finished, t))
            } else {
                None
            },
            send,
            mean_level,
            mean_change: delta.map(|d| d.0),
            peak_change: delta.map(|d| d.1),
        };
        append(&mut recorder.0.lock().unwrap().frames, frame, FRAME_LIMIT);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn captures_ongoing_stall_and_partial_send_without_exposing_pixels() {
        let log = Recorder::default();
        let mut monitor = Monitor::default();
        let start = Instant::now();
        let mut record = |ms, value, outcome, packets| {
            let tick = start + Duration::from_millis(ms);
            let timing = Timing {
                tick,
                period: Duration::from_millis(40),
                lateness: Duration::ZERO,
                rendered: tick + Duration::from_millis(1),
                finished: tick + Duration::from_millis(2),
            };
            let send = Send {
                outcome,
                packets_expected: 2,
                packets_sent: packets,
            };
            monitor.record(&log, timing, send, &mut vec![value; 1000]);
        };
        record(0, 3, Outcome::Sent, 2);
        record(25_000, 3, Outcome::Sent, 2);
        record(25_040, 3, Outcome::Failed, 1);
        record(25_191, 100, Outcome::Sent, 2);
        let data = log.snapshot("test".into());
        assert_eq!(data.frames[2].mean_change, Some(0.0));
        assert_eq!(data.frames[2].send.packets_sent, 1);
        assert_eq!(data.frames[2].local_send_gap_us, None);
        let recovered = &data.frames[3];
        assert_eq!(recovered.interval_us, Some(151_000));
        assert_eq!(recovered.local_send_gap_us, Some(191_000));
        assert_eq!(recovered.peak_change, Some(97));
        assert_eq!(recovered.at_us - data.frames[0].at_us, 25_191_000);
        assert!(serde_json::to_string(&data).unwrap().len() < 2000);
    }

    #[test]
    fn bounded_across_effect_changes_and_no_raw_http_errors() {
        let log = Recorder::default();
        let mut monitor = Monitor::default();
        let start = Instant::now();
        for i in 0..FRAME_LIMIT + 8 {
            let tick = start + Duration::from_millis(i as u64 * 40);
            monitor.record(
                &log,
                Timing {
                    tick,
                    period: Duration::from_millis(40),
                    lateness: Duration::ZERO,
                    rendered: tick,
                    finished: tick,
                },
                Send {
                    outcome: Outcome::NoToken,
                    packets_expected: 1,
                    packets_sent: 0,
                },
                &mut vec![0],
            );
        }
        for _ in 0..EVENT_LIMIT + 5 {
            log.control("verify", start, Some("timeout: private credential"));
            log.change(start, "test", &Default::default(), None);
        }
        let data = log.snapshot("test".into());
        assert_eq!(data.frames.len(), FRAME_LIMIT);
        assert_eq!(data.frames[0].at_us, utc_us(start) + 320_000);
        assert_eq!(data.control.len(), EVENT_LIMIT);
        assert_eq!(data.changes.len(), EVENT_LIMIT);
        assert_eq!(data.control[0].error, Some("timeout"));
        assert!(
            !serde_json::to_string(&data.control)
                .unwrap()
                .contains("private")
        );
    }
}
