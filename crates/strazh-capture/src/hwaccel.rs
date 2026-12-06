//! Hardware decode argument mapping.
//!
//! Decoding happens in the FFmpeg child, so a hardware decoder must download
//! frames back to system memory before `rawvideo` output. `filter_prefix`
//! adds `hwdownload,format=nv12` for API-based decoders; VideoToolbox already
//! outputs system-memory frames.

use std::path::Path;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HwAccel {
    /// VAAPI (Intel/AMD on Linux): `/dev/dri/renderD128`.
    Vaapi { device: String },
    /// Intel Quick Sync.
    Qsv,
    /// NVIDIA NVDEC.
    Cuda,
    /// macOS VideoToolbox.
    VideoToolbox,
}

impl HwAccel {
    /// Best available backend on this host, if any.
    pub fn detect() -> Option<Self> {
        if Path::new("/dev/nvidia0").exists() {
            return Some(Self::Cuda);
        }

        if Path::new("/dev/dri/renderD128").exists() {
            return Some(Self::Vaapi {
                device: "/dev/dri/renderD128".into(),
            });
        }

        if cfg!(target_os = "macos") {
            return Some(Self::VideoToolbox);
        }

        None
    }

    /// Input-side arguments (`-hwaccel …`), inserted before `-i`.
    pub fn input_args(&self) -> Vec<String> {
        match self {
            Self::Vaapi { device } => vec![
                "-hwaccel".into(),
                "vaapi".into(),
                "-hwaccel_device".into(),
                device.clone(),
                "-hwaccel_output_format".into(),
                "vaapi".into(),
            ],
            Self::Qsv => vec![
                "-hwaccel".into(),
                "qsv".into(),
                "-hwaccel_output_format".into(),
                "qsv".into(),
            ],
            Self::Cuda => vec![
                "-hwaccel".into(),
                "cuda".into(),
                "-hwaccel_output_format".into(),
                "cuda".into(),
            ],
            Self::VideoToolbox => vec!["-hwaccel".into(), "videotoolbox".into()],
        }
    }

    /// Filter prefix that downloads GPU frames to system memory.
    pub fn filter_prefix(&self) -> Option<&'static str> {
        match self {
            Self::Vaapi { .. } | Self::Qsv | Self::Cuda => Some("hwdownload,format=nv12"),
            Self::VideoToolbox => None,
        }
    }

    /// Parse `auto`, `none`, `vaapi`, `qsv`, `cuda`, `videotoolbox`.
    ///
    /// `auto` returns `None` when no device is present, which keeps the
    /// software path working on hosts without hardware decode.
    pub fn parse(value: &str, device: Option<&str>) -> Option<Self> {
        match value {
            "auto" => Self::detect(),
            "none" | "" => None,
            "vaapi" => Some(Self::Vaapi {
                device: device.unwrap_or("/dev/dri/renderD128").to_string(),
            }),
            "qsv" => Some(Self::Qsv),
            "cuda" | "nvdec" => Some(Self::Cuda),
            "videotoolbox" => Some(Self::VideoToolbox),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vaapi_args_download_to_system_memory() {
        let hwaccel = HwAccel::Vaapi {
            device: "/dev/dri/renderD128".into(),
        };
        let args = hwaccel.input_args();

        assert!(args.contains(&"vaapi".to_string()));
        assert!(args.contains(&"/dev/dri/renderD128".to_string()));
        assert_eq!(hwaccel.filter_prefix(), Some("hwdownload,format=nv12"));
    }

    #[test]
    fn videotoolbox_needs_no_download() {
        let hwaccel = HwAccel::VideoToolbox;
        assert_eq!(hwaccel.filter_prefix(), None);
        assert!(hwaccel.input_args().contains(&"videotoolbox".to_string()));
    }

    #[test]
    fn parses_names() {
        assert_eq!(HwAccel::parse("none", None), None);
        assert_eq!(
            HwAccel::parse("vaapi", Some("/dev/dri/renderD129")),
            Some(HwAccel::Vaapi {
                device: "/dev/dri/renderD129".into()
            })
        );
        assert_eq!(HwAccel::parse("cuda", None), Some(HwAccel::Cuda));
        assert_eq!(HwAccel::parse("unknown", None), None);
    }
}
