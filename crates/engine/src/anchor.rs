//! Align Anchor Point: move the Motion anchor point of video clips to a corner, an edge midpoint or
//! the centre of a reference box (the clip's own picture, the box around every clip it acts on, or
//! the sequence frame), and by default move Position with it so the picture stays where it is.
//!
//! `motion.alignAnchor` writes every clip in one undo step. Values are written at the playhead
//! (pinned to each clip), so animated Anchor Point / Position get a keyframe there, as a drag of
//! the anchor point in the Program monitor does.

use filmcraft_geom::{Affine, Vec2};
use filmcraft_project::{ClipId, ParamValue};
use filmcraft_time::Tick;
use serde_json::{Value, json};

use crate::commands::{CommandSpec, NamedKeys, bad, bool_p, clips_p, has_seq, str_p};
use crate::{Result, Session};

const ID: &str = "motion.alignAnchor";

/// What the anchor point is aligned to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reference {
    /// Each clip's own picture (its box before Motion, so a rotated clip keeps its own corners).
    Clip,
    /// The upright box around every clip the command acts on, in the sequence frame.
    Selection,
    /// The sequence frame.
    Frame,
}

impl Reference {
    fn parse(s: &str) -> Option<Self> {
        match s.to_ascii_lowercase().as_str() {
            "clip" => Some(Self::Clip),
            "selection" | "clips" => Some(Self::Selection),
            "frame" | "sequence" => Some(Self::Frame),
            _ => None,
        }
    }
}

/// The 3 × 3 point `name` as fractions of a box: `topLeft`, `top`, `topRight`, `left`, `center`,
/// `right`, `bottomLeft`, `bottom`, `bottomRight`.
pub fn grid_point(name: &str) -> Option<(f64, f64)> {
    let n = name.to_ascii_lowercase().replace(['-', '_', ' '], "");
    Some(match n.as_str() {
        "topleft" => (0.0, 0.0),
        "top" | "topcenter" => (0.5, 0.0),
        "topright" => (1.0, 0.0),
        "left" | "centerleft" => (0.0, 0.5),
        "center" | "centre" | "middle" => (0.5, 0.5),
        "right" | "centerright" => (1.0, 0.5),
        "bottomleft" => (0.0, 1.0),
        "bottom" | "bottomcenter" => (0.5, 1.0),
        "bottomright" => (1.0, 1.0),
        _ => return None,
    })
}

/// One clip's Motion at the playhead, as the render places it.
struct Placed {
    clip: ClipId,
    /// Media time the values are written at.
    mt: Tick,
    /// Clip pixels → sequence frame pixels.
    m: Affine,
    size: Vec2,
    anchor: Vec2,
    position: Vec2,
}

fn placed(s: &Session, clips: &[ClipId]) -> Vec<Placed> {
    let Some(seq) = s.active_sequence() else { return Vec::new() };
    let ph = s.playhead();
    let frame = (seq.settings.width, seq.settings.height);
    clips
        .iter()
        .filter_map(|&c| {
            let (track, it) = seq.find_item(c)?;
            // video clips only: audio clips have no picture to anchor
            if !seq.video_tracks.iter().any(|t| t.id == track) {
                return None;
            }
            it.effect("motion")?;
            let mt = it.effect_time_at(ph.clamp(it.start, (it.end() - Tick(1)).max(it.start)));
            let size = filmcraft_render::source_size(&s.project, it.item).unwrap_or(frame);
            let m = filmcraft_render::motion_matrix(seq, it, size, filmcraft_render::source_par(&s.project, it.item), mt);
            m.inverse()?;
            let size = Vec2::new(f64::from(size.0), f64::from(size.1));
            let a = it.effect("motion").map(|e| e.vec2_at("anchor", mt)).unwrap_or_default();
            let anchor = if a.x.is_nan() || a.y.is_nan() { Vec2::new(size.x / 2.0, size.y / 2.0) } else { a };
            // where the anchor point lands is Position, auto or not
            let position = m.apply(anchor);
            Some(Placed { clip: c, mt, m, size, anchor, position })
        })
        .collect()
}

fn corners(p: &Placed) -> [Vec2; 4] {
    [Vec2::new(0.0, 0.0), Vec2::new(p.size.x, 0.0), Vec2::new(p.size.x, p.size.y), Vec2::new(0.0, p.size.y)].map(|v| p.m.apply(v))
}

fn finite(v: Vec2) -> bool {
    v.x.is_finite() && v.y.is_finite()
}

fn run(s: &mut Session, p: &Value) -> Result<Value> {
    let to = str_p(p, "to").unwrap_or("center");
    let (fx, fy) = grid_point(to).ok_or_else(|| bad(ID, format!("unknown point `{to}`")))?;
    let reference = match str_p(p, "relativeTo") {
        Some(r) => Reference::parse(r).ok_or_else(|| bad(ID, format!("`relativeTo` must be clip, selection or frame, got `{r}`")))?,
        None => Reference::Clip,
    };
    let keep = bool_p(p, "keepPosition").unwrap_or(true);
    let clips = placed(s, &clips_p(s, p));
    if clips.is_empty() {
        return Err(bad(ID, "no video clip with Motion is selected"));
    }
    let seq = s.active_sequence().ok_or_else(|| bad(ID, "no sequence"))?;
    let (w, h) = (f64::from(seq.settings.width), f64::from(seq.settings.height));
    let target = match reference {
        Reference::Clip => None,
        Reference::Frame => Some(Vec2::new(w * fx, h * fy)),
        Reference::Selection => {
            let pts: Vec<Vec2> = clips.iter().flat_map(corners).filter(|v| finite(*v)).collect();
            let (x0, y0) = pts.iter().fold((f64::INFINITY, f64::INFINITY), |(x, y), v| (x.min(v.x), y.min(v.y)));
            let (x1, y1) = pts.iter().fold((f64::NEG_INFINITY, f64::NEG_INFINITY), |(x, y), v| (x.max(v.x), y.max(v.y)));
            Some(Vec2::new(x0 + (x1 - x0) * fx, y0 + (y1 - y0) * fy))
        }
    };
    // (clip, media time, new anchor, new position)
    let mut writes: Vec<(ClipId, Tick, Vec2, Vec2)> = Vec::new();
    for c in &clips {
        let anchor = match target {
            None => Vec2::new(c.size.x * fx, c.size.y * fy),
            Some(t) => c.m.inverse().map_or(c.anchor, |inv| inv.apply(t)),
        };
        // the anchor point lands where it already is in the picture, so the picture does not move;
        // without `keepPosition` the picture moves so the new anchor point lands on Position
        let position = if keep { c.m.apply(anchor) } else { c.position };
        if finite(anchor) && finite(position) {
            let clamp = |v: Vec2| Vec2::new(v.x.clamp(-100_000.0, 100_000.0), v.y.clamp(-100_000.0, 100_000.0));
            writes.push((c.clip, c.mt, clamp(anchor), clamp(position)));
        }
    }
    let out: Vec<Value> = writes.iter().map(|(c, _, a, pos)| json!({"clip": c.0, "anchor": [a.x, a.y], "position": [pos.x, pos.y]})).collect();
    s.edit_sequence("Align Anchor Point", |q, _, _| {
        for (c, mt, anchor, position) in &writes {
            let Some((_, it)) = q.find_item_mut(*c) else { continue };
            let Some(e) = it.effect_mut("motion") else { continue };
            e.enabled = true;
            for (pid, v) in [("anchor", *anchor), ("position", *position)] {
                if !e.params.contains_key(pid)
                    && let Some(d) = e.def().and_then(|d| d.param(pid))
                {
                    e.params.insert(pid.to_string(), filmcraft_project::Param::new(d.default.clone()));
                }
                if let Some(prm) = e.param_mut(pid) {
                    prm.set_at(*mt, ParamValue::Vec2(v));
                }
            }
        }
        Ok(())
    })?;
    Ok(json!({"clips": out}))
}

pub(crate) fn commands() -> Vec<CommandSpec> {
    vec![CommandSpec {
        id: ID,
        label: "Align Anchor Point",
        menu: &[],
        shortcut: None,
        params: r#"{"to":"topLeft"|"top"|"topRight"|"left"|"center"|"right"|"bottomLeft"|"bottom"|"bottomRight","relativeTo":"clip"|"selection"|"frame"? (default clip),"keepPosition":bool? (default true: Position moves with the anchor point so the picture stays put),"clips":[id]? (default: the selection)}"#,
        enabled: has_seq,
        run,
        journal: true,
        named: NamedKeys::NONE,
    }]
}
