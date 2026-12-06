<p align="center">
  <img src="assets/app-icon/maku.svg" width="128" height="128" alt="Maku Editor icon">
</p>

<h1 align="center">Maku Editor</h1>

<p align="center">
  <b>a FilmCraft fork by AKayEditora</b>
</p>

<p align="center">
  A personal build of <a href="https://github.com/storytold/filmcraft">FilmCraft</a>, the open-source non-linear video editor written in pure Rust,<br>
  reshaped around one editor's day-to-day workflow.
</p>

<p align="center">
  <a href="https://github.com/akaydevelop/maku-editor/releases/latest"><img alt="Latest release" src="https://img.shields.io/github/v/release/akaydevelop/maku-editor?style=flat-square&label=release&color=f47290"></a>
  <img alt="Windows and Linux" src="https://img.shields.io/badge/builds-Windows%20%7C%20Linux-f47290?style=flat-square">
  <a href="#license-and-credits"><img alt="License: MIT OR Apache-2.0" src="https://img.shields.io/badge/license-MIT%20%7C%20Apache--2.0-8b5cf6?style=flat-square"></a>
  <a href="https://github.com/storytold/filmcraft"><img alt="Forked from FilmCraft" src="https://img.shields.io/badge/fork%20of-storytold%2Ffilmcraft-6a3fd6?style=flat-square"></a>
</p>

<p align="center">
  <img src="docs/images/maku-edit.png" alt="Maku Editor's Edit workspace with the Quick Tools icon bar docked top left" width="100%">
</p>

## Why a fork?

FilmCraft is a fast, honest, open-source editor, built in the open by the ArtCraft team. Maku
Editor exists because a working editor has habits FilmCraft doesn't aim to serve. It comes from
years of cutting in Premiere Pro, with a set of extension panels used every day, and needs to get
the same jobs done without that stack.

Maku Editor keeps everything FilmCraft does and adds:

- **Native versions of the extension panels its author relied on.** Each is rebuilt from scratch
  as a FilmCraft panel, so it docks, themes and undoes like the rest of the app, without running
  the original extension.
- **A way to bring existing work across:** Premiere Pro project import.
- **Its own look:** a pink accent (`#EC7F94`) with slightly pink-tinted backgrounds, and an
  animated splash screen that appears as soon as the app is launched.
- **Workflow changes:** where FilmCraft's behaviour differed from those habits, Maku follows the
  habit (see [Workflow changes](#workflow-changes)).
- **One-button tools, with their options in Preferences** instead of panels full of controls.

It's a personal fork: built for one person's taste, shared in case it's useful to someone else.
Changes that would suit everyone are better proposed to
[FilmCraft itself](https://github.com/storytold/filmcraft).

## What's different from FilmCraft

### New panels

All of these are in **Window ▸ Extensions ▸ FilmCraft (native)**. Every one runs through
ordinary editor commands, so each action is one undo step and works through the automation
interface too.

<table>
<tr>
<td width="50%" valign="top">

**Quick Tools**: an icon bar of one-click actions. It can create a sequence, adjustment layer,
colour matte or text, nest, or freeze a frame. It can also apply an effect to the selected clips;
Shift-click adds the button's second effect. You choose the buttons, their icons and their order
in **Preferences ▸ Quick Tools**.

<img src="docs/images/maku-quick-tools.png" alt="Quick Tools icon bar">

</td>
<td width="50%" valign="top">

<img src="docs/images/maku-quick-tools-settings.png" alt="Quick Tools settings: icon, action and second effect for each button">

</td>
</tr>
<tr>
<td valign="top">

**Re-Organize**: one button at the top of the Project panel sorts the project into bins and
sets labels in one undo step. It follows a template you set in **Preferences ▸ Re-Organize**, and
starts from one of three presets: By Type, Clean Up Unused or Flag Offline. Right-click the button
to open its settings.

<img src="docs/images/maku-project-reorganize.png" alt="Project panel with the Re-Organize button">

</td>
<td valign="top">

<img src="docs/images/maku-reorganize-settings.png" alt="Re-Organize template: rules by kind, extension, name, usage and offline state">

</td>
</tr>
<tr>
<td valign="top">

**Curve Editor**: shape the speed between keyframes with a bezier curve. Drag the handles or
type values, pick from 27 built-in curves, or save your own into folders and favourites.

<img src="docs/images/maku-curve-editor.png" alt="Curve Editor panel">

</td>
<td valign="top">

**Anchor Point**: a 3 × 3 grid that moves the anchor point of the selected clips to a corner,
an edge or the centre. The reference box can be each clip, the selection or the frame. "Keep
picture in place" moves Position with it.

<img src="docs/images/maku-anchor-point.png" alt="Anchor Point panel">

</td>
</tr>
<tr>
<td valign="top">

**Dialogue Leveler**: pick what the audio is for (Video, Podcast or TV) and press one button.
It rides the Volume of the selected clips so quiet lines come up and loud ones come down.

<img src="docs/images/maku-dialogue-leveler.png" alt="Dialogue Leveler panel">

</td>
<td valign="top">

**Frame Clipboard**: **Copy Frame** puts the frame at the playhead on the system clipboard.
**Paste Frame** drops a clipboard image (a screenshot, say) onto the timeline at the playhead,
over the clips or inserted. Its options, including keeping PNG copies and their naming pattern,
are in **Preferences ▸ Frame Clipboard**.

<img src="docs/images/maku-frame-clipboard.png" alt="Frame Clipboard panel">

</td>
</tr>
</table>

Also in the same menu:

- **Notebook:** Markdown notes and tasks, with a General notebook shared by every project and a
  per-project notebook. Notes are plain `.md` files, so any text editor can open them.
- **Asset Library:** folders on your computer shown as a grid of live previews, to find a clip
  by eye and drop it straight into the edit.
- **Cutflow** and **DownFlow:** bridges to the author's own Cutflow (review markers) and DownFlow
  (downloads) apps.

### FilmCraft Effects

Five extra motion and look effects in the Effects panel: **Bounce+**, **Shake+**, **Glow+**,
**Displace+** and **Turbulence+**. They offer modes, presets, per-axis shake, RGB split, streaks,
inner glow and outline, and stepped timing. They're original implementations that cover what
the author used third-party plug-ins for.

### Premiere Pro interoperability

- **Project import:** File ▸ Import accepts `.prproj` files. It brings in sequences, bins,
  markers, Motion and Transform keyframes, audio levels and basic Lumetri values, and reports
  anything it couldn't map. See [docs/premiere-import.md](docs/premiere-import.md).
- **CEP extension host (deprecated):** the Electron runtime in `tools/cep-host` is no longer
  shipped or used: the native panels replace the extensions it ran. It stays off unless the
  `MAKU_ENABLE_CEP=1` environment variable is set, and may be removed.
- **AEX plug-in host** (`tools/aex-host`): experimental and Windows only.

### Look

- **Pink accent:** `#EC7F94` is the default highlight colour. Backgrounds have a slight pink
  tint, and text on accent-coloured buttons is dark so it stays readable. Settings ▸ Appearance
  can still change the highlight.
- **Splash screen (Windows):** an animated logo appears as soon as the app is launched and fades
  out once the main window has drawn, so the start feels immediate.
- **Links:** Help, About and Home link only to this repository for now; FilmCraft's community
  and website links were removed.

### Workflow changes

- **Start on Home:** the app opens on the Home screen with no project or sequence until you pick
  one. Home also has a **Media Cache** card that shows how much disk the cache uses and cleans it.
- **Projects open in the background:** a big project or a long recording opens with a live
  progress bar, and the window keeps responding while it does.
- **Disk cache for media indexes and waveforms:** long MKV recordings and their audio peaks are
  indexed once and reused, so they open fast the second time. The cache has a size limit and
  removes the oldest files first.
- **Timeline:**
  - Ctrl+scroll zooms horizontally, as in Premiere.
  - Tabs show the sequence name once.
- **Effect Controls:**
  - A keyframe-area zoom bar.
  - Zoom In, Zoom Out and Zoom to Clip in the panel menu.
  - **Pin to Clip**, to keep the panel on one clip.
- **Effect rendering on the GPU:** more of the effect pipeline runs on the GPU.
- **Clearer icons:** every icon was reviewed, and the ones that were hard to read were redrawn.
  Symbols that rendered as empty boxes were replaced with drawn icons.

<p align="center">
  <img src="docs/images/maku-home.png" alt="Home screen: recent projects, quick tests, new project, Premiere Pro import and the Media Cache card" width="100%">
</p>

### Updates and releases

Maku Editor has its own version number and checks **this repository's** releases for updates,
never stock FilmCraft's. Merging new FilmCraft changes doesn't make it offer or skip a Maku
release.

## Download

Get the latest build from [Releases](https://github.com/akaydevelop/maku-editor/releases/latest).

| Platform | File | How to run |
|---|---|---|
| Windows x64 | `maku-editor-<version>-windows-x64-portable.zip` | Unzip anywhere and run `maku-editor.exe`. |
| Linux x86_64 | `maku-editor-<version>-linux-x86_64.tar.gz` | Extract and run `maku-editor`. |

Each release has a `SHA256SUMS.txt` file for checking the downloads. Builds aren't code-signed,
so Windows SmartScreen may ask before the first run. There are no macOS builds.

## Build from source

```sh
git clone https://github.com/akaydevelop/maku-editor
cd maku-editor
git checkout minhas-mods
cargo build --release -p filmcraft        # target/release/maku-editor(.exe)
```

For quicker rebuilds while trying changes, use `cargo build --profile fast -p filmcraft`, which
puts the binary in `target/fast/`. Linux needs FilmCraft's usual system libraries; see
[CONTRIBUTING.md](CONTRIBUTING.md).

To publish a release, bump `MAKU_VERSION` in `crates/engine/src/lib.rs` and push a matching
`maku-editor-<version>` tag. [`.github/workflows/maku-release.yml`](.github/workflows/maku-release.yml)
then builds Windows and Linux and publishes the release.

## Staying close to FilmCraft

The fork's work lives on the `minhas-mods` branch. FilmCraft's `main` is merged into it
regularly, so FilmCraft's own fixes and features keep arriving. To keep those merges easy:

- Internal crate, command and file names stay `filmcraft` (`filmcraft-engine`, `.fcproj`,
  `maku-editor-cli`). Only user-facing names say Maku Editor.
- The fork's code is marked `Mod:` in doc comments, so changes are easy to find when a merge
  conflicts.

For everything Maku Editor inherits from FilmCraft (editing, colour, audio, titles, formats,
export, interchange, the automation interface and more), see
[FilmCraft's README](https://github.com/storytold/filmcraft#readme).

## License and credits

Maku Editor, like FilmCraft, is dual-licensed under [MIT](LICENSE-MIT) or
[Apache-2.0](LICENSE-APACHE), at your option. Required notices are in [NOTICE](NOTICE).

- **FilmCraft** is copyright (c) 2026 the ArtCraft Team and the FilmCraft contributors. Maku
  Editor is not made or endorsed by the ArtCraft Team.
- **The ArtCraft name and logos** are trademarks of the ArtCraft Team and aren't covered by the
  code licence (see [`docs/brand/LICENSE-brand.txt`](docs/brand/LICENSE-brand.txt)). This README
  doesn't use them.
- **Premiere Pro** is a trademark of Adobe. Maku Editor isn't affiliated with Adobe; the import
  and extension host exist for interoperability with your own projects.
- **Assets:** bundled fonts, icons, images and other assets keep their own open licences, and
  [ATTRIBUTION.md](ATTRIBUTION.md) lists each one's author, source and licence. The screenshots
  above are of Maku Editor showing its procedurally generated demo project.
