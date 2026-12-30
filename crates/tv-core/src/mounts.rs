use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MountSlot {
    pub index: usize,
    pub label: String,
    pub body_part: String,
    pub tooth_number: String,
    /// Normalized rectangle `[x, y, w, h]` in `0.0..=1.0`.
    pub rect: [f32; 4],
    pub assigned_image_id: Option<Uuid>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MountTemplate {
    pub id: String,
    pub name: String,
    pub category: String,
    #[serde(default)]
    pub is_custom: bool,
    pub slots: Vec<MountSlot>,
}

impl MountTemplate {
    pub fn presets() -> Vec<Self> {
        vec![
            Self::single_pa(),
            Self::dental_4_bitewing(),
            Self::dental_4bwx_2pa(),
            Self::dental_fmx_18(),
            Self::panoramic(),
            Self::ceph(),
            Self::regular_photos_6(),
            Self::orthodontic_photos_8(),
            Self::orthodontic_photos_9(),
        ]
    }

    pub fn new_custom(name: impl Into<String>) -> Self {
        Self {
            id: format!("custom_{}", Uuid::new_v4().simple()),
            name: name.into(),
            category: "Custom".into(),
            is_custom: true,
            slots: vec![slot(0, "Slot 1", "TOOTH", "", [0.05, 0.05, 0.42, 0.42])],
        }
    }

    pub fn clone_as_custom(&self, new_name: impl Into<String>) -> Self {
        let mut cloned = self.clone();
        cloned.id = format!("custom_{}", Uuid::new_v4().simple());
        cloned.name = new_name.into();
        cloned.category = "Custom".into();
        cloned.is_custom = true;
        for s in &mut cloned.slots {
            s.assigned_image_id = None;
        }
        cloned
    }

    pub fn single_pa() -> Self {
        Self {
            id: "single_pa".into(),
            name: "Single PA".into(),
            category: "Intraoral".into(),
            is_custom: false,
            slots: vec![slot(0, "Single PA", "TOOTH", "", [0.12, 0.05, 0.76, 0.90])],
        }
    }

    pub fn dental_4_bitewing() -> Self {
        Self {
            id: "4bwx".into(),
            name: "4 Bitewings (4-BWX)".into(),
            category: "Bitewing".into(),
            is_custom: false,
            slots: vec![
                slot(0, "R Molar BW", "TOOTH", "1-3,30-32", [0.02, 0.25, 0.22, 0.50]),
                slot(1, "R Premolar BW", "TOOTH", "4-5,28-29", [0.26, 0.25, 0.22, 0.50]),
                slot(2, "L Premolar BW", "TOOTH", "12-13,20-21", [0.52, 0.25, 0.22, 0.50]),
                slot(3, "L Molar BW", "TOOTH", "14-16,17-19", [0.76, 0.25, 0.22, 0.50]),
            ],
        }
    }

    pub fn dental_4bwx_2pa() -> Self {
        Self {
            id: "4bwx_2pa".into(),
            name: "4 Bitewings + 2 PAs".into(),
            category: "Series".into(),
            is_custom: false,
            slots: vec![
                slot(0, "Upper Anterior PA", "TOOTH", "7-10", [0.26, 0.04, 0.22, 0.42]),
                slot(1, "Lower Anterior PA", "TOOTH", "23-26", [0.52, 0.04, 0.22, 0.42]),
                slot(2, "R Molar BW", "TOOTH", "1-3,30-32", [0.02, 0.52, 0.22, 0.42]),
                slot(3, "R Premolar BW", "TOOTH", "4-5,28-29", [0.26, 0.52, 0.22, 0.42]),
                slot(4, "L Premolar BW", "TOOTH", "12-13,20-21", [0.52, 0.52, 0.22, 0.42]),
                slot(5, "L Molar BW", "TOOTH", "14-16,17-19", [0.76, 0.52, 0.22, 0.42]),
            ],
        }
    }

    pub fn dental_fmx_18() -> Self {
        let mut slots = Vec::with_capacity(18);
        let top_labels = ["UR Mol", "UR Pre", "UR Can", "U Cent", "UL Can", "UL Pre", "UL Mol"];
        for (i, lbl) in top_labels.iter().enumerate() {
            let x = 0.02 + (i as f32) * 0.138;
            slots.push(slot(i, lbl, "TOOTH", "", [x, 0.03, 0.125, 0.29]));
        }
        let bw_labels = ["R Mol BW", "R Pre BW", "L Pre BW", "L Mol BW"];
        let bw_xs = [0.02, 0.16, 0.70, 0.84];
        for (i, (lbl, &x)) in bw_labels.iter().zip(bw_xs.iter()).enumerate() {
            slots.push(slot(7 + i, lbl, "TOOTH", "", [x, 0.35, 0.13, 0.29]));
        }
        let bot_labels = ["LR Mol", "LR Pre", "LR Can", "L Cent", "LL Can", "LL Pre", "LL Mol"];
        for (i, lbl) in bot_labels.iter().enumerate() {
            let x = 0.02 + (i as f32) * 0.138;
            slots.push(slot(11 + i, lbl, "TOOTH", "", [x, 0.67, 0.125, 0.29]));
        }
        Self {
            id: "fmx18".into(),
            name: "Full Mouth Series (FMX-18)".into(),
            category: "Full Mouth".into(),
            is_custom: false,
            slots,
        }
    }

    pub fn panoramic() -> Self {
        Self {
            id: "panoramic".into(),
            name: "Panoramic (Pano)".into(),
            category: "Extraoral".into(),
            is_custom: false,
            slots: vec![slot(0, "Panoramic", "JAW", "", [0.03, 0.14, 0.94, 0.72])],
        }
    }

    pub fn ceph() -> Self {
        Self {
            id: "ceph".into(),
            name: "Cephalometric (Ceph)".into(),
            category: "Extraoral".into(),
            is_custom: false,
            slots: vec![slot(0, "Lateral / PA Ceph", "SKULL", "", [0.08, 0.04, 0.84, 0.92])],
        }
    }

    pub fn regular_photos_6() -> Self {
        Self {
            id: "photos_6".into(),
            name: "Regular Photos (6-Photo Clinical)".into(),
            category: "Photos".into(),
            is_custom: false,
            slots: vec![
                slot(0, "Full Face", "FACE", "", [0.02, 0.04, 0.30, 0.43]),
                slot(1, "Smile", "SMILE", "", [0.35, 0.04, 0.30, 0.43]),
                slot(2, "Maxillary Occlusal", "OCCL_U", "", [0.68, 0.04, 0.30, 0.43]),
                slot(3, "Right Buccal", "BUCCAL_R", "", [0.02, 0.52, 0.30, 0.43]),
                slot(4, "Anterior Retracted", "ANT_RET", "", [0.35, 0.52, 0.30, 0.43]),
                slot(5, "Left Buccal", "BUCCAL_L", "", [0.68, 0.52, 0.30, 0.43]),
            ],
        }
    }

    pub fn orthodontic_photos_8() -> Self {
        Self {
            id: "ortho_photos_8".into(),
            name: "Orthodontic Photos (8-Photo Series)".into(),
            category: "Orthodontic".into(),
            is_custom: false,
            slots: vec![
                // Extraoral patient face row
                slot(0, "Face Resting (Frontal)", "FACE_REST", "", [0.02, 0.03, 0.30, 0.29]),
                slot(1, "Face Smiling (Frontal)", "FACE_SMILE", "", [0.35, 0.03, 0.30, 0.29]),
                slot(2, "Face Profile (Lateral)", "FACE_PROFILE", "", [0.68, 0.03, 0.30, 0.29]),
                // Intraoral occlusion middle row
                slot(3, "Right Buccal", "IO_BUCCAL_R", "", [0.02, 0.35, 0.30, 0.29]),
                slot(4, "Anterior Occlusion", "IO_ANT", "", [0.35, 0.35, 0.30, 0.29]),
                slot(5, "Left Buccal", "IO_BUCCAL_L", "", [0.68, 0.35, 0.30, 0.29]),
                // Intraoral arches bottom row
                slot(6, "Maxillary Occlusal", "IO_OCCL_U", "", [0.16, 0.67, 0.31, 0.30]),
                slot(7, "Mandibular Occlusal", "IO_OCCL_L", "", [0.53, 0.67, 0.31, 0.30]),
            ],
        }
    }

    pub fn orthodontic_photos_9() -> Self {
        Self {
            id: "ortho_photos_9".into(),
            name: "Orthodontic Photos (9-Photo w/ Profile Smile)".into(),
            category: "Orthodontic".into(),
            is_custom: false,
            slots: vec![
                slot(0, "Face Resting (Frontal)", "FACE_REST", "", [0.02, 0.03, 0.30, 0.29]),
                slot(1, "Face Smiling (Frontal)", "FACE_SMILE", "", [0.35, 0.03, 0.30, 0.29]),
                slot(2, "Face Profile (Resting)", "FACE_PROFILE", "", [0.68, 0.03, 0.30, 0.29]),
                slot(3, "Right Buccal", "IO_BUCCAL_R", "", [0.02, 0.35, 0.30, 0.29]),
                slot(4, "Anterior Occlusion", "IO_ANT", "", [0.35, 0.35, 0.30, 0.29]),
                slot(5, "Left Buccal", "IO_BUCCAL_L", "", [0.68, 0.35, 0.30, 0.29]),
                slot(6, "Maxillary Occlusal", "IO_OCCL_U", "", [0.02, 0.67, 0.30, 0.29]),
                slot(7, "Mandibular Occlusal", "IO_OCCL_L", "", [0.35, 0.67, 0.30, 0.29]),
                slot(8, "Face Profile / 3-4 Smile", "FACE_PROF_SMILE", "", [0.68, 0.67, 0.30, 0.29]),
            ],
        }
    }
}

fn slot(index: usize, label: &str, body_part: &str, tooth_number: &str, rect: [f32; 4]) -> MountSlot {
    MountSlot {
        index,
        label: label.to_string(),
        body_part: body_part.to_string(),
        tooth_number: tooth_number.to_string(),
        rect,
        assigned_image_id: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_dental_presets_present() {
        let p = MountTemplate::presets();
        assert!(p.iter().any(|m| m.id == "single_pa"));
        assert!(p.iter().any(|m| m.id == "4bwx"));
        assert!(p.iter().any(|m| m.id == "4bwx_2pa" && m.slots.len() == 6));
        assert!(p.iter().any(|m| m.id == "fmx18" && m.slots.len() == 18));
        assert!(p.iter().any(|m| m.id == "panoramic"));
        assert!(p.iter().any(|m| m.id == "ceph"));
        assert!(p.iter().any(|m| m.id == "photos_6" && m.slots.len() == 6));
        assert!(p.iter().any(|m| m.id == "ortho_photos_8" && m.slots.len() == 8));
        assert!(p.iter().any(|m| m.id == "ortho_photos_9" && m.slots.len() == 9));
    }
}
