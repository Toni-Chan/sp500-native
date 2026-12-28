//! Operator curves, like a Curves layer in an image editor: one master curve and one each for red, green and blue,
//! applied to the finished picture. Points are `(input, output)` in 0..=255, joined by a natural cubic spline and
//! flat outside the first and last point. The desktop panel draws the same spline (`js/curves.js`).

pub const MAX_POINTS: usize = 16;

/// Up to [`MAX_POINTS`] points with rising input. Fewer than two means "not set" (a straight line).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Curve { len: u8, pts: [(u8, u8); MAX_POINTS] }

impl Curve {
    /// Sorts the points; of two with the same input the first is kept, and any past the maximum are dropped.
    pub fn new(points: &[(u8, u8)]) -> Self {
        let mut v = points.to_vec();
        v.sort_by_key(|p| p.0);
        v.dedup_by_key(|p| p.0);
        v.truncate(MAX_POINTS);
        let mut c = Self::default();
        if v.len() >= 2 {
            c.len = v.len() as u8;
            c.pts[..v.len()].copy_from_slice(&v);
        }
        c
    }
    pub fn points(&self) -> &[(u8, u8)] { &self.pts[..self.len as usize] }
    fn is_identity(&self) -> bool {
        let p = self.points();
        p.is_empty() || (p[0].0 == 0 && p[p.len() - 1].0 == 255 && p.iter().all(|&(x, y)| x == y))
    }

    /// Output for every 16-bit input.
    fn table(&self) -> Vec<u16> {
        if self.is_identity() { return (0..=u16::MAX).collect(); }
        let p: Vec<(f64, f64)> = self.points().iter().map(|&(x, y)| (x as f64, y as f64)).collect();
        let n = p.len();
        // second derivatives of the natural spline (Thomas algorithm)
        let (mut m, mut u) = (vec![0.0; n], vec![0.0; n]);
        for i in 1..n - 1 {
            let (h0, h1) = (p[i].0 - p[i - 1].0, p[i + 1].0 - p[i].0);
            let s = h0 / (h0 + h1);
            let d = s * m[i - 1] + 2.0;
            m[i] = (s - 1.0) / d;
            u[i] = (6.0 * ((p[i + 1].1 - p[i].1) / h1 - (p[i].1 - p[i - 1].1) / h0) / (h0 + h1) - s * u[i - 1]) / d;
        }
        m[n - 1] = 0.0;
        for i in (0..n - 1).rev() { m[i] = m[i] * m[i + 1] + u[i]; }
        let mut k = 0;
        (0..=u16::MAX).map(|v| {
            let x = (v as f64 / 257.0).clamp(p[0].0, p[n - 1].0);
            while k + 2 < n && x > p[k + 1].0 { k += 1; }
            let h = p[k + 1].0 - p[k].0;
            let (a, b) = ((p[k + 1].0 - x) / h, (x - p[k].0) / h);
            let y = a * p[k].1 + b * p[k + 1].1 + ((a * a * a - a) * m[k] + (b * b * b - b) * m[k + 1]) * h * h / 6.0;
            (y * 257.0).round().clamp(0.0, 65535.0) as u16
        }).collect()
    }
}

/// Master, red, green, blue.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Curves(pub [Curve; 4]);

impl Curves {
    pub fn is_identity(&self) -> bool { self.0.iter().all(Curve::is_identity) }

    /// Apply to interleaved RGB16: each channel's own curve first, then the master.
    pub fn apply(&self, px: &mut [u16]) {
        if self.is_identity() { return; }
        let master = self.0[0].table();
        let lut: Vec<Vec<u16>> = self.0[1..].iter().map(|c| c.table().into_iter().map(|v| master[v as usize]).collect()).collect();
        for p in px.chunks_exact_mut(3) {
            for c in 0..3 { p[c] = lut[c][p[c] as usize]; }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn curves_pass_through_their_points_and_stay_flat_outside() {
        let c = Curve::new(&[(200, 230), (20, 0), (100, 140), (100, 9)]);
        assert_eq!(c.points(), [(20, 0), (100, 140), (200, 230)], "sorted, first of a duplicate kept");
        let t = c.table();
        for &(x, y) in c.points() { assert!((t[x as usize * 257] as i32 - y as i32 * 257).abs() <= 1); }
        assert_eq!((t[0], t[65535]), (0, 230 * 257));
        // same values as the panel's spline, see js/curves.js
        let s = Curve::new(&[(0, 0), (64, 40), (192, 220), (255, 255)]).table();
        assert_eq!([32usize, 96, 128, 160, 224].map(|x| (s[x * 257] as f64 / 257.0 * 10.0).round()), [152.0, 808.0, 1309.0, 1806.0, 2426.0]);
    }

    #[test]
    fn channel_curve_runs_before_the_master_and_unset_curves_change_nothing() {
        let mut px: Vec<u16> = (0..30_000u32).map(|v| (v * 2) as u16).collect();
        let before = px.clone();
        let straight = Curve::new(&[(0, 0), (128, 128), (255, 255)]);
        assert_eq!(straight.points().len(), 3, "a point on the line is kept for the panel");
        Curves([straight; 4]).apply(&mut px);
        Curves::default().apply(&mut px);
        assert_eq!(px, before);
        let invert = Curve::new(&[(0, 255), (255, 0)]);
        let half = Curve::new(&[(0, 0), (255, 128)]);
        let mut p = [0u16, 0, 0];
        Curves([half, invert, Curve::default(), Curve::default()]).apply(&mut p);
        assert_eq!(p, [128 * 257, 0, 0]);
    }
}
