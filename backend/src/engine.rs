//! The render engine: one thread per enabled device renders its fixtures'
//! looks and transitions in JavaScript and streams the frames over UDP. A
//! second thread per device does the slow HTTP work (authentication, modes,
//! movie uploads) so it never delays a frame.

use crate::{
    color,
    device::{self, Client},
    layout,
    model::{
        Device, DeviceKind, Fixture, FixtureState, Look, ScriptKind, ScriptSource, Slot,
        TransitionChoice, TransitionSpec, Transitions,
    },
    playback::{self, Outcome as TwinklySend},
    script::{Rgb, Scripts},
};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    sync::{
        Arc, Condvar, Mutex, RwLock,
        mpsc::{self, RecvTimeoutError},
    },
    thread,
    time::{Duration, Instant},
};
use tokio::sync::broadcast;

pub type ScriptLookup = Arc<dyn Fn(&str) -> Option<ScriptSource> + Send + Sync>;

/// The transitions for all lights, read each time a light that follows them
/// changes, so edits apply right away.
pub type SharedTransitions = Arc<RwLock<Transitions>>;

/// How a state change is shown.
#[derive(Clone, Debug)]
pub enum Transition {
    /// One of the fixture's on/off/change transitions (its own list, or the
    /// one for all lights).
    Auto,
    /// Like `Auto`, but a change of look uses one of these (a playlist's own
    /// transitions) when there are any.
    Change(TransitionChoice),
    Instant,
    Spec(TransitionSpec),
}

// A handful of these are sent per change; their size doesn't matter.
/// Temporary highlight on a device's LEDs (for identifying a string or finding
/// a split boundary).
#[derive(Clone, Copy, Debug)]
pub struct IdentifySpec {
    pub start: usize,
    pub count: usize,
    pub color: [f32; 3],
    pub duration: Duration,
}

#[allow(clippy::large_enum_variant)]
pub enum Command {
    Configure(Device, Vec<Fixture>),
    Apply {
        fixture: String,
        requested_at: Instant,
        entry: Option<playback::Entry>,
        state: FixtureState,
        transition: Transition,
        /// Brightness changes ramp over this long.
        brightness_ms: Option<u32>,
        /// An unsaved script to show instead of the look's saved one.
        draft: Option<ScriptSource>,
    },
    /// Lights `count` LEDs from `start` (device order) in `color` and dims the rest.
    Identify(Option<IdentifySpec>),
    /// Shows exactly these colours (one per LED in device order, the bytes
    /// as sent) in place of the lights' looks, while a map is scanned;
    /// `None` hands the string back. Lapses by itself when not repeated.
    Paint(Option<Vec<[u8; 3]>>),
    /// A saved script changed; looks using it switch to the new version.
    ScriptChanged(String),
    ClearMovies,
    Stop,
}

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceStatus {
    pub online: bool,
    pub mode: Option<String>,
    /// `idle`, `live` or `movie`.
    pub output: String,
    pub fps: f32,
    pub local_fps: Option<f32>,
    #[serde(skip)]
    recorder: Option<playback::Recorder>,
    #[serde(skip)]
    stream_period: Option<Duration>,
    pub late_frames: u64,
    pub startup: Option<StartupStats>,
    pub error: Option<String>,
    pub movie: Option<String>,
    pub fixture_errors: HashMap<String, String>,
    pub gestalt: Option<device::Gestalt>,
}

const STARTUP_WINDOW: Duration = Duration::from_secs(20);

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StartupStats {
    /// Shared server-monotonic origin. Equal values identify the same action.
    start_tick_ms: u64,
    first_local_send_ms: Option<u64>,
    attempted_frames: u32,
    locally_sent_frames: u32,
    not_ready_frames: u32,
    failed_frames: u32,
    late_frames: u32,
    elapsed_ms: u64,
}

impl StartupStats {
    fn record(&mut self, elapsed: Duration, late: bool, send: TwinklySend) {
        self.elapsed_ms = elapsed.as_millis() as u64;
        self.attempted_frames += 1;
        self.late_frames += u32::from(late);
        match send {
            TwinklySend::NoToken | TwinklySend::NoSocket => self.not_ready_frames += 1,
            TwinklySend::Sent => {
                self.locally_sent_frames += 1;
                self.first_local_send_ms.get_or_insert(self.elapsed_ms);
            }
            TwinklySend::Failed => self.failed_frames += 1,
        }
    }
}

/// A fixture's current colours (brightness applied, before gamma), for the UI.
#[derive(Clone, Debug)]
pub struct Frame {
    pub fixture: String,
    pub rgb: Vec<u8>,
}

struct Handle {
    tx: mpsc::Sender<Command>,
    thread: Option<thread::JoinHandle<()>>,
}

pub struct Engine {
    workers: Mutex<HashMap<String, Handle>>,
    playback_starts: Mutex<VecDeque<(String, Instant)>>,
    pub status: Arc<RwLock<HashMap<String, DeviceStatus>>>,
    frames: broadcast::Sender<Arc<Frame>>,
    lookup: ScriptLookup,
    transitions: SharedTransitions,
}

impl Engine {
    pub fn new(lookup: ScriptLookup, transitions: Transitions) -> Self {
        Self {
            workers: Mutex::new(HashMap::new()),
            playback_starts: Mutex::new(VecDeque::new()),
            status: Arc::new(RwLock::new(HashMap::new())),
            frames: broadcast::channel(256).0,
            lookup,
            transitions: Arc::new(RwLock::new(transitions)),
        }
    }

    /// A client-generated ID links the requests of one multi-light action.
    /// Timestamp the first request on the server, never trust client clocks.
    pub fn playback_start(&self, batch: Option<&str>) -> Instant {
        let now = Instant::now();
        let Some(batch) = batch
            .filter(|id| id.len() == 36 && id.bytes().all(|b| b == b'-' || b.is_ascii_hexdigit()))
        else {
            return now;
        };
        let mut starts = self.playback_starts.lock().unwrap();
        starts.retain(|(_, start)| now.saturating_duration_since(*start) < STARTUP_WINDOW);
        if let Some((_, start)) = starts.iter().find(|(id, _)| id == batch) {
            return *start;
        }
        if starts.len() == 32 {
            starts.pop_front();
        }
        starts.push_back((batch.to_owned(), now));
        now
    }

    /// Replaces the transitions for all lights.
    pub fn set_transitions(&self, transitions: Transitions) {
        *self.transitions.write().unwrap() = transitions;
    }

    #[cfg(test)]
    pub fn transitions(&self) -> Transitions {
        self.transitions.read().unwrap().clone()
    }

    pub fn recorder(&self, device: &str) -> Option<playback::Recorder> {
        self.status.read().ok()?.get(device)?.recorder.clone()
    }

    pub fn subscribe(&self) -> broadcast::Receiver<Arc<Frame>> {
        self.frames.subscribe()
    }

    /// Starts, reconfigures or (when disabled) stops a device's worker.
    pub fn configure(&self, device: Device, fixtures: Vec<Fixture>) {
        let mut workers = self.workers.lock().unwrap();
        if !device.enabled {
            if let Some(mut h) = workers.remove(&device.id) {
                let _ = h.tx.send(Command::Stop);
                if let Some(t) = h.thread.take() {
                    let _ = t.join();
                }
            }
            self.status.write().unwrap().remove(&device.id);
            return;
        }
        if let Some(h) = workers.get(&device.id)
            && h.tx
                .send(Command::Configure(device.clone(), fixtures.clone()))
                .is_ok()
        {
            return;
        }
        let (tx, rx) = mpsc::channel();
        let id = device.id.clone();
        let status = self.status.clone();
        let frames = self.frames.clone();
        let lookup = self.lookup.clone();
        let transitions = self.transitions.clone();
        let thread = thread::Builder::new()
            .name(format!("render-{id}"))
            .spawn(move || run_worker(device, fixtures, rx, status, frames, lookup, transitions))
            .expect("spawning a render thread");
        workers.insert(
            id,
            Handle {
                tx,
                thread: Some(thread),
            },
        );
    }

    pub fn remove(&self, device_id: &str) {
        if let Some(mut h) = self.workers.lock().unwrap().remove(device_id) {
            let _ = h.tx.send(Command::Stop);
            if let Some(t) = h.thread.take() {
                let _ = t.join();
            }
        }
        self.status.write().unwrap().remove(device_id);
    }

    pub fn send(&self, device_id: &str, command: Command) {
        if let Some(h) = self.workers.lock().unwrap().get(device_id) {
            let _ = h.tx.send(command);
        }
    }

    pub fn broadcast_script_change(&self, script_id: &str) {
        for h in self.workers.lock().unwrap().values() {
            let _ = h.tx.send(Command::ScriptChanged(script_id.into()));
        }
    }

    pub fn shutdown(&self) {
        let ids: Vec<String> = self.workers.lock().unwrap().keys().cloned().collect();
        for id in ids {
            self.remove(&id);
        }
    }
}

// ---------------------------------------------------------------------------
// Control thread: HTTP side of a device.

#[derive(Clone, Debug, PartialEq)]
enum Desired {
    /// Leave the device alone (nothing has asked for anything yet).
    Untouched,
    Off,
    Live,
    Movie {
        id: u32,
        brightness: u8,
    },
}

struct Upload {
    unique_id: String,
    name: String,
    frames: usize,
    fps: u32,
    data: Vec<u8>,
}

#[derive(Default)]
struct ControlState {
    desired: Option<Desired>,
    generation: u64,
    /// An explicit mode request, distinct from non-mutating configuration updates.
    desired_generation: u64,
    device: Option<Device>,
    upload: Option<Upload>,
    clear_movies: bool,
    stop: bool,
}

struct Control {
    recorder: playback::Recorder,
    state: Mutex<ControlState>,
    wake: Condvar,
    token: Mutex<Option<[u8; 8]>>,
    /// Result of the last upload: the movie id, or why it failed.
    uploaded: Mutex<Option<(String, Result<u32, String>)>>,
    /// Set when starting a movie failed, so the worker streams again.
    movie_failed: Mutex<Option<String>>,
}

impl Control {
    fn update(&self, f: impl FnOnce(&mut ControlState)) {
        let mut state = self.state.lock().unwrap();
        f(&mut state);
        state.generation += 1;
        self.wake.notify_all();
    }

    fn desire(&self, desired: Desired) {
        self.update(|state| {
            state.desired = Some(desired);
            state.desired_generation += 1;
        });
    }
}

fn movie_id_from_hash(data: &[u8]) -> String {
    let h = Sha256::digest(data);
    let hex: String = h.iter().take(16).map(|b| format!("{b:02X}")).collect();
    // Marks the movie as ours: "7717" ("TT") in the third group.
    format!(
        "{}-{}-7717-{}-{}",
        &hex[0..8],
        &hex[8..12],
        &hex[16..20],
        &hex[20..32]
    )
}

const MODE_CHECK_INTERVAL: Duration = Duration::from_secs(5);

/// Power is controller-wide. The engine's output ("idle", "live" or
/// "movie") only describes what Glimmer itself is sending.
fn observe_mode(status: &mut DeviceStatus, observation: Result<&str, &str>) {
    match observation {
        Ok(mode) => {
            status.online = true;
            status.mode = Some(mode.into());
            if status
                .error
                .as_deref()
                .is_some_and(|e| !e.starts_with("script"))
            {
                status.error = None;
            }
        }
        Err(error) => {
            status.online = false;
            status.mode = None;
            status.error = Some(error.into());
        }
    }
}

fn run_control(
    mut device: Device,
    control: Arc<Control>,
    status: Arc<RwLock<HashMap<String, DeviceStatus>>>,
) {
    let mut client = Client::new(&device.ip).recording(control.recorder.clone());
    let mut seen_generation = None;
    let mut seen_desired = 0;
    let mut applied = Desired::Untouched;
    let mut last_mode_check = Instant::now() - Duration::from_secs(60);
    let mut last_gestalt = Instant::now() - Duration::from_secs(600);
    let mut hw_brightness_changed = false;
    let id = device.id.clone();
    let set_status = |f: &dyn Fn(&mut DeviceStatus)| {
        if let Some(s) = status.write().unwrap().get_mut(&id) {
            f(s);
        }
    };
    loop {
        let (desired, upload, clear) = {
            let guard = control.state.lock().unwrap();
            let (mut guard, _) = control
                .wake
                .wait_timeout_while(guard, Duration::from_secs(2), |s| {
                    !s.stop && Some(s.generation) == seen_generation
                })
                .unwrap();
            if guard.stop {
                return;
            }
            seen_generation = Some(guard.generation);
            if guard.desired_generation != seen_desired {
                seen_desired = guard.desired_generation;
                if matches!(applied, Desired::Off | Desired::Live) {
                    applied = Desired::Untouched;
                }
            }
            if let Some(d) = guard.device.take() {
                if d.ip != device.ip {
                    client = Client::new(&d.ip).recording(control.recorder.clone());
                    applied = Desired::Untouched;
                    last_mode_check = Instant::now() - MODE_CHECK_INTERVAL;
                    last_gestalt = Instant::now() - Duration::from_secs(60);
                }
                device = d;
            }
            let clear = std::mem::take(&mut guard.clear_movies);
            (
                guard.desired.clone().unwrap_or(Desired::Untouched),
                guard.upload.take(),
                clear,
            )
        };

        // Reading a mode does not change the light. Check even when Glimmer
        // has never sent a command, or when someone uses the Twinkly app.
        let observed = if last_mode_check.elapsed() >= MODE_CHECK_INTERVAL {
            last_mode_check = Instant::now();
            let mode = client.mode();
            set_status(&|s| observe_mode(s, mode.as_deref().map_err(String::as_str)));
            Some(mode)
        } else {
            None
        };
        if last_gestalt.elapsed() >= Duration::from_secs(60)
            && observed.as_ref().is_some_and(Result::is_ok)
        {
            last_gestalt = Instant::now();
            if let Ok(g) = client.gestalt() {
                set_status(&|s| s.gestalt = Some(g.clone()));
            }
        }

        let result: Result<(), String> = (|| {
            if clear {
                if client.mode()? == "movie" || client.mode()? == "playlist" {
                    client.set_mode("off")?;
                    applied = Desired::Off;
                }
                client.delete_all_movies()?;
            }
            if let Some(upload) = upload {
                let result = (|| {
                    let movies = client.movies()?;
                    if let Some(m) = movies
                        .movies
                        .iter()
                        .find(|m| m.unique_id.eq_ignore_ascii_case(&upload.unique_id))
                    {
                        return Ok(m.id);
                    }
                    let available = movies.available_frames.unwrap_or(u64::MAX);
                    let slots_full = device
                        .info
                        .as_ref()
                        .and_then(|i| i.max_movies)
                        .is_some_and(|max| movies.movies.len() as u64 >= max);
                    if available < upload.frames as u64 || slots_full {
                        if !device.allow_clearing_movies {
                            return Err("the device's movie memory is full; allow clearing it in the device settings".to_string());
                        }
                        client.delete_all_movies()?;
                    }
                    client.upload_movie(
                        &upload.name,
                        &upload.unique_id,
                        device.led_count,
                        upload.frames,
                        upload.fps,
                        device.output.bytes_per_led() == 4,
                        &upload.data,
                    )
                })();
                *control.uploaded.lock().unwrap() = Some((upload.unique_id, result));
            }
            match &desired {
                Desired::Untouched => {}
                Desired::Off => {
                    if applied != Desired::Off {
                        let mode = match &observed {
                            Some(mode) => mode.clone()?,
                            None => client.mode()?,
                        };
                        if mode != "off" {
                            client.set_mode("off")?;
                        }
                        set_status(&|s| observe_mode(s, Ok("off")));
                        applied = Desired::Off;
                    }
                }
                Desired::Live => {
                    let token = client.realtime_token()?;
                    *control.token.lock().unwrap() = Some(token);
                    if hw_brightness_changed {
                        client.set_brightness(100)?;
                        hw_brightness_changed = false;
                    }
                    if applied != Desired::Live || observed.is_some() {
                        last_mode_check = Instant::now();
                        let mode = match &observed {
                            Some(mode) => mode.clone()?,
                            None => client.mode()?,
                        };
                        if mode != "rt" {
                            client.set_mode("rt")?;
                        }
                        set_status(&|s| observe_mode(s, Ok("rt")));
                        applied = Desired::Live;
                    }
                }
                Desired::Movie { id, brightness } => {
                    if applied != desired {
                        let same_movie =
                            matches!(&applied, Desired::Movie { id: old, .. } if old == id);
                        let started = (|| {
                            client.set_brightness(*brightness)?;
                            if !same_movie {
                                client.play_movie(*id)?;
                            }
                            Ok::<_, String>(())
                        })();
                        hw_brightness_changed = true;
                        if let Err(e) = started {
                            *control.movie_failed.lock().unwrap() = Some(e.clone());
                            return Err(e);
                        }
                        set_status(&|s| observe_mode(s, Ok("movie")));
                        applied = desired.clone();
                    }
                }
            }
            Ok(())
        })();
        if let Err(e) = result {
            client.forget_token();
            *control.token.lock().unwrap() = None;
            // Retry everything on the next round. A transport failure is
            // different from a reachable controller refusing a command.
            applied = Desired::Untouched;
            set_status(&|s| {
                let lower = e.to_ascii_lowercase();
                if lower.contains("connect")
                    || lower.contains("timed out")
                    || lower.contains("timeout")
                {
                    observe_mode(s, Err(&e));
                } else {
                    s.error = Some(e.clone());
                }
            });
            thread::sleep(Duration::from_secs(2));
        }
    }
}

/// The LIFX control thread: learn the bulb's serial, keep an eye on it, and
/// switch it on or off as the fixtures ask. Frames themselves go out from
/// the render thread.
fn run_lifx_control(
    mut device: Device,
    control: Arc<Control>,
    status: Arc<RwLock<HashMap<String, DeviceStatus>>>,
    target: Arc<Mutex<Option<[u8; 8]>>>,
) {
    let id = device.id.clone();
    let set_status = |f: &dyn Fn(&mut DeviceStatus)| {
        if let Some(s) = status.write().unwrap().get_mut(&id) {
            f(s);
        }
    };
    let mut client = device::lifx::Client::new(&device.ip).ok();
    let mut seen = 0u64;
    let mut seen_desired = 0;
    let mut applied = Desired::Untouched;
    check_lifx(&mut client, &target, &status, &id);
    let mut last_check = Instant::now();
    loop {
        let (desired, next_device) = {
            let guard = control.state.lock().unwrap();
            let (mut guard, _) = control
                .wake
                .wait_timeout_while(guard, Duration::from_secs(2), |s| {
                    !s.stop && s.generation == seen
                })
                .unwrap();
            if guard.stop {
                return;
            }
            seen = guard.generation;
            if guard.desired_generation != seen_desired {
                seen_desired = guard.desired_generation;
                if matches!(applied, Desired::Off | Desired::Live) {
                    applied = Desired::Untouched;
                }
            }
            (
                guard.desired.clone().unwrap_or(Desired::Untouched),
                guard.device.take(),
            )
        };
        if let Some(next) = next_device {
            if next.ip != device.ip {
                client = device::lifx::Client::new(&next.ip).ok();
                *target.lock().unwrap() = None;
                applied = Desired::Untouched;
                check_lifx(&mut client, &target, &status, &id);
                last_check = Instant::now();
            }
            device = next;
        }
        if last_check.elapsed() >= MODE_CHECK_INTERVAL {
            last_check = Instant::now();
            check_lifx(&mut client, &target, &status, &id);
        }
        let result: Result<(), String> = (|| {
            let Some(client) = client.as_mut() else {
                return Err("no LIFX address".into());
            };
            match &desired {
                Desired::Untouched => Ok(()),
                Desired::Off => {
                    if applied != Desired::Off {
                        client.power(false)?;
                        // The UDP command doesn't carry an acknowledgement.
                        last_check = Instant::now() - MODE_CHECK_INTERVAL;
                        applied = Desired::Off;
                    }
                    Ok(())
                }
                // A LIFX bulb has no stored movies; stream everything.
                Desired::Live | Desired::Movie { .. } => {
                    if applied != Desired::Live {
                        client.power(true)?;
                        last_check = Instant::now() - MODE_CHECK_INTERVAL;
                        applied = Desired::Live;
                    }
                    Ok(())
                }
            }
        })();
        if let Err(e) = result {
            *target.lock().unwrap() = None;
            applied = Desired::Untouched;
            set_status(&|s| observe_mode(s, Err(&e)));
            // Look for the bulb again on the next round.
            last_check = Instant::now() - MODE_CHECK_INTERVAL;
            std::thread::sleep(Duration::from_secs(1));
        }
    }
}

fn check_lifx(
    client: &mut Option<device::lifx::Client>,
    target: &Arc<Mutex<Option<[u8; 8]>>>,
    status: &Arc<RwLock<HashMap<String, DeviceStatus>>>,
    id: &str,
) {
    let set = |f: &dyn Fn(&mut DeviceStatus)| {
        if let Some(s) = status.write().unwrap().get_mut(id) {
            f(s);
        }
    };
    let Some(client) = client.as_mut() else {
        *target.lock().unwrap() = None;
        set(&|s| observe_mode(s, Err("no LIFX address")));
        return;
    };
    // Learn the serial if we don't have one, then query the bulb's real
    // power rather than inferring it from Glimmer's output.
    let needs_target = target.lock().unwrap().is_none();
    let state = (|| {
        if needs_target {
            client.version()?;
        }
        client.state()
    })();
    match state {
        Ok(state) => {
            *target.lock().unwrap() = Some(client.target());
            let mode = if state.power == 0 { "off" } else { "on" };
            set(&|s| observe_mode(s, Ok(mode)));
        }
        Err(e) => {
            *target.lock().unwrap() = None;
            client.set_target([0; 8]);
            set(&|s| observe_mode(s, Err(&e)));
        }
    }
}

// ---------------------------------------------------------------------------
// Render worker.

#[derive(Clone)]
struct Layer {
    instance: String,
    look: Look,
    script: String,
    version: i64,
    started: f64,
    loop_s: Option<f64>,
    /// Runs on the clock all strings share, not from when it was put on.
    synced: bool,
}

/// The time shown by looks on lights that share a mapped space wraps this
/// often, so it stays precise however long the server runs.
const SYNC_WRAP: f64 = 6.0 * 3600.0;

impl Layer {
    /// The effect's time at `now`. Lights sharing a mapped space all read
    /// the same clock, so one effect drawn across several strings moves as
    /// one; a looping effect wraps at a whole number of its loops.
    fn time(&self, now: f64) -> f64 {
        if self.synced {
            let wrap = self
                .loop_s
                .filter(|p| *p > 0.01)
                .map_or(SYNC_WRAP, |p| (SYNC_WRAP / p).floor().max(1.0) * p);
            now.rem_euclid(wrap)
        } else {
            now - self.started
        }
    }
}

/// When the first render thread started: the clock every thread reads.
static EPOCH: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();

/// A scan's colours lapse this long after they were last sent.
const PAINT_LASTS: Duration = Duration::from_secs(120);

enum Source {
    Black,
    Layer(Layer),
    Frozen(Vec<f32>),
}

struct Fade {
    instance: String,
    from: Source,
    started: f64,
    duration: f64,
}

#[derive(Clone, Copy)]
struct Ramp {
    from: f32,
    to: f32,
    started: f64,
    duration: f64,
}

impl Ramp {
    fn value(&self, now: f64) -> f32 {
        if self.duration <= 0.0 || now >= self.started + self.duration {
            return self.to;
        }
        let p = ((now - self.started) / self.duration).clamp(0.0, 1.0) as f32;
        self.from + (self.to - self.from) * p
    }
}

static NO_TRANSITIONS: TransitionChoice = TransitionChoice(Vec::new());

struct FixtureRt {
    cfg: Fixture,
    layout: String,
    /// The positions its instances were made with.
    shape: layout::FixtureLayout,
    points: usize,
    state: FixtureState,
    layer: Option<Layer>,
    fade: Option<Fade>,
    brightness: Ramp,
    out: Vec<f32>,
    a: Vec<f32>,
    b: Vec<f32>,
    /// The transition last picked for turning on, off and changing, so a
    /// slot with several doesn't repeat one straight away.
    picked: [Option<TransitionSpec>; 3],
}

impl FixtureRt {
    fn active(&self) -> bool {
        self.state.power || self.fade.is_some()
    }
    fn device_index(&self, i: usize) -> usize {
        if self.cfg.reversed {
            self.cfg.start + self.cfg.count - 1 - i
        } else {
            self.cfg.start + i
        }
    }
}

enum Output {
    Idle,
    Live,
    /// Waiting for an upload, then for the next loop boundary.
    Baking(Bake),
    Movie(MoviePlayback),
}

struct Bake {
    key: String,
    unique_id: String,
    fps: u32,
    total: usize,
    /// Frames per loop for each fixture index (only powered ones).
    loops: Vec<(usize, usize)>,
    hw: f32,
    data: Vec<u8>,
    done: usize,
    uploaded: Option<u32>,
}

struct MoviePlayback {
    key: String,
    started: f64,
    fps: u32,
    loops: Vec<(usize, usize)>,
    hw: f32,
}

/// A send slot on the shared monotonic epoch, not an offset to animation time.
/// Spread controllers of the same cadence evenly, independent of thread and
/// request order. Different rates naturally drift through each other's slots.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct SendSlot {
    period: Duration,
    phase: Duration,
}

impl SendSlot {
    fn for_stream(
        id: &str,
        period: Duration,
        workers: &HashMap<String, DeviceStatus>,
    ) -> Option<Self> {
        let (mut rank, mut count, mut other) = (0, 1, false);
        for (peer, status) in workers {
            if peer == id || status.stream_period.is_none() {
                continue;
            }
            other = true;
            if status.stream_period == Some(period) {
                count += 1;
                rank += u32::from(peer.as_str() < id);
            }
        }
        other.then(|| Self {
            period,
            phase: period * (2 * rank + 1) / (2 * count),
        })
    }

    fn after(self, epoch: Instant, now: Instant) -> Instant {
        let period = self.period.as_nanos();
        let elapsed = now.duration_since(epoch).as_nanos();
        let wait = period - (elapsed + period - self.phase.as_nanos()) % period;
        now + Duration::from_nanos(wait as u64)
    }
}

/// Keep a group's next deadline across Apply commands, which otherwise
/// request an immediate frame from every worker at once.
#[derive(Default)]
struct SendSchedule {
    scheduled: Option<(SendSlot, Instant)>,
    last_tick: Option<Instant>,
}

impl SendSchedule {
    fn deadline(
        &mut self,
        slot: Option<SendSlot>,
        epoch: Instant,
        now: Instant,
        requested: Instant,
    ) -> Instant {
        let Some(slot) = slot else {
            self.scheduled = None;
            return requested;
        };
        if let Some((current, at)) = self.scheduled
            && current == slot
        {
            return at;
        }
        // Membership or rate changed. Don't double-send at a slot boundary.
        let earliest = self
            .last_tick
            .map_or(now, |last| now.max(last + slot.period / 2));
        let at = slot.after(epoch, earliest);
        self.scheduled = Some((slot, at));
        at
    }

    /// The start of this frame on the shared timeline, before the send offset.
    fn frame_start(&self) -> Option<Instant> {
        self.scheduled.map(|(slot, at)| at - slot.phase)
    }

    fn tick(&mut self, epoch: Instant, now: Instant) -> bool {
        if let Some((slot, at)) = &mut self.scheduled {
            // Allow ordinary timer jitter, but don't emit a stale frame on a
            // shared late wake. Wait for the next assigned slot, never catch up.
            if now.saturating_duration_since(*at) > (slot.period / 2).min(Duration::from_millis(12))
            {
                *at = slot.after(epoch, now);
                return false;
            }
            *at += slot.period;
        }
        self.last_tick = Some(now);
        true
    }
}

struct Worker {
    device: Device,
    fixtures: Vec<FixtureRt>,
    scripts: Scripts,
    /// Registered script keys and their colour slot defaults.
    registered: HashMap<String, Vec<String>>,
    lookup: ScriptLookup,
    transitions: SharedTransitions,
    control: Arc<Control>,
    status: Arc<RwLock<HashMap<String, DeviceStatus>>>,
    frames: broadcast::Sender<Arc<Frame>>,
    clock: Instant,
    serial: u64,
    identify: Option<(IdentifySpec, Instant)>,
    paint: Option<(Vec<[u8; 3]>, Instant)>,
    output: Output,
    last_change: f64,
    startup: Option<(Instant, StartupStats)>,
    failed_bakes: HashSet<String>,
    sender: Option<device::rt::Sender>,
    lifx: Option<device::lifx::Client>,
    lifx_target: Arc<Mutex<Option<[u8; 8]>>>,
    /// The zones last sent, so a still look doesn't stream at the frame rate.
    lifx_last: Option<Vec<device::lifx::Hsbk>>,
    lifx_last_target: [u8; 8],
    frame: Vec<f32>,
    brightness: Vec<f32>,
    bytes: Vec<u8>,
}

fn colors_of(look: &Look, meta_defaults: &[String]) -> Vec<Rgb> {
    let n = look.colors.len().max(meta_defaults.len());
    (0..n)
        .map(|i| {
            look.colors
                .get(i)
                .and_then(|c| color::parse_hex(c))
                .or_else(|| meta_defaults.get(i).and_then(|c| color::parse_hex(c)))
                .unwrap_or([1.0, 1.0, 1.0])
        })
        .collect()
}

fn run_worker(
    device: Device,
    fixtures: Vec<Fixture>,
    rx: mpsc::Receiver<Command>,
    status: Arc<RwLock<HashMap<String, DeviceStatus>>>,
    frames: broadcast::Sender<Arc<Frame>>,
    lookup: ScriptLookup,
    transitions: SharedTransitions,
) {
    let recorder = playback::Recorder::default();
    status.write().unwrap().insert(
        device.id.clone(),
        DeviceStatus {
            recorder: (device.kind == DeviceKind::Twinkly).then(|| recorder.clone()),
            output: "idle".into(),
            ..Default::default()
        },
    );
    let control = Arc::new(Control {
        recorder,
        state: Mutex::new(ControlState::default()),
        wake: Condvar::new(),
        token: Mutex::new(None),
        uploaded: Mutex::new(None),
        movie_failed: Mutex::new(None),
    });
    let lifx_target = Arc::new(Mutex::new(None));
    let control_thread = {
        let (device, control, status, lifx_target) = (
            device.clone(),
            control.clone(),
            status.clone(),
            lifx_target.clone(),
        );
        thread::Builder::new()
            .name(format!("control-{}", device.id))
            .spawn(move || match device.kind {
                DeviceKind::Twinkly => run_control(device, control, status),
                DeviceKind::Lifx => run_lifx_control(device, control, status, lifx_target),
            })
            .expect("spawning a control thread")
    };
    let scripts = match Scripts::new() {
        Ok(s) => s,
        Err(e) => {
            tracing::error!("{}: cannot start the script runtime: {e}", device.id);
            return;
        }
    };
    let lifx = if device.kind == DeviceKind::Lifx {
        device::lifx::Client::new(&device.ip).ok()
    } else {
        None
    };
    let sender = if device.kind == DeviceKind::Twinkly {
        device::rt::Sender::new(&device.ip).ok()
    } else {
        None
    };
    let mut worker = Worker {
        sender,
        lifx,
        lifx_target,
        lifx_last: None,
        lifx_last_target: [0; 8],
        device,
        fixtures: vec![],
        scripts,
        registered: HashMap::new(),
        lookup,
        transitions,
        control: control.clone(),
        status,
        frames,
        clock: *EPOCH.get_or_init(Instant::now),
        serial: 0,
        identify: None,
        paint: None,
        output: Output::Idle,
        last_change: 0.0,
        startup: None,
        failed_bakes: HashSet::new(),
        frame: vec![],
        brightness: vec![],
        bytes: vec![],
    };
    worker.configure(worker.device.clone(), fixtures);
    worker.run(rx);
    control.update(|s| s.stop = true);
    let _ = control_thread.join();
}

impl Worker {
    fn now(&self) -> f64 {
        self.clock.elapsed().as_secs_f64()
    }

    fn next_id(&mut self, prefix: &str) -> String {
        self.serial += 1;
        format!("{prefix}{}", self.serial)
    }

    fn set_status(&self, f: impl FnOnce(&mut DeviceStatus)) {
        if let Some(s) = self.status.write().unwrap().get_mut(&self.device.id) {
            f(s);
        }
    }

    fn fixture_error(&self, fixture: &str, error: Option<String>) {
        let fixture = fixture.to_string();
        self.set_status(move |s| match error {
            Some(e) => {
                s.fixture_errors.insert(fixture, e);
            }
            None => {
                s.fixture_errors.remove(&fixture);
            }
        });
    }

    fn ensure_registered(&mut self, source: &ScriptSource) -> Result<(), String> {
        let key = source.key();
        if self.registered.contains_key(&key) {
            return Ok(());
        }
        let meta = self.scripts.register(&key, &source.source)?;
        self.registered
            .insert(key, meta.colors.into_iter().map(|c| c.default).collect());
        Ok(())
    }

    fn color_defaults(&self, key: &str) -> Vec<String> {
        self.registered.get(key).cloned().unwrap_or_default()
    }

    fn configure(&mut self, device: Device, fixtures: Vec<Fixture>) {
        if device.ip != self.device.ip {
            self.sender = if device.kind == DeviceKind::Twinkly {
                device::rt::Sender::new(&device.ip).ok()
            } else {
                None
            };
            if device.kind == DeviceKind::Lifx {
                self.lifx = device::lifx::Client::new(&device.ip).ok();
                *self.lifx_target.lock().unwrap() = None;
            }
        }
        self.control.update(|s| s.device = Some(device.clone()));
        self.device = device;
        let n = self.device.led_count;
        self.frame = vec![0.0; n * 3];
        self.brightness = vec![0.0; n];
        let mut old: HashMap<String, FixtureRt> = self
            .fixtures
            .drain(..)
            .map(|f| (f.cfg.id.clone(), f))
            .collect();
        for cfg in fixtures {
            let cfg = Fixture {
                count: cfg.count.min(n.saturating_sub(cfg.start)),
                ..cfg
            };
            let l = layout::fixture_layout(&self.device, &cfg);
            let layout_id = format!("{}:{}:{}", cfg.id, cfg.start, cfg.count);
            if let Err(e) = self.scripts.fixture_layout(&layout_id, &l) {
                tracing::error!("layout for {}: {e}", cfg.id);
                continue;
            }
            let len = cfg.count * 3;
            match old.remove(&cfg.id) {
                Some(mut f) if f.layout == layout_id && f.points == cfg.count && f.shape == l => {
                    f.cfg = cfg;
                    self.fixtures.push(f);
                }
                Some(f) => {
                    // The LEDs changed: rebuild the instances on the new layout.
                    let mut fresh = FixtureRt {
                        cfg,
                        layout: layout_id,
                        shape: l,
                        points: len / 3,
                        state: f.state.clone(),
                        layer: None,
                        fade: None,
                        brightness: f.brightness,
                        out: vec![0.0; len],
                        a: vec![0.0; len],
                        b: vec![0.0; len],
                        picked: f.picked.clone(),
                    };
                    self.drop_fixture_instances(f);
                    let state = fresh.state.clone();
                    fresh.state.power = false;
                    self.fixtures.push(fresh);
                    let idx = self.fixtures.len() - 1;
                    self.apply(idx, state, Transition::Instant, None, None);
                }
                None => self.fixtures.push(FixtureRt {
                    cfg,
                    layout: layout_id,
                    shape: l,
                    points: len / 3,
                    state: FixtureState::default(),
                    layer: None,
                    fade: None,
                    brightness: Ramp {
                        from: 1.0,
                        to: 1.0,
                        started: 0.0,
                        duration: 0.0,
                    },
                    out: vec![0.0; len],
                    a: vec![0.0; len],
                    b: vec![0.0; len],
                    picked: Default::default(),
                }),
            }
        }
        for (_, f) in old {
            self.drop_fixture_instances(f);
        }
        self.leave_movie();
    }

    fn drop_fixture_instances(&mut self, f: FixtureRt) {
        if let Some(l) = f.layer {
            self.scripts.drop_instance(&l.instance);
        }
        if let Some(fade) = f.fade {
            self.scripts.drop_instance(&fade.instance);
            if let Source::Layer(l) = fade.from {
                self.scripts.drop_instance(&l.instance);
            }
        }
    }

    fn make_layer(
        &mut self,
        idx: usize,
        look: &Look,
        draft: Option<ScriptSource>,
    ) -> Result<Layer, String> {
        let source = match draft {
            Some(d) => d,
            None => (self.lookup)(&look.script_id)
                .ok_or_else(|| format!("script {} does not exist", look.script_id))?,
        };
        if source.kind != ScriptKind::Effect {
            return Err(format!("{} is not an effect", source.id));
        }
        self.ensure_registered(&source)?;
        let meta = self.color_defaults(&source.key());
        let colors = colors_of(look, &meta);
        let instance = self.next_id("e");
        let layout = self.fixtures[idx].layout.clone();
        self.scripts
            .create(&instance, &source.key(), &layout, &look.params, &colors)?;
        let loop_s = self.scripts.loop_of(&instance);
        Ok(Layer {
            instance,
            look: look.clone(),
            script: source.id,
            version: source.version,
            started: self.now(),
            loop_s,
            synced: layout::in_space(&self.device, &self.fixtures[idx].cfg),
        })
    }

    fn make_transition(&mut self, idx: usize, spec: &TransitionSpec) -> Result<String, String> {
        let source = (self.lookup)(&spec.script_id)
            .or_else(|| (self.lookup)("fade"))
            .ok_or("no transition script")?;
        if source.kind != ScriptKind::Transition {
            return Err(format!("{} is not a transition", source.id));
        }
        self.ensure_registered(&source)?;
        let instance = self.next_id("t");
        let layout = Scripts::transition_layout(&self.fixtures[idx].layout);
        self.scripts
            .create(&instance, &source.key(), &layout, &spec.params, &[])?;
        Ok(instance)
    }

    fn apply(
        &mut self,
        idx: usize,
        state: FixtureState,
        transition: Transition,
        brightness_ms: Option<u32>,
        draft: Option<ScriptSource>,
    ) {
        let now = self.now();
        self.last_change = now;
        self.leave_movie();
        let id = self.fixtures[idx].cfg.id.clone();
        let old = self.fixtures[idx].state.clone();

        // Brightness ramps independently of transitions.
        let current_b = self.fixtures[idx].brightness.value(now);
        let ramp_s = brightness_ms.unwrap_or(400) as f64 / 1000.0;
        self.fixtures[idx].brightness = Ramp {
            from: if old.power {
                current_b
            } else {
                state.brightness
            },
            to: state.brightness.clamp(0.0, 1.0),
            started: now,
            duration: if old.power { ramp_s } else { 0.0 },
        };

        // A draft whose code is already showing only updates its settings.
        let needs_layer = if let Some(d) = &draft {
            self.fixtures[idx]
                .layer
                .as_ref()
                .is_none_or(|l| l.script != d.id || l.version != d.version)
        } else {
            let script_version = (self.lookup)(&state.look.script_id).map(|s| s.version);
            match &self.fixtures[idx].layer {
                None => true,
                Some(l) => {
                    l.look.script_id != state.look.script_id
                        || l.script != state.look.script_id
                        || Some(l.version) != script_version
                }
            }
        };

        let mut new_layer = None;
        if needs_layer {
            match self.make_layer(idx, &state.look, draft) {
                Ok(l) => {
                    new_layer = Some(l);
                    self.fixture_error(&id, None);
                }
                Err(e) => {
                    self.fixture_error(&id, Some(e));
                    if self.fixtures[idx].layer.is_none() {
                        // Keep showing nothing rather than an older look.
                        self.fixtures[idx].state = state;
                        return;
                    }
                }
            }
        } else if let Some(layer) = &mut self.fixtures[idx].layer
            && layer.look != state.look
        {
            let meta = self
                .registered
                .get(&format!("{}@{}", layer.script, layer.version))
                .cloned()
                .unwrap_or_default();
            let colors = colors_of(&state.look, &meta);
            let result = self
                .scripts
                .update(&layer.instance, &state.look.params, &colors);
            layer.look = state.look.clone();
            layer.loop_s = self.scripts.loop_of(&layer.instance);
            if let Err(e) = result {
                self.fixture_error(&id, Some(e));
            }
        }

        let was_visible = old.power;
        let visible = state.power;
        let spec = match transition {
            Transition::Instant => None,
            Transition::Spec(s) => Some(s),
            Transition::Auto | Transition::Change(_) => {
                let all = self.transitions.read().unwrap();
                let f = &mut self.fixtures[idx];
                let t = &f.cfg.transitions;
                let (slot, choice) = if !was_visible && visible {
                    (0, t.effective(Slot::On, &all))
                } else if was_visible && !visible {
                    (1, t.effective(Slot::Off, &all))
                } else if visible && new_layer.is_some() {
                    match &transition {
                        Transition::Change(own) if !own.is_empty() => (2, own),
                        _ => (2, t.effective(Slot::Change, &all)),
                    }
                } else {
                    (0, &NO_TRANSITIONS)
                };
                let pick = choice
                    .pick(f.picked[slot].as_ref(), &mut rand::rng())
                    .cloned();
                if pick.is_some() {
                    f.picked[slot] = pick.clone();
                }
                pick
            }
        };
        let changes_picture = was_visible != visible || (visible && new_layer.is_some());

        let f = &mut self.fixtures[idx];
        let previous_layer = match new_layer {
            Some(l) => f.layer.replace(l),
            None => None,
        };
        f.state = state;

        if !changes_picture || spec.as_ref().is_none_or(|s| s.duration_ms == 0) {
            if changes_picture && let Some(fade) = self.fixtures[idx].fade.take() {
                self.drop_fade(fade);
            }
            if let Some(l) = previous_layer {
                self.retire_layer(idx, l);
            }
            return;
        }
        let spec = spec.unwrap();

        // What is on screen now becomes the starting point.
        let from = if let Some(fade) = self.fixtures[idx].fade.take() {
            let frozen = Source::Frozen(self.fixtures[idx].out.clone());
            self.drop_fade(fade);
            if let Some(l) = previous_layer {
                self.retire_layer(idx, l);
            }
            frozen
        } else if !was_visible {
            if let Some(l) = previous_layer {
                self.retire_layer(idx, l);
            }
            Source::Black
        } else {
            match previous_layer {
                Some(l) => Source::Layer(l),
                // Same layer, but visibility changed: it is the source itself.
                None => match &self.fixtures[idx].layer {
                    Some(l) if was_visible && !visible => Source::Layer(Layer {
                        instance: l.instance.clone(),
                        ..l.clone()
                    }),
                    _ => Source::Black,
                },
            }
        };
        // Turning off fades from the layer itself; mark it shared so it isn't dropped.
        let from = match from {
            Source::Layer(l)
                if self.fixtures[idx]
                    .layer
                    .as_ref()
                    .is_some_and(|c| c.instance == l.instance) =>
            {
                Source::Layer(Layer {
                    instance: format!("shared:{}", l.instance),
                    ..l
                })
            }
            other => other,
        };
        match self.make_transition(idx, &spec) {
            Ok(instance) => {
                self.fixtures[idx].fade = Some(Fade {
                    instance,
                    from,
                    started: now,
                    duration: spec.duration_ms as f64 / 1000.0,
                });
            }
            Err(e) => {
                self.fixture_error(&id, Some(format!("transition: {e}")));
                if let Source::Layer(l) = from
                    && !l.instance.starts_with("shared:")
                {
                    self.scripts.drop_instance(&l.instance);
                }
            }
        }
    }

    /// Drops a layer that is no longer current, unless an ongoing fade still
    /// shows it (it then belongs to the fade).
    fn retire_layer(&mut self, idx: usize, layer: Layer) {
        let shared = format!("shared:{}", layer.instance);
        if let Some(Fade {
            from: Source::Layer(l),
            ..
        }) = &mut self.fixtures[idx].fade
            && l.instance == shared
        {
            l.instance = layer.instance;
            return;
        }
        self.scripts.drop_instance(&layer.instance);
    }

    fn drop_fade(&mut self, fade: Fade) {
        self.scripts.drop_instance(&fade.instance);
        if let Source::Layer(l) = fade.from
            && !l.instance.starts_with("shared:")
        {
            self.scripts.drop_instance(&l.instance);
        }
    }

    /// Renders every fixture into `self.frame` / `self.brightness`.
    fn render(&mut self, now: f64, dt: f64) {
        self.frame.iter_mut().for_each(|v| *v = 0.0);
        self.brightness.iter_mut().for_each(|v| *v = 0.0);
        for idx in 0..self.fixtures.len() {
            let mut error = None;
            {
                let f = &mut self.fixtures[idx];
                f.out.iter_mut().for_each(|v| *v = 0.0);
                if let Some(fade) = &f.fade {
                    let p = if fade.duration > 0.0 {
                        (now - fade.started) / fade.duration
                    } else {
                        1.0
                    };
                    let a = match &fade.from {
                        Source::Black => None,
                        Source::Frozen(v) => Some(v.as_slice()),
                        Source::Layer(l) => {
                            let instance = l.instance.trim_start_matches("shared:");
                            match self.scripts.render(instance, l.time(now), dt, &mut f.a) {
                                Ok(()) => Some(f.a.as_slice()),
                                Err(e) => {
                                    error = Some(e);
                                    None
                                }
                            }
                        }
                    };
                    let b = match (&f.layer, f.state.power) {
                        (Some(l), true) => {
                            match self.scripts.render(&l.instance, l.time(now), dt, &mut f.b) {
                                Ok(()) => Some(f.b.as_slice()),
                                Err(e) => {
                                    error = Some(e);
                                    None
                                }
                            }
                        }
                        _ => None,
                    };
                    if let Err(e) = self.scripts.blend(
                        &fade.instance,
                        a,
                        b,
                        p,
                        now - fade.started,
                        dt,
                        &mut f.out,
                    ) {
                        error = Some(format!("transition: {e}"));
                        if let Some(b) = b {
                            f.out.copy_from_slice(b);
                        }
                    }
                    if p >= 1.0
                        && let Some(fade) = f.fade.take()
                    {
                        self.scripts.drop_instance(&fade.instance);
                        if let Source::Layer(l) = fade.from
                            && !l.instance.starts_with("shared:")
                        {
                            self.scripts.drop_instance(&l.instance);
                        }
                    }
                } else if let (Some(l), true) = (&f.layer, f.state.power)
                    && let Err(e) = self
                        .scripts
                        .render(&l.instance, l.time(now), dt, &mut f.out)
                {
                    error = Some(e);
                }
            }
            let f = &self.fixtures[idx];
            let b = f.brightness.value(now);
            for i in 0..f.cfg.count {
                let d = f.device_index(i);
                if d < self.brightness.len() {
                    self.frame[d * 3..d * 3 + 3].copy_from_slice(&f.out[i * 3..i * 3 + 3]);
                    self.brightness[d] = b;
                }
            }
            if let Some(e) = error {
                let id = f.cfg.id.clone();
                tracing::debug!("{id}: {e}");
                self.fixture_error(&id, Some(e));
            }
        }
        if let Some((spec, _)) = self.identify {
            for i in 0..self.device.led_count {
                let on = i >= spec.start && i < spec.start.saturating_add(spec.count);
                let c = if on { spec.color } else { [0.0, 0.05, 0.25] };
                self.frame[i * 3..i * 3 + 3].copy_from_slice(&c);
                self.brightness[i] = if on { 1.0 } else { 0.4 };
            }
        }
        if let Some((colors, _)) = &self.paint {
            for i in 0..self.device.led_count {
                let c = colors.get(i).copied().unwrap_or([0; 3]);
                for (k, channel) in c.into_iter().enumerate() {
                    self.frame[i * 3 + k] = channel as f32 / 255.0;
                }
                self.brightness[i] = 1.0;
            }
        }
    }

    fn publish_mirror(&self) {
        if self.frames.receiver_count() == 0 {
            return;
        }
        for f in &self.fixtures {
            let b = f.brightness.value(self.now());
            let mut rgb = Vec::with_capacity(f.cfg.count * 3);
            for i in 0..f.cfg.count {
                let d = f.device_index(i);
                let k = if self.identify.is_some() || self.paint.is_some() {
                    self.brightness.get(d).copied().unwrap_or(0.0)
                } else {
                    b
                };
                for c in 0..3 {
                    let v = self.frame.get(d * 3 + c).copied().unwrap_or(0.0);
                    rgb.push(((v * k).clamp(0.0, 1.0) * 255.0).round() as u8);
                }
            }
            let _ = self.frames.send(Arc::new(Frame {
                fixture: f.cfg.id.clone(),
                rgb,
            }));
        }
    }

    fn active(&self) -> bool {
        self.identify.is_some()
            || self.paint.is_some()
            || self.fixtures.iter().any(FixtureRt::active)
    }

    fn handle(&mut self, command: Command) -> bool {
        match command {
            Command::Stop => return false,
            Command::Configure(device, fixtures) => self.configure(device, fixtures),
            Command::Apply {
                fixture,
                requested_at,
                entry,
                state,
                transition,
                brightness_ms,
                draft,
            } => {
                if let Some(idx) = self.fixtures.iter().position(|f| f.cfg.id == fixture) {
                    // Brightness-only changes can stay in a playing movie.
                    let f = &self.fixtures[idx];
                    let only_brightness = draft.is_none()
                        && f.state.power == state.power
                        && f.state.look == state.look
                        && f.state.playlist_id == state.playlist_id
                        && f.fade.is_none();
                    if self.device.kind == DeviceKind::Twinkly
                        && (draft.is_some()
                            || state.power != f.state.power
                            || f.state.look != state.look
                            || f.state.playlist_id != state.playlist_id)
                    {
                        self.control
                            .recorder
                            .change(requested_at, &fixture, &state, entry);
                    }
                    if self.device.kind == DeviceKind::Twinkly
                        && state.power
                        && (draft.is_some()
                            || !f.state.power
                            || f.state.look != state.look
                            || f.state.playlist_id != state.playlist_id)
                        && self.paint.is_none()
                        && !self
                            .startup
                            .as_ref()
                            .is_some_and(|(start, _)| *start == requested_at)
                    {
                        let stats = StartupStats {
                            start_tick_ms: requested_at
                                .saturating_duration_since(self.clock)
                                .as_millis() as u64,
                            ..StartupStats::default()
                        };
                        self.set_status(|status| status.startup = Some(stats.clone()));
                        self.startup = Some((requested_at, stats));
                    }
                    if only_brightness && self.adjust_movie_brightness(idx, state.brightness) {
                        self.fixtures[idx].state = state;
                        return true;
                    }
                    self.apply(idx, state, transition, brightness_ms, draft);
                    if matches!(self.output, Output::Idle) && !self.active() {
                        // Switched off while idle: make sure the string really is off.
                        self.control.desire(Desired::Off);
                    }
                }
            }
            Command::Identify(spec) => {
                self.leave_movie();
                self.identify = spec.map(|s| (s, Instant::now()));
            }
            Command::Paint(colors) => {
                self.leave_movie();
                self.paint = colors.map(|c| (c, Instant::now()));
            }
            Command::ScriptChanged(script) => {
                for idx in 0..self.fixtures.len() {
                    let uses = self.fixtures[idx]
                        .layer
                        .as_ref()
                        .is_some_and(|l| l.script == script);
                    if uses {
                        let state = self.fixtures[idx].state.clone();
                        self.apply(idx, state, Transition::Auto, None, None);
                    }
                }
            }
            Command::ClearMovies => {
                self.leave_movie();
                self.failed_bakes.clear();
                self.control.update(|s| s.clear_movies = true);
            }
        }
        true
    }

    fn adjust_movie_brightness(&mut self, idx: usize, brightness: f32) -> bool {
        let Output::Movie(m) = &mut self.output else {
            return false;
        };
        let powered = self.fixtures.iter().filter(|f| f.state.power).count();
        if powered != 1 || !self.fixtures[idx].state.power {
            return false;
        }
        m.hw = brightness;
        let now = self.now();
        self.fixtures[idx].brightness = Ramp {
            from: brightness,
            to: brightness,
            started: now,
            duration: 0.0,
        };
        let desired = self.control.state.lock().unwrap().desired.clone();
        if let Some(Desired::Movie { id, .. }) = desired {
            self.control.desire(Desired::Movie {
                id,
                brightness: (brightness * 100.0).round() as u8,
            });
        }
        true
    }

    /// Returns to streaming, continuing each layer from where the movie is.
    fn leave_movie(&mut self) {
        let output = std::mem::replace(&mut self.output, Output::Idle);
        match output {
            Output::Movie(m) => {
                let now = self.now();
                let elapsed = ((now - m.started) * m.fps as f64).floor() as usize;
                for (idx, frames) in &m.loops {
                    if let Some(f) = self.fixtures.get_mut(*idx)
                        && let Some(l) = &mut f.layer
                    {
                        let k = elapsed % frames;
                        let t = k as f64 / *frames as f64 * l.loop_s.unwrap_or(0.0);
                        l.started = now - t;
                    }
                }
                self.output = Output::Live;
                self.control.desire(Desired::Live);
                self.set_status(|s| s.movie = None);
            }
            Output::Baking(_) => self.output = Output::Live,
            other => self.output = other,
        }
    }

    /// Chooses whether the current picture can become a movie.
    fn maybe_bake(&mut self, now: f64) {
        if self.device.kind != DeviceKind::Twinkly
            || !self.device.prefer_movies
            || !matches!(self.output, Output::Live)
            || self.identify.is_some()
            || self.paint.is_some()
            // A movie plays on the string's own clock and would drift away
            // from the other strings of its map.
            || self
                .fixtures
                .iter()
                .any(|f| f.state.power && layout::in_space(&self.device, &f.cfg))
            || now - self.last_change < 3.0
        {
            return;
        }
        let fps = self.device.max_fps.clamp(1.0, 30.0).floor() as u32;
        let mut loops = vec![];
        let mut hw: f32 = 0.0;
        for (idx, f) in self.fixtures.iter().enumerate() {
            if f.fade.is_some() {
                return;
            }
            if !f.state.power {
                continue;
            }
            // A playlist changes the look every few minutes: a movie per entry
            // would wear the string's flash and stall each change on an upload.
            if f.state.playlist_id.is_some() {
                return;
            }
            let Some(loop_s) = f.layer.as_ref().and_then(|l| l.loop_s) else {
                return;
            };
            let frames = ((loop_s * fps as f64).round() as usize).max(1);
            loops.push((idx, frames));
            hw = hw.max(f.state.brightness);
        }
        if loops.is_empty() || hw <= 0.0 {
            return;
        }
        fn gcd(a: usize, b: usize) -> usize {
            if b == 0 { a } else { gcd(b, a % b) }
        }
        let total = loops.iter().try_fold(1usize, |acc, (_, f)| {
            let l = acc / gcd(acc, *f) * f;
            (l <= 2400).then_some(l)
        });
        let key: String = loops
            .iter()
            .map(|(i, frames)| {
                let f = &self.fixtures[*i];
                format!(
                    "{}:{:?}:{}:{}",
                    f.cfg.id,
                    f.layer.as_ref().map(|l| (&l.look, l.version)),
                    frames,
                    (f.state.brightness / hw * 100.0).round()
                )
            })
            .collect::<Vec<_>>()
            .join("|");
        if self.failed_bakes.contains(&key) {
            return;
        }
        let Some(total) = total else {
            self.failed_bakes.insert(key);
            self.set_status(|s| {
                s.movie = Some("the fixtures' loops are too long to combine into one movie".into())
            });
            return;
        };
        self.output = Output::Baking(Bake {
            key,
            unique_id: String::new(),
            fps,
            total,
            loops,
            hw,
            data: Vec::with_capacity(total * self.device.led_count * 4),
            done: 0,
            uploaded: None,
        });
        self.set_status(|s| s.movie = Some("preparing a movie".into()));
    }

    /// Renders a few movie frames per tick, then waits for the upload.
    fn step_bake(&mut self, now: f64) {
        let Output::Baking(mut bake) = std::mem::replace(&mut self.output, Output::Live) else {
            return;
        };
        if bake.done < bake.total {
            let n = self.device.led_count;
            let mut frame = vec![0.0; n * 3];
            let mut brightness = vec![0.0; n];
            let mut bytes = vec![];
            for _ in 0..8 {
                if bake.done >= bake.total {
                    break;
                }
                frame.iter_mut().for_each(|v| *v = 0.0);
                brightness.iter_mut().for_each(|v| *v = 0.0);
                for (idx, frames) in &bake.loops {
                    let f = &mut self.fixtures[*idx];
                    let Some(l) = &f.layer else { continue };
                    let k = bake.done % frames;
                    let t = k as f64 / *frames as f64 * l.loop_s.unwrap_or(0.0);
                    if let Err(e) =
                        self.scripts
                            .render(&l.instance, t, 1.0 / bake.fps as f64, &mut f.out)
                    {
                        self.failed_bakes.insert(bake.key.clone());
                        let msg = format!("could not render the movie: {e}");
                        self.set_status(|s| s.movie = Some(msg));
                        return;
                    }
                    let rel = f.state.brightness / bake.hw;
                    for i in 0..f.cfg.count {
                        let d = f.device_index(i);
                        frame[d * 3..d * 3 + 3].copy_from_slice(&f.out[i * 3..i * 3 + 3]);
                        brightness[d] = rel;
                    }
                }
                self.device.output.encode(&frame, &brightness, &mut bytes);
                bake.data.extend_from_slice(&bytes);
                bake.done += 1;
            }
            if bake.done >= bake.total {
                bake.unique_id = movie_id_from_hash(&bake.data);
                let upload = Upload {
                    unique_id: bake.unique_id.clone(),
                    name: format!("app {}", &bake.unique_id[..8]),
                    frames: bake.total,
                    fps: bake.fps,
                    data: std::mem::take(&mut bake.data),
                };
                self.control.update(|s| s.upload = Some(upload));
                self.set_status(|s| s.movie = Some("uploading a movie".into()));
            }
            self.output = Output::Baking(bake);
            return;
        }
        if bake.uploaded.is_none() {
            let result = {
                let mut guard = self.control.uploaded.lock().unwrap();
                match guard.as_ref() {
                    Some((uid, _)) if *uid == bake.unique_id => guard.take().map(|(_, r)| r),
                    _ => None,
                }
            };
            match result {
                None => {}
                Some(Ok(id)) => bake.uploaded = Some(id),
                Some(Err(e)) => {
                    self.failed_bakes.insert(bake.key.clone());
                    self.set_status(|s| s.movie = Some(format!("staying live: {e}")));
                    return;
                }
            }
        }
        let Some(id) = bake.uploaded else {
            self.output = Output::Baking(bake);
            return;
        };
        // Switch where the first loop starts over, so the hand-over is seamless.
        let (first, _) = bake.loops[0];
        let at_boundary = self.fixtures[first].layer.as_ref().is_none_or(|l| {
            let period = l.loop_s.unwrap_or(1.0);
            let phase = (now - l.started).rem_euclid(period);
            phase < 1.5 / bake.fps as f64 || period - phase < 0.5 / bake.fps as f64
        });
        if !at_boundary {
            self.output = Output::Baking(bake);
            return;
        }
        for (idx, _) in &bake.loops {
            if let Some(l) = &mut self.fixtures[*idx].layer {
                l.started = now;
            }
        }
        let brightness = (bake.hw * 100.0).round() as u8;
        self.control.desire(Desired::Movie { id, brightness });
        let seconds = bake.total as f64 / bake.fps as f64;
        self.set_status(|s| {
            s.movie = Some(format!(
                "playing a {seconds:.1} s movie ({} frames)",
                bake.total
            ))
        });
        self.output = Output::Movie(MoviePlayback {
            key: bake.key,
            started: now,
            fps: bake.fps,
            loops: bake.loops,
            hw: bake.hw,
        });
    }

    fn run(&mut self, rx: mpsc::Receiver<Command>) {
        let pacer = crate::pace::Pacer::new();
        let aligned_frames =
            std::env::var("GLIMMER_TWINKLY_ALIGN_FRAME_TIME").as_deref() == Ok("1");
        let mut last_render = self.now();
        let mut last_mirror = 0.0;
        let mut frames = 0u32;
        let mut sent_frames = 0u32;
        let mut monitor = playback::Monitor::default();
        let mut fps_window = Instant::now();
        let mut late = 0u64;
        let mut schedule = SendSchedule::default();
        let mut stream_period = None;
        let mut skipped = false;
        let mut next = Instant::now();
        loop {
            // Commands may change the stream's period or take it out of live
            // playback. Re-evaluate before waiting, not after the first send.
            let (period, watching, now_i) = loop {
                let active = self.active();
                let streaming = active && !matches!(self.output, Output::Movie(_));
                let watching = self.frames.receiver_count() > 0;
                let period = if streaming {
                    Duration::from_secs_f32(1.0 / self.device.max_fps.clamp(1.0, 60.0))
                } else if active && watching {
                    Duration::from_millis(100)
                } else {
                    Duration::from_millis(500)
                };
                let live = (streaming
                    && self.device.kind == DeviceKind::Twinkly
                    && self.paint.is_none()
                    && self.identify.is_none())
                .then_some(period);
                if live != stream_period {
                    self.set_status(|s| s.stream_period = live);
                    stream_period = live;
                }
                let slot = live.and_then(|p| {
                    SendSlot::for_stream(&self.device.id, p, &self.status.read().unwrap())
                });
                let now = Instant::now();
                next = schedule.deadline(slot, self.clock, now, next);
                if now >= next {
                    break (period, watching, now);
                }
                match pacer.recv(&rx, next) {
                    Ok(cmd) => {
                        if !self.handle(cmd) {
                            return;
                        }
                        if !matches!(self.output, Output::Movie(_)) && self.active() {
                            next = next.min(Instant::now());
                        }
                    }
                    Err(RecvTimeoutError::Timeout) => break (period, watching, Instant::now()),
                    Err(RecvTimeoutError::Disconnected) => return,
                }
            };
            let frame_start = if aligned_frames {
                schedule.frame_start()
            } else {
                None
            };
            if !schedule.tick(self.clock, now_i) {
                late += 1;
                skipped = true;
                continue;
            }
            let lateness = now_i.saturating_duration_since(next);
            let frame_late = now_i > next + period;
            if frame_late {
                late += 1;
                next = now_i + period;
            } else {
                next += period;
            }
            let frame_late = std::mem::take(&mut skipped) || frame_late;
            if let Some((spec, at)) = self.identify
                && at.elapsed() > spec.duration
            {
                self.identify = None;
            }
            if self
                .paint
                .as_ref()
                .is_some_and(|p| p.1.elapsed() > PAINT_LASTS)
            {
                self.paint = None;
            }

            let movie_failed = self.control.movie_failed.lock().unwrap().take();
            if let Some(e) = movie_failed
                && let Output::Movie(m) = &self.output
            {
                self.failed_bakes.insert(m.key.clone());
                self.leave_movie();
                self.set_status(|s| s.movie = Some(format!("staying live: {e}")));
            }
            if fps_window.elapsed() >= Duration::from_secs(2) {
                let elapsed = fps_window.elapsed().as_secs_f32();
                let fps = frames as f32 / elapsed;
                let local_fps = (self.device.kind == DeviceKind::Twinkly)
                    .then_some(sent_frames as f32 / elapsed);
                frames = 0;
                sent_frames = 0;
                fps_window = Instant::now();
                let output = match self.output {
                    Output::Movie(_) => "movie",
                    Output::Idle => "idle",
                    _ => "live",
                };
                self.set_status(|s| {
                    s.fps = fps;
                    s.local_fps = local_fps;
                    s.late_frames = late;
                    s.output = output.into();
                });
            }

            let now = self.now();
            // Keep the animation sample independent from send phase and wake jitter.
            // A just-applied effect can be newer than this frame's epoch; never
            // render it before it exists or let scripts step backward on a rate change.
            let render_now = frame_start
                .map(|at| at.duration_since(self.clock).as_secs_f64())
                .filter(|at| *at >= self.last_change)
                .unwrap_or(now)
                .max(last_render);
            let dt = (render_now - last_render).min(0.5);
            last_render = render_now;
            let active = self.active();
            match (&self.output, active) {
                (Output::Idle, true) => {
                    self.output = Output::Live;
                    self.control.desire(Desired::Live);
                    self.set_status(|s| s.output = "live".into());
                }
                (Output::Idle, false) => continue,
                (_, false) => {
                    // Everything faded out: send black and switch the string off.
                    self.frame.iter_mut().for_each(|v| *v = 0.0);
                    let _ = self.send_frame();
                    self.output = Output::Idle;
                    monitor.pause();
                    self.control.desire(Desired::Off);
                    self.set_status(|s| {
                        s.output = "idle".into();
                        s.fps = 0.0;
                        s.local_fps = None;
                        s.movie = None;
                    });
                    self.publish_mirror_black();
                    continue;
                }
                _ => {}
            }
            let in_movie = matches!(self.output, Output::Movie(_));
            if in_movie || self.paint.is_some() || self.identify.is_some() {
                monitor.pause();
            }
            if in_movie && !watching {
                continue;
            }
            self.render(render_now, dt);
            if !in_movie {
                let rendered = Instant::now();
                let report = self.send_frame();
                let send = report.map(|r| r.outcome);
                frames += 1;
                sent_frames += u32::from(send == Some(TwinklySend::Sent));
                if let Some(report) = report
                    && self.paint.is_none()
                    && self.identify.is_none()
                {
                    let timing = playback::Timing {
                        tick: now_i,
                        period,
                        lateness,
                        rendered,
                        finished: Instant::now(),
                    };
                    monitor.record(&self.control.recorder, timing, report, &mut self.bytes);
                }
                if self.paint.is_none()
                    && let (Some(send), Some((started, stats))) = (send, &mut self.startup)
                {
                    let elapsed = started.elapsed();
                    let first = stats.first_local_send_ms.is_none() && send == TwinklySend::Sent;
                    let previous_bucket = stats.elapsed_ms / 500;
                    if elapsed <= STARTUP_WINDOW {
                        stats.record(elapsed, frame_late, send);
                        if first || stats.elapsed_ms / 500 != previous_bucket {
                            let snapshot = stats.clone();
                            self.set_status(|status| status.startup = Some(snapshot));
                        }
                    } else {
                        let snapshot = stats.clone();
                        self.startup = None;
                        self.set_status(|status| status.startup = Some(snapshot));
                    }
                }
            }
            if now - last_mirror >= 1.0 / 15.0 {
                last_mirror = now;
                self.publish_mirror();
            }
            match self.output {
                Output::Live => self.maybe_bake(now),
                Output::Baking(_) => self.step_bake(now),
                _ => {}
            }
        }
    }

    fn publish_mirror_black(&self) {
        if self.frames.receiver_count() == 0 {
            return;
        }
        for f in &self.fixtures {
            let _ = self.frames.send(Arc::new(Frame {
                fixture: f.cfg.id.clone(),
                rgb: vec![0; f.cfg.count * 3],
            }));
        }
    }

    fn send_frame(&mut self) -> Option<playback::Send> {
        match self.device.kind {
            DeviceKind::Twinkly => Some(self.send_twinkly()),
            DeviceKind::Lifx => {
                self.send_lifx();
                None
            }
        }
    }

    fn send_twinkly(&mut self) -> playback::Send {
        let token = *self.control.token.lock().unwrap();
        match &self.paint {
            Some((colors, _)) => {
                self.device
                    .output
                    .encode_raw(colors, self.device.led_count, &mut self.bytes)
            }
            None => self
                .device
                .output
                .encode(&self.frame, &self.brightness, &mut self.bytes),
        }
        let (outcome, packets_sent) = match (token, &self.sender) {
            (_, None) => (TwinklySend::NoSocket, 0),
            (None, _) => (TwinklySend::NoToken, 0),
            (Some(token), Some(sender)) => match sender.send(&token, &self.bytes) {
                Ok(sent) => (TwinklySend::Sent, sent),
                Err((sent, e)) => {
                    tracing::debug!("{}: sending a frame failed: {e}", self.device.id);
                    (TwinklySend::Failed, sent)
                }
            },
        };
        playback::Send {
            outcome,
            packets_expected: self.bytes.len().div_ceil(device::rt::FRAGMENT),
            packets_sent,
        }
    }

    /// One `Set64` for a Candle (26 zones), or one `SetColor` for a bulb
    /// with a single zone.
    fn send_lifx(&mut self) {
        if self.device.led_count == 0 {
            return;
        }
        let Some(target) = *self.lifx_target.lock().unwrap() else {
            return;
        };
        let Some(client) = self.lifx.as_mut() else {
            return;
        };
        client.set_target(target);
        if target != self.lifx_last_target {
            self.lifx_last_target = target;
            self.lifx_last = None;
        }
        let white = Some(device::lifx::White::default());
        let rgb = |i: usize| {
            [
                self.frame[i * 3],
                self.frame[i * 3 + 1],
                self.frame[i * 3 + 2],
            ]
        };
        let zones: Vec<device::lifx::Hsbk> = if self.device.led_count == 26 {
            (0..26)
                .map(|i| device::lifx::Hsbk::from_rgb(rgb(i), self.brightness[i], white))
                .collect()
        } else {
            vec![device::lifx::Hsbk::from_rgb(
                rgb(0),
                self.brightness.first().copied().unwrap_or(0.0),
                white,
            )]
        };
        if self.lifx_last.as_ref() == Some(&zones) {
            return;
        }
        let result = if self.device.led_count == 26 {
            client.set64(
                &device::lifx::candle_slots(&zones),
                self.device.lifx_blend_ms,
            )
        } else {
            client.set_color(zones[0], self.device.lifx_blend_ms)
        };
        match result {
            Ok(()) => self.lifx_last = Some(zones),
            Err(e) => {
                self.lifx_last = None;
                tracing::debug!("{}: sending a LIFX frame failed: {e}", self.device.id);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mixed_cadences_keep_slots_on_apply_and_after_a_shared_stall() {
        // Seven 25 Hz controllers, two 20 Hz, two 30 Hz; sizes in v3 datagrams.
        let packets = [4, 2, 1, 1, 1, 2, 1, 5, 5, 1, 1];
        let epoch = Instant::now();
        let peers: HashMap<_, _> = (0..packets.len())
            .rev()
            .map(|i| {
                let fps = [25., 20., 30.][usize::from(i >= 7) + usize::from(i >= 9)];
                (
                    format!("id-{i:02}"),
                    DeviceStatus {
                        stream_period: Some(Duration::from_secs_f32(1.0 / fps)),
                        ..Default::default()
                    },
                )
            })
            .collect();
        let wake = epoch + Duration::from_millis(119);
        let mut recovered = Vec::new();
        for (id, peer) in &peers {
            let period = peer.stream_period.unwrap();
            let slot = SendSlot::for_stream(id, period, &peers).unwrap();
            let mut schedule = SendSchedule::default();
            let first = schedule.deadline(Some(slot), epoch, epoch, epoch);
            assert!(first > epoch && first <= epoch + period);
            assert!(schedule.tick(epoch, first));
            // Applying another effect requests an immediate frame; it must not reset the slot.
            assert_eq!(
                schedule.deadline(Some(slot), epoch, first, first),
                first + period
            );
            assert!(
                !schedule.tick(epoch, wake),
                "skip stale work on the shared wake"
            );
            let mut at = schedule.deadline(Some(slot), epoch, wake, wake);
            assert!(at > wake && at <= wake + period);
            assert_eq!((at - first).as_nanos() % period.as_nanos(), 0);
            let count = packets[id[3..].parse::<usize>().unwrap()];
            // Cover a complete mixed-rate cycle. No catch-up frames or drift.
            while at < wake + Duration::from_millis(600) {
                recovered.push((at, count));
                assert!(schedule.tick(epoch, at));
                let next = schedule.deadline(Some(slot), epoch, at, at);
                assert_eq!(next - at, period);
                at = next;
            }
        }
        let peak = |frames: &[(Instant, usize)]| {
            frames
                .iter()
                .map(|(start, _)| {
                    frames
                        .iter()
                        .filter(|(at, _)| *at >= *start && *at < *start + Duration::from_millis(4))
                        .map(|(_, n)| n)
                        .sum::<usize>()
                })
                .max()
                .unwrap()
        };
        let old: Vec<_> = packets.iter().map(|n| (wake, *n)).collect();
        assert_eq!(peak(&old), 24);
        assert_eq!(peak(&recovered), 9);
    }

    #[test]
    fn one_live_stream_stays_immediate_and_phase_changes_do_not_double_send() {
        let epoch = Instant::now();
        let period = Duration::from_millis(40);
        let idle = DeviceStatus::default();
        let live = DeviceStatus {
            stream_period: Some(period),
            ..Default::default()
        };
        let mut peers = HashMap::from([("a".to_owned(), live.clone()), ("b".to_owned(), idle)]);
        let solo = SendSlot::for_stream("a", period, &peers);
        assert_eq!(solo, None);
        let mut schedule = SendSchedule::default();
        assert_eq!(schedule.deadline(solo, epoch, epoch, epoch), epoch);
        assert!(schedule.tick(epoch, epoch));
        peers.insert("b".to_owned(), live);
        let slot = SendSlot::for_stream("a", period, &peers).unwrap();
        let at = schedule.deadline(Some(slot), epoch, epoch, epoch);
        assert_eq!(at, epoch + Duration::from_millis(50));
        // Tolerate normal scheduler jitter without walking the phase.
        assert!(schedule.tick(epoch, at + Duration::from_millis(6)));
        assert_eq!(schedule.deadline(Some(slot), epoch, at, at), at + period);
        assert_eq!(schedule.deadline(None, epoch, at, at), at);
    }

    #[test]
    fn same_rate_slots_sample_one_frame_time_even_after_a_late_wake() {
        let epoch = Instant::now();
        let period = Duration::from_millis(40);
        let mut schedules = [10, 30].map(|ms| {
            let mut schedule = SendSchedule::default();
            let slot = SendSlot {
                period,
                phase: Duration::from_millis(ms),
            };
            let deadline = schedule.deadline(Some(slot), epoch, epoch, epoch);
            assert_eq!(schedule.frame_start(), Some(epoch));
            assert!(schedule.tick(epoch, deadline + Duration::from_millis(2)));
            assert_eq!(schedule.frame_start(), Some(epoch + period));
            schedule
        });
        let wake = epoch + Duration::from_millis(151);
        for schedule in &mut schedules {
            assert!(!schedule.tick(epoch, wake));
            assert_eq!(schedule.frame_start(), Some(epoch + 4 * period));
        }

        let mut mixed = SendSchedule::default();
        let mixed_slot = SendSlot {
            period: Duration::from_millis(50),
            phase: Duration::from_millis(13),
        };
        let at = mixed.deadline(Some(mixed_slot), epoch, wake, wake);
        assert_eq!(at, epoch + Duration::from_millis(163));
        assert_eq!(
            mixed.frame_start(),
            Some(epoch + Duration::from_millis(150))
        );
    }

    #[test]
    fn send_phase_never_offsets_the_shared_effect_or_transition_clock() {
        let layer = Layer {
            instance: String::new(),
            look: Look::default(),
            script: String::new(),
            version: 0,
            started: 0.75,
            loop_s: None,
            synced: true,
        };
        let ramp = Ramp {
            from: 0.,
            to: 1.,
            started: 1.,
            duration: 1.,
        };
        let epoch = Instant::now();
        for phase in [10, 30] {
            let slot = SendSlot {
                period: Duration::from_millis(40),
                phase: Duration::from_millis(phase),
            };
            let at = slot.after(epoch, epoch + Duration::from_secs(1));
            let now = at.duration_since(epoch).as_secs_f64();
            assert_eq!(layer.time(now), now);
            assert!((ramp.value(now) - (now - 1.) as f32).abs() < 1e-6);
        }
    }

    #[test]
    fn a_playback_batch_has_one_shared_server_start() {
        let engine = Engine::new(Arc::new(|_| None), Transitions::default());
        let first = "42e5f69d-c156-46c6-9317-0d02676a6405";
        let second = "b9760652-9d43-4004-af9a-7a11c20f65c2";
        let start = engine.playback_start(Some(first));
        assert_eq!(engine.playback_start(Some(first)), start);
        assert!(engine.playback_start(Some(second)) >= start);
        assert_eq!(engine.playback_starts.lock().unwrap().len(), 2);
        let _ = engine.playback_start(Some("unbounded or malformed"));
        assert_eq!(engine.playback_starts.lock().unwrap().len(), 2);
    }

    #[test]
    fn startup_counters_distinguish_render_attempts_from_local_udp() {
        let mut stats = StartupStats::default();
        stats.record(Duration::from_millis(15), false, TwinklySend::NoToken);
        stats.record(Duration::from_millis(45), true, TwinklySend::Failed);
        assert!(stats.first_local_send_ms.is_none());
        stats.record(Duration::from_millis(70), false, TwinklySend::Sent);
        stats.record(Duration::from_millis(98), false, TwinklySend::Sent);
        assert_eq!(stats.first_local_send_ms, Some(70));
        assert_eq!(stats.attempted_frames, 4);
        assert_eq!(stats.locally_sent_frames, 2);
        assert_eq!(stats.not_ready_frames, 1);
        assert_eq!(stats.failed_frames, 1);
        assert_eq!(stats.late_frames, 1);
    }

    #[test]
    fn a_powered_off_controller_is_not_the_same_as_an_unreachable_controller() {
        let mut status = DeviceStatus::default();
        observe_mode(&mut status, Ok("movie"));
        assert!(status.online);
        assert_eq!(status.mode.as_deref(), Some("movie"));
        observe_mode(&mut status, Err("unreachable"));
        assert!(!status.online);
        assert_eq!(status.mode, None);
        assert_eq!(status.error.as_deref(), Some("unreachable"));
        observe_mode(&mut status, Ok("off"));
        assert!(status.online);
        assert_eq!(status.mode.as_deref(), Some("off"));
        assert_eq!(status.error, None);
    }

    #[test]
    fn untouched_twinkly_is_read_without_control_and_external_on_after_off_is_detected() {
        use std::{
            io::{BufRead, BufReader, Read, Write},
            net::TcpListener,
            sync::atomic::{AtomicBool, AtomicUsize, Ordering},
        };

        let fake = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let addr = fake.local_addr().unwrap();
        fake.set_nonblocking(true).unwrap();

        let external_mode = Arc::new(AtomicUsize::new(1));
        let writes = Arc::new(AtomicUsize::new(0));
        let stop = Arc::new(AtomicBool::new(false));
        let server = {
            let mode = external_mode.clone();
            let writes = writes.clone();
            let stop = stop.clone();
            thread::spawn(move || {
                while !stop.load(Ordering::Relaxed) {
                    let Ok((mut stream, _)) = fake.accept() else {
                        thread::sleep(Duration::from_millis(2));
                        continue;
                    };
                    stream
                        .set_read_timeout(Some(Duration::from_secs(1)))
                        .unwrap();
                    let mut request = String::new();
                    let mut content_length = 0;
                    {
                        let mut reader = BufReader::new(&stream);
                        if reader.read_line(&mut request).is_err() {
                            continue;
                        }
                        let mut header = String::new();
                        while reader.read_line(&mut header).is_ok_and(|n| n > 0) {
                            if header == "\r\n" {
                                break;
                            }
                            if let Some((name, value)) = header.split_once(':')
                                && name.eq_ignore_ascii_case("content-length")
                            {
                                content_length = value.trim().parse().unwrap_or(0);
                            }
                            header.clear();
                        }
                        if reader.read_exact(&mut vec![0; content_length]).is_err() {
                            continue;
                        }
                    }
                    let body = if request.starts_with("POST /xled/v1/login ") {
                        r#"{"authentication_token":"AAAAAAAAAAA=","code":1000}"#
                    } else if request.starts_with("POST /xled/v1/verify ") {
                        r#"{"code":1000}"#
                    } else if request.starts_with("GET /xled/v1/gestalt ") {
                        r#"{"number_of_led":10,"code":1000}"#
                    } else if request.starts_with("GET /xled/v1/led/mode ") {
                        if mode.load(Ordering::Relaxed) == 1 {
                            r#"{"mode":"movie","code":1000}"#
                        } else {
                            r#"{"mode":"off","code":1000}"#
                        }
                    } else {
                        writes.fetch_add(1, Ordering::Relaxed);
                        r#"{"code":1000}"#
                    };
                    let _ = write!(
                        stream,
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                }
            })
        };
        let device = crate::app::new_device("test", &addr.to_string(), true, DeviceKind::Twinkly);
        let control = Arc::new(Control {
            recorder: playback::Recorder::default(),
            state: Mutex::new(ControlState::default()),
            wake: Condvar::new(),
            token: Mutex::new(None),
            uploaded: Mutex::new(None),
            movie_failed: Mutex::new(None),
        });
        let status = Arc::new(RwLock::new(HashMap::from([(
            device.id.clone(),
            DeviceStatus::default(),
        )])));
        let worker = {
            let control = control.clone();
            let status = status.clone();
            thread::spawn(move || run_control(device, control, status))
        };
        let wait_for = |wanted: &str, timeout: Duration| {
            let started = Instant::now();
            loop {
                let matches = {
                    let status = status.read().unwrap();
                    let seen = &status["test"];
                    seen.online && seen.mode.as_deref() == Some(wanted)
                };
                if matches {
                    return true;
                }
                if started.elapsed() >= timeout {
                    return false;
                }
                thread::sleep(Duration::from_millis(15));
            }
        };
        let startup_observed = wait_for("movie", Duration::from_secs(4));
        // The fake is already off by the time Glimmer requests Off. This
        // puts the worker into applied Off without writing any mode.
        external_mode.store(0, Ordering::Relaxed);
        control.desire(Desired::Off);
        let off_observed = wait_for("off", Duration::from_secs(4));
        external_mode.store(1, Ordering::Relaxed);
        let external_on_observed = wait_for("movie", Duration::from_secs(9));
        control.update(|s| {
            s.device = Some(crate::app::new_device(
                "test",
                &addr.to_string(),
                true,
                DeviceKind::Twinkly,
            ))
        });
        thread::sleep(Duration::from_millis(100));
        control.update(|s| s.stop = true);
        worker.join().unwrap();
        stop.store(true, Ordering::Relaxed);
        server.join().unwrap();
        assert!(
            startup_observed,
            "external light mode should be read at startup"
        );
        assert!(off_observed, "an off controller is still online");
        assert!(
            external_on_observed,
            "idle polling should see a later external change"
        );
        assert_eq!(
            writes.load(Ordering::Relaxed),
            0,
            "observing never controls the light"
        );
    }

    #[test]
    fn observes_lifx_power_without_sending_a_power_command() {
        use device::lifx::{GET_COLOR, GET_VERSION, LIGHT_STATE, Message, STATE_VERSION};
        use std::net::UdpSocket;

        let fake = UdpSocket::bind(("127.0.0.1", 0)).unwrap();
        fake.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
        let addr = fake.local_addr().unwrap();
        let serial = [0xd0, 0x73, 0xd5, 1, 2, 3, 0, 0];
        let server = thread::spawn(move || {
            let mut input = [0; 128];
            for (expected, response, power) in [
                (GET_VERSION, STATE_VERSION, 0u16),
                (GET_COLOR, LIGHT_STATE, 65535),
                (GET_COLOR, LIGHT_STATE, 0),
            ] {
                let (n, peer) = fake.recv_from(&mut input).unwrap();
                let request = Message::parse(&input[..n]).unwrap();
                assert_eq!(request.kind, expected);
                if expected == GET_COLOR {
                    assert_eq!(request.target, serial);
                }
                let mut packet = [0u8; 48];
                packet[0..2].copy_from_slice(&48u16.to_le_bytes());
                packet[2..4].copy_from_slice(&0x1400u16.to_le_bytes());
                packet[4..8].copy_from_slice(&request.source.to_le_bytes());
                packet[8..16].copy_from_slice(&serial);
                packet[32..34].copy_from_slice(&response.to_le_bytes());
                packet[46..48].copy_from_slice(&power.to_le_bytes());
                fake.send_to(&packet, peer).unwrap();
            }
        });
        let mut client = device::lifx::Client::new(&addr.to_string()).ok();
        let target = Arc::new(Mutex::new(None));
        let status = Arc::new(RwLock::new(HashMap::from([(
            "test".to_owned(),
            DeviceStatus::default(),
        )])));
        check_lifx(&mut client, &target, &status, "test");
        let first = status.read().unwrap()["test"].clone();
        check_lifx(&mut client, &target, &status, "test");
        let second = status.read().unwrap()["test"].clone();
        server.join().unwrap();
        assert!(first.online && second.online);
        assert_eq!(first.mode.as_deref(), Some("on"));
        assert_eq!(second.mode.as_deref(), Some("off"));
    }

    #[test]
    fn movie_ids_look_like_uuids() {
        let id = movie_id_from_hash(b"frames");
        assert_eq!(id.len(), 36);
        assert_eq!(&id[14..18], "7717");
        assert_eq!(id, movie_id_from_hash(b"frames"));
    }

    #[test]
    fn ramps_interpolate() {
        let r = Ramp {
            from: 0.0,
            to: 1.0,
            started: 1.0,
            duration: 2.0,
        };
        assert_eq!(r.value(0.0), 0.0);
        assert_eq!(r.value(2.0), 0.5);
        assert_eq!(r.value(9.0), 1.0);
    }
}
