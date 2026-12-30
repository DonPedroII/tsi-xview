use anyhow::{Context, Result};
use dicom_core::dictionary::DataDictionary;
use dicom_core::header::Header;
use dicom_core::{DataElement, PrimitiveValue, Tag, VR};
use dicom_dictionary_std::{tags, uids};
use dicom_encoding::TransferSyntaxIndex;
use dicom_object::mem::InMemDicomObject;
use dicom_object::{open_file, FileDicomObject, FileMetaTableBuilder, StandardDataDictionary};
use dicom_pixeldata::PixelDecoder;
use dicom_transfer_syntax_registry::{entries, TransferSyntaxRegistry};
use dicom_ul::association::ClientAssociationOptions;
use dicom_ul::pdu::{PDataValue, PDataValueType, Pdu};
use serde::{Deserialize, Serialize};
use std::path::Path;
use tv_core::{PacsDestination, Patient, RawRadiograph, Study, XrayImage};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DicomTagEntry {
    pub tag: String,
    pub vr: String,
    pub name: String,
    pub value: String,
}

#[derive(Debug, Clone)]
pub struct LoadedDicom {
    pub radiograph: RawRadiograph,
    pub patient_name: String,
    pub patient_id: String,
    pub study_uid: String,
    pub study_description: String,
    pub accession_number: String,
    pub modality: String,
    pub body_part: String,
    pub laterality: String,
    pub view_position: String,
    pub pixel_spacing_mm: Option<(f64, f64)>,
    pub window_center: Option<f32>,
    pub window_width: Option<f32>,
    pub tags: Vec<DicomTagEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MwlWorklistItem {
    pub patient_name: String,
    pub patient_id: String,
    pub accession_number: String,
    pub study_description: String,
    pub modality: String,
    pub scheduled_date: String,
    pub study_uid: String,
}

/// Reads all top-level DICOM tags from a `.dcm` file for the Tag Inspector.
pub fn inspect_dicom_tags(path: impl AsRef<Path>) -> Result<Vec<DicomTagEntry>> {
    let obj = open_file(path.as_ref())
        .with_context(|| format!("failed to open DICOM file {}", path.as_ref().display()))?;
    Ok(extract_tag_entries(&obj))
}

fn extract_tag_entries(obj: &FileDicomObject<InMemDicomObject>) -> Vec<DicomTagEntry> {
    let mut entries = Vec::new();
    let dict = StandardDataDictionary;
    for elem in obj.iter() {
        let tag = elem.tag();
        let name = dict
            .by_tag(tag)
            .map(|e| e.alias.to_string())
            .unwrap_or_else(|| "Private/Unknown".to_string());
        let val = if tag == tags::PIXEL_DATA {
            "<Pixel Data>".to_string()
        } else {
            elem.to_str()
                .map(|s| s.into_owned())
                .unwrap_or_else(|_| format!("<{:?}>", elem.vr()))
        };
        entries.push(DicomTagEntry {
            tag: format!("({:04X},{:04X})", tag.group(), tag.element()),
            vr: format!("{:?}", elem.vr()),
            name,
            value: val,
        });
    }
    entries
}

fn get_str_tag(obj: &FileDicomObject<InMemDicomObject>, tag: Tag) -> String {
    obj.element(tag)
        .ok()
        .and_then(|e| e.to_str().ok())
        .map(|s| s.trim().to_string())
        .unwrap_or_default()
}

/// Loads pixel data and clinical metadata from a `.dcm` file.
pub fn load_dicom_file(path: impl AsRef<Path>) -> Result<LoadedDicom> {
    let obj = open_file(path.as_ref())
        .with_context(|| format!("failed to open DICOM file {}", path.as_ref().display()))?;

    let decoded = obj
        .decode_pixel_data()
        .context("failed to decode DICOM pixel data")?;

    let width = decoded.columns();
    let height = decoded.rows();
    let bits_stored = decoded.bits_stored().clamp(8, 16);
    let samples = decoded.samples_per_pixel().max(1) as usize;

    let raw_u16: Vec<u16> = if bits_stored > 8 {
        let vals: Vec<u16> = decoded
            .to_vec::<u16>()
            .context("failed to extract 16-bit DICOM pixel buffer")?;
        if samples == 1 {
            vals
        } else {
            vals.chunks_exact(samples)
                .map(|c| ((c[0] as u32 + c[1] as u32 + c[2] as u32) / 3) as u16)
                .collect()
        }
    } else {
        let vals: Vec<u8> = decoded
            .to_vec::<u8>()
            .context("failed to extract 8-bit DICOM pixel buffer")?;
        if samples == 1 {
            vals.into_iter().map(|v| v as u16).collect()
        } else {
            vals.chunks_exact(samples)
                .map(|c| (c[0] as u16 + c[1] as u16 + c[2] as u16) / 3)
                .collect()
        }
    };

    // Invert MONOCHROME1 so bone/dense tissue is consistently bright like MONOCHROME2.
    let photometric = get_str_tag(&obj, tags::PHOTOMETRIC_INTERPRETATION);
    let max_val = ((1u32 << bits_stored) - 1) as u16;
    let pixels = if photometric.eq_ignore_ascii_case("MONOCHROME1") {
        raw_u16.into_iter().map(|v| max_val.saturating_sub(v)).collect()
    } else {
        raw_u16
    };

    let radiograph = RawRadiograph::from_u16(width, height, bits_stored, pixels)?;

    let pixel_spacing_mm = obj
        .element(tags::PIXEL_SPACING)
        .ok()
        .and_then(|e| e.to_multi_float64().ok())
        .and_then(|v| if v.len() >= 2 { Some((v[0], v[1])) } else { None })
        .or_else(|| {
            obj.element(tags::IMAGER_PIXEL_SPACING)
                .ok()
                .and_then(|e| e.to_multi_float64().ok())
                .and_then(|v| if v.len() >= 2 { Some((v[0], v[1])) } else { None })
        });

    let window_center = obj
        .element(tags::WINDOW_CENTER)
        .ok()
        .and_then(|e| e.to_float32().ok());
    let window_width = obj
        .element(tags::WINDOW_WIDTH)
        .ok()
        .and_then(|e| e.to_float32().ok());

    let tags_list = extract_tag_entries(&obj);

    Ok(LoadedDicom {
        radiograph,
        patient_name: get_str_tag(&obj, tags::PATIENT_NAME),
        patient_id: get_str_tag(&obj, tags::PATIENT_ID),
        study_uid: get_str_tag(&obj, tags::STUDY_INSTANCE_UID),
        study_description: get_str_tag(&obj, tags::STUDY_DESCRIPTION),
        accession_number: get_str_tag(&obj, tags::ACCESSION_NUMBER),
        modality: get_str_tag(&obj, tags::MODALITY),
        body_part: get_str_tag(&obj, tags::BODY_PART_EXAMINED),
        laterality: get_str_tag(&obj, tags::LATERALITY),
        view_position: get_str_tag(&obj, tags::VIEW_POSITION),
        pixel_spacing_mm,
        window_center,
        window_width,
        tags: tags_list,
    })
}

/// Builds a Secondary Capture / Digital X-Ray DICOM object from an internal image record.
pub fn build_dicom_object(
    patient: &Patient,
    study: &Study,
    meta: &XrayImage,
    raw: &RawRadiograph,
    local_ae: &str,
) -> Result<FileDicomObject<InMemDicomObject>> {
    let mut obj = InMemDicomObject::new_empty();

    let patient_name = if patient.last_name.is_empty() && patient.first_name.is_empty() {
        patient.patient_id_number.clone()
    } else {
        format!("{}^{}", patient.last_name, patient.first_name)
    };

    obj.put(DataElement::new(
        tags::SOP_CLASS_UID,
        VR::UI,
        PrimitiveValue::from(uids::DIGITAL_X_RAY_IMAGE_STORAGE_FOR_PRESENTATION),
    ));
    obj.put(DataElement::new(
        tags::SOP_INSTANCE_UID,
        VR::UI,
        PrimitiveValue::from(meta.sop_instance_uid.as_str()),
    ));
    obj.put(DataElement::new(
        tags::STUDY_INSTANCE_UID,
        VR::UI,
        PrimitiveValue::from(study.study_uid.as_str()),
    ));
    obj.put(DataElement::new(
        tags::SERIES_INSTANCE_UID,
        VR::UI,
        PrimitiveValue::from(meta.series_uid.as_str()),
    ));
    obj.put(DataElement::new(
        tags::PATIENT_NAME,
        VR::PN,
        PrimitiveValue::from(patient_name.as_str()),
    ));
    obj.put(DataElement::new(
        tags::PATIENT_ID,
        VR::LO,
        PrimitiveValue::from(patient.patient_id_number.as_str()),
    ));
    if let Some(dob) = patient.dob {
        obj.put(DataElement::new(
            tags::PATIENT_BIRTH_DATE,
            VR::DA,
            PrimitiveValue::from(dob.format("%Y%m%d").to_string()),
        ));
    }
    obj.put(DataElement::new(
        tags::PATIENT_SEX,
        VR::CS,
        PrimitiveValue::from(patient.gender.as_str()),
    ));
    obj.put(DataElement::new(
        tags::STUDY_DATE,
        VR::DA,
        PrimitiveValue::from(study.study_date.format("%Y%m%d").to_string()),
    ));
    obj.put(DataElement::new(
        tags::ACCESSION_NUMBER,
        VR::SH,
        PrimitiveValue::from(study.accession_number.as_str()),
    ));
    obj.put(DataElement::new(
        tags::STUDY_DESCRIPTION,
        VR::LO,
        PrimitiveValue::from(study.study_description.as_str()),
    ));
    obj.put(DataElement::new(
        tags::MODALITY,
        VR::CS,
        PrimitiveValue::from(if study.modality.is_empty() { "DX" } else { study.modality.as_str() }),
    ));
    if !meta.body_part.is_empty() {
        obj.put(DataElement::new(
            tags::BODY_PART_EXAMINED,
            VR::CS,
            PrimitiveValue::from(meta.body_part.as_str()),
        ));
    }
    if !meta.laterality.is_empty() {
        obj.put(DataElement::new(
            tags::LATERALITY,
            VR::CS,
            PrimitiveValue::from(meta.laterality.as_str()),
        ));
    }
    if !meta.view_position.is_empty() {
        obj.put(DataElement::new(
            tags::VIEW_POSITION,
            VR::CS,
            PrimitiveValue::from(meta.view_position.as_str()),
        ));
    }
    if let Some((sx, sy)) = meta.pixel_spacing_mm {
        obj.put(DataElement::new(
            tags::PIXEL_SPACING,
            VR::DS,
            PrimitiveValue::from(format!("{:.6}\\{:.6}", sx, sy)),
        ));
    }

    let bits_stored = raw.bits_stored.clamp(8, 16);
    let bits_allocated: u16 = if bits_stored > 8 { 16 } else { 8 };
    let high_bit = bits_stored - 1;

    obj.put(DataElement::new(
        tags::SAMPLES_PER_PIXEL,
        VR::US,
        PrimitiveValue::from(1u16),
    ));
    obj.put(DataElement::new(
        tags::PHOTOMETRIC_INTERPRETATION,
        VR::CS,
        PrimitiveValue::from("MONOCHROME2"),
    ));
    obj.put(DataElement::new(
        tags::ROWS,
        VR::US,
        PrimitiveValue::from(raw.height as u16),
    ));
    obj.put(DataElement::new(
        tags::COLUMNS,
        VR::US,
        PrimitiveValue::from(raw.width as u16),
    ));
    obj.put(DataElement::new(
        tags::BITS_ALLOCATED,
        VR::US,
        PrimitiveValue::from(bits_allocated),
    ));
    obj.put(DataElement::new(
        tags::BITS_STORED,
        VR::US,
        PrimitiveValue::from(bits_stored),
    ));
    obj.put(DataElement::new(
        tags::HIGH_BIT,
        VR::US,
        PrimitiveValue::from(high_bit),
    ));
    obj.put(DataElement::new(
        tags::PIXEL_REPRESENTATION,
        VR::US,
        PrimitiveValue::from(0u16),
    ));
    obj.put(DataElement::new(
        tags::WINDOW_CENTER,
        VR::DS,
        PrimitiveValue::from(format!("{:.1}", meta.adjustments.window_center)),
    ));
    obj.put(DataElement::new(
        tags::WINDOW_WIDTH,
        VR::DS,
        PrimitiveValue::from(format!("{:.1}", meta.adjustments.window_width)),
    ));

    let pixel_bytes: Vec<u8> = if bits_allocated == 16 {
        let mut bytes = Vec::with_capacity(raw.pixels.len() * 2);
        for &p in &raw.pixels {
            bytes.extend_from_slice(&p.to_le_bytes());
        }
        bytes
    } else {
        raw.pixels.iter().map(|&p| (p & 0xFF) as u8).collect()
    };

    obj.put(DataElement::new(
        tags::PIXEL_DATA,
        if bits_allocated == 16 { VR::OW } else { VR::OB },
        PrimitiveValue::from(pixel_bytes),
    ));

    let file_obj = obj.with_meta(
        FileMetaTableBuilder::new()
            .transfer_syntax(uids::EXPLICIT_VR_LITTLE_ENDIAN)
            .media_storage_sop_class_uid(uids::DIGITAL_X_RAY_IMAGE_STORAGE_FOR_PRESENTATION)
            .media_storage_sop_instance_uid(meta.sop_instance_uid.as_str())
            .source_application_entity_title(local_ae),
    )?;
    Ok(file_obj)
}

pub fn export_dicom_file(
    out_path: impl AsRef<Path>,
    patient: &Patient,
    study: &Study,
    meta: &XrayImage,
    raw: &RawRadiograph,
    local_ae: &str,
) -> Result<()> {
    let file_obj = build_dicom_object(patient, study, meta, raw, local_ae)?;
    file_obj
        .write_to_file(out_path.as_ref())
        .with_context(|| format!("failed to write DICOM file {}", out_path.as_ref().display()))?;
    Ok(())
}

/// Performs a DICOM C-ECHO Verification against a PACS/MWL SCP.
pub fn pacs_c_echo(local_ae: &str, dest: &PacsDestination) -> Result<String> {
    let addr = format!("{}:{}", dest.host, dest.port);
    let mut assoc = ClientAssociationOptions::new()
        .calling_ae_title(local_ae)
        .called_ae_title(&dest.ae_title)
        .with_abstract_syntax(uids::VERIFICATION)
        .establish(&addr)
        .with_context(|| format!("C-ECHO association failed to {} ({})", dest.ae_title, addr))?;

    let pc_id = assoc
        .presentation_contexts()
        .first()
        .map(|pc| pc.id)
        .context("no accepted presentation context for Verification SOP Class")?;

    // Minimal C-ECHO-RQ DIMSE command dataset (Explicit/Implicit Little Endian Command)
    let mut cmd = InMemDicomObject::new_empty();
    cmd.put(DataElement::new(
        tags::AFFECTED_SOP_CLASS_UID,
        VR::UI,
        PrimitiveValue::from(uids::VERIFICATION),
    ));
    cmd.put(DataElement::new(
        tags::COMMAND_FIELD,
        VR::US,
        PrimitiveValue::from(0x0030u16), // C-ECHO-RQ
    ));
    cmd.put(DataElement::new(
        tags::MESSAGE_ID,
        VR::US,
        PrimitiveValue::from(1u16),
    ));
    cmd.put(DataElement::new(
        tags::COMMAND_DATA_SET_TYPE,
        VR::US,
        PrimitiveValue::from(0x0101u16), // No dataset
    ));

    let mut cmd_bytes = Vec::new();
    cmd.write_dataset_with_ts(
        &mut cmd_bytes,
        &entries::IMPLICIT_VR_LITTLE_ENDIAN.erased(),
    )?;

    assoc.send(&Pdu::PData {
        data: vec![PDataValue {
            presentation_context_id: pc_id,
            value_type: PDataValueType::Command,
            is_last: true,
            data: cmd_bytes,
        }],
    })?;

    let rsp = assoc.receive()?;
    let _ = assoc.release();
    Ok(format!("C-ECHO succeeded from {} ({:?})", dest.ae_title, std::mem::discriminant(&rsp)))
}

/// Sends an X-ray image to a PACS destination via DICOM C-STORE.
pub fn pacs_c_store(
    local_ae: &str,
    dest: &PacsDestination,
    patient: &Patient,
    study: &Study,
    meta: &XrayImage,
    raw: &RawRadiograph,
) -> Result<String> {
    let file_obj = build_dicom_object(patient, study, meta, raw, local_ae)?;
    let addr = format!("{}:{}", dest.host, dest.port);
    let mut assoc = ClientAssociationOptions::new()
        .calling_ae_title(local_ae)
        .called_ae_title(&dest.ae_title)
        .with_abstract_syntax(uids::DIGITAL_X_RAY_IMAGE_STORAGE_FOR_PRESENTATION)
        .establish(&addr)
        .with_context(|| format!("C-STORE association failed to {} ({})", dest.ae_title, addr))?;

    let pc = assoc
        .presentation_contexts()
        .first()
        .cloned()
        .context("PACS rejected Digital X-Ray Storage presentation context")?;

    let mut cmd = InMemDicomObject::new_empty();
    cmd.put(DataElement::new(
        tags::AFFECTED_SOP_CLASS_UID,
        VR::UI,
        PrimitiveValue::from(uids::DIGITAL_X_RAY_IMAGE_STORAGE_FOR_PRESENTATION),
    ));
    cmd.put(DataElement::new(
        tags::COMMAND_FIELD,
        VR::US,
        PrimitiveValue::from(0x0001u16), // C-STORE-RQ
    ));
    cmd.put(DataElement::new(
        tags::MESSAGE_ID,
        VR::US,
        PrimitiveValue::from(1u16),
    ));
    cmd.put(DataElement::new(
        tags::PRIORITY,
        VR::US,
        PrimitiveValue::from(0x0000u16),
    ));
    cmd.put(DataElement::new(
        tags::COMMAND_DATA_SET_TYPE,
        VR::US,
        PrimitiveValue::from(0x0000u16), // Dataset present
    ));
    cmd.put(DataElement::new(
        tags::AFFECTED_SOP_INSTANCE_UID,
        VR::UI,
        PrimitiveValue::from(meta.sop_instance_uid.as_str()),
    ));

    let mut cmd_bytes = Vec::new();
    cmd.write_dataset_with_ts(
        &mut cmd_bytes,
        &entries::IMPLICIT_VR_LITTLE_ENDIAN.erased(),
    )?;

    let mut ds_bytes = Vec::new();
    let fallback_ts = entries::EXPLICIT_VR_LITTLE_ENDIAN.erased();
    let ts = TransferSyntaxRegistry
        .get(&pc.transfer_syntax)
        .unwrap_or(&fallback_ts);
    file_obj.write_dataset_with_ts(&mut ds_bytes, ts)?;

    assoc.send(&Pdu::PData {
        data: vec![PDataValue {
            presentation_context_id: pc.id,
            value_type: PDataValueType::Command,
            is_last: true,
            data: cmd_bytes,
        }],
    })?;

    // Stream dataset in chunks up to negotiated max PDU length
    let max_chunk = 16384usize;
    let total = ds_bytes.len();
    let mut offset = 0;
    while offset < total {
        let end = (offset + max_chunk).min(total);
        assoc.send(&Pdu::PData {
            data: vec![PDataValue {
                presentation_context_id: pc.id,
                value_type: PDataValueType::Data,
                is_last: end == total,
                data: ds_bytes[offset..end].to_vec(),
            }],
        })?;
        offset = end;
    }

    let _rsp = assoc.receive()?;
    let _ = assoc.release();
    Ok(format!("C-STORE sent SOP {} to {}", meta.sop_instance_uid, dest.ae_title))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_dicom_export_and_reload_roundtrip() {
        let pat = Patient::new("PAT-42", "John", "Smith");
        let study = Study::new(pat.id, "Dental Bitewing", "IO");
        let pixels: Vec<u16> = (0..(32 * 32)).map(|i| ((i * 4) % 4096) as u16).collect();
        let raw = RawRadiograph::from_u16(32, 32, 12, pixels).unwrap();
        let mut img = XrayImage::new(study.id, 1, "x.png", "x.png", 32, 32, 12);
        img.pixel_spacing_mm = Some((0.2, 0.2));

        let tmp = std::env::temp_dir().join(format!("tv_test_{}.dcm", uuid::Uuid::new_v4()));
        export_dicom_file(&tmp, &pat, &study, &img, &raw, "TSI_XVIEW").unwrap();

        let loaded = load_dicom_file(&tmp).unwrap();
        let _ = std::fs::remove_file(&tmp);

        assert_eq!(loaded.radiograph.width, 32);
        assert_eq!(loaded.radiograph.height, 32);
        assert_eq!(loaded.radiograph.bits_stored, 12);
        assert_eq!(loaded.patient_id, "PAT-42");
        assert_eq!(loaded.modality, "IO");
        assert_eq!(loaded.radiograph.pixels, raw.pixels);
    }
}
