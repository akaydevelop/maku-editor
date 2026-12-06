# Agents

FilmCraft is built to be driven by AI agents, and largely built by them. Part 1 covers using
FilmCraft from an agent. Part 2 covers developing FilmCraft as an agent.

# Part 1: driving FilmCraft

## 1. MCP server

`maku-editor-cli mcp` serves MCP on stdio. It has two modes:

| Mode | Command | What it drives |
|---|---|---|
| Headless | `maku-editor-cli mcp --demo` or `--project p.fcproj` (neither = empty project) | an in-process engine session, no window |
| Bridge (recommended) | `maku-editor-cli mcp --bridge auto` | the desktop app you already have open, once you turn on **Let agents control this window** |
| Bridge, fixed port | `maku-editor-cli mcp --bridge 127.0.0.1:9886` | an app started with `filmcraft --control 9886` and `FILMCRAFT_CONTROL_TOKEN` |

### The recommended way: the window you have open

Agents should edit through the open window, not by saving new copies of the project file: every
edit then goes through the normal commands, shows up at once, and can be undone with Edit ▸ Undo.

1. Open Maku Editor and your project.
2. Settings ▸ General ▸ turn on **Let agents control this window** and press OK. The status bar
   says "Agent control on, port N". The setting is off by default and is remembered; turn it off
   to close the door again.
3. Run `maku-editor-cli mcp --bridge auto` (every `maku-editor-cli` command takes `--bridge auto`).

While the setting is on, the app listens on a free port on 127.0.0.1 with a fresh random token and
writes `{port, token, pid}` to `agent-control.json` in its data folder (`--data-dir`, or the
default one; the folder `maku-editor-cli` also uses unless you pass `--data-dir`). The file is
readable only by your user (mode 0600 on Linux and macOS; in your private profile folder on
Windows) and is deleted when the setting is turned off or the app closes. The token is never put
in a log, a command line or the window. `--bridge auto` reads that file, checks that the port
answers, and says what to do when it does not ("open the app and turn on ..."). An app started with
`--control` is already listening, so the setting does nothing there.

If a program changes the project file under an open window anyway (for example a headless
`maku-editor-cli --project` save), the window shows "<name> was changed by another program." with
**Reload** and **Keep my version** (it says when reloading discards unsaved changes). Agents can run
`file.reloadFromDisk` for the same thing; it replaces the open project and clears its undo history,
like Revert.

### Letting tools allow the app by name

A portable copy is not an installed app, so remote-access tools that allow programs by name find
nothing to allow. `app.addToStartMenu` (also Settings ▸ General ▸ Add to Start menu, and a one-time
offer on first start) creates a shortcut named "Maku Editor" in the Start menu (Windows:
`%APPDATA%\Microsoft\Windows\Start Menu\Programs\Maku Editor.lnk`; Linux:
`~/.local/share/applications/maku-editor.desktop`). Run it again after moving the folder to repoint the
shortcut; `app.removeFromStartMenu` removes it.

Headless mode also takes `--data-dir DIR` (user presets). Any other option is rejected (exit 2):
there are no folder-confinement flags such as `--automation-read-root`, so the server can read
and write wherever the user can.

**Claude Code.** The repository's `.mcp.json` registers both servers (`filmcraft` = bridge,
`filmcraft-headless` = demo). Both point at `target/release/filmcraft-cli`, so build it first:

```sh
cargo build --release -p filmcraft-cli -p filmcraft
export FILMCRAFT_CONTROL_TOKEN="$(python3 -c 'import secrets; print(secrets.token_hex(32))')"
./target/release/filmcraft --control 9886 &      # only for the bridge server
claude                                           # approve the project MCP servers when asked
```

To register the server by hand, or for another MCP client, use the absolute binary path:

```sh
claude mcp add filmcraft-headless -- /abs/path/filmcraft/target/release/filmcraft-cli mcp --demo
```

```json
{ "mcpServers": { "filmcraft": { "command": "/abs/path/filmcraft-cli", "args": ["mcp", "--bridge", "127.0.0.1:9886"] } } }
```

### Effect parameter replies

`effects.setParam` returns `{"keyframes": n, "param": id, "value": value}` on success.
The keyframe count is zero for a static parameter: this is a successful static edit,
not a failure. `param` identifies the edited parameter and `value` reports the accepted
value; a choice supplied by name is returned as its numeric option index. An animated
edit reports the value written at the requested time, rather than the static fallback.
For example, setting opacity `blend` to `"Screen"` returns
`{"keyframes": 0, "param": "blend", "value": 8}`.

`effects.addKeyframe` toggles: it returns `{"added": true, "mediaTime": t}` when it added a keyframe and
`{"added": false, "mediaTime": t}` when it removed the one already there; `mediaTime` is where the keyframe
is, to find it again. An explicit `time` keeps its place, outside the clip too, as in `effects.setParam`;
only the playhead (when no `time` is given) is held to the clip's last tick. `effects.deleteKeyframe`
returns `{"removed": true}` or `{"removed": false}` (no keyframe sat exactly at `mediaTime`).

### From an installed release

The release packages ship `maku-editor-cli` alongside the desktop app, so no build is needed:

| Install | CLI |
|---|---|
| Windows (MSI) | `%LOCALAPPDATA%\Programs\ArtCraft\FilmCraft\maku-editor-cli.exe` by default (`C:\Program Files\ArtCraft\FilmCraft\maku-editor-cli.exe` for an all-users install, under `Program Files (x86)` instead for the 32-bit build, or wherever you installed it otherwise), not on `PATH` |
| Linux (deb, rpm) | `/usr/bin/filmcraft-cli` |
| macOS | the separate `filmcraft-cli-<version>-macos-<arch>.zip` release asset (the `.app` holds only the desktop app) |

```sh
# Windows (PowerShell), default install folder
claude mcp add filmcraft -- "$env:LOCALAPPDATA\Programs\ArtCraft\FilmCraft\maku-editor-cli.exe" mcp
# Linux, or macOS with the CLI unzipped onto PATH
claude mcp add filmcraft -- maku-editor-cli mcp
```

### Tools

| Tool | Modes | Purpose |
|---|---|---|
| `command_list` | both | every command: id, label, menu, shortcut, params, `enabled`, `whyDisabled`, `example` (`filter`, `enabled_only`). `enabled` means "can run right now in this state" (a sequence open, a selection ...), not "exists" or "works headless"; when it is false `whyDisabled` says what is missing. `example` is a ready `{id, params, note?}` for the commands agents use most (it names real ids of the open project) |
| `command_run` | both | run a command `{id, params}`; edits are undoable |
| `command_batch` | both | run several commands in order `{steps: [{id, params}], stop_on_error, atomic, undoLabel}` → `{completed, failed, results, failedStep?, rolledBack?, undoSteps?}`. No step-count limit (see below) |
| `doc_inspect` | both | the project tree and the active sequence in one call (`project_inspect` + `sequence_inspect`) |
| `render_preview` | both | same as `render_frame` |
| `project_inspect` | both | bins and items with ids, types, durations; active sequence |
| `sequence_inspect` | both | the active sequence: tracks, clips (`start` / `end` and `sourceIn` / `sourceOut` in ticks, frames, `speed`, `reverse`: the clip plays its `sourceIn` to `sourceOut` stretch backward, `gainDb`), effects, transitions, markers (name and `comment`), playhead, selection. Optional `tracks`, `range`, `effects: false` filters (see below) |
| `media_import` | both | import files by absolute path (`paths`, an array; optional `bin`, `image_sequence`) |
| `render_frame` | both | PNG of the program frame at `seconds` (headless renders; bridge screenshots the Program monitor). Read-only: the playhead and selection are left as they were. Parallel bridge calls take turns, so each returns its own frame. `sequence` (an id or a name) renders that sequence instead of the active one without opening it; a name that several sequences carry, or none, is an error that lists them (in bridge mode the app exports the one frame as a still) |
| `ui_inspect` | bridge | UI state: tool, workspace, panels, zoom, playback, fps |
| `ui_elements` | bridge | on-screen interactive elements with id, label and rect (`prefix` filter) |
| `ui_click` | bridge | click by `id` or `x`,`y`; `button`, `count`, `modifiers` |
| `ui_drag` | bridge | press–move–release between points or element ids |
| `ui_key` | bridge | key or shortcut: `Space`, `Cmd+K`, `Shift+Delete` |
| `ui_type` | bridge | type text into the focused field |
| `ui_screenshot` | bridge | PNG of the window or one `panel` |
| `ui_control` | bridge | call any control-channel method directly (`ui.set`, `ui.scroll`, `ui.timeline.locate`, …) |

Typical loop: `project_inspect` / `sequence_inspect` → get ids → `command_run` → `render_frame` or
`ui_screenshot` → look at the result → `edit.undo` if it's wrong.

### Conventions

The server follows a few conventions that make it predictable for agents. They are not
FilmCraft-specific: the sibling craft apps' MCP servers can follow the same ones, so an agent that has
driven one app can drive the others.

- **Core tools.** `command_list`, `command_run`, `command_batch`, `doc_inspect` and `render_preview`
  work in both modes. The FilmCraft tools above stay as they are.
- **Titles and annotations.** Every tool has a `title` and the four MCP hints (`readOnlyHint`,
  `destructiveHint`, `idempotentHint`, `openWorldHint`), so a client can let the read-only tools
  (lists, inspects, renders, screenshots) run without asking and ask before edits. When you add a
  tool, set them in its `#[tool(...)]` attribute; a test checks every listed tool.
- **Strict arguments.** An unknown tool argument is a JSON-RPC `-32602` error that names it and the
  accepted ones (`unknown argument "filtr" for command_list; expected: enabled_only, filter`), not a
  silently ignored key. `command_run.params` goes to the command unchanged.
- **Errors.** A failing command is an `isError` result with the engine's message. A line that is not
  JSON gets a `-32700` parse error (id `null`) and the server keeps serving. A command that panics is
  reported as `internal error: …`, and the session stays usable.
- **Resources.** `filmcraft://document` (the project tree and active sequence, as `doc_inspect`) and
  `filmcraft://commands` (the command catalog, as `command_list`), both `application/json`. For MCP
  2026-07-28 clients such as current Claude Code, list and read results carry the `ttlMs` and
  `cacheScope` hints that revision requires.

### Big sequences: inspect filters

`sequence_inspect` (also `sequence.inspect`, and `maku-editor-cli inspect sequence`) takes optional filters; with none, the
reply is exactly the full inspection.

| Param | Meaning | CLI |
|---|---|---|
| `tracks` | only these tracks: ids or names `"V1"`, `"A2"` (the 1-based position in `video` / `audio`) or a track's own name; an array or a single one | `--tracks V1,A2` |
| `range` | `{start, end}`: only clips, transitions and markers overlapping it (`start` inclusive, `end` exclusive). Each bound is ticks, a timecode string, `{"seconds": s}`, `{"frame": n}`, `{"timecode": t}`, or flat `startSeconds`, `endFrame` ...; either may be left out | `--range 10..20` (seconds; `12f` frames; `00:00:10:00` timecode) |
| `effects` | `false` drops each clip's effect stacks and gives `effectCount` instead | `--no-effects` |

A filtered reply adds `clipCount` (all clips of the sequence), `returned` (clips in this reply),
`markerCount`, `filter` (what was applied) and, on each returned track, `clipCount`. Example:
`{"tracks": ["V1"], "range": {"start": {"seconds": 60}, "end": {"seconds": 90}}, "effects": false}`.

### Undo groups and batches

Each edit is its own undo step. To make an agent pass one step, give the batch an `undoLabel`:
`command_batch {steps, undoLabel: "Claude zoom pass"}`: every edit of the batch collapses into ONE undo
step with that name (the History panel and `history.list` show it); one Undo takes the whole pass back and
one Redo brings it back. `atomic: true` makes the batch all or nothing: at the first failing step
everything the batch did is taken back (project, selection, playhead; the redo steps from before return)
and the reply has `rolledBack: true` and `failedStep: {index, id, error}`. `atomic` implies stopping at the
failure. Files already written (`file.save`, exports, imports into the disk) are not taken back.

The same works across calls, and in `maku-editor-cli run` scripts: `history.beginGroup {label?}` starts a
group, `history.endGroup {revert?}` ends it: the edits since become one undo step called `label` (without a
label they stay separate steps, which is how `atomic` alone works), or with `revert: true` are all taken
back. Groups nest: an inner group with a label is one step, and the outer label wins for the whole; an
`endGroup` with no open group is an error. While a group is open the undo history keeps every step, so a
group should be closed; a group whose start has left the history (an Undo past it, `history.clear`, another
project opened) cannot be reverted and collapses nothing.

There is no limit on the number of steps in a `command_batch` call: this server does not cut
batches at 100 (a limit of that size comes from the client or its tool-call size, not from Maku). A
batch of thousands of steps works, one engine call per step; use `undoLabel` so it stays one undo step.

### Time bases of keyframes

`effects.setKeys` (and `effects.setKeyframe` / `effects.setInterpolation`, which name a key by `mediaTime`) read the
keyframe time as **source-media time** in `mediaTime` (the same time `sequence_inspect` shows as
`keys[].time`), not as a time from the start of the clip: for a clip whose `sourceIn` is not 0, a key at
the clip's first frame has `mediaTime == sourceIn`. In `effects.setKeys` every key may use `clipTime`
instead (also `clipSeconds`, `clipFrame`): ticks from the clip's start on the timeline, converted to
media time by the command (speed, reverse and frame holds included). A key takes one of the two. The
two give the same key:
`{"clip": 7, "param": "scale", "keys": [{"clipTime": 254016000000, "value": 120}]}` and
`{"clip": 7, "param": "scale", "keys": [{"mediaTime": <sourceIn + 254016000000>, "value": 120}]}` (speed 1).

### Names

Agent JSON uses camelCase (`sourceIn`, `clip`, `keys`, `interpolation`); the `.fcproj` file uses snake_case
(`source_in`, `id`, `keyframes`, `interp`) and does not change. [agent-schema.md](agent-schema.md) maps
each name between the two, with units. `effects.setKeys` accepts `keyframes`, `interp`, `id` and a key's
`time` as aliases, `timeline.place` accepts `source_in`.

### Editing primitives: punch-in, fonts, chapter list

Three commands replace long hand-written sequences. Run them with `command_run`.

**`motion.punchIn`** pushes in on clips with a handful of eased keys instead of a key every few
frames. It writes Motion Scale keys at the start and end of the move (and of the move back out),
plus Position keys that make `point` stay at the same place in the frame while the picture grows;
a centred point needs no Position keys. At most 4 keys per property per clip, one undo step for all
clips. Times are seconds from each clip's start; `scale` is a factor on the clip's current Scale.
`easeIn` is the curve of the zoom in, `easeOut` of the zoom back out; each is `"linear"`,
`"easeIn"`, `"easeOut"`, `"easeInOut"` (default) or a cubic-bezier `[x1, y1, x2, y2]` (CSS order).
Keys already inside the move are replaced. Reversed clips and audio clips are skipped and listed
under `skipped`.

```json
{"command":"motion.punchIn","params":{"clips":[41,42,43],"point":{"x":0.62,"y":0.4},"scale":1.3,
 "at":0,"duration":0.4,"out":true,"hold":1.5,"easeIn":"easeOut","easeOut":[0.4,0,0.2,1]}}
```

A single segment between existing keys can also be reshaped with `keyframes.setEasing`.

**`fonts.list`** lists the font families the text and caption renderers can use. Each entry has
`family`, `styles`, `weights`, `source` (`bundled`, `craftFonts` from `CRAFT_FONTS_DIR`, `system` or
`user`), `path` for font files on disk, and per-style `faces`. `query` filters by part of the name;
`system:false` skips scanning the system folders.

```json
{"command":"fonts.list","params":{"query":"dm sans","system":false}}
```

**`markers.exportChapters`** returns (and with `path`, writes) the chapter list as `0:00 Title` lines
(`M:SS`, and `H:MM:SS` from one hour on). It uses the markers of kind Chapter; with none, every
marker that has a name (`markerKind` picks another kind, or `any`). Lines are sorted by time. If the
first chapter is not at 0:00 the result carries a warning rather than inventing one; `startTitle`
adds a 0:00 line. The Markers menu has Export Chapter List….

```json
{"command":"markers.exportChapters","params":{"path":"C:/out/chapters.txt","startTitle":"Intro"}}
```

### Render and export for review copies

- **Which sequence.** `file.exportMedia`, `export.queue.add` (`sequence`, and `sequences` for several),
  `export.resolve`, `export.quick`, the MCP `render_frame` / `render_preview` and `maku-editor-cli export` /
  `render` (`--sequence`) take an id or a name. The sequence is rendered where it is: the project, its
  dirty flag and the active sequence stay as they were. A name matches exactly, else ignoring case; a
  name several sequences carry, or none, is an error that lists the candidates.
- **Encoder options** (JSON params and CLI): `height` / `--height n` (picture height; the width follows
  the sequence's aspect, both even; not with `scale`), `fps` / `--fps n` (frame-rate conversion),
  `bitrate` / `--bitrate 2M|2500k|bits per second`, `crf` / `--crf 0-51`, and `quality` /
  `--quality 0-100`: give one of those three. For H.264 `quality` selects constant quality
  (CRF = 51 - 0.36 x quality, so 90 is CRF 18.6, 100 is CRF 15). Before this, `quality` only reached
  JPEG and Motion-JPEG: an H.264 export always used the 20 Mbps default (59 minutes at 540p: 8.9 GB).
  H.265 and AV1 have no constant-quality mode: `quality` / `crf` are an error there, use `bitrate`.
  `faststart` / `--faststart` / `--no-faststart` puts the index (`moov`) before the media; MP4 does by
  default, QuickTime does only when asked.
- **Settings the export cannot use** (`bitrate` on ProRes, `quality` on a format without one, `height`
  on an audio export, `faststart` outside MP4/QuickTime, ...) come back in `warnings`, and the CLI
  prints them on stderr. Which encoder ran, and why a hardware encoder declined, is in the result's
  `encoder` and `warnings`. Software H.264 and NVENC honour bitrate and constant quality; AMD AMF and
  VideoToolbox honour bitrate and decline constant quality, so the software encoder runs and says so.
- **Review proxy.** The built-in preset `Review proxy (540p)` (short name `review`): H.264, 540 lines,
  30 fps, VBR about 2 Mbps (max 2.5), AAC 128 kbps stereo, faststart. It is in `export --list-presets`
  and the Export screen.
- **CLI progress.** `maku-editor-cli export` follows the export job and prints, to stderr and at most once
  a second, `export 42%  frame 1234/2950  0:12 elapsed  ~0:17 left` (from the job's own counters).
  `--progress json` prints JSON lines on stdout instead: `{"event":"progress","percent":42.0,"done":1234,
  "total":2950,"unit":"frames","elapsedSeconds":12.3,"etaSeconds":17.0,"status":"..."}` (and `item` /
  `items` for `--queue`), a last one at 100 %, then the export's result object as the **last line**, with
  `"event":"result"` added (or `{"event":"error","message":...}` and exit status 1). `--quiet` (or
  `--progress off`) prints no progress; the result is then the usual pretty JSON.

### Long exports: progress and cancellation

`command_run {"id": "file.exportMedia", "params": {…, "wait": true}}` in headless mode blocks until
the file is written. It uses the MCP progress and cancellation utilities, so a client can show
progress and stop it:

- The export runs as the same background job `jobs.list` shows. The session is locked only for short
  polls, so other requests (`ping`, `doc_inspect`, `jobs.list`, …) are answered while it encodes.
- `file.exportMedia` with `wait: true`, an export job in `jobs.list` and each `export.queue.list`
  item carry `offlineMedia`: the offline items the export drew the placeholder for (see §2b), `[]`
  when none. The export itself still succeeds; deciding what to do about it is up to the caller.
- Every job in `jobs.list`, and every encoding item of `export.queue.list`, carries `etaSeconds`: the
  time left at the job's speed over the last 15 seconds, measured between the batches of frames it
  finishes and counting down in between, `null` until a second of progress has been measured (a
  loudness pass, a seek) and once it is done. The app shows it as `37% · 2:05 left` in the status
  bar, the Export queue and the Progress panel, each refreshed once a second.
- With `"_meta": {"progressToken": T}` on the `tools/call`, the server sends
  `notifications/progress` `{progressToken: T, progress: <frames done>, total: <frames>, message:
  <job status>}` at most every 100 ms while frames advance. Without a token it sends none.
- `notifications/cancelled` for the request stops the encode at the next batch (`jobs.cancel`),
  deletes the partial output (the movie, or the frames and caption sidecar written so far, and no
  other export's files beside them) and sends no response, as the MCP cancellation utility asks.
- Without `wait` the command returns `{job, path, poll: "jobs.list", cancel: "jobs.cancel"}` at
  once: poll `jobs.list` for the job's `progress`, `etaSeconds`, `finished` and `result`, and stop it
  with `jobs.cancel` (`export.queue.list` lists the Export Queue only, not direct exports, #1544). Other exports (`file.exportFrame`, interchange formats, …) finish quickly and
  ignore the token.
- An image sequence (PNG, TIFF, DPX, ... stills) never writes the path it is given: `a.png` becomes
  `a000.png`, `a001.png` and so on. `file.exportMedia`, `export.quick` and the job's `result` then
  name the first still as `path`, the name `file.import` takes for the sequence, and the two commands
  add `lastPath`, the last still, and `basePath`, the name the stills are numbered from (a cancelled
  long export's clean-up removes only the stills numbered from `basePath` with the digits of
  `lastPath`, up to it). `maku-editor-cli export` prints the first and the last.
- `file.exportMedia`, `export.quick`, `export.resolve` and `export.queue.add` also return `warnings` (an array of
  strings, empty when none). If the default or explicitly selected In/Out range covers one
  sequence frame and at least one mark is set, the warning suggests `range: "entire"` (#3364).
  The export still succeeds, including with `wait: true` over MCP or the bridge. Explicit custom,
  work-area and entire-sequence ranges are unchanged and do not warn. Queue additions collect
  warnings from the newly added ranges. `maku-editor-cli export` (including `--queue`)
  also prints the warning on stderr and suggests `--range entire`; the warning does not change
  the exit status. Frame counts here use the sequence rate, even when the export rate differs.
- A finished export's `result` (`file.exportMedia` with `wait: true`, its job in `jobs.list`, each
  finished item of `export.queue.list` and `export.queue.add`) names the video encoder that ran in `encoder`: `"NVENC"` or `"VideoToolbox"`, or `"software"` for
  FilmCraft's own (absent for audio, image sequences and GIF). `hardwareEncoding: "auto"` asks for
  a hardware encoder but does not promise one: when it declines the export (two-pass VBR, HDR, MXF,
  no driver…) the software encoder runs, and `result.warnings` says so with the reason when there is
  one, e.g. `hardware encoding declined (NVENC: two-pass VBR); the software H.264 encoder ran`. The
  app logs the same line as a warning and shows it in Events after the job's "Finished" line, and
  `maku-editor-cli export` (with or without `--queue`) prints it on stderr.
- Bridge mode works the same way: the export runs as an app job (the app stays responsive and shows
  "Exporting… NN%" in its status bar) and the call returns when it is written, however long it
  takes. `maku-editor-cli --bridge … exec file.exportMedia … wait=true` blocks the same way.

## 2. Control channel

`filmcraft --control 9886` (or `FILMCRAFT_CONTROL_PORT=9886`) listens on `127.0.0.1` only. Send one
JSON request per line and get one JSON reply per line. Set a fresh `FILMCRAFT_CONTROL_TOKEN` for the
desktop session as above; the CLI / MCP bridge must inherit the same variable. Raw requests must
include it as `token` on every line (replace the placeholders below). If the listener could not
start (port already bound, missing token), `ui.inspect` reports it under `control`; a bridge that
reaches another program's server names that instead of a parse error. Full setup and method table:
[control-protocol.md](control-protocol.md).

```jsonc
{"id":1,"token":"<FILMCRAFT_CONTROL_TOKEN>","method":"engine.commands"}
{"id":2,"token":"<FILMCRAFT_CONTROL_TOKEN>","method":"engine.execute","params":{"command":"file.openDemoProject"}}
{"id":3,"token":"<FILMCRAFT_CONTROL_TOKEN>","method":"engine.execute","params":{"command":"playhead.set","params":{"seconds":2}}}
{"id":4,"token":"<FILMCRAFT_CONTROL_TOKEN>","method":"engine.execute","params":{"command":"sequence.addEdit"}}
{"id":5,"token":"<FILMCRAFT_CONTROL_TOKEN>","method":"engine.execute","params":{"command":"effects.apply","params":{"effect":"Gaussian Blur"}}}
{"id":6,"token":"<FILMCRAFT_CONTROL_TOKEN>","method":"ui.elements","params":{"prefix":"tools."}}
{"id":7,"token":"<FILMCRAFT_CONTROL_TOKEN>","method":"ui.click","params":{"id":"tools.Razor"}}
{"id":8,"token":"<FILMCRAFT_CONTROL_TOKEN>","method":"ui.key","params":{"key":"Cmd+Z"}}
{"id":9,"token":"<FILMCRAFT_CONTROL_TOKEN>","method":"ui.screenshot","params":{"path":"/tmp/timeline.png","panel":"Timeline"}}
```

Replies look like `{"id":4,"ok":true,"result":{"cuts":2}}` or `{"id":7,"ok":false,"error":"…"}`.
Minimal client:

```python
import json, os, socket
s = socket.create_connection(("127.0.0.1", 9886)); f = s.makefile("rw")
def call(method, **params):
    f.write(json.dumps({"id": 1, "token": os.environ["FILMCRAFT_CONTROL_TOKEN"], "method": method, "params": params}) + "\n"); f.flush()
    return json.loads(f.readline())
print(call("engine.execute", command="sequence.inspect"))
```

Notes:

- Time is in ticks (254 016 000 000 per second). Commands also accept `seconds`, `frame` or
  `timecode`.
- A track parameter (`track`, `audioTrack`) is a track id or a name such as `"V1"` / `"A2"`.
  Leaving it out picks the command's default track; naming a track the sequence does not have is
  an "invalid parameters" error, never a different track.
  In `timeline.place`, `track` is where the picture goes and `audioTrack` where the sound goes;
  an audio track given as `track` places the sound alone, on that track.
  The clip lands on the frame grid: its start and its end (`time + duration`) each snap to the
  nearest frame.
- `sequence.inspect` reports `durationFrames` as the number of frames export renders: a sequence
  that ends partway through a frame counts that frame.
- `engine.execute` also runs UI-only commands (`tool.razor`, `playback.toggle`,
  `window.workspace.color`, `window.panel.<name>`).
- A command that works on the selection is disabled ("no clips selected", "select a clip in the
  Project panel") until something is selected, unless the call names its targets under a key the
  command documents (`clips` / `clip` for timeline clips, `items` / `item` for project items):
  `clip.replaceFromBin {"clips":[12],"item":4}` runs with nothing selected and leaves the
  selection alone. Only the selection condition is answered by the named targets; every other
  one (an open sequence, a filled clipboard, the right kind of clip) still applies, and ids of
  nothing do not count. `command_list` / `engine.commands` keep reporting the selection's state.
- Element ids come from the previous frame. If an element is missing right after a layout change,
  the app retries on later frames before giving up.
- `timeline.move` takes linked partners along while Linked Selection is on: moving a picture
  clip moves its sound by the same offset (pass `"linked": false` to move only the listed clips).
  It returns `{"moved": [ids]}`, every clip that moved.
- Without a window, `maku-editor-cli run script.jsonl` (lines of `{"id":"…","params":{…}}`) runs the
  same commands headlessly. See §2b for the rest of the CLI.

## 2b. Command-line interface

Every command is also one shell call away. Options go anywhere; output is JSON; exit status is 0 on
success, 1 when a command fails and 2 on a usage error. `maku-editor-cli help`, `maku-editor-cli --help`
and `maku-editor-cli -h` print the reference and exit successfully.
If the reader of stdout closes the pipe early (`maku-editor-cli commands | head`), the CLI drops the rest
of its output but still finishes the work, saves included, and the exit status still reports
failures; any other stdout write error is reported and makes the status 1.

```sh
maku-editor-cli commands razor                     # find ids (add --json for machine output)
maku-editor-cli describe timeline.razor            # one command: menu, shortcut, params, enabled now
maku-editor-cli --demo inspect sequence            # project / sequence as JSON
maku-editor-cli --project p.fcproj --save exec timeline.razor seconds=3.5
maku-editor-cli --project p.fcproj exec effects.apply '{"effect":"Gaussian Blur"}'
maku-editor-cli --project p.fcproj exec markers.exportCsv path=review.csv
maku-editor-cli --project p.fcproj --save import a.mov b.wav
maku-editor-cli --project p.fcproj export out.mp4  # format from the extension; waits for the job
maku-editor-cli --project p.fcproj export out --preset "YouTube 1080p Full HD" --start 0 --end 10
maku-editor-cli export --list-presets prores       # built-in + user presets (--data-dir for another library)
maku-editor-cli --project p.fcproj export short.mp4 --sequence "Short 1" --preset review   # one sequence, small review copy
maku-editor-cli --project p.fcproj export out.mp4 --height 540 --fps 30 --bitrate 2M --progress json
maku-editor-cli --project p.fcproj exec export.queue.add preset="Apple ProRes 422 HQ" path=renders/ start=true wait=true
echo '{"id":"file.newBin","params":{"name":"Selects"}}' | maku-editor-cli --project p.fcproj --save run -
maku-editor-cli --bridge 127.0.0.1:9886 exec window.workspace.color   # the running app
```

`key=value` values are parsed as JSON when they can be (`3.5`, `true`, `[1,2]`), otherwise taken as
strings; dotted keys nest (`color.r=1`). `run` prints one JSON line per command
(`{"line","id","ok","result"|"error"}`) and stops at the first failure unless `--keep-going`.
`--save` writes back to `--project`; `--save-as path` writes elsewhere.

Runs that save over the project they opened take turns, so parallel scripts don't lose edits. Each
holds an OS lock on `.<name>.lock` next to the project from before it reads the file until it exits;
the next one says so on stderr, waits, and then edits what the first one saved. A crash releases the
lock, and the empty file left behind is harmless. Only these CLI runs take the lock: the desktop app,
`mcp`, and a `file.save` line in a script run without `--save` don't. OS locks can also be unreliable
over network shares and synced folders. If the lock can't be taken, the run warns on stderr and
saves anyway.

Media that is offline when it is needed (the file is missing, was made offline, or can't be read)
renders as the "media not found" placeholder. `export` and `render` then name each such item on
stderr (`item 8 a.mp4 (missing): /path/a.mp4`) and exit 1 after writing the output, so a moved or
unmounted media folder doesn't pass as a good render. `--allow-offline` accepts the placeholder
frames: the warning stays and the exit status is 0. The export result lists the same items as
`offlineMedia` (`[{item, name, path, status, error}]`, `status` as in `media.status`: `missing`,
`offline` or `unreadable`), and `[]` when every clip it drew was online; check before exporting with
`exec media.status` or `exec media.findMissing`.

`markers.exportCsv {path}` exports all markers in the active sequence, including colours hidden
in the UI and markers outside In/Out, sorted by start then id. The UTF-8 CSV has a header and CRLF
records; quotes, commas and embedded newlines are escaped. Columns are Sequence, Marker ID, Name,
Comment, Kind, Color, Start Timecode, End Timecode, Duration Frames, Start Ticks, Duration Ticks,
Frame Rate (exact numerator/denominator), Author, and URL. Custom colors use canonical `#RRGGBB`;
preset Color uses the user's display label from Settings ▸ Labels. Timecodes include the sequence's start timecode and
drop-frame setting; End is exclusive, and a point marker's End equals Start. Duration Frames is
rounded down; tick columns preserve sub-frame timing (254016000000 ticks per second).
An empty sequence writes just the header. User text starting with a spreadsheet formula character
(`=`, `+`, `-`, `@`, including after whitespace) gets a leading apostrophe in the exported cell.
The export leaves the project, dirty flag and undo history untouched, works with locked tracks,
and uses the host's file service (atomic
on desktop, a download on web). It exports sequence markers only, not clip/source markers;
reports are limited to 100000 markers and a conservative 16 MiB output budget. Invalid timing or a
failed write reports an error. The menu opens the normal save dialog; cancelling writes nothing.

## 3. Verifying UI work

For any UI change, look at the result:

1. `cargo run --release -p filmcraft -- --control 9886`
2. Drive the feature through the control channel or the MCP bridge: commands, then clicks and drags
   by automation id.
3. Assert on `ui.inspect`, `ui.elements` and `sequence.inspect`.
4. Take `ui.screenshot` (the whole window and the panel you changed) and open the PNG.

Screenshots you commit must follow [standards/clean-room.md](https://github.com/storytold/craft-contrib/blob/main/standards/clean-room.md): FilmCraft only, openly licensed
media, sidecar and `ATTRIBUTION.md` entry.

## 2c. Captions: per-cue style, speakers, shadow, word highlight

A caption track has one style (`captions.setStyle`). Maku layers more on top of it, all through
commands, so one track is enough for a whole interview.

**Speakers and per-speaker colour.** A cue carries an optional `speaker`. The track keeps a
speaker-to-colour map; a cue whose speaker is in the map is drawn in that colour.

```json
{"command": "captions.setSpeakerColors", "params": {"track": "C1", "colors": {"Ann": "#ff8fa3", "Bob": "#7fd1ff"}}}
{"command": "captions.setCueStyle", "params": {"captions": [12, 13, 15], "speaker": "Ann"}}
```

`colors` merges into the map (`null` removes a speaker, `"replace": true` starts over). The
`speaker` of many cues is set in one call, and one call is one undo step. Per-cue values in one call
use `items`:

```json
{"command": "captions.setCueStyle", "params": {"items": [
  {"caption": 12, "speaker": "Ann"},
  {"caption": 14, "speaker": "Bob", "style": {"color": "#ffffff", "backgroundColor": "#00000099"}}
]}}
```

**Per-cue style override.** `style` holds any of `color`, `backgroundColor`, `background`, `font`,
`fontStyle` (alias `weight`: `Bold`, `Regular`…), `sizeScale` (multiplies the track size),
`anchor`, `align` and `margin` (position). It merges into the cue's existing override; `null` for a
field clears it, `"style": null` removes the whole override, and `"replace": true` inside `style`
replaces it. Order of precedence: cue override, then speaker colour, then track style. Text,
speaker, override and word times show in `captions.list` (`styleOverride`, `speaker`, `wordTimes`).

**Drop shadow.** Off by default. `captions.setShadow` (or `shadow` inside `captions.setStyle`):

```json
{"command": "captions.setShadow", "params": {"track": "C1", "enabled": true, "color": "#000000", "opacity": 0.7, "offsetX": 3, "offsetY": 3, "blur": 4}}
```

Offsets and blur are pixels in a 1080-line frame and scale with the frame; `blur` is the softness
radius. The shadow is rendered by the same code for the Program monitor, frame export and movie
export. Only a text-sized region is blurred.

**Word highlight.** Off by default. The word being spoken is drawn in the highlight colour, and
optionally on a box:

```json
{"command": "captions.setWordHighlight", "params": {"track": "C1", "enabled": true, "color": "#ffd60a", "box": false}}
```

Word times come from the transcript when the cues were made with `transcript.createCaptions`.
For any other cue, give them with `captions.setWordTimes` (sequence ticks, or `startSeconds` /
`endSeconds`; one entry per word of the caption text, in order; `"words": null` clears them):

```json
{"command": "captions.setWordTimes", "params": {"items": [
  {"caption": 12, "words": [{"start": 254016000000, "end": 381024000000}, {"start": 381024000000, "end": 508032000000}]}
]}}
```

A cue without word times, or with a different number of entries than words, spreads its words over
the cue by character count (the Captions panel says so on the "Word highlight" control, and the
command reply names mismatched cues). Word times are stored relative to the cue, so moving the cue
keeps them; editing the text, splitting or merging clears them.

**Where it shows.** Per-cue style, speaker colour, shadow and word highlight are render-only: the
Program monitor and every export that burns captions in show them. Caption files (SRT, WebVTT, SCC,
MCC, EBU STL, TTML) carry no per-cue style from Maku: the speaker is written where the format has a
voice field (WebVTT `<v>`), the colours, shadow and highlight are not. Projects saved before these
fields load unchanged and render as before.

In the Captions panel the style strip has "Shadow" and "Word highlight" controls, and the
Properties panel of a selected caption has a "This caption's style" section (speaker, colour, size
scale, "Use track style").

# Part 2: developing FilmCraft

## 4. Orientation, in this order

1. [AGENTS.md](../AGENTS.md): the shared rules and the facts about this repository.
2. [contributing.md](contributing.md): setup, checks and commits.
3. [ROADMAP.md](../ROADMAP.md) for the summary, then [gaps.md](gaps.md) (the ranked shortfalls) first,
   [target-app-parity.md](target-app-parity.md) and [roadmap.md](roadmap.md) (milestones, current focus).
4. [architecture.md](architecture.md), then the README and tests of the crate you'll touch.
5. [contributing.md](contributing.md) (how to add things, gates) and [testing.md](testing.md).

Maintainers also keep a local planning folder, `plan/`. It is gitignored and not in the repository,
and holds the task-level plan, the status file and behaviour reference notes. If you don't have it,
everything you need to contribute is in the public docs above. Ask a maintainer for a task id.

## 5. Autonomous work loop

1. **Orient.** Pick the next task: the next unchecked task in the maintainer status file, or an open
   [gaps.md](gaps.md) entry. Prefer those gaps (stability, `.prproj`, camera media, measurement,
   hardware, Windows/Linux) over adding more checklist items. Read the relevant
   architecture section and crate README.
2. **Plan tests first.** Write down the acceptance test before writing code.
3. **Implement and test.**
4. **Verify.** Run the checks for the crates you changed (contributing.md §3). For UI work, run the app with `--control`, drive it
   and look at the screenshots (§3).
5. **Record.** Update the crate README (behaviour decisions, test results, limitations) and
   the progress docs when a milestone moves (ROADMAP.md, docs/roadmap.md, the relevant parity doc
   and gaps.md, with their timestamps). Commit as `M<n>.<k>: …`, then move on to the next task.

For parallel agents, use one git worktree and one `CARGO_TARGET_DIR` per agent, and keep each crate
with one owner ([contributing.md §5](contributing.md#5-parallel-work-several-agents-or-worktrees)).

## 6. Decision rules

Don't block on choices you can make yourself:

- **Behaviour.** Match the publicly documented and observable behaviour of professional editors
  (help pages, published shortcut lists, using the app). Never inspect application internals
  ([standards/clean-room.md](https://github.com/storytold/craft-contrib/blob/main/standards/clean-room.md)). If behaviour is undocumented, choose what editors most commonly
  expect and record the choice in the crate README.
- **Ask a human only about:**
  - licences outside the allowlist;
  - spending money;
  - publishing or pushing;
  - personal data;
  - destructive git operations;
  - anything AGENTS.md leaves unclear ("when in doubt, leave it out").

## 7. Definition of Done

A feature is done when:

- [ ] its command(s) are registered with label, menu path, shortcut (if any) and a parameter doc;
- [ ] tests cover its behaviour per [testing.md](https://github.com/storytold/craft-contrib/blob/main/standards/testing.md), including undo/redo and the disabled case where they apply;
- [ ] the UI is wired: menu, panel control and shortcut;
- [ ] every new interactive widget has an automation id;
- [ ] you have driven it through the control channel and reviewed a screenshot;
- [ ] the checks for the crates you changed pass, and new assets have sidecars;
- [ ] the crate README and the progress docs (ROADMAP.md, docs/gaps.md, the parity docs) are updated where relevant;
- [ ] it is committed with its task id.

### Reporting progress honestly

ROADMAP.md and [target-app-parity.md](target-app-parity.md) keep two numbers: **feature breadth**
(does it exist?) and **ready for real work** (does it hold up?). When you update either:

- say how a number was obtained: *measured* (a test, a diff, a benchmark you ran) or *estimated*;
- count an approximation, a stub or a partly wired setting as such, never as done;
- record known bugs and limitations in the crate README and [gaps.md](gaps.md), not only
  what works;
- benchmarks state the machine, the load average and before/after on the same build;
- don't raise a percentage without evidence a reviewer can rerun.

### Marker authors and custom colors

`markers.add`, the range/chapter/Flash Cue marker commands, and `markers.edit` accept
`author` (text, at most 1024 UTF-8 bytes without control characters) and `color` (an
existing label name or six hex digits, optionally prefixed with `#`). Commands and CSV
report custom colors as uppercase `#RRGGBB`. Omitting either property while editing
preserves it; `author: null` also preserves the author, `author: ""` clears attribution,
and choosing a preset clears custom color.
The source-target variants of Add/Edit accept the same properties. Inspect reports
include `author` and the effective `color`.

`markers.edit` also accepts `kind:"comment|chapter|segmentation|webLink|flashCue"`.
The editor's visible Type radio group (`markerProperties.kind`, with choices
`markerProperties.kind.<kind>`) applies type changes with the other fields in one Undo
step. The compact form follows Name, Author, Time/Duration, Notes, then grouped Color
and vertical Type choices. The editor offers Comment, Chapter, Segmentation and Web Link;
existing legacy marker types are retained unless explicitly changed. A narrow action
column uses centered buttons; small windows move actions below the scrolling form.
It retains the same sequence/source owner.
Notes scroll within a bounded field. Time and Duration accept only digits and colons
in `HH:MM:SS:FF` form (three frame digits at 100 fps or higher); Done remains disabled for incomplete or invalid timecodes.
Unchecked Duration ignores its draft value and saves a point marker with zero duration.
Text fields use normal text editing shortcuts and their own Undo/Redo history.

Previous/Next (`markerProperties.previous`, `markerProperties.next`) save valid changes
to the current marker as one Undo step, then open its neighbour in chronological order
with marker ID breaking time ties. Navigation stays in the original sequence/source view,
even if another is opened. Unchanged navigation adds no Undo step; invalid drafts remain
open without moving or changing the project. Ends disable the corresponding button.
Cancel discards only the current draft; edits saved by earlier navigation remain undoable.
These controls change the editor, without redirecting another sequence/source playhead.

Web Link markers show a separate URL field (`markerProperties.url`) and an explicit
Open Link button (`markerProperties.openLink`). Notes remain independent. `markers.edit`
accepts `url` (an absolute HTTP(S) address, up to 8192 UTF-8 bytes, no control characters
or embedded credentials); an empty string clears it and omission/null retains it.
The URL is retained across type changes. Opening uses the existing browser service
and never occurs during playback, seeking, project load or Undo/Redo. URLs survive
project/OTIO round trips and appear in a separate CSV column; other interchange formats
report URL loss. Imported addresses are checked again before opening.

`colors.addCustom {color:"#RRGGBB"}` saves a reusable project-local marker/clip swatch (maximum 64). Duplicate colors are no-ops. Palette additions are independently undoable from marker edits.
Interchange imports fill missing names on existing swatches while preserving target names,
even when the palette is full. Formats that cannot retain the saved palette warn about its
loss even if none of its colors are assigned; FilmCraft projects and OTIO retain it.
An OTIO collection unions its timelines' saved palettes in encounter order, preserving the
first valid name and filling missing names for retained colors. Empty later palettes do
not clear earlier colors. Colors beyond the project's 64-entry limit produce a warning.

`edit.label` also accepts a hex `label` and `saveColor:true` to save and apply a custom clip color atomically. Markers and clips share the unchanged sixteen clip presets; Red, Orange, Cyan and Pink are aliases for Rose, Mango, Teal and Magenta.

Adding a marker stays immediate and does not open an editor. The dialogs described here are
marker editing controls, opened explicitly for an existing marker.
If a command changes or removes that marker while its editor is open, the editor and its
native color session close with a status message; reopen it to edit the current values.
Changes to other markers do not discard the draft.

Range markers split their flag vertically, placing the left half at the start and the right
half at the end in the Timeline, Source, and Program rulers. Both ends retain the marker's
identity for editing; `timeline.markerEnd.<id>`, `source.markerEnd.<id>`, and
`program.markerEnd.<id>` expose the end flags to automation. Point markers keep their whole flag.

On macOS, custom marker/clip colors and project-palette edits open the system Color panel.
Its live selection updates only the draft; FilmCraft's Add/Save/Apply and Cancel actions keep
ownership of project changes and Undo. Closing the Color panel retains the draft without applying
it. Colors are converted to opaque sRGB `#RRGGBB`; typed hex values update the open panel.
Preset swatches and named project colors remain in FilmCraft. Other hosts, headless automation,
and native-picker failures reuse egui's established opaque color picker with FilmCraft's hex field.
The `*.native` automation control reopens the system panel; `*.hex` remains available on either path. Switching projects or leaving
the draft closes its native panel, and an older draft cannot redirect or close a newer picker.
While the native Color panel has keyboard focus, its Edit menu uses AppKit's normal text actions
for Copy/Paste, Select All, and Undo/Redo. FilmCraft's Edit menu returns when its main window
regains focus. Temporary panel hiding during app deactivation does not discard the color draft.

This host picker is scoped to marker colors, clip labels, and project palette editing. Existing
text, graphics, effect, transition, and settings color controls retain their established behavior.
The label editor stores opaque sRGB bytes; it does not reinterpret floating-point effect colors,
HDR values, or alpha. The fallback shares egui's picker implementation with those controls,
without replacing their command or color-format semantics.
