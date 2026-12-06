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
fn hash3(x: u32, y: u32, z: vec2<u32>) -> f32 {
    var h = mul64(vec2(x, 0u), vec2(0x7F4A7C15u, 0x9E3779B9u)) ^ mul64(vec2(y, 0u), vec2(0x27D4EB4Fu, 0xC2B2AE3Du)) ^ mul64(z, vec2(0x9E3779F9u, 0x165667B1u));
    h = h ^ shr64(h, 31u);
    h = mul64(h, vec2(0x1CE4E5B9u, 0xBF58476Du));
    h = h ^ shr64(h, 29u);
    return f32(h.y >> 8u) / 16777216.0;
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

// Turbulent Displace's noise for channel `ch`: p1 = (complexity, evolution shift), i1.zw = seed
fn turb_n(x: f32, y: f32, ch: f32) -> f32 {
    return fbm(x + u.p1.y + ch * 31.7, y + u.p1.z, u.p1.w + ch * 3.1, u.p1.x, u.i1.zw);
}
fn turb_edge(d: f32, len: f32) -> f32 {
    return smoothstep_fx(1.0, max(len * 0.1, 2.0), d);
}

// Mosaic: tile (i, j)'s colour, `vfx::mosaic_px`'s small image (sampled at the tile centre)
fn mosaic_tile(i: i32, j: i32) -> vec4<f32> {
    return sample_clamped((f32(i) + 0.5) * u.p0.x, (f32(j) + 0.5) * u.p0.y);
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

// ---- Bokeh Blur works on the top-left `r` pixels of the textures (the halved image)

// `Image::get_clamped` within `r`
fn ld_in(p: vec2<i32>, r: vec2<i32>) -> vec4<f32> {
    return textureLoad(src, clamp(p, vec2(0), r - 1), 0);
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

// Bokeh Blur's passes (`vfx::bokeh`); i1.xy = the size of the image they read.
fn bokeh(op: u32, p: vec2<i32>) -> vec4<f32> {
    let r = vec2<i32>(i32(u.i1.x), i32(u.i1.y));
    switch op {
        case OP_BOKEH_DOWN: {
            // `Image::downsample2`: the mean of each 2x2 block (edge-clamped)
            let o = max(r / 2, vec2(1));
            if p.x >= o.x || p.y >= o.y {
                return vec4(0.0);
            }
            let q = p * 2;
            return (ld_in(q, r) + ld_in(q + vec2(1, 0), r) + ld_in(q + vec2(0, 1), r) + ld_in(q + vec2(1, 1), r)) * 0.25;
        }
        case OP_BOKEH_BOOST: {
            if p.x >= r.x || p.y >= r.y {
                return vec4(0.0);
            }
            let o = ld(p);
            if o.a <= 1e-6 {
                return o;
            }
            let l = luma709(enc(o.rgb / o.a));
            let k = 1.0 + u.p0.x * smoothstep_fx(u.p0.y, 1.0, l);
            return vec4(o.rgb * k, o.a);
        }
        case OP_BOKEH: {
            // the iris gather through its kernel (`vfx::bokeh_kernel`): i1.z entries in aux,
            // 64 a row, each (dx, dy, weight); the reads edge-clamped within the halved image
            if p.x >= r.x || p.y >= r.y {
                return vec4(0.0);
            }
            var acc = vec4(0.0);
            for (var k = 0u; k < u.i1.z; k++) {
                let c = textureLoad(aux, vec2(i32(k % 64u), i32(k / 64u)), 0);
                acc += ld_in(p + vec2<i32>(c.xy), r) * c.z;
            }
            return acc;
        }
        default: {
            // OP_BOKEH_UP: `Image::transformed` by the scale back to the whole image
            let pc = vec2<f32>(p) + 0.5;
            let uu = u.p0.x * pc.x + u.p0.z;
            let vv = u.p0.y * pc.y + u.p0.w;
            if uu < -1.0 || vv < -1.0 || uu > f32(r.x) + 1.0 || vv > f32(r.y) + 1.0 {
                return vec4(0.0);
            }
            return sample_bilinear_in(uu, vv, r);
        }
    }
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

// `rem_euclid(1.0)`
fn fract_euclid(x: f32) -> f32 {
    return x - floor(x);
}

// `vfx::smoothstep` (not WGSL's: a degenerate edge pair divides by 1e-6)
fn smoothstep_fx(e0: f32, e1: f32, x: f32) -> f32 {
    let t = clamp((x - e0) / max(e1 - e0, 1e-6), 0.0, 1.0);
    return t * t * (3.0 - 2.0 * t);
}

fn rgb_to_hsl(c: vec3<f32>) -> vec3<f32> {
    let r = c.x; let g = c.y; let b = c.z;
    let mx = max(max(r, g), b);
    let mn = min(min(r, g), b);
    let l = (mx + mn) / 2.0;
    if abs(mx - mn) < 1e-7 {
        return vec3(0.0, 0.0, l);
    }
    let d = mx - mn;
    var s: f32;
    if l > 0.5 {
        s = d / (2.0 - mx - mn);
    } else {
        s = d / (mx + mn);
    }
    var h: f32;
    if mx == r {
        h = (g - b) / d + select(0.0, 6.0, g < b);
    } else if mx == g {
        h = (b - r) / d + 2.0;
    } else {
        h = (r - g) / d + 4.0;
    }
    return vec3(h / 6.0, s, l);
}

fn hsl_channel(p: f32, q: f32, t0: f32) -> f32 {
    let t = fract_euclid(t0);
    if t < 1.0 / 6.0 {
        return p + (q - p) * 6.0 * t;
    }
    if t < 0.5 {
        return q;
    }
    if t < 2.0 / 3.0 {
        return p + (q - p) * (2.0 / 3.0 - t) * 6.0;
    }
    return p;
}

fn hsl_to_rgb(h: f32, s: f32, l: f32) -> vec3<f32> {
    if s <= 0.0 {
        return vec3(l);
    }
    var q: f32;
    if l < 0.5 {
        q = l * (1.0 + s);
    } else {
        q = l + s - l * s;
    }
    let p = 2.0 * l - q;
    return vec3(hsl_channel(p, q, h + 1.0 / 3.0), hsl_channel(p, q, h), hsl_channel(p, q, h - 1.0 / 3.0));
}

fn linear_to_enc_limiter(v: f32) -> f32 {
    if v <= 1.0 {
        return linear_to_srgb1(max(v, 0.0));
    }
    return 1.0 + (v - 1.0) / 2.4;
}

fn enc_to_linear_limiter(v: f32) -> f32 {
    if v <= 1.0 {
        return srgb_to_linear1(max(v, 0.0));
    }
    return 1.0 + (v - 1.0) * 2.4;
}

fn knee_limiter(v: f32, max_val: f32, comp: f32) -> f32 {
    let k = max_val * (1.0 - comp);
    if comp <= 0.0 || v <= k {
        return min(v, max_val);
    }
    let r = max_val - k;
    return k + r * (1.0 - exp(-(v - k) / r));
}

fn to_rgb_709(y: f32, cb: f32, cr: f32) -> vec3<f32> {
    let kr = 0.2126;
    let kb = 0.0722;
    let kg = 1.0 - kr - kb;
    let r = y + 2.0 * (1.0 - kr) * cr;
    let b = y + 2.0 * (1.0 - kb) * cb;
    let g = (y - kr * r - kb * b) / kg;
    return vec3(r, g, b);
}

fn limit_video(v: vec3<f32>, max_val: f32, comp: f32, axis: u32) -> vec3<f32> {
    let kr = 0.2126;
    let kb = 0.0722;
    let kg = 1.0 - kr - kb;
    var y = kr * v.x + kg * v.y + kb * v.z;
    var cb = (v.z - y) / (2.0 * (1.0 - kb));
    var cr = (v.x - y) / (2.0 * (1.0 - kr));

    if axis != 1u {
        y = knee_limiter(max(y, 0.0), max_val, comp);
    }

    if axis != 0u {
        let rgb = to_rgb_709(y, cb, cr);
        var s = 1.0;
        let d = rgb - vec3(y);

        if rgb.x > max_val && d.x > 1e-6 {
            s = min(s, max((max_val - y) / d.x, 0.0));
        }
        if rgb.x < 0.0 && d.x < -1e-6 {
            s = min(s, max(y / (-d.x), 0.0));
        }

        if rgb.y > max_val && d.y > 1e-6 {
            s = min(s, max((max_val - y) / d.y, 0.0));
        }
        if rgb.y < 0.0 && d.y < -1e-6 {
            s = min(s, max(y / (-d.y), 0.0));
        }

        if rgb.z > max_val && d.z > 1e-6 {
            s = min(s, max((max_val - y) / d.z, 0.0));
        }
        if rgb.z < 0.0 && d.z < -1e-6 {
            s = min(s, max(y / (-d.z), 0.0));
        }

        if axis == 3u && s < 1.0 - 1e-4 {
            s = min(knee_limiter(s, 1.0, max(comp, 0.03)), 1.0);
        }
        cb *= s;
        cr *= s;
    }

    let out_rgb = to_rgb_709(y, cb, cr);
    return clamp(out_rgb, vec3(0.0), vec3(max_val));
}

// ---- per-pixel colour effects on straight colour (`Image::map_rgb`)

fn color_op(op: u32, c: vec3<f32>) -> vec3<f32> {
    switch op {
        case OP_BRIGHTNESS_CONTRAST: {
            let br = u.p0.x; let co = u.p0.y;
            return dec((enc(c) - 0.5) * co + 0.5 + br);
        }
        case OP_PROC_AMP: {
            let br = u.p0.x; let co = u.p0.y; let hue = u.p0.z; let sat = u.p0.w;
            var hsl = rgb_to_hsl(enc(c));
            hsl.x = fract_euclid(hsl.x + hue);
            hsl.y = clamp(hsl.y * sat, 0.0, 1.0);
            return dec((hsl_to_rgb(hsl.x, hsl.y, hsl.z) - 0.5) * co + 0.5 + br);
        }
        case OP_TINT: {
            let bl = u.p0.xyz; let wh = u.p1.xyz; let amt = u.p0.w;
            let l = linear_to_srgb1(max(luma709(c), 0.0));
            let t = bl + (wh - bl) * l;
            let e = enc(c);
            return dec(e + (t - e) * amt);
        }
        case OP_BLACK_WHITE: {
            return vec3(luma709(c));
        }
        case OP_COLOR_BALANCE: {
            let e = enc(c);
            let l = 0.2126 * e.x + 0.7152 * e.y + 0.0722 * e.z;
            let ws = (1.0 - l) * (1.0 - l);
            let wh = l * l;
            let wm = 1.0 - ws - wh;
            var o = e + u.p0.xyz * ws + u.p1.xyz * max(wm, 0.0) + u.p2.xyz * wh;
            if u.i1.x != 0u {
                let l2 = 0.2126 * o.x + 0.7152 * o.y + 0.0722 * o.z;
                o = o + (l - l2);
            }
            return dec(o);
        }
        case OP_THREE_WAY: {
            if u.i1.x != 0u {
                return c;
            }
            let e = enc(c);
            let l = 0.2126 * e.x + 0.7152 * e.y + 0.0722 * e.z;
            let ts = clamp((l - u.p3.x) / max(u.p3.y - u.p3.x, 1e-4), 0.0, 1.0);
            let th = clamp((l - u.p3.z) / max(u.p3.w - u.p3.z, 1e-4), 0.0, 1.0);
            var ws = 1.0 - ts * ts * (3.0 - 2.0 * ts);
            var wh = th * th * (3.0 - 2.0 * th);
            var wm = max(1.0 - ws - wh, 0.0);
            let total = ws + wm + wh;
            ws = ws / total;
            wh = wh / total;
            wm = wm / total;
            let lvl = u.p0.w * ws + u.p1.w * wm + u.p2.w * wh;
            let o = e + u.p0.xyz * ws + u.p1.xyz * wm + u.p2.xyz * wh + vec3(lvl);
            let l2 = 0.2126 * o.x + 0.7152 * o.y + 0.0722 * o.z;
            // no upper clamp: HDR values keep their headroom
            let r = max(vec3(l2) + (o - vec3(l2)) * u.p4.x, vec3(0.0));
            return vec3(srgb_to_linear1(r.x), srgb_to_linear1(r.y), srgb_to_linear1(r.z));
        }
        case OP_LEAVE_COLOR: {
            let amt = u.p0.x; let kh = u.p0.y; let tol = u.p0.z; let soft = u.p0.w;
            let h = rgb_to_hsl(enc(c)).x;
            let d = min(abs(h - kh), 1.0 - abs(h - kh)) * 2.0;
            let keep = 1.0 - clamp((d - tol) / soft, 0.0, 1.0);
            let l = luma709(c);
            let k = amt * (1.0 - keep);
            return c + (l - c) * k;
        }
        case OP_CHANGE_TO_COLOR: {
            let fh = u.p0.x; let th = u.p0.y; let tol = u.p0.z; let soft = u.p0.w;
            var hsl = rgb_to_hsl(enc(c));
            let d = min(abs(hsl.x - fh), 1.0 - abs(hsl.x - fh));
            let w = 1.0 - clamp((d - tol) / soft, 0.0, 1.0);
            hsl.x = fract_euclid(hsl.x + (th - fh) * w);
            return dec(hsl_to_rgb(hsl.x, hsl.y, hsl.z));
        }
        case OP_COLOR_PASS: {
            let e = enc(c);
            let k = e - u.p0.xyz;
            let d = sqrt(k.x * k.x + k.y * k.y + k.z * k.z);
            let passes = (d <= u.p0.w * 1.2) != (u.i1.x != 0u);
            if passes {
                return c;
            }
            return vec3(luma709(c));
        }
        case OP_GAMMA: {
            let e = enc(c);
            let g = u.p0.x;
            return dec(vec3(powf(max(e.x, 0.0), g), powf(max(e.y, 0.0), g), powf(max(e.z, 0.0), g)));
        }
        case OP_LEVELS: {
            let ib = u.p0.x; let iw = u.p0.y; let ob = u.p0.z; let ow = u.p0.w; let g = u.p1.x;
            let v = clamp((enc(c) - ib) / (iw - ib), vec3(0.0), vec3(1.0));
            return dec(ob + vec3(powf(v.x, g), powf(v.y, g), powf(v.z, g)) * (ow - ob));
        }
        case OP_EXTRACT: {
            let lo = u.p0.x; let hi = u.p0.y; let soft = u.p0.z;
            let l = linear_to_srgb1(max(luma709(c), 0.0));
            // Hard cutoffs avoid both division by zero and an artificial narrow fade
            // that amplifies transfer-function rounding relative to the CPU reference.
            var inside = select(0.0, 1.0, l > lo && l < hi);
            if soft > 0.0 {
                inside = min(clamp((l - lo) / soft, 0.0, 1.0), clamp((hi - l) / soft, 0.0, 1.0));
            }
            return vec3(select(inside, 1.0 - inside, u.i1.x != 0u));
        }
        case OP_INVERT: {
            let ch = u.i1.x;
            let blend = u.p0.x;
            let e = enc(c);
            var o = e;
            if ch == 0u || ch == 1u { o.x = 1.0 - e.x; }
            if ch == 0u || ch == 2u { o.y = 1.0 - e.y; }
            if ch == 0u || ch == 3u { o.z = 1.0 - e.z; }
            return dec(o + (e - o) * blend);
        }
        case OP_POSTERIZE: {
            let n = u.p0.x;
            let e = enc(c) * n;
            return dec(vec3(round_away(e.x), round_away(e.y), round_away(e.z)) / n);
        }
        case OP_ASC_CDL: {
            let e = enc(c);
            let s = u.p0.xyz; let o = u.p1.xyz; let pw = max(u.p2.xyz, vec3(0.0)); let sat = u.p0.w;
            let q = clamp(e * s + o, vec3(0.0), vec3(1.0));
            let v = vec3(powf(q.x, pw.x), powf(q.y, pw.y), powf(q.z, pw.z));
            let l = luma709(v);
            return dec(clamp(l + sat * (v - l), vec3(0.0), vec3(1.0)));
        }
        case OP_CHANNEL_MIX: {
            let v = enc(c);
            let r = u.p0; let g = u.p1; let b = u.p2;
            return dec(clamp(vec3(r.x * v.x + r.y * v.y + r.z * v.z + r.w, g.x * v.x + g.y * v.y + g.z * v.z + g.w, b.x * v.x + b.y * v.y + b.z * v.z + b.w), vec3(0.0), vec3(1.0)));
        }
        case OP_COLOR_REPLACE: {
            let v = enc(c);
            let t = u.p0.xyz; let sim = u.p0.w;
            let dd = v - t;
            let d = sqrt(dd.x * dd.x + dd.y * dd.y + dd.z * dd.z);
            let k = 1.0 - smoothstep_fx(sim * 0.85, max(sim, 1e-4), d);
            if k <= 0.0 {
                return c;
            }
            var repl = u.p1.xyz;
            if u.i1.x == 0u {
                let rh = u.p2.xyz;
                repl = hsl_to_rgb(rh.x, rh.y, rgb_to_hsl(v).z);
            }
            return dec(v + (repl - v) * k);
        }
        default: {
            return c;
        }
    }
}

fn lumetri_op(c: vec3<f32>, p: vec2<i32>) -> vec3<f32> {
    let s = size();
    let creative_on = u.i1.x != 0u;
    let vignette_on = u.i1.y != 0u;

    // white balance + exposure in linear light
    let ge = u.p0.xyz;
    let lin = c * ge;
    var v = enc(lin);

    // whites / blacks: endpoints
    let b0 = u.p0.w;
    let w0 = u.p1.x;
    let denom = max(w0 - b0, 1e-3);
    v = (v - vec3(b0)) / denom;

    // highlights / shadows: luma-weighted lift/compress, hue preserving
    let sh_k = u.p1.y;
    let hl_k = u.p1.z;
    let l = luma709(v);
    let ws_val = clamp(1.0 - l, 0.0, 1.0);
    let ws = ws_val * ws_val * ws_val;
    let whl_val = clamp(l, 0.0, 1.0);
    let whl = whl_val * whl_val * whl_val;
    let nl = max(l + sh_k * ws + hl_k * whl, 0.0);
    // below a luma of 0.02 (LIFT_LUMA_FLOOR in effects.rs) the hue-preserving scale nl / l is held
    // at that luma's and the rest of the lift is added equally (lift_scale in effects.rs)
    var k = 1.0;
    if l > 1e-5 {
        k = min(nl / l, 1.0 + max(nl - l, 0.0) / 0.02);
    }
    let add = nl - max(l, 0.0) * k;
    v = v * k + vec3(add);

    // contrast: smooth S-curve around mid grey
    let contrast = u.p1.w;
    if abs(contrast) > 1e-4 {
        let k = 1.0 + contrast;
        let q = clamp(v, vec3(0.0), vec3(1.0));
        let sc = q * q * (vec3(3.0) - 2.0 * q);
        if k >= 1.0 {
            v = q + (sc - q) * (k - 1.0);
        } else {
            v = vec3(0.5) + (q - vec3(0.5)) * k;
        }
    }

    // faded film: lift blacks and compress
    let faded = u.p2.x;
    if faded > 0.0 {
        v = v * (1.0 - 0.25 * faded) + vec3(0.12 * faded);
    }

    // split tone
    if creative_on {
        let st_k = u.p4.xyz;
        let ht_k = u.p5.xyz;
        let l2 = clamp(luma709(v), 0.0, 1.0);
        v = v + st_k * (1.0 - l2) + ht_k * l2;
    }

    // saturation & vibrance
    let sat = u.p2.y;
    let vib = u.p2.z;
    let l3 = luma709(v);
    let cur_sat = max(max(v.x, v.y), v.z) - min(min(v.x, v.y), v.z);
    let sat_mult = sat * (1.0 + vib * (1.0 - clamp(cur_sat, 0.0, 1.0)));
    v = vec3(l3) + (v - vec3(l3)) * sat_mult;

    // vignette
    let va = u.p2.w;
    if vignette_on && abs(va) > 1e-4 {
        let vmid = u.p3.x;
        let vfeather = u.p3.y;
        let vround_aspect = u.p3.z;
        let w = f32(s.x);
        let h = f32(s.y);
        let nx = (f32(p.x) / w - 0.5) * 2.0 * vround_aspect;
        let ny = (f32(p.y) / h - 0.5) * 2.0;
        let d = sqrt(nx * nx + ny * ny) / 1.4142135623730951;
        let edge = clamp((d - vmid * 0.9) / (max(vfeather, 0.01) * 0.9), 0.0, 1.0);
        let e2 = edge * edge * (3.0 - 2.0 * edge);
        let k = 1.0 + va * 0.2 * e2;
        if va < 0.0 {
            v = v * max(k, 0.0);
        } else {
            v = v + (vec3(1.0) - v) * (k - 1.0);
        }
    }

    return dec(v);
}

// One output pixel of every op but the running-sum box blur.
fn sample_edges(x: f32, y: f32, edges: u32) -> vec4<f32> {
    let s = vec2<f32>(size());
    switch edges {
        case 0u: { return sample_bilinear(x, y); }
        case 1u: { return sample_clamped(x, y); }
        case 2u: { return sample_clamped(rem_euclid(x, s.x), rem_euclid(y, s.y)); }
        default: {
            let px = rem_euclid(x, 2.0 * s.x);
            let py = rem_euclid(y, 2.0 * s.y);
            let mx = select(2.0 * s.x - px, px, px < s.x);
            let my = select(2.0 * s.y - py, py, py < s.y);
            return sample_clamped(mx, my);
        }
    }
}

fn aux_at(k: u32) -> vec4<f32> {
    return textureLoad(aux, vec2<i32>(i32(k & 63u), i32(k >> 6u)), 0);
}

fn mask_pt(pt_base: u32, idx: u32) -> vec2<f32> {
    let t = aux_at(pt_base + (idx >> 1u));
    return select(t.zw, t.xy, (idx & 1u) == 0u);
}

fn mask_falloff(s: f32, feather: f32) -> f32 {
    let w = max(feather, 1.0);
    let uu = clamp(s / w + 0.5, 0.0, 1.0);
    let sm = uu * uu * (3.0 - 2.0 * uu);
    return uu + (sm - uu) * min(feather, 1.0);
}

fn mask_mode_start(mode: u32) -> f32 {
    if mode == 2u || mode == 3u || mode == 5u {
        return 1.0;
    }
    return 0.0;
}

fn mask_combine(mode: u32, a: f32, m: f32) -> f32 {
    switch mode {
        case 1u: { return a + m - a * m; }
        case 2u: { return a * (1.0 - m); }
        case 3u: { return a * m; }
        case 4u: { return max(a, m); }
        case 5u: { return min(a, m); }
        case 6u: { return a + m - 2.0 * a * m; }
        default: { return a; }
    }
}

fn mask_seg_dist2(p: vec2<f32>, a: vec2<f32>, b: vec2<f32>) -> f32 {
    let d = b - a;
    let q = p - a;
    let l2 = dot(d, d);
    var tt = 0.0;
    if l2 > 0.0 {
        tt = clamp(dot(q, d) / l2, 0.0, 1.0);
    }
    let e = q - d * tt;
    return dot(e, e);
}

fn soft_clip_glow(v: f32) -> f32 {
    if v <= 0.8 {
        return v;
    }
    return 0.8 + 0.2 * (1.0 - exp(-(v - 0.8) / 0.2));
}

fn pixel(op: u32, p: vec2<i32>) -> vec4<f32> {
    let s = size();
    let pc = vec2<f32>(p) + 0.5;
    if op >= OP_BOKEH_DOWN && op <= OP_BOKEH_UP {
        return bokeh(op, p);
    }
    switch op {
        case OP_INVERT_ALPHA: {
            let o = ld(p);
            let a = o.a;
            let na = 1.0 - a;
            // (the CPU's threshold; `na / a` is only used when a > 1e-6)
            var k = 0.0;
            if a > 1e-6 {
                k = na / a;
            }
            let blend = u.p0.x;
            return vec4(o.rgb * k, na * (1.0 - blend) + a * blend);
        }
        case OP_ALPHA_ADJUST: {
            let o = ld(p);
            let c = select(o.rgb / o.a, vec3(0.0), o.a <= 1e-6);
            var a = select(o.a, 1.0, u.i1.x != 0u);
            if u.i1.y != 0u {
                a = 1.0 - a;
            }
            a = clamp(a * u.p0.x, 0.0, 1.0);
            if u.i1.z != 0u {
                return vec4(vec3(srgb_to_linear1(a)), 1.0);
            }
            return vec4(c * a, a);
        }
        case OP_BOX: {
            // one box pass along x (i1.z = 0) or y (1): mean over 2r+1 pixels, clamped to the
            // edge (repeat) or skipping pixels outside, as `effects::box_rows`
            let r = i32(u.i1.x);
            let repeat = u.i1.y != 0u;
            let vertical = u.i1.z != 0u;
            let n = select(s.x, s.y, vertical);
            let x = select(p.x, p.y, vertical);
            var acc = vec4(0.0);
            for (var i = x - r; i <= x + r; i++) {
                if repeat || (i >= 0 && i < n) {
                    let j = clamp(i, 0, n - 1);
                    acc += ld(select(vec2(j, p.y), vec2(p.x, j), vertical));
                }
            }
            return box_masked(acc * (1.0 / f32(2 * r + 1)), ld(p));
        }
        case OP_DIRECTIONAL: {
            let steps = u.i1.x;
            let dx = u.p0.x; let dy = u.p0.y;
            var acc = vec4(0.0);
            for (var i = 0u; i < steps; i++) {
                let t = f32(i) / f32(steps - 1u) - 0.5;
                acc += sample_clamped(pc.x + dx * t, pc.y + dy * t);
            }
            return acc / f32(steps);
        }
        case OP_UNSHARP: {
            // src: the blurred image, aux: the original. Each colour channel on its own, as
            // `effects::unsharp_boxes`, written as vector math: FXC (DX12 without dxcompiler.dll)
            // aborts on a write to `o[k]` inside a loop ("internal error: compilation aborted
            // unexpectedly"), which took the whole `fx` pipeline down with it.
            let o = textureLoad(aux, p, 0);
            let bq = ld(p);
            let amount = u.p0.x; let th = u.p0.y;
            let d = o.rgb - bq.rgb;
            let sharpened = max(o.rgb + d * amount, vec3(0.0));
            return vec4(select(o.rgb, sharpened, abs(d) >= vec3(th * o.a)), o.a);
        }
        case OP_CROP: {
            let x0 = u.p0.x; let x1 = u.p0.y; let y0 = u.p0.z; let y1 = u.p0.w; let fe = u.p1.x;
            let d = min(min(pc.x - x0, x1 - pc.x), min(pc.y - y0, y1 - pc.y));
            var a: f32;
            if fe > 0.0 {
                a = clamp(d / fe, 0.0, 1.0);
            } else {
                a = clamp(d + 0.5, 0.0, 1.0);
            }
            let o = ld(p);
            return select(o, o * a, a < 1.0);
        }
        case OP_RESAMPLE: {
            // inverse map p0 = (a b c d), p1 = (e f opacity valid), p2 = (sw sh 0 0); rect i1 = x0 x1 y0 y1
            if u.p1.w == 0.0 || u32(p.x) < u.i1.x || u32(p.x) >= u.i1.y || u32(p.y) < u.i1.z || u32(p.y) >= u.i1.w {
                return vec4(0.0);
            }
            let sr = vec2<i32>(i32(u.p2.x), i32(u.p2.y));
            let m0 = u.p0; let m1 = u.p1;
            let uu = m0.x * pc.x + m0.z * pc.y + m1.x;
            let vv = m0.y * pc.x + m0.w * pc.y + m1.y;
            if uu < -1.0 || vv < -1.0 || uu > f32(sr.x) + 1.0 || vv > f32(sr.y) + 1.0 {
                return vec4(0.0);
            }
            return sample_bilinear_in(uu, vv, sr) * m1.z;
        }
        case OP_MOTION_RESAMPLE: {
            // i1 = (count, sw, sh, 0); aux holds 3 texels per sample k in row 0:
            // (3k+0): (a, b, c, d), (3k+1): (e, f, opacity, valid), (3k+2): (x0, x1, y0, y1)
            let count = u.i1.x;
            if count == 0u {
                return vec4(0.0);
            }
            let sr = vec2<i32>(i32(u.i1.y), i32(u.i1.z));
            let px = f32(p.x);
            let py = f32(p.y);
            var acc = vec4(0.0);
            for (var k = 0u; k < count; k++) {
                let base = i32(k * 3u);
                let m1 = textureLoad(aux, vec2(base + 1, 0), 0);
                if m1.w == 0.0 {
                    continue;
                }
                let rc = textureLoad(aux, vec2(base + 2, 0), 0);
                if px < rc.x || px >= rc.y || py < rc.z || py >= rc.w {
                    continue;
                }
                let m0 = textureLoad(aux, vec2(base, 0), 0);
                let uu = m0.x * pc.x + m0.z * pc.y + m1.x;
                let vv = m0.y * pc.x + m0.w * pc.y + m1.y;
                if uu < -1.0 || vv < -1.0 || uu > f32(sr.x) + 1.0 || vv > f32(sr.y) + 1.0 {
                    continue;
                }
                acc += sample_bilinear_in(uu, vv, sr) * m1.z;
            }
            return acc / f32(count);
        }
        case OP_HFLIP: {
            return ld(vec2(s.x - 1 - p.x, p.y));
        }
        case OP_RGB_SPLIT: {
            // p0 = (amt, cos·amt, sin·amt, blend), p1 = (centre x, y, half diagonal), i1.x = radial
            var off = u.p0.yz;
            if u.i1.x != 0u {
                off = (pc - u.p1.xy) / u.p1.z * u.p0.x;
            }
            let r = sample_bilinear(pc.x - off.x, pc.y - off.y);
            let g = ld(p);
            let b = sample_bilinear(pc.x + off.x, pc.y + off.y);
            let o = vec4(r.r, g.g, b.b, max(max(r.a, g.a), b.a));
            return o + (g - o) * u.p0.w;
        }
        case OP_MOSAIC: {
            // p0 = (block w, block h, softness), i1 = (tiles across, down)
            let bw = u.p0.x; let bh = u.p0.y; let soft = u.p0.z;
            let n = vec2<i32>(i32(u.i1.x), i32(u.i1.y));
            let ti = min(i32(u32(f32(p.x) / bw)), n.x - 1);
            let tj = min(i32(u32(f32(p.y) / bh)), n.y - 1);
            let sharp = mosaic_tile(ti, tj);
            if soft <= 0.0 {
                return sharp;
            }
            // `Image::sample_bilinear_clamped` on the tile image
            let fx = clamp(pc.x / bw - 0.5, 0.0, f32(n.x) - 1.0);
            let fy = clamp(pc.y / bh - 0.5, 0.0, f32(n.y) - 1.0);
            let x0 = i32(floor(fx)); let y0 = i32(floor(fy));
            let x1 = min(x0 + 1, n.x - 1); let y1 = min(y0 + 1, n.y - 1);
            let tx = fx - f32(x0); let ty = fy - f32(y0);
            let a = mosaic_tile(x0, y0); let b = mosaic_tile(x1, y0);
            let c = mosaic_tile(x0, y1); let d = mosaic_tile(x1, y1);
            let top = a + (b - a) * tx;
            let bot = c + (d - c) * tx;
            let sm = top + (bot - top) * ty;
            return sharp + (sm - sharp) * soft;
        }
        case OP_WARP: {
            // `gpufx::WarpMap::map`, then `Image::sample_bilinear`; i1.x picks the map
            var q = pc;
            switch u.i1.x {
                case 0u: {
                    // Twirl: p0 = (centre, angle, radius)
                    let d = pc - u.p0.xy;
                    let r = length(d);
                    if r < u.p0.w {
                        let k = 1.0 - r / u.p0.w;
                        let a = u.p0.z * k * k;
                        let sn = sin(a); let cs = cos(a);
                        q = u.p0.xy + vec2(d.x * cs - d.y * sn, d.x * sn + d.y * cs);
                    }
                }
                case 1u: {
                    // Wave Warp: p0 = (height, width, phase in cycles, ux), p1.x = uy
                    let uv = vec2(u.p0.w, u.p1.x);
                    let t = fract(dot(pc, uv) / u.p0.y - u.p0.z);
                    let off = u.p0.x * sin(t * 6.283185307179586);
                    q = pc + vec2(-uv.y * off, uv.x * off);
                }
                case 2u: {
                    // Lens Distortion: p0 = (k, centre, norm)
                    let d = (pc - u.p0.yz) / u.p0.w;
                    let sc = 1.0 - u.p0.x * dot(d, d);
                    q = u.p0.yz + d * sc * u.p0.w;
                }
                default: {
                    // Spherize: p0 = (centre, radius)
                    let d = pc - u.p0.xy;
                    let r = length(d);
                    if r < u.p0.z && r >= 1e-9 {
                        let n = r / u.p0.z;
                        q = u.p0.xy + d * (1.0 - 0.5 * sqrt(1.0 - n * n));
                    }
                }
            }
            return sample_bilinear(q.x, q.y);
        }
        case OP_ALPHA_PLANE: {
            // `vfx::blur_plane`'s image: the alpha in red, nothing else
            return vec4(ld(p).a, 0.0, 0.0, 0.0);
        }
        case OP_ALPHA_GLOW: {
            // src: the blurred alpha (red), aux: the original. p0 = (brightness, start rgb),
            // p1.xyz = end rgb, i1 = (use end colour, fade out)
            let o = textureLoad(aux, p, 0);
            let gv = min(ld(p).r * 2.0, 1.0);
            var k = 0.0;
            if u.i1.y != 0u {
                k = gv * u.p0.x;
            } else if gv > 0.02 {
                k = u.p0.x;
            }
            if k <= 0.0 || o.a >= 1.0 {
                return o;
            }
            var col = u.p0.yzw;
            if u.i1.x != 0u {
                col = u.p1.xyz + (u.p0.yzw - u.p1.xyz) * gv;
            }
            // the glow behind the layer: front over under
            return o + vec4(col * k, k) * (1.0 - o.a);
        }
        case OP_LENS_FLARE: {
            // `vfx::LensFlare::apply`. p0 = (centre, scale, core k), p1 = (gain, tint rgb),
            // i1 = (lens type, ghosts); aux row 0: per ghost (centre, radius), (colour)
            let c = u.p0.xy; let scale = u.p0.z; let lens = u.i1.x;
            let d = length(pc - c) / scale;
            var add = vec3(0.35 * exp(-d * u.p0.w) + 0.08 * exp(-d * 3.0));
            if lens == 1u || lens == 2u {
                let ring = max(1.0 - abs((d - 0.12) / 0.012), 0.0) * 0.08;
                add += ring * vec3(0.6, 0.8, 1.0);
            }
            if lens == 3u {
                let st = exp(-(abs(pc.y - c.y) / scale) * 160.0) * exp(-(abs(pc.x - c.x) / scale) * 2.0) * 0.5;
                add += st * vec3(0.5, 0.7, 1.0);
            }
            for (var i = 0u; i < u.i1.y; i++) {
                let gq = textureLoad(aux, vec2(i32(2u * i), 0), 0);
                let hue = textureLoad(aux, vec2(i32(2u * i + 1u), 0), 0).rgb;
                let dd = length(pc - gq.xy) / scale;
                var g = max(1.0 - abs((dd - gq.z) / 0.01), 0.0) * 0.12;
                if dd < gq.z {
                    g += 0.05;
                }
                add += hue * g;
            }
            let l = add * u.p1.yzw * u.p1.x;
            // `vfx::add_light`
            let o = ld(p);
            let m = clamp(max(max(l.r, l.g), l.b), 0.0, 1.0);
            return vec4(o.rgb + l, o.a + (1.0 - o.a) * m);
        }
        case OP_GRADIENT: {
            // `vfx::Gradient::apply`. p0 = (start, start→end), p1.xyz = (gamma, blend,
            // scatter), p2 = start colour, p3 = end colour (sRGB, straight), i1.x = shape
            let v = u.p0.zw;
            let l2 = max(dot(v, v), 1e-6);
            let d = pc - u.p0.xy;
            let along = dot(d, v) / l2;
            let across = (-d.x * v.y + d.y * v.x) / l2;
            var t = along;
            switch u.i1.x {
                case 1u: { t = length(d) / sqrt(l2); }
                case 2u: { t = abs(along); }
                case 3u: { t = abs(along) + abs(across); }
                default: {}
            }
            if u.p1.z > 0.0 {
                // Scatter: `hash01(x as i64, y as i64, 0, 13)` of the pixel centre
                t += (hash01_u(i32(trunc(pc.x)), i32(trunc(pc.y)), 0, vec2(13u, 0u)) - 0.5) * u.p1.z * 0.1;
            }
            t = powf(clamp(t, 0.0, 1.0), u.p1.x);
            let c = dec(u.p2.rgb + (u.p3.rgb - u.p2.rgb) * t);
            let a = u.p2.a + (u.p3.a - u.p2.a) * t;
            let g = vec4(c * a, a);
            return g + (ld(p) - g) * u.p1.y;
        }
        case OP_CHECKERBOARD: {
            // `vfx::Checkerboard::apply`, Normal and Over. p0 = (anchor, cell w, h),
            // p1 = (colour, feather), p2.x = opacity, i1.x = mode
            let q = (pc - u.p0.xy) / u.p0.zw;
            let fl = floor(q);
            let par = f32((i32(fl.x) + i32(fl.y)) & 1);
            var edge = 1.0;
            if u.p1.w > 0.0 {
                let du = abs(q.x - round_away(q.x)) * u.p0.z;
                let dv = abs(q.y - round_away(q.y)) * u.p0.w;
                edge = smoothstep_fx(0.0, u.p1.w, min(du, dv));
            }
            let k = par * edge * u.p2.x;
            let s = vec4(u.p1.rgb * k, k);
            if u.i1.x == 0u {
                return s;
            }
            let o = ld(p);
            if u.i1.x == 1u {
                return s + o * (1.0 - s.a);
            }
            // the blend modes: Add, Multiply, Screen, Overlay
            var bms = array<u32, 6>(0u, 0u, 1u, 3u, 2u, 4u);
            let base = unpremul(o);
            let bm = blend_simple(bms[min(u.i1.x, 5u)], base, u.p1.rgb);
            return vec4((base + (bm - base) * k) * o.a, o.a);
        }
        case OP_ELLIPSE: {
            // `vfx::Ellipse::apply`. p0 = (centre, radii), p1 = (inside, thickness),
            // p2 = (outside, softness), i1.x = composite
            let q = (pc - u.p0.xy) / u.p0.zw;
            let d = abs(length(q) - 1.0) * min(u.p0.z, u.p0.w);
            let half = u.p1.w / 2.0;
            let a = 1.0 - smoothstep_fx(half * (1.0 - u.p2.w) - 0.5, half + 0.5, d);
            let inner = 1.0 - smoothstep_fx(0.0, half, d);
            let col = u.p2.rgb + (u.p1.rgb - u.p2.rgb) * inner;
            let s = vec4(col * a, a);
            if u.i1.x == 0u {
                return s;
            }
            let o = ld(p);
            return s + o * (1.0 - s.a);
        }
        case OP_HIGHLIGHTS: {
            // `vfx::highlights`, then `saturate_image` and `tint` (lights.rs). p0 = (threshold,
            // softness, saturation, tint amount), p1.xyz = tint colour
            var o = ld(p);
            if o.a <= 1e-6 {
                return vec4(0.0);
            }
            let l = luma709(enc(o.rgb / o.a));
            o *= smoothstep_fx(u.p0.x, u.p0.x + max(u.p0.y, 1e-3), l);
            if abs(u.p0.z - 1.0) >= 1e-4 {
                let m = luma709(o.rgb);
                o = vec4(max(m + (o.rgb - m) * u.p0.z, vec3(0.0)), o.a);
            }
            if u.p0.w > 0.0 {
                let m = luma709(o.rgb);
                o = vec4(o.rgb + (m * u.p1.xyz * 1.5 - o.rgb) * u.p0.w, o.a);
            }
            return o;
        }
        case OP_ACC: {
            // a glow's running sum: src × weight (+ aux, the sum so far, when i1.x)
            var o = ld(p) * u.p0.x;
            if u.i1.x != 0u {
                o = textureLoad(aux, p, 0) + o;
            }
            return o;
        }
        case OP_GLOW_ADD: {
            // `add_image` (lights.rs): src, the light (`tint`ed to p1.xyz by p0.w), onto aux,
            // the original (cleared first when i1.y), × p0.xyz; screened when i1.x
            var l = ld(p);
            if u.p0.w > 0.0 {
                let m = luma709(l.rgb);
                l = vec4(l.rgb + (m * u.p1.xyz * 1.5 - l.rgb) * u.p0.w, l.a);
            }
            var o = textureLoad(aux, p, 0);
            if u.i1.y != 0u {
                o = vec4(0.0);
            }
            let add = l.rgb * u.p0.xyz;
            if u.i1.x != 0u {
                let a = min(add, vec3(1.0));
                return vec4(o.rgb + a - min(o.rgb, vec3(1.0)) * a, o.a + (1.0 - o.a) * max(max(a.r, a.g), a.b));
            }
            let m = clamp(max(max(add.r, add.g), add.b), 0.0, 1.0);
            return vec4(o.rgb + add, o.a + (1.0 - o.a) * m);
        }
        case OP_TURBULENT: {
            // `vfx::Turbulent::map`, then `Image::sample_bilinear`. p0 = (amount, size, offset),
            // p2.xy = image size, i1 = (kind, pinning, seed)
            let size = u.p0.y;
            let uu = pc.x / size + u.p0.z;
            let vv = pc.y / size + u.p0.w;
            let kind = u.i1.x;
            var d = vec2(0.0);
            switch kind {
                case 0u, 3u: { d = vec2(turb_n(uu, vv, 0.0), turb_n(uu, vv, 1.0)); }
                case 1u, 2u, 4u, 5u: {
                    let eps = 0.05;
                    let gx = (turb_n(uu + eps, vv, 0.0) - turb_n(uu - eps, vv, 0.0)) / (2.0 * eps);
                    let gy = (turb_n(uu, vv + eps, 0.0) - turb_n(uu, vv - eps, 0.0)) / (2.0 * eps);
                    if kind == 1u || kind == 4u {
                        d = vec2(gx * 0.3, gy * 0.3);
                    } else {
                        d = vec2(-gy * 0.3, gx * 0.3);
                    }
                }
                case 6u: { d = vec2(0.0, turb_n(uu, vv, 0.0)); }
                case 7u: { d = vec2(turb_n(uu, vv, 0.0), 0.0); }
                default: {
                    let q = turb_n(uu, vv, 0.0);
                    d = vec2(q, q);
                }
            }
            let w = u.p2.x; let h = u.p2.y;
            var k = 1.0;
            switch u.i1.y {
                case 1u: { k = min(turb_edge(min(pc.x, w - pc.x), w), turb_edge(min(pc.y, h - pc.y), h)); }
                case 2u: { k = turb_edge(min(pc.x, w - pc.x), w); }
                case 3u: { k = turb_edge(min(pc.y, h - pc.y), h); }
                default: {}
            }
            return sample_bilinear(pc.x - d.x * u.p0.x * k, pc.y - d.y * u.p0.x * k);
        }
        case OP_CELL_PATTERN: {
            // `vfx::CellPattern::apply`. p0 = (contrast, disperse, size, evolution), p1.xy =
            // offset, i1 = (pattern, overflow | invert << 8, seed)
            let seed = u.i1.zw;
            let disperse = u.p0.y; let evo = u.p0.w;
            let q = (pc + u.p1.xy) / u.p0.z;
            let c = vec2<i32>(floor(q));
            var f1 = 3.0e38; var f2 = 3.0e38; var id = 0.0;
            for (var dj = -1; dj <= 1; dj++) {
                for (var di = -1; di <= 1; di++) {
                    let gi = c.x + di; let gj = c.y + dj;
                    let ph = hash01_u(gi, gj, 9, seed) * 6.2831855;
                    let jx = 0.5 + (hash01_u(gi, gj, 0, seed) - 0.5) * disperse + cos(evo + ph) * 0.15 * disperse;
                    let jy = 0.5 + (hash01_u(gi, gj, 1, seed) - 0.5) * disperse + sin(evo + ph) * 0.15 * disperse;
                    let ex = f32(gi) + jx - q.x; let ey = f32(gj) + jy - q.y;
                    let dd = sqrt(ex * ex + ey * ey);
                    if dd < f1 {
                        f2 = f1;
                        f1 = dd;
                        id = hash01_u(gi, gj, 2, seed);
                    } else if dd < f2 {
                        f2 = dd;
                    }
                }
            }
            var val = 0.0;
            switch u.i1.x {
                case 0u: { val = max(1.0 - f1 * 1.4, 0.0); }
                case 1u: { val = (f2 - f1) * 2.0; }
                case 2u, 3u: { val = id; }
                case 4u: { val = id * smoothstep_fx(0.0, 0.12, f2 - f1); }
                case 5u: { val = (f2 - f1) / max(f2 + f1, 1e-4) * 2.0; }
                case 6u: { val = ((f2 - f1) * 2.0 + id) * 0.5; }
                default: { val = 1.0 - smoothstep_fx(0.0, 0.12, abs(f1 - 0.35)); }
            }
            val = (val - 0.5) * u.p0.x + 0.5;
            switch u.i1.y & 0xffu {
                case 1u: { val = 1.0 / (1.0 + exp(-(val - 0.5) * 4.0)); }
                case 2u: {
                    let m = rem_euclid(val, 2.0);
                    val = select(m, 2.0 - m, m > 1.0);
                }
                default: { val = clamp(val, 0.0, 1.0); }
            }
            if (u.i1.y >> 8u) != 0u {
                val = 1.0 - val;
            }
            return vec4(vec3(srgb_to_linear1(val)), 1.0);
        }
        case OP_LIGHT_LEAKS: {
            // `vfx::LightLeaks::apply`. p0 = (colour 1, intensity), p1 = (colour 2, scale),
            // p2 = (direction, time), i1 = (mode, -, seed)
            let seed = u.i1.zw;
            let s = vec2<f32>(size());
            let scale = u.p1.w; let dx = u.p2.x; let dy = u.p2.y; let t = u.p2.z;
            let uu = pc.x / scale; let vv = pc.y / scale;
            let along = ((pc.x / s.x - 0.5) * dx + (pc.y / s.y - 0.5) * dy) * 2.0;
            let bias = smoothstep_fx(-0.2, 1.0, -along);
            let n = fbm(uu + dx * t * 0.3, vv + dy * t * 0.3, t * 0.15, 3.0, seed) * 0.5 + 0.5;
            let m = fbm(uu * 0.7 + 5.2, vv * 0.7, t * 0.1 + 9.0, 2.0, seed) * 0.5 + 0.5;
            let k = smoothstep_fx(0.35, 0.85, n) * bias * u.p0.w;
            let light = (u.p0.xyz + (u.p1.xyz - u.p0.xyz) * m) * k;
            let o = ld(p);
            let base = unpremul(o);
            var c = blend_simple(2u, base, light);
            if u.i1.x == 1u {
                c = base + light;
            } else if u.i1.x == 2u {
                c = blend_simple(4u, base, base + (light + 0.5 - base) * min(k, 1.0));
            }
            let a = o.a + (1.0 - o.a) * min(k, 1.0);
            return vec4(c * a, a);
        }
        case OP_RAYS: {
            // Volumetric Rays' gather on the (halved) image in the top-left i1.xy: i1.z samples
            // towards the centre p0.xy over length p0.z, nearer ones weighing more
            let r = vec2<i32>(i32(u.i1.x), i32(u.i1.y));
            if p.x >= r.x || p.y >= r.y {
                return vec4(0.0);
            }
            let n = u.i1.z;
            var acc = vec4(0.0);
            var wsum = 0.0;
            for (var i = 0u; i < n; i++) {
                let t = f32(i) / f32(n) * u.p0.z;
                let sp = sample_bilinear_in(pc.x + (u.p0.x - pc.x) * t, pc.y + (u.p0.y - pc.y) * t, r);
                let wgt = 1.0 - f32(i) / f32(n) * 0.6;
                acc += sp * wgt;
                wsum += wgt;
            }
            return acc / wsum;
        }
        case OP_COLOR_EMBOSS: {
            // `vfx::ColorEmboss::apply` (on straight colour, as `Image::map_rgb`). p0 = (relief
            // offset, contrast, blend)
            let o = ld(p);
            if o.a <= 1e-6 {
                return o;
            }
            let a = sample_clamped(pc.x + u.p0.x, pc.y + u.p0.y);
            let b = sample_clamped(pc.x - u.p0.x, pc.y - u.p0.y);
            let d = luma709(unpremul(a)) - luma709(unpremul(b));
            let v = enc(o.rgb / o.a);
            let e = clamp(v + d * u.p0.z * 2.0, vec3(0.0), vec3(1.0));
            return vec4(dec(e + (v - e) * u.p0.w) * o.a, o.a);
        }
        case OP_SHADOW_INIT: {
            // distance 0 on the opaque parts, "infinite" elsewhere (red)
            return vec4(select(3.0e38, 0.0, ld(p).a > 0.5), 0.0, 0.0, 0.0);
        }
        case OP_SHADOW_PASS: {
            // one doubling pass: the distance s back along the shadow, + s. p0 = (direction, s)
            var v = ld(p).r;
            let s = u.p0.z;
            let sx = round_away(f32(p.x) - u.p0.x * s);
            let sy = round_away(f32(p.y) - u.p0.y * s);
            let sz = vec2<f32>(size());
            if sx >= 0.0 && sy >= 0.0 && sx < sz.x && sy < sz.y {
                v = min(v, ld(vec2<i32>(i32(sx), i32(sy))).r + s);
            }
            return vec4(v, 0.0, 0.0, 0.0);
        }
        case OP_SHADOW_SHADE: {
            // p0 = (reach, length, opacity), i1.x = fade
            let v = ld(p).r;
            var k = 0.0;
            if v <= u.p0.x {
                k = select(1.0, 1.0 - v / u.p0.y, u.i1.x != 0u) * u.p0.z;
            }
            return vec4(k, 0.0, 0.0, 0.0);
        }
        case OP_SHADOW_COMBINE: {
            // src: the softened shadow (red), aux: the original; p0.xyz = colour, i1.x = only
            let a = ld(p).r;
            let sh = vec4(u.p0.xyz * a, a);
            if u.i1.x != 0u {
                return sh;
            }
            let o = textureLoad(aux, p, 0);
            return o + sh * (1.0 - o.a);
        }
        case OP_BRUSH_STROKES: {
            // `vfx::BrushStrokes::apply`. p0 = (angle, size, length, randomness), p1.xy = (cell,
            // blend), i1 = (steps, surface)
            let size = u.p0.y; let len = u.p0.z; let cell = u.p1.x;
            let ci = vec2<i32>(floor(pc / cell));
            let jit = (hash01_u(ci.x, ci.y, 1, vec2(77u, 0u)) - 0.5) * u.p0.w * 1.5707964;
            let a = u.p0.x + jit;
            let dir = vec2(cos(a), -sin(a));
            let nrm = vec2(-dir.y, dir.x);
            let steps = u.i1.x;
            var acc = vec4(0.0);
            var n = 0.0;
            for (var i = 0u; i < steps; i++) {
                let t = (f32(i) / f32(steps - 1u) - 0.5) * len;
                for (var j = 0; j < 3; j++) {
                    let sv = f32(j - 1) * 0.5;
                    let q = pc + dir * t + nrm * sv * size;
                    acc += sample_clamped(q.x, q.y);
                    n += 1.0;
                }
            }
            let perp = dot(pc, nrm);
            let bristle = 1.0 + 0.1 * noise3(perp / max(size, 1.0), dot(pc, dir) / max(len, 1.0), f32(ci.x) * 0.37, vec2(5u, 0u));
            var o = acc / n;
            o = vec4(o.rgb * bristle, o.a);
            let cov = min(0.75 + 0.25 * hash01_u(ci.x, ci.y, 3, vec2(77u, 0u)), 1.0);
            switch u.i1.y {
                case 1u: { o *= cov; }
                case 2u, 3u: {
                    let bg = select(0.0, 1.0, u.i1.y == 2u);
                    let f = o * cov;
                    o = f + vec4(bg, bg, bg, 1.0) * (1.0 - f.a);
                }
                default: {}
            }
            let orig = ld(p);
            return o + (orig - o) * u.p1.y;
        }
        case OP_GRADIENT_WIPE: {
            // Gradient Wipe by the layer's own display luma, `wipe_alpha`. p0.xy = (completion,
            // softness), i1.x = invert
            let o = ld(p);
            var g = linear_to_srgb1(clamp(luma709(o.rgb), 0.0, 1.0));
            if u.i1.x != 0u {
                g = 1.0 - g;
            }
            let c = u.p0.x; let soft = u.p0.y;
            var a = 0.0;
            if soft <= 1e-4 {
                a = select(0.0, 1.0, c <= 0.0 || g >= c);
            } else {
                let t = c * (1.0 + soft);
                a = clamp((g - t + soft) / soft, 0.0, 1.0);
            }
            return o * a;
        }
        case OP_BLOCK_DISSOLVE: {
            // `vfx::BlockDissolve::apply`. p0 = (completion, block w, h, feather), i1.x = soft
            let o = ld(p);
            let c = u.p0.x; let fe = u.p0.w;
            if c >= 1.0 {
                return o * 0.0;
            }
            let r = hash01_u(i32(f32(p.x) / u.p0.y), i32(f32(p.y) / u.p0.z), 0, vec2(41u, 0u));
            var a = select(0.0, 1.0, r >= c);
            if u.i1.x != 0u && fe > 0.0 {
                a = smoothstep_fx(c - fe, c + fe, r);
            }
            if a < 1.0 {
                return o * a;
            }
            return o;
        }
        case OP_LINEAR_WIPE: {
            // `vfx::LinearWipe::apply` with `wipe_alpha`. p0 = (completion, direction, low end),
            // p1.xy = (extent, softness)
            let g = (pc.x * u.p0.y + pc.y * u.p0.z - u.p0.w) / u.p1.x;
            let c = u.p0.x; let soft = u.p1.y;
            var a = 0.0;
            if soft <= 1e-4 {
                a = select(0.0, 1.0, c <= 0.0 || g >= c);
            } else {
                let t = c * (1.0 + soft);
                a = clamp((g - t + soft) / soft, 0.0, 1.0);
            }
            return ld(p) * a;
        }
        case OP_ROUGHEN: {
            // `vfx::RoughenEdges::apply`. src: the border depth (red), aux: the original.
            // p0 = (sharpness, influence, scale, stretch), p1 = (offset, complexity, evolution),
            // p2.xyz = edge colour, i1 = (edge type, -, seed)
            var o = textureLoad(aux, p, 0);
            if o.a <= 1e-6 {
                return o;
            }
            let kind = u.i1.x; let seed = u.i1.zw;
            let scale = u.p0.z; let stretch = u.p0.w;
            let uu = (f32(p.x) + u.p1.x) / (scale * stretch);
            let vv = (f32(p.y) + u.p1.y) * stretch / scale;
            var n = fbm(uu, vv, u.p1.w, u.p1.z, seed);
            if kind == 3u {
                n = 1.0 - 2.0 * abs(n);
            }
            let d = ld(p).r;
            var k = clamp((d - 0.5 + n * u.p0.y * 0.5) * (1.0 + u.p0.x * 4.0) + 0.5, 0.0, 1.0);
            if kind == 2u {
                k = select(0.0, 1.0, k > 0.5);
            }
            if kind >= 4u && kind <= 7u {
                let hole = fbm(uu * 2.3 + 11.0, vv * 2.3, u.p1.w, u.p1.z, add64(seed, 1u));
                if d < 0.97 && hole > 0.25 {
                    k *= 1.0 - smoothstep_fx(0.25, 0.4, hole) * (1.0 - d);
                }
            }
            if (kind == 1u || kind == 5u || kind == 7u) && d < 0.97 {
                let t = min((1.0 - d) * 1.5, 1.0);
                let c = unpremul(o);
                o = vec4((c + (u.p2.xyz - c) * t) * o.a, o.a);
            }
            if kind == 6u {
                let l = select(0.0, 1.0, luma709(enc(unpremul(o))) > 0.5);
                o = vec4(vec3(l * o.a), o.a);
            }
            return o * k;
        }
        case OP_MAGNIFY: {
            // `vfx::Magnify::apply`. p0 = (centre, magnification, size), p1.xy = (feather,
            // opacity), i1 = (square, blend mode)
            let d2 = pc - u.p0.xy;
            var d = length(d2);
            if u.i1.x != 0u {
                d = max(abs(d2.x), abs(d2.y));
            }
            let r = u.p0.w; let fe = u.p1.x;
            var k = clamp(r - d + 0.5, 0.0, 1.0);
            if fe > 0.0 {
                k = clamp((r - d) / fe, 0.0, 1.0);
            }
            k *= u.p1.y;
            let o = ld(p);
            if k <= 0.0 {
                return o;
            }
            let q = u.p0.xy + d2 / u.p0.z;
            let s = sample_bilinear(q.x, q.y);
            let mixed = blend_simple(u.i1.y, unpremul(o), unpremul(s));
            let res = vec4(mixed * s.a, s.a);
            return o + (res - o) * k;
        }
        case OP_STREAK: {
            // one of `streak`'s doubling passes: + the image p0.xy back, × p0.z
            return ld(p) + sample_bilinear(pc.x - u.p0.x, pc.y - u.p0.y) * u.p0.z;
        }
        case OP_EDGES: {
            // `edges` (lights.rs, Sobel on display luma, edges clamped) through the threshold's
            // smoothstep, in red. p0.x = threshold
            let s = size();
            var lv: array<f32, 9>;
            for (var j = 0; j < 3; j++) {
                for (var i = 0; i < 3; i++) {
                    let q = textureLoad(src, clamp(p + vec2(i - 1, j - 1), vec2(0), s - vec2(1)), 0);
                    lv[j * 3 + i] = linear_to_srgb1(clamp(luma709(q.rgb), 0.0, 1.0)) * min(q.a, 1.0);
                }
            }
            let gx = lv[2] + 2.0 * lv[5] + lv[8] - lv[0] - 2.0 * lv[3] - lv[6];
            let gy = lv[6] + 2.0 * lv[7] + lv[8] - lv[0] - 2.0 * lv[1] - lv[2];
            let v = sqrt(gx * gx + gy * gy) / 4.0;
            return vec4(smoothstep_fx(u.p0.x, u.p0.x + 0.1, v), 0.0, 0.0, 0.0);
        }
        case OP_EDGE_FIX: {
            return vec4(min(ld(p).r * 3.0, 1.0), 0.0, 0.0, 0.0);
        }
        case OP_EDGE_LIGHT: {
            // src: the halo, aux: the core (red). p0 = (intensity, colour)
            let v = (textureLoad(aux, p, 0).r * 0.6 + ld(p).r * 1.6) * u.p0.x;
            return vec4(u.p0.yzw * v, min(v, 1.0));
        }
        case OP_NOISE: {
            // p0 = (amount, grain), i1 = (colored, clip, seed lo, seed hi)
            let o = ld(p);
            let a = o.a;
            if a <= 0.0 {
                return o;
            }
            let grain = u.p0.y;
            let gx = u32(f32(p.x) / grain);
            let gy = u32(f32(p.y) / grain);
            let seed = vec2(u.i1.z, u.i1.w);
            let n0 = hash3(gx, gy, seed) - 0.5;
            var ns = vec3(n0);
            if u.i1.x != 0u {
                ns = vec3(n0, hash3(gx, gy, add64(seed, 7777u)) - 0.5, hash3(gx, gy, add64(seed, 99991u)) - 0.5);
            }
            var e = enc(o.rgb / a) + ns * u.p0.x;
            if u.i1.y != 0u {
                e = clamp(e, vec3(0.0), vec3(1.0));
            }
            return vec4(dec(e) * a, a);
        }
        case OP_VFLIP: {
            return ld(vec2(p.x, s.y - 1 - p.y));
        }
        case OP_MIRROR: {
            let c = u.p0.xy; let nrm = u.p0.zw;
            let d = (pc.x - c.x) * nrm.x + (pc.y - c.y) * nrm.y;
            if d > 0.0 {
                return sample_bilinear(pc.x - 2.0 * d * nrm.x, pc.y - 2.0 * d * nrm.y);
            }
            return ld(p);
        }
        case OP_OFFSET: {
            let w = f32(s.x); let h = f32(s.y);
            // dx, dy in 0..w / 0..h, so the shifted coordinate is within (-w, w + 0.5)
            var uu = pc.x - u.p0.x;
            var vv = pc.y - u.p0.y;
            if uu < 0.0 { uu += w; }
            if uu >= w { uu -= w; }
            if vv < 0.0 { vv += h; }
            if vv >= h { vv -= h; }
            let q = sample_clamped(uu, vv);
            let o = ld(p);
            return q + (o - q) * u.p0.z;
        }
        case OP_VIGNETTE: {
            let o = ld(p);
            let a = o.a;
            if a <= 1e-6 {
                return o;
            }
            let amt = u.p0.x;
            if abs(amt) < 1e-5 {
                return o;
            }
            let mid = u.p0.y;
            let round = u.p0.z;
            let feather = u.p0.w;
            let tgt = u.p1.xyz;
            let w = f32(s.x);
            let h = f32(s.y);
            let aspect = w / h;
            var nx = pc.x / w * 2.0 - 1.0;
            let ny = pc.y / h * 2.0 - 1.0;
            if round > 0.0 {
                nx *= 1.0 + (aspect - 1.0) * round;
            }
            let p_exp = select(2.0, 2.0 + (-round) * 6.0, round < 0.0);
            let d = powf(powf(abs(nx), p_exp) + powf(abs(ny), p_exp), 1.0 / p_exp) / powf(2.0, 1.0 / p_exp);
            let edge = smoothstep_fx(mid - feather * 0.5, mid + feather * 0.5, d);
            let c = o.rgb / a;
            let ec = enc(c);
            let res = dec(ec + (tgt - ec) * (edge * abs(amt)));
            return vec4(res * a, a);
        }
        case OP_VIDEO_LIMITER: {
            let o = ld(p);
            let a = o.a;
            if a <= 1e-6 {
                return o;
            }
            let c = o.rgb / a;
            let v = vec3(linear_to_enc_limiter(c.x), linear_to_enc_limiter(c.y), linear_to_enc_limiter(c.z));
            let max_val = u.p0.x;
            let comp = u.p0.y;
            let axis = u.i1.x;
            let warn = u.i1.y != 0u;
            let wc = u.p0.zw;
            let wc_b = u.p1.x;
            let warning_col = vec3(wc.x, wc.y, wc_b);
            let out_enc = limit_video(v, max_val, comp, axis);
            let diff = abs(v - out_enc);
            if warn && (diff.x > 1e-4 || diff.y > 1e-4 || diff.z > 1e-4) {
                return vec4(warning_col * a, a);
            }
            let res = vec3(enc_to_linear_limiter(out_enc.x), enc_to_linear_limiter(out_enc.y), enc_to_linear_limiter(out_enc.z));
            return vec4(res * a, a);
        }
        case OP_LUMETRI: {
            let o = ld(p);
            let a = o.a;
            if a <= 1e-6 {
                return o;
            }
            let c = o.rgb / a;
            let res = lumetri_op(c, p);
            return vec4(res * a, a);
        }
        case OP_HOMOGRAPHY: {
            let denom = u.p1.z * pc.x + u.p1.w * pc.y + u.p2.x;
            if abs(denom) < 1e-6 {
                return vec4(0.0);
            }
            let uu = (u.p0.x * pc.x + u.p0.y * pc.y + u.p0.z) / denom;
            let vv = (u.p0.w * pc.x + u.p1.x * pc.y + u.p1.y) / denom;
            if u.i1.x != 0u {
                if uu < -1e-3 || vv < -1e-3 || uu > 1.0 + 1e-3 || vv > 1.0 + 1e-3 {
                    return vec4(0.0);
                }
                return sample_bilinear(uu * u.p2.y, vv * u.p2.z);
            }
            return sample_edges(uu, vv, u.i1.y);
        }
        case OP_SHUTTER_AFFINE: {
            let n = u.i1.x;
            let glitch = u.i1.y != 0u;
            let edges = u.i1.z;
            if n == 0u {
                return ld(p);
            }
            if !glitch {
                var acc = vec4(0.0);
                for (var i = 0u; i < n; i++) {
                    let r0 = aux_at(i * 2u);
                    let r1 = aux_at(i * 2u + 1u);
                    let uu = r0.x * pc.x + r0.y * pc.y + r0.z;
                    let vv = r1.x * pc.x + r1.y * pc.y + r1.z;
                    acc += sample_edges(uu, vv, edges) * r0.w;
                }
                return acc / f32(n);
            }
            let subframes = max(n / 3u, 1u);
            var acc = vec4(0.0);
            for (var i = 0u; i < subframes; i++) {
                let r0 = aux_at((i * 3u) * 2u); let r1 = aux_at((i * 3u) * 2u + 1u);
                let g0 = aux_at((i * 3u + 1u) * 2u); let g1 = aux_at((i * 3u + 1u) * 2u + 1u);
                let b0 = aux_at((i * 3u + 2u) * 2u); let b1 = aux_at((i * 3u + 2u) * 2u + 1u);
                let sr = sample_edges(r0.x * pc.x + r0.y * pc.y + r0.z, r1.x * pc.x + r1.y * pc.y + r1.z, edges);
                let sg = sample_edges(g0.x * pc.x + g0.y * pc.y + g0.z, g1.x * pc.x + g1.y * pc.y + g1.z, edges);
                let sb = sample_edges(b0.x * pc.x + b0.y * pc.y + b0.z, b1.x * pc.x + b1.y * pc.y + b1.z, edges);
                acc += vec4(sr.r, sg.g, sb.b, max(sg.a, max(sr.a, sb.a)));
            }
            return acc / f32(subframes);
        }
        case OP_FC_TURBULENCE: {
            let amount = u.p0.x;
            let sz = u.p0.y;
            let cplx = u.p0.z;
            let tau = u.p0.w;
            let ox = u.p1.x;
            let oy = u.p1.y;
            let seed = vec2<u32>(u.i1.w, bitcast<u32>(u.p1.z));
            let uu = pc.x / sz + ox;
            let vv = pc.y / sz + oy;
            var dx = fbm(uu, vv, tau, cplx, seed) * amount;
            var dy = fbm(uu + 31.7, vv - 17.3, tau, cplx, add64(seed, 1u)) * amount;
            if u.i1.x == 1u { dy = 0.0; }
            if u.i1.x == 2u { dx = 0.0; }
            let sw = f32(s.x); let sh = f32(s.y);
            let fall = max(sz, 8.0);
            let lr = smoothstep_fx(0.0, fall, min(pc.x, sw - pc.x));
            let tb = smoothstep_fx(0.0, fall, min(pc.y, sh - pc.y));
            var keep = 1.0;
            switch u.i1.y {
                case 1u: { keep = lr * tb; }
                case 2u: { keep = lr; }
                case 3u: { keep = tb; }
                default: {}
            }
            return sample_edges(pc.x + dx * keep, pc.y + dy * keep, u.i1.z);
        }
        case OP_FC_DISPLACE: {
            let mode = u.i1.x;
            let edges = u.i1.y;
            let seed = vec2<u32>(u.i1.z, u.i1.w);
            let mh = u.p0.x; let mv = u.p0.y; let sz = u.p0.z; let spd = u.p0.w; let tt = u.p1.x;
            var q = pc;
            switch mode {
                case 1u: {
                    let uu = pc.x / sz; let vv = pc.y / sz + tt * spd;
                    let lift = 0.4 + 0.6 * (1.0 - pc.y / f32(s.y));
                    q = vec2(pc.x + fbm(uu, vv, tt * 0.4, 3.0, seed) * mh * lift, pc.y + fbm(uu + 19.1, vv, tt * 0.4, 3.0, add64(seed, 1u)) * mv * lift);
                }
                case 2u: {
                    let tau = 6.28318530718;
                    let ph = tt * spd * tau;
                    let uu = pc.x / sz * tau; let vv = pc.y / sz * tau;
                    let dx = sin(vv + ph) * 0.7 + sin(uu * 0.37 + vv * 0.61 + ph * 1.3) * 0.3;
                    let dy = sin(uu + ph * 0.8) * 0.7 + sin(uu * 0.53 - vv * 0.29 + ph * 1.1) * 0.3;
                    q = vec2(pc.x + dx * mh, pc.y + dy * mv);
                }
                case 3u: {
                    let cell = max(sz / 30.0, 1.0);
                    let cx_ = i32(trunc(pc.x / cell)); let cy_ = i32(trunc(pc.y / cell));
                    let rx = hash01_u(cx_, cy_, 0, seed) * 2.0 - 1.0;
                    let ry = hash01_u(cx_, cy_, 1, seed) * 2.0 - 1.0;
                    q = vec2(pc.x + rx * mh, pc.y + ry * mv);
                }
                default: {
                    let band = max(sz / 4.0, 2.0);
                    let step_i = i32(floor(tt * max(spd, 0.01) * 6.0));
                    let b = i32(trunc(pc.y / band));
                    if hash01_u(b, step_i, 2, seed) > 0.7 {
                        let dx = (hash01_u(b, step_i, 3, seed) * 2.0 - 1.0) * mh;
                        let dy = (hash01_u(b, step_i, 4, seed) * 2.0 - 1.0) * mv * 0.2;
                        q = vec2(pc.x + dx, pc.y + dy);
                    }
                }
            }
            return sample_edges(q.x, q.y, edges);
        }
        case OP_FC_GLOW_SRC: {
            let o = ld(p);
            let a = o.a;
            let un = select(vec3(0.0), o.rgb / a, a > 1e-6);
            var m = 0.0;
            if u.i1.x == 1u {
                m = a;
            } else if u.i1.x == 2u {
                let d = length(un - u.p1.xyz);
                m = (1.0 - smoothstep_fx(u.p0.z * 0.5, u.p0.z, d)) * a;
            } else {
                let l = linear_to_srgb1(clamp(luma709(un), 0.0, 1.0));
                m = smoothstep_fx(u.p0.x, u.p0.y, l) * a;
            }
            if u.i1.y != 0u {
                m = a - m;
            }
            let c = select(un * m, u.p2.xyz * m, u.i1.z == 1u || u.i1.z == 2u);
            return vec4(c, m);
        }
        case OP_FC_GLOW_FINISH: {
            let orig = textureLoad(aux, p, 0);
            var q = ld(p);
            let col_src = u.i1.x;
            let chroma = u.p0.w;
            if col_src == 2u {
                let iv = clamp(q.a, 0.0, 1.0);
                q = vec4((u.p2.xyz + (u.p1.xyz - u.p2.xyz) * sqrt(iv)) * iv, q.a);
            }
            if chroma > 0.05 {
                var qr = sample_bilinear(pc.x - chroma, pc.y);
                var qb = sample_bilinear(pc.x + chroma, pc.y);
                if col_src == 2u {
                    let ir = clamp(qr.a, 0.0, 1.0);
                    qr.r = (u.p2.x + (u.p1.x - u.p2.x) * sqrt(ir)) * ir;
                    let ib = clamp(qb.a, 0.0, 1.0);
                    qb.b = (u.p2.z + (u.p1.z - u.p2.z) * sqrt(ib)) * ib;
                }
                q = vec4(qr.r, q.g, qb.b, q.a);
            }
            let l = luma709(q.rgb);
            let l1 = min(l, 1.0);
            let sat = u.p0.x; let hot = u.p0.y; let gain = u.p0.z;
            let sat_rgb = vec3(l) + (q.rgb - vec3(l)) * sat;
            let g_rgb = max(sat_rgb + (vec3(l1) - sat_rgb) * hot * l1, vec3(0.0)) * gain;
            let cover = select(1.0, 1.0 - orig.a, u.i1.y != 0u);
            let add_c = g_rgb * cover;
            var out_rgb = vec3(0.0);
            switch u.i1.z {
                case 0u: { out_rgb = orig.rgb + add_c; }
                case 2u: { out_rgb = max(orig.rgb, add_c); }
                default: { out_rgb = orig.rgb + add_c - min(orig.rgb, vec3(1.0)) * min(add_c, vec3(1.0)); }
            }
            if u.i1.w != 0u {
                out_rgb = vec3(soft_clip_glow(out_rgb.r), soft_clip_glow(out_rgb.g), soft_clip_glow(out_rgb.b));
            }
            let lift = max(add_c.r, max(add_c.g, add_c.b));
            let out_a = min(orig.a + min(lift, 1.0) * (1.0 - orig.a), 1.0);
            return vec4(out_rgb, out_a);
        }
        case OP_MASK_ALPHA: {
            let count = u.i1.x;
            let pt_base = u.i1.y;
            let orig = ld(p);
            if count == 0u {
                return orig;
            }
            let h0 = aux_at(0u);
            var acc = mask_mode_start(bitcast<u32>(h0.z));
            for (var mi = 0u; mi < count; mi++) {
                let h = aux_at(mi * 2u);
                let pf = aux_at(mi * 2u + 1u);
                let start = bitcast<u32>(h.x);
                let mlen = bitcast<u32>(h.y);
                let mode = bitcast<u32>(h.z);
                let inv = bitcast<u32>(h.w);
                let feather = pf.x; let expan = pf.y; let op_m = pf.z;
                let band = abs(expan) + max(feather, 1.0) * 0.5 + 1.0;
                var sd = -band;
                if mlen >= 3u {
                    var wind = 0;
                    var d2 = band * band;
                    for (var i = 0u; i < mlen; i++) {
                        let a = mask_pt(pt_base, start + i);
                        let c = mask_pt(pt_base, start + ((i + 1u) % mlen));
                        if (a.y <= pc.y) != (c.y <= pc.y) {
                            let tt = (pc.y - a.y) / (c.y - a.y);
                            if a.x + (c.x - a.x) * tt < pc.x {
                                if c.y > a.y { wind += 1; } else { wind -= 1; }
                            }
                        }
                        d2 = min(d2, mask_seg_dist2(pc, a, c));
                    }
                    let d = sqrt(d2);
                    sd = select(-d, d, wind != 0);
                }
                let cov = mask_falloff(sd + expan, feather);
                let mv = select(op_m * cov, op_m * (1.0 - cov), inv != 0u);
                acc = clamp(mask_combine(mode, acc, mv), 0.0, 1.0);
            }
            return orig * acc;
        }
        default: {
            let o = ld(p);
            let a = o.a;
            if a <= 1e-6 {
                return o;
            }
            return vec4(color_op(op, o.rgb / a) * a, a);
        }
    }
}

@compute @workgroup_size(16, 16)
fn fx_px(@builtin(global_invocation_id) id: vec3<u32>) {
    if id.x >= u.i0.y || id.y >= u.i0.z {
        return;
    }
    let p = vec2<i32>(id.xy);
    textureStore(dst, p, pixel(u.i0.x, p));
}

// A box pass as a running sum along one row (i1.z = 0) or column (1) per invocation: O(1) per
// pixel for any radius, the arithmetic of `effects::box_rows`.
@compute @workgroup_size(64)
fn fx_run(@builtin(global_invocation_id) id: vec3<u32>) {
    let s = size();
    let vertical = u.i1.z != 0u;
    let n = select(s.x, s.y, vertical);
    let lines = select(s.y, s.x, vertical);
    let line = i32(id.x);
    if line >= lines {
        return;
    }
    let r = i32(u.i1.x);
    let repeat = u.i1.y != 0u;
    let inv = 1.0 / f32(2 * r + 1);
    var acc = vec4(0.0);
    for (var i = -r; i <= r; i++) {
        if repeat || (i >= 0 && i < n) {
            let j = clamp(i, 0, n - 1);
            acc += ld(select(vec2(j, line), vec2(line, j), vertical));
        }
    }
    for (var x = 0; x < n; x++) {
        let q = select(vec2(x, line), vec2(line, x), vertical);
        textureStore(dst, q, box_masked(acc * inv, ld(q)));
        let out_i = x - r;
        let in_i = x + r + 1;
        if repeat || out_i >= 0 {
            let j = clamp(out_i, 0, n - 1);
            acc -= ld(select(vec2(j, line), vec2(line, j), vertical));
        }
        if repeat || in_i < n {
            let j = clamp(in_i, 0, n - 1);
            acc += ld(select(vec2(j, line), vec2(line, j), vertical));
        }
    }
}
