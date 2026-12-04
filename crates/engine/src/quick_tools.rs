//! Mod: Settings ▸ Quick Tools, the buttons of the Quick Tools panel (FilmCraft's own take on a
//! quick-tools bar). Each button runs a command (`command:<id>`) or applies an effect to the
//! selected clips (`effect:<id>`; Shift-click also applies `modifier`), and shows `icon` (an icon
//! name of the frontend's drawn set). The panel runs them through ordinary commands, so agents
//! do the same with `effects.apply` and the command ids.

/// One Quick Tools button.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct QuickButton {
    /// `command:<command id>` or `effect:<effect id>`.
    pub action: String,
    /// An effect Shift-click also applies (effect buttons only).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub modifier: Option<String>,
    /// Icon name (`Sparkle`, `Sequence`…); empty = the action's own icon.
    pub icon: String,
}

impl Default for QuickButton {
    fn default() -> Self {
        Self { action: "effect:gaussian_blur".into(), modifier: None, icon: String::new() }
    }
}

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct QuickToolsPrefs {
    pub buttons: Vec<QuickButton>,
}

impl Default for QuickToolsPrefs {
    fn default() -> Self {
        let b = |action: &str, modifier: Option<&str>, icon: &str| QuickButton { action: action.into(), modifier: modifier.map(Into::into), icon: icon.into() };
        Self {
            buttons: vec![
                b("command:file.newSequence", None, "Sequence"),
                b("command:file.newAdjustmentLayer", None, "Adjust"),
                b("command:file.newColorMatte", None, "Square"),
                b("command:graphics.newText", None, "Type"),
                b("command:clip.nest", None, "Nest"),
                b("command:clip.insertFrameHoldSegment", None, "FreezeFrame"),
                b("effect:fc_glow", None, "Glow"),
                b("effect:fc_shake", Some("gaussian_blur"), "Shake"),
                b("effect:fc_bounce", None, "Bounce"),
                b("effect:fc_turbulence", None, "Waves"),
                b("effect:fc_displace", None, "Distort"),
                b("effect:gaussian_blur", None, "Blur"),
                b("effect:drop_shadow", None, "Shadow"),
                b("effect:lumetri", None, "Palette"),
            ],
        }
    }
}
