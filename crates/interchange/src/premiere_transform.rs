//! The Transform video effect (`AE.ADBE Geometry`, `AE.ADBE Geometry2`), observed in user-owned
//! project XML: parameter ids 1 to 12, points as normalised `x:y`, keyframes as `time,value,…`
//! records separated by `;`. It maps onto FilmCraft's own `transform` effect; points stay
//! normalised here and become sequence pixels where the clip is built ([`in_pixels`]).

use super::xml::child_text;
use super::{error, referred, spend, static_parameter_value, value, warning};
use crate::{Report, Result};
use filmcraft_geom::Vec2;
use filmcraft_project::{EffectInstance, Interpolation, Keyframe, Param, ParamValue, find_effect};
use filmcraft_time::Tick;
use roxmltree::Node;
use std::collections::{BTreeMap, BTreeSet};

/// Whether `match_name` is the Transform effect.
pub(super) fn is_transform(match_name: Option<&str>) -> bool {
    matches!(match_name, Some("AE.ADBE Geometry" | "ADBE Geometry" | "AE.ADBE Geometry2" | "ADBE Geometry2"))
}

/// How a stored value becomes the FilmCraft value.
#[derive(Clone, Copy)]
enum Kind {
    Point,
    Number,
    Bool,
    /// A switch stored inverted ("use the sequence's shutter angle" is FilmCraft's "override" off).
    NotBool,
}

/// The FilmCraft parameter a Transform `ParameterID` maps to.
fn mapped(id: &str) -> Option<(&'static str, Kind)> {
    Some(match id {
        "1" => ("anchor", Kind::Point),
        "2" => ("position", Kind::Point),
        "11" => ("uniform_scale", Kind::Bool),
        "3" => ("scale_height", Kind::Number),
        "4" => ("scale_width", Kind::Number),
        "5" => ("skew", Kind::Number),
        "6" => ("skew_axis", Kind::Number),
        "7" => ("rotation", Kind::Number),
        "8" => ("opacity", Kind::Number),
        "9" => ("shutter_override", Kind::NotBool),
        "10" => ("shutter_angle", Kind::Number),
        _ => return None,
    })
}

/// A finite number within ±1,000,000.
fn number(raw: &str) -> Result<f64> {
    let n: f64 = raw.trim().trim_end_matches('.').parse().map_err(|_| error("invalid Transform number"))?;
    if !n.is_finite() || n.abs() > 1_000_000.0 {
        return Err(error("Transform number outside bounds"));
    }
    Ok(n)
}

fn convert(raw: &str, kind: Kind) -> Result<ParamValue> {
    let flag = |raw: &str| matches!(raw.trim().to_ascii_lowercase().as_str(), "true" | "1");
    Ok(match kind {
        Kind::Point => {
            let (x, y) = raw.split_once(':').ok_or_else(|| error("Transform point requires two coordinates"))?;
            ParamValue::Vec2(Vec2::new(number(x)?, number(y)?))
        }
        Kind::Number => ParamValue::Float(number(raw)?),
        Kind::Bool => ParamValue::Bool(flag(raw)),
        Kind::NotBool => ParamValue::Bool(!flag(raw)),
    })
}

/// One Transform component as a FilmCraft `transform` effect, with its static values and
/// source-time keyframes (linear, or hold when the parameter is stored as discontinuous).
pub(super) fn read<'a, 'i>(component: Node<'a, 'i>, ids: &BTreeMap<&str, Node<'a, 'i>>, work: &mut usize, report: &mut Report) -> Result<EffectInstance> {
    let def = find_effect("transform").ok_or_else(|| error("Transform effect unavailable"))?;
    let mut effect = def.instance();
    effect.enabled = !matches!(value(component, "Bypass"), Some("true" | "1"));
    let mut seen = BTreeSet::new();
    let mut eased = false;
    for pointer in component.descendants().filter(|n| n.has_tag_name("Param")) {
        let Some(p) = referred(Some(pointer), ids, "ObjectRef") else { continue };
        spend(work, p)?;
        let Some((key, kind)) = child_text(p, "ParameterID").and_then(mapped) else { continue };
        if !seen.insert(key) {
            return Err(error("duplicate Transform parameter"));
        }
        let Some(raw) = static_parameter_value(p) else { continue };
        let mut param = Param::new(convert(raw, kind)?);
        let animated = child_text(p, "IsTimeVarying").is_some_and(|v| v.eq_ignore_ascii_case("true") || v == "1");
        if animated {
            let hold = matches!(kind, Kind::Bool | Kind::NotBool)
                || child_text(p, "DiscontinuousInterpolate").is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("true"));
            for entry in child_text(p, "Keyframes").unwrap_or("").split(';').filter(|e| !e.trim().is_empty()) {
                if param.keyframes.len() >= 10000 {
                    return Err(error("too many Transform keyframes"));
                }
                let mut fields = entry.split(',');
                let tick: i64 = fields
                    .next()
                    .ok_or_else(|| error("Transform keyframe missing time"))?
                    .trim()
                    .parse()
                    .map_err(|_| error("invalid Transform keyframe time"))?;
                if !(0..=Tick::MAX.0).contains(&tick) {
                    return Err(error("Transform keyframe outside tick bounds"));
                }
                let mut k = Keyframe::new(Tick(tick), convert(fields.next().ok_or_else(|| error("Transform keyframe missing value"))?, kind)?);
                k.interp = if hold { Interpolation::Hold } else { Interpolation::Linear };
                eased |= !hold;
                param.keyframes.push(k);
            }
            param.keyframes.sort_by_key(|k| k.time);
            if param.keyframes.windows(2).any(|k| k[0].time == k[1].time) {
                return Err(error("duplicate Transform keyframe time"));
            }
        }
        effect.params.insert(key.to_string(), param);
    }
    if eased {
        warning(report, "Transform keyframe values and source times imported; easing approximated by linear segments");
    }
    Ok(effect)
}

/// The effect with its normalised points in sequence pixels (`width` × `height`).
pub(super) fn in_pixels(mut effect: EffectInstance, width: u32, height: u32) -> EffectInstance {
    if effect.effect == "transform" {
        for key in ["anchor", "position"] {
            if let Some(p) = effect.params.get_mut(key) {
                p.map_values(|v| match v {
                    ParamValue::Vec2(p) => ParamValue::Vec2(Vec2::new(p.x * f64::from(width), p.y * f64::from(height))),
                    other => other,
                });
            }
        }
    }
    effect
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transform_points_scale_and_keyframes_map_onto_the_transform_effect() {
        let xml = r#"<PremiereData>
<VideoFilterComponent ObjectID="c"><Component><Params><Param ObjectRef="a"/><Param ObjectRef="p"/><Param ObjectRef="h"/><Param ObjectRef="s"/></Params></Component><MatchName>AE.ADBE Geometry</MatchName></VideoFilterComponent>
<PointComponentParam ObjectID="a"><ParameterID>1</ParameterID><StartKeyframe>-91445760000000000,0.5:0.5,0,0,0,0,0,0</StartKeyframe></PointComponentParam>
<PointComponentParam ObjectID="p"><ParameterID>2</ParameterID><StartKeyframe>-91445760000000000,0.25:0.75,0,0,0,0,0,0</StartKeyframe></PointComponentParam>
<VideoComponentParam ObjectID="h"><ParameterID>3</ParameterID><StartKeyframe>-91445760000000000,100.,0,0,0,0,0,0</StartKeyframe><IsTimeVarying>true</IsTimeVarying><Keyframes>254016000000,100.,0,0,0;508032000000,110.,0,0,0;</Keyframes></VideoComponentParam>
<VideoComponentParam ObjectID="s"><ParameterID>9</ParameterID><StartKeyframe>-91445760000000000,true,0,0,0,0,0,0</StartKeyframe></VideoComponentParam>
</PremiereData>"#;
        let doc = roxmltree::Document::parse(xml).unwrap();
        let ids: BTreeMap<&str, Node> = doc.descendants().filter_map(|n| Some((n.attribute("ObjectID")?, n))).collect();
        let (mut work, mut report) = (1_000_000usize, Report::default());
        let e = read(ids["c"], &ids, &mut work, &mut report).unwrap();
        let e = in_pixels(e, 1920, 1080);
        assert_eq!(e.effect, "transform");
        assert_eq!(e.params["position"].value, ParamValue::Vec2(Vec2::new(480.0, 810.0)));
        let h = &e.params["scale_height"];
        assert_eq!(h.keyframes.len(), 2);
        assert!(matches!((&h.keyframes[0].value, &h.keyframes[1].value), (ParamValue::Float(a), ParamValue::Float(b)) if b > a));
        assert_eq!(e.params["shutter_override"].value, ParamValue::Bool(false));
    }
}
