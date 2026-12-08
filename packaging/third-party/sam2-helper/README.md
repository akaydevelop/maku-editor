# Licences shipped with the `maku-sam2` helper

`maku-sam2` (crate `filmcraft-segment`, feature `sam2`) runs SAM 2.1 for Roto Matte. It is the
only binary that links ONNX Runtime; the editor talks to it over pipes. Packages that include the
helper ship these files next to it:

| Component | How it ships | Licence | File |
|---|---|---|---|
| ONNX Runtime 1.28.0 (Microsoft), via the `ort` 2.0.0-rc.13 prebuilt `x86_64-pc-windows-msvc+webgpu` / `x86_64-unknown-linux-gnu+webgpu` packages from pyke (`cdn.pyke.io`, SHA-256 pinned by `ort-sys`) | statically linked into `maku-sam2` | MIT | `ONNXRUNTIME-LICENSE.txt` |
| ONNX Runtime's third-party components | statically linked into `maku-sam2` | see the notices file (Microsoft's file covers every ONNX Runtime build; it lists components this CPU + WebGPU build does not contain, such as Intel MKL and CUDA libraries) | `ONNXRUNTIME-ThirdPartyNotices.txt` (from the `Microsoft.ML.OnnxRuntime` 1.28.0 NuGet package) |
| Dawn (WebGPU implementation, The Dawn & Tint Authors) | `webgpu_dawn.dll` / `libwebgpu_dawn.so` | BSD-3-Clause; Apache-2.0 for its Android and template files; MurmurHash3 public domain | `DAWN-LICENSE.txt` (dawn.googlesource.com `LICENSE`) |
| DirectX Shader Compiler (Microsoft; LLVM-based), Windows only | `dxcompiler.dll` | NCSA, with MIT and BSD-style third-party parts listed in the file (its GPL-2.0 entry covers only `autoconf/config.guess`, a build script that is not in the DLL) | `DXC-LICENSE.txt` |

Not shipped: `dxil.dll` (proprietary Microsoft licence) and DirectML (proprietary). The helper
does not need either: without `dxil.dll` Dawn still compiles shaders with `dxcompiler.dll`, and
without `dxcompiler.dll` the helper runs on the CPU.

Eigen, which ONNX Runtime uses, is MPL-2.0 (standards/licences.md, MPL-2.0). It reaches
`maku-sam2` inside the prebuilt ONNX Runtime, built as ONNX Runtime 1.28.0 builds it; we do not
modify it. Its source is at https://gitlab.com/libeigen/eigen, and ONNX Runtime's build (with any
patch it applies) is in the ONNX Runtime 1.28.0 source release. Only the `maku-sam2` helper ships
it; the editor and CLI do not.

The SAM 2.1 weights are not shipped; the editor downloads them on request (`ATTRIBUTION.md`,
"Downloaded at runtime").
