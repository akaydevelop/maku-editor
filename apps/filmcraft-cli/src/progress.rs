//! Progress output of `export`, from the export job's own counters (`jobs.list`), not a timer.
//!
//! - Human (the default): at most one line a second on **stderr**,
//!   `export 42%  frame 1234/2950  0:12 elapsed  ~0:17 left`. Stdout carries only the result.
//! - `--progress json`: one compact JSON object per line on **stdout** (JSON Lines), nothing on
//!   stderr but warnings and the final summary line:
//!   `{"event":"progress","percent":42.0,"done":1234,"total":2950,"unit":"frames","elapsedSeconds":12.3,
//!   "etaSeconds":17.0,"status":"Exporting 2950 frames (H.264)"}`, at most one a second and one last
//!   one at 100 %; then, as the **last line**, the export's result object (the JSON `export` prints
//!   without this option) with `"event":"result"` added, or `{"event":"error","message":"..."}`
//!   when it failed (the exit status is 1 then). A reader takes lines whose `event` is
//!   `progress` as progress and the last line as the outcome.
//! - `--quiet` (or `--progress off`): no progress at all.

use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::Backend;
use crate::args::Args;

/// How often the job is looked at.
const POLL: Duration = Duration::from_millis(200);
/// At most one progress line in this long.
const EVERY: Duration = Duration::from_secs(1);

/// Where progress goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Off,
    Human,
    Json,
}

impl Mode {
    /// `--quiet`, `--progress human|json|off`; human unless one of them says otherwise.
    pub fn from_args(a: &Args) -> Result<Mode, String> {
        let asked = match a.opt("--progress") {
            None if a.flag("--progress") => return Err("--progress: expected human, json or off".into()),
            None => None,
            Some("human" | "text") => Some(Mode::Human),
            Some("json" | "jsonl") => Some(Mode::Json),
            Some("off" | "none" | "quiet") => Some(Mode::Off),
            Some(other) => return Err(format!("--progress: expected human, json or off, got `{other}`")),
        };
        match (a.flag("--quiet"), asked) {
            (true, Some(Mode::Json)) => Err("--quiet and --progress json contradict each other".into()),
            (true, _) => Ok(Mode::Off),
            (false, Some(m)) => Ok(m),
            (false, None) => Ok(Mode::Human),
        }
    }
}

/// One look at a running export.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Sample {
    /// 0 to 1.
    pub fraction: f64,
    pub done: u64,
    pub total: u64,
    /// Seconds left at the recent speed, when the job can tell.
    pub eta: Option<f64>,
    /// What the job says it is doing.
    pub status: String,
    /// Queued exports: (the one running, how many).
    pub items: Option<(usize, usize)>,
    /// Audio exports count chunks of sound, not pictures.
    pub audio: bool,
}

impl Sample {
    /// From a `jobs.list` entry.
    pub fn from_job(j: &Value) -> Sample {
        let status = j["status"].as_str().unwrap_or_default().to_string();
        Sample {
            fraction: j["progress"].as_f64().unwrap_or(0.0).clamp(0.0, 1.0),
            done: j["done"].as_u64().unwrap_or(0),
            total: j["total"].as_u64().unwrap_or(0),
            eta: j["etaSeconds"].as_f64(),
            audio: status.starts_with("Exporting audio"),
            status,
            items: None,
        }
    }
}

/// `0:12`, `1:02:03`.
pub fn clock(secs: f64) -> String {
    let s = if secs.is_finite() { secs.max(0.0).round() as u64 } else { 0 };
    if s >= 3600 { format!("{}:{:02}:{:02}", s / 3600, s % 3600 / 60, s % 60) } else { format!("{}:{:02}", s / 60, s % 60) }
}

/// The human line: `export 42%  frame 1234/2950  0:12 elapsed  ~0:17 left`.
pub fn human_line(s: &Sample, elapsed: f64) -> String {
    let mut line = format!("export {:.0}%", s.fraction * 100.0);
    if let Some((n, of)) = s.items {
        line.push_str(&format!("  item {n}/{of}"));
    } else if s.total > 0 {
        line.push_str(&format!("  {} {}/{}", if s.audio { "chunk" } else { "frame" }, s.done.min(s.total), s.total));
    }
    line.push_str(&format!("  {} elapsed", clock(elapsed)));
    match s.eta {
        Some(eta) if s.fraction < 1.0 => line.push_str(&format!("  ~{} left", clock(eta))),
        _ => {}
    }
    // a phase that is not the picture (loudness measuring, ...) is named
    if !s.status.is_empty() && !s.status.starts_with("Exporting") && !s.status.starts_with("Done") {
        line.push_str(&format!("  ({})", s.status));
    }
    line
}

/// The `--progress json` object of one sample.
pub fn json_line(s: &Sample, elapsed: f64) -> Value {
    let mut v = json!({
        "event": "progress",
        "percent": (s.fraction * 1000.0).round() / 10.0,
        "done": s.done,
        "total": s.total,
        "unit": if s.audio { "chunks" } else { "frames" },
        "elapsedSeconds": (elapsed * 10.0).round() / 10.0,
        "etaSeconds": s.eta.filter(|_| s.fraction < 1.0).map(|e| (e * 10.0).round() / 10.0),
        "status": s.status,
    });
    if let Some((n, of)) = s.items {
        v["item"] = json!(n);
        v["items"] = json!(of);
    }
    v
}

/// Prints samples at most once a second.
pub struct Reporter {
    mode: Mode,
    started: Instant,
    last: Option<Instant>,
    latest: Option<Sample>,
}

impl Reporter {
    pub fn new(mode: Mode) -> Self {
        Reporter { mode, started: Instant::now(), last: None, latest: None }
    }

    fn emit(&mut self, s: &Sample) {
        let elapsed = self.started.elapsed().as_secs_f64();
        match self.mode {
            Mode::Off => {}
            Mode::Human => crate::diag(format_args!("{}", human_line(s, elapsed))),
            Mode::Json => outln!("{}", json_line(s, elapsed)),
        }
        self.last = Some(Instant::now());
    }

    /// A new reading; printed when a second has passed since the last line and the job says it has
    /// work (a total).
    pub fn update(&mut self, s: Sample) {
        let due = self.last.is_none_or(|t| t.elapsed() >= EVERY) && s.total + u64::from(s.items.is_some()) > 0;
        // the first line waits a second too: a short export prints nothing but the final line
        let due = due && (self.last.is_some() || self.started.elapsed() >= EVERY);
        if due {
            self.emit(&s);
        }
        self.latest = Some(s);
    }

    /// The export is over: the last line, at 100 % (always for JSON; for the human lines only when
    /// they were being printed).
    pub fn finish(&mut self) {
        let Some(mut s) = self.latest.take() else { return };
        if self.mode == Mode::Json || (self.mode == Mode::Human && self.last.is_some()) {
            s.fraction = 1.0;
            s.done = s.total;
            s.eta = None;
            self.emit(&s);
        }
    }
}

/// `file.exportMedia` as a job, followed until it ends: the start result with the job's `result`
/// and `offlineMedia`, as the command gives them with `wait`.
pub async fn export(b: &mut Backend, mut params: Value, mode: Mode) -> Result<Value, String> {
    params["wait"] = json!(false);
    let mut start = b.exec("file.exportMedia", params).await?;
    let Some(job) = start.get("job").and_then(Value::as_u64) else { return Ok(start) };
    let mut rep = Reporter::new(mode);
    let finished = loop {
        let jobs = b.exec("jobs.list", json!({})).await?;
        let Some(j) = jobs.as_array().and_then(|a| a.iter().find(|j| j["id"].as_u64() == Some(job))).cloned() else { break None };
        if j["finished"].as_bool() == Some(true) {
            break Some(j);
        }
        rep.update(Sample::from_job(&j));
        tokio::time::sleep(POLL).await;
    };
    let Some(j) = finished else { return Err("the export job disappeared".into()) };
    if let Some(e) = j["result"].get("error").and_then(Value::as_str) {
        return Err(format!("export failed: {e}"));
    }
    rep.update(Sample::from_job(&j));
    rep.finish();
    if let Some(o) = start.as_object_mut() {
        o.insert("result".into(), j["result"].clone());
        if let Some(off) = j.get("offlineMedia") {
            o.insert("offlineMedia".into(), off.clone());
        }
    }
    Ok(start)
}

/// `export.queue.add` with `start`, followed until the exports it added have ended: its result with
/// the final queue in `items`.
pub async fn queue(b: &mut Backend, mut params: Value, mode: Mode) -> Result<Value, String> {
    params["start"] = json!(true);
    params["wait"] = json!(false);
    let mut added = b.exec("export.queue.add", params).await?;
    let ids: Vec<u64> = added["added"].as_array().into_iter().flatten().filter_map(Value::as_u64).collect();
    let mut rep = Reporter::new(mode);
    loop {
        // listing the queue also moves it on
        let list = b.exec("export.queue.list", json!({})).await?;
        let items: Vec<&Value> = list["items"].as_array().into_iter().flatten().filter(|i| i["id"].as_u64().is_some_and(|id| ids.contains(&id))).collect();
        let status = |i: &Value| i["status"].as_str().unwrap_or_default().to_string();
        let encoding = items.iter().position(|i| status(i) == "encoding");
        let waiting = items.iter().any(|i| status(i) == "ready");
        let ended = items.iter().filter(|i| !matches!(status(i).as_str(), "ready" | "encoding")).count();
        if encoding.is_none() && (!waiting || list["running"].as_bool() != Some(true)) {
            if let Some(o) = added.as_object_mut() {
                o.insert("items".into(), list["items"].clone());
            }
            rep.update(Sample { fraction: 1.0, items: Some((items.len(), items.len())), ..Default::default() });
            rep.finish();
            return Ok(added);
        }
        let fraction = if items.is_empty() { 0.0 } else { items.iter().map(|i| i["progress"].as_f64().unwrap_or(0.0)).sum::<f64>() / items.len() as f64 };
        let current = encoding.and_then(|n| items.get(n));
        rep.update(Sample {
            fraction: fraction.clamp(0.0, 1.0),
            eta: current.and_then(|i| i["etaSeconds"].as_f64()),
            status: current.and_then(|i| i["statusText"].as_str()).unwrap_or_default().to_string(),
            items: Some(((ended + 1).min(items.len()), items.len())),
            ..Default::default()
        });
        tokio::time::sleep(POLL).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Sample {
        Sample { fraction: 0.42, done: 1234, total: 2950, eta: Some(17.0), status: "Exporting 2950 frames (H.264)".into(), ..Default::default() }
    }

    #[test]
    fn the_human_line_shows_percent_frames_and_times() {
        assert_eq!(human_line(&sample(), 12.0), "export 42%  frame 1234/2950  0:12 elapsed  ~0:17 left");
        // no estimate yet: no `left`; the hour is shown when there is one
        let s = Sample { eta: None, ..sample() };
        assert_eq!(human_line(&s, 3725.0), "export 42%  frame 1234/2950  1:02:05 elapsed");
        let audio = Sample { audio: true, ..sample() };
        assert!(human_line(&audio, 1.0).contains("chunk 1234/2950"));
        let loud = Sample { status: "Measuring loudness".into(), ..sample() };
        assert!(human_line(&loud, 1.0).ends_with("(Measuring loudness)"));
    }

    #[test]
    fn json_progress_lines_are_single_line_objects_with_an_event() {
        let line = json_line(&sample(), 12.34).to_string();
        assert!(!line.contains('\n'));
        let v: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(
            (v["event"].as_str(), v["percent"].as_f64(), v["done"].as_u64(), v["total"].as_u64()),
            (Some("progress"), Some(42.0), Some(1234), Some(2950))
        );
        assert_eq!(v["etaSeconds"].as_f64(), Some(17.0));
        // done: no time left
        let done = json_line(&Sample { fraction: 1.0, ..sample() }, 1.0);
        assert!(done["etaSeconds"].is_null());
    }

    #[test]
    fn quiet_and_progress_options_pick_the_mode() {
        let mode = |s: &str| Mode::from_args(&Args::parse(s.split_whitespace().map(str::to_string)));
        assert_eq!(mode("export a.mp4").unwrap(), Mode::Human);
        assert_eq!(mode("export a.mp4 --quiet").unwrap(), Mode::Off);
        assert_eq!(mode("export a.mp4 --progress json").unwrap(), Mode::Json);
        assert_eq!(mode("export a.mp4 --progress=off").unwrap(), Mode::Off);
        assert!(mode("export a.mp4 --progress json --quiet").is_err());
        assert!(mode("export a.mp4 --progress fancy").is_err());
    }

    #[test]
    fn a_short_export_prints_no_progress_until_it_ends() {
        let mut r = Reporter::new(Mode::Human);
        r.update(sample());
        assert!(r.last.is_none(), "nothing within the first second");
        r.finish();
        assert!(r.last.is_none(), "and no closing line for lines never started");
    }
}
