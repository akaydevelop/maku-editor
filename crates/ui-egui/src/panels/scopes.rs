//! Video Scopes: Vectorscope YUV / HLS, Histogram, Parade (RGB / YUV / RGB-White) and Waveform
//! (RGB / Luma / YC / YC no Chroma) of the Program frame, in a grid when several are shown.
//!
//! The count grids from the decimated frame are prepared in `maku-ui-color`; this module has them
//! counted on the scope worker (`crate::scope_worker`, never in the UI pass, so open scopes do not
//! stall playback) and hands the counts to the framework's `VideoScopes`, which draws the cells,
//! graticules and targets. The panel chrome is the footer (colour space, wrench, Clamp Signal,
//! 8 Bit / Float / HDR) and the settings menu (wrench or right-click: Presets, the scopes,
//! Waveform / Parade Type, Colour Space, Brightness, Vectorscope Targets).
//!
//! Automation ids: `scopes.view.<kind>` (each scope), `scopes.wrench`, `scopes.clamp`,
//! `scopes.scale`, `scopes.space`; menu items `scopes.menu.<kind>`, `scopes.menu.preset.<n>`,
//! `scopes.menu.waveformType.<type>`, `scopes.menu.paradeType.<type>`,
//! `scopes.menu.colorSpace.<space>`, `scopes.menu.brightness.<b>`, `scopes.menu.targets.<75|100>`;
//! `scopes.hdrWaveform` while levels are shown in cd/m². State: `ui.panels.scopes`.

use std::hash::{Hash, Hasher};
use std::sync::Arc;

use craft::behavior::IconId;
use craft::imaging::scopes::{HUES, SATURATIONS};
use craft::imaging::ui::{ChannelColor, ChannelOverlay, HistogramSet, ScopeChannel, ScopeTarget, VectorscopeFrame, VideoScope, VideoScopeFrame, VideoScopes};
use craft::theme::variant::Tone;
use craft::ui::bars::{Bar, BarKind};
use craft::ui::buttons::IconButton;
use craft::ui::choice::Checkbox;
use craft::ui::contract::{Bind, Entry, Gap, Props as _, Show as _, ShowContainer as _, Trigger};
use craft::ui::display::{Divider, Text};
use craft::ui::layout_components::Stack;
use craft::ui::menu::{Menu, MenuItem};
use craft::ui::pickers::Select;
use craft::ui::runtime::env::with_env;
use egui::{Rect, Response};
use filmcraft_scopes::{self as sc, Brightness, ColorSpace, ParadeType, Scale, ScopeKind, Signal, Targets, WaveformType};
use maku_ui_color::scopes::{SCOPE_PRESETS, ScopeCounts, ScopeFrame, ScopesState, level_scale, polar, scope_counts};

use crate::FilmcraftApp;
use crate::frames::{FrameKey, Target};
use crate::scope_worker::Done;

fn hash_of(v: impl Hash) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    v.hash(&mut h);
    h.finish()
}

/// While playing, a new HDR scope render starts at most this often: it renders (and decodes) the
/// frame a second time, next to the Program monitor's own work.
const HDR_INTERVAL: std::time::Duration = std::time::Duration::from_millis(100);

/// A scope signal the worker made, and whether it holds PQ code values.
struct SignalOut {
    signal: Arc<Signal>,
    pq: bool,
}

/// Whether the newest signal the scope worker finished for `slot` (`"program"`, `"reference"`)
/// holds PQ code values: `None` until the worker has made one.
pub fn worker_signal_pq(app: &FilmcraftApp, slot: &str) -> Option<bool> {
    let (_, done) = app.scope_worker.result(&format!("signal-{slot}"))?;
    done.downcast_ref::<SignalOut>().map(|o| o.pq)
}

/// The active sequence's frame `frame` for the scopes: the monitor picture (¼ resolution, from
/// the frame workers at priority `prio`) or, for Rec. 2100 scopes of an HDR sequence, a small
/// working-space render. Both are turned into a signal on the scope worker, never in the UI pass;
/// until the new frame's signal is there the last one stays.
pub fn frame_signal(app: &mut FilmcraftApp, ctx: &egui::Context, slot: &str, frame: i64, st: &ScopesState, prio: u32) -> Option<ScopeFrame> {
    let seq_id = app.session.state.active_sequence?;
    let q = app.session.active_sequence()?;
    let hdr_seq = q.settings.color.working.is_hdr();
    let space = st.color_space.resolve(hdr_seq);
    let pq = hdr_seq && space == ColorSpace::Rec2100;
    let rate = q.settings.frame_rate;
    let rev = app.session.render_revision();
    let id = egui::Id::unique(("scope-signal", slot));
    let mut cached: Option<(u64, Arc<Signal>, bool)> = ctx.data(|d| d.get_temp(id));
    let key = hash_of((seq_id.0, frame, rev, pq));
    // the newest signal the worker finished for this slot (while playing, an earlier frame's)
    let wslot = format!("signal-{slot}");
    if let Some((k, done)) = app.scope_worker.result(&wslot)
        && cached.as_ref().is_none_or(|c| c.0 != k)
        && let Some(out) = done.downcast_ref::<SignalOut>()
    {
        cached = Some((k, out.signal.clone(), out.pq));
        ctx.data_mut(|d| d.insert_temp(id, (k, out.signal.clone(), out.pq)));
    }
    if let Some((k, s, p)) = &cached
        && *k == key
    {
        return Some(ScopeFrame { signal: s.clone(), key, pq: *p, space });
    }
    if pq {
        let at = egui::Id::unique(("scope-signal-at", slot));
        let now = web_time::Instant::now();
        let last: Option<web_time::Instant> = ctx.data(|d| d.get_temp(at));
        if !app.playback.playing || last.is_none_or(|t| now.duration_since(t) >= HDR_INTERVAL) {
            ctx.data_mut(|d| d.insert_temp(at, now));
            let (project, pool, services, t) = (app.session.project.clone(), app.session.media.clone(), app.session.services.clone(), rate.tick_of(frame));
            app.scope_worker.submit(ctx, &wslot, key, move || {
                let provider = pool.provider(project.clone(), services);
                let signal = Arc::new(filmcraft_engine::scopes::scope_signal_of(&project, seq_id, &provider, t, 0.125, true));
                Some(Arc::new(SignalOut { signal, pq: true }) as Done)
            });
        }
    } else {
        let fkey = FrameKey { target: Target::Sequence(seq_id), frame, size: 250, revision: rev, draft: false };
        let project = app.session.project.clone();
        app.frames.request(fkey, rate.tick_of(frame), 0.25, &project, prio);
        if let Some(img) = app.frames.get(&fkey) {
            app.scope_worker
                .submit(ctx, &wslot, key, move || Some(Arc::new(SignalOut { signal: Arc::new(Signal::from_rgba8(img.w, img.h, &img.px)), pq: false }) as Done));
        }
    }
    cached.filter(|c| c.2 == pq).map(|(k, s, p)| ScopeFrame { signal: s, key: k, pq: p, space })
}

/// The Video Scopes panel.
pub fn show(app: &mut FilmcraftApp, ui: &mut egui::Ui, rect: Rect) {
    let st = app.ui.panels.scopes.clone();
    let ctx = ui.ctx().clone();
    let frame = app.session.state.active_sequence.map(|_| app.session.sequence_rate().frame_at(app.session.playhead()));
    // while playing, scopes come after the Program monitor's prefetch
    let prio = if app.playback.playing { 40 } else { 2 };
    let sf = frame.and_then(|f| frame_signal(app, &ctx, "program", f, &st, prio));
    let space = sf.as_ref().map_or_else(|| st.color_space.resolve(false), |s| s.space);
    let viewer: &FilmcraftApp = app;
    let mut footer_picks = Vec::new();
    let body = Stack::new().fill().gap(Gap::None).footer(|ui, _| footer_picks = footer(ui, &st, space)).show_at(ui, rect, |ui, _| {
        let view = ScopesView { slot: "program", key: "scopes", outline: None };
        let scopes = show_scopes(viewer, ui, view, &st.shown, sf.as_ref(), &st);
        // right-click anywhere on the scopes: the settings menu
        Menu::context(tl!("Video Scopes"), &scopes).show(ui, |ui, _| settings_menu(&st, ui)).inner.flatten()
    });
    for id in body.inner.flatten().into_iter().chain(footer_picks) {
        apply_menu_id(&mut app.ui.panels.scopes, &id);
    }
}

/// The automation id of a signal scale's menu row.
fn scale_id(s: Scale) -> String {
    format!("scopes.menu.scale.{}", s.label().replace(' ', ""))
}

/// The footer: the colour space, then the wrench (the settings menu), Clamp Signal and the signal
/// scale at the end. Returns the settings ids it picked, each applied through [`apply_menu_id`].
fn footer(ui: &mut egui::Ui, st: &ScopesState, space: ColorSpace) -> Vec<String> {
    let label = match space {
        ColorSpace::Rec2100 => "Rec. 2100".to_string(),
        s => crate::i18n::t(s.label()).to_string(),
    };
    let mut scale = st.scale;
    let mut clamp = st.clamp;
    let entries: Vec<Entry<Scale>> = Scale::ALL.into_iter().map(|s| Entry::new(s, crate::i18n::t(s.label())).full_key(scale_id(s))).collect();
    let mut picked = None;
    Bar::new(tl!("Video Scopes"), BarKind::Status)
        .trailing(|ui, _| {
            let wrench = IconButton::new(IconId::new("wrench")).label(tl!("Scope settings")).automation_key("scopes.wrench").show(ui);
            picked = Menu::new(tl!("Scope settings")).opened_by(&wrench.response, Trigger::Click).show(ui, |ui, _| settings_menu(st, ui)).inner.flatten();
            Checkbox::new(Bind::bound(&mut clamp)).label(tl!("Clamp Signal")).automation_key("scopes.clamp").show(ui);
            // Production's signal scale dropdown stood 76 points wide, roomier than its widest entry.
            craft::ui::layout_components::Stack::new().sizing(craft::ui::contract::Sizing::RoleWidth(craft::ui::contract::LeastWidth::Points(76))).show(
                ui,
                |ui, _| {
                    Select::new(tl!("Signal scale"), Bind::bound(&mut scale), &entries)
                        .sizing(craft::ui::contract::Sizing::FillWidth)
                        .automation_key("scopes.scale")
                        .show(ui);
                },
            );
        })
        .show(ui, |ui, _| {
            Text::new(label.clone()).automation_key("scopes.space").show(ui);
        });
    // only what the footer itself changed (the wrench menu may have changed more)
    let mut ids: Vec<String> = picked.into_iter().collect();
    if scale != st.scale {
        ids.push(scale_id(scale));
    }
    if clamp != st.clamp {
        ids.push("scopes.menu.clamp".into());
    }
    ids
}

fn menu_row(ui: &mut egui::Ui, picked: &mut Option<String>, id: String, label: &str, on: bool) {
    if MenuItem::new(label.to_owned()).check(on).automation_key(id.clone()).show(ui).ran {
        *picked = Some(id);
    }
}

/// The scopes' settings menu (wrench and right-click): the id of the row picked in this pass.
pub fn settings_menu(st: &ScopesState, ui: &mut egui::Ui) -> Option<String> {
    let mut picked = None;
    Menu::submenu_row_keyed(ui, tl!("Presets"), "scopes.menu.presets", true, None, |ui, _| {
        for (i, p) in SCOPE_PRESETS.iter().enumerate() {
            menu_row(ui, &mut picked, format!("scopes.menu.preset.{i}"), crate::i18n::t(p.0), st.preset == p.0);
        }
    });
    // production's groups: presets, the scopes, their types, the signal
    Divider::horizontal().show(ui);
    for k in ScopeKind::ALL {
        let label = match k {
            ScopeKind::Parade => tlf!("Parade ({kind})", kind = crate::i18n::t(st.parade_type.label())),
            ScopeKind::Waveform => tlf!("Waveform ({kind})", kind = crate::i18n::t(st.waveform_type.label())),
            k => crate::i18n::t(k.label()).to_string(),
        };
        menu_row(ui, &mut picked, format!("scopes.menu.{}", k.name()), &label, st.shown.contains(&k));
    }
    Divider::horizontal().show(ui);
    Menu::submenu_row_keyed(ui, tl!("Parade Type"), "scopes.menu.paradeTypes", true, None, |ui, _| {
        for p in ParadeType::ALL {
            menu_row(ui, &mut picked, format!("scopes.menu.paradeType.{}", serde_name(&p)), crate::i18n::t(p.label()), st.parade_type == p);
        }
    });
    Menu::submenu_row_keyed(ui, tl!("Waveform Type"), "scopes.menu.waveformTypes", true, None, |ui, _| {
        for w in WaveformType::ALL {
            menu_row(ui, &mut picked, format!("scopes.menu.waveformType.{}", serde_name(&w)), crate::i18n::t(w.label()), st.waveform_type == w);
        }
    });
    Menu::submenu_row_keyed(ui, tl!("Vectorscope Targets"), "scopes.menu.vectorscopeTargets", true, None, |ui, _| {
        for v in [Targets::Percent75, Targets::Percent100] {
            menu_row(ui, &mut picked, format!("scopes.menu.targets.{}", serde_name(&v)), crate::i18n::t(v.label()), st.targets == v);
        }
    });
    Divider::horizontal().show(ui);
    Menu::submenu_row_keyed(ui, tl!("Colour Space"), "scopes.menu.colorSpaces", true, None, |ui, _| {
        for c in ColorSpace::ALL {
            menu_row(ui, &mut picked, format!("scopes.menu.colorSpace.{}", serde_name(&c)), crate::i18n::t(c.label()), st.color_space == c);
        }
    });
    Menu::submenu_row_keyed(ui, tl!("Brightness"), "scopes.menu.brightnesses", true, None, |ui, _| {
        for b in Brightness::ALL {
            menu_row(ui, &mut picked, format!("scopes.menu.brightness.{}", serde_name(&b)), crate::i18n::t(b.label()), st.brightness == b);
        }
    });
    Menu::submenu_row_keyed(ui, tl!("Signal Scale"), "scopes.menu.scales", true, None, |ui, _| {
        for s in Scale::ALL {
            menu_row(ui, &mut picked, scale_id(s), crate::i18n::t(s.label()), st.scale == s);
        }
    });
    menu_row(ui, &mut picked, "scopes.menu.clamp".into(), tl!("Clamp Signal"), st.clamp);
    picked
}

fn serde_name<T: serde::Serialize>(v: &T) -> String {
    serde_json::to_value(v).ok().and_then(|v| v.as_str().map(str::to_string)).unwrap_or_default()
}

/// Apply a settings menu item by its automation id (`scopes.menu.…`).
pub fn apply_menu_id(st: &mut ScopesState, id: &str) -> bool {
    let Some(rest) = id.strip_prefix("scopes.menu.") else { return false };
    let from = |s: &str, all: &[String]| all.iter().position(|x| x == s);
    if let Some(i) = rest.strip_prefix("preset.").and_then(|n| n.parse::<usize>().ok()) {
        return SCOPE_PRESETS.get(i).is_some_and(|p| st.apply_preset(p.0));
    }
    if let Some(k) = ScopeKind::ALL.into_iter().find(|k| k.name() == rest) {
        st.toggle(k);
        return true;
    }
    let (group, name) = rest.split_once('.').unwrap_or((rest, ""));
    let ok = match group {
        "paradeType" => from(name, &ParadeType::ALL.map(|x| serde_name(&x))).map(|i| st.parade_type = ParadeType::ALL[i]).is_some(),
        "waveformType" => from(name, &WaveformType::ALL.map(|x| serde_name(&x))).map(|i| st.waveform_type = WaveformType::ALL[i]).is_some(),
        "targets" => from(name, &[Targets::Percent75, Targets::Percent100].map(|x| serde_name(&x)))
            .map(|i| st.targets = [Targets::Percent75, Targets::Percent100][i])
            .is_some(),
        "colorSpace" => from(name, &ColorSpace::ALL.map(|x| serde_name(&x))).map(|i| st.color_space = ColorSpace::ALL[i]).is_some(),
        "brightness" => from(name, &Brightness::ALL.map(|x| serde_name(&x))).map(|i| st.brightness = Brightness::ALL[i]).is_some(),
        "scale" => Scale::from_name(name).map(|s| st.scale = s).is_some(),
        "clamp" => {
            st.clamp = !st.clamp;
            true
        }
        _ => false,
    };
    if ok && !matches!(group, "colorSpace" | "brightness" | "targets") {
        st.preset.clear();
    }
    ok
}

fn video_scope(k: ScopeKind) -> VideoScope {
    match k {
        ScopeKind::Waveform => VideoScope::Waveform,
        ScopeKind::Parade => VideoScope::Parade,
        ScopeKind::Histogram => VideoScope::Histogram,
        ScopeKind::VectorscopeYuv => VideoScope::VectorscopeYuv,
        ScopeKind::VectorscopeHls => VideoScope::VectorscopeHls,
    }
}

/// Which panel's scopes these are.
pub struct ScopesView<'a> {
    /// The panel's slot on the scope worker.
    pub slot: &'a str,
    /// The automation key (`scopes`, `reference.scopes`).
    pub key: &'a str,
    /// The focus border (the ganged Reference view passes `Tone::Accent`).
    pub outline: Option<Tone>,
}

/// The scopes `shown` of `sf` in `view`, counted on the scope worker in the view's slot. Until the counts of this
/// frame and these settings land, the slot's last counts stay; with no frame the cells show they have no data.
pub fn show_scopes(app: &FilmcraftApp, ui: &mut egui::Ui, view: ScopesView<'_>, shown: &[ScopeKind], sf: Option<&ScopeFrame>, st: &ScopesState) -> Response {
    let ScopesView { slot, key, outline } = view;
    // one slot per set of scopes shown, so a job for one set never replaces the last counts of another
    let wslot = format!("counts-{slot}-{:x}", hash_of(shown));
    let done = sf.and_then(|sf| {
        let want = hash_of((sf.key, sf.space, shown, st.waveform_type, st.parade_type, st.scale, st.clamp));
        let (sf, st, kinds) = (sf.clone(), st.clone(), shown.to_vec());
        app.scope_worker.submit(ui.ctx(), &wslot, want, move || Some(Arc::new(scope_counts(&sf, &st, &kinds)) as Done));
        app.scope_worker.result(&wslot)
    });
    let counts = done.as_ref().and_then(|(revision, d)| d.downcast_ref::<ScopeCounts>().map(|c| (*revision, c)));
    // the axis of the counts drawn: until counts on a new scale land, the last ones keep their own
    let scale = counts.map_or_else(|| level_scale(st, sf), |(_, c)| c.scale);
    // the colour-bar targets of both amplitudes, one box per colour each as production drew them: the chosen
    // amplitude's strong and captioned, the other's weak
    let m = sf.map_or_else(|| st.color_space.resolve(false), |sf| sf.space).matrix();
    let red = sc::red_angle(m);
    let targets: Vec<ScopeTarget> = [Targets::Percent75, Targets::Percent100]
        .into_iter()
        .flat_map(|amp| {
            sc::targets(m, amp.amplitude()).map(|tg| {
                let (hue, saturation) = polar(tg.cb, tg.cr, red);
                ScopeTarget::new(hue, saturation, tg.name, amp == st.targets)
            })
        })
        .collect();
    let channels: Vec<ScopeChannel<'_>> = counts
        .and_then(|(_, c)| c.histogram.as_ref())
        .map(|h| {
            vec![
                ScopeChannel::new("luma", tl!("Luma"), ChannelColor::Neutral, &h.y, false),
                ScopeChannel::new("red", tl!("Red"), ChannelColor::Red, &h.r, true),
                ScopeChannel::new("green", tl!("Green"), ChannelColor::Green, &h.g, true),
                ScopeChannel::new("blue", tl!("Blue"), ChannelColor::Blue, &h.b, true),
            ]
        })
        .unwrap_or_default();
    // R, G and B added, as light
    let histogram = (!channels.is_empty()).then(|| HistogramSet::new(&channels).colors(ChannelOverlay::Light));
    let yuv = counts.and_then(|(_, c)| c.yuv.as_deref()).map(|v| VectorscopeFrame::new(v, HUES, SATURATIONS, None).targets(&targets));
    // the plot's own hue letters are the HLS scope's labels
    let hls = counts.and_then(|(_, c)| c.hls.as_deref()).map(|v| VectorscopeFrame::new(v, HUES, SATURATIONS, None));
    // each level scope is named by its type, as production's cells are ("Waveform (RGB)")
    let mut frame = VideoScopeFrame::new(scale)
        .gain(st.brightness.gain())
        .name(VideoScope::Waveform, tlf!("Waveform ({kind})", kind = crate::i18n::t(st.waveform_type.label())))
        .name(VideoScope::Parade, tlf!("Parade ({kind})", kind = crate::i18n::t(st.parade_type.label())));
    if let Some((revision, c)) = counts {
        if let Some(l) = &c.waveform {
            frame = frame.levels(l.frame(revision));
        }
        if let Some(l) = &c.parade {
            frame = frame.parade(l.frame(revision));
        }
    }
    if let Some(h) = &histogram {
        frame = frame.histogram(h);
    }
    if let Some(v) = &yuv {
        frame = frame.yuv(v);
    }
    if let Some(v) = &hls {
        frame = frame.hls(v);
    }
    let kinds: Vec<VideoScope> = shown.iter().copied().map(video_scope).collect();
    let mut scopes = VideoScopes::new(tl!("Video Scopes"), &kinds, &frame).automation_key(key.to_owned());
    // With no sequence there is nothing to scope: one line in place of the cells, as production's panel said it.
    if app.session.state.active_sequence.is_none() {
        scopes = scopes.status(tl!("(no sequence)"));
    }
    let scopes = match outline {
        Some(tone) => scopes.outline(tone),
        None => scopes,
    };
    with_env(ui, |overrides| overrides.words = Some(hue_words()), |ui| scopes.show(ui))
}

/// The HLS vectorscope's hue letters as production wrote them: two letters for yellow, cyan and magenta ("Yl", "Cy",
/// "Mg"), the names its colour-bar targets carry.
fn hue_words() -> craft::ui::runtime::env::WordsOverride {
    use craft::i18n::{Word, WordRows};
    let rows = WordRows::new()
        .row(Word::keyed("scopes.hueYellow", "Y"), tl!("Yl"))
        .row(Word::keyed("scopes.hueCyan", "C"), tl!("Cy"))
        .row(Word::keyed("scopes.hueMagenta", "M"), tl!("Mg"));
    craft::ui::runtime::env::WordsOverride::Overlay(rows)
}
