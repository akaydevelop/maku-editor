//! Mod: Dialogue Leveler (`audio.levelDialogue`), FilmCraft's own take on a dialogue levelling
//! panel: it rides each selected audio clip's Volume so speech sits near a target level.
//!
//! Each clip's own signal (clip gain and clip effects, without Volume; as Loudness Auto-Match
//! measures it) is read as a 10 ms level envelope. A sliding window of `windowS` gives the level
//! the ear follows; where it is above the gate the gain is `target − level`, limited to
//! ±`maxGainDb` and so that the loudest moment in the window stays under `peakDb`. Below the gate
//! (pauses, room tone) the gain holds, so silence is not pumped up. The gain then rises at most
//! `riseDbPerS` and falls at most `fallDbPerS`, looks `lookAheadS` ahead so a loud word is turned
//! down before it starts, and is written as few Volume keyframes as keep it within `toleranceDb`.
//! All clips change in one undo step; any earlier Volume keyframes on them are replaced.

use serde_json::{Value, json};

use filmcraft_project::{ClipId, ParamValue, TrackItem};
use filmcraft_time::Tick;

use crate::commands::{CommandSpec, bad, f64_p, has_seq};
use crate::essential_sound::{mt_of, targets, trigger_envelope};
use crate::{EngineError, Result, Session};

/// Analysis hop of the level envelope (seconds), as the ducking detector.
const HOP_S: f64 = 0.01;
/// The Volume effect's highest level (dB).
const MAX_VOLUME_DB: f64 = 15.0;

/// The leveller's settings (defaults suit spoken dialogue).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LevelSettings {
    pub target_db: f64,
    pub peak_db: f64,
    pub gate_db: f64,
    pub window_s: f64,
    pub max_gain_db: f64,
    pub rise_db_per_s: f64,
    pub fall_db_per_s: f64,
    pub look_ahead_s: f64,
    pub tolerance_db: f64,
}

impl Default for LevelSettings {
    fn default() -> Self {
        Self {
            target_db: -18.0,
            peak_db: -1.0,
            gate_db: -42.0,
            window_s: 2.0,
            max_gain_db: 15.0,
            rise_db_per_s: 4.0,
            fall_db_per_s: 20.0,
            look_ahead_s: 0.2,
            tolerance_db: 0.5,
        }
    }
}

impl LevelSettings {
    fn from_params(p: &Value) -> Self {
        let d = Self::default();
        let g = |k: &str, v: f64, lo: f64, hi: f64| f64_p(p, k).filter(|x| x.is_finite()).unwrap_or(v).clamp(lo, hi);
        Self {
            target_db: g("targetDb", d.target_db, -60.0, 0.0),
            peak_db: g("peakDb", d.peak_db, -30.0, 0.0),
            gate_db: g("gateDb", d.gate_db, -90.0, -10.0),
            window_s: g("windowS", d.window_s, 0.1, 10.0),
            max_gain_db: g("maxGainDb", d.max_gain_db, 0.0, 40.0),
            rise_db_per_s: g("riseDbPerS", d.rise_db_per_s, 0.1, 200.0),
            fall_db_per_s: g("fallDbPerS", d.fall_db_per_s, 0.1, 200.0),
            look_ahead_s: g("lookAheadS", d.look_ahead_s, 0.0, 2.0),
            tolerance_db: g("toleranceDb", d.tolerance_db, 0.05, 6.0),
        }
    }
}

/// The gain (dB) for each hop of a level envelope (`env`, dBFS per `hop_s`).
pub fn gain_curve(env: &[f32], hop_s: f64, s: &LevelSettings) -> Vec<f64> {
    let n = env.len();
    if n == 0 {
        return Vec::new();
    }
    let half = ((s.window_s / hop_s / 2.0).round() as usize).max(1);
    let power: Vec<f64> = env.iter().map(|d| 10f64.powf(f64::from(*d) / 10.0)).collect();
    let mut prefix = vec![0.0; n + 1];
    for (i, p) in power.iter().enumerate() {
        prefix[i + 1] = prefix[i] + p;
    }
    let ahead = (s.look_ahead_s / hop_s).round() as usize;
    // the gain each hop wants, from the window around a point `ahead` hops later
    let mut want = vec![f64::NAN; n];
    for (k, w) in want.iter_mut().enumerate() {
        let c = (k + ahead).min(n - 1);
        let (lo, hi) = (c.saturating_sub(half), (c + half + 1).min(n));
        let level = 10.0 * ((prefix[hi] - prefix[lo]) / (hi - lo) as f64).max(1e-12).log10();
        // a pause holds the gain even while the window still hears the speech around it
        if level < s.gate_db || f64::from(env[c]) < s.gate_db {
            continue;
        }
        // the loudest 10 ms in the window, plus a margin for the peaks a 10 ms average hides
        let loudest = env[lo..hi].iter().copied().fold(f32::NEG_INFINITY, f32::max) as f64 + 3.0;
        *w = (s.target_db - level).clamp(-s.max_gain_db, s.max_gain_db).min(s.peak_db - loudest);
    }
    // gated stretches hold the gain around them (the first voiced gain before any speech)
    let first = want.iter().copied().find(|g| g.is_finite()).unwrap_or(0.0);
    let mut held = first;
    for w in &mut want {
        if w.is_finite() {
            held = *w;
        } else {
            *w = held;
        }
    }
    // slew limits: rise slowly, fall quickly
    let (up, down) = (s.rise_db_per_s * hop_s, s.fall_db_per_s * hop_s);
    let mut out = Vec::with_capacity(n);
    let mut g = want[0];
    for w in want {
        g = if w > g { (g + up).min(w) } else { (g - down).max(w) };
        out.push(g);
    }
    out
}

/// The fewest (seconds, dB) points whose straight lines stay within `tol` of `curve`.
pub fn thin(curve: &[f64], hop_s: f64, tol: f64) -> Vec<(f64, f64)> {
    let n = curve.len();
    if n == 0 {
        return Vec::new();
    }
    let mut pts = vec![0usize];
    let mut a = 0;
    let mut b = 1;
    while b < n {
        // extend the line from `a` while every point between stays within tolerance
        let fits = |e: usize| (a + 1..e).all(|i| (curve[a] + (curve[e] - curve[a]) * (i - a) as f64 / (e - a) as f64 - curve[i]).abs() <= tol);
        if b + 1 < n && fits(b + 1) {
            b += 1;
            continue;
        }
        pts.push(b);
        a = b;
        b += 1;
    }
    if *pts.last().unwrap_or(&0) != n - 1 {
        pts.push(n - 1);
    }
    pts.dedup();
    pts.into_iter().map(|i| (i as f64 * hop_s, curve[i])).collect()
}

fn level_dialogue(s: &mut Session, p: &Value) -> Result<Value> {
    let cmd = "audio.levelDialogue";
    let set = LevelSettings::from_params(p);
    let clips = targets(s, p);
    let seq = s.active_sequence().ok_or(EngineError::NoSequence)?;
    let sr = seq.settings.sample_rate.max(1);
    let provider = s.media.provider(s.project.clone(), s.services.clone());
    let mut plans: Vec<(ClipId, Vec<(Tick, f64)>)> = Vec::new();
    let mut report = Vec::new();
    let items: Vec<&TrackItem> = seq.audio_tracks.iter().flat_map(|t| t.items.iter()).filter(|i| clips.contains(&i.id)).collect();
    for it in items {
        let (a0, a1) = (it.start.to_units_floor(i64::from(sr)), it.end().to_units_floor(i64::from(sr)));
        let env = trigger_envelope(&[it], a0, a1, sr, &provider);
        if env.iter().all(|d| f64::from(*d) < set.gate_db) {
            report.push(json!({"clip": it.id.0, "skipped": "silent"}));
            continue;
        }
        let curve = gain_curve(&env, HOP_S, &set);
        let limited = curve.iter().any(|g| *g > MAX_VOLUME_DB);
        let pts = thin(&curve, HOP_S, set.tolerance_db);
        let start = a0 as f64 / f64::from(sr);
        let ticks: Vec<(Tick, f64)> = pts.iter().map(|(t, g)| (Tick::from_seconds_f64(start + t).clamp(it.start, it.end()), g.min(MAX_VOLUME_DB))).collect();
        let (lo, hi) = curve.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), g| (lo.min(*g), hi.max(*g)));
        report.push(json!({
            "clip": it.id.0,
            "keyframes": ticks.len(),
            "minGainDb": lo,
            "maxGainDb": hi,
            "limitedAtVolumeMax": limited,
        }));
        plans.push((it.id, ticks));
    }
    if plans.is_empty() {
        return Err(bad(cmd, "select audio clips with audible sound"));
    }
    let seq_id = s.state.active_sequence.ok_or(EngineError::NoSequence)?;
    s.edit("Level Dialogue", |pr, _| {
        let seq = pr.sequence_mut(seq_id).ok_or(EngineError::NoSequence)?;
        for (c, ticks) in &plans {
            let Some((_, it)) = seq.find_item_mut(*c) else { continue };
            let at: Vec<(Tick, f64)> = ticks.iter().map(|(t, v)| (mt_of(it, *t), *v)).collect();
            let Some(par) = it.effect_mut("volume").and_then(|e| e.param_mut("level")) else { continue };
            par.keyframes.clear();
            if let Some((_, v)) = at.first() {
                par.value = ParamValue::Float(*v);
            }
            for (mt, v) in at {
                par.put_keyframe(mt, ParamValue::Float(v));
            }
        }
        Ok(())
    })?;
    Ok(json!({"clips": report}))
}

pub fn commands() -> Vec<CommandSpec> {
    vec![CommandSpec {
        id: "audio.levelDialogue",
        label: "Level Dialogue",
        menu: &[],
        shortcut: None,
        params: r#"{"clips":[id]?,"targetDb":num?,"peakDb":num?,"gateDb":num?,"windowS":num?,"maxGainDb":num?,"riseDbPerS":num?,"fallDbPerS":num?,"lookAheadS":num?,"toleranceDb":num?}"#,
        enabled: has_seq,
        run: level_dialogue,
        journal: true,
        named: crate::commands::NamedKeys::NONE,
    }]
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A quiet passage, a loud one and a pause: the leveller lifts the quiet part, lowers the loud
    /// one, holds through the pause, and never moves faster than its slew limits.
    #[test]
    fn rides_quiet_and_loud_speech_towards_the_target_and_holds_through_pauses() {
        let s = LevelSettings::default();
        let mut env = vec![-30.0f32; 500]; // 5 s quiet speech
        env.extend(vec![-8.0f32; 500]); // 5 s loud speech
        env.extend(vec![-80.0f32; 300]); // 3 s silence
        let g = gain_curve(&env, HOP_S, &s);
        assert!(g[400] > 3.0, "quiet speech was not lifted: {}", g[400]);
        assert!(g[900] < -3.0, "loud speech was not lowered: {}", g[900]);
        assert!((g[1250] - g[1050]).abs() < 0.5, "the gain moved during the pause");
        for w in g.windows(2) {
            let d = (w[1] - w[0]) / HOP_S;
            assert!(d <= s.rise_db_per_s + 1e-6 && d >= -s.fall_db_per_s - 1e-6, "slew {d}");
        }
        // the peak limit wins over the target
        let hot = gain_curve(&vec![-6.0f32; 300], HOP_S, &LevelSettings { target_db: -2.0, ..s });
        assert!(hot.iter().all(|g| -6.0 + 3.0 + g <= s.peak_db + 1e-6));
    }

    #[test]
    fn thinning_keeps_the_curve_within_tolerance_with_fewer_points() {
        let curve: Vec<f64> = (0..1000).map(|i| (i as f64 / 100.0).sin() * 6.0).collect();
        let pts = thin(&curve, HOP_S, 0.5);
        assert!(pts.len() < curve.len() / 5, "{} points", pts.len());
        for (i, v) in curve.iter().enumerate() {
            let t = i as f64 * HOP_S;
            let k = pts.windows(2).find(|w| w[0].0 <= t + 1e-9 && t <= w[1].0 + 1e-9).unwrap();
            let y = k[0].1 + (k[1].1 - k[0].1) * (t - k[0].0) / (k[1].0 - k[0].0).max(1e-12);
            assert!((y - v).abs() <= 0.5 + 1e-9, "off by {} at {t}", (y - v).abs());
        }
    }
}
