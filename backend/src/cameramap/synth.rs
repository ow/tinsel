//! A made-up installation and a made-up camera, for testing the 3D solver
//! without strings or a phone.

use nalgebra::{Matrix3, Vector3};

type V3 = Vector3<f64>;

pub struct Led {
    pub at: V3,
    /// Which way the LED faces, when something (a trunk, a pillar) hides it
    /// from behind.
    pub facing: Option<V3>,
}

pub struct Scene {
    pub leds: Vec<Led>,
}

impl Scene {
    /// One shape per string, side by side and at different depths, in
    /// metres with y up: a tree, a pillar, a string running away up the
    /// driveway, a curtain; then the same again.
    pub fn demo(counts: &[usize]) -> Self {
        let mut leds = Vec::new();
        for (k, &n) in counts.iter().enumerate() {
            let slot = (k / 4) as f64;
            let t_of = |i: usize| i as f64 / (n.max(2) - 1) as f64;
            for i in 0..n {
                let t = t_of(i);
                let led = match k % 4 {
                    0 => {
                        // A cone, wound bottom to top.
                        let centre = V3::new(-2.6 + slot * 1.3, 0.0, -0.4 - slot * 2.0);
                        let turns = (n as f64 / 14.0).max(3.0);
                        let a = t * turns * std::f64::consts::TAU;
                        let r = 1.05 * (1.0 - t) + 0.08;
                        let out = V3::new(a.cos(), 0.0, a.sin());
                        Led {
                            at: centre + out * r + V3::new(0.0, 0.3 + 2.6 * t, 0.0),
                            facing: Some(out),
                        }
                    }
                    1 => {
                        // A pillar further back, wrapped in a helix.
                        let centre = V3::new(0.4 + slot * 1.1, 0.0, -3.4 - slot);
                        let a = t * (n as f64 / 9.0).max(3.0) * std::f64::consts::TAU;
                        let out = V3::new(a.cos(), 0.0, a.sin());
                        Led {
                            at: centre + out * 0.32 + V3::new(0.0, 0.2 + 2.3 * t, 0.0),
                            facing: Some(out),
                        }
                    }
                    2 => {
                        // Along the driveway, away from the viewer, sagging
                        // between its posts.
                        let sag = (t * 5.0 * std::f64::consts::PI).sin().abs();
                        Led {
                            at: V3::new(
                                3.0 + 0.5 * t + slot,
                                1.5 - 0.3 * sag + 0.15 * t,
                                1.5 - 6.5 * t,
                            ),
                            facing: None,
                        }
                    }
                    _ => {
                        // A curtain on the wall behind: strands of ten.
                        let strand = (i / 10) as f64;
                        let down = (i % 10) as f64 / 9.0;
                        let strands = (n.div_ceil(10).max(2) - 1) as f64;
                        Led {
                            at: V3::new(
                                -1.5 + 3.0 * strand / strands,
                                3.0 - 1.6 * down,
                                -5.2 - slot * 0.3,
                            ),
                            facing: None,
                        }
                    }
                };
                leds.push(led);
            }
        }
        Self { leds }
    }

    /// The LEDs the camera can see: in the picture and not turned away.
    pub fn visible(&self, camera: &Camera) -> Vec<usize> {
        (0..self.leds.len())
            .filter(|&i| {
                let led = &self.leds[i];
                let facing = led
                    .facing
                    .is_none_or(|f| f.dot(&(camera.at - led.at).normalize()) > -0.25);
                let inside = camera.project(led.at).is_some_and(|(x, y, _)| {
                    x >= 2.0
                        && y >= 2.0
                        && x < camera.width as f64 - 2.0
                        && y < camera.height as f64 - 2.0
                });
                facing && inside
            })
            .collect()
    }
}

#[derive(Clone)]
pub struct Camera {
    pub at: V3,
    /// World → camera: the rows are the camera's right, down and forward.
    pub rotation: Matrix3<f64>,
    /// Focal length in pixels.
    pub focal: f64,
    pub width: usize,
    pub height: usize,
}

impl Camera {
    pub fn looking(
        at: V3,
        target: V3,
        roll: f64,
        hfov_deg: f64,
        width: usize,
        height: usize,
    ) -> Self {
        let forward = (target - at).normalize();
        let right = forward.cross(&V3::y()).normalize();
        let down = forward.cross(&right);
        let (s, c) = roll.sin_cos();
        let (right, down) = (right * c + down * s, down * c - right * s);
        Self {
            at,
            rotation: Matrix3::from_rows(&[
                right.transpose(),
                down.transpose(),
                forward.transpose(),
            ]),
            focal: 0.5 * width.max(height) as f64 / (hfov_deg.to_radians() / 2.0).tan(),
            width,
            height,
        }
    }

    /// The `i`th stop of someone walking around the front of the demo
    /// scene with a phone: a new bearing each time, never quite level.
    pub fn orbit(i: usize, width: usize, height: usize) -> Self {
        let bearing = [-8.0, 24.0, -38.0, 52.0, 8.0, -62.0, 70.0][i % 7] + (i / 7) as f64 * 5.0;
        let a = f64::to_radians(bearing);
        let target = V3::new(0.2, 1.5, -2.2);
        let distance = 9.5 + 0.6 * (i as f64 * 1.7).sin();
        let at = target
            + V3::new(
                a.sin() * distance,
                0.1 + 0.25 * (i as f64).cos(),
                a.cos() * distance,
            );
        Self::looking(
            at,
            target,
            0.03 * (i as f64 * 2.3).sin(),
            62.0,
            width,
            height,
        )
    }

    /// Pixel position and depth, when the point is in front of the camera.
    pub fn project(&self, p: V3) -> Option<(f64, f64, f64)> {
        let c = self.rotation * (p - self.at);
        (c.z > 0.05).then(|| {
            (
                self.width as f64 / 2.0 + self.focal * c.x / c.z,
                self.height as f64 / 2.0 + self.focal * c.y / c.z,
                c.z,
            )
        })
    }
}
