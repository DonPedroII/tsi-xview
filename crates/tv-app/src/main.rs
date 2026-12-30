#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod modals;
mod mssql;
mod server;
mod state;
mod theme;
mod updater;
mod viewer;

use eframe::egui;
use state::{PatientFindBy, TigerApp, ToolMode, ViewLayout};
use std::path::PathBuf;
use tv_core::{ImageAdjustments, ServerMode};
use tv_dicom::export_dicom_file;

fn default_data_dir() -> PathBuf {
    if let Ok(local) = std::env::var("LOCALAPPDATA") {
        PathBuf::from(local).join("TSI-Xview")
    } else {
        PathBuf::from("tsi_xview_data")
    }
}

struct EframeWrapper {
    app: TigerApp,
}

impl eframe::App for EframeWrapper {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        let app = &mut self.app;
        app.loads_this_frame = 0;
        app.poll_sql_worker();
        if app.pending_exit_for_update {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            return;
        }

        // Keyboard shortcuts for fullscreen inspection & prev/next X-ray navigation
        if ctx.input(|i| i.key_pressed(egui::Key::F11)) {
            app.fullscreen_viewer = !app.fullscreen_viewer;
        } else if app.fullscreen_viewer && ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            app.fullscreen_viewer = false;
        }
        if app.fullscreen_viewer != app.prev_fullscreen_state {
            app.prev_fullscreen_state = app.fullscreen_viewer;
            ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(app.fullscreen_viewer));
        }
        if app.layout == ViewLayout::Single && !ctx.wants_keyboard_input() {
            if ctx.input(|i| i.key_pressed(egui::Key::ArrowLeft)) {
                step_adjacent_image(app, -1);
            } else if ctx.input(|i| i.key_pressed(egui::Key::ArrowRight)) {
                step_adjacent_image(app, 1);
            }
        }

        if app.sql_loading_patients
            || app.sql_loading_images
            || app.sql_testing_connection
            || app.acquire_modal.schick_acquiring
            || matches!(
                app.update_status,
                crate::updater::UpdateStatus::Checking
                    | crate::updater::UpdateStatus::Installing(_)
            )
        {
            ctx.request_repaint_after(std::time::Duration::from_millis(50));
        }

        // Debounced live SQL patient filter only when full list isn't cached in RAM
        if let Some(ts) = app.search_debounce_at {
            if ts.elapsed() >= std::time::Duration::from_millis(160) {
                app.refresh_patients();
            } else {
                ctx.request_repaint_after(std::time::Duration::from_millis(170));
            }
        }

        // Drag-and-drop file import onto window (local or SQL-writable mode)
        if app.can_save_new_images() {
            let dropped: Vec<PathBuf> = ctx.input(|i| {
                i.raw
                    .dropped_files
                    .iter()
                    .filter_map(|f| f.path.clone())
                    .collect()
            });
            if !dropped.is_empty() {
                app.import_files(dropped);
            }
        }

        // Top Menu Bar (hidden during Fullscreen so only the X-ray + bottom nav remain)
        if !app.fullscreen_viewer {
        egui::TopBottomPanel::top("top_menu_bar").show(ctx, |ui| {
            egui::menu::bar(ui, |ui| {
                ui.strong("TSI-Xview Dental");
                ui.separator();

                ui.menu_button("File", |ui| {
                    if ui.button("Acquire New X-Ray...").clicked() {
                        app.open_acquire_picker();
                        ui.close_menu();
                    }
                    if !app.is_live_server_mode() && ui.button("New Patient...").clicked() {
                        app.open_new_patient_modal();
                        ui.close_menu();
                    }
                    if !app.is_live_server_mode()
                        && app.selected_patient_id.is_some()
                        && ui.button("New Exam / Study...").clicked()
                    {
                        app.study_modal = Default::default();
                        app.study_modal.modality = "IO".into();
                        app.study_modal.open = true;
                        ui.close_menu();
                    }
                    ui.separator();
                    if ui
                        .add_enabled(
                            app.selected_image_id.is_some(),
                            egui::Button::new("Export PNG / JPEG / TIFF..."),
                        )
                        .clicked()
                    {
                        export_active_rendered(app);
                        ui.close_menu();
                    }
                    if ui
                        .add_enabled(
                            app.selected_image_id.is_some(),
                            egui::Button::new("Export DICOM (.dcm)..."),
                        )
                        .clicked()
                    {
                        export_active_dicom(app);
                        ui.close_menu();
                    }
                    if ui.button("PACS Send...").clicked() {
                        app.pacs_modal.open = true;
                        ui.close_menu();
                    }
                });

                ui.menu_button("View", |ui| {
                    ui.checkbox(&mut app.show_patients_panel, "Patients Panel");
                    ui.checkbox(&mut app.show_enhancements_panel, "Enhancements & Info Panel");
                    if !app.is_live_server_mode() {
                        ui.checkbox(&mut app.show_import_folder_panel, "Quick Import Folder");
                    }
                    ui.checkbox(&mut app.show_rejected_images, "Show Rejected Images");
                    ui.separator();
                    if ui
                        .selectable_label(app.layout == ViewLayout::Grid, "Images (Thumbnails)")
                        .clicked()
                    {
                        app.layout = ViewLayout::Grid;
                        ui.close_menu();
                    }
                    if ui
                        .selectable_label(app.layout == ViewLayout::Mount, "Mount (Templates)")
                        .clicked()
                    {
                        app.layout = ViewLayout::Mount;
                        ui.close_menu();
                    }
                    if ui
                        .selectable_label(app.layout == ViewLayout::Single, "View (Single X-Ray)")
                        .clicked()
                    {
                        app.layout = ViewLayout::Single;
                        ui.close_menu();
                    }
                    if ui
                        .selectable_label(app.layout == ViewLayout::Acquire, "Acquire New X-Ray")
                        .clicked()
                    {
                        app.open_acquire_picker();
                        ui.close_menu();
                    }
                    if ui
                        .selectable_label(app.layout == ViewLayout::Templates, "Template Builder")
                        .clicked()
                    {
                        app.layout = ViewLayout::Templates;
                        ui.close_menu();
                    }
                    ui.separator();
                    if ui.checkbox(&mut app.fullscreen_viewer, "Fullscreen").changed() {
                        ui.close_menu();
                    }
                });

                ui.menu_button("Templates", |ui| {
                    if ui.button("Create / Edit Templates...").clicked() {
                        app.layout = ViewLayout::Templates;
                        app.template_editor.status.clear();
                        ui.close_menu();
                    }
                    ui.separator();
                    for idx in 0..app.mount_templates.len() {
                        let name = app.mount_templates[idx].name.clone();
                        let is_custom = app.mount_templates[idx].is_custom;
                        let lbl = if is_custom {
                            format!("* {}", name)
                        } else {
                            name
                        };
                        if ui
                            .selectable_label(app.active_mount_idx == idx, lbl)
                            .clicked()
                        {
                            app.active_mount_idx = idx;
                            app.active_mount_slot = 0;
                            let imgs: Vec<uuid::Uuid> = app.images.iter().map(|i| i.id).collect();
                            if let Some(m) = app.mount_templates.get_mut(idx) {
                                for (i, slot) in m.slots.iter_mut().enumerate() {
                                    if slot.assigned_image_id.is_none() {
                                        slot.assigned_image_id = imgs.get(i).copied();
                                    }
                                }
                            }
                            app.save_current_study_mount();
                            app.layout = ViewLayout::Mount;
                            ui.close_menu();
                        }
                    }
                });

                ui.menu_button("DICOM / PACS", |ui| {
                    if ui.button("DICOM Tag Inspector").clicked() {
                        app.open_dicom_inspector();
                        ui.close_menu();
                    }
                    if ui.button("PACS Destinations & Send").clicked() {
                        app.pacs_modal.open = true;
                        ui.close_menu();
                    }
                });

                if ui.button("Settings").clicked() {
                    app.server_port_input = app.config.server.port.to_string();
                    app.default_pitch_input = format!("{:.4}", app.config.default_mm_per_px);
                    app.server_test_status.clear();
                    app.settings_open = true;
                }
                if app.config.server.mode != ServerMode::LocalStandalone
                    && ui.button("Sync Server").clicked()
                {
                    match server::pull_from_server(app) {
                        Ok(msg) => app.status_message = msg,
                        Err(e) => app.status_message = format!("Server sync error: {e}"),
                    }
                }

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    match app.update_status.clone() {
                        crate::updater::UpdateStatus::Available(info) => {
                            let label = if cfg!(target_os = "windows")
                                && info.windows_asset_url.is_some()
                            {
                                format!("Install Update v{}", info.latest_version)
                            } else {
                                format!("Update v{} Available", info.latest_version)
                            };
                            if theme::primary_button(ui, &label)
                                .on_hover_text(
                                    "Downloads, verifies SHA-256 checksum, updates, and restarts TSI-Xview",
                                )
                                .clicked()
                            {
                                if cfg!(target_os = "windows") && info.windows_asset_url.is_some() {
                                    app.update_checker.install(info);
                                } else {
                                    crate::updater::open_url(&info.html_url);
                                }
                            }
                        }
                        crate::updater::UpdateStatus::Installing(msg) => {
                            ui.spinner();
                            ui.colored_label(theme::ACCENT, msg);
                        }
                        _ => {}
                    }
                    if app.is_live_server_mode() {
                        ui.colored_label(
                            egui::Color32::from_rgb(120, 225, 160),
                            format!("Live Server: {}", app.config.server.address),
                        );
                    }
                });
            });

            // Polished workspace tab strip
            ui.separator();
            ui.horizontal(|ui| {
                ui.add_space(2.0);
                if theme::tab_button(ui, app.layout == ViewLayout::Grid, "Images").clicked() {
                    app.layout = ViewLayout::Grid;
                }
                if theme::tab_button(ui, app.layout == ViewLayout::Mount, "Mount").clicked() {
                    app.layout = ViewLayout::Mount;
                }
                if theme::tab_button(ui, app.layout == ViewLayout::Single, "View").clicked() {
                    app.layout = ViewLayout::Single;
                }
                if theme::tab_button(ui, app.layout == ViewLayout::Acquire, "Acquire").clicked() {
                    app.open_acquire_picker();
                }
                if theme::tab_button(ui, app.layout == ViewLayout::Templates, "Templates").clicked()
                {
                    app.layout = ViewLayout::Templates;
                }
            });

            // Contextual toolbar ONLY when inspecting a single X-ray or arranging a Mount template
            if app.selected_patient_id.is_some() && app.layout == ViewLayout::Single {
                ui.separator();
                ui.horizontal_wrapped(|ui| {
                    if ui.button("< Images").clicked() {
                        app.layout = ViewLayout::Grid;
                    }
                    if ui.button("Mount").clicked() {
                        app.layout = ViewLayout::Mount;
                    }
                    ui.separator();
                    for tool in [
                        ToolMode::PanZoom,
                        ToolMode::WindowLevel,
                        ToolMode::Ruler,
                        ToolMode::Angle,
                        ToolMode::CobbAngle,
                        ToolMode::Calibrate,
                        ToolMode::TextNote,
                        ToolMode::StampLeft,
                        ToolMode::StampRight,
                        ToolMode::MaskRect,
                    ] {
                        if ui
                            .selectable_label(app.tool == tool, tool.label())
                            .clicked()
                        {
                            app.tool = tool;
                            app.draft_points.clear();
                        }
                    }
                    ui.separator();
                    if ui.button("Undo").clicked() {
                        if let Some(img) = app.active_image_mut() {
                            img.overlays.pop();
                        }
                        app.save_active_image_state();
                    }
                    if ui.button("Rot 90").clicked() {
                        if let Some(img) = app.active_image_mut() {
                            img.adjustments.rotation_deg =
                                (img.adjustments.rotation_deg + 90) % 360;
                        }
                        app.save_active_image_state();
                    }
                    if ui.button("Flip H").clicked() {
                        if let Some(img) = app.active_image_mut() {
                            img.adjustments.flip_h = !img.adjustments.flip_h;
                        }
                        app.save_active_image_state();
                    }
                    if ui.button("Flip V").clicked() {
                        if let Some(img) = app.active_image_mut() {
                            img.adjustments.flip_v = !img.adjustments.flip_v;
                        }
                        app.save_active_image_state();
                    }
                    if ui.button("Invert").clicked() {
                        if let Some(img) = app.active_image_mut() {
                            img.adjustments.invert = !img.adjustments.invert;
                        }
                        app.save_active_image_state();
                    }
                    if ui.button("Fit").clicked() {
                        app.fit_to_view = true;
                        app.pan = [0.0, 0.0];
                    }
                    if ui.button("1:1").clicked() {
                        app.fit_to_view = false;
                        app.zoom = 1.0;
                    }
                    ui.toggle_value(&mut app.show_enhancements_panel, "Enhancements");
                    let fs_lbl = if app.fullscreen_viewer {
                        "Exit Fullscreen (Esc)"
                    } else {
                        "Fullscreen (F11)"
                    };
                    if theme::tab_button(ui, app.fullscreen_viewer, fs_lbl).clicked() {
                        app.fullscreen_viewer = !app.fullscreen_viewer;
                    }
                });
            } else if app.selected_patient_id.is_some() && app.layout == ViewLayout::Mount {
                ui.separator();
                ui.horizontal_wrapped(|ui| {
                    if ui.button("< Images").clicked() {
                        app.layout = ViewLayout::Grid;
                    }
                    ui.separator();
                    ui.label("Template:");
                    let cur_name = app
                        .mount_templates
                        .get(app.active_mount_idx)
                        .map(|m| m.name.as_str())
                        .unwrap_or("Template");
                    let prev_idx = app.active_mount_idx;
                    egui::ComboBox::from_id_salt("mount_tpl_cb")
                        .selected_text(cur_name)
                        .show_ui(ui, |ui| {
                            for (idx, m) in app.mount_templates.iter().enumerate() {
                                let label = if m.is_custom {
                                    format!("* {}", m.name)
                                } else {
                                    format!("{} ({})", m.name, m.category)
                                };
                                ui.selectable_value(&mut app.active_mount_idx, idx, label);
                            }
                        });
                    if app.active_mount_idx != prev_idx {
                        app.active_mount_slot = 0;
                        let imgs: Vec<uuid::Uuid> = app.images.iter().map(|i| i.id).collect();
                        if let Some(m) = app.mount_templates.get_mut(app.active_mount_idx) {
                            for (idx, slot) in m.slots.iter_mut().enumerate() {
                                if slot.assigned_image_id.is_none() {
                                    slot.assigned_image_id = imgs.get(idx).copied();
                                }
                            }
                        }
                        app.save_current_study_mount();
                    }
                    if ui.button("Edit Templates").clicked() {
                        app.layout = ViewLayout::Templates;
                        app.template_editor.status.clear();
                    }
                });
            }
        });
        }

        // Bottom Action Bar (in Fullscreen, shows only navigation controls)
        egui::TopBottomPanel::bottom("bottom_action_bar").show(ctx, |ui| {
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                if !app.fullscreen_viewer {
                    if theme::primary_button(ui, "+ Acquire").clicked() {
                        app.open_acquire_picker();
                    }
                }
                if app.selected_patient_id.is_some() {
                    if app.layout == ViewLayout::Single {
                        let nav_list = current_patient_image_ids(app);
                        let total = nav_list.len();
                        let pos_idx = app
                            .selected_image_id
                            .and_then(|id| nav_list.iter().position(|x| *x == id))
                            .unwrap_or(0);
                        if ui
                            .add_enabled(total > 1, egui::Button::new("  <  "))
                            .on_hover_text("Previous X-Ray (Left Arrow)")
                            .clicked()
                        {
                            step_adjacent_image(app, -1);
                        }
                        if total > 0 {
                            ui.label(format!("{} / {}", pos_idx + 1, total));
                        }
                        if ui
                            .add_enabled(total > 1, egui::Button::new("  >  "))
                            .on_hover_text("Next X-Ray (Right Arrow)")
                            .clicked()
                        {
                            step_adjacent_image(app, 1);
                        }
                        ui.separator();
                    }
                    if !app.fullscreen_viewer {
                        if ui
                            .add_enabled(
                                app.selected_image_id.is_some(),
                                egui::Button::new("Export PNG"),
                            )
                            .clicked()
                        {
                            export_active_rendered(app);
                        }
                    }
                    if app.layout == ViewLayout::Single {
                        let fs_btn = if app.fullscreen_viewer {
                            "Exit Fullscreen (Esc)"
                        } else {
                            "Fullscreen"
                        };
                        if ui.button(fs_btn).clicked() {
                            app.fullscreen_viewer = !app.fullscreen_viewer;
                        }
                    }
                    if !app.fullscreen_viewer
                        && !app.is_live_server_mode()
                        && ui
                            .add_enabled(
                                app.selected_image_id.is_some(),
                                egui::Button::new("Reject"),
                            )
                            .clicked()
                    {
                        app.reject_modal.open = true;
                    }
                    if !app.fullscreen_viewer && app.layout == ViewLayout::Grid {
                        ui.separator();
                        ui.label("Thumb Size:");
                        ui.add(
                            egui::Slider::new(&mut app.thumb_size, 96.0..=280.0).show_value(false),
                        );
                    }
                }
                if !app.fullscreen_viewer {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.colored_label(
                            theme::TEXT_MUTED,
                            egui::RichText::new(&app.status_message).small(),
                        );
                    });
                }
            });
            ui.add_space(4.0);
        });

        // Left Panel: Patient Lookup (with slide-out ear toggle handle)
        if !app.fullscreen_viewer && app.show_patients_panel && !app.patients_panel_collapsed {
            egui::SidePanel::left("patient_browser")
                .default_width(340.0)
                .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.heading("Patients");
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui
                            .small_button("« Hide")
                            .on_hover_text("Slide Patients panel to the side")
                            .clicked()
                        {
                            app.patients_panel_collapsed = true;
                        }
                    });
                });
                    ui.horizontal(|ui| {
                        ui.label("Find By:");
                        let prev_find = app.patient_find_by;
                        egui::ComboBox::from_id_salt("pat_find_by_cb")
                            .selected_text(app.patient_find_by.label())
                            .width(165.0)
                            .show_ui(ui, |ui| {
                                ui.selectable_value(
                                    &mut app.patient_find_by,
                                    PatientFindBy::LastNameFirst,
                                    PatientFindBy::LastNameFirst.label(),
                                );
                                ui.selectable_value(
                                    &mut app.patient_find_by,
                                    PatientFindBy::PatientId,
                                    PatientFindBy::PatientId.label(),
                                );
                            });
                        if app.patient_find_by != prev_find {
                            app.refresh_patients();
                        }
                    });
                    ui.horizontal(|ui| {
                        let resp = ui.add(
                            egui::TextEdit::singleline(&mut app.patient_search)
                                .hint_text("Search last name, first name, or ID...")
                                .desired_width(245.0),
                        );
                        let enter =
                            resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                        if resp.changed() {
                            if app.is_live_server_mode() {
                                app.apply_live_client_filter();
                                if app.live_all_patients.is_empty()
                                    || app.live_all_patients.len() >= 25000
                                {
                                    app.search_debounce_at = Some(std::time::Instant::now());
                                    ctx.request_repaint_after(std::time::Duration::from_millis(170));
                                }
                            } else {
                                app.refresh_patients();
                            }
                        }
                        if ui.button("Search").clicked() || enter {
                            app.refresh_patients();
                        }
                    });
                    ui.separator();

                    // Optional lower-left Quick Import Folder (only if enabled in View menu)
                    if !app.is_live_server_mode() && app.show_import_folder_panel {
                        egui::TopBottomPanel::bottom("quick_import_bottom")
                            .resizable(true)
                            .default_height(155.0)
                            .show_inside(ui, |ui| {
                                ui.horizontal(|ui| {
                                    ui.strong("Quick Import Folder");
                                    ui.with_layout(
                                        egui::Layout::right_to_left(egui::Align::Center),
                                        |ui| {
                                            if ui.small_button("Choose...").clicked() {
                                                if let Some(folder) =
                                                    rfd::FileDialog::new().pick_folder()
                                                {
                                                    app.config.import_folder =
                                                        folder.to_string_lossy().to_string();
                                                    let _ = app.db.save_config(&app.config);
                                                    app.refresh_import_folder();
                                                }
                                            }
                                            if !app.config.import_folder.is_empty()
                                                && ui.small_button("Refresh").clicked()
                                            {
                                                app.refresh_import_folder();
                                            }
                                        },
                                    );
                                });
                                if app.config.import_folder.is_empty() {
                                    ui.small("Choose a folder to import photos with 1 click.");
                                } else {
                                    ui.small(&app.config.import_folder);
                                    egui::ScrollArea::vertical()
                                        .id_salt("import_folder_scroll")
                                        .show(ui, |ui| {
                                            for fpath in app.folder_import_files.clone() {
                                                let fname = fpath
                                                    .file_name()
                                                    .and_then(|n| n.to_str())
                                                    .unwrap_or("file");
                                                ui.horizontal(|ui| {
                                                    if ui.small_button("+").clicked() {
                                                        app.import_files(vec![fpath.clone()]);
                                                    }
                                                    if ui
                                                        .selectable_label(false, fname)
                                                        .double_clicked()
                                                    {
                                                        app.import_files(vec![fpath.clone()]);
                                                    }
                                                });
                                            }
                                        });
                                }
                            });
                    }

                    // Bottom bar under Patient Table: Add / Edit (local) or Refresh (live server)
                    egui::TopBottomPanel::bottom("patient_table_actions").show_inside(ui, |ui| {
                        ui.add_space(4.0);
                        ui.horizontal(|ui| {
                            if !app.is_live_server_mode() {
                                if theme::primary_button(ui, "+ Add Patient").clicked() {
                                    app.open_new_patient_modal();
                                }
                                if let Some(cur_pat) = app
                                    .patients
                                    .iter()
                                    .find(|p| Some(p.id) == app.selected_patient_id)
                                    .cloned()
                                {
                                    if ui.button("Edit").clicked() {
                                        app.open_edit_patient_modal(&cur_pat);
                                    }
                                }
                            } else if ui.button("Refresh List").clicked() {
                                app.live_all_patients.clear();
                                app.refresh_patients();
                            }
                        });
                    });

                    // Full-height 4-column Patient Table
                    if app.sql_loading_patients && app.patients.is_empty() {
                        ui.add_space(12.0);
                        ui.horizontal(|ui| {
                            ui.spinner();
                            ui.label("Loading patients from SQL Server...");
                        });
                    }
                    egui::ScrollArea::vertical()
                        .id_salt("pat_list_scroll")
                        .show(ui, |ui| {
                            let list = app.patients.clone();
                            egui::Grid::new("pat_table_grid")
                                .striped(true)
                                .num_columns(4)
                                .spacing([10.0, 4.0])
                                .show(ui, |ui| {
                                    ui.strong("Patient ID");
                                    ui.strong("Last Name");
                                    ui.strong("First Name");
                                    ui.strong("Birth Date");
                                    ui.end_row();

                                    for p in list {
                                        let selected = Some(p.id) == app.selected_patient_id;
                                        let dob_str = p
                                            .dob
                                            .map(|d| d.format("%m/%d/%Y").to_string())
                                            .unwrap_or_default();
                                        let r1 = ui.selectable_label(selected, &p.patient_id_number);
                                        let r2 = ui.selectable_label(selected, &p.last_name);
                                        let r3 = ui.selectable_label(selected, &p.first_name);
                                        let r4 = ui.selectable_label(selected, dob_str);
                                        if r1.clicked() || r2.clicked() || r3.clicked() || r4.clicked() {
                                            app.select_patient(p.id);
                                        }
                                        if !app.is_live_server_mode()
                                            && (r1.double_clicked()
                                                || r2.double_clicked()
                                                || r3.double_clicked()
                                                || r4.double_clicked())
                                        {
                                            app.open_edit_patient_modal(&p);
                                        }
                                        ui.end_row();
                                    }
                                });
                        });
                });
        }

        // Optional Right Panel: Image Enhancements & Clinical Info (managed via View menu)
        if !app.fullscreen_viewer && app.show_enhancements_panel && app.selected_patient_id.is_some()
        {
            egui::SidePanel::right("image_inspector")
                .default_width(275.0)
                .show(ctx, |ui| {
                    egui::ScrollArea::vertical().show(ui, |ui| {
                        ui.heading("Image Enhancements");
                        if let Some(mut img) = app.active_image().cloned() {
                            let max_v = ((1u32 << img.bits_stored.clamp(8, 16)) - 1) as f32;
                            let mut changed = false;

                            changed |= ui
                                .add(
                                    egui::Slider::new(
                                        &mut img.adjustments.window_center,
                                        0.0..=max_v,
                                    )
                                    .text("Level (WC)"),
                                )
                                .changed();
                            changed |= ui
                                .add(
                                    egui::Slider::new(
                                        &mut img.adjustments.window_width,
                                        2.0..=(max_v * 2.0),
                                    )
                                    .text("Window (WW)"),
                                )
                                .changed();
                            changed |= ui
                                .add(
                                    egui::Slider::new(
                                        &mut img.adjustments.brightness,
                                        -0.5..=0.5,
                                    )
                                    .text("Brightness"),
                                )
                                .changed();
                            changed |= ui
                                .add(
                                    egui::Slider::new(
                                        &mut img.adjustments.contrast,
                                        0.2..=3.0,
                                    )
                                    .text("Contrast"),
                                )
                                .changed();
                            changed |= ui
                                .add(
                                    egui::Slider::new(&mut img.adjustments.gamma, 0.25..=3.0)
                                        .text("Gamma"),
                                )
                                .changed();
                            changed |= ui
                                .add(
                                    egui::Slider::new(&mut img.adjustments.sharpen, 0.0..=2.0)
                                        .text("DDIP Sharpen"),
                                )
                                .changed();

                            ui.horizontal(|ui| {
                                if ui.button("Auto W/L").clicked() {
                                    app.ensure_raw_loaded(img.id);
                                    if let Some(raw) = app.raw_cache.get(&img.id) {
                                        let (wc, ww) = raw.auto_window_level();
                                        img.adjustments.window_center = wc;
                                        img.adjustments.window_width = ww;
                                        changed = true;
                                    }
                                }
                                if ui.button("Reset").clicked() {
                                    img.adjustments = ImageAdjustments {
                                        window_center: max_v * 0.5,
                                        window_width: max_v.max(1.0),
                                        ..Default::default()
                                    };
                                    changed = true;
                                }
                            });

                            if changed {
                                if let Some(target) = app.active_image_mut() {
                                    target.adjustments = img.adjustments;
                                }
                                app.save_active_image_state();
                            }

                            ui.separator();
                            ui.strong("Intensity Histogram");
                            viewer::draw_histogram_widget(app, ui);

                            ui.separator();
                            ui.checkbox(&mut app.show_annotations, "Show Annotations");
                            ui.checkbox(&mut app.show_measurements, "Show Measurements");

                            ui.separator();
                            ui.strong("Clinical Metadata");
                            egui::Grid::new("meta_grid").num_columns(2).show(ui, |ui| {
                                ui.label("Scale:");
                                let scale_txt = match img.pixel_spacing_mm {
                                    Some((sx, _)) if sx > 0.0 => {
                                        format!("{sx:.4} mm/px")
                                    }
                                    _ => format!("{:.4} mm/px (default)", app.config.default_mm_per_px),
                                };
                                ui.label(scale_txt);
                                ui.end_row();
                                ui.label("Template:");
                                ui.label(if img.template_name.is_empty() {
                                    "Unassigned"
                                } else {
                                    &img.template_name
                                });
                                ui.end_row();
                                ui.label("Tooth #:");
                                ui.text_edit_singleline(&mut img.tooth_number);
                                ui.end_row();
                                ui.label("Body Part:");
                                ui.text_edit_singleline(&mut img.body_part);
                                ui.end_row();
                                ui.label("Tech:");
                                ui.text_edit_singleline(&mut img.technician);
                                ui.end_row();
                            });
                            if !app.is_live_server_mode() && ui.button("Save Metadata").clicked() {
                                if let Some(target) = app.active_image_mut() {
                                    target.tooth_number = img.tooth_number;
                                    target.body_part = img.body_part;
                                    target.technician = img.technician;
                                }
                                if let Some(target) = app.active_image().cloned() {
                                    let _ = app.db.upsert_image(&target);
                                    app.status_message = "Saved image metadata".into();
                                }
                            }
                        } else {
                            ui.label("Select an image to adjust W/L, gamma, and metadata.");
                        }
                    });
                });
        }

        // Center Workspace: Selected patient's thumbnails / mount / single radiograph
        egui::CentralPanel::default().show(ctx, |ui| {
            viewer::show_center_viewport(app, ui);
        });

        // Slim edge "ear" handle shown ONLY when the Patients panel is collapsed
        if !app.fullscreen_viewer && app.show_patients_panel && app.patients_panel_collapsed {
            let screen = ctx.screen_rect();
            let ear_y = (screen.center().y - 42.0).max(screen.min.y + 80.0);
            egui::Area::new(egui::Id::new("patients_panel_ear"))
                .order(egui::Order::Foreground)
                .fixed_pos(egui::pos2(screen.min.x, ear_y))
                .show(ctx, |ui| {
                    let (rect, resp) =
                        ui.allocate_exact_size(egui::vec2(18.0, 84.0), egui::Sense::click());
                    let hovered = resp.hovered();
                    let fill = if hovered {
                        theme::ACCENT_FILL
                    } else {
                        theme::BG_WIDGET
                    };
                    let border = if hovered {
                        theme::ACCENT
                    } else {
                        theme::BORDER_STRONG
                    };
                    let painter = ui.painter_at(rect);
                    painter.rect_filled(
                        rect,
                        egui::CornerRadius {
                            nw: 0,
                            sw: 0,
                            ne: 6,
                            se: 6,
                        },
                        fill,
                    );
                    painter.rect_stroke(
                        rect,
                        egui::CornerRadius {
                            nw: 0,
                            sw: 0,
                            ne: 6,
                            se: 6,
                        },
                        egui::Stroke::new(1.0_f32, border),
                        egui::StrokeKind::Inside,
                    );
                    painter.text(
                        rect.center(),
                        egui::Align2::CENTER_CENTER,
                        "›",
                        egui::FontId::proportional(20.0),
                        if hovered {
                            egui::Color32::WHITE
                        } else {
                            theme::TEXT_PRIMARY
                        },
                    );
                    if resp.on_hover_text("Show Patients panel").clicked() {
                        app.patients_panel_collapsed = false;
                    }
                });
        }

        modals::show_modals(app, ctx);
    }
}

fn current_patient_image_ids(app: &TigerApp) -> Vec<uuid::Uuid> {
    if !app.patient_study_groups.is_empty() {
        app.patient_study_groups
            .iter()
            .flat_map(|(_, imgs)| imgs.iter().map(|i| i.id))
            .collect()
    } else {
        app.images.iter().map(|i| i.id).collect()
    }
}

fn step_adjacent_image(app: &mut TigerApp, delta: isize) {
    let ids = current_patient_image_ids(app);
    if ids.is_empty() {
        return;
    }
    let len = ids.len() as isize;
    let cur = app
        .selected_image_id
        .and_then(|id| ids.iter().position(|x| *x == id))
        .unwrap_or(0) as isize;
    let next_idx = (cur + delta).rem_euclid(len) as usize;
    let next_id = ids[next_idx];
    if let Some((st, _)) = app
        .patient_study_groups
        .iter()
        .find(|(_, imgs)| imgs.iter().any(|i| i.id == next_id))
    {
        if app.selected_study_id != Some(st.id) {
            app.selected_study_id = Some(st.id);
            app.refresh_images();
        }
    }
    app.select_image(next_id);
}

fn export_active_rendered(app: &mut TigerApp) {
    let Some(img) = app.active_image().cloned() else {
        return;
    };
    app.ensure_raw_loaded(img.id);
    let Some(raw) = app.raw_cache.get(&img.id) else {
        return;
    };
    if let Some(path) = rfd::FileDialog::new()
        .set_file_name("radiograph_export.png")
        .add_filter("PNG", &["png"])
        .add_filter("JPEG", &["jpg", "jpeg"])
        .add_filter("TIFF", &["tif", "tiff"])
        .save_file()
    {
        match raw.export_rendered_with_pitch(
            &path,
            &img.adjustments,
            &img.overlays,
            img.pixel_spacing_mm,
            app.config.default_mm_per_px,
            img.magnification_factor,
            true,
        ) {
            Ok(_) => app.status_message = format!("Exported {}", path.display()),
            Err(e) => app.status_message = format!("Export failed: {e}"),
        }
    }
}

fn export_active_dicom(app: &mut TigerApp) {
    let (Some(pat), Some(st), Some(img)) = (
        app.patients
            .iter()
            .find(|p| Some(p.id) == app.selected_patient_id)
            .cloned(),
        app.studies
            .iter()
            .find(|s| Some(s.id) == app.selected_study_id)
            .cloned(),
        app.active_image().cloned(),
    ) else {
        return;
    };
    app.ensure_raw_loaded(img.id);
    let Some(raw) = app.raw_cache.get(&img.id) else {
        return;
    };
    if let Some(path) = rfd::FileDialog::new()
        .set_file_name("radiograph.dcm")
        .add_filter("DICOM", &["dcm"])
        .save_file()
    {
        match export_dicom_file(&path, &pat, &st, &img, raw, &app.config.local_ae_title) {
            Ok(_) => app.status_message = format!("Exported DICOM {}", path.display()),
            Err(e) => app.status_message = format!("DICOM export failed: {e}"),
        }
    }
}

fn load_app_icon() -> Option<egui::IconData> {
    let bytes = include_bytes!("../assets/tsi-xview.png");
    let img = image::load_from_memory(bytes).ok()?.to_rgba8();
    let (width, height) = img.dimensions();
    Some(egui::IconData {
        rgba: img.into_raw(),
        width,
        height,
    })
}

fn main() -> eframe::Result<()> {
    tracing_subscriber::fmt::init();
    let app = TigerApp::new(default_data_dir()).expect("failed to initialize TSI-Xview");
    let mut viewport = egui::ViewportBuilder::default()
        .with_inner_size([1440.0, 900.0])
        .with_min_inner_size([960.0, 640.0])
        .with_title("TSI-Xview — Digital Radiography & DICOM Workstation");
    if let Some(icon) = load_app_icon() {
        viewport = viewport.with_icon(std::sync::Arc::new(icon));
    }
    let options = eframe::NativeOptions {
        viewport,
        ..Default::default()
    };
    eframe::run_native(
        "TSI-Xview",
        options,
        Box::new(|cc| {
            theme::apply_theme(&cc.egui_ctx);
            Ok(Box::new(EframeWrapper { app }))
        }),
    )
}
