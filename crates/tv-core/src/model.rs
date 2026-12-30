use chrono::{DateTime, NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum PracticeMode {
    Medical,
    #[default]
    Dental,
    Veterinary,
    Chiropractic,
    Podiatry,
    Ndt,
}

impl PracticeMode {
    pub const ALL: [PracticeMode; 6] = [
        PracticeMode::Medical,
        PracticeMode::Dental,
        PracticeMode::Veterinary,
        PracticeMode::Chiropractic,
        PracticeMode::Podiatry,
        PracticeMode::Ndt,
    ];

    pub fn label(self) -> &'static str {
        match self {
            PracticeMode::Medical => "Medical",
            PracticeMode::Dental => "Dental",
            PracticeMode::Veterinary => "Veterinary",
            PracticeMode::Chiropractic => "Chiropractic",
            PracticeMode::Podiatry => "Podiatry",
            PracticeMode::Ndt => "NDT / Industrial",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Patient {
    pub id: Uuid,
    pub patient_id_number: String,
    pub first_name: String,
    pub middle_name: String,
    pub last_name: String,
    pub dob: Option<NaiveDate>,
    pub gender: String,
    pub phone_home: String,
    pub phone_work: String,
    pub email: String,
    pub street_address: String,
    pub city: String,
    pub state: String,
    pub zip_code: String,
    pub pms_id: String,
    pub custom1: String,
    pub custom2: String,
    pub custom3: String,
    pub vet_owner: String,
    pub vet_species: String,
    pub vet_breed: String,
    pub notes: String,
    pub deleted: bool,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

impl Patient {
    pub fn new(patient_id_number: impl Into<String>, first_name: impl Into<String>, last_name: impl Into<String>) -> Self {
        let now = Utc::now();
        Self {
            id: Uuid::new_v4(),
            patient_id_number: patient_id_number.into(),
            first_name: first_name.into(),
            middle_name: String::new(),
            last_name: last_name.into(),
            dob: None,
            gender: "O".to_string(),
            phone_home: String::new(),
            phone_work: String::new(),
            email: String::new(),
            street_address: String::new(),
            city: String::new(),
            state: String::new(),
            zip_code: String::new(),
            pms_id: String::new(),
            custom1: String::new(),
            custom2: String::new(),
            custom3: String::new(),
            vet_owner: String::new(),
            vet_species: String::new(),
            vet_breed: String::new(),
            notes: String::new(),
            deleted: false,
            created_at: now,
            updated_at: now,
        }
    }

    pub fn display_name(&self) -> String {
        if self.last_name.is_empty() && self.first_name.is_empty() {
            self.patient_id_number.clone()
        } else if self.last_name.is_empty() {
            self.first_name.clone()
        } else if self.first_name.is_empty() {
            self.last_name.clone()
        } else {
            format!("{}, {}", self.last_name, self.first_name)
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Study {
    pub id: Uuid,
    pub patient_id: Uuid,
    pub study_uid: String,
    pub accession_number: String,
    pub study_description: String,
    pub study_date: DateTime<Utc>,
    pub modality: String,
    pub referring_physician: String,
    pub admitting_diagnosis: String,
    pub patient_history: String,
    pub created_at: DateTime<Utc>,
}

impl Study {
    pub fn new(patient_id: Uuid, description: impl Into<String>, modality: impl Into<String>) -> Self {
        let now = Utc::now();
        Self {
            id: Uuid::new_v4(),
            patient_id,
            study_uid: format!("1.2.826.0.1.3680043.10.543.{}", now.timestamp_micros()),
            accession_number: format!("ACC-{}", &Uuid::new_v4().to_string()[..8].to_uppercase()),
            study_description: description.into(),
            study_date: now,
            modality: modality.into(),
            referring_physician: String::new(),
            admitting_diagnosis: String::new(),
            patient_history: String::new(),
            created_at: now,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ImageAdjustments {
    pub window_center: f32,
    pub window_width: f32,
    pub brightness: f32,
    pub contrast: f32,
    pub gamma: f32,
    pub sharpen: f32,
    pub invert: bool,
    pub rotation_deg: u16,
    pub flip_h: bool,
    pub flip_v: bool,
}

impl Default for ImageAdjustments {
    fn default() -> Self {
        Self {
            window_center: 32768.0,
            window_width: 65535.0,
            brightness: 0.0,
            contrast: 1.0,
            gamma: 1.0,
            sharpen: 0.0,
            invert: false,
            rotation_deg: 0,
            flip_h: false,
            flip_v: false,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub enum OverlayItem {
    Ruler {
        id: Uuid,
        p1: [f32; 2],
        p2: [f32; 2],
        color: [u8; 4],
    },
    Angle {
        id: Uuid,
        p1: [f32; 2],
        vertex: [f32; 2],
        p2: [f32; 2],
        color: [u8; 4],
    },
    CobbAngle {
        id: Uuid,
        line1_a: [f32; 2],
        line1_b: [f32; 2],
        line2_a: [f32; 2],
        line2_b: [f32; 2],
        color: [u8; 4],
    },
    TextNote {
        id: Uuid,
        pos: [f32; 2],
        text: String,
        color: [u8; 4],
    },
    LateralityStamp {
        id: Uuid,
        pos: [f32; 2],
        label: String,
        color: [u8; 4],
    },
    MaskRect {
        id: Uuid,
        min: [f32; 2],
        max: [f32; 2],
    },
}

impl OverlayItem {
    pub fn id(&self) -> Uuid {
        match self {
            OverlayItem::Ruler { id, .. }
            | OverlayItem::Angle { id, .. }
            | OverlayItem::CobbAngle { id, .. }
            | OverlayItem::TextNote { id, .. }
            | OverlayItem::LateralityStamp { id, .. }
            | OverlayItem::MaskRect { id, .. } => *id,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct XrayImage {
    pub id: Uuid,
    pub study_id: Uuid,
    pub sop_instance_uid: String,
    pub series_uid: String,
    pub sequence_number: i32,
    pub file_path: String,
    pub original_filename: String,
    pub width: u32,
    pub height: u32,
    pub bits_stored: u16,
    pub pixel_spacing_mm: Option<(f64, f64)>,
    pub source_distance_mm: Option<f64>,
    pub magnification_factor: Option<f64>,
    pub body_part: String,
    pub anatomical_region: String,
    pub laterality: String,
    pub view_position: String,
    pub tooth_number: String,
    pub exposure_index: String,
    pub technician: String,
    pub device_manufacturer: String,
    pub device_model: String,
    pub device_serial: String,
    pub keywords: String,
    #[serde(default)]
    pub template_name: String,
    #[serde(default)]
    pub hole_index: Option<i32>,
    pub rejected: bool,
    pub reject_reason: String,
    pub rejected_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    pub adjustments: ImageAdjustments,
    pub overlays: Vec<OverlayItem>,
}

impl XrayImage {
    pub fn new(
        study_id: Uuid,
        sequence_number: i32,
        file_path: impl Into<String>,
        original_filename: impl Into<String>,
        width: u32,
        height: u32,
        bits_stored: u16,
    ) -> Self {
        let now = Utc::now();
        let max_val = ((1u32 << bits_stored.clamp(8, 16)) - 1) as f32;
        Self {
            id: Uuid::new_v4(),
            study_id,
            sop_instance_uid: format!("1.2.826.0.1.3680043.10.543.1.{}", now.timestamp_micros()),
            series_uid: format!("1.2.826.0.1.3680043.10.543.2.{}", now.timestamp_micros()),
            sequence_number,
            file_path: file_path.into(),
            original_filename: original_filename.into(),
            width,
            height,
            bits_stored,
            pixel_spacing_mm: None,
            source_distance_mm: None,
            magnification_factor: None,
            body_part: String::new(),
            anatomical_region: String::new(),
            laterality: String::new(),
            view_position: String::new(),
            tooth_number: String::new(),
            exposure_index: String::new(),
            technician: String::new(),
            device_manufacturer: String::new(),
            device_model: String::new(),
            device_serial: String::new(),
            keywords: String::new(),
            template_name: String::new(),
            hole_index: None,
            rejected: false,
            reject_reason: String::new(),
            rejected_at: None,
            created_at: now,
            adjustments: ImageAdjustments {
                window_center: max_val * 0.5,
                window_width: max_val.max(1.0),
                ..Default::default()
            },
            overlays: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PacsDestination {
    pub id: Uuid,
    pub name: String,
    pub ae_title: String,
    pub host: String,
    pub port: u16,
    pub use_tls: bool,
    pub is_mwl: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AuditEntry {
    pub id: Uuid,
    pub image_id: Uuid,
    pub action: String,
    pub actor: String,
    pub details: String,
    pub timestamp: DateTime<Utc>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum ServerMode {
    #[default]
    LocalStandalone,
    #[serde(alias = "TigerViewSql")]
    ExternalSql,
    NetworkShare,
    HttpSync,
    DicomPacs,
}

impl ServerMode {
    pub const ALL: [ServerMode; 5] = [
        ServerMode::LocalStandalone,
        ServerMode::ExternalSql,
        ServerMode::NetworkShare,
        ServerMode::HttpSync,
        ServerMode::DicomPacs,
    ];

    pub fn label(self) -> &'static str {
        match self {
            ServerMode::LocalStandalone => "Local Standalone",
            ServerMode::ExternalSql => "External SQL Server + UNC Share",
            ServerMode::NetworkShare => "LAN Network Share (UNC / Folder)",
            ServerMode::HttpSync => "LAN HTTP Server (IP:Port)",
            ServerMode::DicomPacs => "LAN DICOM / PACS Server",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ServerConfig {
    pub mode: ServerMode,
    pub address: String,
    pub port: u16,
    #[serde(default = "default_db_name")]
    pub database_name: String,
    #[serde(default = "default_true")]
    pub sql_auth: bool,
    #[serde(default)]
    pub remote_ae_title: String,
    #[serde(default)]
    pub images_share_path: String,
    #[serde(default)]
    pub username: String,
    #[serde(default)]
    pub password: String,
    #[serde(default)]
    pub auto_sync_on_startup: bool,
    #[serde(default)]
    pub allow_sql_writes: bool,
}

fn default_db_name() -> String {
    String::new()
}

fn default_true() -> bool {
    true
}

impl Default for ServerConfig {
    fn default() -> Self {
        Self {
            mode: ServerMode::LocalStandalone,
            address: String::new(),
            port: 1433,
            database_name: default_db_name(),
            sql_auth: true,
            remote_ae_title: "PACS_SCP".to_string(),
            images_share_path: String::new(),
            username: String::new(),
            password: String::new(),
            auto_sync_on_startup: false,
            allow_sql_writes: false,
        }
    }
}

fn default_mm_per_px() -> f64 {
    0.015
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppConfig {
    pub practice_name: String,
    pub practice_mode: PracticeMode,
    pub local_ae_title: String,
    pub local_port: u16,
    pub default_technician: String,
    #[serde(default = "default_mm_per_px")]
    pub default_mm_per_px: f64,
    #[serde(default)]
    pub import_folder: String,
    #[serde(default)]
    pub server: ServerConfig,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            practice_name: "TSI-Xview Dental".to_string(),
            practice_mode: PracticeMode::Dental,
            local_ae_title: "TSI_XVIEW".to_string(),
            local_port: 11112,
            default_technician: "Admin".to_string(),
            default_mm_per_px: default_mm_per_px(),
            import_folder: String::new(),
            server: ServerConfig::default(),
        }
    }
}
