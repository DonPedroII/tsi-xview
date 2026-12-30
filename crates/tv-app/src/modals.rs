use crate::server::{pull_from_server, test_server_connection};
use crate::state::TigerApp;
use chrono::NaiveDate;
use egui::{Context, Window};
use tv_core::measure::calibrate_pixel_spacing;
use tv_core::{OverlayItem, PacsDestination, Patient, ServerMode, Study};
use tv_dicom::{pacs_c_echo, pacs_c_store};
use uuid::Uuid;

pub fn show_modals(app: &mut TigerApp, ctx: &Context) {
    show_patient_modal(app, ctx);
    show_study_modal(app, ctx);
    show_calibration_modal(app, ctx);
    show_reject_modal(app, ctx);
    show_text_note_modal(app, ctx);
    show_dicom_modal(app, ctx);
    show_pacs_modal(app, ctx);
    show_settings_modal(app, ctx);
}

fn show_patient_modal(app: &mut TigerApp, ctx: &Context) {
    if !app.patient_modal.open {
        return;
    }
    let mut open = app.patient_modal.open;
    Window::new(if app.patient_modal.editing_id.is_some() {
        "Edit Dental Patient"
    } else {
        "New Dental Patient"
    })
    .open(&mut open)
    .collapsible(false)
    .show(ctx, |ui| {
        egui::Grid::new("pat_grid").num_columns(2).spacing([10.0, 6.0]).show(ui, |ui| {
            ui.label("Patient / Chart ID *:");
            ui.text_edit_singleline(&mut app.patient_modal.patient_id_number);
            ui.end_row();

            ui.label("First Name *:");
            ui.text_edit_singleline(&mut app.patient_modal.first_name);
            ui.end_row();

            ui.label("Last Name *:");
            ui.text_edit_singleline(&mut app.patient_modal.last_name);
            ui.end_row();

            ui.label("DOB (YYYY-MM-DD):");
            ui.text_edit_singleline(&mut app.patient_modal.dob);
            ui.end_row();

            ui.label("Gender (M/F/O):");
            ui.text_edit_singleline(&mut app.patient_modal.gender);
            ui.end_row();

            ui.label("Phone:");
            ui.text_edit_singleline(&mut app.patient_modal.phone_home);
            ui.end_row();

            ui.label("Email:");
            ui.text_edit_singleline(&mut app.patient_modal.email);
            ui.end_row();
        });

        ui.add_space(8.0);
        ui.horizontal(|ui| {
            if ui.button("Save Patient").clicked() {
                let mut pat = app
                    .patient_modal
                    .editing_id
                    .and_then(|id| app.patients.iter().find(|p| p.id == id).cloned())
                    .unwrap_or_else(|| {
                        Patient::new(
                            app.patient_modal.patient_id_number.trim(),
                            app.patient_modal.first_name.trim(),
                            app.patient_modal.last_name.trim(),
                        )
                    });
                pat.patient_id_number = app.patient_modal.patient_id_number.trim().to_string();
                pat.first_name = app.patient_modal.first_name.trim().to_string();
                pat.last_name = app.patient_modal.last_name.trim().to_string();
                pat.dob = NaiveDate::parse_from_str(app.patient_modal.dob.trim(), "%Y-%m-%d").ok();
                pat.gender = app.patient_modal.gender.trim().to_string();
                pat.phone_home = app.patient_modal.phone_home.trim().to_string();
                pat.email = app.patient_modal.email.trim().to_string();
                pat.updated_at = chrono::Utc::now();

                if let Err(e) = app.db.upsert_patient(&pat) {
                    app.status_message = format!("Save patient failed: {e}");
                } else {
                    app.refresh_patients();
                    app.select_patient(pat.id);
                    app.patient_modal.open = false;
                    app.status_message = format!("Saved patient {}", pat.display_name());
                }
            }
            if ui.button("Cancel").clicked() {
                app.patient_modal.open = false;
            }
        });
    });
    if !open {
        app.patient_modal.open = false;
    }
}

fn show_study_modal(app: &mut TigerApp, ctx: &Context) {
    if !app.study_modal.open {
        return;
    }
    let mut open = app.study_modal.open;
    Window::new("New Study")
        .open(&mut open)
        .collapsible(false)
        .show(ctx, |ui| {
            egui::Grid::new("study_grid").num_columns(2).spacing([10.0, 6.0]).show(ui, |ui| {
                ui.label("Description:");
                ui.text_edit_singleline(&mut app.study_modal.description);
                ui.end_row();

                ui.label("Modality (DX/CR/IO/PX):");
                ui.text_edit_singleline(&mut app.study_modal.modality);
                ui.end_row();

                ui.label("Accession #:");
                ui.text_edit_singleline(&mut app.study_modal.accession_number);
                ui.end_row();

                ui.label("Referring Physician:");
                ui.text_edit_singleline(&mut app.study_modal.referring_physician);
                ui.end_row();
            });
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if ui.button("Create Study").clicked() {
                    if let Some(pid) = app.selected_patient_id {
                        let desc = if app.study_modal.description.trim().is_empty() {
                            "X-Ray Exam".to_string()
                        } else {
                            app.study_modal.description.trim().to_string()
                        };
                        let mod_code = if app.study_modal.modality.trim().is_empty() {
                            "DX".to_string()
                        } else {
                            app.study_modal.modality.trim().to_string()
                        };
                        let mut s = Study::new(pid, desc, mod_code);
                        if !app.study_modal.accession_number.trim().is_empty() {
                            s.accession_number = app.study_modal.accession_number.trim().to_string();
                        }
                        s.referring_physician = app.study_modal.referring_physician.trim().to_string();
                        if let Err(e) = app.db.upsert_study(&s) {
                            app.status_message = format!("Failed creating study: {e}");
                        } else {
                            app.select_patient(pid);
                            app.select_study(s.id);
                            app.study_modal.open = false;
                            app.status_message = format!("Created study {}", s.study_description);
                        }
                    }
                }
                if ui.button("Cancel").clicked() {
                    app.study_modal.open = false;
                }
            });
        });
    if !open {
        app.study_modal.open = false;
    }
}

fn show_calibration_modal(app: &mut TigerApp, ctx: &Context) {
    if !app.calibration_modal.open {
        return;
    }
    let mut open = app.calibration_modal.open;
    Window::new("Calibrate Ruler Scale")
        .open(&mut open)
        .collapsible(false)
        .show(ctx, |ui| {
            ui.label("Enter known physical length of the drawn calibration line (mm):");
            ui.text_edit_singleline(&mut app.calibration_modal.known_mm_text);
            ui.horizontal(|ui| {
                if ui.button("Apply Calibration").clicked() {
                    if let Ok(mm) = app.calibration_modal.known_mm_text.trim().parse::<f64>() {
                        if let Some(sp) = calibrate_pixel_spacing(
                            app.calibration_modal.p1,
                            app.calibration_modal.p2,
                            mm,
                        ) {
                            if let Some(img) = app.active_image_mut() {
                                img.pixel_spacing_mm = Some(sp);
                            }
                            app.save_active_image_state();
                            app.status_message = format!("Calibrated image scale: {:.4} mm/px", sp.0);
                            app.calibration_modal.open = false;
                        }
                    }
                }
                if ui.button("Cancel").clicked() {
                    app.calibration_modal.open = false;
                }
            });
        });
    if !open {
        app.calibration_modal.open = false;
    }
}

fn show_reject_modal(app: &mut TigerApp, ctx: &Context) {
    if !app.reject_modal.open {
        return;
    }
    let mut open = app.reject_modal.open;
    Window::new("Reject Radiograph")
        .open(&mut open)
        .collapsible(false)
        .show(ctx, |ui| {
            ui.label("Select or enter rejection reason:");
            for preset in [
                "Positioning error",
                "Patient motion",
                "Underexposed / Overexposed",
                "Artifact / Cutoff",
                "Wrong patient",
            ] {
                ui.radio_value(&mut app.reject_modal.reason, preset.to_string(), preset);
            }
            ui.text_edit_singleline(&mut app.reject_modal.reason);
            ui.horizontal(|ui| {
                if ui.button("Confirm Reject").clicked() {
                    if let Some(id) = app.selected_image_id {
                        let reason = app.reject_modal.reason.clone();
                        if !app.is_live_server_mode() {
                            let _ = app.db.set_image_rejected(id, true, &reason);
                            app.refresh_images();
                            app.selected_image_id = app.images.first().map(|i| i.id);
                            app.status_message = format!("Image rejected ({reason})");
                        } else {
                            app.status_message = "Live server mode is read-only; reject on external server".into();
                        }
                        app.reject_modal.open = false;
                    }
                }
                if ui.button("Cancel").clicked() {
                    app.reject_modal.open = false;
                }
            });
        });
    if !open {
        app.reject_modal.open = false;
    }
}

fn show_text_note_modal(app: &mut TigerApp, ctx: &Context) {
    if !app.text_modal.open {
        return;
    }
    let mut open = app.text_modal.open;
    Window::new("Add Text Annotation")
        .open(&mut open)
        .collapsible(false)
        .show(ctx, |ui| {
            ui.text_edit_singleline(&mut app.text_modal.text);
            ui.horizontal(|ui| {
                if ui.button("Add").clicked() {
                    let txt = app.text_modal.text.trim().to_string();
                    let pos = app.text_modal.pos;
                    if !txt.is_empty() {
                        if let Some(img) = app.active_image_mut() {
                            img.overlays.push(OverlayItem::TextNote {
                                id: Uuid::new_v4(),
                                pos,
                                text: txt,
                                color: [255, 240, 120, 255],
                            });
                        }
                        app.save_active_image_state();
                    }
                    app.text_modal.open = false;
                }
                if ui.button("Cancel").clicked() {
                    app.text_modal.open = false;
                }
            });
        });
    if !open {
        app.text_modal.open = false;
    }
}

fn show_dicom_modal(app: &mut TigerApp, ctx: &Context) {
    if !app.dicom_modal.open {
        return;
    }
    let mut open = app.dicom_modal.open;
    Window::new("DICOM Tag Inspector")
        .open(&mut open)
        .default_size([640.0, 420.0])
        .show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.label("Filter:");
                ui.text_edit_singleline(&mut app.dicom_modal.filter);
            });
            if let Some(err) = &app.dicom_modal.error {
                ui.colored_label(egui::Color32::RED, err);
            }
            let q = app.dicom_modal.filter.to_ascii_lowercase();
            egui::ScrollArea::vertical().show(ui, |ui| {
                egui::Grid::new("dcm_tags_grid").striped(true).num_columns(4).show(ui, |ui| {
                    ui.strong("Tag");
                    ui.strong("VR");
                    ui.strong("Name");
                    ui.strong("Value");
                    ui.end_row();
                    for t in &app.dicom_modal.tags {
                        if !q.is_empty()
                            && !t.tag.to_ascii_lowercase().contains(&q)
                            && !t.name.to_ascii_lowercase().contains(&q)
                            && !t.value.to_ascii_lowercase().contains(&q)
                        {
                            continue;
                        }
                        ui.monospace(&t.tag);
                        ui.monospace(&t.vr);
                        ui.label(&t.name);
                        ui.label(&t.value);
                        ui.end_row();
                    }
                });
            });
        });
    if !open {
        app.dicom_modal.open = false;
    }
}

fn show_pacs_modal(app: &mut TigerApp, ctx: &Context) {
    if !app.pacs_modal.open {
        return;
    }
    let mut open = app.pacs_modal.open;
    Window::new("PACS Destinations & DICOM Send")
        .open(&mut open)
        .default_width(520.0)
        .show(ctx, |ui| {
            ui.label(format!("Local AE Title: {} (Port {})", app.config.local_ae_title, app.config.local_port));
            ui.separator();

            let mut delete_id = None;
            let pacs_snapshot = app.pacs_list.clone();
            for dest in &pacs_snapshot {
                ui.horizontal(|ui| {
                    ui.strong(&dest.name);
                    ui.label(format!("AE: {}  {}:{}", dest.ae_title, dest.host, dest.port));
                    if ui.button("C-ECHO").clicked() {
                        match pacs_c_echo(&app.config.local_ae_title, dest) {
                            Ok(msg) => app.pacs_modal.status_msg = msg,
                            Err(e) => app.pacs_modal.status_msg = format!("C-ECHO error: {e}"),
                        }
                    }
                    if ui.button("Send Active Image").clicked() {
                        if let (Some(pat), Some(st), Some(img)) = (
                            app.patients.iter().find(|p| Some(p.id) == app.selected_patient_id).cloned(),
                            app.studies.iter().find(|s| Some(s.id) == app.selected_study_id).cloned(),
                            app.active_image().cloned(),
                        ) {
                            app.ensure_raw_loaded(img.id);
                            if let Some(raw) = app.raw_cache.get(&img.id) {
                                match pacs_c_store(&app.config.local_ae_title, dest, &pat, &st, &img, raw) {
                                    Ok(msg) => app.pacs_modal.status_msg = msg,
                                    Err(e) => app.pacs_modal.status_msg = format!("C-STORE error: {e}"),
                                }
                            }
                        } else {
                            app.pacs_modal.status_msg = "Select an active image first".into();
                        }
                    }
                    if ui.button("Remove").clicked() {
                        delete_id = Some(dest.id);
                    }
                });
            }
            if let Some(id) = delete_id {
                let _ = app.db.delete_pacs(id);
                app.refresh_pacs();
            }

            if !app.pacs_modal.status_msg.is_empty() {
                ui.add_space(4.0);
                ui.label(&app.pacs_modal.status_msg);
            }

            ui.separator();
            ui.strong("Add PACS / MWL Server");
            egui::Grid::new("pacs_add").num_columns(2).show(ui, |ui| {
                ui.label("Name:");
                ui.text_edit_singleline(&mut app.pacs_modal.name);
                ui.end_row();
                ui.label("AE Title:");
                ui.text_edit_singleline(&mut app.pacs_modal.ae_title);
                ui.end_row();
                ui.label("Host / IP:");
                ui.text_edit_singleline(&mut app.pacs_modal.host);
                ui.end_row();
                ui.label("Port:");
                ui.text_edit_singleline(&mut app.pacs_modal.port);
                ui.end_row();
            });
            ui.checkbox(&mut app.pacs_modal.is_mwl, "Modality Worklist (MWL) Node");
            if ui.button("Add Destination").clicked() {
                let port: u16 = app.pacs_modal.port.trim().parse().unwrap_or(104);
                let dest = PacsDestination {
                    id: Uuid::new_v4(),
                    name: app.pacs_modal.name.trim().to_string(),
                    ae_title: app.pacs_modal.ae_title.trim().to_string(),
                    host: app.pacs_modal.host.trim().to_string(),
                    port,
                    use_tls: app.pacs_modal.use_tls,
                    is_mwl: app.pacs_modal.is_mwl,
                };
                if !dest.ae_title.is_empty() && !dest.host.is_empty() {
                    let _ = app.db.upsert_pacs(&dest);
                    app.refresh_pacs();
                    app.pacs_modal.name.clear();
                }
            }
        });
    if !open {
        app.pacs_modal.open = false;
    }
}

fn show_settings_modal(app: &mut TigerApp, ctx: &Context) {
    if !app.settings_open {
        return;
    }
    let mut open = app.settings_open;
    Window::new("Dental Practice, Calibration & Server Settings")
        .open(&mut open)
        .default_width(500.0)
        .collapsible(false)
        .show(ctx, |ui| {
            ui.strong("Dental Practice, Sensor & DICOM");
            egui::Grid::new("settings_practice_grid")
                .num_columns(2)
                .spacing([10.0, 6.0])
                .show(ui, |ui| {
                    ui.label("Practice Name:");
                    ui.text_edit_singleline(&mut app.config.practice_name);
                    ui.end_row();

                    ui.label("Default Sensor Pitch (mm/px):");
                    ui.horizontal(|ui| {
                        ui.add(
                            egui::TextEdit::singleline(&mut app.default_pitch_input)
                                .desired_width(80.0),
                        );
                        if ui.small_button("Schick 33 (0.015)").clicked() {
                            app.default_pitch_input = "0.0150".to_string();
                            app.config.default_mm_per_px = 0.015;
                        }
                        if ui.small_button("0.030").clicked() {
                            app.default_pitch_input = "0.0300".to_string();
                            app.config.default_mm_per_px = 0.030;
                        }
                    });
                    ui.end_row();

                    ui.label("Local DICOM AE Title:");
                    ui.text_edit_singleline(&mut app.config.local_ae_title);
                    ui.end_row();

                    ui.label("Default Technician:");
                    ui.text_edit_singleline(&mut app.config.default_technician);
                    ui.end_row();
                });

            ui.separator();
            ui.strong("Local Network Server (Data Source)");
            egui::Grid::new("settings_server_grid")
                .num_columns(2)
                .spacing([10.0, 6.0])
                .show(ui, |ui| {
                    ui.label("Connection Mode:");
                    egui::ComboBox::from_id_salt("server_mode_cb")
                        .selected_text(app.config.server.mode.label())
                        .show_ui(ui, |ui| {
                            for mode in ServerMode::ALL {
                                ui.selectable_value(&mut app.config.server.mode, mode, mode.label());
                            }
                        });
                    ui.end_row();

                    if app.config.server.mode != ServerMode::LocalStandalone {
                        let addr_label = match app.config.server.mode {
                            ServerMode::ExternalSql => "Server Name:",
                            ServerMode::NetworkShare => "UNC / Folder Path:",
                            ServerMode::HttpSync => "Server IP / Host:",
                            ServerMode::DicomPacs => "PACS IP / Hostname:",
                            ServerMode::LocalStandalone => "Address:",
                        };
                        ui.label(addr_label);
                        ui.horizontal(|ui| {
                            ui.text_edit_singleline(&mut app.config.server.address);
                            if app.config.server.mode == ServerMode::NetworkShare
                                && ui.button("Browse...").clicked()
                            {
                                if let Some(folder) = rfd::FileDialog::new().pick_folder() {
                                    app.config.server.address =
                                        folder.to_string_lossy().to_string();
                                }
                            }
                        });
                        ui.end_row();

                        if app.config.server.mode == ServerMode::ExternalSql {
                            ui.label("Database Name:");
                            ui.text_edit_singleline(&mut app.config.server.database_name);
                            ui.end_row();

                            ui.label("Authentication:");
                            egui::ComboBox::from_id_salt("sql_auth_cb")
                                .selected_text(if app.config.server.sql_auth {
                                    "SQL Server Authentication"
                                } else {
                                    "Windows Authentication"
                                })
                                .show_ui(ui, |ui| {
                                    ui.selectable_value(
                                        &mut app.config.server.sql_auth,
                                        true,
                                        "SQL Server Authentication",
                                    );
                                    ui.selectable_value(
                                        &mut app.config.server.sql_auth,
                                        false,
                                        "Windows Authentication",
                                    );
                                });
                            ui.end_row();
                        }

                        if matches!(
                            app.config.server.mode,
                            ServerMode::HttpSync | ServerMode::DicomPacs
                        ) {
                            ui.label("Port:");
                            if ui.text_edit_singleline(&mut app.server_port_input).changed() {
                                if let Ok(p) = app.server_port_input.trim().parse::<u16>() {
                                    app.config.server.port = p;
                                }
                            }
                            ui.end_row();
                        }

                        if app.config.server.mode == ServerMode::DicomPacs {
                            ui.label("Remote AE Title:");
                            ui.text_edit_singleline(&mut app.config.server.remote_ae_title);
                            ui.end_row();
                        }

                        if matches!(
                            app.config.server.mode,
                            ServerMode::ExternalSql | ServerMode::NetworkShare
                        ) {
                            ui.label("Images Folder:");
                            ui.horizontal(|ui| {
                                ui.text_edit_singleline(&mut app.config.server.images_share_path);
                                if ui.button("Browse...").clicked() {
                                    if let Some(folder) = rfd::FileDialog::new().pick_folder() {
                                        app.config.server.images_share_path =
                                            folder.to_string_lossy().to_string();
                                    }
                                }
                            });
                            ui.end_row();
                        }

                        if app.config.server.mode != ServerMode::ExternalSql
                            || app.config.server.sql_auth
                        {
                            ui.label(if app.config.server.mode == ServerMode::ExternalSql {
                                "User Name:"
                            } else {
                                "Username (optional):"
                            });
                            ui.text_edit_singleline(&mut app.config.server.username);
                            ui.end_row();
                        }

                        if app.config.server.mode == ServerMode::ExternalSql
                            && app.config.server.sql_auth
                        {
                            ui.label("Password:");
                            ui.add(
                                egui::TextEdit::singleline(&mut app.config.server.password)
                                    .password(true),
                            );
                            ui.end_row();
                        }
                    }
                });

            if app.config.server.mode != ServerMode::LocalStandalone {
                ui.checkbox(
                    &mut app.config.server.auto_sync_on_startup,
                    "Auto-pull from local server on startup",
                );
            }
            if app.config.server.mode == ServerMode::ExternalSql {
                ui.add_space(4.0);
                ui.checkbox(
                    &mut app.config.server.allow_sql_writes,
                    "Allow saving new X-rays to SQL Server (test on a test patient first)",
                );
                if app.config.server.allow_sql_writes {
                    ui.colored_label(
                        crate::theme::WARNING,
                        "Caution: new captures insert into dbo.Images and write img<OrdID>.tig to Images Folder. Back up the DB before clinic-wide use.",
                    );
                }
            }

            if !app.server_test_status.is_empty() {
                ui.add_space(4.0);
                ui.label(&app.server_test_status);
            }

            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if app.config.server.mode != ServerMode::LocalStandalone {
                    if ui.button("Test Connection").clicked() {
                        if let Ok(p) = app.server_port_input.trim().parse::<u16>() {
                            app.config.server.port = p;
                        }
                        if app.config.server.mode == ServerMode::ExternalSql {
                            app.sql_testing_connection = true;
                            app.server_test_status = "Testing SQL Server connection...".into();
                            app.sql_worker.send(crate::mssql::SqlRequest::TestConnection {
                                cfg: app.config.server.clone(),
                            });
                        } else {
                            match test_server_connection(&app.config) {
                                Ok(msg) => app.server_test_status = format!("OK: {msg}"),
                                Err(e) => app.server_test_status = format!("Error: {e}"),
                            }
                        }
                    }
                    let btn_lbl = if app.is_live_server_mode() {
                        "Connect & Refresh Patients"
                    } else {
                        "Pull Data Now"
                    };
                    if ui.button(btn_lbl).clicked() {
                        if let Ok(p) = app.server_port_input.trim().parse::<u16>() {
                            app.config.server.port = p;
                        }
                        if let Ok(pitch) = app.default_pitch_input.trim().parse::<f64>() {
                            if pitch > 0.0 {
                                app.config.default_mm_per_px = pitch;
                            }
                        }
                        let _ = app.db.save_config(&app.config);
                        if app.is_live_server_mode() {
                            app.clear_selected_patient();
                            app.live_all_patients.clear();
                            app.server_test_status =
                                "Connecting & loading patients in background...".into();
                            app.refresh_patients();
                        } else {
                            match pull_from_server(app) {
                                Ok(msg) => {
                                    app.server_test_status = msg.clone();
                                    app.status_message = msg;
                                }
                                Err(e) => {
                                    app.server_test_status = format!("Error: {e}");
                                    app.status_message = format!("Error: {e}");
                                }
                            }
                        }
                    }
                }

                if ui.button("Save Settings").clicked() {
                    if let Ok(p) = app.server_port_input.trim().parse::<u16>() {
                        app.config.server.port = p;
                    }
                    if let Ok(pitch) = app.default_pitch_input.trim().parse::<f64>() {
                        if pitch > 0.0 {
                            app.config.default_mm_per_px = pitch;
                        }
                    }
                    let _ = app.db.save_config(&app.config);
                    app.clear_selected_patient();
                    app.live_all_patients.clear();
                    app.refresh_patients();
                    app.settings_open = false;
                    app.status_message = "Saved dental & server configuration".into();
                }
            });

            ui.separator();
            ui.heading("Software Updates");
            ui.horizontal(|ui| {
                ui.label(format!(
                    "Current version: v{}",
                    crate::updater::CURRENT_VERSION
                ));
                if ui.button("Check for Updates").clicked() {
                    app.update_checker.check(true);
                }
                if ui.button("Open Releases").clicked() {
                    crate::updater::open_url(crate::updater::RELEASES_URL);
                }
            });
            match app.update_status.clone() {
                crate::updater::UpdateStatus::Idle => {}
                crate::updater::UpdateStatus::Checking => {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.small("Checking GitHub Releases...");
                    });
                }
                crate::updater::UpdateStatus::Installing(msg)
                | crate::updater::UpdateStatus::ReadyToRestart(msg) => {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.colored_label(crate::theme::ACCENT, msg);
                    });
                }
                crate::updater::UpdateStatus::UpToDate(msg) => {
                    ui.colored_label(crate::theme::SUCCESS, msg);
                }
                crate::updater::UpdateStatus::Available(info) => {
                    ui.colored_label(
                        crate::theme::ACCENT,
                        format!("New version v{} is available!", info.latest_version),
                    );
                    if !info.notes_preview.is_empty() {
                        ui.small(&info.notes_preview);
                    }
                    ui.horizontal(|ui| {
                        if cfg!(target_os = "windows") && info.windows_asset_url.is_some() {
                            if crate::theme::primary_button(ui, "Install Update & Restart").clicked()
                            {
                                app.update_checker.install(info.clone());
                            }
                        }
                        if ui.button("Open Release Page").clicked() {
                            crate::updater::open_url(&info.html_url);
                        }
                    });
                }
                crate::updater::UpdateStatus::Failed(err) => {
                    ui.colored_label(crate::theme::WARNING, format!("Update check: {err}"));
                }
            }
        });
    if !open {
        app.settings_open = false;
    }
}
