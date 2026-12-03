//! PICA suites the host provides, by name and version. Each returns a pointer to a static
//! function table; suites not listed are reported as missing.

use std::ffi::c_void;

pub(crate) fn find(_name: &str, _version: i32) -> Option<*const c_void> {
    None
}
