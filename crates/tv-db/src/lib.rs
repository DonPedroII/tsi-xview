use anyhow::{Context, Result};
use chrono::{DateTime, NaiveDate, Utc};
use rusqlite::{params, Connection, OptionalExtension};
use std::path::{Path, PathBuf};
use tv_core::{
    AppConfig, AuditEntry, ImageAdjustments, MountTemplate, OverlayItem, PacsDestination, Patient,
    Study, XrayImage,
};
use uuid::Uuid;

pub struct Database {
    conn: Connection,
    data_dir: PathBuf,
}

impl Database {
    pub fn open(data_dir: impl AsRef<Path>) -> Result<Self> {
        let dir = data_dir.as_ref().to_path_buf();
        std::fs::create_dir_all(&dir)?;
        std::fs::create_dir_all(dir.join("images"))?;
        let db_path = dir.join("tsi_xview.db");
        let conn = Connection::open(&db_path)
            .with_context(|| format!("failed to open SQLite database at {}", db_path.display()))?;
        let db = Self { conn, data_dir: dir };
        db.migrate()?;
        Ok(db)
    }

    pub fn open_in_memory() -> Result<Self> {
        let conn = Connection::open_in_memory()?;
        let db = Self {
            conn,
            data_dir: std::env::temp_dir().join("tsi_xview_test"),
        };
        db.migrate()?;
        Ok(db)
    }

    pub fn images_dir(&self) -> PathBuf {
        self.data_dir.join("images")
    }

    fn migrate(&self) -> Result<()> {
        self.conn.execute_batch(
            r#"
            PRAGMA foreign_keys = ON;

            CREATE TABLE IF NOT EXISTS patients (
                id TEXT PRIMARY KEY,
                patient_id_number TEXT NOT NULL,
                first_name TEXT NOT NULL,
                middle_name TEXT NOT NULL DEFAULT '',
                last_name TEXT NOT NULL,
                dob TEXT,
                gender TEXT NOT NULL DEFAULT 'O',
                phone_home TEXT NOT NULL DEFAULT '',
                phone_work TEXT NOT NULL DEFAULT '',
                email TEXT NOT NULL DEFAULT '',
                street_address TEXT NOT NULL DEFAULT '',
                city TEXT NOT NULL DEFAULT '',
                state TEXT NOT NULL DEFAULT '',
                zip_code TEXT NOT NULL DEFAULT '',
                pms_id TEXT NOT NULL DEFAULT '',
                custom1 TEXT NOT NULL DEFAULT '',
                custom2 TEXT NOT NULL DEFAULT '',
                custom3 TEXT NOT NULL DEFAULT '',
                vet_owner TEXT NOT NULL DEFAULT '',
                vet_species TEXT NOT NULL DEFAULT '',
                vet_breed TEXT NOT NULL DEFAULT '',
                notes TEXT NOT NULL DEFAULT '',
                deleted INTEGER NOT NULL DEFAULT 0,
                created_at TEXT NOT NULL,
                updated_at TEXT NOT NULL
            );

            CREATE TABLE IF NOT EXISTS studies (
                id TEXT PRIMARY KEY,
                patient_id TEXT NOT NULL REFERENCES patients(id) ON DELETE CASCADE,
                study_uid TEXT NOT NULL,
                accession_number TEXT NOT NULL DEFAULT '',
                study_description TEXT NOT NULL DEFAULT '',
                study_date TEXT NOT NULL,
                modality TEXT NOT NULL DEFAULT 'DX',
                referring_physician TEXT NOT NULL DEFAULT '',
                admitting_diagnosis TEXT NOT NULL DEFAULT '',
                patient_history TEXT NOT NULL DEFAULT '',
                created_at TEXT NOT NULL
            );

            CREATE TABLE IF NOT EXISTS images (
                id TEXT PRIMARY KEY,
                study_id TEXT NOT NULL REFERENCES studies(id) ON DELETE CASCADE,
                sop_instance_uid TEXT NOT NULL,
                series_uid TEXT NOT NULL,
                sequence_number INTEGER NOT NULL DEFAULT 1,
                file_path TEXT NOT NULL,
                original_filename TEXT NOT NULL DEFAULT '',
                width INTEGER NOT NULL,
                height INTEGER NOT NULL,
                bits_stored INTEGER NOT NULL,
                pixel_spacing_x REAL,
                pixel_spacing_y REAL,
                source_distance_mm REAL,
                magnification_factor REAL,
                body_part TEXT NOT NULL DEFAULT '',
                anatomical_region TEXT NOT NULL DEFAULT '',
                laterality TEXT NOT NULL DEFAULT '',
                view_position TEXT NOT NULL DEFAULT '',
                tooth_number TEXT NOT NULL DEFAULT '',
                exposure_index TEXT NOT NULL DEFAULT '',
                technician TEXT NOT NULL DEFAULT '',
                device_manufacturer TEXT NOT NULL DEFAULT '',
                device_model TEXT NOT NULL DEFAULT '',
                device_serial TEXT NOT NULL DEFAULT '',
                keywords TEXT NOT NULL DEFAULT '',
                template_name TEXT NOT NULL DEFAULT '',
                hole_index INTEGER,
                rejected INTEGER NOT NULL DEFAULT 0,
                reject_reason TEXT NOT NULL DEFAULT '',
                rejected_at TEXT,
                created_at TEXT NOT NULL,
                adjustments_json TEXT NOT NULL,
                overlays_json TEXT NOT NULL
            );

            CREATE TABLE IF NOT EXISTS pacs_destinations (
                id TEXT PRIMARY KEY,
                name TEXT NOT NULL,
                ae_title TEXT NOT NULL,
                host TEXT NOT NULL,
                port INTEGER NOT NULL,
                use_tls INTEGER NOT NULL DEFAULT 0,
                is_mwl INTEGER NOT NULL DEFAULT 0
            );

            CREATE TABLE IF NOT EXISTS audit_log (
                id TEXT PRIMARY KEY,
                image_id TEXT NOT NULL,
                action TEXT NOT NULL,
                actor TEXT NOT NULL,
                details TEXT NOT NULL,
                timestamp TEXT NOT NULL
            );

            CREATE TABLE IF NOT EXISTS settings (
                key TEXT PRIMARY KEY,
                value_json TEXT NOT NULL
            );

            CREATE TABLE IF NOT EXISTS custom_mount_templates (
                id TEXT PRIMARY KEY,
                name TEXT NOT NULL,
                template_json TEXT NOT NULL,
                updated_at TEXT NOT NULL
            );

            CREATE TABLE IF NOT EXISTS study_mounts (
                study_id TEXT PRIMARY KEY REFERENCES studies(id) ON DELETE CASCADE,
                template_id TEXT NOT NULL,
                assignments_json TEXT NOT NULL,
                updated_at TEXT NOT NULL
            );
            "#,
        )?;
        // Safe additive column migrations for existing databases
        let _ = self
            .conn
            .execute("ALTER TABLE images ADD COLUMN template_name TEXT NOT NULL DEFAULT ''", []);
        let _ = self
            .conn
            .execute("ALTER TABLE images ADD COLUMN hole_index INTEGER", []);
        Ok(())
    }

    pub fn load_config(&self) -> Result<AppConfig> {
        let val: Option<String> = self
            .conn
            .query_row(
                "SELECT value_json FROM settings WHERE key = 'app_config'",
                [],
                |row| row.get(0),
            )
            .optional()?;
        match val {
            Some(json) => Ok(serde_json::from_str(&json)?),
            None => Ok(AppConfig::default()),
        }
    }

    pub fn save_config(&self, cfg: &AppConfig) -> Result<()> {
        let json = serde_json::to_string(cfg)?;
        self.conn.execute(
            "INSERT INTO settings (key, value_json) VALUES ('app_config', ?1)
             ON CONFLICT(key) DO UPDATE SET value_json = excluded.value_json",
            params![json],
        )?;
        Ok(())
    }

    pub fn upsert_patient(&self, p: &Patient) -> Result<()> {
        self.conn.execute(
            r#"
            INSERT INTO patients (
                id, patient_id_number, first_name, middle_name, last_name, dob, gender,
                phone_home, phone_work, email, street_address, city, state, zip_code,
                pms_id, custom1, custom2, custom3, vet_owner, vet_species, vet_breed,
                notes, deleted, created_at, updated_at
            ) VALUES (
                ?1, ?2, ?3, ?4, ?5, ?6, ?7,
                ?8, ?9, ?10, ?11, ?12, ?13, ?14,
                ?15, ?16, ?17, ?18, ?19, ?20, ?21,
                ?22, ?23, ?24, ?25
            )
            ON CONFLICT(id) DO UPDATE SET
                patient_id_number = excluded.patient_id_number,
                first_name = excluded.first_name,
                middle_name = excluded.middle_name,
                last_name = excluded.last_name,
                dob = excluded.dob,
                gender = excluded.gender,
                phone_home = excluded.phone_home,
                phone_work = excluded.phone_work,
                email = excluded.email,
                street_address = excluded.street_address,
                city = excluded.city,
                state = excluded.state,
                zip_code = excluded.zip_code,
                pms_id = excluded.pms_id,
                custom1 = excluded.custom1,
                custom2 = excluded.custom2,
                custom3 = excluded.custom3,
                vet_owner = excluded.vet_owner,
                vet_species = excluded.vet_species,
                vet_breed = excluded.vet_breed,
                notes = excluded.notes,
                deleted = excluded.deleted,
                updated_at = excluded.updated_at
            "#,
            params![
                p.id.to_string(),
                p.patient_id_number,
                p.first_name,
                p.middle_name,
                p.last_name,
                p.dob.map(|d| d.format("%Y-%m-%d").to_string()),
                p.gender,
                p.phone_home,
                p.phone_work,
                p.email,
                p.street_address,
                p.city,
                p.state,
                p.zip_code,
                p.pms_id,
                p.custom1,
                p.custom2,
                p.custom3,
                p.vet_owner,
                p.vet_species,
                p.vet_breed,
                p.notes,
                p.deleted as i32,
                p.created_at.to_rfc3339(),
                p.updated_at.to_rfc3339(),
            ],
        )?;
        Ok(())
    }

    pub fn list_patients(&self, query: &str, include_deleted: bool) -> Result<Vec<Patient>> {
        let like = format!("%{}%", query.trim());
        let mut stmt = self.conn.prepare(
            r#"
            SELECT id, patient_id_number, first_name, middle_name, last_name, dob, gender,
                   phone_home, phone_work, email, street_address, city, state, zip_code,
                   pms_id, custom1, custom2, custom3, vet_owner, vet_species, vet_breed,
                   notes, deleted, created_at, updated_at
            FROM patients
            WHERE (?1 = 1 OR deleted = 0)
              AND (
                  patient_id_number LIKE ?2 OR
                  first_name LIKE ?2 OR
                  last_name LIKE ?2 OR
                  vet_owner LIKE ?2 OR
                  pms_id LIKE ?2
              )
            ORDER BY last_name ASC, first_name ASC
            "#,
        )?;
        let rows = stmt.query_map(params![include_deleted as i32, like], |row| {
            let id_str: String = row.get(0)?;
            let dob_str: Option<String> = row.get(5)?;
            let created_str: String = row.get(23)?;
            let updated_str: String = row.get(24)?;
            Ok(Patient {
                id: Uuid::parse_str(&id_str).unwrap_or_default(),
                patient_id_number: row.get(1)?,
                first_name: row.get(2)?,
                middle_name: row.get(3)?,
                last_name: row.get(4)?,
                dob: dob_str.and_then(|s| NaiveDate::parse_from_str(&s, "%Y-%m-%d").ok()),
                gender: row.get(6)?,
                phone_home: row.get(7)?,
                phone_work: row.get(8)?,
                email: row.get(9)?,
                street_address: row.get(10)?,
                city: row.get(11)?,
                state: row.get(12)?,
                zip_code: row.get(13)?,
                pms_id: row.get(14)?,
                custom1: row.get(15)?,
                custom2: row.get(16)?,
                custom3: row.get(17)?,
                vet_owner: row.get(18)?,
                vet_species: row.get(19)?,
                vet_breed: row.get(20)?,
                notes: row.get(21)?,
                deleted: row.get::<_, i32>(22)? != 0,
                created_at: DateTime::parse_from_rfc3339(&created_str)
                    .map(|d| d.with_timezone(&Utc))
                    .unwrap_or_else(|_| Utc::now()),
                updated_at: DateTime::parse_from_rfc3339(&updated_str)
                    .map(|d| d.with_timezone(&Utc))
                    .unwrap_or_else(|_| Utc::now()),
            })
        })?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    pub fn set_patient_deleted(&self, id: Uuid, deleted: bool) -> Result<()> {
        self.conn.execute(
            "UPDATE patients SET deleted = ?1, updated_at = ?2 WHERE id = ?3",
            params![deleted as i32, Utc::now().to_rfc3339(), id.to_string()],
        )?;
        Ok(())
    }

    pub fn upsert_study(&self, s: &Study) -> Result<()> {
        self.conn.execute(
            r#"
            INSERT INTO studies (
                id, patient_id, study_uid, accession_number, study_description,
                study_date, modality, referring_physician, admitting_diagnosis,
                patient_history, created_at
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)
            ON CONFLICT(id) DO UPDATE SET
                study_uid = excluded.study_uid,
                accession_number = excluded.accession_number,
                study_description = excluded.study_description,
                study_date = excluded.study_date,
                modality = excluded.modality,
                referring_physician = excluded.referring_physician,
                admitting_diagnosis = excluded.admitting_diagnosis,
                patient_history = excluded.patient_history
            "#,
            params![
                s.id.to_string(),
                s.patient_id.to_string(),
                s.study_uid,
                s.accession_number,
                s.study_description,
                s.study_date.to_rfc3339(),
                s.modality,
                s.referring_physician,
                s.admitting_diagnosis,
                s.patient_history,
                s.created_at.to_rfc3339(),
            ],
        )?;
        Ok(())
    }

    pub fn list_studies(&self, patient_id: Uuid) -> Result<Vec<Study>> {
        let mut stmt = self.conn.prepare(
            r#"
            SELECT id, patient_id, study_uid, accession_number, study_description,
                   study_date, modality, referring_physician, admitting_diagnosis,
                   patient_history, created_at
            FROM studies
            WHERE patient_id = ?1
            ORDER BY study_date DESC
            "#,
        )?;
        let rows = stmt.query_map(params![patient_id.to_string()], |row| {
            let id_str: String = row.get(0)?;
            let pid_str: String = row.get(1)?;
            let sdate_str: String = row.get(5)?;
            let created_str: String = row.get(10)?;
            Ok(Study {
                id: Uuid::parse_str(&id_str).unwrap_or_default(),
                patient_id: Uuid::parse_str(&pid_str).unwrap_or_default(),
                study_uid: row.get(2)?,
                accession_number: row.get(3)?,
                study_description: row.get(4)?,
                study_date: DateTime::parse_from_rfc3339(&sdate_str)
                    .map(|d| d.with_timezone(&Utc))
                    .unwrap_or_else(|_| Utc::now()),
                modality: row.get(6)?,
                referring_physician: row.get(7)?,
                admitting_diagnosis: row.get(8)?,
                patient_history: row.get(9)?,
                created_at: DateTime::parse_from_rfc3339(&created_str)
                    .map(|d| d.with_timezone(&Utc))
                    .unwrap_or_else(|_| Utc::now()),
            })
        })?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    pub fn upsert_image(&self, img: &XrayImage) -> Result<()> {
        let adj_json = serde_json::to_string(&img.adjustments)?;
        let ov_json = serde_json::to_string(&img.overlays)?;
        let (sx, sy) = match img.pixel_spacing_mm {
            Some((x, y)) => (Some(x), Some(y)),
            None => (None, None),
        };
        self.conn.execute(
            r#"
            INSERT INTO images (
                id, study_id, sop_instance_uid, series_uid, sequence_number, file_path,
                original_filename, width, height, bits_stored, pixel_spacing_x, pixel_spacing_y,
                source_distance_mm, magnification_factor, body_part, anatomical_region,
                laterality, view_position, tooth_number, exposure_index, technician,
                device_manufacturer, device_model, device_serial, keywords,
                template_name, hole_index,
                rejected, reject_reason, rejected_at, created_at, adjustments_json, overlays_json
            ) VALUES (
                ?1, ?2, ?3, ?4, ?5, ?6,
                ?7, ?8, ?9, ?10, ?11, ?12,
                ?13, ?14, ?15, ?16,
                ?17, ?18, ?19, ?20, ?21,
                ?22, ?23, ?24, ?25,
                ?26, ?27,
                ?28, ?29, ?30, ?31, ?32, ?33
            )
            ON CONFLICT(id) DO UPDATE SET
                sequence_number = excluded.sequence_number,
                pixel_spacing_x = excluded.pixel_spacing_x,
                pixel_spacing_y = excluded.pixel_spacing_y,
                source_distance_mm = excluded.source_distance_mm,
                magnification_factor = excluded.magnification_factor,
                body_part = excluded.body_part,
                anatomical_region = excluded.anatomical_region,
                laterality = excluded.laterality,
                view_position = excluded.view_position,
                tooth_number = excluded.tooth_number,
                exposure_index = excluded.exposure_index,
                technician = excluded.technician,
                keywords = excluded.keywords,
                template_name = excluded.template_name,
                hole_index = excluded.hole_index,
                rejected = excluded.rejected,
                reject_reason = excluded.reject_reason,
                rejected_at = excluded.rejected_at,
                adjustments_json = excluded.adjustments_json,
                overlays_json = excluded.overlays_json
            "#,
            params![
                img.id.to_string(),
                img.study_id.to_string(),
                img.sop_instance_uid,
                img.series_uid,
                img.sequence_number,
                img.file_path,
                img.original_filename,
                img.width,
                img.height,
                img.bits_stored,
                sx,
                sy,
                img.source_distance_mm,
                img.magnification_factor,
                img.body_part,
                img.anatomical_region,
                img.laterality,
                img.view_position,
                img.tooth_number,
                img.exposure_index,
                img.technician,
                img.device_manufacturer,
                img.device_model,
                img.device_serial,
                img.keywords,
                img.template_name,
                img.hole_index,
                img.rejected as i32,
                img.reject_reason,
                img.rejected_at.map(|d| d.to_rfc3339()),
                img.created_at.to_rfc3339(),
                adj_json,
                ov_json,
            ],
        )?;
        Ok(())
    }

    pub fn list_images(&self, study_id: Uuid, include_rejected: bool) -> Result<Vec<XrayImage>> {
        let mut stmt = self.conn.prepare(
            r#"
            SELECT id, study_id, sop_instance_uid, series_uid, sequence_number, file_path,
                   original_filename, width, height, bits_stored, pixel_spacing_x, pixel_spacing_y,
                   source_distance_mm, magnification_factor, body_part, anatomical_region,
                   laterality, view_position, tooth_number, exposure_index, technician,
                   device_manufacturer, device_model, device_serial, keywords,
                   template_name, hole_index,
                   rejected, reject_reason, rejected_at, created_at, adjustments_json, overlays_json
            FROM images
            WHERE study_id = ?1 AND (?2 = 1 OR rejected = 0)
            ORDER BY sequence_number ASC, created_at ASC
            "#,
        )?;
        let rows = stmt.query_map(params![study_id.to_string(), include_rejected as i32], |row| {
            let id_str: String = row.get(0)?;
            let sid_str: String = row.get(1)?;
            let sx: Option<f64> = row.get(10)?;
            let sy: Option<f64> = row.get(11)?;
            let rej_at: Option<String> = row.get(29)?;
            let created_str: String = row.get(30)?;
            let adj_json: String = row.get(31)?;
            let ov_json: String = row.get(32)?;
            Ok(XrayImage {
                id: Uuid::parse_str(&id_str).unwrap_or_default(),
                study_id: Uuid::parse_str(&sid_str).unwrap_or_default(),
                sop_instance_uid: row.get(2)?,
                series_uid: row.get(3)?,
                sequence_number: row.get(4)?,
                file_path: row.get(5)?,
                original_filename: row.get(6)?,
                width: row.get(7)?,
                height: row.get(8)?,
                bits_stored: row.get(9)?,
                pixel_spacing_mm: sx.zip(sy),
                source_distance_mm: row.get(12)?,
                magnification_factor: row.get(13)?,
                body_part: row.get(14)?,
                anatomical_region: row.get(15)?,
                laterality: row.get(16)?,
                view_position: row.get(17)?,
                tooth_number: row.get(18)?,
                exposure_index: row.get(19)?,
                technician: row.get(20)?,
                device_manufacturer: row.get(21)?,
                device_model: row.get(22)?,
                device_serial: row.get(23)?,
                keywords: row.get(24)?,
                template_name: row.get(25)?,
                hole_index: row.get(26)?,
                rejected: row.get::<_, i32>(27)? != 0,
                reject_reason: row.get(28)?,
                rejected_at: rej_at.and_then(|s| {
                    DateTime::parse_from_rfc3339(&s)
                        .map(|d| d.with_timezone(&Utc))
                        .ok()
                }),
                created_at: DateTime::parse_from_rfc3339(&created_str)
                    .map(|d| d.with_timezone(&Utc))
                    .unwrap_or_else(|_| Utc::now()),
                adjustments: serde_json::from_str(&adj_json).unwrap_or_default(),
                overlays: serde_json::from_str(&ov_json).unwrap_or_default(),
            })
        })?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    pub fn update_image_state(
        &self,
        id: Uuid,
        adj: &ImageAdjustments,
        overlays: &[OverlayItem],
        pixel_spacing_mm: Option<(f64, f64)>,
    ) -> Result<()> {
        let (sx, sy) = match pixel_spacing_mm {
            Some((x, y)) => (Some(x), Some(y)),
            None => (None, None),
        };
        self.conn.execute(
            "UPDATE images SET adjustments_json = ?1, overlays_json = ?2, pixel_spacing_x = ?3, pixel_spacing_y = ?4 WHERE id = ?5",
            params![
                serde_json::to_string(adj)?,
                serde_json::to_string(overlays)?,
                sx,
                sy,
                id.to_string(),
            ],
        )?;
        Ok(())
    }

    pub fn set_image_rejected(&self, id: Uuid, rejected: bool, reason: &str) -> Result<()> {
        let rej_at = if rejected {
            Some(Utc::now().to_rfc3339())
        } else {
            None
        };
        self.conn.execute(
            "UPDATE images SET rejected = ?1, reject_reason = ?2, rejected_at = ?3 WHERE id = ?4",
            params![rejected as i32, reason, rej_at, id.to_string()],
        )?;
        Ok(())
    }

    pub fn delete_image(&self, id: Uuid) -> Result<()> {
        self.conn
            .execute("DELETE FROM images WHERE id = ?1", params![id.to_string()])?;
        Ok(())
    }

    pub fn list_pacs(&self) -> Result<Vec<PacsDestination>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, name, ae_title, host, port, use_tls, is_mwl FROM pacs_destinations ORDER BY name ASC",
        )?;
        let rows = stmt.query_map([], |row| {
            let id_str: String = row.get(0)?;
            Ok(PacsDestination {
                id: Uuid::parse_str(&id_str).unwrap_or_default(),
                name: row.get(1)?,
                ae_title: row.get(2)?,
                host: row.get(3)?,
                port: row.get(4)?,
                use_tls: row.get::<_, i32>(5)? != 0,
                is_mwl: row.get::<_, i32>(6)? != 0,
            })
        })?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    pub fn upsert_pacs(&self, p: &PacsDestination) -> Result<()> {
        self.conn.execute(
            r#"
            INSERT INTO pacs_destinations (id, name, ae_title, host, port, use_tls, is_mwl)
            VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
            ON CONFLICT(id) DO UPDATE SET
                name = excluded.name,
                ae_title = excluded.ae_title,
                host = excluded.host,
                port = excluded.port,
                use_tls = excluded.use_tls,
                is_mwl = excluded.is_mwl
            "#,
            params![
                p.id.to_string(),
                p.name,
                p.ae_title,
                p.host,
                p.port,
                p.use_tls as i32,
                p.is_mwl as i32,
            ],
        )?;
        Ok(())
    }

    pub fn delete_pacs(&self, id: Uuid) -> Result<()> {
        self.conn.execute(
            "DELETE FROM pacs_destinations WHERE id = ?1",
            params![id.to_string()],
        )?;
        Ok(())
    }

    pub fn log_audit(&self, entry: &AuditEntry) -> Result<()> {
        self.conn.execute(
            "INSERT INTO audit_log (id, image_id, action, actor, details, timestamp) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                entry.id.to_string(),
                entry.image_id.to_string(),
                entry.action,
                entry.actor,
                entry.details,
                entry.timestamp.to_rfc3339(),
            ],
        )?;
        Ok(())
    }

    pub fn list_audit_for_image(&self, image_id: Uuid) -> Result<Vec<AuditEntry>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, image_id, action, actor, details, timestamp FROM audit_log WHERE image_id = ?1 ORDER BY timestamp DESC",
        )?;
        let rows = stmt.query_map(params![image_id.to_string()], |row| {
            let id_str: String = row.get(0)?;
            let img_str: String = row.get(1)?;
            let ts_str: String = row.get(5)?;
            Ok(AuditEntry {
                id: Uuid::parse_str(&id_str).unwrap_or_default(),
                image_id: Uuid::parse_str(&img_str).unwrap_or_default(),
                action: row.get(2)?,
                actor: row.get(3)?,
                details: row.get(4)?,
                timestamp: DateTime::parse_from_rfc3339(&ts_str)
                    .map(|d| d.with_timezone(&Utc))
                    .unwrap_or_else(|_| Utc::now()),
            })
        })?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    pub fn list_custom_templates(&self) -> Result<Vec<MountTemplate>> {
        let mut stmt = self.conn.prepare(
            "SELECT template_json FROM custom_mount_templates ORDER BY name ASC",
        )?;
        let rows = stmt.query_map([], |row| row.get::<_, String>(0))?;
        let mut out = Vec::new();
        for r in rows {
            let json = r?;
            if let Ok(mut tpl) = serde_json::from_str::<MountTemplate>(&json) {
                tpl.is_custom = true;
                for s in &mut tpl.slots {
                    s.assigned_image_id = None;
                }
                out.push(tpl);
            }
        }
        Ok(out)
    }

    pub fn upsert_custom_template(&self, tpl: &MountTemplate) -> Result<()> {
        let mut clean = tpl.clone();
        clean.is_custom = true;
        for s in &mut clean.slots {
            s.assigned_image_id = None;
        }
        let json = serde_json::to_string(&clean)?;
        self.conn.execute(
            "INSERT INTO custom_mount_templates (id, name, template_json, updated_at)
             VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(id) DO UPDATE SET
                name = excluded.name,
                template_json = excluded.template_json,
                updated_at = excluded.updated_at",
            params![clean.id, clean.name, json, Utc::now().to_rfc3339()],
        )?;
        Ok(())
    }

    pub fn delete_custom_template(&self, id: &str) -> Result<()> {
        self.conn.execute(
            "DELETE FROM custom_mount_templates WHERE id = ?1",
            params![id],
        )?;
        Ok(())
    }

    pub fn load_study_mount(&self, study_id: Uuid) -> Result<Option<(String, Vec<Option<Uuid>>)>> {
        let row: Option<(String, String)> = self
            .conn
            .query_row(
                "SELECT template_id, assignments_json FROM study_mounts WHERE study_id = ?1",
                params![study_id.to_string()],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        Ok(row.map(|(tpl_id, json)| {
            let ids = serde_json::from_str(&json).unwrap_or_default();
            (tpl_id, ids)
        }))
    }

    pub fn save_study_mount(
        &self,
        study_id: Uuid,
        template_id: &str,
        assignments: &[Option<Uuid>],
    ) -> Result<()> {
        let json = serde_json::to_string(assignments)?;
        self.conn.execute(
            "INSERT INTO study_mounts (study_id, template_id, assignments_json, updated_at)
             VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(study_id) DO UPDATE SET
                template_id = excluded.template_id,
                assignments_json = excluded.assignments_json,
                updated_at = excluded.updated_at",
            params![
                study_id.to_string(),
                template_id,
                json,
                Utc::now().to_rfc3339()
            ],
        )?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_patient_study_image_roundtrip() {
        let db = Database::open_in_memory().unwrap();
        let p = Patient::new("P-1001", "Jane", "Doe");
        db.upsert_patient(&p).unwrap();

        let s = Study::new(p.id, "Chest PA", "DX");
        db.upsert_study(&s).unwrap();

        let img = XrayImage::new(s.id, 1, "sample.png", "sample.png", 512, 512, 12);
        db.upsert_image(&img).unwrap();

        let patients = db.list_patients("Jane", false).unwrap();
        assert_eq!(patients.len(), 1);
        let studies = db.list_studies(p.id).unwrap();
        assert_eq!(studies.len(), 1);
        let images = db.list_images(s.id, false).unwrap();
        assert_eq!(images.len(), 1);
        assert_eq!(images[0].bits_stored, 12);

        let mut custom = MountTemplate::new_custom("Custom PA Pair");
        db.upsert_custom_template(&custom).unwrap();
        let templates = db.list_custom_templates().unwrap();
        assert_eq!(templates.len(), 1);
        assert_eq!(templates[0].name, "Custom PA Pair");

        db.save_study_mount(s.id, &custom.id, &[Some(img.id)]).unwrap();
        let loaded_mount = db.load_study_mount(s.id).unwrap().unwrap();
        assert_eq!(loaded_mount.0, custom.id);
        assert_eq!(loaded_mount.1, vec![Some(img.id)]);
        custom.name = "Updated".into();
    }
}
