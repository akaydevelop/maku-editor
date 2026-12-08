//! ONNX Runtime's prebuilt static libraries are built without default-library directives, so the
//! MSVC C++ standard library import library has to be named explicitly when `sam2` links them.
fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    let sam2 = std::env::var_os("CARGO_FEATURE_SAM2").is_some();
    let msvc = std::env::var("CARGO_CFG_TARGET_ENV").is_ok_and(|e| e == "msvc");
    if sam2 && msvc {
        println!("cargo:rustc-link-lib=dylib=msvcprt");
    }
}
