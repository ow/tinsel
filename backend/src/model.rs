//! Shared domain types, stored as JSON in SQLite and sent to the browser.

use crate::{color::Output, device};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// What kind of hardware a device is.
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum DeviceKind {
    /// A Twinkly string, over HTTP and realtime UDP.
    #[default]
    Twinkly,
    /// A LIFX bulb over the LAN protocol.
    Lifx,
}

/// A physical light: a Twinkly string or a LIFX bulb.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Device {
    #[serde(default)]
    pub kind: DeviceKind,
    pub id: String,
    pub name: String,
    pub ip: String,
    pub enabled: bool,
    pub led_count: usize,
    pub output: Output,
    /// Upper bound for the realtime frame rate.
    pub max_fps: f32,
    /// LIFX only: crossfade each frame into the next over this many
    /// milliseconds. 0 snaps. The bulb's own transition engine is much
    /// smoother than its matrix refresh, so a blend makes animations look
    /// fluid at low visible frame rates.
    #[serde(default = "default_lifx_blend")]
    pub lifx_blend_ms: u32,
    /// Prefer uploading loopable looks as movies over streaming them.
    #[serde(default)]
    pub prefer_movies: bool,
    /// Allow erasing every movie on the device (including Twinkly app ones)
    /// when its movie memory is full.
    #[serde(default)]
    pub allow_clearing_movies: bool,
    /// Last device information and mapping read from the string.
    #[serde(default)]
    pub info: Option<device::Gestalt>,
    /// LIFX vendor, product and firmware, read from the bulb.
    #[serde(default)]
    pub lifx: Option<device::lifx::Version>,
    #[serde(default)]
    pub layout: Option<device::Layout>,
    /// Where the LEDs are in the map this string is part of, when that map
    /// is in use. Kept with the map, not with the device: storage fills it
    /// in on reading.
    #[serde(skip)]
    pub space: Option<SpaceLayout>,
}

/// A string's LEDs in the space of a map: each axis runs 0..1 across the
/// whole map (x right, y up, z towards the first camera), so effects draw
/// one picture over every string in it.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct SpaceLayout {
    pub map: String,
    /// The map's width over its height.
    pub aspect: f32,
    pub points: Vec<[f32; 3]>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Default)]
#[serde(rename_all = "camelCase", tag = "kind")]
pub enum LayoutMode {
    /// The positions mapped in the Twinkly app.
    #[default]
    Device,
    /// A straight horizontal line in LED order.
    Linear,
    /// Strands of `strand` LEDs side by side, alternating direction when `zigzag`.
    Grid { strand: usize, zigzag: bool },
    /// A straight strip along the mapped positions' main direction.
    Along,
}

/// A controllable part of a device: what homectl and the UI see as one light.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Fixture {
    /// Also the MQTT id: `home/lights/twinkly/<id>`.
    pub id: String,
    pub name: String,
    pub device_id: String,
    pub start: usize,
    pub count: usize,
    #[serde(default)]
    pub reversed: bool,
    #[serde(default)]
    pub layout: LayoutMode,
    /// The light's own transitions; a slot without a list follows the
    /// transitions for all lights (`Settings::transitions`).
    #[serde(default)]
    pub transitions: LightTransitions,
    #[serde(default)]
    pub sort: i64,
    /// Whether seasonal playlists switch this light over when their season starts.
    #[serde(default = "yes")]
    pub seasonal: bool,
    /// Effect size: above 1 features look bigger (less of the effect shows),
    /// below 1 smaller. 0.25..4.
    #[serde(default = "one")]
    pub scale: f32,
    /// Lights in the same group (0 = A, up to `MAX_GROUP`) play a shared
    /// playlist in step; other groups play it on their own, avoiding the
    /// effect this group shows.
    #[serde(default)]
    pub group: u8,
}

/// The last light group (D).
pub const MAX_GROUP: u8 = 3;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct TransitionSpec {
    pub script_id: String,
    pub duration_ms: u32,
    #[serde(default)]
    pub params: Value,
}

impl TransitionSpec {
    pub fn new(script_id: &str, duration_ms: u32, params: Value) -> Self {
        Self {
            script_id: script_id.into(),
            duration_ms,
            params,
        }
    }
}

/// The transitions a slot can use; one is picked at random each time.
/// Sent and stored as a list. A single spec (the older format, and what
/// simple API clients send) reads as a list of one.
#[derive(Clone, Debug, Serialize, PartialEq, Default)]
#[serde(transparent)]
pub struct TransitionChoice(pub Vec<TransitionSpec>);

impl<'de> Deserialize<'de> for TransitionChoice {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Repr {
            One(TransitionSpec),
            Many(Vec<TransitionSpec>),
        }
        Ok(match Repr::deserialize(d)? {
            Repr::One(spec) => Self(vec![spec]),
            Repr::Many(list) => Self(list),
        })
    }
}

impl TransitionChoice {
    pub fn one(spec: TransitionSpec) -> Self {
        Self(vec![spec])
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn iter(&self) -> impl Iterator<Item = &TransitionSpec> {
        self.0.iter()
    }

    /// Picks one at random, avoiding `last` (the previous pick) while there
    /// is anything else to choose. `None` when the list is empty.
    pub fn pick(
        &self,
        last: Option<&TransitionSpec>,
        rng: &mut impl rand::Rng,
    ) -> Option<&TransitionSpec> {
        use rand::RngExt;
        let fresh: Vec<&TransitionSpec> = self.0.iter().filter(|s| Some(*s) != last).collect();
        let from: Vec<&TransitionSpec> = if fresh.is_empty() {
            self.0.iter().collect()
        } else {
            fresh
        };
        match from.len() {
            0 => None,
            1 => Some(from[0]),
            n => Some(from[rng.random_range(0..n)]),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Transitions {
    pub on: TransitionChoice,
    pub off: TransitionChoice,
    pub change: TransitionChoice,
}

impl Transitions {
    pub fn all(&self) -> impl Iterator<Item = &TransitionSpec> {
        self.on
            .iter()
            .chain(self.off.iter())
            .chain(self.change.iter())
    }
}

impl Default for Transitions {
    fn default() -> Self {
        Self {
            on: TransitionChoice::one(TransitionSpec::new(
                "wipe",
                1500,
                serde_json::json!({"direction": "up"}),
            )),
            off: TransitionChoice::one(TransitionSpec::new(
                "wipe",
                1500,
                serde_json::json!({"direction": "down"}),
            )),
            change: TransitionChoice::one(TransitionSpec::new("fade", 1200, Value::Null)),
        }
    }
}

/// The three transition slots.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Slot {
    On,
    Off,
    Change,
}

impl Transitions {
    pub fn slot(&self, slot: Slot) -> &TransitionChoice {
        match slot {
            Slot::On => &self.on,
            Slot::Off => &self.off,
            Slot::Change => &self.change,
        }
    }
}

/// A light's transitions: each slot either has the light's own list or is
/// `None` (sent as `null`) to follow the transitions for all lights, looked
/// up whenever one is used.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Default)]
#[serde(rename_all = "camelCase")]
pub struct LightTransitions {
    #[serde(default)]
    pub on: Option<TransitionChoice>,
    #[serde(default)]
    pub off: Option<TransitionChoice>,
    #[serde(default)]
    pub change: Option<TransitionChoice>,
}

impl LightTransitions {
    pub fn slot(&self, slot: Slot) -> Option<&TransitionChoice> {
        match slot {
            Slot::On => self.on.as_ref(),
            Slot::Off => self.off.as_ref(),
            Slot::Change => self.change.as_ref(),
        }
    }

    pub fn slot_mut(&mut self, slot: Slot) -> &mut Option<TransitionChoice> {
        match slot {
            Slot::On => &mut self.on,
            Slot::Off => &mut self.off,
            Slot::Change => &mut self.change,
        }
    }

    /// The list a slot uses: the light's own, or the one for all lights.
    pub fn effective<'a>(&'a self, slot: Slot, all: &'a Transitions) -> &'a TransitionChoice {
        self.slot(slot).unwrap_or_else(|| all.slot(slot))
    }

    /// The light's own transitions (not the ones it follows).
    pub fn own(&self) -> impl Iterator<Item = &TransitionSpec> {
        [&self.on, &self.off, &self.change]
            .into_iter()
            .flatten()
            .flat_map(|c| c.iter())
    }
}

/// App-wide settings, each stored under its own key.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Settings {
    /// Used by every light slot that has no list of its own.
    #[serde(default)]
    pub transitions: Transitions,
    /// Previews stretch a light's LEDs to fill the preview instead of
    /// keeping the light's proportions.
    #[serde(default = "yes")]
    pub fill_previews: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            transitions: Transitions::default(),
            fill_previews: true,
        }
    }
}

/// What a fixture shows when on: an effect with its settings.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Look {
    pub script_id: String,
    #[serde(default)]
    pub params: Value,
    /// `#rrggbb` per colour slot of the effect.
    #[serde(default)]
    pub colors: Vec<String>,
}

impl Default for Look {
    fn default() -> Self {
        Self {
            script_id: "solid".into(),
            params: Value::Object(Default::default()),
            colors: vec!["#ffb46b".into()],
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct FixtureState {
    pub power: bool,
    /// 0..1
    pub brightness: f32,
    pub look: Look,
    /// The preset the look came from, while unchanged.
    #[serde(default)]
    pub preset_id: Option<String>,
    /// The playlist choosing the look.
    #[serde(default)]
    pub playlist_id: Option<String>,
    /// Set while a playlist's schedule put it on, until the user picks
    /// something else.
    #[serde(default)]
    pub scheduled: Option<Box<Scheduled>>,
}

/// A scheduled playlist on a fixture and what to go back to afterwards.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Scheduled {
    pub playlist_id: String,
    /// Last day of the window, `YYYY-MM-DD`.
    pub until: String,
    pub resume: Selection,
}

/// What a fixture showed before a schedule took over.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Selection {
    pub look: Look,
    #[serde(default)]
    pub preset_id: Option<String>,
    #[serde(default)]
    pub playlist_id: Option<String>,
    /// An outer schedule that was showing (windows nest).
    #[serde(default)]
    pub scheduled: Option<Box<Scheduled>>,
}

impl Default for FixtureState {
    fn default() -> Self {
        Self {
            power: false,
            brightness: 1.0,
            look: Look::default(),
            preset_id: None,
            playlist_id: None,
            scheduled: None,
        }
    }
}

/// A saved look that homectl scenes and the UI can pick by name.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Preset {
    pub id: String,
    pub name: String,
    pub look: Look,
    #[serde(default)]
    pub sort: i64,
}

/// The user's own defaults for an effect, used wherever it shows without
/// those settings (picked on its own, in a playlist entry with no settings
/// of its own, its thumbnail). Holds only what differs from the script's
/// defaults, so later changes to the others still come through.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct EffectDefaults {
    #[serde(default)]
    pub params: serde_json::Map<String, Value>,
    /// `#rrggbb` by colour slot id.
    #[serde(default)]
    pub colors: std::collections::BTreeMap<String, String>,
}

impl EffectDefaults {
    pub fn is_empty(&self) -> bool {
        self.params.is_empty() && self.colors.is_empty()
    }
}

/// One look in a playlist and how long it shows.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct PlaylistEntry {
    pub script_id: String,
    /// When set (and the preset exists), the preset's look is shown instead.
    #[serde(default)]
    pub preset_id: Option<String>,
    #[serde(default)]
    pub params: Value,
    #[serde(default)]
    pub colors: Vec<String>,
    #[serde(default = "default_entry_s")]
    pub duration_s: f64,
    /// Disabled entries are skipped.
    #[serde(default = "yes")]
    pub enabled: bool,
}

fn default_entry_s() -> f64 {
    60.0
}

fn one() -> f32 {
    1.0
}

fn default_lifx_blend() -> u32 {
    100
}

fn yes() -> bool {
    true
}

/// When a playlist is in season, every year.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(untagged)]
pub enum Season {
    /// `MM-DD` to `MM-DD`, both included; may wrap over the new year.
    Dates { from: String, to: String },
    /// Days relative to (Gregorian) Easter Sunday, both included.
    Easter { easter: [i32; 2] },
    /// Days relative to Midsummer Eve (the Friday from June 19 to 25).
    Midsummer { midsummer: [i32; 2] },
}

/// Looks shown one after another; homectl and the UI pick it like a preset.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Playlist {
    pub id: String,
    pub name: String,
    pub entries: Vec<PlaylistEntry>,
    #[serde(default)]
    pub shuffle: bool,
    /// Used between entries instead of the light's own change transitions;
    /// empty: the light's.
    #[serde(default)]
    pub transitions: TransitionChoice,
    #[serde(default)]
    pub season: Option<Season>,
    /// Put the playlist on by itself when its season starts.
    #[serde(default)]
    pub auto_enabled: bool,
    /// The lights the schedule applies to; none: all of them.
    #[serde(default)]
    pub lights: Option<Vec<String>>,
    /// Added by the app (and still editable).
    #[serde(default)]
    pub builtin: bool,
    /// Effects the user took out of a built-in playlist, so new built-in
    /// effects are added but these don't come back.
    #[serde(default)]
    pub removed: Vec<String>,
    #[serde(default)]
    pub sort: i64,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum ScriptKind {
    Effect,
    Transition,
}

/// A script and the source of one of its versions.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ScriptSource {
    pub id: String,
    pub version: i64,
    pub kind: ScriptKind,
    pub source: String,
}

impl ScriptSource {
    /// The key under which a runtime registers this version.
    pub fn key(&self) -> String {
        format!("{}@{}", self.id, self.version)
    }
}

/// Lower-case slug for ids.
pub fn slug(name: &str) -> String {
    let mut out = String::new();
    for c in name.trim().to_lowercase().chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c);
        } else if !out.ends_with('-') && !out.is_empty() {
            out.push('-');
        }
    }
    out.trim_end_matches('-').to_string()
}

// ---- Maps: several strings in one space ----------------------------------

/// How an LED's place in a map is known.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum LedFix {
    /// Where the rays from two or more angles cross.
    Crossed,
    /// Seen from one angle only: on that ray, as deep as its neighbours.
    Ray,
    /// Not seen: between its neighbours along the string.
    Between,
    /// The map has a single angle so far: flat, as in that picture.
    Flat,
    /// Nothing to go by.
    Unknown,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct MapDevice {
    pub device_id: String,
    pub name: String,
    pub led_count: usize,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct MapLed {
    /// x right, y up, z towards the first camera; the whole map spans
    /// about one unit.
    pub at: [f32; 3],
    pub fix: LedFix,
    /// Angles that agree on it.
    pub views: u8,
    /// 0 (a guess) to 1 (pinned down); what the lights show red to green.
    pub confidence: f32,
}

/// One LED in one scan: its index among all the map's LEDs, its place in
/// the picture in pixels, and how clear the reading was (0..1).
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq)]
pub struct MapSighting(pub u32, pub f32, pub f32, pub f32);

/// One scan of the map from one spot.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct MapView {
    pub id: String,
    pub created: i64,
    pub width: u32,
    pub height: u32,
    pub sightings: Vec<MapSighting>,
    /// How far the camera moved during the scan, in pixels.
    #[serde(default)]
    pub drift: f32,
    /// Share of the lit picture that washed out to white.
    #[serde(default)]
    pub washed_out: f32,
    /// Where the camera stood and which way it looked, once the map could
    /// relate this angle to the others.
    #[serde(default)]
    pub position: Option<[f32; 3]>,
    #[serde(default)]
    pub forward: Option<[f32; 3]>,
    /// Sightings that agree with the solved map.
    #[serde(default)]
    pub agreed: usize,
    /// What the camera reported about itself, when the phone app took the
    /// scan.
    #[serde(default)]
    pub camera: Option<ViewCamera>,
    /// Optional per-LED LiDAR depth measurements in metres, `(led, depth_m)`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub depths: Vec<(u32, f32)>,
}

/// A map's place in one ARKit tracking session.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct MapWorld {
    pub session: String,
    /// Map coordinates to that session's world (metres, y up), 16 numbers
    /// column by column.
    pub to_world: [f32; 16],
}

/// A phone camera's own account of a picture, as ARKit gives it.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ViewCamera {
    /// Focal lengths and optical centre in pixels of a picture `width` by
    /// `height`.
    pub fx: f32,
    pub fy: f32,
    pub cx: f32,
    pub cy: f32,
    pub width: f32,
    pub height: f32,
    /// Camera to world, column by column: metres, y up, the camera looking
    /// along its own −z with +y to its top.
    pub transform: [f32; 16],
    /// The tracking session the transform belongs to.
    pub session: String,
    /// Whether ARKit tracking was `.normal` when the scan was taken.
    #[serde(default = "yes")]
    pub tracking_normal: bool,
}

/// Several strings mapped into one space with a camera.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SpaceMap {
    pub id: String,
    pub name: String,
    /// The strings, in the order their LEDs are numbered across the map.
    pub devices: Vec<MapDevice>,
    #[serde(default)]
    pub views: Vec<MapView>,
    /// Every LED of every string, in that order.
    #[serde(default)]
    pub leds: Vec<MapLed>,
    /// What the camera sees along the picture's long side, in degrees, as
    /// the solver worked it out.
    #[serde(default)]
    pub field_of_view: Option<f32>,
    /// How far the angles disagree on average, in thousandths of the
    /// picture's long side.
    #[serde(default)]
    pub error: Option<f32>,
    /// The longest side of the lights in metres, when a tracking camera
    /// measured it.
    #[serde(default)]
    pub span_m: Option<f32>,
    /// Where the map sits in the phone's own tracked space, when it was
    /// built on one: lets the app draw the LEDs over the camera picture.
    #[serde(default)]
    pub world: Option<MapWorld>,
    /// Why the angles couldn't be put together, when they couldn't.
    #[serde(default)]
    pub problem: Option<String>,
    /// Whether the lights use this map: effects then run across all its
    /// strings as one.
    #[serde(default)]
    pub applied: bool,
    #[serde(default)]
    pub updated: i64,
}

impl SpaceMap {
    pub fn led_count(&self) -> usize {
        self.devices.iter().map(|d| d.led_count).sum()
    }

    /// Where each string's LEDs start in the map's numbering.
    pub fn offsets(&self) -> Vec<usize> {
        self.devices
            .iter()
            .scan(0, |at, d| {
                let start = *at;
                *at += d.led_count;
                Some(start)
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn spec(id: &str) -> TransitionSpec {
        TransitionSpec::new(id, 1000, Value::Null)
    }

    #[test]
    fn devices_default_to_twinkly_and_read_lifx() {
        let mut v = json!({
            "id": "lamp", "name": "Lamp", "ip": "192.0.2.30", "enabled": true,
            "ledCount": 26, "maxFps": 20,
            "output": {"order": "RGB", "gamma": 2.2, "gains": [1.0, 1.0, 1.0], "white": 1.0}
        });
        let old: Device = serde_json::from_value(v.clone()).unwrap();
        assert_eq!(old.kind, DeviceKind::Twinkly);
        assert!(old.lifx.is_none());

        v["kind"] = json!("lifx");
        v["lifx"] = json!({"vendor": 1, "product": 57, "firmware": 0x03030105u32});
        let bulb: Device = serde_json::from_value(v).unwrap();
        assert_eq!(bulb.kind, DeviceKind::Lifx);
        assert_eq!(bulb.lifx.unwrap().product, 57);
        assert_eq!(bulb.lifx_blend_ms, 100, "frame blending on by default");
    }

    #[test]
    fn picks_never_repeat_straight_away() {
        let mut rng = rand::rng();
        let choice = TransitionChoice(vec![spec("fade"), spec("wipe"), spec("iris")]);
        let mut last: Option<TransitionSpec> = None;
        let mut seen = std::collections::HashSet::new();
        for _ in 0..200 {
            let pick = choice.pick(last.as_ref(), &mut rng).unwrap().clone();
            assert_ne!(Some(&pick), last.as_ref());
            seen.insert(pick.script_id.clone());
            last = Some(pick);
        }
        assert_eq!(seen.len(), 3, "every transition gets picked");
        // Two alternate.
        let two = TransitionChoice(vec![spec("fade"), spec("wipe")]);
        let first = two.pick(None, &mut rng).unwrap().clone();
        let second = two.pick(Some(&first), &mut rng).unwrap();
        assert_ne!(&first, second);
    }

    #[test]
    fn single_and_empty_choices() {
        let mut rng = rand::rng();
        let one = TransitionChoice::one(spec("fade"));
        // A single transition is used every time, even right after itself.
        assert_eq!(one.pick(Some(&spec("fade")), &mut rng), Some(&spec("fade")));
        assert_eq!(one.pick(None, &mut rng), Some(&spec("fade")));
        assert_eq!(TransitionChoice::default().pick(None, &mut rng), None);
        // Duplicates don't leave nothing to pick.
        let same = TransitionChoice(vec![spec("fade"), spec("fade")]);
        assert_eq!(
            same.pick(Some(&spec("fade")), &mut rng),
            Some(&spec("fade"))
        );
    }

    #[test]
    fn light_slots_follow_the_lists_for_all_lights() {
        let all = Transitions::default();
        let mut own = LightTransitions::default();
        assert_eq!(own.effective(Slot::Change, &all), &all.change);
        assert_eq!(own.own().count(), 0);
        own.change = Some(TransitionChoice(vec![spec("iris"), spec("push")]));
        own.off = Some(TransitionChoice::default());
        assert_eq!(own.effective(Slot::Change, &all).0.len(), 2);
        assert!(
            own.effective(Slot::Off, &all).is_empty(),
            "own empty: instant"
        );
        assert_eq!(own.effective(Slot::On, &all), &all.on);
        assert_eq!(own.own().count(), 2);
        // Followed slots are sent as null; older data (full lists) reads as own.
        let v = serde_json::to_value(&own).unwrap();
        assert_eq!(v["on"], Value::Null);
        let old: LightTransitions = serde_json::from_value(json!({
            "on": {"scriptId": "wipe", "durationMs": 1500},
            "off": [],
        }))
        .unwrap();
        assert_eq!(old.on.unwrap().0.len(), 1);
        assert_eq!(old.off, Some(TransitionChoice::default()));
        assert_eq!(old.change, None);
    }

    #[test]
    fn reads_single_transitions_from_older_data() {
        let old = json!({
            "on": {"scriptId": "wipe", "durationMs": 1500, "params": {"direction": "up"}},
            "off": {"scriptId": "wipe", "durationMs": 1500},
            "change": [
                {"scriptId": "fade", "durationMs": 1200, "params": null},
                {"scriptId": "iris", "durationMs": 900, "params": {"rim": 0.3}}
            ]
        });
        let t: Transitions = serde_json::from_value(old).unwrap();
        assert_eq!(t.on.0.len(), 1);
        assert_eq!(t.on.0[0].params, json!({"direction": "up"}));
        assert_eq!(t.off.0[0].params, Value::Null);
        assert_eq!(t.change.0[1].script_id, "iris");
        // Written back as lists.
        let back = serde_json::to_value(&t).unwrap();
        assert!(back["on"].is_array());
        assert_eq!(serde_json::from_value::<Transitions>(back).unwrap(), t);
        // Playlists from before playlist transitions have none.
        let p: Playlist = serde_json::from_value(json!({
            "id": "calm", "name": "Calm", "entries": []
        }))
        .unwrap();
        assert!(p.transitions.is_empty());
        assert!(
            serde_json::from_value::<Transitions>(json!({"on": 3, "off": [], "change": []}))
                .is_err()
        );
    }
}
