// FilmCraft GPU effect stage: the standard effects of `filmcraft_render::gpufx::FxOp`, one
// compute pass each, reading the working image (`src`, linear premultiplied RGBA f32) and writing
// the next one (`dst`). The math mirrors `FxOp::apply` (the CPU reference) operation by
// operation; parameters arrive evaluated (keyframes, defaults and clamps applied on the CPU).

struct U {
    i0: vec4<u32>,  // op, width, height, unused
    i1: vec4<u32>,  // integer parameters (box radius, repeat, steps, channel, rect…)
    p0: vec4<f32>,
    p1: vec4<f32>,
    p2: vec4<f32>,
    p3: vec4<f32>,
    p4: vec4<f32>,
    p5: vec4<f32>,
};

@group(0) @binding(0) var<uniform> u: U;
@group(0) @binding(1) var src: texture_2d<f32>;
@group(0) @binding(2) var dst: texture_storage_2d<rgba32float, write>;
// Unsharp Mask: the image before blurring.
@group(0) @binding(3) var aux: texture_2d<f32>;

const OP_BRIGHTNESS_CONTRAST: u32 = 1u;
const OP_PROC_AMP: u32 = 2u;
const OP_TINT: u32 = 3u;
const OP_BLACK_WHITE: u32 = 4u;
const OP_COLOR_BALANCE: u32 = 5u;
const OP_LEAVE_COLOR: u32 = 6u;
const OP_CHANGE_TO_COLOR: u32 = 7u;
const OP_COLOR_PASS: u32 = 8u;
const OP_GAMMA: u32 = 9u;
const OP_LEVELS: u32 = 10u;
const OP_EXTRACT: u32 = 11u;
const OP_INVERT: u32 = 12u;
const OP_INVERT_ALPHA: u32 = 13u;
const OP_POSTERIZE: u32 = 14u;
const OP_ASC_CDL: u32 = 15u;
const OP_CHANNEL_MIX: u32 = 16u;
const OP_COLOR_REPLACE: u32 = 17u;
const OP_ALPHA_ADJUST: u32 = 18u;
const OP_VIGNETTE: u32 = 19u;
const OP_BOX: u32 = 20u;
const OP_DIRECTIONAL: u32 = 22u;
const OP_UNSHARP: u32 = 23u;
const OP_CROP: u32 = 24u;
const OP_RESAMPLE: u32 = 25u;
const OP_HFLIP: u32 = 26u;
const OP_VFLIP: u32 = 27u;
const OP_MIRROR: u32 = 28u;
const OP_OFFSET: u32 = 29u;
const OP_VIDEO_LIMITER: u32 = 30u;
const OP_LUMETRI: u32 = 31u;
const OP_BOKEH_DOWN: u32 = 32u;
const OP_BOKEH_BOOST: u32 = 33u;
const OP_BOKEH: u32 = 34u;
const OP_BOKEH_UP: u32 = 35u;
const OP_THREE_WAY: u32 = 36u;
const OP_MOTION_RESAMPLE: u32 = 37u;
// Mod: effects that were CPU-only
const OP_RGB_SPLIT: u32 = 38u;
const OP_MOSAIC: u32 = 39u;
const OP_NOISE: u32 = 40u;
const OP_WARP: u32 = 41u;
const OP_ALPHA_PLANE: u32 = 42u;
const OP_ALPHA_GLOW: u32 = 43u;
const OP_LENS_FLARE: u32 = 44u;
const OP_GRADIENT: u32 = 45u;
const OP_CHECKERBOARD: u32 = 46u;
const OP_ELLIPSE: u32 = 47u;
const OP_HIGHLIGHTS: u32 = 48u;
const OP_ACC: u32 = 49u;
const OP_GLOW_ADD: u32 = 50u;
const OP_EDGES: u32 = 51u;
const OP_EDGE_FIX: u32 = 52u;
const OP_EDGE_LIGHT: u32 = 53u;
const OP_STREAK: u32 = 54u;
const OP_MAGNIFY: u32 = 55u;
const OP_TURBULENT: u32 = 56u;
const OP_CELL_PATTERN: u32 = 57u;
const OP_LIGHT_LEAKS: u32 = 58u;
const OP_RAYS: u32 = 59u;
const OP_COLOR_EMBOSS: u32 = 60u;
const OP_SHADOW_INIT: u32 = 61u;
const OP_SHADOW_PASS: u32 = 62u;
const OP_SHADOW_SHADE: u32 = 63u;
const OP_SHADOW_COMBINE: u32 = 64u;
const OP_BLOCK_DISSOLVE: u32 = 65u;
const OP_LINEAR_WIPE: u32 = 66u;
const OP_ROUGHEN: u32 = 67u;
const OP_BRUSH_STROKES: u32 = 68u;
const OP_GRADIENT_WIPE: u32 = 69u;
const OP_HOMOGRAPHY: u32 = 70u;
const OP_SHUTTER_AFFINE: u32 = 71u;
const OP_FC_TURBULENCE: u32 = 72u;
const OP_FC_DISPLACE: u32 = 73u;
const OP_FC_GLOW_SRC: u32 = 74u;
const OP_FC_GLOW_FINISH: u32 = 75u;
const OP_MASK_ALPHA: u32 = 76u;

// A box pass's channel mask (i1.w; bit 0 = R … bit 3 = A, 0 = all): blurred channels from `b`,
// the others from the original `o` (Channel Blur blurs each channel by its own radius).
fn box_masked(b: vec4<f32>, o: vec4<f32>) -> vec4<f32> {
    let m = u.i1.w;
    if m == 0u {
        return b;
    }
    return select(o, b, vec4<bool>((m & 1u) != 0u, (m & 2u) != 0u, (m & 4u) != 0u, (m & 8u) != 0u));
}

// ---- Noise's hash (`effects::hash3`) in 64-bit arithmetic on (lo, hi) u32 pairs
fn mul32(a: u32, b: u32) -> vec2<u32> {
    let al = a & 0xffffu; let ah = a >> 16u;
    let bl = b & 0xffffu; let bh = b >> 16u;
    let ll = al * bl; let lh = al * bh; let hl = ah * bl; let hh = ah * bh;
    let mid = (ll >> 16u) + (lh & 0xffffu) + (hl & 0xffffu);
    return vec2((ll & 0xffffu) | (mid << 16u), hh + (lh >> 16u) + (hl >> 16u) + (mid >> 16u));
}

fn mul64(a: vec2<u32>, b: vec2<u32>) -> vec2<u32> {
    let p = mul32(a.x, b.x);
    return vec2(p.x, p.y + a.x * b.y + a.y * b.x);
}

// a >> n for 0 < n < 32
fn shr64(a: vec2<u32>, n: u32) -> vec2<u32> {
    return vec2((a.x >> n) | (a.y << (32u - n)), a.y >> n);
}

fn add64(a: vec2<u32>, k: u32) -> vec2<u32> {
    let lo = a.x + k;
    return vec2(lo, a.y + select(0u, 1u, lo < a.x));
}

// ---- `vfx::hash_u`, `noise3` and `fbm` (64-bit values as (lo, hi) u32 pairs)
// `i as u64` for an i32 (sign-extended)
fn i64u(x: i32) -> vec2<u32> {
    return vec2(u32(x), select(0u, 0xffffffffu, x < 0));
}

fn hash_u(x: i32, y: i32, z: i32, seed: vec2<u32>) -> vec2<u32> {
    var h = mul64(i64u(x), vec2(0x7F4A7C15u, 0x9E3779B9u))
        ^ mul64(i64u(y), vec2(0x27D4EB4Fu, 0xC2B2AE3Du))
        ^ mul64(i64u(z), vec2(0x9E3779F9u, 0x165667B1u))
        ^ mul64(seed, vec2(0x165667C5u, 0x27D4EB2Fu));
    h = h ^ shr64(h, 31u);
    h = mul64(h, vec2(0x1CE4E5B9u, 0xBF58476Du));
    h = h ^ shr64(h, 29u);
    h = mul64(h, vec2(0x133111EBu, 0x94D049BBu));
    return h ^ vec2(h.y, 0u);
}

// `hash01`: the top 24 bits over 2^24
fn hash01_u(x: i32, y: i32, z: i32, seed: vec2<u32>) -> f32 {
    return f32(hash_u(x, y, z, seed).y >> 8u) / 16777216.0;
}

fn fade5(t: f32) -> f32 {
    return t * t * t * (t * (t * 6.0 - 15.0) + 10.0);
}

fn grad3(h: vec2<u32>, x: f32, y: f32, z: f32) -> f32 {
    // the 64-bit value mod 12, with 2^32 ≡ 4 (mod 12)
    switch ((h.y % 12u) * 4u + h.x % 12u) % 12u {
        case 0u: { return x + y; }
        case 1u: { return -x + y; }
        case 2u: { return x - y; }
        case 3u: { return -x - y; }
        case 4u: { return x + z; }
        case 5u: { return -x + z; }
        case 6u: { return x - z; }
        case 7u: { return -x - z; }
        case 8u: { return y + z; }
        case 9u: { return -y + z; }
        case 10u: { return y - z; }
        default: { return -y - z; }
    }
}

fn noise3(x: f32, y: f32, z: f32, seed: vec2<u32>) -> f32 {
    let fl = floor(vec3(x, y, z));
    let f = vec3(x, y, z) - fl;
    let i = vec3<i32>(fl);
    let uu = fade5(f.x); let vv = fade5(f.y); let ww = fade5(f.z);
    let g000 = grad3(hash_u(i.x, i.y, i.z, seed), f.x, f.y, f.z);
    let g100 = grad3(hash_u(i.x + 1, i.y, i.z, seed), f.x - 1.0, f.y, f.z);
    let g010 = grad3(hash_u(i.x, i.y + 1, i.z, seed), f.x, f.y - 1.0, f.z);
    let g110 = grad3(hash_u(i.x + 1, i.y + 1, i.z, seed), f.x - 1.0, f.y - 1.0, f.z);
    let g001 = grad3(hash_u(i.x, i.y, i.z + 1, seed), f.x, f.y, f.z - 1.0);
    let g101 = grad3(hash_u(i.x + 1, i.y, i.z + 1, seed), f.x - 1.0, f.y, f.z - 1.0);
    let g011 = grad3(hash_u(i.x, i.y + 1, i.z + 1, seed), f.x, f.y - 1.0, f.z - 1.0);
    let g111 = grad3(hash_u(i.x + 1, i.y + 1, i.z + 1, seed), f.x - 1.0, f.y - 1.0, f.z - 1.0);
    let x00 = g000 + (g100 - g000) * uu;
    let x10 = g010 + (g110 - g010) * uu;
    let x01 = g001 + (g101 - g001) * uu;
    let x11 = g011 + (g111 - g011) * uu;
    let a = x00 + (x10 - x00) * vv;
    let b = x01 + (x11 - x01) * vv;
    return (a + (b - a) * ww) * 0.9;
}

fn fbm(x: f32, y: f32, z: f32, octaves: f32, seed: vec2<u32>) -> f32 {
    let n = clamp(octaves, 1.0, 10.0);
    var sum = 0.0; var amp = 1.0; var freq = 1.0; var norm = 0.0;
    var i = 0u;
    loop {
        if f32(i) >= n {
            break;
        }
        let k = min(n - f32(i), 1.0);
        sum += noise3(x * freq, y * freq, z * freq + f32(i) * 17.13, add64(seed, i)) * amp * k;
        norm += amp * k;
        amp *= 0.5;
        freq *= 2.0;
        i++;
    }
    return sum / max(norm, 1e-6);
}

// `f32::rem_euclid` for m > 0
fn rem_euclid(x: f32, m: f32) -> f32 {
    let r = x - m * trunc(x / m);
    return select(r, r + m, r < 0.0);
}

// `Image::unpremul`
fn unpremul(p: vec4<f32>) -> vec3<f32> {
    if p.a <= 1e-6 {
        return vec3(0.0);
    }
    return p.rgb / p.a;
}

// `vfx::blend_simple`: 1 add, 2 screen, 3 multiply, 4 overlay, else normal
fn blend_simple(mode: u32, b: vec3<f32>, s: vec3<f32>) -> vec3<f32> {
    let bc = min(b, vec3(1.0));
    let sc = min(s, vec3(1.0));
    switch mode {
        case 1u: { return b + s; }
        case 2u: { return 1.0 - (1.0 - bc) * (1.0 - sc); }
        case 3u: { return b * s; }
        case 4u: { return select(1.0 - 2.0 * (1.0 - bc) * (1.0 - sc), 2.0 * b * s, b < vec3(0.5)); }
        default: { return s; }
    }
}

fn size() -> vec2<i32> {
    return vec2<i32>(i32(u.i0.y), i32(u.i0.z));
}

fn ld(p: vec2<i32>) -> vec4<f32> {
    return textureLoad(src, p, 0);
}

// `Image::get_or_clear`
fn ld_or_clear(p: vec2<i32>) -> vec4<f32> {
    let s = size();
    if p.x < 0 || p.y < 0 || p.x >= s.x || p.y >= s.y {
        return vec4(0.0);
    }
    return textureLoad(src, p, 0);
}

// `Image::sample_bilinear`: pixel centres at +0.5, transparent outside.
fn sample_bilinear(x: f32, y: f32) -> vec4<f32> {
    let fx = x - 0.5;
    let fy = y - 0.5;
    let x0 = floor(fx);
    let y0 = floor(fy);
    let tx = fx - x0;
    let ty = fy - y0;
    let i = vec2<i32>(i32(x0), i32(y0));
    let a = ld_or_clear(i);
    let b = ld_or_clear(i + vec2(1, 0));
    let c = ld_or_clear(i + vec2(0, 1));
    let d = ld_or_clear(i + vec2(1, 1));
    let top = a + (b - a) * tx;
    let bot = c + (d - c) * tx;
    return top + (bot - top) * ty;
}

// `Image::sample_bilinear_clamped`
fn sample_clamped(x: f32, y: f32) -> vec4<f32> {
    let s = size();
    let fx = clamp(x - 0.5, 0.0, f32(s.x) - 1.0);
    let fy = clamp(y - 0.5, 0.0, f32(s.y) - 1.0);
    let x0 = i32(floor(fx));
    let y0 = i32(floor(fy));
    let x1 = min(x0 + 1, s.x - 1);
    let y1 = min(y0 + 1, s.y - 1);
    let tx = fx - f32(x0);
    let ty = fy - f32(y0);
    let a = ld(vec2(x0, y0));
    let b = ld(vec2(x1, y0));
    let c = ld(vec2(x0, y1));
    let d = ld(vec2(x1, y1));
    let top = a + (b - a) * tx;
    let bot = c + (d - c) * tx;
    return top + (bot - top) * ty;
}

// `Image::get_or_clear` within `r`
fn ld_or_clear_in(p: vec2<i32>, r: vec2<i32>) -> vec4<f32> {
    if p.x < 0 || p.y < 0 || p.x >= r.x || p.y >= r.y {
        return vec4(0.0);
    }
    return textureLoad(src, p, 0);
}

// `Image::sample_bilinear` within `r`
fn sample_bilinear_in(x: f32, y: f32, r: vec2<i32>) -> vec4<f32> {
    let fx = x - 0.5;
    let fy = y - 0.5;
    let x0 = floor(fx);
    let y0 = floor(fy);
    let tx = fx - x0;
    let ty = fy - y0;
    let i = vec2<i32>(i32(x0), i32(y0));
    let a = ld_or_clear_in(i, r);
    let b = ld_or_clear_in(i + vec2(1, 0), r);
    let c = ld_or_clear_in(i + vec2(0, 1), r);
    let d = ld_or_clear_in(i + vec2(1, 1), r);
    let top = a + (b - a) * tx;
    let bot = c + (d - c) * tx;
    return top + (bot - top) * ty;
}

// ---- colour helpers (`filmcraft_color`, `effects::enc` / `dec`)

fn linear_to_srgb1(v: f32) -> f32 {
    if v <= 0.0031308 {
        return v * 12.92;
    }
    return 1.055 * pow(v, 1.0 / 2.4) - 0.055;
}

fn srgb_to_linear1(v: f32) -> f32 {
    if v <= 0.04045 {
        return v / 12.92;
    }
    return pow((v + 0.055) / 1.055, 2.4);
}

fn enc(c: vec3<f32>) -> vec3<f32> {
    let m = max(c, vec3(0.0));
    return vec3(linear_to_srgb1(m.x), linear_to_srgb1(m.y), linear_to_srgb1(m.z));
}

fn dec(c: vec3<f32>) -> vec3<f32> {
    let m = clamp(c, vec3(0.0), vec3(1.0));
    return vec3(srgb_to_linear1(m.x), srgb_to_linear1(m.y), srgb_to_linear1(m.z));
}

fn luma709(c: vec3<f32>) -> f32 {
    return 0.2126 * c.x + 0.7152 * c.y + 0.0722 * c.z;
}

// `f32::powf` for x >= 0 (WGSL leaves pow(0, y) undefined).
fn powf(x: f32, y: f32) -> f32 {
    if x == 0.0 {
        if y == 0.0 {
            return 1.0;
        }
        if y > 0.0 {
            return 0.0;
        }
        return 3.0e38;
    }
    return pow(x, y);
}

// `f32::round`: halves away from zero (WGSL `round` rounds them to even).
fn round_away(x: f32) -> f32 {
    let a = abs(x);
    let f = floor(a);
    let r = select(f, f + 1.0, a - f >= 0.5);
    return select(r, -r, x < 0.0);
}

// `vfx::smoothstep` (not WGSL's: a degenerate edge pair divides by 1e-6)
fn smoothstep_fx(e0: f32, e1: f32, x: f32) -> f32 {
    let t = clamp((x - e0) / max(e1 - e0, 1e-6), 0.0, 1.0);
    return t * t * (3.0 - 2.0 * t);
}

fn aux_at(k: u32) -> vec4<f32> {
    return textureLoad(aux, vec2<i32>(i32(k & 63u), i32(k >> 6u)), 0);
}
