//! The SAM 2.1 Hiera-Small files: ONNX exports of Meta's `facebook/sam2.1-hiera-small`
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
pub const PACKAGE_ID: &str = "sam2.1-hiera-small";
/// The name shown to people.
pub const PACKAGE_NAME: &str = "SAM 2.1 Hiera-Small";
/// SPDX licence of the weights.
pub const LICENSE: &str = "Apache-2.0";
/// Where the weights come from.
pub const SOURCE: &str = "https://huggingface.co/onnx-community/sam2.1-hiera-small-ONNX";

macro_rules! hf {
    ($name:literal, $sha:literal, $size:literal) => {
        File {
            name: $name,
            url: concat!("https://huggingface.co/onnx-community/sam2.1-hiera-small-ONNX/resolve/e0218acf80c8609ba2c7e53ef9666927653193fa/onnx/", $name),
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
    hf!("vision_encoder.onnx", "aacf1f7137bb6fffcf6bf166abcfabe28f57a76059254f3fb611c4a64a208119", 467440),
    hf!("vision_encoder.onnx_data", "260fd1f0a34e72a3dc79a739e563b4facc0ba75504818b433a1f808e66637456", 162476288),
    hf!("prompt_encoder_mask_decoder.onnx", "079c59b261f723ff5c6a125e69b0170a957b21c58738c28d2b0394ecd0587d7f", 213114),
    hf!("prompt_encoder_mask_decoder.onnx_data", "f9e59a584ab8ced21fa812c211bc01084204db1c9e92a5ef4fb3a49972b4e864", 20958208),
];

/// `models_dir/sam2.1-hiera-small/`.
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
