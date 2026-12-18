//! From sightings to space: where each camera stood and where each LED is.
//!
//! Every sighting already says which LED it is, so there is nothing to
//! match between pictures; what's left is the geometry. Two views that
//! share plenty of LEDs give a first pair of camera positions; the LEDs
//! both see are triangulated; every further view is placed against the
//! LEDs known so far and adds its own; and bundle adjustment then moves
//! cameras, the focal length and LEDs together until the pictures agree.
//!
//! Pictures are measured in units of their long side, from the centre, so
//! nothing here depends on the camera's resolution.

use nalgebra::{DMatrix, DVector, Matrix3, Rotation3, SMatrix, Vector2, Vector3};
use std::collections::{BTreeMap, HashMap, HashSet};

type V2 = Vector2<f64>;
type V3 = Vector3<f64>;
type M3 = Matrix3<f64>;

/// A phone's main camera sees about 66° along the picture's long side;
/// the solver starts from that and corrects it.
const FOCAL: f64 = 0.77;
/// Reprojection errors beyond this count less and less (about 5 pixels of
/// a 1920 wide picture).
const SOFT: f64 = 0.0025;
/// …and beyond this the sighting is taken to be wrong.
const WRONG: f64 = 0.008;
/// LEDs two views must share before they can be related.
const SHARED: usize = 8;
/// Rays have to cross at least this steeply to pin an LED down (~3.4°).
const MIN_ANGLE: f64 = 0.06;

/// One scan: the LEDs it saw and where, in pixels.
pub struct View {
    pub width: f64,
    pub height: f64,
    pub sightings: Vec<(u32, f64, f64)>,
    /// What the camera itself reported, when it could (a phone tracking
    /// its own movement does).
    pub known: Option<Known>,
}

/// A camera that knows its lens and where it was.
#[derive(Clone)]
pub struct Known {
    /// Focal length and the picture's optical centre, in pixels.
    pub focal: f64,
    pub centre: (f64, f64),
    pub pose: Pose,
    /// Poses are only comparable within one tracking session.
    pub session: String,
    /// Whether ARKit tracking was `.normal` (not `.limited`).
    pub tracking_normal: bool,
}

/// World → camera: `camera = r * world + t`, the camera looking along +z
/// with x to the right and y down.
#[derive(Clone, Debug)]
pub struct Pose {
    pub r: M3,
    pub t: V3,
}

impl Pose {
    pub fn centre(&self) -> V3 {
        -(self.r.transpose() * self.t)
    }
    fn see(&self, p: &V3) -> V3 {
        self.r * p + self.t
    }
}

#[derive(Clone, Debug)]
pub struct Point {
    pub at: V3,
    /// Views that agree on it.
    pub views: usize,
    /// How far the views disagree (RMS, in long sides of the picture).
    pub error: f64,
    /// The widest angle between two of its rays, in radians.
    pub angle: f64,
}

pub struct Solved {
    /// Where each view's camera stood; `None` for views that share too
    /// little with the others to be placed.
    pub poses: Vec<Option<Pose>>,
    /// Each view's focal length in long sides of its picture.
    pub focals: Vec<f64>,
    /// Which way is up, when the cameras knew (a tracking phone feels
    /// gravity).
    pub up: Option<V3>,
    /// World units per metre, when the cameras knew real distances.
    pub per_metre: Option<f64>,
    /// The tracking session whose positions the world was built on, and
    /// the camera position in it that was held still while adjusting: the
    /// one point where this world and the tracker's coincide exactly.
    pub tracking: Option<(String, V3)>,
    pub points: BTreeMap<u32, Point>,
    /// RMS reprojection error over everything kept, in long sides.
    pub error: f64,
}

fn soften(r: f64) -> f64 {
    // Huber: the square root of the loss, so least squares minimises it.
    if r.abs() <= SOFT {
        r
    } else {
        r.signum() * (2.0 * SOFT * r.abs() - SOFT * SOFT).sqrt()
    }
}

fn skew(v: &V3) -> M3 {
    M3::new(0.0, -v.z, v.y, v.z, 0.0, -v.x, -v.y, v.x, 0.0)
}

fn rotation(w: V3) -> M3 {
    Rotation3::from_scaled_axis(w).into_inner()
}

/// Levenberg–Marquardt with a numeric Jacobian, for the small problems
/// (a camera pair, one camera's pose). Returns the final squared error.
fn minimise(x: &mut DVector<f64>, f: &dyn Fn(&DVector<f64>) -> DVector<f64>, rounds: usize) -> f64 {
    let mut r = f(x);
    let mut cost = r.norm_squared();
    let mut damping = 1e-3;
    for _ in 0..rounds {
        let n = x.len();
        let mut j = DMatrix::zeros(r.len(), n);
        for k in 0..n {
            let h = 1e-6 * (1.0 + x[k].abs());
            let mut xp = x.clone();
            xp[k] += h;
            j.set_column(k, &((f(&xp) - &r) / h));
        }
        let jtj = j.transpose() * &j;
        let g = j.transpose() * &r;
        let mut better = false;
        for _ in 0..8 {
            let mut a = jtj.clone();
            for k in 0..n {
                a[(k, k)] += damping * (a[(k, k)] + 1e-9);
            }
            if let Some(c) = a.cholesky() {
                let xn = &*x - c.solve(&g);
                let rn = f(&xn);
                let cn = rn.norm_squared();
                if cn.is_finite() && cn < cost {
                    let gain = cost - cn;
                    *x = xn;
                    r = rn;
                    damping *= 0.3;
                    better = gain > 1e-10 * cost;
                    cost = cn;
                    break;
                }
            }
            damping *= 5.0;
        }
        if !better {
            break;
        }
    }
    cost
}

/// The point nearest to all the rays (camera centre, direction).
fn meet(rays: &[(V3, V3)]) -> Option<V3> {
    let mut a = M3::zeros();
    let mut b = V3::zeros();
    for (c, d) in rays {
        let m = M3::identity() - d * d.transpose();
        a += m;
        b += m * c;
    }
    a.try_inverse().map(|inv| inv * b)
}

fn widest_angle(rays: &[(V3, V3)], p: &V3) -> f64 {
    let dirs: Vec<V3> = rays.iter().map(|(c, _)| (p - c).normalize()).collect();
    let mut widest = 0.0f64;
    for i in 0..dirs.len() {
        for j in i + 1..dirs.len() {
            widest = widest.max(dirs[i].dot(&dirs[j]).clamp(-1.0, 1.0).acos());
        }
    }
    widest
}

struct Problem {
    /// Per view: LED → where it was seen.
    seen: Vec<HashMap<u32, V2>>,
    poses: Vec<Option<Pose>>,
    /// The focal length of every camera that didn't report its own.
    focal: f64,
    /// The focal lengths cameras reported.
    fixed: Vec<Option<f64>>,
    points: BTreeMap<u32, V3>,
    /// Sightings found to be wrong: (view, LED).
    wrong: HashSet<(usize, u32)>,
}

impl Problem {
    fn f(&self, view: usize) -> f64 {
        self.fixed[view].unwrap_or(self.focal)
    }

    fn ray(&self, view: usize, led: u32) -> Option<(V3, V3)> {
        let pose = self.poses[view].as_ref()?;
        let n = self.seen[view].get(&led)?;
        let f = self.f(view);
        let d = pose.r.transpose() * V3::new(n.x / f, n.y / f, 1.0);
        Some((pose.centre(), d.normalize()))
    }

    /// How far `p` lands from where `view` saw `led`; `None` behind the camera.
    fn miss(&self, view: usize, led: u32, p: &V3) -> Option<f64> {
        let c = self.poses[view].as_ref()?.see(p);
        let n = self.seen[view].get(&led)?;
        (c.z > 1e-6).then(|| (V2::new(c.x / c.z, c.y / c.z) * self.f(view) - n).norm())
    }

    fn placed(&self) -> Vec<usize> {
        (0..self.poses.len())
            .filter(|&v| self.poses[v].is_some())
            .collect()
    }

    /// Where `led` is, going by the placed views that saw it, and which of
    /// them agree. Any two views give a point; the point most views agree
    /// with wins, so one misreading among three or more is voted out. When
    /// no point has more than two views behind it and other views object,
    /// there is no telling who is right, and the LED stays unknown.
    fn pin(&self, led: u32) -> Option<(V3, Vec<usize>)> {
        self.pin_with(led, WRONG)
    }

    fn pin_with(&self, led: u32, gate: f64) -> Option<(V3, Vec<usize>)> {
        let views: Vec<usize> = self
            .placed()
            .into_iter()
            .filter(|&v| self.seen[v].contains_key(&led))
            .collect();
        let mut best: Option<(Vec<usize>, f64)> = None;
        for i in 0..views.len() {
            for j in i + 1..views.len() {
                let rays = [self.ray(views[i], led)?, self.ray(views[j], led)?];
                let Some(p) = meet(&rays) else { continue };
                let mut error = 0.0;
                let agree: Vec<usize> = views
                    .iter()
                    .copied()
                    .filter(|&v| {
                        self.miss(v, led, &p).is_some_and(|m| {
                            if m <= gate {
                                error += m;
                            }
                            m <= gate
                        })
                    })
                    .collect();
                if agree.len() < 2 || !agree.contains(&views[i]) || !agree.contains(&views[j]) {
                    continue;
                }
                let better = best.as_ref().is_none_or(|(b, e)| {
                    agree.len() > b.len() || (agree.len() == b.len() && error < *e)
                });
                if better {
                    best = Some((agree, error));
                }
            }
        }
        let (agree, _) = best?;
        if agree.len() == 2 && views.len() > 2 {
            return None;
        }
        let rays: Vec<(V3, V3)> = agree.iter().map(|&v| self.ray(v, led).unwrap()).collect();
        let p = meet(&rays)?;
        (widest_angle(&rays, &p) >= MIN_ANGLE).then_some((p, agree))
    }

    /// Pins down the LEDs that aren't known yet. Returns how many were added.
    fn triangulate(&mut self) -> usize {
        self.triangulate_with(WRONG)
    }

    fn triangulate_with(&mut self, gate: f64) -> usize {
        let mut leds: HashSet<u32> = HashSet::new();
        for v in self.placed() {
            leds.extend(self.seen[v].keys().filter(|l| !self.points.contains_key(l)));
        }
        let mut added = 0;
        for led in leds {
            if let Some((p, agree)) = self.pin_with(led, gate) {
                self.settle(led, p, &agree);
                added += 1;
            }
        }
        added
    }

    fn settle(&mut self, led: u32, p: V3, agree: &[usize]) {
        for v in 0..self.seen.len() {
            self.wrong.remove(&(v, led));
            if self.poses[v].is_some() && self.seen[v].contains_key(&led) && !agree.contains(&v) {
                self.wrong.insert((v, led));
            }
        }
        self.points.insert(led, p);
    }

    /// Pins every LED down afresh, now that the cameras are better known:
    /// an LED that was placed from two views early on may have had a
    /// misreading among them that later views can show up.
    fn reconsider(&mut self) {
        let mut leds: HashSet<u32> = self.points.keys().copied().collect();
        for v in self.placed() {
            leds.extend(self.seen[v].keys());
        }
        for led in leds {
            match self.pin(led) {
                Some((p, agree)) => {
                    // Keep the adjusted position when the same views back it.
                    let kept = self.points.get(&led).copied().filter(|old| {
                        agree
                            .iter()
                            .all(|&v| self.miss(v, led, old).is_some_and(|m| m <= WRONG))
                    });
                    self.settle(led, kept.unwrap_or(p), &agree);
                }
                None => {
                    self.points.remove(&led);
                }
            }
        }
    }

    /// Bundle adjustment: moves every placed camera but `anchor`, the LEDs
    /// and (when `free_focal`) the focal length to shrink the reprojection
    /// error. The cameras are solved for together after the LEDs have been
    /// folded out (each LED only ties together the cameras that see it).
    fn adjust(&mut self, anchor: usize, free_focal: bool, rounds: usize) {
        let cams: Vec<usize> = self.placed().into_iter().filter(|&v| v != anchor).collect();
        let slot: HashMap<usize, usize> = cams.iter().enumerate().map(|(i, &v)| (v, i)).collect();
        let dim = cams.len() * 6 + free_focal as usize;
        let focal_at = cams.len() * 6;
        let prior = 10.0 * SOFT * SOFT / (0.1 * FOCAL * 0.1 * FOCAL);
        if dim == 0 && self.points.is_empty() {
            return;
        }
        let cost_of = |p: &Problem| -> f64 {
            let mut cost = prior * (p.focal - FOCAL).powi(2);
            for (led, at) in &p.points {
                for v in p.placed() {
                    if p.seen[v].contains_key(led) && !p.wrong.contains(&(v, *led)) {
                        cost += p
                            .miss(v, *led, at)
                            .map_or(4.0 * SOFT * SOFT, |m| soften(m).powi(2));
                    }
                }
            }
            cost
        };
        let mut cost = cost_of(self);
        let mut damping = 1e-4;
        for _ in 0..rounds {
            let mut h = DMatrix::<f64>::zeros(dim, dim);
            let mut g = DVector::<f64>::zeros(dim);
            if free_focal {
                h[(focal_at, focal_at)] += prior;
                g[focal_at] += prior * (self.focal - FOCAL);
            }
            // Per LED: its inverse block, its gradient, and how it couples
            // to each parameter column of the cameras.
            struct Folded {
                led: u32,
                inv: M3,
                g: V3,
                ties: Vec<(usize, V3)>,
            }
            let mut folded = Vec::with_capacity(self.points.len());
            for (&led, at) in &self.points {
                let mut hp = M3::zeros();
                let mut gp = V3::zeros();
                let mut ties: HashMap<usize, V3> = HashMap::new();
                for v in self.placed() {
                    let Some(n) = self.seen[v].get(&led) else {
                        continue;
                    };
                    if self.wrong.contains(&(v, led)) {
                        continue;
                    }
                    let pose = self.poses[v].as_ref().unwrap();
                    let turned = pose.r * at;
                    let c = turned + pose.t;
                    if c.z <= 1e-6 {
                        continue;
                    }
                    let flat = V2::new(c.x / c.z, c.y / c.z);
                    let f = self.f(v);
                    let r = flat * f - n;
                    let w = if r.norm() <= SOFT {
                        1.0
                    } else {
                        SOFT / r.norm()
                    };
                    let d = SMatrix::<f64, 2, 3>::new(
                        1.0 / c.z,
                        0.0,
                        -c.x / (c.z * c.z),
                        0.0,
                        1.0 / c.z,
                        -c.y / (c.z * c.z),
                    ) * f;
                    let jp = d * pose.r;
                    hp += jp.transpose() * jp * w;
                    gp += jp.transpose() * r * w;
                    // Columns: three for the camera's turn, three for its
                    // shift, then the focal length.
                    let mut cols: Vec<(usize, V2)> = Vec::with_capacity(7);
                    if let Some(&s) = slot.get(&v) {
                        let jw = -d * skew(&turned);
                        for k in 0..3 {
                            cols.push((s * 6 + k, jw.column(k).into_owned()));
                            cols.push((s * 6 + 3 + k, d.column(k).into_owned()));
                        }
                    }
                    if free_focal && self.fixed[v].is_none() {
                        cols.push((focal_at, flat));
                    }
                    for (a, ja) in &cols {
                        g[*a] += w * ja.dot(&r);
                        *ties.entry(*a).or_insert_with(V3::zeros) += jp.transpose() * ja * w;
                        for (b, jb) in &cols {
                            h[(*a, *b)] += w * ja.dot(jb);
                        }
                    }
                }
                for k in 0..3 {
                    hp[(k, k)] += damping * hp[(k, k)] + 1e-12;
                }
                let Some(inv) = hp.try_inverse() else {
                    continue;
                };
                let ties: Vec<(usize, V3)> = ties.into_iter().collect();
                for (a, ta) in &ties {
                    let left = inv * ta;
                    g[*a] -= left.dot(&gp);
                    for (b, tb) in &ties {
                        h[(*a, *b)] -= left.dot(tb);
                    }
                }
                folded.push(Folded {
                    led,
                    inv,
                    g: gp,
                    ties,
                });
            }
            for k in 0..dim {
                h[(k, k)] += damping * h[(k, k)] + 1e-12;
            }
            let step = if dim > 0 {
                match h.cholesky() {
                    Some(c) => -c.solve(&g),
                    None => {
                        damping *= 8.0;
                        continue;
                    }
                }
            } else {
                DVector::zeros(0)
            };
            let before = (self.poses.clone(), self.focal, self.points.clone());
            for (&v, &s) in &slot {
                let pose = self.poses[v].as_mut().unwrap();
                let turn = V3::new(step[s * 6], step[s * 6 + 1], step[s * 6 + 2]);
                pose.r = rotation(turn) * pose.r;
                pose.t += V3::new(step[s * 6 + 3], step[s * 6 + 4], step[s * 6 + 5]);
            }
            if free_focal {
                self.focal = (self.focal + step[focal_at]).clamp(0.3, 2.5);
            }
            for f in &folded {
                let mut rhs = f.g;
                for (a, t) in &f.ties {
                    rhs += t * step[*a];
                }
                *self.points.get_mut(&f.led).unwrap() -= f.inv * rhs;
            }
            let now = cost_of(self);
            if now.is_finite() && now < cost {
                let gain = cost - now;
                cost = now;
                damping = (damping * 0.3).max(1e-9);
                if gain < 1e-9 * cost {
                    break;
                }
            } else {
                (self.poses, self.focal, self.points) = before;
                damping *= 6.0;
                if damping > 1e6 {
                    break;
                }
            }
        }
    }

    /// Places `view` against the LEDs known so far, optionally trying `hint`
    /// (e.g. an ARKit pose) as an additional starting point.
    fn place(&self, view: usize, hint: Option<Pose>) -> Option<Pose> {
        let all: Vec<(V3, V2)> = self.seen[view]
            .iter()
            .filter_map(|(led, n)| Some((*self.points.get(led)?, *n)))
            .collect();
        if all.len() < SHARED {
            return None;
        }
        let stride = all.len().div_ceil(300);
        let some: Vec<(V3, V2)> = all.iter().step_by(stride).copied().collect();
        let focal = self.f(view);
        let fits = |pose: &Pose| {
            all.iter()
                .filter(|(p, n)| {
                    let c = pose.see(p);
                    c.z > 1e-6 && (V2::new(c.x / c.z, c.y / c.z) * focal - n).norm() < 1.5 * WRONG
                })
                .count()
        };
        // Start from the ARKit hint (if any), each placed camera, and the
        // direct linear answer, keeping whichever agrees with the most LEDs.
        let mut starts: Vec<Pose> = hint.into_iter().collect();
        starts.extend(self.poses.iter().flatten().cloned());
        starts.extend(direct_pose(&all, focal));
        let mut best: Option<(usize, Pose)> = None;
        for start in starts {
            let mut x = DVector::zeros(6);
            let pose_of = |x: &DVector<f64>| Pose {
                r: rotation(V3::new(x[0], x[1], x[2])) * start.r,
                t: start.t + V3::new(x[3], x[4], x[5]),
            };
            minimise(
                &mut x,
                &|x| {
                    let pose = pose_of(x);
                    let mut r = DVector::zeros(some.len() * 2);
                    for (i, (p, n)) in some.iter().enumerate() {
                        let c = pose.see(p);
                        // Behind the camera: a steady pull to the front.
                        let z = c.z.max(1e-3);
                        r[i * 2] = soften(focal * c.x / z - n.x) + (1e-3 - c.z).max(0.0);
                        r[i * 2 + 1] = soften(focal * c.y / z - n.y);
                    }
                    r
                },
                25,
            );
            let pose = pose_of(&x);
            let n = fits(&pose);
            if best.as_ref().is_none_or(|b| n > b.0) {
                best = Some((n, pose));
            }
        }
        best.filter(|(n, _)| *n >= SHARED.max(all.len() / 2))
            .map(|b| b.1)
    }
}

/// A camera pose straight from LED positions and sightings (the direct
/// linear transform). Needs LEDs that aren't all in one plane.
fn direct_pose(matches: &[(V3, V2)], focal: f64) -> Option<Pose> {
    if matches.len() < 12 {
        return None;
    }
    let mut ata = SMatrix::<f64, 12, 12>::zeros();
    for (p, n) in matches {
        let (u, v) = (n.x / focal, n.y / focal);
        let mut a = SMatrix::<f64, 1, 12>::zeros();
        let mut b = SMatrix::<f64, 1, 12>::zeros();
        for k in 0..3 {
            a[k] = p[k];
            a[8 + k] = -u * p[k];
            b[4 + k] = p[k];
            b[8 + k] = -v * p[k];
        }
        a[3] = 1.0;
        a[11] = -u;
        b[7] = 1.0;
        b[11] = -v;
        ata += a.transpose() * a + b.transpose() * b;
    }
    let eig = ata.symmetric_eigen();
    let k = eig.eigenvalues.imin();
    let x = eig.eigenvectors.column(k);
    let mut m = M3::new(x[0], x[1], x[2], x[4], x[5], x[6], x[8], x[9], x[10]);
    let mut t = V3::new(x[3], x[7], x[11]);
    if m.determinant() < 0.0 {
        m = -m;
        t = -t;
    }
    let svd = m.svd(true, true);
    let scale = svd.singular_values.mean();
    if scale < 1e-12 {
        return None;
    }
    Some(Pose {
        r: svd.u? * svd.v_t?,
        t: t / scale,
    })
}

/// How well the camera pair `(identity, pose)` explains the shared LEDs:
/// a score that grows with every LED it puts in front of both cameras
/// where both saw it (the closer, the more), how many those are, and the
/// typical angle their rays cross at.
fn pair_score(pose: &Pose, pairs: &[(V2, V2)], focal: f64) -> (f64, usize, f64) {
    let centre = pose.centre();
    let mut angles = Vec::new();
    let mut score = 0.0;
    for (a, b) in pairs {
        let da = V3::new(a.x / focal, a.y / focal, 1.0).normalize();
        let db = (pose.r.transpose() * V3::new(b.x / focal, b.y / focal, 1.0)).normalize();
        let rays = [(V3::zeros(), da), (centre, db)];
        let Some(p) = meet(&rays) else { continue };
        let cb = pose.see(&p);
        if p.z <= 1e-6 || cb.z <= 1e-6 {
            continue;
        }
        let ea = (V2::new(p.x / p.z, p.y / p.z) * focal - a).norm();
        let eb = (V2::new(cb.x / cb.z, cb.y / cb.z) * focal - b).norm();
        if ea < WRONG && eb < WRONG {
            angles.push(widest_angle(&rays, &p));
            score += 1.0 - (ea * ea + eb * eb) / (2.0 * WRONG * WRONG);
        }
    }
    angles.sort_by(f64::total_cmp);
    (
        score,
        angles.len(),
        angles.get(angles.len() / 2).copied().unwrap_or(0.0),
    )
}

/// How far a pair of sightings is from agreeing with the camera pair
/// (the Sampson distance, in picture units).
fn disagreement(e: &M3, a: &V3, b: &V3) -> f64 {
    let ea = e * a;
    let etb = e.transpose() * b;
    let d = ea.x * ea.x + ea.y * ea.y + etb.x * etb.x + etb.y * etb.y;
    b.dot(&ea) / d.max(1e-18).sqrt()
}

/// Two orthogonal directions at right angles to `t`.
fn tangents(t: &V3) -> (V3, V3) {
    let other = if t.x.abs() < 0.9 { V3::x() } else { V3::y() };
    let a = t.cross(&other).normalize();
    (a, t.cross(&a))
}

/// Polishes a camera pair on the shared LEDs. The distance between the
/// cameras can't be known from pictures, so it stays 1.
fn polish_pair(start: &Pose, rays: &[(V3, V3)], focal: f64) -> Pose {
    let t0 = start.t.normalize();
    let (ta, tb) = tangents(&t0);
    let pose_of = |x: &DVector<f64>| Pose {
        r: rotation(V3::new(x[0], x[1], x[2])) * start.r,
        t: (t0 + ta * x[3] + tb * x[4]).normalize(),
    };
    let mut x = DVector::zeros(5);
    minimise(
        &mut x,
        &|x| {
            let pose = pose_of(x);
            let e = skew(&pose.t) * pose.r;
            DVector::from_iterator(
                rays.len(),
                rays.iter()
                    .map(|(a, b)| soften(focal * disagreement(&e, a, b))),
            )
        },
        20,
    );
    pose_of(&x)
}

/// The essential matrix of eight or more sighting pairs.
fn eight_point(rays: &[(V3, V3)]) -> Option<M3> {
    let mut ata = SMatrix::<f64, 9, 9>::zeros();
    for (a, b) in rays {
        let row = SMatrix::<f64, 1, 9>::from_iterator(
            (0..3)
                .flat_map(|i| (0..3).map(move |j| (i, j)))
                .map(|(i, j)| b[i] * a[j]),
        );
        ata += row.transpose() * row;
    }
    let eig = ata.symmetric_eigen();
    let x = eig.eigenvectors.column(eig.eigenvalues.imin());
    let e = M3::new(x[0], x[1], x[2], x[3], x[4], x[5], x[6], x[7], x[8]);
    let svd = e.svd(true, true);
    Some(svd.u? * M3::from_diagonal(&V3::new(1.0, 1.0, 0.0)) * svd.v_t?)
}

/// The four camera pairs an essential matrix can mean.
fn poses_of(e: &M3) -> Vec<Pose> {
    let svd = e.svd(true, true);
    let (Some(mut u), Some(mut vt)) = (svd.u, svd.v_t) else {
        return Vec::new();
    };
    if u.determinant() < 0.0 {
        u = -u;
    }
    if vt.determinant() < 0.0 {
        vt = -vt;
    }
    let w = M3::new(0.0, -1.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0);
    let t: V3 = u.column(2).into_owned();
    let mut out = Vec::new();
    for r in [u * w * vt, u * w.transpose() * vt] {
        for t in [t, -t] {
            out.push(Pose { r, t });
        }
    }
    out
}

/// The second camera of a pair, relative to the first at the origin, with
/// how many shared LEDs it explains and how steeply their rays cross.
fn relate(a: &HashMap<u32, V2>, b: &HashMap<u32, V2>, focal: f64) -> Option<(Pose, usize, f64)> {
    let mut leds: Vec<u32> = a.keys().filter(|l| b.contains_key(l)).copied().collect();
    if leds.len() < SHARED {
        return None;
    }
    leds.sort_unstable();
    let pairs: Vec<(V2, V2)> = leds.iter().map(|l| (a[l], b[l])).collect();
    let stride = pairs.len().div_ceil(250);
    let some: Vec<(V2, V2)> = pairs.iter().step_by(stride).copied().collect();
    let rays: Vec<(V3, V3)> = some
        .iter()
        .map(|(a, b)| {
            (
                V3::new(a.x / focal, a.y / focal, 1.0),
                V3::new(b.x / focal, b.y / focal, 1.0),
            )
        })
        .collect();
    let mut candidates: Vec<Pose> = Vec::new();
    // Eight sighting pairs give a camera pair directly; try many eights
    // and keep the one the rest agree with most (some sightings are wrong).
    let mut state = 0x2545f4914f6cdd1du64;
    let mut pick = |n: usize| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        (state % n as u64) as usize
    };
    let agreeing = |e: &M3| -> Vec<usize> {
        (0..rays.len())
            .filter(|&i| (focal * disagreement(e, &rays[i].0, &rays[i].1)).abs() < SOFT)
            .collect()
    };
    let mut best: Vec<usize> = Vec::new();
    for _ in 0..120 {
        let sample: Vec<(V3, V3)> = (0..8).map(|_| rays[pick(rays.len())]).collect();
        if let Some(e) = eight_point(&sample) {
            let agree = agreeing(&e);
            if agree.len() > best.len() {
                best = agree;
            }
        }
    }
    if best.len() >= 8 {
        let agree: Vec<(V3, V3)> = best.iter().map(|&i| rays[i]).collect();
        if let Some(e) = eight_point(&agree) {
            candidates.extend(poses_of(&e));
        }
    }
    // LEDs that all lie in one plane (a curtain on a wall) defeat the eight
    // point method, which then settles for something that only roughly
    // fits. So also try the moves people make, a step to either side,
    // forwards or back, turning to keep the lights in view. Every candidate
    // is polished, and the one that fits the sightings most closely wins.
    for yaw in [0.0f64, 0.35, -0.35, 0.8, -0.8] {
        for t in [
            V3::x(),
            -V3::x(),
            V3::z(),
            -V3::z(),
            V3::new(1.0, 0.0, 1.0),
            V3::new(-1.0, 0.0, 1.0),
            V3::new(1.0, 0.0, -1.0),
            V3::new(-1.0, 0.0, -1.0),
        ] {
            candidates.push(Pose {
                r: rotation(V3::y() * yaw),
                t: t.normalize(),
            });
        }
    }
    candidates
        .into_iter()
        .map(|c| {
            let pose = polish_pair(&c, &rays, focal);
            let (score, n, angle) = pair_score(&pose, &pairs, focal);
            (score, pose, n, angle)
        })
        .max_by(|a, b| a.0.total_cmp(&b.0))
        .filter(|f| f.2 >= SHARED && f.2 * 2 >= pairs.len())
        .map(|f| (f.1, f.2, f.3))
}

/// Solves the whole map from its views.
pub fn solve(views: &[View]) -> Result<Solved, String> {
    let seen: Vec<HashMap<u32, V2>> = views
        .iter()
        .map(|v| {
            let long = v.width.max(v.height).max(1.0);
            let (cx, cy) = v
                .known
                .as_ref()
                .map_or((v.width / 2.0, v.height / 2.0), |k| k.centre);
            v.sightings
                .iter()
                .map(|&(led, x, y)| (led, V2::new((x - cx) / long, (y - cy) / long)))
                .collect()
        })
        .collect();
    let fixed: Vec<Option<f64>> = views
        .iter()
        .map(|v| {
            v.known
                .as_ref()
                .map(|k| k.focal / v.width.max(v.height).max(1.0))
        })
        .collect();
    let n = seen.len();
    if n < 2 {
        return Err("It takes two angles to place lights in space.".into());
    }
    let mut p = Problem {
        seen,
        poses: vec![None; n],
        focal: FOCAL,
        fixed,
        points: BTreeMap::new(),
        wrong: HashSet::new(),
    };
    // Cameras that tracked their own movement normally in one session already
    // know roughly where they stood: start from the largest such set.
    let mut sessions: HashMap<&str, Vec<usize>> = HashMap::new();
    for (i, v) in views.iter().enumerate() {
        if let Some(k) = &v.known
            && k.tracking_normal
        {
            sessions.entry(k.session.as_str()).or_default().push(i);
        }
    }
    let mut tracked = sessions
        .into_values()
        .filter(|s| s.len() >= 2)
        .max_by_key(|s| (s.len(), std::cmp::Reverse(s[0])));
    let mut first_opt: Option<usize> = None;
    if let Some(ref tr) = tracked {
        // Anchor the first tracked view at its ARKit pose (exact gravity),
        // then polish the second tracked view's relative pose visually using
        // ARKit's pose as the initial seed and preserving ARKit's baseline
        // length in metres. Remaining tracked views are placed incrementally
        // via `place(..., Some(arkit_pose))` below, absorbing any 1–5° dark-room
        // ARKit drift without dropping LEDs.
        let a = tr[0];
        let b = tr[1];
        if let (Some(ka), Some(kb)) = (views[a].known.as_ref(), views[b].known.as_ref()) {
            let rel_r = kb.pose.r * ka.pose.r.transpose();
            let rel_t = kb.pose.t - rel_r * ka.pose.t;
            let baseline = rel_t.norm();
            let shared_rays: Vec<(V3, V3)> = p.seen[a]
                .iter()
                .filter_map(|(led, na)| {
                    let nb = p.seen[b].get(led)?;
                    Some((
                        V3::new(na.x / p.f(a), na.y / p.f(a), 1.0),
                        V3::new(nb.x / p.f(b), nb.y / p.f(b), 1.0),
                    ))
                })
                .collect();
            if baseline > 1e-3 && shared_rays.len() >= SHARED {
                let polished = polish_pair(
                    &Pose {
                        r: rel_r,
                        t: rel_t / baseline,
                    },
                    &shared_rays,
                    p.f(a),
                );
                let pb_r = polished.r * ka.pose.r;
                let pb_t = polished.t * baseline + polished.r * ka.pose.t;
                p.poses[a] = Some(ka.pose.clone());
                p.poses[b] = Some(Pose { r: pb_r, t: pb_t });
                p.triangulate();
                if p.points.len() >= SHARED {
                    p.adjust(a, false, 12);
                    first_opt = Some(a);
                } else {
                    p.poses = vec![None; n];
                    p.points.clear();
                    p.wrong.clear();
                    tracked = None;
                }
            } else {
                tracked = None;
            }
        }
    }
    let first = match first_opt {
        Some(f) => f,
        None => {
            // Visual initialization from the pair that shares the most LEDs at
            // a decent angle. Sightings are brought to one focal length to
            // relate them.
            let level = |v: usize| -> HashMap<u32, V2> {
                let k = FOCAL / p.f(v);
                p.seen[v].iter().map(|(l, n)| (*l, n * k)).collect()
            };
            let mut order: Vec<(usize, usize, usize)> = Vec::new();
            for i in 0..n {
                for j in i + 1..n {
                    let shared = p.seen[i]
                        .keys()
                        .filter(|l| p.seen[j].contains_key(l))
                        .count();
                    if shared >= SHARED {
                        order.push((shared, i, j));
                    }
                }
            }
            order.sort_by(|a, b| b.cmp(a));
            let mut start: Option<(f64, usize, usize, Pose)> = None;
            for &(_, i, j) in order.iter().take(6) {
                if let Some((pose, fits, angle)) = relate(&level(i), &level(j), FOCAL) {
                    let score = fits as f64 * angle.min(0.3);
                    if angle >= MIN_ANGLE && start.as_ref().is_none_or(|s| score > s.0) {
                        start = Some((score, i, j, pose));
                    }
                }
            }
            let Some((_, first, second, pose)) = start else {
                return Err(
                    "The angles don't share enough lights to relate them. Scan again from a \
                     spot a few steps to the side of an earlier one, with the same lights in \
                     view."
                        .into(),
                );
            };
            p.poses[first] = Some(Pose {
                r: M3::identity(),
                t: V3::zeros(),
            });
            p.poses[second] = Some(pose);
            p.triangulate();
            p.adjust(first, false, 12);
            first
        }
    };
    // Place the remaining views, most shared LEDs first.
    let mut failed: HashSet<usize> = HashSet::new();
    loop {
        let next = (0..n)
            .filter(|v| p.poses[*v].is_none() && !failed.contains(v))
            .map(|v| {
                (
                    p.seen[v]
                        .keys()
                        .filter(|l| p.points.contains_key(l))
                        .count(),
                    v,
                )
            })
            .filter(|c| c.0 >= SHARED)
            .max();
        let Some((_, view)) = next else { break };
        let hint = views[view]
            .known
            .as_ref()
            .filter(|k| k.tracking_normal && tracked.as_ref().is_some_and(|t| t.contains(&view)))
            .map(|k| k.pose.clone());
        match p.place(view, hint) {
            Some(pose) => {
                p.poses[view] = Some(pose);
                // New LEDs may make an earlier failure placeable.
                if p.triangulate() > 0 {
                    failed.clear();
                }
                p.adjust(first, p.placed().len() >= 3, 8);
            }
            None => {
                failed.insert(view);
            }
        }
    }
    let free_focal = p.placed().len() >= 3;
    for _ in 0..2 {
        p.adjust(first, free_focal, 20);
        p.reconsider();
    }
    p.adjust(first, free_focal, 10);
    p.reconsider();

    let placed = p.placed();
    let mut points = BTreeMap::new();
    let (mut total, mut count) = (0.0, 0usize);
    for (&led, at) in &p.points {
        let mut rays = Vec::new();
        let mut sum = 0.0;
        for &v in &placed {
            if p.wrong.contains(&(v, led)) {
                continue;
            }
            if let (Some(ray), Some(m)) = (p.ray(v, led), p.miss(v, led, at)) {
                rays.push(ray);
                sum += m * m;
            }
        }
        if rays.len() < 2 {
            continue;
        }
        total += sum;
        count += rays.len();
        points.insert(
            led,
            Point {
                at: *at,
                views: rays.len(),
                error: (sum / rays.len() as f64).sqrt(),
                angle: widest_angle(&rays, at),
            },
        );
    }
    if points.is_empty() {
        return Err(
            "The angles are too alike to tell depth. Scan again from further round.".into(),
        );
    }
    // Tracked cameras measured in metres; adjusting them may have let the
    // scale slip a little, so it is read back off how far apart they ended up.
    let per_metre = tracked.as_ref().and_then(|tracked| {
        let (mut ours, mut theirs) = (0.0, 0.0);
        for (k, &a) in tracked.iter().enumerate() {
            for &b in &tracked[k + 1..] {
                let (pa, pb) = (p.poses[a].as_ref()?, p.poses[b].as_ref()?);
                let (ka, kb) = (views[a].known.as_ref()?, views[b].known.as_ref()?);
                ours += (pa.centre() - pb.centre()).norm();
                theirs += (ka.pose.centre() - kb.pose.centre()).norm();
            }
        }
        (theirs > 1e-6 && ours > 1e-9).then(|| ours / theirs)
    });
    Ok(Solved {
        focals: (0..n).map(|v| p.f(v)).collect(),
        up: tracked.as_ref().map(|_| V3::y()),
        per_metre,
        tracking: tracked.as_ref().and_then(|t| {
            let known = views[t[0]].known.as_ref()?;
            Some((known.session.clone(), known.pose.centre()))
        }),
        poses: p.poses,
        points,
        error: (total / count.max(1) as f64).sqrt(),
    })
}

#[cfg(test)]
mod tests {
    use super::super::synth::{Camera, Scene};
    use super::*;

    /// What `camera` sees of the scene, with `noise` pixels of error and
    /// every `misread`th sighting moved somewhere else entirely.
    fn view(scene: &Scene, camera: &Camera, noise: f64, misread: usize) -> View {
        let mut state = 0x9e3779b97f4a7c15u64 ^ (camera.at.x.to_bits());
        let mut rand = || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state >> 11) as f64 / (1u64 << 53) as f64 - 0.5
        };
        let sightings = scene
            .visible(camera)
            .into_iter()
            .enumerate()
            .map(|(k, i)| {
                let (x, y, _) = camera.project(scene.leds[i].at).unwrap();
                if misread > 0 && k % misread == misread - 1 {
                    (i as u32, rand() * 600.0 + 640.0, rand() * 400.0 + 360.0)
                } else {
                    (i as u32, x + rand() * 2.0 * noise, y + rand() * 2.0 * noise)
                }
            })
            .collect();
        View {
            width: camera.width as f64,
            height: camera.height as f64,
            sightings,
            known: None,
        }
    }

    /// The solved LEDs laid over the true ones (the best fitting turn, shift
    /// and scale), and the typical and the 98th percentile distance left, in
    /// metres.
    fn compare(scene: &Scene, solved: &Solved) -> (f64, f64) {
        let pairs: Vec<(V3, V3)> = solved
            .points
            .iter()
            .map(|(led, p)| (p.at, scene.leds[*led as usize].at))
            .collect();
        let n = pairs.len() as f64;
        let ca = pairs.iter().map(|p| p.0).sum::<V3>() / n;
        let cb = pairs.iter().map(|p| p.1).sum::<V3>() / n;
        let mut h = M3::zeros();
        let mut spread = 0.0;
        for (a, b) in &pairs {
            h += (b - cb) * (a - ca).transpose();
            spread += (a - ca).norm_squared();
        }
        let svd = h.svd(true, true);
        let (u, vt) = (svd.u.unwrap(), svd.v_t.unwrap());
        let flip = M3::from_diagonal(&V3::new(1.0, 1.0, (u * vt).determinant().signum()));
        let r = u * flip * vt;
        let scale = (svd.singular_values.component_mul(&flip.diagonal())).sum() / spread;
        let mut off: Vec<f64> = pairs
            .iter()
            .map(|(a, b)| (r * (a - ca) * scale + cb - b).norm())
            .collect();
        off.sort_by(f64::total_cmp);
        (off[off.len() / 2], off[off.len() * 98 / 100])
    }

    #[test]
    fn rebuilds_trees_pillars_and_a_driveway_from_four_angles() {
        let scene = Scene::demo(&[250, 120, 100, 80]);
        let views: Vec<View> = (0..4)
            .map(|i| view(&scene, &Camera::orbit(i, 1280, 720), 0.6, 0))
            .collect();
        let solved = solve(&views).unwrap();
        assert!(solved.poses.iter().all(Option::is_some));
        // The trees' and pillar's far sides are hidden from every angle.
        assert!(solved.points.len() >= 380, "{} LEDs", solved.points.len());
        let (typical, worst) = compare(&scene, &solved);
        assert!(typical < 0.03, "typically {typical} m off");
        assert!(worst < 0.4, "at worst {worst} m off");
        // The cameras see 62° across; the solver wasn't told.
        let seen = 2.0 * (0.5 / solved.focals[0]).atan().to_degrees();
        assert!((seen - 62.0).abs() < 4.0, "found {seen}°");
    }

    #[test]
    fn two_angles_are_enough_and_more_make_it_better() {
        let scene = Scene::demo(&[200, 100]);
        let all: Vec<View> = (0..5)
            .map(|i| view(&scene, &Camera::orbit(i, 1280, 720), 1.0, 0))
            .collect();
        let two = solve(&all[..2]).unwrap();
        let five = solve(&all).unwrap();
        assert!(two.points.len() > 100);
        assert!(five.points.len() > two.points.len());
        let (few, _) = compare(&scene, &two);
        let (many, _) = compare(&scene, &five);
        assert!(few < 0.25, "two angles: {few} m off");
        assert!(many < few, "five angles ({many}) should beat two ({few})");
    }

    #[test]
    fn misread_sightings_are_left_out() {
        let scene = Scene::demo(&[220, 110, 90]);
        let views: Vec<View> = (0..4)
            .map(|i| view(&scene, &Camera::orbit(i, 1280, 720), 0.6, 12))
            .collect();
        let solved = solve(&views).unwrap();
        let (typical, most) = compare(&scene, &solved);
        assert!(typical < 0.04, "typically {typical} m off");
        assert!(most < 0.15, "2% are more than {most} m off");
    }

    #[test]
    fn a_flat_curtain_is_solved_too() {
        // Only the curtain: every LED in one plane.
        let mut scene = Scene::demo(&[0, 0, 0, 200]);
        scene.leds.retain(|l| l.at.z < -5.0);
        let views: Vec<View> = (0..3)
            .map(|i| view(&scene, &Camera::orbit(i, 1280, 720), 0.5, 0))
            .collect();
        let solved = solve(&views).unwrap();
        assert!(solved.points.len() >= 190);
        let (typical, _) = compare(&scene, &solved);
        assert!(typical < 0.05, "typically {typical} m off");
    }

    /// What a tracking phone would report for `camera`: its lens, and its
    /// position and heading a little off (trackers drift).
    fn tracked(camera: &Camera, session: &str, wobble: f64) -> Known {
        let off = V3::new(0.6, -0.3, 0.5) * wobble;
        Known {
            focal: camera.focal,
            centre: (camera.width as f64 / 2.0, camera.height as f64 / 2.0),
            pose: Pose {
                r: rotation(off * 0.2) * camera.rotation,
                t: -(camera.rotation * (camera.at + off)),
            },
            session: session.into(),
            tracking_normal: true,
        }
    }

    #[test]
    fn recovers_from_significant_arkit_drift() {
        // Simulate ~2.3° rotational drift + ~12 cm translation drift between
        // views (typical dark-room ARKit drift). The old single-stage solver
        // dropped almost all LEDs at WRONG=0.008; two-stage initialization
        // absorbs the drift and recovers accurate 3D positions.
        let scene = Scene::demo(&[220, 110, 90]);
        let views: Vec<View> = (0..3)
            .map(|i| {
                let camera = Camera::orbit(i, 1280, 720);
                let drift = 0.04 * i as f64; // 0°, 2.3°, 4.6°
                let r = rotation(V3::new(0.0, drift, 0.0)) * camera.rotation;
                let shift = V3::new(0.08 * i as f64, 0.0, -0.06 * i as f64);
                View {
                    known: Some(Known {
                        focal: camera.focal,
                        centre: (camera.width as f64 / 2.0, camera.height as f64 / 2.0),
                        pose: Pose {
                            r,
                            t: -(r * (camera.at + shift)),
                        },
                        session: "dark-walk".into(),
                        tracking_normal: true,
                    }),
                    ..view(&scene, &camera, 0.6, 0)
                }
            })
            .collect();
        let solved = solve(&views).unwrap();
        assert!(solved.poses.iter().all(Option::is_some));
        assert!(
            solved.points.len() > 240,
            "only {} LEDs",
            solved.points.len()
        );
        let (typical, _) = compare(&scene, &solved);
        assert!(typical < 0.05, "typically {typical} m off");
    }

    #[test]
    fn tracked_cameras_give_real_positions_scale_and_up() {
        let scene = Scene::demo(&[220, 110, 90]);
        let views: Vec<View> = (0..4)
            .map(|i| {
                let camera = Camera::orbit(i, 1280, 720);
                View {
                    // An untracked angle among them is still placed.
                    known: (i != 2).then(|| tracked(&camera, "walk", 0.03 * (i as f64 - 1.0))),
                    ..view(&scene, &camera, 0.6, 0)
                }
            })
            .collect();
        let solved = solve(&views).unwrap();
        assert!(solved.poses.iter().all(Option::is_some));
        assert_eq!(solved.up, Some(V3::y()));
        let scale = solved.per_metre.unwrap();
        assert!((scale - 1.0).abs() < 0.03, "{scale} units per metre");
        // No fitting: the LEDs are where they really are, to within the
        // tracker's own drift.
        let mut off: Vec<f64> = solved
            .points
            .iter()
            .map(|(led, p)| (p.at - scene.leds[*led as usize].at).norm())
            .collect();
        off.sort_by(f64::total_cmp);
        assert!(
            off[off.len() / 2] < 0.08,
            "typically {} m off",
            off[off.len() / 2]
        );
        assert!(solved.points.len() > 250);
        // Each camera keeps the lens it reported.
        let lens = Camera::orbit(0, 1280, 720).focal / 1280.0;
        assert!((solved.focals[0] - lens).abs() < 1e-9);
    }

    #[test]
    fn views_that_share_nothing_are_refused_or_left_out() {
        let scene = Scene::demo(&[150, 80]);
        let a = view(&scene, &Camera::orbit(0, 1280, 720), 0.5, 0);
        let b = view(&scene, &Camera::orbit(1, 1280, 720), 0.5, 0);
        // A view of other LEDs altogether.
        let stranger = View {
            known: None,
            width: 1280.0,
            height: 720.0,
            sightings: (0..40)
                .map(|i| (5000 + i, 30.0 * i as f64, 300.0))
                .collect(),
        };
        assert!(solve(std::slice::from_ref(&a)).is_err());
        // The same spot twice says nothing about depth.
        let again = view(&scene, &Camera::orbit(0, 1280, 720), 0.5, 0);
        assert!(solve(&[again, view(&scene, &Camera::orbit(0, 1280, 720), 0.5, 0)]).is_err());
        let solved = solve(&[a, b, stranger]).unwrap();
        assert!(solved.poses[0].is_some() && solved.poses[1].is_some());
        assert!(solved.poses[2].is_none());
    }
}
