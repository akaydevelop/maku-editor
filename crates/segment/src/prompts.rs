//! Turning painted strokes and earlier mattes into SAM point prompts, and picking among SAM's
//! candidate masks.

use crate::{Candidate, Label, MASK_SIDE, Point};

/// A painted stroke: its points in normalised image coordinates and whether it marks the object.
#[derive(Clone, Copy, Debug)]
pub struct Stroke<'a> {
    pub foreground: bool,
    pub pts: &'a [[f32; 2]],
}

/// Most points sampled from strokes of one kind. They are not all prompts: they check SAM's
/// candidates ([`agreement`]) and supply corrections ([`corrections`]).
const MAX_SAMPLED: usize = 96;
/// Most stroke points of one kind given to SAM at once: enough to cover multi-part subjects
/// cleanly without over-prompting SAM's decoder into fragmented sub-parts.
const MAX_PROMPTS: usize = 5;
/// Spacing of points sampled along a stroke, as a fraction of the image.
const STROKE_STEP: f32 = 0.025;

/// Points along painted strokes: every stroke's midpoint first (so no separate stroke is ever
/// dropped), then ends and spaced points along it, thinned evenly over the strokes.
pub fn from_strokes(strokes: &[Stroke<'_>]) -> Vec<Point> {
    let mut out = Vec::new();
    for fg in [true, false] {
        let mut anchors: Vec<[f32; 2]> = Vec::new();
        let mut detail: Vec<[f32; 2]> = Vec::new();
        for s in strokes.iter().filter(|s| s.foreground == fg) {
            if s.pts.len() >= 3 {
                anchors.push(s.pts[s.pts.len() / 2]);
            }
            sample_polyline(s.pts, &mut detail);
        }
        let label = if fg { Label::Foreground } else { Label::Background };
        let mut combined = Vec::with_capacity(anchors.len() + detail.len());
        combined.extend(anchors);
        combined.extend(detail);
        out.extend(spread(&combined, MAX_SAMPLED).into_iter().map(|[x, y]| Point { x, y, label }));
    }
    out
}

/// The prompts SAM gets first: any box, and at most [`MAX_PROMPTS`] points of each kind spread
/// as far apart as possible.
pub fn prompt_subset(points: &[Point]) -> Vec<Point> {
    let mut out: Vec<Point> = points.iter().filter(|p| matches!(p.label, Label::BoxTopLeft | Label::BoxBottomRight)).copied().collect();
    for label in [Label::Foreground, Label::Background] {
        let pts: Vec<[f32; 2]> = points.iter().filter(|p| p.label == label).map(|p| [p.x, p.y]).collect();
        out.extend(spread(&pts, MAX_PROMPTS).into_iter().map(|[x, y]| Point { x, y, label }));
    }
    out
}

/// At most `cap` of `pts`, each as far as possible from those already taken (farthest-point
/// sampling from the first), so a few points still cover every stroke.
fn spread(pts: &[[f32; 2]], cap: usize) -> Vec<[f32; 2]> {
    if pts.len() <= cap {
        return pts.to_vec();
    }
    let mut out = Vec::with_capacity(cap);
    let mut near = vec![f32::INFINITY; pts.len()];
    let mut next = 0usize;
    while out.len() < cap {
        let p = pts[next];
        out.push(p);
        for (d, q) in near.iter_mut().zip(pts) {
            *d = d.min((q[0] - p[0]).hypot(q[1] - p[1]));
        }
        match near.iter().enumerate().max_by(|a, b| a.1.total_cmp(b.1)) {
            Some((i, &d)) if d > 0.0 => next = i,
            _ => break,
        }
    }
    out
}

fn sample_polyline(pts: &[[f32; 2]], out: &mut Vec<[f32; 2]>) {
    let Some(&first) = pts.first() else { return };
    out.push(first);
    let mut since = 0.0f32;
    for pair in pts.windows(2) {
        let [a, b] = [pair[0], pair[1]];
        let len = (b[0] - a[0]).hypot(b[1] - a[1]);
        let mut d = STROKE_STEP - since;
        while d <= len {
            let t = d / len.max(1e-9);
            out.push([a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t]);
            d += STROKE_STEP;
        }
        since = (since + len) % STROKE_STEP;
    }
    if let Some(&last) = pts.last()
        && pts.len() > 1
    {
        out.push(last);
    }
}

/// Resample a matte to the [`MASK_SIDE`]² grid SAM's masks live on (box filter).
pub fn to_mask_grid(w: usize, h: usize, alpha: &[f32]) -> Vec<f32> {
    let mut out = vec![0.0f32; MASK_SIDE * MASK_SIDE];
    if w == 0 || h == 0 || alpha.len() != w * h {
        return out;
    }
    for gy in 0..MASK_SIDE {
        let y0 = gy * h / MASK_SIDE;
        let y1 = ((gy + 1) * h / MASK_SIDE).max(y0 + 1).min(h);
        for gx in 0..MASK_SIDE {
            let x0 = gx * w / MASK_SIDE;
            let x1 = ((gx + 1) * w / MASK_SIDE).max(x0 + 1).min(w);
            let mut sum = 0.0f32;
            for y in y0..y1 {
                sum += alpha[y * w + x0..y * w + x1].iter().sum::<f32>();
            }
            out[gy * MASK_SIDE + gx] = sum / ((y1 - y0) * (x1 - x0)) as f32;
        }
    }
    out
}

/// Prompts that carry an object from one frame to the next: a box around last frame's matte
/// (grown so the object can move) and a few points deep inside it.
///
/// `grid` is last frame's matte on the [`MASK_SIDE`]² grid ([`to_mask_grid`]). Returns no prompts
/// when the matte is empty.
pub fn from_previous(grid: &[f32]) -> Vec<Point> {
    let n = MASK_SIDE;
    if grid.len() != n * n {
        return Vec::new();
    }
    let inside: Vec<bool> = grid.iter().map(|&a| a >= 0.5).collect();
    let (mut x0, mut y0, mut x1, mut y1) = (n, n, 0usize, 0usize);
    for y in 0..n {
        for x in 0..n {
            if inside[y * n + x] {
                x0 = x0.min(x);
                y0 = y0.min(y);
                x1 = x1.max(x);
                y1 = y1.max(y);
            }
        }
    }
    if x0 > x1 {
        return Vec::new();
    }
    let side = n as f32;
    let grow_x = ((x1 - x0 + 1) as f32 * 0.08).max(2.0);
    let grow_y = ((y1 - y0 + 1) as f32 * 0.08).max(2.0);
    let mut out = vec![
        Point { x: ((x0 as f32 - grow_x) / side).clamp(0.0, 1.0), y: ((y0 as f32 - grow_y) / side).clamp(0.0, 1.0), label: Label::BoxTopLeft },
        Point { x: ((x1 as f32 + 1.0 + grow_x) / side).clamp(0.0, 1.0), y: ((y1 as f32 + 1.0 + grow_y) / side).clamp(0.0, 1.0), label: Label::BoxBottomRight },
    ];
    let mut depth = distance_inside(&inside, n);
    for _ in 0..3 {
        let Some((i, &d)) = depth.iter().enumerate().max_by(|a, b| a.1.total_cmp(b.1)) else { break };
        if d < 2.0 {
            break;
        }
        let (px, py) = (i % n, i / n);
        out.push(Point { x: (px as f32 + 0.5) / side, y: (py as f32 + 0.5) / side, label: Label::Foreground });
        // Keep the next point away from this one so the points spread over the object.
        let r = (d * 2.0).max(8.0);
        let r2 = r * r;
        let ri = r.ceil() as usize;
        for yy in py.saturating_sub(ri)..(py + ri + 1).min(n) {
            for xx in px.saturating_sub(ri)..(px + ri + 1).min(n) {
                let dx = xx as f32 - px as f32;
                let dy = yy as f32 - py as f32;
                if dx * dx + dy * dy <= r2 {
                    depth[yy * n + xx] = 0.0;
                }
            }
        }
    }
    out
}

/// Chamfer distance (3-4 weights, in pixels) from each inside pixel to the nearest outside one.
fn distance_inside(inside: &[bool], n: usize) -> Vec<f32> {
    let big = (n * 4) as f32;
    let mut d: Vec<f32> = inside.iter().map(|&i| if i { big } else { 0.0 }).collect();
    let at = |x: isize, y: isize| -> Option<usize> { (x >= 0 && y >= 0 && (x as usize) < n && (y as usize) < n).then(|| y as usize * n + x as usize) };
    for y in 0..n as isize {
        for x in 0..n as isize {
            let Some(i) = at(x, y) else { continue };
            if d[i] == 0.0 {
                continue;
            }
            let mut v = d[i];
            for (dx, dy, w) in [(-1, 0, 1.0), (0, -1, 1.0), (-1, -1, 1.4), (1, -1, 1.4)] {
                v = v.min(at(x + dx, y + dy).map_or(1.0, |j| d[j] + w));
            }
            d[i] = v;
        }
    }
    for y in (0..n as isize).rev() {
        for x in (0..n as isize).rev() {
            let Some(i) = at(x, y) else { continue };
            if d[i] == 0.0 {
                continue;
            }
            let mut v = d[i];
            for (dx, dy, w) in [(1, 0, 1.0), (0, 1, 1.0), (1, 1, 1.4), (-1, 1, 1.4)] {
                v = v.min(at(x + dx, y + dy).map_or(1.0, |j| d[j] + w));
            }
            d[i] = v;
        }
    }
    d
}

/// The mask logit under a normalised point.
fn logit_at(logits: &[f32], p: &Point) -> f32 {
    let gx = ((p.x * MASK_SIDE as f32) as usize).min(MASK_SIDE - 1);
    let gy = ((p.y * MASK_SIDE as f32) as usize).min(MASK_SIDE - 1);
    logits.get(gy * MASK_SIDE + gx).copied().unwrap_or(0.0)
}

/// How well a mask obeys the painted points, `-1..1`: the share of foreground points inside it
/// minus the share of background points inside it. Box corners are ignored.
pub fn agreement(logits: &[f32], points: &[Point]) -> f32 {
    let share = |label: Label| {
        let (mut inside, mut n) = (0u32, 0u32);
        for p in points.iter().filter(|p| p.label == label) {
            n += 1;
            inside += u32::from(logit_at(logits, p) > 0.0);
        }
        if n == 0 { 0.0 } else { inside as f32 / n as f32 }
    };
    share(Label::Foreground) - share(Label::Background)
}

/// Up to `max` points the mask gets wrong (foreground outside it, background inside it), spread
/// apart: SAM's own correction clicks for a second pass.
pub fn corrections(logits: &[f32], points: &[Point], max: usize) -> Vec<Point> {
    let mut out = Vec::new();
    for label in [Label::Foreground, Label::Background] {
        let wrong: Vec<[f32; 2]> =
            points.iter().filter(|p| p.label == label && ((logit_at(logits, p) > 0.0) != (label == Label::Foreground))).map(|p| [p.x, p.y]).collect();
        out.extend(spread(&wrong, max.div_ceil(2)).into_iter().map(|[x, y]| Point { x, y, label }));
    }
    out.truncate(max);
    out
}

/// The candidate to keep. First the one that obeys the painted `points` best ([`agreement`]);
/// among near-ties, with an earlier matte, the one that overlaps it most, so the object does
/// not jump between whole and part from frame to frame; then SAM's own score.
pub fn pick(cands: &[Candidate], previous_grid: Option<&[f32]>, points: &[Point]) -> Option<usize> {
    let prev = previous_grid.filter(|g| g.len() == MASK_SIDE * MASK_SIDE);
    cands
        .iter()
        .enumerate()
        .filter(|(_, c)| c.logits.len() == MASK_SIDE * MASK_SIDE)
        .map(|(i, c)| {
            let fit = agreement(&c.logits, points);
            let rank = match prev {
                Some(g) => fit + iou(&c.logits, g) + 0.05 * c.score,
                None => fit + 0.1 * c.score,
            };
            (i, rank)
        })
        .max_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(i, _)| i)
}

fn iou(logits: &[f32], grid: &[f32]) -> f32 {
    let (mut both, mut either) = (0u32, 0u32);
    for (&l, &g) in logits.iter().zip(grid) {
        let a = l > 0.0;
        let b = g >= 0.5;
        both += u32::from(a && b);
        either += u32::from(a || b);
    }
    if either == 0 { 0.0 } else { both as f32 / either as f32 }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_stroke_is_thinned_and_keeps_its_kind() {
        let long: Vec<[f32; 2]> = (0..=400).map(|i| [i as f32 / 400.0, 0.5]).collect();
        let pts = from_strokes(&[Stroke { foreground: true, pts: &long }, Stroke { foreground: false, pts: &[[0.1, 0.9]] }]);
        let fg = pts.iter().filter(|p| p.label == Label::Foreground).count();
        assert!(fg > 1 && fg <= MAX_SAMPLED);
        let sub = prompt_subset(&pts);
        assert!(sub.iter().filter(|p| p.label == Label::Foreground).count() <= MAX_PROMPTS);
        // the subset still reaches both ends of the stroke
        let xs: Vec<f32> = sub.iter().filter(|p| p.label == Label::Foreground).map(|p| p.x).collect();
        assert!(xs.iter().any(|&x| x < 0.1) && xs.iter().any(|&x| x > 0.9));
        assert_eq!(pts.iter().filter(|p| p.label == Label::Background).count(), 1);
    }

    #[test]
    fn carried_prompts_box_the_object_and_point_inside_it() {
        let n = MASK_SIDE;
        let grid: Vec<f32> = (0..n * n).map(|i| if (60..140).contains(&(i % n)) && (100..180).contains(&(i / n)) { 1.0 } else { 0.0 }).collect();
        let pts = from_previous(&grid);
        let tl = pts.iter().find(|p| p.label == Label::BoxTopLeft).unwrap();
        let br = pts.iter().find(|p| p.label == Label::BoxBottomRight).unwrap();
        let inner: Vec<_> = pts.iter().filter(|p| p.label == Label::Foreground).collect();
        assert!(!inner.is_empty());
        for p in inner {
            assert!(p.x > 60.0 / n as f32 && p.x < 140.0 / n as f32 && p.y > 100.0 / n as f32 && p.y < 180.0 / n as f32);
            assert!(p.x > tl.x && p.x < br.x && p.y > tl.y && p.y < br.y);
        }
        assert!(from_previous(&vec![0.0; n * n]).is_empty());
    }

    #[test]
    fn the_candidate_that_matches_the_last_frame_wins_over_a_higher_score() {
        let n = MASK_SIDE * MASK_SIDE;
        let half: Vec<f32> = (0..n).map(|i| if i < n / 2 { 1.0 } else { 0.0 }).collect();
        let whole = Candidate { logits: vec![4.0; n], score: 0.95 };
        let part = Candidate { logits: half.iter().map(|&a| if a > 0.5 { 4.0 } else { -4.0 }).collect(), score: 0.80 };
        let cands = [whole, part];
        assert_eq!(pick(&cands, None, &[]), Some(0));
        assert_eq!(pick(&cands, Some(&half), &[]), Some(1));
    }

    #[test]
    fn the_candidate_that_obeys_the_strokes_wins_over_a_higher_score() {
        let n = MASK_SIDE * MASK_SIDE;
        // a small part (top-left quarter) that SAM likes, and the whole object (top half)
        let part = Candidate { logits: (0..n).map(|i| if i % MASK_SIDE < MASK_SIDE / 2 && i < n / 4 { 4.0 } else { -4.0 }).collect(), score: 0.9 };
        let whole = Candidate { logits: (0..n).map(|i| if i < n / 2 { 4.0 } else { -4.0 }).collect(), score: 0.2 };
        let fg = |x, y| Point { x, y, label: Label::Foreground };
        let points = [fg(0.2, 0.1), fg(0.8, 0.1), fg(0.5, 0.4), Point { x: 0.5, y: 0.9, label: Label::Background }];
        assert_eq!(pick(&[part.clone(), whole.clone()], None, &points), Some(1));
        let fix = corrections(&part.logits, &points, 4);
        assert!(!fix.is_empty() && fix.iter().all(|p| p.label == Label::Foreground && p.x > 0.5 || p.y > 0.25));
        assert!(corrections(&whole.logits, &points, 4).is_empty());
    }
}
