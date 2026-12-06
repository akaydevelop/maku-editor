# Agent JSON names

What an agent sees (`sequence_inspect`, command params and replies) and what the `.fcproj` file
stores use different spellings for the same things. **Agent JSON is camelCase; the file format is
snake_case and does not change.** Commands that take clips or keyframes accept the file spellings as
aliases where that is unambiguous (last column); the canonical name wins when both are given.

Time is in ticks everywhere unless a name says otherwise: 254 016 000 000 ticks = 1 second.
Commands that take a time also take `seconds`, `frame` or `timecode` (see `docs/agents.md`).

## Clips (`video[].items[]` / `audio[].items[]`)

| Inspect | File | Meaning | Alias accepted |
|---|---|---|---|
| `clip` | `id` | clip id; what `clip` / `clips` params take | `effects.setKeys`: `id` for `clip` |
| `item` | `item` | project item (media or nested sequence) the clip plays | – |
| `name` | `name` | clip name | – |
| `start` | `start` | position on the timeline, ticks | – |
| `duration` | `duration` | length on the timeline, ticks | – |
| `end` | – | `start + duration` (derived) | – |
| `startFrame`, `durationFrames`, `endFrame` | – | the same in sequence frames (derived) | – |
| `sourceIn` | `source_in` | media time of the first frame shown, ticks | `timeline.place`: `source_in` |
| `sourceOut` | – | media time after the last frame shown (derived from speed and duration) | – |
| `speed`, `reverse`, `maintainPitch` | `speed`, `reverse`, `maintain_pitch` | playback speed (1 = 100 %), direction, pitch kept | – |
| `gainDb` | `gain_db` | clip gain, dB | – |
| `enabled`, `link`, `label` | `enabled`, `link`, `label` | on/off, link partner id, colour label | – |
| `effects[]` | `effects` | effect stack (see below); `effectCount` instead with `effects: false` | – |

## Tracks (`video[]`, `audio[]`)

| Inspect | File | Meaning |
|---|---|---|
| `id` | `id` | track id; `track` params take it, or a name |
| `name` | `name` | the track's own name. Commands and the `tracks` filter also take `"V1"`, `"V2"`, `"A1"` ...: the 1-based position in `video` / `audio` |
| `locked`, `syncLock` | `locked`, `sync_lock` | edit lock, sync lock |
| `enabled`, `muted`, `solo` | `enabled`, `muted`, `solo` | visibility (video) / not muted (audio), mute, solo |
| `label` | `label` | colour label name |
| `items`, `transitions` | `items`, `transitions` | clips, transitions |
| `clipCount` | – | filtered inspect only: the clips on the track before filtering |

## Effects (`effects[]`)

| Inspect | File | Meaning |
|---|---|---|
| `effect` | `effect` | effect id (`motion`, `opacity`, `gaussian_blur` ...); `effect` params take it or the index in the stack |
| `enabled` | `enabled` | effect on/off |
| `masks` | `masks` | inspect: the number of masks; file: the masks |
| `params` | `params` | map of parameter id to parameter |

A parameter in inspect is `{value, json, keyframes, keys}`: `value` is debug text, `json` the value as
JSON, **`keyframes` is the number of keyframes** and `keys` lists them. In the file a parameter is
`{value, keyframes}` where **`keyframes` is the list itself**. Read the list from `keys` in inspect.

## Keyframes (`params.<name>.keys[]`, and the `keys` of `effects.setKeys`)

| Inspect | File | `effects.setKeys` | Meaning |
|---|---|---|---|
| `time` | `time` | `mediaTime` (alias `time`) | **source-media time**, ticks: where in the clip's media the key sits, not relative to the clip |
| – | – | `clipTime` (also `clipSeconds`, `clipFrame`) | ticks from the clip's start on the timeline; the command converts it to media time. One of `mediaTime` / `clipTime` per key, never both |
| `value` / `json` | `value` | `value` | the parameter value |
| `interp` | `interp` | `interpolation` (alias `interp`) | `Linear`, `Bezier`, `AutoBezier`, `ContinuousBezier`, `Hold`, `EaseIn`, `EaseOut`; the command reads it case-insensitively |
| `inInfluence`, `outInfluence` | `in_influence`, `out_influence` | `inInfluence`, `outInfluence` | temporal ease, 0.01 to 1 |

The top-level `keys` of `effects.setKeys` is also accepted as `keyframes`.

`mediaTime` equals `clipTime` plus the clip's `sourceIn` only for a clip at speed 1 that is not reversed;
`clipTime` handles speed, reverse and frame holds, so prefer it unless you already hold media times.

## Markers (`markers[]`)

| Inspect | File | Meaning |
|---|---|---|
| `id` | `id` | marker id (`markers.edit {marker}`) |
| `start`, `duration` | `start`, `duration` | ticks; a marker with duration 0 is a point |
| `kind` | `kind` | `Comment`, `Chapter`, ... |
| `name`, `comment`, `author`, `url` | the same | text fields |
| `color` | `color`, `custom_color` | label name or `#RRGGBB` |

## Captions

`sequence_inspect` does not list captions. A caption is `{id, start, duration, text, speaker, cue_id}`
in the file (`id` is a clip-style id); the `captions.*` commands take `caption` / `captions` ids and
times in ticks, `seconds` or `durationSeconds`.

## Sequence

| Inspect | Meaning |
|---|---|
| `id`, `name` | the sequence's project item |
| `settings` | camelCase, the names `sequence.settings` takes: `width`, `height`, `frameRate {num, den}`, `fps` (number), `sampleRate`, `dropFrame`, `maxRenderQuality`, `color {workingSpace…}` ... (the .fcproj file itself stays snake_case) |
| `duration`, `durationFrames` | length |
| `playhead`, `in`, `out` | playhead and In / Out marks, ticks (`null` when unset) |
| `selection` | selected clip ids |
| `clipCount`, `returned`, `markerCount`, `filter` | only in a filtered reply (`tracks`, `range`, `effects: false`): what the sequence holds, what this reply holds, and the filter that was applied |
