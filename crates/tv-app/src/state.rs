use chrono::{DateTime, Utc};
use egui::{ColorImage, Context, TextureHandle, TextureOptions};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use tv_acquire::sim::{generate_synthetic_radiograph, PhantomKind};
use tv_acquire::{import_image_file, ImportedRadiograph};
use tv_core::{
    AppConfig, AuditEntry, ImageAdjustments, MountTemplate, PacsDestination, Patient,
    PracticeMode, RawRadiograph, ServerMode, Study, XrayImage,
};
use tv_db::Database;
use tv_dicom::{inspect_dicom_tags, DicomTagEntry};
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolMode {
    PanZoom,
    WindowLevel,
    Ruler,
    Angle,
    CobbAngle,
    Calibrate,
    TextNote,
    StampLeft,
    StampRight,
    MaskRect,
}

impl ToolMode {
    pub fn label(self) -> &'static str {
        match self {
            ToolMode::PanZoom => "Pan / Zoom",
            ToolMode::WindowLevel => "Window / Level",
            ToolMode::Ruler => "Ruler",
            ToolMode::Angle => "Angle (3-pt)",
            ToolMode::CobbAngle => "Cobb Angle (4-pt)",
            ToolMode::Calibrate => "Calibrate",
            ToolMode::TextNote => "Text Note",
            ToolMode::StampLeft => "Stamp L",
            ToolMode::StampRight => "Stamp R",
            ToolMode::MaskRect => "Mask Rect",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ViewLayout {
    Grid,
    Mount,
    Single,
    Acquire,
    Templates,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AcquireSourceTab {
    Schick33,
    TwainSensor,
    ImportFile,
    HotFolder,
    Simulator,
}

#[derive(Debug, Clone)]
pub struct TemplateCategoryGroup {
    pub study_id: Uuid,
    pub template_name: String,
    pub study_date: DateTime<Utc>,
    pub matched_template_id: Option<String>,
    pub images: Vec<XrayImage>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PatientFindBy {
    LastNameFirst,
    PatientId,
}

impl PatientFindBy {
    pub fn label(self) -> &'static str {
        match self {
            PatientFindBy::LastNameFirst => "Last Name, First Name",
            PatientFindBy::PatientId => "Patient ID",
        }
    }
}

pub struct TemplateEditorState {
    pub template: MountTemplate,
    pub selected_slot: usize,
    pub status: String,
}

impl Default for TemplateEditorState {
    fn default() -> Self {
        Self {
            template: MountTemplate::new_custom("My Dental Template"),
            selected_slot: 0,
            status: String::new(),
        }
    }
}

#[derive(Default)]
pub struct PatientDraft {
    pub open: bool,
    pub editing_id: Option<Uuid>,
    pub patient_id_number: String,
    pub first_name: String,
    pub last_name: String,
    pub dob: String,
    pub gender: String,
    pub phone_home: String,
    pub email: String,
}

#[derive(Default)]
pub struct StudyDraft {
    pub open: bool,
    pub description: String,
    pub modality: String,
    pub accession_number: String,
    pub referring_physician: String,
}

#[derive(Default)]
pub struct PacsDraft {
    pub open: bool,
    pub name: String,
    pub ae_title: String,
    pub host: String,
    pub port: String,
    pub use_tls: bool,
    pub is_mwl: bool,
    pub status_msg: String,
}

pub struct AcquireState {
    pub source_tab: AcquireSourceTab,
    pub session_started: bool,
    pub selected_twain_idx: Option<usize>,
    pub selected_phantom: PhantomKind,
    pub phantom_variant: u32,
    pub auto_mount: bool,
    pub twain_sources: Vec<tv_acquire::twain::TwainSourceInfo>,
    pub twain_ds_files: Vec<String>,
    pub twain_status: String,
    pub sensor_probe: Option<tv_acquire::twain::SensorProbeResult>,
    pub sensor_probing: bool,
    pub sensor_auto_probed: bool,
    pub sensor_probe_rx:
        Option<std::sync::mpsc::Receiver<Result<tv_acquire::twain::SensorProbeResult, String>>>,
    pub schick_status: String,
    pub schick_live_detail: String,
    pub schick_acquiring: bool,
    pub schick_cancel: Option<std::sync::Arc<std::sync::atomic::AtomicBool>>,
    pub schick_event_rx: Option<std::sync::mpsc::Receiver<tv_acquire::twain::SchickEvent>>,
}

impl Default for AcquireState {
    fn default() -> Self {
        Self {
            source_tab: AcquireSourceTab::Schick33,
            session_started: false,
            selected_twain_idx: None,
            selected_phantom: PhantomKind::DentalBitewing,
            phantom_variant: 0,
            auto_mount: true,
            twain_sources: Vec::new(),
            twain_ds_files: Vec::new(),
            twain_status: "Click 'Scan TWAIN Sources' to check installed TWAIN drivers."
                .to_string(),
            sensor_probe: None,
            sensor_probing: false,
            sensor_auto_probed: false,
            sensor_probe_rx: None,
            schick_status: "Checking sensor connection...".to_string(),
            schick_live_detail: String::new(),
            schick_acquiring: false,
            schick_cancel: None,
            schick_event_rx: None,
        }
    }
}

pub struct CalibrationModal {
    pub open: bool,
    pub p1: [f32; 2],
    pub p2: [f32; 2],
    pub known_mm_text: String,
}

impl Default for CalibrationModal {
    fn default() -> Self {
        Self {
            open: false,
            p1: [0.0, 0.0],
            p2: [0.0, 0.0],
            known_mm_text: "25.0".to_string(),
        }
    }
}

pub struct RejectModal {
    pub open: bool,
    pub reason: String,
}

impl Default for RejectModal {
    fn default() -> Self {
        Self {
            open: false,
            reason: "Positioning error".to_string(),
        }
    }
}

pub struct TextNoteModal {
    pub open: bool,
    pub pos: [f32; 2],
    pub text: String,
}

impl Default for TextNoteModal {
    fn default() -> Self {
        Self {
            open: false,
            pos: [0.0, 0.0],
            text: String::new(),
        }
    }
}

pub struct DicomModal {
    pub open: bool,
    pub tags: Vec<DicomTagEntry>,
    pub filter: String,
    pub error: Option<String>,
}

impl Default for DicomModal {
    fn default() -> Self {
        Self {
            open: false,
            tags: Vec::new(),
            filter: String::new(),
            error: None,
        }
    }
}

pub struct TigerApp {
    pub db: Database,
    pub config: AppConfig,
    pub sql_worker: crate::mssql::SqlWorker,
    pub update_checker: crate::updater::UpdateChecker,
    pub update_status: crate::updater::UpdateStatus,
    pub pending_exit_for_update: bool,
    pub sql_req_seq: u64,
    pub latest_patients_req_id: u64,
    pub latest_images_req_id: u64,
    pub sql_loading_patients: bool,
    pub sql_loading_images: bool,
    pub sql_testing_connection: bool,
    pub failed_raw_loads: HashSet<Uuid>,
    pub loads_this_frame: usize,
    pub last_sql_debug: String,
    pub patients: Vec<Patient>,
    pub live_all_patients: Vec<Patient>,
    pub search_debounce_at: Option<std::time::Instant>,
    pub patient_search: String,
    pub patient_find_by: PatientFindBy,
    pub show_deleted_patients: bool,
    pub selected_patient_id: Option<Uuid>,

    pub studies: Vec<Study>,
    pub selected_study_id: Option<Uuid>,
    pub patient_study_groups: Vec<(Study, Vec<XrayImage>)>,
    pub patient_template_groups: Vec<TemplateCategoryGroup>,

    pub show_patients_panel: bool,
    pub patients_panel_collapsed: bool,
    pub show_enhancements_panel: bool,
    pub show_import_folder_panel: bool,

    pub images: Vec<XrayImage>,
    pub show_rejected_images: bool,
    pub selected_image_id: Option<Uuid>,
    pub thumb_size: f32,

    pub raw_cache: HashMap<Uuid, RawRadiograph>,
    pub texture_cache: HashMap<Uuid, (ImageAdjustments, TextureHandle)>,
    pub histogram_cache: Option<(Uuid, [u32; 256], u16, u16)>,

    pub tool: ToolMode,
    pub layout: ViewLayout,
    pub mount_templates: Vec<MountTemplate>,
    pub active_mount_idx: usize,
    pub active_mount_slot: usize,
    pub dragging_mount_slot: Option<usize>,

    pub zoom: f32,
    pub pan: [f32; 2],
    pub fit_to_view: bool,
    pub show_annotations: bool,
    pub show_measurements: bool,
    pub fullscreen_viewer: bool,
    pub prev_fullscreen_state: bool,

    /// In-progress multi-click points (in image pixel coordinates).
    pub draft_points: Vec<[f32; 2]>,
    pub drag_start_img: Option<[f32; 2]>,
    pub drag_cur_img: Option<[f32; 2]>,

    pub pacs_list: Vec<PacsDestination>,
    pub audit_entries: Vec<AuditEntry>,
    pub folder_import_files: Vec<PathBuf>,

    pub patient_modal: PatientDraft,
    pub study_modal: StudyDraft,
    pub pacs_modal: PacsDraft,
    pub acquire_modal: AcquireState,
    pub calibration_modal: CalibrationModal,
    pub reject_modal: RejectModal,
    pub text_modal: TextNoteModal,
    pub dicom_modal: DicomModal,
    pub template_editor: TemplateEditorState,
    pub settings_open: bool,
    pub server_port_input: String,
    pub default_pitch_input: String,
    pub server_test_status: String,

    pub status_message: String,
}

impl TigerApp {
    pub fn new(data_dir: PathBuf) -> anyhow::Result<Self> {
        let db = Database::open(&data_dir)?;
        let mut config = db.load_config()?;
        config.practice_mode = PracticeMode::Dental;
        let server_port_input = config.server.port.to_string();
        let default_pitch_input = format!("{:.4}", config.default_mm_per_px);
        let update_checker = crate::updater::UpdateChecker::spawn();
        update_checker.check(false);
        let mut app = Self {
            db,
            config,
            sql_worker: crate::mssql::SqlWorker::spawn(),
            update_checker,
            update_status: crate::updater::UpdateStatus::Idle,
            pending_exit_for_update: false,
            sql_req_seq: 0,
            latest_patients_req_id: 0,
            latest_images_req_id: 0,
            sql_loading_patients: false,
            sql_loading_images: false,
            sql_testing_connection: false,
            failed_raw_loads: HashSet::new(),
            loads_this_frame: 0,
            last_sql_debug: String::new(),
            patients: Vec::new(),
            live_all_patients: Vec::new(),
            search_debounce_at: None,
            patient_search: String::new(),
            patient_find_by: PatientFindBy::LastNameFirst,
            show_deleted_patients: false,
            selected_patient_id: None,
            studies: Vec::new(),
            selected_study_id: None,
            patient_study_groups: Vec::new(),
            patient_template_groups: Vec::new(),
            show_patients_panel: true,
            patients_panel_collapsed: false,
            show_enhancements_panel: false,
            show_import_folder_panel: false,
            images: Vec::new(),
            show_rejected_images: false,
            selected_image_id: None,
            thumb_size: 165.0,
            raw_cache: HashMap::new(),
            texture_cache: HashMap::new(),
            histogram_cache: None,
            tool: ToolMode::PanZoom,
            layout: ViewLayout::Grid,
            mount_templates: MountTemplate::presets(),
            active_mount_idx: 0,
            active_mount_slot: 0,
            dragging_mount_slot: None,
            zoom: 1.0,
            pan: [0.0, 0.0],
            fit_to_view: true,
            show_annotations: true,
            show_measurements: true,
            fullscreen_viewer: false,
            prev_fullscreen_state: false,
            draft_points: Vec::new(),
            drag_start_img: None,
            drag_cur_img: None,
            pacs_list: Vec::new(),
            audit_entries: Vec::new(),
            folder_import_files: Vec::new(),
            patient_modal: PatientDraft::default(),
            study_modal: StudyDraft::default(),
            pacs_modal: PacsDraft::default(),
            acquire_modal: AcquireState::default(),
            calibration_modal: CalibrationModal::default(),
            reject_modal: RejectModal::default(),
            text_modal: TextNoteModal::default(),
            dicom_modal: DicomModal::default(),
            template_editor: TemplateEditorState::default(),
            settings_open: false,
            server_port_input,
            default_pitch_input,
            server_test_status: String::new(),
            status_message: "Ready".to_string(),
        };

        app.refresh_mount_templates();
        app.refresh_pacs();
        app.refresh_import_folder();
        if app.is_live_server_mode() {
            app.refresh_patients();
            app.status_message = format!(
                "Connecting to SQL Server ({}) & loading patients...",
                app.config.server.address
            );
        } else {
            app.refresh_patients();
            if app.patients.is_empty() {
                app.seed_initial_demo();
                app.selected_patient_id = None;
                app.selected_study_id = None;
                app.selected_image_id = None;
                app.studies.clear();
                app.images.clear();
                app.patient_study_groups.clear();
                app.patient_template_groups.clear();
            }
            if app.config.server.mode != ServerMode::LocalStandalone
                && app.config.server.auto_sync_on_startup
            {
                match crate::server::pull_from_server(&mut app) {
                    Ok(msg) => app.status_message = msg,
                    Err(e) => app.status_message = format!("Startup server sync failed: {e}"),
                }
            }
        }
        Ok(app)
    }

    pub fn is_live_server_mode(&self) -> bool {
        self.config.server.mode == ServerMode::ExternalSql
    }

    pub fn is_live_server_readonly(&self) -> bool {
        self.is_live_server_mode() && !self.config.server.allow_sql_writes
    }

    pub fn can_save_new_images(&self) -> bool {
        !self.is_live_server_readonly()
    }

    pub fn clear_selected_patient(&mut self) {
        self.selected_patient_id = None;
        self.selected_study_id = None;
        self.selected_image_id = None;
        self.studies.clear();
        self.images.clear();
        self.patient_study_groups.clear();
        self.patient_template_groups.clear();
        self.audit_entries.clear();
        self.sql_loading_images = false;
        self.failed_raw_loads.clear();
        self.last_sql_debug.clear();
        if self.is_live_server_mode() {
            self.raw_cache.clear();
            self.texture_cache.clear();
            self.histogram_cache = None;
        }
        for m in &mut self.mount_templates {
            for s in &mut m.slots {
                s.assigned_image_id = None;
            }
        }
    }

    fn seed_initial_demo(&mut self) {
        let mut p = Patient::new("DEN-1001", "Alex", "Mercer");
        p.gender = "M".into();
        p.dob = chrono::NaiveDate::from_ymd_opt(1985, 4, 12);
        let _ = self.db.upsert_patient(&p);

        let s = Study::new(p.id, "4 Bitewings + 2 PAs", "IO");
        let _ = self.db.upsert_study(&s);

        let spacing = Some((self.config.default_mm_per_px, self.config.default_mm_per_px));
        let samples = [
            (PhantomKind::DentalPeriapical, "upper_ant_pa.png", "TOOTH", 0),
            (PhantomKind::DentalPeriapical, "lower_ant_pa.png", "TOOTH", 1),
            (PhantomKind::DentalBitewing, "r_molar_bw.png", "TOOTH", 0),
            (PhantomKind::DentalBitewing, "r_premolar_bw.png", "TOOTH", 1),
            (PhantomKind::DentalBitewing, "l_premolar_bw.png", "TOOTH", 2),
            (PhantomKind::DentalBitewing, "l_molar_bw.png", "TOOTH", 3),
        ];
        for (kind, fname, bp, var) in samples {
            let raw = generate_synthetic_radiograph(kind, var);
            let _ = self.store_radiograph_into_study(s.id, raw, fname, bp, spacing, None);
        }

        self.refresh_patients();
        self.select_patient(p.id);
        self.status_message = "Loaded starter dental patient & last X-rays (4-BWX + 2 PAs)".to_string();
    }

    pub fn refresh_mount_templates(&mut self) {
        let active_id = self
            .mount_templates
            .get(self.active_mount_idx)
            .map(|m| m.id.clone());
        let mut all = MountTemplate::presets();
        if let Ok(custom) = self.db.list_custom_templates() {
            all.extend(custom);
        }
        self.mount_templates = all;
        if let Some(id) = active_id {
            if let Some(idx) = self.mount_templates.iter().position(|m| m.id == id) {
                self.active_mount_idx = idx;
            } else {
                self.active_mount_idx = 0;
            }
        }
    }

    pub fn save_current_study_mount(&self) {
        if self.is_live_server_mode() {
            return;
        }
        let Some(study_id) = self.selected_study_id else {
            return;
        };
        let Some(mount) = self.mount_templates.get(self.active_mount_idx) else {
            return;
        };
        let ids: Vec<Option<Uuid>> = mount.slots.iter().map(|s| s.assigned_image_id).collect();
        let _ = self.db.save_study_mount(study_id, &mount.id, &ids);
    }

    pub fn open_new_patient_modal(&mut self) {
        self.patient_modal = PatientDraft::default();
        self.patient_modal.gender = "O".into();
        self.patient_modal.open = true;
    }

    pub fn open_edit_patient_modal(&mut self, p: &Patient) {
        self.patient_modal = PatientDraft {
            open: true,
            editing_id: Some(p.id),
            patient_id_number: p.patient_id_number.clone(),
            first_name: p.first_name.clone(),
            last_name: p.last_name.clone(),
            dob: p.dob.map(|d| d.format("%Y-%m-%d").to_string()).unwrap_or_default(),
            gender: p.gender.clone(),
            phone_home: p.phone_home.clone(),
            email: p.email.clone(),
        };
    }

    pub fn refresh_import_folder(&mut self) {
        self.folder_import_files.clear();
        let dir = self.config.import_folder.trim();
        if dir.is_empty() {
            return;
        }
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        let mut items: Vec<(std::time::SystemTime, PathBuf)> = Vec::new();
        for entry in entries.flatten() {
            let p = entry.path();
            if p.is_file() {
                let ext = p
                    .extension()
                    .and_then(|e| e.to_str())
                    .unwrap_or("")
                    .to_ascii_lowercase();
                if matches!(
                    ext.as_str(),
                    "tig" | "png" | "jpg" | "jpeg" | "tif" | "tiff" | "bmp" | "dcm" | "dicom"
                ) {
                    let mtime = entry
                        .metadata()
                        .and_then(|m| m.modified())
                        .unwrap_or(std::time::UNIX_EPOCH);
                    items.push((mtime, p));
                }
            }
        }
        // Newest photos/scans first so recent captures appear at the top.
        items.sort_by(|a, b| b.0.cmp(&a.0));
        self.folder_import_files = items.into_iter().map(|(_, p)| p).collect();
    }

    pub fn start_sensor_probe(&mut self) {
        if self.acquire_modal.sensor_probing {
            return;
        }
        let (tx, rx) = std::sync::mpsc::channel();
        self.acquire_modal.sensor_probe_rx = Some(rx);
        self.acquire_modal.sensor_probing = true;
        self.acquire_modal.sensor_auto_probed = true;
        self.acquire_modal.schick_status = "Checking sensor connection...".into();
        std::thread::spawn(move || {
            let res = tv_acquire::twain::probe_sensors().map_err(|e| e.to_string());
            let _ = tx.send(res);
        });
    }

    pub fn start_schick_capture(&mut self) {
        if self.acquire_modal.schick_acquiring || !self.can_save_new_images() {
            return;
        }
        if self.selected_patient_id.is_none() {
            return;
        }
        let out_path = std::env::temp_dir().join(format!(
            "tsi_schick_{}.dcm",
            Uuid::new_v4().simple()
        ));
        let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let (tx, rx) = std::sync::mpsc::channel();
        self.acquire_modal.schick_cancel = Some(cancel.clone());
        self.acquire_modal.schick_event_rx = Some(rx);
        self.acquire_modal.schick_acquiring = true;
        self.acquire_modal.schick_live_detail = "Connecting to sensor...".into();
        self.acquire_modal.schick_status = "Preparing Schick 33 sensor...".into();
        std::thread::spawn(move || {
            tv_acquire::twain::acquire_schick33_streaming(&out_path, cancel, move |ev| {
                let _ = tx.send(ev);
            });
        });
    }

    pub fn cancel_schick_capture(&mut self) {
        if let Some(ref flag) = self.acquire_modal.schick_cancel {
            flag.store(true, std::sync::atomic::Ordering::Relaxed);
        }
        self.acquire_modal.schick_live_detail = "Cancelling...".into();
    }

    pub fn poll_sql_worker(&mut self) {
        if let Some(rx) = self.acquire_modal.sensor_probe_rx.take() {
            match rx.try_recv() {
                Ok(Ok(p)) => {
                    self.acquire_modal.sensor_probing = false;
                    self.acquire_modal.twain_sources = p.twain_sources.clone();
                    self.acquire_modal.twain_ds_files = p.twain_ds_files.clone();
                    self.acquire_modal.schick_status = if p.schick_installed && p.schick_driver_loaded
                    {
                        "Schick 33 sensor connected and ready".to_string()
                    } else if p.schick_installed {
                        "Sensor software ready — plug in the Schick 33 USB cable".to_string()
                    } else if !p.schick_error.is_empty() {
                        format!("Sensor check issue: {}", p.schick_error)
                    } else {
                        "Schick 33 driver not found on this computer".to_string()
                    };
                    self.acquire_modal.sensor_probe = Some(p);
                }
                Ok(Err(e)) => {
                    self.acquire_modal.sensor_probing = false;
                    self.acquire_modal.schick_status = format!("Could not check sensor: {e}");
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {
                    self.acquire_modal.sensor_probe_rx = Some(rx);
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    self.acquire_modal.sensor_probing = false;
                }
            }
        }
        if let Some(rx) = self.acquire_modal.schick_event_rx.take() {
            let mut keep = true;
            loop {
                match rx.try_recv() {
                    Ok(tv_acquire::twain::SchickEvent::Status(msg)) => {
                        self.acquire_modal.schick_live_detail = msg;
                    }
                    Ok(tv_acquire::twain::SchickEvent::Done(Ok(res))) => {
                        keep = false;
                        self.acquire_modal.schick_acquiring = false;
                        self.acquire_modal.schick_cancel = None;
                        if res.ok && !res.file.is_empty() {
                            let p = PathBuf::from(&res.file);
                            self.import_files(vec![p.clone()]);
                            let _ = std::fs::remove_file(&p);
                            let msg = format!(
                                "Captured X-ray ({}×{})",
                                res.width, res.height
                            );
                            self.acquire_modal.schick_live_detail = msg.clone();
                            self.acquire_modal.schick_status = msg.clone();
                            self.status_message = msg;
                        } else {
                            let msg = if res.error.is_empty() {
                                "Capture cancelled.".to_string()
                            } else {
                                res.error
                            };
                            self.acquire_modal.schick_live_detail = msg.clone();
                            self.acquire_modal.schick_status = msg.clone();
                            self.status_message = msg;
                        }
                        break;
                    }
                    Ok(tv_acquire::twain::SchickEvent::Done(Err(e))) => {
                        keep = false;
                        self.acquire_modal.schick_acquiring = false;
                        self.acquire_modal.schick_cancel = None;
                        self.acquire_modal.schick_live_detail = e.clone();
                        self.acquire_modal.schick_status = e.clone();
                        self.status_message = e;
                        break;
                    }
                    Err(std::sync::mpsc::TryRecvError::Empty) => break,
                    Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                        keep = false;
                        self.acquire_modal.schick_acquiring = false;
                        self.acquire_modal.schick_cancel = None;
                        self.acquire_modal.schick_live_detail =
                            "Sensor helper closed unexpectedly.".into();
                        break;
                    }
                }
            }
            if keep {
                self.acquire_modal.schick_event_rx = Some(rx);
            }
        }
        while let Some(st) = self.update_checker.try_recv() {
            match &st {
                crate::updater::UpdateStatus::Available(info) => {
                    self.status_message = format!(
                        "Update v{} available — click Update in the top bar or Settings",
                        info.latest_version
                    );
                }
                crate::updater::UpdateStatus::Installing(msg) => {
                    self.status_message = msg.clone();
                }
                crate::updater::UpdateStatus::ReadyToRestart(msg) => {
                    self.status_message = msg.clone();
                    self.pending_exit_for_update = true;
                }
                _ => {}
            }
            self.update_status = st;
        }
        while let Some(resp) = self.sql_worker.try_recv() {
            match resp {
                crate::mssql::SqlResponse::Progress(msg) => {
                    self.status_message = msg;
                }
                crate::mssql::SqlResponse::TestConnectionResult(res) => {
                    self.sql_testing_connection = false;
                    match res {
                        Ok(msg) => {
                            self.server_test_status = format!("OK: {msg}");
                            self.status_message = format!("SQL Server OK: {}", self.config.server.address);
                        }
                        Err(e) => {
                            self.server_test_status = format!("Error: {e}");
                            self.status_message = format!("SQL Server error: {e}");
                        }
                    }
                }
                crate::mssql::SqlResponse::PatientsLoaded {
                    req_id,
                    full_list,
                    result,
                } => {
                    if req_id < self.latest_patients_req_id {
                        continue;
                    }
                    self.sql_loading_patients = false;
                    match result {
                        Ok(list) => {
                            let find_by_id = self.patient_find_by == PatientFindBy::PatientId;
                            if full_list {
                                self.live_all_patients = list;
                                self.patients = crate::mssql::filter_patients_in_memory(
                                    &self.live_all_patients,
                                    &self.patient_search,
                                    find_by_id,
                                );
                            } else {
                                self.patients = list;
                            }
                            self.status_message = format!(
                                "Live lookup: {} patient(s) on {} (no local copy)",
                                self.patients.len(),
                                self.config.server.address
                            );
                        }
                        Err(e) => {
                            self.patients.clear();
                            self.status_message = format!("SQL lookup error: {e}");
                        }
                    }
                }
                crate::mssql::SqlResponse::PatientImagesLoaded {
                    req_id,
                    patient_id,
                    result,
                } => {
                    if req_id != self.latest_images_req_id
                        || self.selected_patient_id != Some(patient_id)
                    {
                        continue;
                    }
                    self.sql_loading_images = false;
                    match result {
                        Ok((studies, groups, diag, debug_detail)) => {
                            self.studies = studies;
                            self.patient_study_groups = groups;
                            self.rebuild_template_categories();
                            if let Some(latest) = self.studies.first().map(|s| s.id) {
                                self.select_study(latest);
                            }
                            self.status_message = diag;
                            self.last_sql_debug = debug_detail;
                        }
                        Err(e) => {
                            self.status_message = format!("Failed loading patient from server: {e}");
                            self.last_sql_debug = e;
                        }
                    }
                }
            }
        }
    }

    pub fn apply_live_client_filter(&mut self) {
        if self.live_all_patients.is_empty() {
            return;
        }
        let find_by_id = self.patient_find_by == PatientFindBy::PatientId;
        self.patients = crate::mssql::filter_patients_in_memory(
            &self.live_all_patients,
            &self.patient_search,
            find_by_id,
        );
    }

    pub fn refresh_patients(&mut self) {
        self.search_debounce_at = None;
        if self.is_live_server_mode() {
            let find_by_id = self.patient_find_by == PatientFindBy::PatientId;
            self.sql_req_seq = self.sql_req_seq.wrapping_add(1);
            let req_id = self.sql_req_seq;
            self.latest_patients_req_id = req_id;
            self.sql_loading_patients = true;
            let search = if self.live_all_patients.is_empty() {
                String::new()
            } else {
                self.patient_search.clone()
            };
            self.status_message = format!(
                "Querying {} in background...",
                self.config.server.address
            );
            self.sql_worker.send(crate::mssql::SqlRequest::LoadAllPatients {
                req_id,
                cfg: self.config.server.clone(),
                search,
                find_by_id,
            });
            return;
        }

        match self.db.list_patients(&self.patient_search, self.show_deleted_patients) {
            Ok(mut list) => {
                match self.patient_find_by {
                    PatientFindBy::LastNameFirst => list.sort_by(|a, b| {
                        a.last_name
                            .to_ascii_lowercase()
                            .cmp(&b.last_name.to_ascii_lowercase())
                            .then_with(|| {
                                a.first_name
                                    .to_ascii_lowercase()
                                    .cmp(&b.first_name.to_ascii_lowercase())
                            })
                    }),
                    PatientFindBy::PatientId => list.sort_by(|a, b| {
                        a.patient_id_number
                            .to_ascii_lowercase()
                            .cmp(&b.patient_id_number.to_ascii_lowercase())
                    }),
                }
                self.patients = list;
            }
            Err(e) => self.status_message = format!("DB error: {e}"),
        }
    }

    pub fn rebuild_template_categories(&mut self) {
        let mut groups = Vec::new();
        for (st, imgs) in &self.patient_study_groups {
            if imgs.is_empty() {
                continue;
            }
            let saved_tpl = if !self.is_live_server_mode() {
                self.db
                    .load_study_mount(st.id)
                    .ok()
                    .flatten()
                    .and_then(|(tid, _)| {
                        self.mount_templates
                            .iter()
                            .find(|m| m.id == tid)
                            .map(|m| (m.id.clone(), m.name.clone()))
                    })
            } else {
                None
            };

            let (matched_id, tpl_name) = if let Some((id, name)) = saved_tpl {
                (Some(id), name)
            } else {
                let raw_name = imgs
                    .first()
                    .map(|i| i.template_name.trim())
                    .filter(|s| !s.is_empty())
                    .unwrap_or(st.study_description.as_str())
                    .to_string();
                let matched = self.match_template_id(&raw_name, imgs);
                (matched, raw_name)
            };

            groups.push(TemplateCategoryGroup {
                study_id: st.id,
                template_name: tpl_name,
                study_date: st.study_date,
                matched_template_id: matched_id,
                images: imgs.clone(),
            });
        }
        self.patient_template_groups = groups;
    }

    fn match_template_id(&self, name: &str, imgs: &[XrayImage]) -> Option<String> {
        let nl = name.to_ascii_lowercase();
        if let Some(m) = self.mount_templates.iter().find(|m| {
            m.name.eq_ignore_ascii_case(name) || nl.contains(&m.id.to_ascii_lowercase())
        }) {
            return Some(m.id.clone());
        }
        if nl.contains("ortho") {
            return Some(if imgs.len() >= 9 {
                "ortho_photos_9".into()
            } else {
                "ortho_photos_8".into()
            });
        }
        if nl.contains("photo") {
            return Some("photos_6".into());
        }
        if nl.contains("pano") {
            return Some("panoramic".into());
        }
        if nl.contains("ceph") {
            return Some("ceph".into());
        }
        if nl.contains("fmx") || nl.contains("full") {
            return Some("fmx18".into());
        }
        if nl.contains("4") && nl.contains("2") {
            return Some("4bwx_2pa".into());
        }
        if nl.contains("bitewing") || nl.contains("bwx") {
            return Some("4bwx".into());
        }
        if imgs.len() == 1 {
            return Some("single_pa".into());
        }
        None
    }

    pub fn refresh_patient_study_groups(&mut self) {
        if self.is_live_server_mode() {
            self.rebuild_template_categories();
            return;
        }
        self.patient_study_groups.clear();
        for st in &self.studies {
            let imgs = self
                .db
                .list_images(st.id, self.show_rejected_images)
                .unwrap_or_default();
            self.patient_study_groups.push((st.clone(), imgs));
        }
        self.rebuild_template_categories();
    }

    pub fn refresh_pacs(&mut self) {
        if let Ok(list) = self.db.list_pacs() {
            self.pacs_list = list;
        }
    }

    pub fn select_patient(&mut self, patient_id: Uuid) {
        self.selected_patient_id = Some(patient_id);
        self.selected_study_id = None;
        self.selected_image_id = None;
        self.images.clear();
        self.patient_study_groups.clear();
        self.patient_template_groups.clear();
        self.layout = ViewLayout::Grid;

        if self.is_live_server_mode() {
            self.raw_cache.clear();
            self.texture_cache.clear();
            self.failed_raw_loads.clear();
            self.last_sql_debug.clear();
            self.histogram_cache = None;

            let Some(pat) = self.patients.iter().find(|p| p.id == patient_id).cloned() else {
                return;
            };
            self.sql_req_seq = self.sql_req_seq.wrapping_add(1);
            let req_id = self.sql_req_seq;
            self.latest_images_req_id = req_id;
            self.sql_loading_images = true;
            self.status_message = format!("Loading images for {}...", pat.display_name());
            self.sql_worker
                .send(crate::mssql::SqlRequest::FetchPatientImages {
                    req_id,
                    cfg: self.config.server.clone(),
                    patient: pat,
                    default_mm_per_px: self.config.default_mm_per_px,
                    include_rejected: self.show_rejected_images,
                });
            return;
        }

        if self.layout == ViewLayout::Single {
            self.layout = ViewLayout::Grid;
        }
        match self.db.list_studies(patient_id) {
            Ok(list) => {
                self.studies = list;
                self.refresh_patient_study_groups();
                if let Some(latest) = self.studies.first().map(|s| s.id) {
                    self.select_study(latest);
                } else {
                    for m in &mut self.mount_templates {
                        for s in &mut m.slots {
                            s.assigned_image_id = None;
                        }
                    }
                }
            }
            Err(e) => self.status_message = format!("Failed to load studies: {e}"),
        }
    }

    pub fn select_study(&mut self, study_id: Uuid) {
        self.selected_study_id = Some(study_id);
        self.selected_image_id = None;
        self.draft_points.clear();
        self.active_mount_slot = 0;
        self.dragging_mount_slot = None;
        self.refresh_images();

        let saved = if !self.is_live_server_mode() {
            self.db.load_study_mount(study_id).ok().flatten()
        } else {
            None
        };
        if let Some((tpl_id, assignments)) = saved {
            if let Some(idx) = self.mount_templates.iter().position(|m| m.id == tpl_id) {
                self.active_mount_idx = idx;
                if let Some(m) = self.mount_templates.get_mut(idx) {
                    for (i, slot) in m.slots.iter_mut().enumerate() {
                        let candidate = assignments.get(i).copied().flatten();
                        slot.assigned_image_id =
                            candidate.filter(|id| self.images.iter().any(|im| im.id == *id));
                    }
                }
            }
        } else {
            let group_match = self
                .patient_template_groups
                .iter()
                .find(|g| g.study_id == study_id)
                .and_then(|g| g.matched_template_id.clone());
            let target_id = group_match.unwrap_or_else(|| match self.images.len() {
                0 | 1 => {
                    if self.images.first().is_some_and(|im| im.width > im.height * 3 / 2) {
                        "panoramic".into()
                    } else {
                        "single_pa".into()
                    }
                }
                2..=4 => "4bwx".into(),
                5..=6 => "4bwx_2pa".into(),
                _ => "fmx18".into(),
            });
            if let Some(idx) = self.mount_templates.iter().position(|m| m.id == target_id) {
                self.active_mount_idx = idx;
            }
            if let Some(m) = self.mount_templates.get_mut(self.active_mount_idx) {
                for s in &mut m.slots {
                    s.assigned_image_id = None;
                }
                for (idx, im) in self.images.iter().enumerate() {
                    let target_slot = im
                        .hole_index
                        .and_then(|h| usize::try_from(h).ok())
                        .filter(|&h| h < m.slots.len() && m.slots[h].assigned_image_id.is_none())
                        .unwrap_or(idx);
                    if let Some(slot) = m.slots.get_mut(target_slot) {
                        slot.assigned_image_id = Some(im.id);
                    }
                }
            }
        }

        if let Some(first) = self.images.first().map(|i| i.id) {
            self.select_image(first);
        }
    }

    pub fn refresh_images(&mut self) {
        let Some(sid) = self.selected_study_id else {
            self.images.clear();
            return;
        };
        if self.is_live_server_mode() {
            self.images = self
                .patient_study_groups
                .iter()
                .find(|(s, _)| s.id == sid)
                .map(|(_, imgs)| imgs.clone())
                .unwrap_or_default();
            return;
        }
        match self.db.list_images(sid, self.show_rejected_images) {
            Ok(list) => {
                self.images = list;
                self.refresh_patient_study_groups();
            }
            Err(e) => self.status_message = format!("Failed to load images: {e}"),
        }
    }

    pub fn select_image(&mut self, image_id: Uuid) {
        self.selected_image_id = Some(image_id);
        self.draft_points.clear();
        self.fit_to_view = true;
        self.pan = [0.0, 0.0];
        if !self.is_live_server_mode() {
            self.audit_entries = self.db.list_audit_for_image(image_id).unwrap_or_default();
        } else {
            self.audit_entries.clear();
        }
        self.ensure_raw_loaded(image_id);
        if let Some(raw) = self.raw_cache.get(&image_id) {
            let (bins, min_v, max_v) = raw.histogram_256();
            self.histogram_cache = Some((image_id, bins, min_v, max_v));
        }
    }

    pub fn active_image(&self) -> Option<&XrayImage> {
        let id = self.selected_image_id?;
        self.images.iter().find(|i| i.id == id).or_else(|| {
            self.patient_study_groups
                .iter()
                .flat_map(|(_, imgs)| imgs.iter())
                .find(|i| i.id == id)
        })
    }

    pub fn active_image_mut(&mut self) -> Option<&mut XrayImage> {
        let id = self.selected_image_id?;
        if let Some(idx) = self.images.iter().position(|i| i.id == id) {
            return self.images.get_mut(idx);
        }
        for (_, imgs) in &mut self.patient_study_groups {
            if let Some(idx) = imgs.iter().position(|i| i.id == id) {
                return imgs.get_mut(idx);
            }
        }
        None
    }

    pub fn save_active_image_state(&mut self) {
        if self.is_live_server_mode() {
            return;
        }
        if let Some(img) = self.active_image().cloned() {
            if let Err(e) = self.db.update_image_state(
                img.id,
                &img.adjustments,
                &img.overlays,
                img.pixel_spacing_mm,
            ) {
                self.status_message = format!("Failed saving adjustments: {e}");
            }
        }
    }

    pub fn find_image_meta(&self, image_id: Uuid) -> Option<&XrayImage> {
        self.images.iter().find(|i| i.id == image_id).or_else(|| {
            self.patient_study_groups
                .iter()
                .flat_map(|(_, imgs)| imgs.iter())
                .find(|i| i.id == image_id)
        })
    }

    fn sync_loaded_image_meta(
        &mut self,
        image_id: Uuid,
        width: u32,
        height: u32,
        bits_stored: u16,
        pixel_spacing_mm: Option<(f64, f64)>,
        wl_override: Option<(f32, f32)>,
    ) {
        let live_mode = self.is_live_server_mode();
        let apply = |im: &mut XrayImage| {
            if im.id != image_id {
                return;
            }
            im.width = width;
            im.height = height;
            im.bits_stored = bits_stored;
            if let Some(ps) = pixel_spacing_mm {
                im.pixel_spacing_mm = Some(ps);
            }
            if live_mode {
                if let Some((wc, ww)) = wl_override {
                    im.adjustments.window_center = wc;
                    im.adjustments.window_width = ww.max(2.0);
                }
            }
        };
        for im in &mut self.images {
            apply(im);
        }
        for (_, imgs) in &mut self.patient_study_groups {
            for im in imgs {
                apply(im);
            }
        }
        for grp in &mut self.patient_template_groups {
            for im in &mut grp.images {
                apply(im);
            }
        }
    }

    pub fn ensure_raw_loaded(&mut self, image_id: Uuid) {
        if self.raw_cache.contains_key(&image_id) || self.failed_raw_loads.contains(&image_id) {
            return;
        }
        let Some(meta) = self.find_image_meta(image_id).cloned() else {
            return;
        };
        let path = PathBuf::from(&meta.file_path);
        match import_image_file(&path) {
            Ok(ImportedRadiograph::Standard { radiograph, .. }) => {
                self.loads_this_frame += 1;
                let (w, h, bits) = (radiograph.width, radiograph.height, radiograph.bits_stored);
                let wl = Some(radiograph.default_window_level());
                self.raw_cache.insert(image_id, radiograph);
                self.sync_loaded_image_meta(image_id, w, h, bits, None, wl);
            }
            Ok(ImportedRadiograph::Dicom(loaded)) => {
                self.loads_this_frame += 1;
                let (w, h, bits) = (
                    loaded.radiograph.width,
                    loaded.radiograph.height,
                    loaded.radiograph.bits_stored,
                );
                let wl = match (loaded.window_center, loaded.window_width) {
                    (Some(wc), Some(ww)) if ww > 1.0 => Some((wc, ww)),
                    _ => Some(loaded.radiograph.auto_window_level()),
                };
                let ps = loaded.pixel_spacing_mm;
                self.raw_cache.insert(image_id, loaded.radiograph);
                self.sync_loaded_image_meta(image_id, w, h, bits, ps, wl);
            }
            Err(e) => {
                self.failed_raw_loads.insert(image_id);
                let msg = format!("Could not load pixel data {}: {e:#}", path.display());
                if self.last_sql_debug.is_empty() {
                    self.last_sql_debug = msg.clone();
                } else if !self.last_sql_debug.contains("Failed decoding")
                    && !self.last_sql_debug.contains("Could not load pixel data")
                {
                    self.last_sql_debug.push('\n');
                    self.last_sql_debug.push_str(&msg);
                }
                self.status_message = msg;
            }
        }
    }

    pub fn get_or_render_texture(&mut self, ctx: &Context, image_id: Uuid) -> Option<TextureHandle> {
        self.get_or_render_texture_throttled(ctx, image_id, false)
    }

    pub fn get_or_render_texture_throttled(
        &mut self,
        ctx: &Context,
        image_id: Uuid,
        throttle: bool,
    ) -> Option<TextureHandle> {
        if self.failed_raw_loads.contains(&image_id) {
            return None;
        }
        if throttle && !self.raw_cache.contains_key(&image_id) && self.loads_this_frame >= 2 {
            ctx.request_repaint();
            return None;
        }
        self.ensure_raw_loaded(image_id);
        let meta = self.find_image_meta(image_id)?;
        let raw = self.raw_cache.get(&image_id)?;

        if let Some((cached_adj, handle)) = self.texture_cache.get(&image_id) {
            if *cached_adj == meta.adjustments {
                return Some(handle.clone());
            }
        }

        let (w, h, rgba) = raw.render_rgba8(&meta.adjustments);
        let color_img = ColorImage::from_rgba_unmultiplied([w as usize, h as usize], &rgba);
        let handle = ctx.load_texture(
            format!("xray_{}", image_id),
            color_img,
            TextureOptions::LINEAR,
        );
        self.texture_cache
            .insert(image_id, (meta.adjustments.clone(), handle.clone()));
        Some(handle)
    }

    pub fn store_radiograph_into_study(
        &mut self,
        study_id: Uuid,
        raw: RawRadiograph,
        filename: &str,
        body_part: &str,
        pixel_spacing_mm: Option<(f64, f64)>,
        wl_override: Option<(f32, f32)>,
    ) -> anyhow::Result<Uuid> {
        let next_seq = (self.images.len() as i32) + 1;
        let (wc, ww) = wl_override.unwrap_or_else(|| raw.default_window_level());

        if self.is_live_server_mode() {
            if !self.config.server.allow_sql_writes {
                anyhow::bail!(
                    "SQL Server writes are disabled. Enable 'Allow saving new X-rays to SQL Server' in Settings."
                );
            }
            let pat = self
                .patients
                .iter()
                .find(|p| Some(p.id) == self.selected_patient_id)
                .cloned()
                .ok_or_else(|| anyhow::anyhow!("Select a patient first."))?;

            let mut meta = XrayImage::new(
                study_id,
                next_seq,
                "",
                filename,
                raw.width,
                raw.height,
                raw.bits_stored,
            );
            meta.body_part = body_part.to_string();
            meta.pixel_spacing_mm = pixel_spacing_mm;
            meta.technician = self.config.default_technician.clone();
            meta.adjustments.window_center = wc;
            meta.adjustments.window_width = ww;
            if let Some(mount) = self.mount_templates.get(self.active_mount_idx) {
                meta.template_name = mount.name.clone();
                let cur = self.active_mount_slot.min(mount.slots.len().saturating_sub(1));
                if let Some(slot) = mount.slots.get(cur) {
                    meta.hole_index = Some(cur as i32);
                    if !slot.tooth_number.is_empty() {
                        meta.tooth_number = slot.tooth_number.clone();
                    }
                    if !slot.body_part.is_empty() && meta.body_part.is_empty() {
                        meta.body_part = slot.body_part.clone();
                    }
                }
            }

            let ord_id = crate::mssql::save_image_to_external_sql(
                &self.config.server,
                &pat,
                &mut meta,
                &raw,
                self.config.default_mm_per_px,
            )?;
            let img_id = meta.id;

            self.raw_cache.insert(img_id, raw);
            if let Some((_, imgs)) = self
                .patient_study_groups
                .iter_mut()
                .find(|(s, _)| s.id == study_id)
            {
                imgs.push(meta.clone());
            } else {
                let st = self
                    .studies
                    .iter()
                    .find(|s| s.id == study_id)
                    .cloned()
                    .unwrap_or_else(|| Study::new(pat.id, meta.template_name.clone(), "IO"));
                self.patient_study_groups.insert(0, (st, vec![meta.clone()]));
            }
            self.rebuild_template_categories();
            self.refresh_images();
            self.select_image(img_id);
            self.status_message = format!("Saved img{ord_id}.tig to SQL Server & share");
            return Ok(img_id);
        }

        let img_id = Uuid::new_v4();
        let archive_path = self
            .db
            .images_dir()
            .join(format!("{}.png", img_id));
        raw.save_raw_png(&archive_path)?;

        let mut meta = XrayImage::new(
            study_id,
            next_seq,
            archive_path.to_string_lossy().to_string(),
            filename,
            raw.width,
            raw.height,
            raw.bits_stored,
        );
        meta.id = img_id;
        meta.body_part = body_part.to_string();
        meta.pixel_spacing_mm = pixel_spacing_mm;
        meta.technician = self.config.default_technician.clone();
        meta.adjustments.window_center = wc;
        meta.adjustments.window_width = ww;

        self.db.upsert_image(&meta)?;
        let _ = self.db.log_audit(&AuditEntry {
            id: Uuid::new_v4(),
            image_id: img_id,
            action: "ACQUIRE".into(),
            actor: self.config.default_technician.clone(),
            details: format!("Imported/Captured {} ({}x{}, {}-bit)", filename, raw.width, raw.height, raw.bits_stored),
            timestamp: Utc::now(),
        });

        self.raw_cache.insert(img_id, raw);
        self.refresh_images();
        self.select_image(img_id);
        Ok(img_id)
    }

    pub fn import_files(&mut self, paths: Vec<PathBuf>) {
        let Some(study_id) = self.ensure_active_study() else {
            return;
        };
        let mut count = 0usize;
        for path in paths {
            match import_image_file(&path) {
                Ok(ImportedRadiograph::Standard {
                    radiograph,
                    original_filename,
                }) => {
                    if let Ok(id) = self.store_radiograph_into_study(
                        study_id,
                        radiograph,
                        &original_filename,
                        "",
                        None,
                        None,
                    ) {
                        self.assign_to_active_mount_slot(id);
                        count += 1;
                    }
                }
                Ok(ImportedRadiograph::Dicom(loaded)) => {
                    let wl = loaded.window_center.zip(loaded.window_width);
                    let fname = path
                        .file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or("image.dcm");
                    if let Ok(id) = self.store_radiograph_into_study(
                        study_id,
                        loaded.radiograph,
                        fname,
                        &loaded.body_part,
                        loaded.pixel_spacing_mm,
                        wl,
                    ) {
                        self.assign_to_active_mount_slot(id);
                        count += 1;
                    }
                }
                Err(e) => {
                    self.status_message = format!("Import failed ({}): {e}", path.display());
                }
            }
        }
        if count > 0 {
            self.status_message = format!("Imported {count} radiograph(s)");
        }
    }

    pub fn open_acquire_picker(&mut self) {
        self.acquire_modal.session_started = false;
        self.layout = ViewLayout::Acquire;
    }

    pub fn start_new_acquire_session(&mut self, template_idx: usize) {
        let Some(tpl) = self.mount_templates.get(template_idx).cloned() else {
            return;
        };
        let tpl_id = tpl.id.clone();
        let tpl_name = tpl.name.clone();
        let nl = tpl_name.to_ascii_lowercase();
        let modality = if nl.contains("pano") {
            "PX"
        } else if nl.contains("ceph") {
            "DX"
        } else if nl.contains("photo") || nl.contains("ortho") {
            "XC"
        } else {
            "IO"
        };

        self.active_mount_idx = template_idx;
        self.active_mount_slot = 0;

        // Clear all slots so a new take never looks like or overwrites a previous exam
        if let Some(m) = self.mount_templates.get_mut(template_idx) {
            for s in &mut m.slots {
                s.assigned_image_id = None;
            }
        }

        if !self.is_live_server_mode() {
            if let Some(pid) = self.selected_patient_id {
                let s = Study::new(pid, tpl_name.clone(), modality);
                if self.db.upsert_study(&s).is_ok() {
                    let empty_ids: Vec<Option<Uuid>> = vec![None; tpl.slots.len()];
                    let _ = self.db.save_study_mount(s.id, &tpl_id, &empty_ids);
                    self.studies.insert(0, s.clone());
                    self.selected_study_id = Some(s.id);
                    self.selected_image_id = None;
                    self.images.clear();
                    self.refresh_patient_study_groups();
                    self.status_message = format!("Started new take: {tpl_name}");
                }
            }
        } else if self.config.server.allow_sql_writes {
            if let Some(pid) = self.selected_patient_id {
                let s = Study::new(pid, tpl_name.clone(), modality);
                self.studies.insert(0, s.clone());
                self.patient_study_groups.insert(0, (s.clone(), Vec::new()));
                self.selected_study_id = Some(s.id);
                self.selected_image_id = None;
                self.images.clear();
                self.status_message =
                    format!("Started new SQL take: {tpl_name} (saves on exposure)");
            } else {
                self.status_message = "Select a patient first to save captures to SQL Server".into();
            }
        } else {
            self.status_message =
                format!("Previewing template '{tpl_name}' (live server mode is read-only)");
        }

        self.acquire_modal.session_started = true;
    }

    pub fn ensure_active_study(&mut self) -> Option<Uuid> {
        if let Some(sid) = self.selected_study_id {
            return Some(sid);
        }
        let pid = self.selected_patient_id?;
        let tpl_name = self
            .mount_templates
            .get(self.active_mount_idx)
            .map(|m| m.name.clone())
            .unwrap_or_else(|| "Dental X-Ray Exam".to_string());
        let s = Study::new(pid, tpl_name, "IO");
        if self.is_live_server_mode() {
            if !self.config.server.allow_sql_writes {
                return None;
            }
            self.studies.insert(0, s.clone());
            self.patient_study_groups.insert(0, (s.clone(), Vec::new()));
            self.selected_study_id = Some(s.id);
            return Some(s.id);
        }
        if self.db.upsert_study(&s).is_ok() {
            self.studies.insert(0, s.clone());
            self.select_study(s.id);
            return Some(s.id);
        }
        None
    }

    pub fn assign_to_active_mount_slot(&mut self, image_id: Uuid) {
        let mut stamp: Option<(String, String, String, i32)> = None;
        let mut next_slot = self.active_mount_slot;
        if let Some(mount) = self.mount_templates.get_mut(self.active_mount_idx) {
            let tpl_name = mount.name.clone();
            let cur = self.active_mount_slot.min(mount.slots.len().saturating_sub(1));
            if let Some(slot) = mount.slots.get_mut(cur) {
                slot.assigned_image_id = Some(image_id);
                stamp = Some((
                    tpl_name,
                    slot.tooth_number.clone(),
                    slot.body_part.clone(),
                    cur as i32,
                ));
            }
            if self.acquire_modal.auto_mount && !mount.slots.is_empty() {
                // Prefer advancing to the next empty slot; wrap cleanly if all slots are filled
                let len = mount.slots.len();
                let mut picked = (cur + 1) % len;
                for offset in 1..len {
                    let cand = (cur + offset) % len;
                    if mount.slots[cand].assigned_image_id.is_none() {
                        picked = cand;
                        break;
                    }
                }
                next_slot = picked;
            }
        }
        self.active_mount_slot = next_slot;

        if let Some((tpl_name, tooth, body_part, hole_idx)) = stamp {
            let apply = |im: &mut XrayImage| {
                if im.id != image_id {
                    return;
                }
                im.template_name = tpl_name.clone();
                im.hole_index = Some(hole_idx);
                if !tooth.is_empty() {
                    im.tooth_number = tooth.clone();
                }
                if !body_part.is_empty() && im.body_part.is_empty() {
                    im.body_part = body_part.clone();
                }
            };
            for im in &mut self.images {
                apply(im);
            }
            if !self.is_live_server_mode() {
                if let Some(updated) = self.images.iter().find(|i| i.id == image_id).cloned() {
                    let _ = self.db.upsert_image(&updated);
                }
            }
            self.refresh_patient_study_groups();
        }
        self.save_current_study_mount();
    }

    pub fn swap_mount_slots(&mut self, from_idx: usize, to_idx: usize) {
        if from_idx == to_idx {
            return;
        }
        if let Some(mount) = self.mount_templates.get_mut(self.active_mount_idx) {
            if from_idx < mount.slots.len() && to_idx < mount.slots.len() {
                let a = mount.slots[from_idx].assigned_image_id;
                let b = mount.slots[to_idx].assigned_image_id;
                mount.slots[from_idx].assigned_image_id = b;
                mount.slots[to_idx].assigned_image_id = a;
            }
        }
        self.active_mount_slot = to_idx;
        self.save_current_study_mount();
    }

    pub fn clear_mount_slot(&mut self, idx: usize) {
        if let Some(mount) = self.mount_templates.get_mut(self.active_mount_idx) {
            if let Some(slot) = mount.slots.get_mut(idx) {
                slot.assigned_image_id = None;
            }
        }
        self.save_current_study_mount();
    }

    pub fn open_dicom_inspector(&mut self) {
        let Some(img) = self.active_image().cloned() else {
            return;
        };
        let path = PathBuf::from(&img.file_path);
        self.dicom_modal.open = true;
        self.dicom_modal.filter.clear();
        match inspect_dicom_tags(&path) {
            Ok(tags) => {
                self.dicom_modal.tags = tags;
                self.dicom_modal.error = None;
            }
            Err(_) => {
                // Generate live DICOM tags preview from metadata if stored as 16-bit PNG
                let p = self
                    .patients
                    .iter()
                    .find(|x| Some(x.id) == self.selected_patient_id)
                    .cloned();
                let s = self
                    .studies
                    .iter()
                    .find(|x| Some(x.id) == self.selected_study_id)
                    .cloned();
                if let (Some(pat), Some(st), Some(raw)) = (p, s, self.raw_cache.get(&img.id)) {
                    if let Ok(obj) =
                        tv_dicom::build_dicom_object(&pat, &st, &img, raw, &self.config.local_ae_title)
                    {
                        self.dicom_modal.tags = vec![
                            DicomTagEntry { tag: "(0008,0018)".into(), vr: "UI".into(), name: "SOPInstanceUID".into(), value: img.sop_instance_uid.clone() },
                            DicomTagEntry { tag: "(0008,0060)".into(), vr: "CS".into(), name: "Modality".into(), value: st.modality.clone() },
                            DicomTagEntry { tag: "(0010,0010)".into(), vr: "PN".into(), name: "PatientName".into(), value: pat.display_name() },
                            DicomTagEntry { tag: "(0010,0020)".into(), vr: "LO".into(), name: "PatientID".into(), value: pat.patient_id_number.clone() },
                            DicomTagEntry { tag: "(0020,000D)".into(), vr: "UI".into(), name: "StudyInstanceUID".into(), value: st.study_uid.clone() },
                            DicomTagEntry { tag: "(0028,0010)".into(), vr: "US".into(), name: "Rows".into(), value: img.height.to_string() },
                            DicomTagEntry { tag: "(0028,0011)".into(), vr: "US".into(), name: "Columns".into(), value: img.width.to_string() },
                            DicomTagEntry { tag: "(0028,0101)".into(), vr: "US".into(), name: "BitsStored".into(), value: img.bits_stored.to_string() },
                            DicomTagEntry { tag: "(0028,1050)".into(), vr: "DS".into(), name: "WindowCenter".into(), value: format!("{:.1}", img.adjustments.window_center) },
                            DicomTagEntry { tag: "(0028,1051)".into(), vr: "DS".into(), name: "WindowWidth".into(), value: format!("{:.1}", img.adjustments.window_width) },
                        ];
                        let _ = obj;
                        self.dicom_modal.error = None;
                        return;
                    }
                }
                self.dicom_modal.tags.clear();
                self.dicom_modal.error = Some("No DICOM header available".to_string());
            }
        }
    }
}
