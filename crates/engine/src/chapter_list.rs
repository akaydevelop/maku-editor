//! `markers.exportChapters`: the sequence's chapter markers as the plain `0:00 Title` lines that
//! video sites read from a description.
//!
//! Which markers count: with no `markerKind`, the markers of kind Chapter; if the sequence has
//! none, every marker that has a name. An explicit `markerKind` (`chapter`, `comment`,
//! `segmentation`, `webLink`, `flashCue`) takes exactly that kind, and `any` takes every marker;
//! only named markers ever become a line. Times count from the start of the sequence.

use filmcraft_project::{Marker, MarkerKind};
use filmcraft_time::{TICKS_PER_SECOND, Tick};
use serde_json::{Value, json};

use crate::commands::{CommandSpec, NamedKeys, bad, has_seq, str_p};
use crate::{EngineError, Result, Session};

const ID: &str = "markers.exportChapters";
const MAX_BYTES: usize = 1024 * 1024;

/// `M:SS` below one hour, `H:MM:SS` from one hour on; fractions of a second are dropped.
pub fn format_chapter_time(t: Tick) -> String {
    let total = t.0.max(0) / TICKS_PER_SECOND;
    let (h, m, s) = (total / 3600, total / 60 % 60, total % 60);
    if h > 0 { format!("{h}:{m:02}:{s:02}") } else { format!("{}:{s:02}", total / 60) }
}

fn kind_filter(name: Option<&str>) -> Result<Option<Option<MarkerKind>>> {
    // None: default rule; Some(None): any marker; Some(Some(k)): exactly k
    Ok(match name.map(|n| n.to_ascii_lowercase().replace(['-', '_', ' '], "")) {
        None => None,
        Some(n) => Some(match n.as_str() {
            "any" | "all" => None,
            "chapter" => Some(MarkerKind::Chapter),
            "comment" => Some(MarkerKind::Comment),
            "segmentation" => Some(MarkerKind::Segmentation),
            "weblink" => Some(MarkerKind::WebLink),
            "flashcue" => Some(MarkerKind::FlashCue),
            _ => return Err(bad(ID, "`markerKind` is chapter, comment, segmentation, webLink, flashCue or any")),
        }),
    })
}

fn clean(name: &str) -> String {
    name.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The chapter lines and the warnings for `markers`.
pub fn chapters(markers: &[Marker], kind: Option<Option<MarkerKind>>, start_title: Option<&str>) -> (Vec<(Tick, String)>, Vec<String>, &'static str) {
    let mut warnings = Vec::new();
    let named = |m: &&Marker| !clean(&m.name).is_empty();
    let (picked, rule): (Vec<&Marker>, &str) = match kind {
        Some(Some(k)) => (markers.iter().filter(|m| m.kind == k).collect(), "markerKind"),
        Some(None) => (markers.iter().collect(), "any"),
        None if markers.iter().any(|m| m.kind == MarkerKind::Chapter) => (markers.iter().filter(|m| m.kind == MarkerKind::Chapter).collect(), "chapter"),
        None => (markers.iter().collect(), "named"),
    };
    let unnamed = picked.iter().filter(|m| !named(m)).count();
    if unnamed > 0 {
        warnings.push(format!("{unnamed} marker(s) without a name were left out"));
    }
    let mut lines: Vec<(Tick, String)> = picked.into_iter().filter(named).map(|m| (m.start, clean(&m.name))).collect();
    lines.sort_by_key(|l| l.0);
    if let Some(title) = start_title.map(clean).filter(|t| !t.is_empty())
        && lines.first().is_none_or(|l| l.0.0 / TICKS_PER_SECOND != 0)
    {
        lines.insert(0, (Tick::ZERO, title));
    }
    match lines.first() {
        None => warnings.push("no chapter markers: add markers with a name (kind Chapter) first".into()),
        Some(first) if first.0.0 / TICKS_PER_SECOND != 0 => {
            warnings.push(format!(
                "the first chapter is at {}, not 0:00; sites that read chapters from a description need one at 0:00 (pass `startTitle` to add it)",
                format_chapter_time(first.0)
            ));
        }
        Some(_) => {}
    }
    let times: Vec<i64> = lines.iter().map(|l| l.0.0 / TICKS_PER_SECOND).collect();
    if times.windows(2).any(|w| w[0] == w[1]) {
        warnings.push("two chapters fall in the same second".into());
    }
    (lines, warnings, rule)
}

fn run(s: &mut Session, p: &Value) -> Result<Value> {
    let kind = kind_filter(str_p(p, "markerKind"))?;
    let seq_id = crate::export_tools::sequence_param(s, p, ID)?;
    let seq = s.project.sequence(seq_id).ok_or(EngineError::NoSequence)?;
    let (lines, warnings, rule) = chapters(&seq.markers, kind, str_p(p, "startTitle"));
    let text: String = lines.iter().map(|(t, title)| format!("{} {title}\n", format_chapter_time(*t))).collect();
    if text.len() > MAX_BYTES {
        return Err(bad(ID, "the chapter list is over 1 MiB"));
    }
    let mut out = json!({
        "text": text,
        "chapters": lines.iter().map(|(t, title)| json!({"time": format_chapter_time(*t), "ticks": t.0, "title": title})).collect::<Vec<_>>(),
        "count": lines.len(),
        "rule": rule,
        "warnings": warnings,
    });
    if let Some(path) = p.get("path").filter(|v| !v.is_null()) {
        let path = path.as_str().filter(|v| !v.trim().is_empty() && !v.contains('\0')).ok_or_else(|| bad(ID, "`path` must be a non-empty file name"))?;
        s.services.write_file(path, text.as_bytes()).map_err(|e| EngineError::Other(format!("{path}: {e}")))?;
        out["path"] = json!(path);
    }
    Ok(out)
}

pub(crate) fn commands() -> Vec<CommandSpec> {
    vec![CommandSpec {
        id: ID,
        label: "Export Chapter List…",
        menu: &["Markers"],
        shortcut: None,
        params: r#"{"sequence":id? (default: the active one),"path":str? (write the text to this .txt file),"markerKind":"chapter"|"comment"|"segmentation"|"webLink"|"flashCue"|"any"? (default: Chapter markers, else every named marker),"startTitle":str? (adds a 0:00 line with this title when the first chapter is later)} -> {"text":"0:00 Intro\n1:02:03 Title\n","chapters":[{"time","ticks","title"}],"count","rule","warnings":[str]}"#,
        enabled: has_seq,
        run,
        journal: false,
        named: NamedKeys::NONE,
    }]
}

#[cfg(test)]
mod tests {
    use super::*;
    use filmcraft_project::{Label, MarkerId};

    fn marker(id: u64, seconds: f64, name: &str, kind: MarkerKind) -> Marker {
        Marker {
            url: String::new(),
            author: String::new(),
            custom_color: None,
            id: MarkerId(id),
            start: Tick((seconds * TICKS_PER_SECOND as f64) as i64),
            duration: Tick::ZERO,
            name: name.into(),
            comment: String::new(),
            kind,
            color: Label::Green,
        }
    }

    #[test]
    fn hours_appear_only_from_the_one_hour_mark() {
        let at = |s: i64| format_chapter_time(Tick(s * TICKS_PER_SECOND));
        assert_eq!(at(0), "0:00");
        assert_eq!(at(62), "1:02");
        assert_eq!(at(3599), "59:59");
        assert_eq!(at(3600), "1:00:00");
        assert_eq!(at(3723), "1:02:03");
        assert_eq!(format_chapter_time(Tick(TICKS_PER_SECOND - 1)), "0:00", "fractions are dropped, never rounded up");
    }

    #[test]
    fn chapters_are_sorted_and_the_missing_zero_is_reported_not_invented() {
        let ms = [marker(1, 3723.0, "Last", MarkerKind::Chapter), marker(2, 30.0, "First", MarkerKind::Chapter), marker(3, 5.0, "A note", MarkerKind::Comment)];
        let (lines, warnings, rule) = chapters(&ms, None, None);
        assert_eq!(lines.iter().map(|l| l.1.as_str()).collect::<Vec<_>>(), ["First", "Last"], "chapter markers win over other kinds");
        assert_eq!(rule, "chapter");
        assert!(warnings.iter().any(|w| w.contains("0:00") && w.contains("0:30")), "{warnings:?}");
        let (with, warnings, _) = chapters(&ms, None, Some("Intro"));
        assert_eq!(with[0], (Tick::ZERO, "Intro".to_string()));
        assert!(warnings.is_empty(), "{warnings:?}");
        let (zero, warnings, _) = chapters(&[marker(1, 0.4, "Start", MarkerKind::Chapter)], None, Some("Ignored"));
        assert_eq!(zero.len(), 1, "an existing 0:00 chapter is not duplicated");
        assert!(warnings.is_empty());
    }

    #[test]
    fn without_chapter_markers_named_markers_are_used_and_unnamed_are_reported() {
        let ms = [marker(1, 10.0, "  Two\nlines ", MarkerKind::Comment), marker(2, 0.0, "", MarkerKind::Comment), marker(3, 0.0, "Open", MarkerKind::Comment)];
        let (lines, warnings, rule) = chapters(&ms, None, None);
        assert_eq!(rule, "named");
        assert_eq!(lines.iter().map(|l| l.1.as_str()).collect::<Vec<_>>(), ["Open", "Two lines"]);
        assert!(warnings.iter().any(|w| w.contains("without a name")));
        let (strict, warnings, _) = chapters(&ms, Some(Some(MarkerKind::Chapter)), None);
        assert!(strict.is_empty() && !warnings.is_empty());
    }

    #[test]
    fn the_command_returns_the_text_and_writes_the_file() {
        let mut s = Session::default();
        s.execute("file.newSequence", json!({"name": "Chapters", "fps": 24})).unwrap();
        for (t, name) in [(20.0, "Second"), (0.0, "Intro")] {
            s.execute("markers.add", json!({"time": (t * TICKS_PER_SECOND as f64) as i64, "name": name})).unwrap();
        }
        let r = s.execute(ID, json!({"markerKind": "any"})).unwrap();
        assert_eq!(r["text"], "0:00 Intro\n0:20 Second\n");
        assert_eq!(r["warnings"].as_array().unwrap().len(), 0);
        let path = std::env::temp_dir().join(format!("chapters-{}.txt", std::process::id()));
        s.execute(ID, json!({"markerKind": "any", "path": path.to_string_lossy()})).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "0:00 Intro\n0:20 Second\n");
        let _ = std::fs::remove_file(&path);
        assert!(s.execute(ID, json!({"markerKind": "bogus"})).is_err());
    }
}
