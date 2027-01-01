//! Where the model is looked at from. Z is up, as in OpenSCAD.

use glam::{Mat4, Vec2, Vec3};

/// The vertical opening angle.
const FOV: f32 = 0.5;
const STEEPEST: f32 = std::f32::consts::FRAC_PI_2;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Camera {
    pub target: Vec3,
    /// Around z, from the x axis, in radians.
    pub yaw: f32,
    /// Above the ground.
    pub pitch: f32,
    pub distance: f32,
    pub orthographic: bool,
}

impl Default for Camera {
    fn default() -> Self {
        let (yaw, pitch) = View::Iso.angles();
        Camera { target: Vec3::ZERO, yaw, pitch, distance: 200.0, orthographic: false }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum View {
    Iso,
    Top,
    Front,
    Right,
}

impl View {
    fn angles(self) -> (f32, f32) {
        let quarter = std::f32::consts::FRAC_PI_2;
        match self {
            View::Iso => (-quarter * 2.0 / 3.0, 0.55),
            View::Top => (-quarter, STEEPEST),
            View::Front => (-quarter, 0.0),
            View::Right => (0.0, 0.0),
        }
    }
}

impl Camera {
    /// To the right, up, and towards the viewer.
    pub fn axes(&self) -> [Vec3; 3] {
        let ((sy, cy), (sp, cp)) = (self.yaw.sin_cos(), self.pitch.sin_cos());
        let back = Vec3::new(cp * cy, cp * sy, sp);
        let right = Vec3::new(-sy, cy, 0.0);
        [right, back.cross(right), back]
    }

    pub fn eye(&self) -> Vec3 {
        self.target + self.axes()[2] * self.distance
    }

    /// Half the height of what is seen at the target.
    fn half_height(&self) -> f32 {
        self.distance * (FOV / 2.0).tan()
    }

    /// From the world to the screen. `reach`: how far around the target
    /// anything is drawn.
    pub fn matrix(&self, size: Vec2, reach: f32) -> Mat4 {
        let [_, up, _] = self.axes();
        let aspect = (size.x / size.y).max(0.01);
        let view = Mat4::look_at_rh(self.eye(), self.target, up);
        let far = self.distance + reach;
        if self.orthographic {
            let h = self.half_height();
            return Mat4::orthographic_rh(-h * aspect, h * aspect, -h, h, self.distance - far, far) * view;
        }
        let near = self.distance * 0.05;
        Mat4::perspective_rh(FOV, aspect, near, far) * view
    }

    /// Where a ray through a point of the view starts, and its direction.
    /// `at`: from the middle of the view.
    pub fn ray(&self, at: Vec2, size: Vec2) -> (Vec3, Vec3) {
        let [right, up, back] = self.axes();
        let across = (right * at.x - up * at.y) * (2.0 * self.half_height() / size.y);
        if self.orthographic {
            // From far enough outside to be in front of everything.
            return (self.target + across + back * 1e5_f32.max(self.distance * 10.0), -back);
        }
        (self.eye(), across - back * self.distance)
    }

    pub fn orbit(&mut self, by: Vec2) {
        self.yaw = (self.yaw - by.x * 0.008) % std::f32::consts::TAU;
        self.pitch = (self.pitch + by.y * 0.008).clamp(-STEEPEST, STEEPEST);
    }

    /// Moves so that what is under the pointer stays there.
    pub fn pan(&mut self, by: Vec2, size: Vec2) {
        let k = 2.0 * self.half_height() / size.y;
        let [right, up, _] = self.axes();
        self.target += (up * by.y - right * by.x) * k;
    }

    /// `at`: the pointer, from the middle of the view.
    pub fn zoom(&mut self, factor: f32, at: Vec2, size: Vec2) {
        let new = (self.distance / factor).clamp(1e-2, 1e6);
        let k = 2.0 * self.half_height() / size.y * (1.0 - new / self.distance);
        let [right, up, _] = self.axes();
        self.target += (right * at.x - up * at.y) * k;
        self.distance = new;
    }

    /// Shows all of a box.
    pub fn fit(&mut self, (lo, hi): (Vec3, Vec3), size: Vec2) {
        self.target = (lo + hi) / 2.0;
        let r = ((hi - lo).length() / 2.0).max(0.5);
        let aspect = (size.x / size.y).clamp(0.05, 1.0);
        self.distance = r / (FOV / 2.0).sin() / aspect * 1.05;
    }

    pub fn look(&mut self, v: View) {
        (self.yaw, self.pitch) = v.angles();
    }

    /// Between two cameras, for a short move from one view to another.
    pub fn between(a: &Camera, b: &Camera, t: f32) -> Camera {
        let t = t * t * (3.0 - 2.0 * t);
        let turn = std::f32::consts::TAU;
        let way = (b.yaw - a.yaw + turn / 2.0).rem_euclid(turn) - turn / 2.0;
        Camera {
            target: a.target.lerp(b.target, t),
            yaw: a.yaw + way * t,
            pitch: a.pitch + (b.pitch - a.pitch) * t,
            distance: a.distance * (b.distance / a.distance).powf(t),
            orthographic: b.orthographic,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SIZE: Vec2 = Vec2::new(800.0, 600.0);

    /// Where a point is seen, in pixels from the middle.
    fn seen(c: &Camera, p: Vec3) -> Vec2 {
        let q = c.matrix(SIZE, 500.0).project_point3(p);
        Vec2::new(q.x * SIZE.x / 2.0, -q.y * SIZE.y / 2.0)
    }

    #[test]
    fn standard_views() {
        let mut c = Camera::default();
        c.look(View::Front);
        assert!(seen(&c, Vec3::X).x > 1.0 && seen(&c, Vec3::Z).y < -1.0);
        c.look(View::Right);
        assert!(seen(&c, Vec3::Y).x > 1.0 && seen(&c, Vec3::Z).y < -1.0);
        c.look(View::Top);
        assert!(seen(&c, Vec3::X).x > 1.0 && seen(&c, Vec3::Y).y < -1.0);
    }

    #[test]
    fn the_point_under_the_pointer_stays() {
        for orthographic in [true, false] {
            let mut c = Camera { orthographic, ..Default::default() };
            let at = Vec2::new(130.0, -90.0);
            let [right, up, _] = c.axes();
            let k = 2.0 * c.half_height() / SIZE.y;
            let p = c.target + (right * at.x - up * at.y) * k;
            assert!((seen(&c, p) - at).length() < 0.1);
            c.zoom(1.7, at, SIZE);
            assert!((seen(&c, p) - at).length() < 0.1);
            c.pan(Vec2::new(10.0, 20.0), SIZE);
            assert!((seen(&c, p) - at - Vec2::new(10.0, 20.0)).length() < 0.1);
        }
    }

    #[test]
    fn a_ray_goes_through_its_point() {
        for orthographic in [true, false] {
            let c = Camera { orthographic, target: Vec3::new(3.0, 4.0, 5.0), ..Default::default() };
            let at = Vec2::new(-210.0, 120.0);
            let (from, along) = c.ray(at, SIZE);
            // Where it is at the target's distance.
            let t = (c.target - from).dot(c.axes()[2]) / along.dot(c.axes()[2]);
            assert!((seen(&c, from + along * t) - at).length() < 0.2);
        }
    }

    #[test]
    fn fit_shows_every_corner() {
        let (lo, hi) = (Vec3::new(-5.0, 10.0, 0.0), Vec3::new(95.0, 30.0, 220.0));
        for size in [SIZE, Vec2::new(300.0, 900.0)] {
            for view in [View::Iso, View::Top, View::Front, View::Right] {
                let mut c = Camera::default();
                c.look(view);
                c.fit((lo, hi), size);
                for i in 0..8 {
                    let p = Vec3::new([lo.x, hi.x][i & 1], [lo.y, hi.y][i >> 1 & 1], [lo.z, hi.z][i >> 2]);
                    let q = c.matrix(size, 500.0).project_point3(p);
                    assert!(q.x.abs() < 1.0 && q.y.abs() < 1.0 && (0.0..1.0).contains(&q.z), "{view:?} {q}");
                }
            }
        }
    }
}
