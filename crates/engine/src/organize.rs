//! Mod: Auto Organize (`project.organize`): sorts project items into bins and sets their labels
//! by rules, all in one undo step. FilmCraft's own take on a rule-based project organiser.
//!
//! A rule matches on what an item is (`kind`), its file extension, a piece of its name, whether
//! any sequence uses it and whether its media is offline; every condition given must hold. Each
//! item takes the first rule it matches: it moves to the rule's `bin` (a path such as
//! `"Footage/Drone"`, created when missing) and/or gets the rule's `label`. `dryRun` reports the
//! plan without changing anything.

use std::collections::BTreeMap;

use serde_json::{Value, json};

use filmcraft_media::MediaKind;
use filmcraft_project::{BinEntry, BinId, ItemId, ItemKind, Label, Project, ProjectItem};

use crate::commands::{CommandSpec, always, bad};
use crate::{Result, Session};

/// The kind names a rule can ask for.
pub const KINDS: [&str; 9] = ["any", "video", "audio", "image", "synthetic", "sequence", "subclip", "adjustment", "script"];

/// One organising rule (all given conditions must hold).
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Rule {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub extensions: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name_contains: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unused: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub offline: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bin: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
}

/// Settings ▸ Re-Organize: the template the Project panel's Re-Organize button applies.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct OrganizePrefs {
    pub rules: Vec<Rule>,
}

impl Default for OrganizePrefs {
    fn default() -> Self {
        let r = |kind: &str, ext: &[&str], bin: &str| Rule {
            kind: Some(kind.into()),
            extensions: ext.iter().map(|e| (*e).to_string()).collect(),
            bin: Some(bin.into()),
            ..Rule::default()
        };
        Self {
            rules: vec![
                r("sequence", &[], "Sequences"),
                r("video", &[], "Footage"),
                r("audio", &["wav", "aif", "aiff"], "Audio/SFX"),
                r("audio", &[], "Audio/Music"),
                r("image", &[], "Stills"),
                r("adjustment", &[], "Graphics"),
                r("synthetic", &[], "Graphics"),
                r("subclip", &[], "Subclips"),
            ],
        }
    }
}

/// What an item is, as a rule names it (`None`: never organised, e.g. graphic sources).
pub fn kind_of(it: &ProjectItem) -> Option<&'static str> {
    Some(match &it.kind {
        ItemKind::Media(m) => match m.info.kind {
            MediaKind::Movie => "video",
            MediaKind::AudioOnly => "audio",
            MediaKind::Still | MediaKind::ImageSequence => "image",
            MediaKind::Synthetic => "synthetic",
        },
        ItemKind::Sequence(_) => "sequence",
        ItemKind::Subclip { .. } => "subclip",
        ItemKind::AdjustmentLayer { .. } => "adjustment",
        ItemKind::Script(_) => "script",
        ItemKind::Graphic { .. } => return None,
    })
}

fn extension_of(it: &ProjectItem) -> Option<String> {
    let m = it.as_media()?;
    match &m.media {
        filmcraft_project::MediaRef::File { path } => std::path::Path::new(path).extension().map(|e| e.to_string_lossy().to_ascii_lowercase()),
        _ => None,
    }
}

impl Rule {
    pub fn matches(&self, p: &Project, it: &ProjectItem) -> bool {
        let Some(kind) = kind_of(it) else { return false };
        if let Some(k) = self.kind.as_deref().filter(|k| !k.is_empty() && *k != "any")
            && k != kind
        {
            return false;
        }
        if !self.extensions.is_empty() {
            let Some(ext) = extension_of(it) else { return false };
            if !self.extensions.iter().any(|e| e.trim_start_matches('.').eq_ignore_ascii_case(&ext)) {
                return false;
            }
        }
        if let Some(n) = self.name_contains.as_deref().filter(|n| !n.is_empty())
            && !it.name.to_lowercase().contains(&n.to_lowercase())
        {
            return false;
        }
        if let Some(u) = self.unused {
            let (v, a) = crate::project_panel::usage(p, it.id);
            if (v + a == 0) != u {
                return false;
            }
        }
        if let Some(o) = self.offline
            && it.as_media().is_some_and(|m| m.offline) != o
        {
            return false;
        }
        true
    }
}

/// The bin at `path` ("A/B") under the root, if it exists.
fn find_path(p: &Project, path: &[&str]) -> Option<BinId> {
    let mut bin = &p.root;
    for name in path {
        bin = bin.children.iter().find_map(|c| match c {
            BinEntry::Bin(b) if b.name.eq_ignore_ascii_case(name) => Some(b),
            _ => None,
        })?;
    }
    Some(bin.id)
}

/// The bin at `path`, creating the missing ones.
fn ensure_path(p: &mut Project, path: &[&str]) -> Option<BinId> {
    let mut parent: Option<BinId> = None;
    for i in 0..path.len() {
        parent = Some(match find_path(p, &path[..=i]) {
            Some(b) => b,
            None => p.add_bin(path[i], parent),
        });
    }
    parent
}

fn split_path(s: &str) -> Vec<&str> {
    s.split(['/', '\\']).map(str::trim).filter(|x| !x.is_empty()).collect()
}

/// (item, rule index, bin path, label) for every item a rule applies to.
pub fn plan(p: &Project, rules: &[Rule], scope: Option<&[ItemId]>) -> Vec<(ItemId, usize, Option<String>, Option<Label>)> {
    let mut out = Vec::new();
    let items: Vec<&ProjectItem> = match scope {
        Some(ids) => ids.iter().filter_map(|i| p.item(*i)).collect(),
        None => p.items.values().collect(),
    };
    for it in items {
        if let Some((i, r)) = rules.iter().enumerate().find(|(_, r)| r.matches(p, it)) {
            let bin = r.bin.as_deref().map(split_path).filter(|v| !v.is_empty()).map(|v| v.join("/"));
            let label = r.label.as_deref().and_then(Label::from_name);
            // skip what would not change
            let bin_changes = bin.as_deref().is_some_and(|b| {
                let want = find_path(p, &split_path(b));
                want.is_none() || p.root.parent_of(it.id) != want
            });
            let label_changes = label.is_some_and(|l| l != it.label);
            if bin_changes || label_changes {
                out.push((it.id, i, bin.filter(|_| bin_changes), label.filter(|_| label_changes)));
            }
        }
    }
    out
}

fn organize(s: &mut Session, p: &Value) -> Result<Value> {
    let cmd = "project.organize";
    let rules: Vec<Rule> = serde_json::from_value(p.get("rules").cloned().unwrap_or(Value::Null)).map_err(|e| bad(cmd, format!("rules: {e}")))?;
    if rules.is_empty() {
        return Err(bad(cmd, "need at least one rule"));
    }
    for r in &rules {
        if let Some(l) = r.label.as_deref()
            && Label::from_name(l).is_none()
        {
            return Err(bad(cmd, format!("unknown label \"{l}\"")));
        }
        if let Some(k) = r.kind.as_deref()
            && !k.is_empty()
            && !KINDS.contains(&k)
        {
            return Err(bad(cmd, format!("unknown kind \"{k}\"; use one of {}", KINDS.join(", "))));
        }
    }
    let scope: Option<Vec<ItemId>> = p.get("items").and_then(Value::as_array).map(|a| a.iter().filter_map(|v| v.as_u64().map(ItemId)).collect());
    let steps = plan(&s.project, &rules, scope.as_deref());
    let report: Vec<Value> = steps
        .iter()
        .map(|(id, rule, bin, label)| {
            json!({
                "item": id.0,
                "name": s.project.item(*id).map(|i| i.name.clone()).unwrap_or_default(),
                "rule": rule,
                "bin": bin,
                "label": label.map(|l| l.name()),
            })
        })
        .collect();
    if p.get("dryRun").and_then(Value::as_bool).unwrap_or(false) || steps.is_empty() {
        return Ok(json!({"changes": report, "applied": false}));
    }
    s.edit("Organize Project", |pr, _| {
        let mut by_bin: BTreeMap<String, Vec<ItemId>> = BTreeMap::new();
        for (id, _, bin, label) in &steps {
            if let Some(b) = bin {
                by_bin.entry(b.clone()).or_default().push(*id);
            }
            if let (Some(l), Some(it)) = (label, pr.item_mut(*id)) {
                it.label = *l;
                it.custom_label_color = None;
            }
        }
        for (path, ids) in by_bin {
            let target = ensure_path(pr, &split_path(&path));
            pr.move_to_bin(&ids, target);
        }
        Ok(())
    })?;
    Ok(json!({"changes": report, "applied": true}))
}

/// `project.reorganize`: `project.organize` with the template from Settings ▸ Re-Organize.
fn reorganize(s: &mut Session, p: &Value) -> Result<Value> {
    let rules = serde_json::to_value(&s.prefs.organize.rules).unwrap_or_default();
    let mut q = json!({"rules": rules});
    for k in ["items", "dryRun"] {
        if let Some(v) = p.get(k) {
            q[k] = v.clone();
        }
    }
    organize(s, &q)
}

pub fn commands() -> Vec<CommandSpec> {
    vec![
        CommandSpec {
            id: "project.reorganize",
            label: "Re-Organize",
            menu: &[],
            shortcut: None,
            params: r#"{"items":[id]?,"dryRun":bool?}"#,
            enabled: always,
            run: reorganize,
            journal: true,
            named: crate::commands::NamedKeys::NONE,
        },
        CommandSpec {
            id: "project.organize",
            label: "Organize Project",
            menu: &[],
            shortcut: None,
            params: r#"{"rules":[{"kind":"any|video|audio|image|synthetic|sequence|subclip|adjustment|script"?,"extensions":[str]?,"nameContains":str?,"unused":bool?,"offline":bool?,"bin":"A/B"?,"label":str?}],"items":[id]?,"dryRun":bool?}"#,
            enabled: always,
            run: organize,
            journal: true,
            named: crate::commands::NamedKeys::NONE,
        },
    ]
}

#[cfg(test)]
mod tests {
    use filmcraft_project::{BinEntry, Label};
    use serde_json::json;

    use crate::Session;

    fn demo() -> Session {
        let mut s = Session::default();
        s.execute("file.openDemoProject", json!({})).unwrap();
        s
    }

    /// Sequences go to a nested bin with a label, the first matching rule wins, a dry run changes
    /// nothing, and one undo puts everything back.
    #[test]
    fn rules_sort_items_into_bins_and_labels_in_one_undo_step() {
        let mut s = demo();
        let before = s.project.clone();
        let rules = json!([
            {"kind": "sequence", "bin": "Edits/Cuts", "label": "Mango"},
            {"kind": "sequence", "bin": "Never"},
        ]);
        let dry = s.execute("project.organize", json!({"rules": rules, "dryRun": true})).unwrap();
        assert!(!dry["changes"].as_array().unwrap().is_empty());
        assert_eq!(s.project, before, "a dry run changed the project");

        s.execute("project.organize", json!({"rules": rules})).unwrap();
        let edits = s.project.root.children.iter().find_map(|c| match c {
            BinEntry::Bin(b) if b.name == "Edits" => Some(b.clone()),
            _ => None,
        });
        let cuts = edits.and_then(|e| {
            e.children.iter().find_map(|c| match c {
                BinEntry::Bin(b) if b.name == "Cuts" => Some(b.id),
                _ => None,
            })
        });
        let cuts = cuts.expect("Edits/Cuts was not created");
        for q in s.project.sequences() {
            assert_eq!(s.project.root.parent_of(q.id), Some(cuts), "{} is not in Edits/Cuts", q.name);
            assert_eq!(q.label, Label::Mango);
        }
        assert!(!s.project.root.children.iter().any(|c| matches!(c, BinEntry::Bin(b) if b.name == "Never")), "the second rule ran");
        // running again changes nothing
        let again = s.execute("project.organize", json!({"rules": rules, "dryRun": true})).unwrap();
        assert!(again["changes"].as_array().unwrap().is_empty());
        s.undo();
        assert_eq!(s.project.root, before.root, "one undo did not restore the bins");
    }

    /// Re-Organize runs the template saved in the preferences.
    #[test]
    fn reorganize_uses_the_template_from_the_preferences() {
        let mut s = demo();
        s.prefs.organize.rules = vec![super::Rule { kind: Some("sequence".into()), bin: Some("From Prefs".into()), ..Default::default() }];
        s.execute("project.reorganize", json!({})).unwrap();
        assert!(s.project.root.children.iter().any(|c| matches!(c, BinEntry::Bin(b) if b.name == "From Prefs")));
    }

    #[test]
    fn bad_rules_are_refused() {
        let mut s = demo();
        assert!(s.execute("project.organize", json!({"rules": []})).is_err());
        assert!(s.execute("project.organize", json!({"rules": [{"label": "NoSuchColour"}]})).is_err());
        assert!(s.execute("project.organize", json!({"rules": [{"kind": "spaceship"}]})).is_err());
    }
}
