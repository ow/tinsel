//! Mapping several strings into one shared space with an iPhone's camera.
//!
//! A map names the strings it covers. Scanning it from one spot goes like
//! this: the strings cycle an extended-Hamming binary code ([`binary`]), the
//! iPhone captures and decodes a full round on-device at 60 fps, and sends the
//! decoded sightings plus its ARKit pose (and optional LiDAR depths) to the
//! server. One view gives a flat picture of the lights. From the second on,
//! [`sfm`] works out where each camera stood and where the LEDs are in space,
//! and every further angle pins more LEDs down and tightens the ones already
//! known.
//!
//! Each LED carries a confidence, which the strings can show from red to
//! green, so it is plain on the lights themselves where another angle
//! would help. A map that is put to use hands every string its LEDs'
//! places in the shared space ([`space_layouts`]); effects then draw one
//! picture across all of them.

pub mod binary;
pub mod sfm;
#[cfg(test)]
pub mod synth;

use crate::model::{LedFix, MapLed, MapSighting, SpaceLayout, SpaceMap};
use nalgebra::{Matrix3, Vector3};

type V3 = Vector3<f64>;

/// The longest gap between LEDs along a string, compared with the string's
/// usual gap, before an LED counts as a misreading.
const STRAY: f64 = 6.0;

fn unknown() -> MapLed {
    MapLed {
        at: [0.0; 3],
        fix: LedFix::Unknown,
        views: 0,
        confidence: 0.0,
    }
}

/// Works the map out again from its views: every LED's place and how sure
/// it is, and where each camera stood.
pub fn rebuild(map: &mut SpaceMap) {
    let total = map.led_count();
    map.leds = vec![unknown(); total];
    map.problem = None;
    map.span_m = None;
    map.world = None;
    map.field_of_view = None;
    map.error = None;
    for v in &mut map.views {
        v.position = None;
        v.forward = None;
        v.agreed = 0;
        v.sightings.retain(|s| (s.0 as usize) < total);
    }
    if map.views.is_empty() {
        return;
    }
    let solved = if map.views.len() >= 2 {
        let views: Vec<sfm::View> = map
            .views
            .iter()
            .map(|v| sfm::View {
                width: v.width as f64,
                height: v.height as f64,
                sightings: v
                    .sightings
                    .iter()
                    .map(|s| (s.0, s.1 as f64, s.2 as f64))
                    .collect(),
                known: v.camera.as_ref().and_then(|c| known(c, v.width)),
            })
            .collect();
        match sfm::solve(&views) {
            Ok(s) => Some(s),
            Err(e) => {
                map.problem = Some(e);
                None
            }
        }
    } else {
        None
    };
    match solved {
        Some(solved) => in_space(map, solved),
        None => flat(map),
    }
    for (start, d) in map.offsets().into_iter().zip(&map.devices) {
        fill_string(&mut map.leds[start..start + d.led_count]);
    }
}

/// A phone's account of its camera in the solver's terms. The picture may
/// have been resized since the lens was described; the solver's camera
/// looks along +z with y down, ARKit's along −z with y up.
fn known(camera: &crate::model::ViewCamera, width: u32) -> Option<sfm::Known> {
    let t = camera.transform.map(|v| v as f64);
    if camera.width <= 0.0 || camera.fx <= 0.0 || t.iter().any(|v| !v.is_finite()) {
        return None;
    }
    let scale = width as f64 / camera.width as f64;
    // Columns of the camera-to-world turn are the camera's axes in the world.
    let (right, top, back) = (
        V3::new(t[0], t[1], t[2]),
        V3::new(t[4], t[5], t[6]),
        V3::new(t[8], t[9], t[10]),
    );
    let at = V3::new(t[12], t[13], t[14]);
    let r = Matrix3::from_rows(&[right.transpose(), -top.transpose(), -back.transpose()]);
    if (r.determinant() - 1.0).abs() > 0.05 {
        return None;
    }
    Some(sfm::Known {
        focal: (camera.fx + camera.fy) as f64 / 2.0 * scale,
        centre: (camera.cx as f64 * scale, camera.cy as f64 * scale),
        pose: sfm::Pose { r, t: -(r * at) },
        session: camera.session.clone(),
        tracking_normal: camera.tracking_normal,
    })
}

/// With one angle (or angles that can't be related), the lights are laid
/// out as the camera saw them: right for width and height, with no depth.
fn flat(map: &mut SpaceMap) {
    let Some(view) = map.views.iter().max_by_key(|v| v.sightings.len()) else {
        return;
    };
    let long = view.width.max(view.height).max(1) as f32;
    for &MapSighting(led, x, y, quality) in &view.sightings {
        map.leds[led as usize] = MapLed {
            at: [
                (x - view.width as f32 / 2.0) / long,
                -(y - view.height as f32 / 2.0) / long,
                0.0,
            ],
            fix: LedFix::Flat,
            views: 1,
            // Never past a third: flat is as good as one angle gets.
            confidence: 0.1 + 0.2 * quality.clamp(0.0, 1.0),
        };
    }
}

/// Which way is up, going by how the cameras were held. A phone is held
/// level from side to side whichever way it is tilted, so every camera's
/// "right" lies flat, and up is the one direction square to all of them.
/// Cameras that all faced the same way can't say; then it's simply the
/// way their tops pointed.
fn up_of(poses: &[&sfm::Pose]) -> V3 {
    let tops: V3 = poses.iter().map(|p| -p.r.row(1).transpose()).sum();
    let tops = tops.normalize();
    let mut spread = Matrix3::zeros();
    for p in poses {
        let right: V3 = p.r.row(0).transpose();
        spread += right * right.transpose();
    }
    let eig = spread.symmetric_eigen();
    let mut order = [0, 1, 2];
    order.sort_by(|&a, &b| eig.eigenvalues[a].total_cmp(&eig.eigenvalues[b]));
    if eig.eigenvalues[order[1]] < 0.03 * eig.eigenvalues[order[2]] {
        return tops;
    }
    let up: V3 = eig.eigenvectors.column(order[0]).into_owned();
    // Tilting the phone leans its top, never past the horizontal.
    if up.dot(&tops) < 0.0 { -up } else { up }
}

fn in_space(map: &mut SpaceMap, solved: sfm::Solved) {
    let placed: Vec<&sfm::Pose> = solved.poses.iter().flatten().collect();
    // The map's own axes: y up, z from the lights towards the first camera
    // (kept level), x to that camera's right; centred on the lights and
    // sized so the longest side is one unit.
    let up = solved.up.unwrap_or_else(|| up_of(&placed));
    let (mut lo, mut hi) = (V3::repeat(f64::MAX), V3::repeat(f64::MIN));
    for p in solved.points.values() {
        lo = lo.inf(&p.at);
        hi = hi.sup(&p.at);
    }
    let centre = (lo + hi) / 2.0;
    let towards = placed[0].centre() - centre;
    let level = towards - up * towards.dot(&up);
    let z = if level.norm() > 1e-9 {
        level.normalize()
    } else {
        // Straight above or below: any level direction will do.
        up.cross(&V3::x()).normalize()
    };
    let x = up.cross(&z);
    let turn = Matrix3::from_rows(&[x.transpose(), up.transpose(), z.transpose()]);
    let (mut lo, mut hi) = (V3::repeat(f64::MAX), V3::repeat(f64::MIN));
    for p in solved.points.values() {
        let q = turn * (p.at - centre);
        lo = lo.inf(&q);
        hi = hi.sup(&q);
    }
    let middle = (lo + hi) / 2.0;
    let size = (hi - lo).max().max(1e-9);
    let place = |p: &V3| (turn * (p - centre) - middle) / size;
    map.span_m = solved.per_metre.map(|k| (size / k) as f32);
    // Back from map coordinates to the tracker's world: undo the map's own
    // placing, then the little the scale slipped about the camera that was
    // held still.
    if let (Some((session, anchor)), Some(k)) = (&solved.tracking, solved.per_metre) {
        let back = turn.transpose();
        let linear = back * (size / k);
        let shift = (back * middle + centre - anchor) / k + anchor;
        let mut to_world = [0.0f32; 16];
        for c in 0..3 {
            for r in 0..3 {
                to_world[c * 4 + r] = linear[(r, c)] as f32;
            }
            to_world[12 + c] = shift[c] as f32;
        }
        to_world[15] = 1.0;
        map.world = Some(crate::model::MapWorld {
            session: session.clone(),
            to_world,
        });
    }
    let f32s = |v: V3| [v.x as f32, v.y as f32, v.z as f32];

    for (&led, p) in &solved.points {
        // Rays that cross at a fair angle and agree closely pin an LED
        // down; a third angle makes sure none of them was a misreading.
        let angle = (p.angle / 0.2).clamp(0.25, 1.0);
        let fit = 1.0 / (1.0 + (p.error / 0.0025).powi(2));
        let backing = if p.views >= 3 { 1.0 } else { 0.8 };
        map.leds[led as usize] = MapLed {
            at: f32s(place(&p.at)),
            fix: LedFix::Crossed,
            views: p.views.min(255) as u8,
            confidence: (0.5 + 0.5 * angle * fit * backing) as f32,
        };
    }
    let offsets = map.offsets();
    for (&start, d) in offsets.iter().zip(&map.devices) {
        drop_strays(&mut map.leds[start..start + d.led_count]);
    }
    // LEDs that one placed camera saw and no other: somewhere along that
    // camera's ray, using LiDAR depth when available or as deep as their
    // neighbours on the string.
    let mut rays: Vec<(usize, V3, V3, f32, Option<f64>)> = Vec::new();
    for ((view, pose), &focal) in map.views.iter().zip(&solved.poses).zip(&solved.focals) {
        let Some(pose) = pose else { continue };
        let long = view.width.max(view.height).max(1) as f64;
        let (cx, cy) = match view.camera.as_ref().and_then(|c| known(c, view.width)) {
            Some(k) => k.centre,
            None => (view.width as f64 / 2.0, view.height as f64 / 2.0),
        };
        let depth_map: std::collections::HashMap<u32, f32> = view.depths.iter().copied().collect();
        for &MapSighting(led, x, y, quality) in &view.sightings {
            if map.leds[led as usize].fix != LedFix::Unknown {
                continue;
            }
            let d_cam = V3::new(
                (x as f64 - cx) / long / focal,
                (y as f64 - cy) / long / focal,
                1.0,
            );
            let d_cam_unit = d_cam.normalize();
            let d = pose.r.transpose() * d_cam_unit;
            // ARKit sceneDepth is z-depth along optical axis; convert to
            // distance along the unit ray in map units.
            let lidar_dist = depth_map.get(&led).and_then(|&z_m| {
                let k = solved.per_metre?;
                if z_m > 0.1 && d_cam_unit.z > 0.1 {
                    Some((z_m as f64 / d_cam_unit.z) * k / size)
                } else {
                    None
                }
            });
            rays.push((
                led as usize,
                place(&pose.centre()),
                (turn * d).normalize(),
                quality,
                lidar_dist,
            ));
        }
    }
    let known = map.leds.clone();
    let mut disputed = Vec::new();
    for (led, from, along, quality, lidar_dist) in rays {
        if map.leds[led].fix != LedFix::Unknown {
            // Two cameras saw it and disagreed: no telling which was right.
            disputed.push(led);
            continue;
        }
        let (depth, conf) = if let Some(d) = lidar_dist {
            (d, 0.55 + 0.15 * quality.clamp(0.0, 1.0))
        } else {
            let string = offsets.partition_point(|&o| o <= led) - 1;
            let (start, count) = (offsets[string], map.devices[string].led_count);
            let Some(guess) = between(&known[start..start + count], led - start) else {
                continue;
            };
            let guess = V3::new(guess[0] as f64, guess[1] as f64, guess[2] as f64);
            let d = (guess - from).dot(&along);
            (d, 0.3 + 0.1 * quality.clamp(0.0, 1.0))
        };
        if depth <= 0.0 {
            continue;
        }
        map.leds[led] = MapLed {
            at: f32s(from + along * depth),
            fix: LedFix::Ray,
            views: 1,
            confidence: conf,
        };
    }
    for led in disputed {
        map.leds[led] = unknown();
    }

    let leds = &map.leds;
    for (view, pose) in map.views.iter_mut().zip(&solved.poses) {
        let Some(pose) = pose else { continue };
        view.position = Some(f32s(place(&pose.centre())));
        view.forward = Some(f32s(turn * pose.r.row(2).transpose()));
        view.agreed = view
            .sightings
            .iter()
            .filter(|s| leds[s.0 as usize].fix == LedFix::Crossed)
            .count();
    }
    map.field_of_view = solved
        .focals
        .first()
        .map(|f| (2.0 * (0.5 / f).atan().to_degrees()) as f32);
    map.error = Some((solved.error * 1000.0) as f32);
    if solved.poses.iter().any(Option::is_none) {
        map.problem = Some(
            "Some angles share too few lights with the others to be placed. Scan one from \
             a spot between them and they will fall into place."
                .into(),
        );
    }
}

fn distance(a: &MapLed, b: &MapLed) -> f64 {
    (0..3)
        .map(|k| ((a.at[k] - b.at[k]) as f64).powi(2))
        .sum::<f64>()
        .sqrt()
}

/// Forgets the LEDs of one string that sit far from both their neighbours
/// along the string while those neighbours sit close to each other: a wire
/// can't jump away and back.
fn drop_strays(leds: &mut [MapLed]) {
    let known: Vec<usize> = (0..leds.len())
        .filter(|&i| leds[i].fix == LedFix::Crossed)
        .collect();
    if known.len() < 5 {
        return;
    }
    // The usual gap per step along the string.
    let mut gaps: Vec<f64> = known
        .windows(2)
        .map(|w| distance(&leds[w[0]], &leds[w[1]]) / (w[1] - w[0]) as f64)
        .collect();
    gaps.sort_by(f64::total_cmp);
    let usual = gaps[gaps.len() / 2].max(1e-4);
    let far = |a: usize, b: usize| distance(&leds[a], &leds[b]) > STRAY * usual * (b - a) as f64;
    let strays: Vec<usize> = (0..known.len())
        .filter(|&k| {
            let before = k.checked_sub(1).map(|j| known[j]);
            let after = known.get(k + 1).copied();
            match (before, after) {
                (Some(b), Some(a)) => far(b, known[k]) && far(known[k], a) && !far(b, a),
                // An end LED has one neighbour; go by the one beyond it.
                (None, Some(a)) => {
                    far(known[k], a) && known.get(k + 2).is_some_and(|&n| !far(a, n))
                }
                (Some(b), None) => far(b, known[k]) && k >= 2 && !far(known[k - 2], b),
                (None, None) => false,
            }
        })
        .map(|k| known[k])
        .collect();
    for i in strays {
        leds[i] = unknown();
    }
}

/// Where LED `i` of a string would be going by its nearest placed
/// neighbours along the string: between the two, or beside the only one.
fn between(leds: &[MapLed], i: usize) -> Option<[f32; 3]> {
    let placed = |l: &MapLed| matches!(l.fix, LedFix::Crossed | LedFix::Flat);
    let before = (0..i).rev().find(|&j| placed(&leds[j]));
    let after = (i + 1..leds.len()).find(|&j| placed(&leds[j]));
    match (before, after) {
        (Some(b), Some(a)) => {
            let t = (i - b) as f32 / (a - b) as f32;
            Some(std::array::from_fn(|k| {
                leds[b].at[k] + (leds[a].at[k] - leds[b].at[k]) * t
            }))
        }
        (Some(j), None) | (None, Some(j)) => Some(leds[j].at),
        (None, None) => None,
    }
}

/// Gives the LEDs of one string that nothing saw a place between their
/// neighbours, so an effect still runs through them sensibly. The further
/// from an LED that was seen, the less sure.
fn fill_string(leds: &mut [MapLed]) {
    let known = leds.to_vec();
    let seen = |l: &MapLed| matches!(l.fix, LedFix::Crossed | LedFix::Flat);
    for (i, led) in leds.iter_mut().enumerate() {
        if led.fix != LedFix::Unknown {
            continue;
        }
        let Some(at) = between(&known, i) else {
            continue;
        };
        let before = (0..i).rev().find(|&j| seen(&known[j])).map(|j| i - j);
        let after = (i + 1..known.len())
            .find(|&j| seen(&known[j]))
            .map(|j| j - i);
        let nearest = before.into_iter().chain(after).min().unwrap_or(usize::MAX);
        *led = MapLed {
            at,
            fix: LedFix::Between,
            views: 0,
            confidence: (0.25 - 0.02 * nearest as f32).max(0.05),
        };
    }
}

/// Each string's LEDs in the map's space, every axis 0..1 across the map:
/// what the lights are laid out by when the map is in use. Empty when the
/// map has nothing to go by yet.
pub fn space_layouts(map: &SpaceMap) -> Vec<(String, SpaceLayout)> {
    let placed: Vec<&MapLed> = map
        .leds
        .iter()
        .filter(|l| l.fix != LedFix::Unknown)
        .collect();
    if placed.is_empty() || map.leds.len() != map.led_count() {
        return Vec::new();
    }
    let mut lo = [f32::MAX; 3];
    let mut hi = [f32::MIN; 3];
    for l in &placed {
        for k in 0..3 {
            lo[k] = lo[k].min(l.at[k]);
            hi[k] = hi[k].max(l.at[k]);
        }
    }
    // Guard against a single stray depth outlier squishing the whole 0..1
    // effect space: if the raw span is much wider than the 2nd..98th
    // percentile span, clamp the bounding box to a padded robust range.
    if placed.len() >= 20 {
        for k in 0..3 {
            let mut vals: Vec<f32> = placed.iter().map(|l| l.at[k]).collect();
            vals.sort_by(f32::total_cmp);
            let lo_idx = (vals.len() * 3 / 100).max(1);
            let hi_idx = (vals.len() * 97 / 100).min(vals.len() - 2);
            let p03 = vals[lo_idx];
            let p97 = vals[hi_idx];
            let p_span = p97 - p03;
            let raw_span = hi[k] - lo[k];
            if p_span > 1e-4 && raw_span > 1.8 * p_span {
                lo[k] = lo[k].max(p03 - 0.15 * p_span);
                hi[k] = hi[k].min(p97 + 0.15 * p_span);
            }
        }
    }
    let span: [f32; 3] = std::array::from_fn(|k| hi[k] - lo[k]);
    let aspect = if span[0] > 1e-4 && span[1] > 1e-4 {
        span[0] / span[1]
    } else {
        1.0
    };
    map.offsets()
        .into_iter()
        .zip(&map.devices)
        .map(|(start, d)| {
            let points = map.leds[start..start + d.led_count]
                .iter()
                .map(|l| {
                    std::array::from_fn(|k| {
                        if l.fix == LedFix::Unknown || span[k] <= 1e-4 {
                            0.5
                        } else {
                            ((l.at[k] - lo[k]) / span[k]).clamp(0.0, 1.0)
                        }
                    })
                })
                .collect();
            (
                d.device_id.clone(),
                SpaceLayout {
                    map: map.id.clone(),
                    aspect,
                    points,
                },
            )
        })
        .collect()
}

/// What each string shows to tell how well its LEDs are placed: red for a
/// guess through amber to green for pinned down, per string in map order.
pub fn quality_colors(map: &SpaceMap, brightness: u8) -> Vec<(String, Vec<[u8; 3]>)> {
    map.offsets()
        .into_iter()
        .zip(&map.devices)
        .map(|(start, d)| {
            let colors = (start..start + d.led_count)
                .map(|i| {
                    let c = map
                        .leds
                        .get(i)
                        .map_or(0.0, |l| l.confidence)
                        .clamp(0.0, 1.0);
                    // Red at 0, green at 1; never the blue the scan uses.
                    let (r, g) = if c < 0.5 {
                        (1.0, c * 2.0)
                    } else {
                        (2.0 - c * 2.0, 1.0)
                    };
                    [
                        (r * brightness as f32) as u8,
                        (g * brightness as f32) as u8,
                        0,
                    ]
                })
                .collect();
            (d.device_id.clone(), colors)
        })
        .collect()
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::model::{MapDevice, MapView};

    pub fn demo_map(counts: &[usize]) -> SpaceMap {
        SpaceMap {
            id: "m".into(),
            name: "Front yard".into(),
            devices: counts
                .iter()
                .enumerate()
                .map(|(i, &n)| MapDevice {
                    device_id: format!("d{i}"),
                    name: format!("String {i}"),
                    led_count: n,
                })
                .collect(),
            views: Vec::new(),
            leds: Vec::new(),
            field_of_view: None,
            error: None,
            span_m: None,
            world: None,
            problem: None,
            applied: false,
            updated: 0,
        }
    }

    /// Scans the demo scene from the `i`th spot by projecting visible LEDs.
    pub fn scan(map: &mut SpaceMap, scene: &synth::Scene, i: usize) {
        let cam = synth::Camera::orbit(i, 960, 540);
        let sightings: Vec<MapSighting> = scene
            .visible(&cam)
            .into_iter()
            .filter_map(|led| {
                let (x, y, _) = cam.project(scene.leds[led].at)?;
                Some(MapSighting(led as u32, x as f32, y as f32, 0.9))
            })
            .collect();
        map.views.push(MapView {
            id: format!("v{i}"),
            created: 0,
            width: cam.width as u32,
            height: cam.height as u32,
            sightings,
            drift: 0.0,
            washed_out: 0.0,
            position: None,
            forward: None,
            agreed: 0,
            camera: None,
            depths: Vec::new(),
        });
    }

    fn count(map: &SpaceMap, fix: LedFix) -> usize {
        map.leds.iter().filter(|l| l.fix == fix).count()
    }

    #[test]
    fn each_angle_makes_the_map_surer() {
        let counts = [160, 90, 70, 60];
        let scene = synth::Scene::demo(&counts);
        let mut map = demo_map(&counts);
        rebuild(&mut map);
        assert_eq!(count(&map, LedFix::Unknown), 380);

        // One angle: flat, and nowhere near sure.
        scan(&mut map, &scene, 0);
        rebuild(&mut map);
        assert!(count(&map, LedFix::Flat) > 250);
        assert_eq!(count(&map, LedFix::Crossed), 0);
        assert!(map.leds.iter().all(|l| l.confidence <= 0.3));
        assert!(map.leds.iter().all(|l| l.at[2] == 0.0));

        // Two: the lights both saw are in space.
        scan(&mut map, &scene, 1);
        rebuild(&mut map);
        let two = count(&map, LedFix::Crossed);
        assert!(two > 200, "{two} crossed");
        assert_eq!(count(&map, LedFix::Flat), 0);
        assert!(map.problem.is_none(), "{:?}", map.problem);
        let sure = |m: &SpaceMap| m.leds.iter().map(|l| l.confidence).sum::<f32>();
        let before = sure(&map);

        // Four: more of them, and surer.
        scan(&mut map, &scene, 2);
        scan(&mut map, &scene, 3);
        rebuild(&mut map);
        assert!(count(&map, LedFix::Crossed) > two);
        assert!(sure(&map) > before * 1.1);
        assert!(
            map.views
                .iter()
                .all(|v| v.position.is_some() && v.agreed > 100)
        );
        let fov = map.field_of_view.unwrap();
        assert!((fov - 62.0).abs() < 6.0, "{fov}°");
        // Every LED has a place, seen or not.
        assert_eq!(count(&map, LedFix::Unknown), 0);
    }

    #[test]
    fn the_space_is_upright_and_faces_the_first_camera() {
        let counts = [160, 90, 70, 60];
        let scene = synth::Scene::demo(&counts);
        let mut map = demo_map(&counts);
        for i in 0..4 {
            scan(&mut map, &scene, i);
        }
        rebuild(&mut map);
        // The pillar (string 1) stands straight: the middle of its top
        // turns is right above the middle of its bottom ones.
        let pillar: Vec<&MapLed> = map.leds[160..250]
            .iter()
            .filter(|l| l.fix == LedFix::Crossed)
            .collect();
        let middle = |leds: &[&MapLed]| -> [f32; 3] {
            std::array::from_fn(|k| leds.iter().map(|l| l.at[k]).sum::<f32>() / leds.len() as f32)
        };
        let third = pillar.len() / 3;
        let (bottom, top) = (
            middle(&pillar[..third]),
            middle(&pillar[pillar.len() - third..]),
        );
        let rise = top[1] - bottom[1];
        let lean = (top[0] - bottom[0]).hypot(top[2] - bottom[2]);
        assert!(rise > 0.1 && lean < rise * 0.12, "rise {rise}, lean {lean}");
        // The driveway string (2) runs away from the viewer: z falls along it.
        let drive: Vec<&MapLed> = map.leds[250..320]
            .iter()
            .filter(|l| l.fix == LedFix::Crossed)
            .collect();
        assert!(drive[0].at[2] > drive[drive.len() - 1].at[2] + 0.3);
        // The first camera is in front (z) of everything.
        let cam = map.views[0].position.unwrap();
        assert!(map.leds.iter().all(|l| l.at[2] < cam[2]));
        // The longest side of the lights is one unit, centred.
        assert!(
            map.leds
                .iter()
                .filter(|l| l.fix == LedFix::Crossed)
                .all(|l| l.at.iter().all(|v| v.abs() <= 0.5001))
        );
    }

    /// What ARKit would report for the made-up camera at spot `i`.
    fn arkit(i: usize) -> crate::model::ViewCamera {
        let c = synth::Camera::orbit(i, 960, 540);
        let (right, down, forward) = (c.rotation.row(0), c.rotation.row(1), c.rotation.row(2));
        let mut transform = [0.0f32; 16];
        for k in 0..3 {
            transform[k] = right[k] as f32;
            transform[4 + k] = -down[k] as f32;
            transform[8 + k] = -forward[k] as f32;
            transform[12 + k] = c.at[k] as f32;
        }
        transform[15] = 1.0;
        crate::model::ViewCamera {
            // Described for a picture twice the size of the one sent.
            fx: 2.0 * c.focal as f32,
            fy: 2.0 * c.focal as f32,
            cx: 960.0,
            cy: 540.0,
            width: 1920.0,
            height: 1080.0,
            transform,
            session: "walk".into(),
            tracking_normal: true,
        }
    }

    #[test]
    fn a_tracking_phone_gives_the_map_its_size_and_its_up() {
        let c = synth::Camera::orbit(1, 960, 540);
        let k = known(&arkit(1), 960).unwrap();
        assert!((k.pose.r - c.rotation).norm() < 1e-5);
        assert!((k.pose.centre() - c.at).norm() < 1e-4);
        assert!((k.focal - c.focal).abs() < 1e-3 && k.centre == (480.0, 270.0));

        let counts = [160, 90, 70, 60];
        let scene = synth::Scene::demo(&counts);
        let mut map = demo_map(&counts);
        for i in 0..3 {
            scan(&mut map, &scene, i);
            map.views[i].camera = Some(arkit(i));
        }
        rebuild(&mut map);
        assert!(map.problem.is_none(), "{:?}", map.problem);
        assert!(count(&map, LedFix::Crossed) > 220);
        // The demo's lights reach from the tree to the end of the driveway
        // string: about 6.6 m, mostly in depth.
        let span = map.span_m.unwrap();
        assert!((span - 6.6).abs() < 0.5, "{span} m");
        // Drawn back into the phone's own space, the LEDs are where they
        // really are.
        let world = map.world.clone().unwrap();
        assert_eq!(world.session, "walk");
        let m = world.to_world;
        let mut off: Vec<f32> = map
            .leds
            .iter()
            .enumerate()
            .filter(|(_, l)| l.fix == LedFix::Crossed)
            .map(|(i, l)| {
                let at: [f32; 3] = std::array::from_fn(|r| {
                    m[r] * l.at[0] + m[4 + r] * l.at[1] + m[8 + r] * l.at[2] + m[12 + r]
                });
                let real = scene.leds[i].at;
                ((at[0] - real.x as f32).powi(2)
                    + (at[1] - real.y as f32).powi(2)
                    + (at[2] - real.z as f32).powi(2))
                .sqrt()
            })
            .collect();
        off.sort_by(f32::total_cmp);
        assert!(
            off[off.len() / 2] < 0.05,
            "typically {} m off",
            off[off.len() / 2]
        );
        // Up is the phone's sense of gravity: the pillar stands dead straight.
        let pillar: Vec<&MapLed> = map.leds[160..250]
            .iter()
            .filter(|l| l.fix == LedFix::Crossed)
            .collect();
        let (low, high) = (pillar[0], pillar[pillar.len() - 1]);
        // (Its LEDs wind round it, so compare heights with the true ones.)
        let true_rise = scene.leds[249].at.y - scene.leds[160].at.y;
        let rise = (high.at[1] - low.at[1]) * span;
        assert!(
            rise > 0.5 * true_rise as f32 && rise < 1.1 * true_rise as f32,
            "{rise}"
        );
    }

    #[test]
    fn space_layouts_guards_against_single_depth_outlier() {
        let mut map = demo_map(&[30]);
        map.leds = (0..30)
            .map(|i| MapLed {
                at: [i as f32 * 0.01, 0.0, 0.0],
                fix: LedFix::Crossed,
                views: 2,
                confidence: 0.9,
            })
            .collect();
        // One stray LED far away shouldn't squish the other 29 LEDs into 0..0.05.
        map.leds[29].at = [5.0, 0.0, 0.0];
        let layouts = space_layouts(&map);
        let pts = &layouts[0].1.points;
        assert!(pts[28][0] > 0.7, "got {}", pts[28][0]);
        assert!((pts[29][0] - 1.0).abs() < 1e-5);
    }

    #[test]
    fn strays_are_dropped_and_gaps_filled() {
        let led = |x: f32, fix| MapLed {
            at: [x, 0.0, 0.0],
            fix,
            views: 2,
            confidence: 0.9,
        };
        let mut leds: Vec<MapLed> = (0..12)
            .map(|i| led(i as f32 * 0.01, LedFix::Crossed))
            .collect();
        leds[5].at = [0.9, 0.7, 0.0];
        leds[8] = unknown();
        leds[9] = unknown();
        drop_strays(&mut leds);
        assert_eq!(leds[5].fix, LedFix::Unknown);
        fill_string(&mut leds);
        assert_eq!(leds[5].fix, LedFix::Between);
        assert!((leds[5].at[0] - 0.05).abs() < 1e-6 && leds[5].at[1] == 0.0);
        assert!((leds[8].at[0] - 0.08).abs() < 1e-6);
        assert!(leds[8].confidence < 0.3);
        // A string that turns a corner is not a stray.
        let mut bend: Vec<MapLed> = (0..10)
            .map(|i| led(i as f32 * 0.01, LedFix::Crossed))
            .collect();
        for (k, l) in bend[5..].iter_mut().enumerate() {
            l.at = [0.05, 0.01 * (k + 1) as f32, 0.0];
        }
        let before = bend.clone();
        drop_strays(&mut bend);
        assert_eq!(bend, before);
    }

    #[test]
    fn strings_share_one_space_and_show_their_confidence() {
        let counts = [160, 90];
        let scene = synth::Scene::demo(&counts);
        let mut map = demo_map(&counts);
        assert!(space_layouts(&map).is_empty());
        for i in 0..3 {
            scan(&mut map, &scene, i);
        }
        rebuild(&mut map);
        let layouts = space_layouts(&map);
        assert_eq!(layouts.len(), 2);
        assert_eq!(layouts[0].1.points.len(), 160);
        assert_eq!(layouts[1].1.points.len(), 90);
        // The tree is left of the pillar, in the same 0..1 space.
        let mean_x =
            |l: &SpaceLayout| l.points.iter().map(|p| p[0]).sum::<f32>() / l.points.len() as f32;
        assert!(mean_x(&layouts[0].1) + 0.3 < mean_x(&layouts[1].1));
        let all: Vec<[f32; 3]> = layouts.iter().flat_map(|l| l.1.points.clone()).collect();
        for k in 0..3 {
            let lo = all.iter().map(|p| p[k]).fold(f32::MAX, f32::min);
            let hi = all.iter().map(|p| p[k]).fold(f32::MIN, f32::max);
            assert!(
                lo.abs() < 1e-5 && (hi - 1.0).abs() < 1e-5,
                "axis {k}: {lo}..{hi}"
            );
        }

        let colors = quality_colors(&map, 200);
        assert_eq!(colors[0].1.len(), 160);
        let sure = map.leds.iter().position(|l| l.confidence > 0.9).unwrap();
        let guess = map.leds.iter().position(|l| l.confidence < 0.3).unwrap();
        let color = |i: usize| {
            if i < 160 {
                colors[0].1[i]
            } else {
                colors[1].1[i - 160]
            }
        };
        assert!(
            color(sure)[1] == 200 && color(sure)[0] < 60,
            "{:?}",
            color(sure)
        );
        assert!(
            color(guess)[0] == 200 && color(guess)[1] < 130,
            "{:?}",
            color(guess)
        );
    }
}
