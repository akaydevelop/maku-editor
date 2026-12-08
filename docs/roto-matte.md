# Roto Matte and SAM 2.1

Roto Matte (Effects ▸ Maku Effects ▸ Keying) cuts an object out of a clip from a few strokes
painted on the Program Monitor: **+ FG** on the object, **− BG** on what is not, **Refine** over
hair and soft edges. **Fwd >>** and **<< Back** carry the matte through the clip.

## Two ways to segment

| | Classic colour matte | SAM 2.1 |
|---|---|---|
| How | colour clusters from the strokes, diffusion, guided filter; optical flow to propagate | Meta's Segment Anything 2.1 (Hiera-Tiny) finds the object the strokes point at; each next frame is segmented from the previous frame's matte (a box around it and points deep inside it) plus any strokes painted there |
| Good at | flat, distinct colours | objects that share colours with the background (anime and VTuber art, skin on skin tones, black on black) |
| Needs | nothing | the `maku-sam2` helper next to the editor and a one-time 155 MB download |
| Speed | instant | ~0.25 s per frame on an RTX 4060 (Windows, Direct3D 12), ~1.4–2 s on the CPU |

Effect Controls shows which one is in use on the third Roto Matte row. **Get SAM 2.1** asks before
it downloads (size, source, licence) and then fetches the pinned files into
`<data dir>/models/sam2.1-hiera-tiny/`, each checked against its SHA-256. From then on new mattes
use SAM 2.1; mattes cached before the download are made again.

The classic matte stays the fallback: in builds without the helper, before the download, and when
the helper fails twice in a session (the row says so; hover it for the reason).

## The helper process

SAM 2.1 runs in `maku-sam2` (crate `filmcraft-segment`, feature `sam2`), which links ONNX Runtime
with its WebGPU execution provider (Dawn: Direct3D 12 on Windows, Vulkan on Linux) and falls back
to the CPU provider. The editor starts it on first use and talks to it over pipes
(`filmcraft_segment::protocol`). Keeping it out of process means:

- the editor keeps its static C runtime and never loads ONNX Runtime, Dawn or a GPU compute driver;
- a GPU driver fault ends the helper, not the editor (the next frame starts a new helper);
- a machine that cannot run the helper (for example an old Visual C++ runtime on Windows) still
  edits normally, with the classic matte, and the row explains why.

When the helper starts on the GPU it first segments a known picture. A software adapter (for
example Mesa's lavapipe on a machine or VM without a GPU driver) or a faulty driver can run the
model and still return a wrong mask without any error, so the helper keeps the GPU only when that
mask is right and came back within 8 seconds; otherwise it reloads on the CPU. On such a machine
the first use takes longer (the test runs once per helper start).

Set `MAKU_SAM2_CPU=1` before starting the editor to keep SAM 2.1 off the GPU.

## Building

```sh
cargo build --release -p filmcraft -p filmcraft-cli -p filmcraft-segment \
  --features filmcraft/sam2,filmcraft-cli/sam2,filmcraft-segment/sam2
```

`maku-sam2` lands next to `maku-editor` with `webgpu_dawn.dll` and `dxcompiler.dll` (Windows) or
`libwebgpu_dawn.so` (Linux); ship them together with the texts in
`packaging/third-party/sam2-helper/`. The prebuilt ONNX Runtime needs MSVC 14.50 or newer
(Visual Studio 2026 Build Tools) to link on Windows, and the helper then needs a current Visual
C++ Redistributable at run time. Building the helper downloads the pinned prebuilt from pyke's CDN.

## Automation

| Command | Does |
|---|---|
| `roto.modelStatus` | `{engine: "sam2"\|"classic", available, installed, device: "GPU"\|"CPU"\|null, error, bytes, missingBytes, model, license, source}` |
| `roto.downloadModel` | starts the download job (`{"wait": true}` blocks); refuses when the build or the helper is missing |
| `roto.addStroke`, `roto.clearStrokes`, `roto.propagate`, `roto.toMask` | as before; they use SAM 2.1 when `engine` is `sam2` |
