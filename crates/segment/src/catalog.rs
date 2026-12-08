//! The SAM 2.1 Hiera-Tiny files: ONNX exports of Meta's `facebook/sam2.1-hiera-tiny`
//! (Apache-2.0) published by `onnx-community`, pinned to one revision.

use std::path::{Path, PathBuf};

/// One file of the model package.
#[derive(Clone, Copy, Debug)]
pub struct File {
    pub name: &'static str,
    pub url: &'static str,
    pub sha256: &'static str,
    pub size: u64,
}

/// The directory name under the models directory.
pub const PACKAGE_ID: &str = "sam2.1-hiera-tiny";
/// The name shown to people.
pub const PACKAGE_NAME: &str = "SAM 2.1 Hiera-Tiny";
/// SPDX licence of the weights.
pub const LICENSE: &str = "Apache-2.0";
/// Where the weights come from.
pub const SOURCE: &str = "https://huggingface.co/onnx-community/sam2.1-hiera-tiny-ONNX";

macro_rules! hf {
    ($name:literal, $sha:literal, $size:literal) => {
        File {
            name: $name,
            url: concat!("https://huggingface.co/onnx-community/sam2.1-hiera-tiny-ONNX/resolve/b9034919d2d898944252ac8984061e0efa48ed21/onnx/", $name),
            sha256: $sha,
            size: $size,
        }
    };
}

/// The image encoder graph and its weights.
pub const ENCODER: &str = "vision_encoder.onnx";
/// The prompt encoder and mask decoder graph and its weights.
pub const DECODER: &str = "prompt_encoder_mask_decoder.onnx";

/// Every file of the package.
pub const FILES: [File; 4] = [
    hf!("vision_encoder.onnx", "4f30aacd3aaefbca81a0b7fe4c1fc96345570ea0a6f80ced599493d1b3be2e8c", 354238),
    hf!("vision_encoder.onnx_data", "e83df9866a5afe68ea7f0f721f18f65137fc3acbf0da1c74e946d363e09c69cc", 134084864),
    hf!("prompt_encoder_mask_decoder.onnx", "874414704c5d686db7d206a35f6e15d26563d50c8c4468fccc6739bd7e491dcf", 213114),
    hf!("prompt_encoder_mask_decoder.onnx_data", "e9874d900dd4134ed60eab1e97910327c2419e0b2954485d8fd6e7f1a1470f47", 20958208),
];

/// `models_dir/sam2.1-hiera-tiny/`.
pub fn package_dir(models_dir: &Path) -> PathBuf {
    models_dir.join(PACKAGE_ID)
}

/// Whether every file is present at its expected size (the download verified its SHA-256).
pub fn installed(models_dir: &Path) -> bool {
    let dir = package_dir(models_dir);
    FILES.iter().all(|f| std::fs::metadata(dir.join(f.name)).is_ok_and(|m| m.len() == f.size))
}

/// Bytes still to download.
pub fn missing_bytes(models_dir: &Path) -> u64 {
    let dir = package_dir(models_dir);
    FILES.iter().filter(|f| !std::fs::metadata(dir.join(f.name)).is_ok_and(|m| m.len() == f.size)).map(|f| f.size).sum()
}

/// Bytes of the whole package.
pub fn total_bytes() -> u64 {
    FILES.iter().map(|f| f.size).sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_names_are_flat_and_the_graphs_are_listed() {
        for f in &FILES {
            assert!(!f.name.contains('/'), "{}", f.name);
            assert!(f.url.ends_with(f.name), "{}", f.url);
        }
        assert!(FILES.iter().any(|f| f.name == ENCODER));
        assert!(FILES.iter().any(|f| f.name == DECODER));
    }

    #[test]
    fn a_short_file_is_not_installed() {
        let dir = std::env::temp_dir().join(format!("maku-sam-catalog-{}", std::process::id()));
        let pkg = package_dir(&dir);
        std::fs::create_dir_all(&pkg).unwrap();
        for f in &FILES {
            std::fs::write(pkg.join(f.name), b"short").unwrap();
        }
        assert!(!installed(&dir));
        assert_eq!(missing_bytes(&dir), total_bytes());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
