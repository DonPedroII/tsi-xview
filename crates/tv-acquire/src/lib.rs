use anyhow::{Context, Result};
use std::path::Path;
use tv_core::RawRadiograph;
use tv_dicom::{load_dicom_file, LoadedDicom};

pub mod sim;
pub mod twain;

#[derive(Debug, Clone)]
pub enum ImportedRadiograph {
    Standard {
        radiograph: RawRadiograph,
        original_filename: String,
    },
    Dicom(Box<LoadedDicom>),
}

/// Imports either a `.dcm` DICOM file, a `.tig` radiograph/photo, or a standard image
/// (`.png`, `.tif`, `.tiff`, `.jpg`, `.bmp`), including extensionless or numeric
/// SOPInstanceUID-named files via magic-byte sniffing.
pub fn import_image_file(path: impl AsRef<Path>) -> Result<ImportedRadiograph> {
    let p = path.as_ref();
    let ext = p
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let original_filename = p
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("imported.png")
        .to_string();

    if ext == "dcm" || ext == "dicom" {
        match load_dicom_file(p) {
            Ok(loaded) => return Ok(ImportedRadiograph::Dicom(Box::new(loaded))),
            Err(dcm_err) => {
                if let Ok(radiograph) = RawRadiograph::load_standard_image(p) {
                    return Ok(ImportedRadiograph::Standard {
                        radiograph,
                        original_filename,
                    });
                }
                return Err(dcm_err);
            }
        }
    }

    match RawRadiograph::load_standard_image(p) {
        Ok(radiograph) => Ok(ImportedRadiograph::Standard {
            radiograph,
            original_filename,
        }),
        Err(img_err) => {
            if let Ok(loaded) = load_dicom_file(p) {
                return Ok(ImportedRadiograph::Dicom(Box::new(loaded)));
            }
            Err(img_err).with_context(|| format!("unsupported or unreadable image {}", p.display()))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sim::{generate_synthetic_radiograph, PhantomKind};

    #[test]
    fn test_synthetic_phantoms_valid() {
        for kind in PhantomKind::ALL {
            let raw = generate_synthetic_radiograph(kind, 1);
            let (exp_w, exp_h) = match kind {
                PhantomKind::DentalPanoramic => (960, 460),
                PhantomKind::DentalCeph => (640, 560),
                _ => (640, 512),
            };
            assert_eq!(raw.width, exp_w);
            assert_eq!(raw.height, exp_h);
            assert_eq!(raw.bits_stored, 12);
            assert_eq!(raw.pixels.len(), (exp_w * exp_h) as usize);
        }
    }

    #[test]
    fn test_import_uid_named_dicom_file() {
        let path = std::env::temp_dir().join(format!(
            "1.2.840.113619.{}.123456",
            uuid::Uuid::new_v4().simple()
        ));
        let pat = tv_core::Patient::new("9001", "Jane", "Doe");
        let study = tv_core::Study::new(pat.id, "Bitewings", "IO");
        let raw = RawRadiograph::from_u16(4, 4, 12, vec![1000; 16]).unwrap();
        let meta = tv_core::XrayImage::new(
            study.id,
            1,
            path.to_string_lossy().to_string(),
            "test.123456",
            4,
            4,
            12,
        );

        tv_dicom::export_dicom_file(&path, &pat, &study, &meta, &raw, "TSIXVIEW").unwrap();

        match import_image_file(&path).unwrap() {
            ImportedRadiograph::Dicom(loaded) => {
                assert_eq!(loaded.radiograph.width, 4);
                assert_eq!(loaded.radiograph.height, 4);
                assert_eq!(loaded.radiograph.bits_stored, 12);
            }
            ImportedRadiograph::Standard { .. } => {
                panic!("Expected DICOM decode for UID-named file");
            }
        }
        let _ = std::fs::remove_file(&path);
    }
}
