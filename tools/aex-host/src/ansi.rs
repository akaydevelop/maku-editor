//! The ANSI block of the utility callbacks (`utils->ansi`): C math and string functions.

use std::ffi::c_char;
use std::mem::offset_of;

use after_effects_sys as ae;

#[link(name = "legacy_stdio_definitions")]
unsafe extern "C" {
    fn sprintf(buf: *mut c_char, fmt: *const c_char, ...) -> i32;
    fn strcpy(dst: *mut c_char, src: *const c_char) -> *mut c_char;
}

macro_rules! unary { ($($n:ident => $f:ident),*) => { $( unsafe extern "C" fn $n(x: f64) -> f64 { x.$f() } )* } }
unary!(atan_ => atan, ceil_ => ceil, cos_ => cos, exp_ => exp, fabs_ => abs, floor_ => floor, log_ => ln, log10_ => log10, sin_ => sin, sqrt_ => sqrt, tan_ => tan, asin_ => asin, acos_ => acos);
unsafe extern "C" fn atan2_(y: f64, x: f64) -> f64 { y.atan2(x) }
unsafe extern "C" fn fmod_(x: f64, y: f64) -> f64 { x % y }
unsafe extern "C" fn hypot_(x: f64, y: f64) -> f64 { x.hypot(y) }
unsafe extern "C" fn pow_(x: f64, y: f64) -> f64 { x.powf(y) }

pub(crate) fn install(utils: &mut [usize]) {
    let base = offset_of!(ae::_PF_UtilCallbacks, ansi);
    macro_rules! put { ($($field:ident = $f:expr),*) => { $( utils[(base + offset_of!(ae::PF_ANSICallbacksBlock, $field)) / 8] = $f as *const () as usize; )* } }
    put!(atan = atan_, atan2 = atan2_, ceil = ceil_, cos = cos_, exp = exp_, fabs = fabs_, floor = floor_, fmod = fmod_, hypot = hypot_,
         log = log_, log10 = log10_, pow = pow_, sin = sin_, sqrt = sqrt_, tan = tan_, asin = asin_, acos = acos_,
         sprintf = sprintf, strcpy = strcpy);
}
