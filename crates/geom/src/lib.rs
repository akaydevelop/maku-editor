//! 2D geometry for FilmCraft: vectors, rectangles and affine transforms (Motion effect math).

#![cfg_attr(not(test), deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable))]

use serde::{Deserialize, Serialize};
use std::ops::{Add, Mul, Sub};

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Vec2 {
    pub x: f64,
    pub y: f64,
}

impl Vec2 {
    pub const ZERO: Vec2 = Vec2 { x: 0.0, y: 0.0 };
    pub const fn new(x: f64, y: f64) -> Self {
        Self { x, y }
    }
    pub fn length(self) -> f64 {
        self.x.hypot(self.y)
    }
    pub fn lerp(self, o: Vec2, t: f64) -> Vec2 {
        Vec2::new(self.x + (o.x - self.x) * t, self.y + (o.y - self.y) * t)
    }
}
impl Add for Vec2 {
    type Output = Vec2;
    fn add(self, o: Vec2) -> Vec2 {
        Vec2::new(self.x + o.x, self.y + o.y)
    }
}
impl Sub for Vec2 {
    type Output = Vec2;
    fn sub(self, o: Vec2) -> Vec2 {
        Vec2::new(self.x - o.x, self.y - o.y)
    }
}
impl Mul<f64> for Vec2 {
    type Output = Vec2;
    fn mul(self, s: f64) -> Vec2 {
        Vec2::new(self.x * s, self.y * s)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

impl Rect {
    pub const fn new(x: f64, y: f64, w: f64, h: f64) -> Self {
        Self { x, y, w, h }
    }
    pub fn right(&self) -> f64 {
        self.x + self.w
    }
    pub fn bottom(&self) -> f64 {
        self.y + self.h
    }
    pub fn contains(&self, p: Vec2) -> bool {
        p.x >= self.x && p.y >= self.y && p.x < self.right() && p.y < self.bottom()
    }
    pub fn intersect(&self, o: &Rect) -> Option<Rect> {
        let x0 = self.x.max(o.x);
        let y0 = self.y.max(o.y);
        let x1 = self.right().min(o.right());
        let y1 = self.bottom().min(o.bottom());
        (x1 > x0 && y1 > y0).then(|| Rect::new(x0, y0, x1 - x0, y1 - y0))
    }
    pub fn union(&self, o: &Rect) -> Rect {
        let x0 = self.x.min(o.x);
        let y0 = self.y.min(o.y);
        Rect::new(x0, y0, self.right().max(o.right()) - x0, self.bottom().max(o.bottom()) - y0)
    }
    /// Fit `inner` (w,h) inside this rect preserving aspect, centered.
    pub fn fit(&self, w: f64, h: f64) -> Rect {
        let s = (self.w / w).min(self.h / h);
        let (fw, fh) = (w * s, h * s);
        Rect::new(self.x + (self.w - fw) / 2.0, self.y + (self.h - fh) / 2.0, fw, fh)
    }
}

/// Affine transform `[a c e; b d f; 0 0 1]` mapping (x, y) → (a x + c y + e, b x + d y + f).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Affine {
    pub a: f64,
    pub b: f64,
    pub c: f64,
    pub d: f64,
    pub e: f64,
    pub f: f64,
}

impl Default for Affine {
    fn default() -> Self {
        Self::IDENTITY
    }
}

impl Affine {
    pub const IDENTITY: Affine = Affine { a: 1.0, b: 0.0, c: 0.0, d: 1.0, e: 0.0, f: 0.0 };
    pub fn translate(x: f64, y: f64) -> Self {
        Affine { e: x, f: y, ..Self::IDENTITY }
    }
    pub fn scale(sx: f64, sy: f64) -> Self {
        Affine { a: sx, d: sy, ..Self::IDENTITY }
    }
    /// Rotation by `deg` degrees, clockwise on screen (y down), matching Premiere's Rotation.
    pub fn rotate_deg(deg: f64) -> Self {
        let (s, c) = deg.to_radians().sin_cos();
        Affine { a: c, b: s, c: -s, d: c, e: 0.0, f: 0.0 }
    }
    /// `self * o`: apply `o` first, then `self`.
    pub fn then_apply(&self, o: &Affine) -> Affine {
        // result = self ∘ o
        Affine {
            a: self.a * o.a + self.c * o.b,
            b: self.b * o.a + self.d * o.b,
            c: self.a * o.c + self.c * o.d,
            d: self.b * o.c + self.d * o.d,
            e: self.a * o.e + self.c * o.f + self.e,
            f: self.b * o.e + self.d * o.f + self.f,
        }
    }
    pub fn apply(&self, p: Vec2) -> Vec2 {
        Vec2::new(self.a * p.x + self.c * p.y + self.e, self.b * p.x + self.d * p.y + self.f)
    }
    pub fn determinant(&self) -> f64 {
        self.a * self.d - self.b * self.c
    }
    pub fn inverse(&self) -> Option<Affine> {
        let det = self.determinant();
        if det.abs() < 1e-12 {
            return None;
        }
        let inv = 1.0 / det;
        let a = self.d * inv;
        let b = -self.b * inv;
        let c = -self.c * inv;
        let d = self.a * inv;
        Some(Affine { a, b, c, d, e: -(a * self.e + c * self.f), f: -(b * self.e + d * self.f) })
    }
    pub fn is_identity(&self) -> bool {
        *self == Self::IDENTITY
    }
    /// Bounding box of a transformed rect.
    pub fn bounds(&self, r: &Rect) -> Rect {
        let pts = [Vec2::new(r.x, r.y), Vec2::new(r.right(), r.y), Vec2::new(r.x, r.bottom()), Vec2::new(r.right(), r.bottom())].map(|p| self.apply(p));
        let x0 = pts.iter().map(|p| p.x).fold(f64::INFINITY, f64::min);
        let y0 = pts.iter().map(|p| p.y).fold(f64::INFINITY, f64::min);
        let x1 = pts.iter().map(|p| p.x).fold(f64::NEG_INFINITY, f64::max);
        let y1 = pts.iter().map(|p| p.y).fold(f64::NEG_INFINITY, f64::max);
        Rect::new(x0, y0, x1 - x0, y1 - y0)
    }

    /// Premiere's Motion effect: the source's anchor point is placed at `position` (sequence pixels),
    /// scaled by `scale` (1.0 = 100%) around the anchor and rotated by `rotation_deg`.
    pub fn motion(position: Vec2, scale: Vec2, rotation_deg: f64, anchor: Vec2) -> Affine {
        Affine::translate(position.x, position.y)
            .then_apply(&Affine::rotate_deg(rotation_deg))
            .then_apply(&Affine::scale(scale.x, scale.y))
            .then_apply(&Affine::translate(-anchor.x, -anchor.y))
    }
}

/// 3×3 projective homography, row-major `[h00, h01, h02, h10, h11, h12, h20, h21, h22]`, mapping
/// homogeneous `(x, y, 1)` → `((h00 x + h01 y + h02)/w, (h10 x + h11 y + h12)/w)` where
/// `w = h20 x + h21 y + h22`.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Homography(pub [f64; 9]);

impl Default for Homography {
    fn default() -> Self {
        Self::IDENTITY
    }
}

impl Homography {
    pub const IDENTITY: Homography = Homography([1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0]);

    pub fn from_affine(m: &Affine) -> Self {
        Homography([m.a, m.c, m.e, m.b, m.d, m.f, 0.0, 0.0, 1.0])
    }

    /// Normalize so `h[8] == 1.0` when non-zero.
    pub fn normalized(self) -> Self {
        let s = self.0[8];
        if s.abs() < 1e-18 || (s - 1.0).abs() < 1e-15 {
            self
        } else {
            Homography(self.0.map(|v| v / s))
        }
    }

    /// Matrix product `self * o`: apply `o` first, then `self`.
    pub fn then_apply(&self, o: &Homography) -> Homography {
        let a = &self.0;
        let b = &o.0;
        let mut r = [0.0; 9];
        for row in 0..3 {
            for col in 0..3 {
                r[row * 3 + col] = a[row * 3] * b[col] + a[row * 3 + 1] * b[3 + col] + a[row * 3 + 2] * b[6 + col];
            }
        }
        Homography(r).normalized()
    }

    pub fn inverse(&self) -> Option<Homography> {
        let [a, b, c, d, e, f, g, h, i] = self.0;
        let co = [
            e * i - f * h,
            -(d * i - f * g),
            d * h - e * g,
            -(b * i - c * h),
            a * i - c * g,
            -(a * h - b * g),
            b * f - c * e,
            -(a * f - c * d),
            a * e - b * d,
        ];
        let det = a * co[0] + b * co[1] + c * co[2];
        if det.abs() < 1e-18 || !det.is_finite() {
            return None;
        }
        Some(Homography([co[0] / det, co[3] / det, co[6] / det, co[1] / det, co[4] / det, co[7] / det, co[2] / det, co[5] / det, co[8] / det]).normalized())
    }

    #[inline]
    pub fn apply(&self, p: Vec2) -> Option<Vec2> {
        let m = &self.0;
        let w = m[6] * p.x + m[7] * p.y + m[8];
        if w.abs() < 1e-12 || !w.is_finite() {
            return None;
        }
        Some(Vec2::new((m[0] * p.x + m[1] * p.y + m[2]) / w, (m[3] * p.x + m[4] * p.y + m[5]) / w))
    }

    /// 2×2 Jacobian `d(apply(p))/dp` at `p`, used to transport Bézier tangent vectors accurately
    /// under projective warps.
    pub fn jacobian_at(&self, p: Vec2) -> Option<[[f64; 2]; 2]> {
        let m = &self.0;
        let nx = m[0] * p.x + m[1] * p.y + m[2];
        let ny = m[3] * p.x + m[4] * p.y + m[5];
        let w = m[6] * p.x + m[7] * p.y + m[8];
        if w.abs() < 1e-12 || !w.is_finite() {
            return None;
        }
        let w2 = w * w;
        Some([
            [(m[0] * w - nx * m[6]) / w2, (m[1] * w - nx * m[7]) / w2],
            [(m[3] * w - ny * m[6]) / w2, (m[4] * w - ny * m[7]) / w2],
        ])
    }

    /// Heckbert's unit-square `(0,0),(1,0),(1,1),(0,1)` → quad `q` mapping.
    pub fn square_to_quad(q: [Vec2; 4]) -> Option<Homography> {
        let [p0, p1, p2, p3] = q;
        let sx = p0.x - p1.x + p2.x - p3.x;
        let sy = p0.y - p1.y + p2.y - p3.y;
        if sx.abs() < 1e-12 && sy.abs() < 1e-12 {
            return Some(Homography([p1.x - p0.x, p3.x - p0.x, p0.x, p1.y - p0.y, p3.y - p0.y, p0.y, 0.0, 0.0, 1.0]));
        }
        let (dx1, dx2, dy1, dy2) = (p1.x - p2.x, p3.x - p2.x, p1.y - p2.y, p3.y - p2.y);
        let det = dx1 * dy2 - dx2 * dy1;
        if det.abs() < 1e-18 || !det.is_finite() {
            return None;
        }
        let g = (sx * dy2 - dx2 * sy) / det;
        let h = (dx1 * sy - sx * dy1) / det;
        Some(Homography([
            p1.x - p0.x + g * p1.x,
            p3.x - p0.x + h * p3.x,
            p0.x,
            p1.y - p0.y + g * p1.y,
            p3.y - p0.y + h * p3.y,
            p0.y,
            g,
            h,
            1.0,
        ]))
    }

    /// Projective mapping taking `src` quad corners (TL, TR, BR, BL) to `dst` quad corners.
    pub fn from_quads(src: [Vec2; 4], dst: [Vec2; 4]) -> Option<Homography> {
        let h_src = Self::square_to_quad(src)?;
        let h_dst = Self::square_to_quad(dst)?;
        Some(h_dst.then_apply(&h_src.inverse()?))
    }

    pub fn is_finite(&self) -> bool {
        self.0.iter().all(|v| v.is_finite())
    }

    pub fn to_f32(&self) -> [f32; 9] {
        self.0.map(|v| v as f32)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn homography_from_quads_and_jacobian() {
        let src = [Vec2::new(10.0, 20.0), Vec2::new(210.0, 20.0), Vec2::new(210.0, 140.0), Vec2::new(10.0, 140.0)];
        let dst = [Vec2::new(30.0, 10.0), Vec2::new(240.0, 35.0), Vec2::new(190.0, 175.0), Vec2::new(5.0, 150.0)];
        let h = Homography::from_quads(src, dst).unwrap();
        let inv = h.inverse().unwrap();
        for (s, d) in src.iter().zip(&dst) {
            assert!((h.apply(*s).unwrap() - *d).length() < 1e-7);
            assert!((inv.apply(*d).unwrap() - *s).length() < 1e-7);
        }
        // Check Jacobian against finite difference at center.
        let p = Vec2::new(110.0, 80.0);
        let j = h.jacobian_at(p).unwrap();
        let eps = 1e-6;
        let dx = (h.apply(Vec2::new(p.x + eps, p.y)).unwrap() - h.apply(Vec2::new(p.x - eps, p.y)).unwrap()) * (0.5 / eps);
        let dy = (h.apply(Vec2::new(p.x, p.y + eps)).unwrap() - h.apply(Vec2::new(p.x, p.y - eps)).unwrap()) * (0.5 / eps);
        assert!((j[0][0] - dx.x).abs() < 1e-5 && (j[1][0] - dx.y).abs() < 1e-5);
        assert!((j[0][1] - dy.x).abs() < 1e-5 && (j[1][1] - dy.y).abs() < 1e-5);
    }

    #[test]
    fn inverse_roundtrip() {
        let m = Affine::motion(Vec2::new(960.0, 540.0), Vec2::new(1.5, 0.75), 33.0, Vec2::new(100.0, 50.0));
        let inv = m.inverse().unwrap();
        let p = Vec2::new(12.0, -7.0);
        let q = inv.apply(m.apply(p));
        assert!((p - q).length() < 1e-9);
    }

    #[test]
    fn motion_anchor_lands_on_position() {
        let m = Affine::motion(Vec2::new(960.0, 540.0), Vec2::new(2.0, 2.0), 90.0, Vec2::new(10.0, 20.0));
        let p = m.apply(Vec2::new(10.0, 20.0));
        assert!((p - Vec2::new(960.0, 540.0)).length() < 1e-9);
    }

    #[test]
    fn fit_rect() {
        let r = Rect::new(0.0, 0.0, 200.0, 100.0).fit(16.0, 9.0);
        assert!((r.h - 100.0).abs() < 1e-9 && (r.w - 177.777).abs() < 0.01);
    }
}
