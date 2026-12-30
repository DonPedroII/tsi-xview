use crate::state::{AcquireSourceTab, TigerApp, ToolMode, ViewLayout};
use crate::theme;
use egui::{
    Align2, Color32, CornerRadius, FontId, Pos2, Rect, Response, RichText, Sense, Stroke, Ui, Vec2,
};
use tv_acquire::sim::{generate_synthetic_radiograph, PhantomKind};
use tv_acquire::twain::{
    open_schick_hardware_info, open_schick_properties, probe_sensors, schick_log_path,
};
use tv_core::measure::{angle_degrees, cobb_angle_degrees, format_distance};
use tv_core::{MountSlot, MountTemplate, OverlayItem};
use uuid::Uuid;

pub fn show_center_viewport(app: &mut TigerApp, ui: &mut Ui) {
    match app.layout {
        ViewLayout::Templates => {
            show_template_builder_viewport(app, ui);
            return;
        }
        ViewLayout::Acquire => {
            show_acquire_viewport(app, ui);
            return;
        }
        _ => {}
    }
    if app.selected_patient_id.is_none() {
        show_empty_patient_state(app, ui);
        return;
    }
    match app.layout {
        ViewLayout::Grid => show_grid_viewport(app, ui),
        ViewLayout::Single => show_single_viewport(app, ui),
        ViewLayout::Mount => show_mount_viewport(app, ui),
        ViewLayout::Acquire | ViewLayout::Templates => {}
    }
}

fn show_empty_patient_state(app: &TigerApp, ui: &mut Ui) {
    let available = ui.available_rect_before_wrap();
    let rect = ui.allocate_rect(available, Sense::hover()).rect;
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 0.0, theme::BG_CANVAS);

    let card_w = 500.0_f32.min(rect.width() - 40.0).max(260.0);
    let card_rect = Rect::from_center_size(rect.center(), Vec2::new(card_w, 160.0));
    painter.rect_filled(card_rect, CornerRadius::same(10), theme::BG_CARD);
    painter.rect_stroke(
        card_rect,
        CornerRadius::same(10),
        Stroke::new(1.0_f32, theme::BORDER_SUBTLE),
        egui::StrokeKind::Inside,
    );

    let subtitle = if app.is_live_server_mode() {
        format!(
            "Connected to {} ({})\nData stays on the server unless exported.\nSelect a patient from the Patients panel on the left.",
            app.config.server.address, app.config.server.database_name
        )
    } else {
        "Select a patient from the Patients panel on the left,\nor open Acquire / Templates from the top bar.".to_string()
    };
    painter.text(
        card_rect.center() - Vec2::new(0.0, 26.0),
        Align2::CENTER_CENTER,
        "No Selected Patient",
        FontId::proportional(20.0),
        theme::TEXT_PRIMARY,
    );
    painter.text(
        card_rect.center() + Vec2::new(0.0, 22.0),
        Align2::CENTER_CENTER,
        subtitle,
        FontId::proportional(13.5),
        theme::TEXT_MUTED,
    );
}

fn show_grid_viewport(app: &mut TigerApp, ui: &mut Ui) {
    let patient_header = app
        .patients
        .iter()
        .find(|p| Some(p.id) == app.selected_patient_id)
        .map(|p| format!("{} [ID: {}]", p.display_name(), p.patient_id_number))
        .unwrap_or_else(|| "No Patient Selected".to_string());

    ui.horizontal(|ui| {
        ui.strong(format!("Images — {}", patient_header));
        if app.is_live_server_mode() {
            ui.small(format!("(Live: {})", app.config.server.address));
        }
    });
    ui.separator();

    let groups = app.patient_template_groups.clone();
    if groups.is_empty() || groups.iter().all(|g| g.images.is_empty()) {
        if app.sql_loading_images {
            ui.centered_and_justified(|ui| {
                ui.vertical_centered(|ui| {
                    ui.add_space(60.0);
                    ui.spinner();
                    ui.add_space(8.0);
                    ui.heading("Loading radiographs from server...");
                    if !app.status_message.is_empty() {
                        ui.add_space(6.0);
                        ui.small(&app.status_message);
                    }
                });
            });
            return;
        }
        ui.centered_and_justified(|ui| {
            ui.vertical_centered(|ui| {
                ui.add_space(60.0);
                ui.heading("No radiographs or photos found for this patient.");
                if !app.status_message.is_empty() && app.status_message != "Ready" {
                    ui.add_space(8.0);
                    ui.small(&app.status_message);
                }
                if app.is_live_server_mode() {
                    ui.add_space(10.0);
                    if let Some(pid) = app.selected_patient_id {
                        if ui.button("Retry Server Lookup").clicked() {
                            app.select_patient(pid);
                        }
                    }
                }
            });
        });
        return;
    }

    let thumb_w = app.thumb_size;
    let thumb_h = (thumb_w * 0.78).round();

    let has_decode_failure = groups
        .iter()
        .flat_map(|g| g.images.iter())
        .any(|im| app.failed_raw_loads.contains(&im.id));
    if !app.last_sql_debug.is_empty() && (has_decode_failure || !app.failed_raw_loads.is_empty()) {
        ui.horizontal(|ui| {
            ui.colored_label(
                Color32::from_rgb(255, 200, 110),
                "Some image files could not be opened from the server share.",
            );
            if ui.small_button("Copy Server Diagnostic").clicked() {
                ui.ctx().copy_text(app.last_sql_debug.clone());
                app.status_message = "Copied server diagnostic to clipboard".to_string();
            }
        });
        egui::CollapsingHeader::new("Server File Lookup Details")
            .id_salt("sql_file_lookup_details")
            .default_open(false)
            .show(ui, |ui| {
                ui.small(&app.last_sql_debug);
            });
        ui.separator();
    }

    egui::ScrollArea::vertical()
        .id_salt("grid_studies_scroll")
        .show(ui, |ui| {
            for grp in &groups {
                if grp.images.is_empty() {
                    continue;
                }
                let header = format!(
                    "{}  —  {} ({})",
                    grp.study_date.format("%m/%d/%Y"),
                    grp.template_name,
                    grp.images.len()
                );
                egui::CollapsingHeader::new(egui::RichText::new(header).strong())
                    .id_salt(("study_group", grp.study_id))
                    .default_open(true)
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            if ui.small_button("Open in Template").clicked() {
                                app.select_study(grp.study_id);
                                app.layout = ViewLayout::Mount;
                            }
                        });
                        let avail_w = ui.available_width().max(thumb_w);
                        let cols = ((avail_w / (thumb_w + 10.0)).floor() as usize).max(1);
                        egui::Grid::new(("img_grid", grp.study_id))
                            .spacing([8.0, 8.0])
                            .show(ui, |ui| {
                                for (i, im) in grp.images.iter().enumerate() {
                                    let card_size = Vec2::new(thumb_w, thumb_h + 20.0);
                                    let (card_rect, resp) =
                                        ui.allocate_exact_size(card_size, Sense::click());
                                    let painter = ui.painter_at(card_rect);
                                    let is_sel = Some(im.id) == app.selected_image_id;
                                    let border = if is_sel {
                                        Color32::from_rgb(80, 190, 255)
                                    } else {
                                        Color32::from_gray(75)
                                    };
                                    painter.rect_filled(
                                        card_rect,
                                        3.0,
                                        Color32::from_rgb(16, 20, 27),
                                    );
                                    painter.rect_stroke(
                                        card_rect,
                                        3.0,
                                        Stroke::new(if is_sel { 2.0_f32 } else { 1.0_f32 }, border),
                                        egui::StrokeKind::Inside,
                                    );

                                    if let Some(tex) = app.get_or_render_texture_throttled(ui.ctx(), im.id, true) {
                                        let inner = Rect::from_min_max(
                                            card_rect.min + Vec2::new(4.0, 20.0),
                                            card_rect.max - Vec2::new(4.0, 18.0),
                                        );
                                        let ts = tex.size_vec2();
                                        let scale =
                                            (inner.width() / ts.x).min(inner.height() / ts.y);
                                        let img_rect =
                                            Rect::from_center_size(inner.center(), ts * scale);
                                        painter.image(
                                            tex.id(),
                                            img_rect,
                                            Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                                            Color32::WHITE,
                                        );
                                    } else {
                                        painter.text(
                                            card_rect.center(),
                                            Align2::CENTER_CENTER,
                                            &im.original_filename,
                                            FontId::proportional(11.0),
                                            Color32::from_gray(145),
                                        );
                                    }

                                    let top_lbl = if !im.tooth_number.is_empty() {
                                        format!("T#: {}", im.tooth_number)
                                    } else if !im.body_part.is_empty() {
                                        im.body_part.clone()
                                    } else {
                                        im.original_filename.clone()
                                    };
                                    painter.text(
                                        card_rect.min + Vec2::new(6.0, 3.0),
                                        Align2::LEFT_TOP,
                                        top_lbl,
                                        FontId::proportional(11.0),
                                        Color32::from_rgb(170, 220, 255),
                                    );

                                    let time_lbl = if im.rejected {
                                        format!("REJECTED ({})", im.created_at.format("%I:%M %p"))
                                    } else {
                                        im.created_at.format("%I:%M %p").to_string()
                                    };
                                    painter.text(
                                        Pos2::new(card_rect.center().x, card_rect.max.y - 3.0),
                                        Align2::CENTER_BOTTOM,
                                        time_lbl,
                                        FontId::proportional(11.0),
                                        if im.rejected {
                                            Color32::from_rgb(255, 110, 110)
                                        } else {
                                            Color32::from_gray(205)
                                        },
                                    );

                                    if resp.clicked() {
                                        if app.selected_study_id != Some(grp.study_id) {
                                            app.select_study(grp.study_id);
                                        }
                                        app.select_image(im.id);
                                    }
                                    if resp.double_clicked() {
                                        if app.selected_study_id != Some(grp.study_id) {
                                            app.select_study(grp.study_id);
                                        }
                                        app.select_image(im.id);
                                        app.layout = ViewLayout::Single;
                                    }

                                    if (i + 1) % cols == 0 {
                                        ui.end_row();
                                    }
                                }
                            });
                    });
            }
        });
}

fn show_single_viewport(app: &mut TigerApp, ui: &mut Ui) {
    let available = ui.available_rect_before_wrap();
    let response = ui.allocate_rect(available, Sense::click_and_drag());
    let rect = response.rect;

    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 0.0, Color32::from_rgb(10, 12, 16));

    let Some(img_id) = app.selected_image_id else {
        painter.text(
            rect.center(),
            Align2::CENTER_CENTER,
            "No radiograph selected\nAcquire, Import (.dcm/.png/.tif), or select an image from the study",
            FontId::proportional(16.0),
            Color32::from_gray(140),
        );
        return;
    };

    let Some(tex) = app.get_or_render_texture(ui.ctx(), img_id) else {
        let msg = if app.failed_raw_loads.contains(&img_id) {
            let fpath = app
                .find_image_meta(img_id)
                .map(|m| m.file_path.as_str())
                .unwrap_or("(unknown path)");
            format!("Image file not readable on server share:\n{fpath}")
        } else {
            "Loading radiograph...".to_string()
        };
        painter.text(
            rect.center(),
            Align2::CENTER_CENTER,
            msg,
            FontId::proportional(15.0),
            Color32::from_gray(160),
        );
        return;
    };

    let tex_size = tex.size_vec2();
    if app.fit_to_view && tex_size.x > 0.0 && tex_size.y > 0.0 {
        let zx = (rect.width() - 24.0) / tex_size.x;
        let zy = (rect.height() - 24.0) / tex_size.y;
        app.zoom = zx.min(zy).clamp(0.05, 16.0);
        app.pan = [0.0, 0.0];
    }

    // Handle scroll zoom
    if response.hovered() {
        let scroll = ui.input(|i| i.smooth_scroll_delta.y);
        if scroll.abs() > 0.1 {
            app.fit_to_view = false;
            let factor = (1.0 + scroll * 0.0025).clamp(0.5, 2.0);
            app.zoom = (app.zoom * factor).clamp(0.05, 16.0);
        }
    }

    let img_draw_size = tex_size * app.zoom;
    let img_center = rect.center() + Vec2::new(app.pan[0], app.pan[1]);
    let img_rect = Rect::from_center_size(img_center, img_draw_size);

    painter.image(
        tex.id(),
        img_rect,
        Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
        Color32::WHITE,
    );

    // Coordinate conversions: screen <-> image pixels
    let zoom = app.zoom;
    let to_img = |pos: Pos2| -> [f32; 2] {
        [
            (pos.x - img_rect.min.x) / zoom,
            (pos.y - img_rect.min.y) / zoom,
        ]
    };
    let to_screen = |pt: [f32; 2]| -> Pos2 {
        Pos2::new(
            img_rect.min.x + pt[0] * zoom,
            img_rect.min.y + pt[1] * zoom,
        )
    };

    handle_viewport_interaction(app, ui, &response, to_img);

    // Draw persisted overlays
    let default_mm_per_px = app.config.default_mm_per_px;
    if let Some(meta) = app.active_image().cloned() {
        draw_overlays(
            &painter,
            &meta.overlays,
            meta.pixel_spacing_mm,
            default_mm_per_px,
            meta.magnification_factor,
            app.show_annotations,
            app.show_measurements,
            to_screen,
        );

        // Draw in-progress draft overlay
        draw_draft_overlay(
            app,
            &painter,
            meta.pixel_spacing_mm,
            default_mm_per_px,
            meta.magnification_factor,
            to_screen,
        );

        // Clinical HUD corner overlays
        draw_clinical_hud(app, &painter, rect, &meta);
    }
}

fn handle_viewport_interaction(
    app: &mut TigerApp,
    ui: &Ui,
    response: &Response,
    to_img: impl Fn(Pos2) -> [f32; 2],
) {
    // Middle mouse drag OR PanZoom primary drag => pan
    let pan_active = response.dragged_by(egui::PointerButton::Middle)
        || (app.tool == ToolMode::PanZoom && response.dragged_by(egui::PointerButton::Primary));
    if pan_active {
        app.fit_to_view = false;
        let delta = response.drag_delta();
        app.pan[0] += delta.x;
        app.pan[1] += delta.y;
        return;
    }

    // Right mouse drag OR WindowLevel primary drag => live W/L adjustment
    let wl_active = response.dragged_by(egui::PointerButton::Secondary)
        || (app.tool == ToolMode::WindowLevel && response.dragged_by(egui::PointerButton::Primary));
    if wl_active {
        let delta = response.drag_delta();
        if let Some(img) = app.active_image_mut() {
            let max_v = ((1u32 << img.bits_stored.clamp(8, 16)) - 1) as f32;
            let step = (max_v / 400.0).max(1.0);
            img.adjustments.window_width =
                (img.adjustments.window_width + delta.x * step).clamp(2.0, max_v * 2.0);
            img.adjustments.window_center =
                (img.adjustments.window_center - delta.y * step).clamp(0.0, max_v);
        }
        return;
    }
    if response.drag_stopped_by(egui::PointerButton::Secondary)
        || (app.tool == ToolMode::WindowLevel && response.drag_stopped_by(egui::PointerButton::Primary))
    {
        app.save_active_image_state();
        return;
    }

    // Drag-based tools: Ruler, Calibrate, MaskRect
    if matches!(app.tool, ToolMode::Ruler | ToolMode::Calibrate | ToolMode::MaskRect) {
        if response.drag_started_by(egui::PointerButton::Primary) {
            if let Some(pos) = response.interact_pointer_pos() {
                let p = to_img(pos);
                app.drag_start_img = Some(p);
                app.drag_cur_img = Some(p);
            }
        } else if response.dragged_by(egui::PointerButton::Primary) {
            if let Some(pos) = ui.input(|i| i.pointer.interact_pos()) {
                app.drag_cur_img = Some(to_img(pos));
            }
        } else if response.drag_stopped_by(egui::PointerButton::Primary) {
            if let (Some(p1), Some(p2)) = (app.drag_start_img.take(), app.drag_cur_img.take()) {
                let dx = p2[0] - p1[0];
                let dy = p2[1] - p1[1];
                if (dx * dx + dy * dy).sqrt() > 3.0 {
                    match app.tool {
                        ToolMode::Ruler => {
                            if let Some(img) = app.active_image_mut() {
                                img.overlays.push(OverlayItem::Ruler {
                                    id: Uuid::new_v4(),
                                    p1,
                                    p2,
                                    color: [80, 220, 255, 255],
                                });
                            }
                            app.save_active_image_state();
                        }
                        ToolMode::MaskRect => {
                            if let Some(img) = app.active_image_mut() {
                                img.overlays.push(OverlayItem::MaskRect {
                                    id: Uuid::new_v4(),
                                    min: [p1[0].min(p2[0]), p1[1].min(p2[1])],
                                    max: [p1[0].max(p2[0]), p1[1].max(p2[1])],
                                });
                            }
                            app.save_active_image_state();
                        }
                        ToolMode::Calibrate => {
                            app.calibration_modal.p1 = p1;
                            app.calibration_modal.p2 = p2;
                            app.calibration_modal.open = true;
                        }
                        _ => {}
                    }
                }
            }
        }
        return;
    }

    // Click-based tools: Angle (3 clicks), CobbAngle (4 clicks), TextNote, StampLeft, StampRight
    if response.clicked_by(egui::PointerButton::Primary) {
        if let Some(pos) = response.interact_pointer_pos() {
            let pt = to_img(pos);
            match app.tool {
                ToolMode::Angle => {
                    app.draft_points.push(pt);
                    if app.draft_points.len() == 3 {
                        let pts = std::mem::take(&mut app.draft_points);
                        if let Some(img) = app.active_image_mut() {
                            img.overlays.push(OverlayItem::Angle {
                                id: Uuid::new_v4(),
                                p1: pts[0],
                                vertex: pts[1],
                                p2: pts[2],
                                color: [255, 215, 64, 255],
                            });
                        }
                        app.save_active_image_state();
                    }
                }
                ToolMode::CobbAngle => {
                    app.draft_points.push(pt);
                    if app.draft_points.len() == 4 {
                        let pts = std::mem::take(&mut app.draft_points);
                        if let Some(img) = app.active_image_mut() {
                            img.overlays.push(OverlayItem::CobbAngle {
                                id: Uuid::new_v4(),
                                line1_a: pts[0],
                                line1_b: pts[1],
                                line2_a: pts[2],
                                line2_b: pts[3],
                                color: [130, 255, 130, 255],
                            });
                        }
                        app.save_active_image_state();
                    }
                }
                ToolMode::TextNote => {
                    app.text_modal.pos = pt;
                    app.text_modal.text.clear();
                    app.text_modal.open = true;
                }
                ToolMode::StampLeft | ToolMode::StampRight => {
                    let label = if app.tool == ToolMode::StampLeft { "L" } else { "R" };
                    if let Some(img) = app.active_image_mut() {
                        img.overlays.push(OverlayItem::LateralityStamp {
                            id: Uuid::new_v4(),
                            pos: pt,
                            label: label.to_string(),
                            color: [255, 230, 80, 255],
                        });
                    }
                    app.save_active_image_state();
                }
                _ => {}
            }
        }
    }
}

fn draw_overlays(
    painter: &egui::Painter,
    overlays: &[OverlayItem],
    pixel_spacing_mm: Option<(f64, f64)>,
    default_mm_per_px: f64,
    magnification_factor: Option<f64>,
    show_annotations: bool,
    show_measurements: bool,
    to_screen: impl Fn([f32; 2]) -> Pos2,
) {
    for item in overlays {
        match item {
            OverlayItem::Ruler { p1, p2, color, .. } if show_measurements => {
                let s1 = to_screen(*p1);
                let s2 = to_screen(*p2);
                let c = Color32::from_rgba_unmultiplied(color[0], color[1], color[2], color[3]);
                painter.line_segment([s1, s2], Stroke::new(4.0_f32, Color32::from_black_alpha(190)));
                painter.line_segment([s1, s2], Stroke::new(2.2_f32, c));
                painter.circle_filled(s1, 4.5, Color32::from_black_alpha(200));
                painter.circle_filled(s2, 4.5, Color32::from_black_alpha(200));
                painter.circle_filled(s1, 3.2, c);
                painter.circle_filled(s2, 3.2, c);
                let label = format_distance(
                    *p1,
                    *p2,
                    pixel_spacing_mm,
                    default_mm_per_px,
                    magnification_factor,
                );
                let mid = Pos2::new((s1.x + s2.x) * 0.5, (s1.y + s2.y) * 0.5 - 12.0);
                let galley = painter.layout_no_wrap(label, FontId::proportional(13.0), c);
                let text_rect = Align2::CENTER_BOTTOM.anchor_size(mid, galley.size());
                let bg_rect = text_rect.expand2(Vec2::new(6.0, 3.0));
                painter.rect_filled(bg_rect, CornerRadius::same(4), Color32::from_black_alpha(210));
                painter.galley(text_rect.min, galley, c);
            }
            OverlayItem::Angle { p1, vertex, p2, color, .. } if show_measurements => {
                let s1 = to_screen(*p1);
                let sv = to_screen(*vertex);
                let s2 = to_screen(*p2);
                let c = Color32::from_rgba_unmultiplied(color[0], color[1], color[2], color[3]);
                painter.line_segment([sv, s1], Stroke::new(2.0_f32, c));
                painter.line_segment([sv, s2], Stroke::new(2.0_f32, c));
                let deg = angle_degrees(*p1, *vertex, *p2);
                painter.text(
                    sv + Vec2::new(10.0, -10.0),
                    Align2::LEFT_BOTTOM,
                    format!("{:.1}°", deg),
                    FontId::proportional(13.0),
                    c,
                );
            }
            OverlayItem::CobbAngle {
                line1_a,
                line1_b,
                line2_a,
                line2_b,
                color,
                ..
            } if show_measurements => {
                let a1 = to_screen(*line1_a);
                let a2 = to_screen(*line1_b);
                let b1 = to_screen(*line2_a);
                let b2 = to_screen(*line2_b);
                let c = Color32::from_rgba_unmultiplied(color[0], color[1], color[2], color[3]);
                painter.line_segment([a1, a2], Stroke::new(2.0_f32, c));
                painter.line_segment([b1, b2], Stroke::new(2.0_f32, c));
                let deg = cobb_angle_degrees(*line1_a, *line1_b, *line2_a, *line2_b);
                let mid = Pos2::new((a2.x + b2.x) * 0.5, (a2.y + b2.y) * 0.5);
                painter.text(
                    mid,
                    Align2::LEFT_CENTER,
                    format!("Cobb {:.1}°", deg),
                    FontId::proportional(13.0),
                    c,
                );
            }
            OverlayItem::TextNote { pos, text, color, .. } if show_annotations => {
                let sp = to_screen(*pos);
                let c = Color32::from_rgba_unmultiplied(color[0], color[1], color[2], color[3]);
                painter.text(sp, Align2::LEFT_TOP, text, FontId::proportional(14.0), c);
            }
            OverlayItem::LateralityStamp { pos, label, color, .. } if show_annotations => {
                let sp = to_screen(*pos);
                let c = Color32::from_rgba_unmultiplied(color[0], color[1], color[2], color[3]);
                let box_rect = Rect::from_center_size(sp, Vec2::splat(28.0));
                painter.rect_filled(box_rect, 4.0, Color32::from_black_alpha(180));
                painter.rect_stroke(box_rect, 4.0, Stroke::new(1.5_f32, c), egui::StrokeKind::Outside);
                painter.text(sp, Align2::CENTER_CENTER, label, FontId::proportional(18.0), c);
            }
            OverlayItem::MaskRect { min, max, .. } if show_annotations => {
                let r = Rect::from_min_max(to_screen(*min), to_screen(*max));
                painter.rect_filled(r, 0.0, Color32::BLACK);
                painter.rect_stroke(r, 0.0, Stroke::new(1.0_f32, Color32::DARK_GRAY), egui::StrokeKind::Inside);
            }
            _ => {}
        }
    }
}

fn draw_draft_overlay(
    app: &TigerApp,
    painter: &egui::Painter,
    pixel_spacing_mm: Option<(f64, f64)>,
    default_mm_per_px: f64,
    magnification_factor: Option<f64>,
    to_screen: impl Fn([f32; 2]) -> Pos2,
) {
    if let (Some(p1), Some(p2)) = (app.drag_start_img, app.drag_cur_img) {
        let s1 = to_screen(p1);
        let s2 = to_screen(p2);
        match app.tool {
            ToolMode::Ruler | ToolMode::Calibrate => {
                let c = Color32::from_rgb(120, 240, 255);
                painter.line_segment([s1, s2], Stroke::new(1.5_f32, c));
                let txt = format_distance(
                    p1,
                    p2,
                    pixel_spacing_mm,
                    default_mm_per_px,
                    magnification_factor,
                );
                painter.text(s2 + Vec2::new(8.0, -8.0), Align2::LEFT_BOTTOM, txt, FontId::proportional(13.0), c);
            }
            ToolMode::MaskRect => {
                let r = Rect::from_min_max(
                    Pos2::new(s1.x.min(s2.x), s1.y.min(s2.y)),
                    Pos2::new(s1.x.max(s2.x), s1.y.max(s2.y)),
                );
                painter.rect_stroke(r, 0.0, Stroke::new(1.5_f32, Color32::YELLOW), egui::StrokeKind::Inside);
            }
            _ => {}
        }
    }

    if !app.draft_points.is_empty() {
        let c = Color32::YELLOW;
        for pt in &app.draft_points {
            painter.circle_filled(to_screen(*pt), 4.0, c);
        }
        for pair in app.draft_points.windows(2) {
            painter.line_segment([to_screen(pair[0]), to_screen(pair[1])], Stroke::new(1.5_f32, c));
        }
    }
}

fn draw_clinical_hud(
    app: &TigerApp,
    painter: &egui::Painter,
    rect: Rect,
    meta: &tv_core::XrayImage,
) {
    let patient_line = app
        .patients
        .iter()
        .find(|p| Some(p.id) == app.selected_patient_id)
        .map(|p| format!("{}  [ID: {}]", p.display_name(), p.patient_id_number))
        .unwrap_or_default();

    let study_line = app
        .studies
        .iter()
        .find(|s| Some(s.id) == app.selected_study_id)
        .map(|s| format!("{} | {} | {}", s.modality, s.study_description, s.study_date.format("%Y-%m-%d")))
        .unwrap_or_default();

    let top_left = format!("{}\n{}", patient_line, study_line);
    painter.text(
        rect.min + Vec2::new(12.0, 10.0),
        Align2::LEFT_TOP,
        top_left,
        FontId::monospace(12.0),
        Color32::from_rgba_unmultiplied(210, 230, 245, 220),
    );

    let cal = match meta.pixel_spacing_mm {
        Some((sx, _)) => format!("Cal: {:.3} mm/px", sx),
        None => format!("Est: {:.3} mm/px (Default)", app.config.default_mm_per_px),
    };
    let bottom_left = format!(
        "W/L: {:.0} / {:.0}  |  Gamma: {:.2}  |  Zoom: {:.0}%  |  {}",
        meta.adjustments.window_width,
        meta.adjustments.window_center,
        meta.adjustments.gamma,
        app.zoom * 100.0,
        cal
    );
    painter.text(
        Pos2::new(rect.min.x + 12.0, rect.max.y - 10.0),
        Align2::LEFT_BOTTOM,
        bottom_left,
        FontId::monospace(12.0),
        Color32::from_rgba_unmultiplied(210, 230, 245, 220),
    );

    if meta.rejected {
        painter.text(
            Pos2::new(rect.max.x - 14.0, rect.min.y + 12.0),
            Align2::RIGHT_TOP,
            format!("REJECTED: {}", meta.reject_reason),
            FontId::proportional(14.0),
            Color32::from_rgb(255, 95, 95),
        );
    }
}

fn show_mount_viewport(app: &mut TigerApp, ui: &mut Ui) {
    let patient_header = app
        .patients
        .iter()
        .find(|p| Some(p.id) == app.selected_patient_id)
        .map(|p| format!("{} [ID: {}]", p.display_name(), p.patient_id_number))
        .unwrap_or_else(|| "No Patient Selected".to_string());
    let study_header = app
        .studies
        .iter()
        .find(|s| Some(s.id) == app.selected_study_id)
        .map(|s| format!("{} ({})", s.study_description, s.study_date.format("%Y-%m-%d")))
        .unwrap_or_else(|| "No Exams".to_string());

    ui.horizontal(|ui| {
        ui.strong(format!("Last X-Rays: {} — {}", patient_header, study_header));
        ui.separator();
        ui.small("Click slot to select | Drag slot onto another to arrange/swap | Double-click to open");
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui.button("Clear Slot").clicked() {
                let idx = app.active_mount_slot;
                app.clear_mount_slot(idx);
            }
            if ui.button("Auto-Fill").clicked() {
                let imgs: Vec<Uuid> = app.images.iter().map(|i| i.id).collect();
                if let Some(m) = app.mount_templates.get_mut(app.active_mount_idx) {
                    for (idx, slot) in m.slots.iter_mut().enumerate() {
                        slot.assigned_image_id = imgs.get(idx).copied();
                    }
                }
                app.save_current_study_mount();
            }
            if ui.button("Open Single View").clicked() {
                if let Some(img_id) = app
                    .mount_templates
                    .get(app.active_mount_idx)
                    .and_then(|m| m.slots.get(app.active_mount_slot))
                    .and_then(|s| s.assigned_image_id)
                {
                    app.select_image(img_id);
                    app.layout = ViewLayout::Single;
                }
            }
        });
    });

    let available = ui.available_rect_before_wrap();
    let rect = ui.allocate_rect(available, Sense::hover()).rect;
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 0.0, Color32::from_rgb(14, 17, 22));

    let Some(mount) = app.mount_templates.get(app.active_mount_idx).cloned() else {
        return;
    };

    if app.images.is_empty() {
        painter.text(
            rect.center(),
            Align2::CENTER_CENTER,
            "No radiographs in this exam yet\nClick 'Acquire / Import' or drop dental X-ray / photo files here",
            FontId::proportional(15.0),
            Color32::from_gray(145),
        );
    }

    let pointer_pos = ui.input(|i| i.pointer.interact_pos());
    let mut hovered_slot: Option<usize> = None;

    for slot in &mount.slots {
        let slot_rect = Rect::from_min_size(
            Pos2::new(
                rect.min.x + slot.rect[0] * rect.width(),
                rect.min.y + slot.rect[1] * rect.height(),
            ),
            Vec2::new(slot.rect[2] * rect.width(), slot.rect[3] * rect.height()),
        );
        if pointer_pos.is_some_and(|p| slot_rect.contains(p)) {
            hovered_slot = Some(slot.index);
        }

        let is_active = slot.index == app.active_mount_slot;
        let is_drag_target = app.dragging_mount_slot.is_some()
            && app.dragging_mount_slot != Some(slot.index)
            && hovered_slot == Some(slot.index);

        let border = if is_drag_target {
            Color32::from_rgb(100, 255, 160)
        } else if is_active {
            Color32::from_rgb(70, 180, 255)
        } else {
            Color32::from_gray(75)
        };
        painter.rect_filled(slot_rect, 4.0, Color32::from_rgb(20, 24, 31));
        painter.rect_stroke(
            slot_rect,
            4.0,
            Stroke::new(if is_active || is_drag_target { 2.0_f32 } else { 1.0_f32 }, border),
            egui::StrokeKind::Inside,
        );

        let resp = ui.interact(
            slot_rect,
            ui.id().with(("mount_slot", slot.index)),
            Sense::click_and_drag(),
        );
        if resp.clicked() {
            app.active_mount_slot = slot.index;
            if let Some(img_id) = slot.assigned_image_id {
                app.select_image(img_id);
            }
        }
        if resp.double_clicked() {
            if let Some(img_id) = slot.assigned_image_id {
                app.select_image(img_id);
                app.layout = ViewLayout::Single;
            }
        }
        if resp.drag_started_by(egui::PointerButton::Primary) {
            app.dragging_mount_slot = Some(slot.index);
            app.active_mount_slot = slot.index;
        }

        if let Some(img_id) = slot.assigned_image_id {
            if let Some(tex) = app.get_or_render_texture_throttled(ui.ctx(), img_id, true) {
                let inner = slot_rect.shrink(6.0);
                let ts = tex.size_vec2();
                let scale = (inner.width() / ts.x).min(inner.height() / ts.y);
                let img_rect = Rect::from_center_size(inner.center(), ts * scale);
                painter.image(
                    tex.id(),
                    img_rect,
                    Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                    Color32::WHITE,
                );
            }
        } else {
            let hint = if slot.tooth_number.is_empty() {
                format!("[{}] {}", slot.index + 1, slot.label)
            } else {
                format!("[{}] {}\n#{}", slot.index + 1, slot.label, slot.tooth_number)
            };
            painter.text(
                slot_rect.center(),
                Align2::CENTER_CENTER,
                hint,
                FontId::proportional(12.0),
                Color32::from_gray(130),
            );
        }

        let header_lbl = if slot.tooth_number.is_empty() {
            slot.label.clone()
        } else {
            format!("{} (#{})", slot.label, slot.tooth_number)
        };
        let label_pos = slot_rect.min + Vec2::new(6.0, 4.0);
        let badge_w = (header_lbl.len() as f32 * 6.5 + 10.0).min((slot_rect.width() - 8.0).max(20.0));
        painter.rect_filled(
            Rect::from_min_size(slot_rect.min + Vec2::new(3.0, 3.0), Vec2::new(badge_w, 16.0)),
            3.0,
            Color32::from_black_alpha(175),
        );
        painter.text(
            label_pos,
            Align2::LEFT_TOP,
            header_lbl,
            FontId::proportional(11.0),
            Color32::from_gray(225),
        );
    }

    if let Some(from_idx) = app.dragging_mount_slot {
        if let Some(pos) = pointer_pos {
            painter.text(
                pos + Vec2::new(12.0, 12.0),
                Align2::LEFT_TOP,
                format!("Moving slot #{}", from_idx + 1),
                FontId::proportional(12.0),
                Color32::from_rgb(120, 230, 255),
            );
        }
        if ui.input(|i| i.pointer.primary_released()) {
            app.dragging_mount_slot = None;
            if let Some(to_idx) = hovered_slot {
                if to_idx != from_idx {
                    app.swap_mount_slots(from_idx, to_idx);
                    app.status_message = format!("Swapped slot #{} and slot #{}", from_idx + 1, to_idx + 1);
                }
            }
        }
    }
}

pub fn draw_histogram_widget(app: &TigerApp, ui: &mut Ui) {
    let Some(img_id) = app.selected_image_id else {
        return;
    };
    let Some((cached_id, bins, min_v, max_v)) = &app.histogram_cache else {
        return;
    };
    if *cached_id != img_id {
        return;
    }

    let desired = Vec2::new(ui.available_width(), 72.0);
    let (rect, _) = ui.allocate_exact_size(desired, Sense::hover());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 3.0, Color32::from_rgb(18, 21, 26));

    let peak = (*bins.iter().max().unwrap_or(&1)).max(1) as f32;
    let bar_w = rect.width() / 256.0;
    for (i, &count) in bins.iter().enumerate() {
        let h = (count as f32 / peak).sqrt() * (rect.height() - 6.0);
        let x0 = rect.min.x + i as f32 * bar_w;
        let bar = Rect::from_min_max(
            Pos2::new(x0, rect.max.y - h - 2.0),
            Pos2::new(x0 + bar_w.max(1.0), rect.max.y - 2.0),
        );
        painter.rect_filled(bar, 0.0, Color32::from_rgb(90, 175, 240));
    }
    ui.label(format!("Sample Range: {} .. {}", min_v, max_v));
}

fn show_acquire_viewport(app: &mut TigerApp, ui: &mut Ui) {
    let live_readonly = app.is_live_server_readonly();
    let has_patient = app.selected_patient_id.is_some();

    if !app.acquire_modal.sensor_auto_probed && !app.acquire_modal.sensor_probing {
        app.start_sensor_probe();
    }

    if !app.acquire_modal.session_started {
        show_acquire_new_take_picker(app, ui, live_readonly, has_patient);
        return;
    }

    let sensor_connected = app
        .acquire_modal
        .sensor_probe
        .as_ref()
        .is_some_and(|p| p.schick_installed && p.schick_driver_loaded);
    let armed = app.acquire_modal.schick_acquiring;
    let source_is_sensor = app.acquire_modal.source_tab == AcquireSourceTab::Schick33;
    let ready_to_take = has_patient && !live_readonly && (!source_is_sensor || sensor_connected);

    let (slot_idx, slot_count, slot_label, tpl_name) = app
        .mount_templates
        .get(app.active_mount_idx)
        .map(|m| {
            let count = m.slots.len().max(1);
            let idx = app.active_mount_slot.min(count - 1);
            let lbl = m
                .slots
                .get(idx)
                .map(|s| s.label.clone())
                .unwrap_or_else(|| "Slot".into());
            (idx, count, lbl, m.name.clone())
        })
        .unwrap_or((0, 1, "Single PA".into(), "Single PA".into()));

    let pat_display = app
        .patients
        .iter()
        .find(|p| Some(p.id) == app.selected_patient_id)
        .map(|p| format!("{} (ID: {})", p.display_name(), p.patient_id_number));

    egui::ScrollArea::vertical()
        .id_salt("acquire_tab_scroll")
        .show(ui, |ui| {
            let avail_w = ui.available_width().max(640.0);
            ui.set_max_width(avail_w);
            ui.add_space(4.0);

            // Clean top header
            ui.horizontal(|ui| {
                ui.heading("Take New X-Ray");
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if let Some(ref pd) = pat_display {
                        ui.colored_label(theme::ACCENT, RichText::new(pd).strong());
                    } else {
                        ui.colored_label(theme::WARNING, RichText::new("No patient selected").strong());
                    }
                });
            });
            ui.add_space(6.0);

            // BIG Traffic-Light Readiness Card ("Only taking images if it's OK to take")
            let (banner_bg, banner_border, badge_color, headline, detail) = if armed {
                (
                    Color32::from_rgb(16, 52, 34),
                    theme::SUCCESS,
                    theme::SUCCESS,
                    "READY — FIRE X-RAY NOW".to_string(),
                    if app.acquire_modal.schick_live_detail.is_empty() {
                        format!("Next image goes into Slot #{}/{} ({})", slot_idx + 1, slot_count, slot_label)
                    } else {
                        format!(
                            "{}  •  Slot #{}/{} ({})",
                            app.acquire_modal.schick_live_detail,
                            slot_idx + 1,
                            slot_count,
                            slot_label
                        )
                    },
                )
            } else if !has_patient {
                (
                    Color32::from_rgb(56, 36, 20),
                    theme::WARNING,
                    theme::WARNING,
                    "NOT READY — Select a Patient First".to_string(),
                    "Choose a patient from the Patients list on the left before taking X-rays.".to_string(),
                )
            } else if live_readonly {
                (
                    Color32::from_rgb(56, 36, 20),
                    theme::WARNING,
                    theme::WARNING,
                    "NOT READY — Saving Is Turned Off".to_string(),
                    "Turn on saving in Settings before taking X-rays on the live server.".to_string(),
                )
            } else if source_is_sensor && app.acquire_modal.sensor_probing {
                (
                    theme::BG_CARD,
                    theme::BORDER_STRONG,
                    theme::ACCENT,
                    "Checking X-Ray Sensor...".to_string(),
                    "One moment while we confirm the Schick 33 sensor is connected.".to_string(),
                )
            } else if source_is_sensor && !sensor_connected {
                (
                    Color32::from_rgb(56, 36, 20),
                    theme::WARNING,
                    theme::WARNING,
                    "NOT READY — Sensor Not Detected".to_string(),
                    app.acquire_modal.schick_status.clone(),
                )
            } else {
                (
                    Color32::from_rgb(16, 38, 54),
                    theme::ACCENT,
                    theme::ACCENT,
                    format!("OK TO TAKE — {tpl_name}"),
                    format!("Next image goes into Slot #{}/{} ({}).", slot_idx + 1, slot_count, slot_label),
                )
            };

            egui::Frame::new()
                .fill(banner_bg)
                .stroke(Stroke::new(1.5_f32, banner_border))
                .corner_radius(CornerRadius::same(8))
                .inner_margin(egui::Margin::symmetric(14, 12))
                .show(ui, |ui| {
                    ui.set_min_width((avail_w - 30.0).max(200.0));
                    ui.horizontal(|ui| {
                        if armed || (source_is_sensor && app.acquire_modal.sensor_probing) {
                            ui.spinner();
                        } else {
                            let (dot_rect, _) =
                                ui.allocate_exact_size(Vec2::splat(14.0), Sense::hover());
                            ui.painter()
                                .circle_filled(dot_rect.center(), 6.0, badge_color);
                        }
                        ui.vertical(|ui| {
                            ui.colored_label(
                                badge_color,
                                RichText::new(headline).size(15.0).strong(),
                            );
                            ui.label(detail);
                        });
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if armed {
                                if ui.button(RichText::new("Cancel Capture").strong()).clicked() {
                                    app.cancel_schick_capture();
                                }
                            } else if live_readonly && has_patient {
                                if theme::primary_button(ui, "Turn On Saving").clicked() {
                                    app.settings_open = true;
                                }
                            } else if source_is_sensor && !sensor_connected && has_patient {
                                if ui
                                    .add_enabled(
                                        !app.acquire_modal.sensor_probing,
                                        egui::Button::new("Re-check Sensor"),
                                    )
                                    .clicked()
                                {
                                    app.start_sensor_probe();
                                }
                            } else if source_is_sensor && ready_to_take {
                                if theme::primary_button(ui, "Start X-Ray Capture").clicked() {
                                    app.start_schick_capture();
                                }
                            }
                        });
                    });
                });

            ui.add_space(10.0);

            // Non-overlapping explicit two-column layout
            let gap = 14.0_f32;
            let left_w = ((avail_w - gap) * 0.43).clamp(300.0, 420.0);
            let right_w = (avail_w - gap - left_w).max(260.0);

            ui.horizontal_top(|ui| {
                // LEFT COLUMN
                ui.allocate_ui_with_layout(
                    Vec2::new(left_w, 0.0),
                    egui::Layout::top_down(egui::Align::Min),
                    |left| {
                        left.set_max_width(left_w);

                        // Card 1: Exam Setup
                        theme::section_card().show(left, |ui| {
                            ui.set_max_width((left_w - 28.0).max(220.0));
                            ui.horizontal(|ui| {
                                ui.strong("1. Exam Setup");
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        if ui.small_button("Change Exam").clicked() {
                                            app.acquire_modal.session_started = false;
                                        }
                                    },
                                );
                            });
                            ui.add_space(4.0);

                            let cur_name = app
                                .mount_templates
                                .get(app.active_mount_idx)
                                .map(|m| m.name.as_str())
                                .unwrap_or("Template");
                            let prev_idx = app.active_mount_idx;
                            egui::ComboBox::from_id_salt("acq_tpl_cb")
                                .selected_text(cur_name)
                                .width((left_w - 42.0).max(180.0))
                                .show_ui(ui, |ui| {
                                    for (idx, m) in app.mount_templates.iter().enumerate() {
                                        let label = if m.is_custom {
                                            format!("* {}", m.name)
                                        } else {
                                            m.name.clone()
                                        };
                                        ui.selectable_value(&mut app.active_mount_idx, idx, label);
                                    }
                                });
                            if app.active_mount_idx != prev_idx {
                                app.active_mount_slot = 0;
                                app.save_current_study_mount();
                            }

                            ui.add_space(4.0);
                            ui.checkbox(
                                &mut app.acquire_modal.auto_mount,
                                "Move to next slot automatically",
                            );
                            ui.add_space(2.0);
                            ui.colored_label(
                                theme::ACCENT,
                                RichText::new(format!(
                                    "Next: Slot #{}/{} — {}",
                                    slot_idx + 1,
                                    slot_count,
                                    slot_label
                                ))
                                .strong(),
                            );
                            ui.horizontal(|ui| {
                                if ui.small_button("< Prev").clicked() {
                                    app.active_mount_slot =
                                        (slot_idx + slot_count - 1) % slot_count;
                                }
                                if ui.small_button("Next >").clicked() {
                                    app.active_mount_slot = (slot_idx + 1) % slot_count;
                                }
                                if ui.small_button("Reset").clicked() {
                                    app.active_mount_slot = 0;
                                }
                            });
                        });

                        left.add_space(10.0);

                        // Card 2: Capture Controls
                        theme::section_card().show(left, |ui| {
                            ui.set_max_width((left_w - 28.0).max(220.0));
                            ui.strong("2. Capture");
                            ui.add_space(4.0);
                            ui.horizontal_wrapped(|ui| {
                                for (tab, lbl) in [
                                    (AcquireSourceTab::Schick33, "X-Ray Sensor"),
                                    (AcquireSourceTab::ImportFile, "Import"),
                                    (AcquireSourceTab::HotFolder, "Hot Folder"),
                                    (AcquireSourceTab::TwainSensor, "TWAIN"),
                                    (AcquireSourceTab::Simulator, "Test X-Ray"),
                                ] {
                                    let active = app.acquire_modal.source_tab == tab;
                                    if theme::tab_button(ui, active, lbl).clicked() {
                                        app.acquire_modal.source_tab = tab;
                                    }
                                }
                            });
                            ui.separator();

                            match app.acquire_modal.source_tab {
                                AcquireSourceTab::Schick33 => {
                                    ui.horizontal(|ui| {
                                        let dot_col = if sensor_connected {
                                            theme::SUCCESS
                                        } else {
                                            theme::WARNING
                                        };
                                        let (dr, _) = ui.allocate_exact_size(
                                            Vec2::splat(10.0),
                                            Sense::hover(),
                                        );
                                        ui.painter().circle_filled(dr.center(), 4.5, dot_col);
                                        ui.label(if app.acquire_modal.sensor_probing {
                                            "Checking Schick 33..."
                                        } else if sensor_connected {
                                            "Schick 33 connected"
                                        } else {
                                            "Schick 33 not detected"
                                        });
                                    });
                                    ui.add_space(6.0);

                                    let btn_w = (left_w - 42.0).max(180.0);
                                    if armed {
                                        if ui
                                            .add_sized(
                                                [btn_w, 38.0],
                                                egui::Button::new(
                                                    RichText::new("Stop / Cancel Capture")
                                                        .size(14.0)
                                                        .strong(),
                                                ),
                                            )
                                            .clicked()
                                        {
                                            app.cancel_schick_capture();
                                        }
                                    } else {
                                        let resp = ui.add_enabled(
                                            ready_to_take,
                                            egui::Button::new(
                                                RichText::new("Start X-Ray Capture")
                                                    .size(14.0)
                                                    .strong()
                                                    .color(if ready_to_take {
                                                        Color32::WHITE
                                                    } else {
                                                        theme::TEXT_MUTED
                                                    }),
                                            )
                                            .fill(if ready_to_take {
                                                theme::ACCENT_FILL
                                            } else {
                                                theme::BG_WIDGET
                                            })
                                            .min_size(Vec2::new(btn_w, 38.0)),
                                        );
                                        if resp.clicked() {
                                            app.start_schick_capture();
                                        }
                                    }

                                    ui.add_space(6.0);
                                    if !app.acquire_modal.schick_live_detail.is_empty() {
                                        ui.small(&app.acquire_modal.schick_live_detail);
                                    } else if !sensor_connected {
                                        ui.small("Plug in the sensor USB cable, then click Re-check Sensor above.");
                                    }

                                    ui.add_space(6.0);
                                    egui::CollapsingHeader::new("Advanced / Sensor Setup")
                                        .default_open(false)
                                        .show(ui, |ui| {
                                            ui.horizontal_wrapped(|ui| {
                                                if ui.small_button("Re-check Sensor").clicked() {
                                                    app.start_sensor_probe();
                                                }
                                                if ui.small_button("Sensor Settings").clicked() {
                                                    std::thread::spawn(|| {
                                                        let _ = open_schick_properties();
                                                    });
                                                }
                                                if ui.small_button("Hardware Info").clicked() {
                                                    std::thread::spawn(|| {
                                                        let _ = open_schick_hardware_info();
                                                    });
                                                }
                                                let log_path = schick_log_path();
                                                if log_path.exists()
                                                    && ui.small_button("Open Sensor Log").clicked()
                                                {
                                                    #[cfg(target_os = "windows")]
                                                    {
                                                        let _ = std::process::Command::new(
                                                            "notepad.exe",
                                                        )
                                                        .arg(&log_path)
                                                        .spawn();
                                                    }
                                                }
                                            });
                                            if let Some(ref p) = app.acquire_modal.sensor_probe {
                                                ui.small(format!(
                                                    "Driver: {}  |  Loaded: {}",
                                                    if p.schick_device.is_empty() {
                                                        "none"
                                                    } else {
                                                        &p.schick_device
                                                    },
                                                    if p.schick_driver_loaded {
                                                        "Yes"
                                                    } else {
                                                        "No"
                                                    }
                                                ));
                                            }
                                            ui.small(&app.acquire_modal.schick_status);
                                        });
                                }
                                AcquireSourceTab::ImportFile => {
                                    ui.label("Add X-ray or photo files into the highlighted slot.");
                                    ui.add_space(6.0);
                                    let can_import = !live_readonly && has_patient;
                                    if theme::primary_button_enabled(
                                        ui,
                                        can_import,
                                        "Choose Image Files...",
                                    )
                                    .clicked()
                                    {
                                        if let Some(paths) = rfd::FileDialog::new()
                                            .add_filter(
                                                "Medical & Standard Images",
                                                &[
                                                    "dcm", "dicom", "tig", "png", "tif", "tiff",
                                                    "jpg", "jpeg", "bmp",
                                                ],
                                            )
                                            .pick_files()
                                        {
                                            app.import_files(paths);
                                        }
                                    }
                                    if can_import {
                                        ui.small("Tip: You can also drag and drop images onto this window.");
                                    }
                                }
                                AcquireSourceTab::HotFolder => {
                                    ui.label("Pull new images directly from a camera or scanner folder.");
                                    ui.add_space(4.0);
                                    ui.horizontal(|ui| {
                                        if ui.button("Choose Folder...").clicked() {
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
                                            && ui.button("Refresh").clicked()
                                        {
                                            app.refresh_import_folder();
                                        }
                                    });
                                    if !app.config.import_folder.is_empty() {
                                        ui.small(&app.config.import_folder);
                                        let files = app.folder_import_files.clone();
                                        if files.is_empty() {
                                            ui.small("No images found in this folder.");
                                        } else {
                                            egui::ScrollArea::vertical()
                                                .id_salt("acq_hot_folder_scroll")
                                                .max_height(170.0)
                                                .show(ui, |ui| {
                                                    for fpath in files.iter().take(40) {
                                                        let fname = fpath
                                                            .file_name()
                                                            .and_then(|n| n.to_str())
                                                            .unwrap_or("file");
                                                        ui.horizontal(|ui| {
                                                            let can_imp =
                                                                !live_readonly && has_patient;
                                                            if ui
                                                                .add_enabled(
                                                                    can_imp,
                                                                    egui::Button::new("+ Add"),
                                                                )
                                                                .clicked()
                                                            {
                                                                app.import_files(vec![
                                                                    fpath.clone()
                                                                ]);
                                                            }
                                                            ui.label(fname);
                                                        });
                                                    }
                                                });
                                        }
                                    }
                                }
                                AcquireSourceTab::TwainSensor => {
                                    ui.label("Scan for other TWAIN-compatible sensors or intraoral cameras.");
                                    ui.add_space(4.0);
                                    if theme::primary_button(ui, "Scan TWAIN Devices").clicked() {
                                        match probe_sensors() {
                                            Ok(probe) => {
                                                let count = probe.twain_sources.len();
                                                app.acquire_modal.twain_status = if count > 0 {
                                                    format!("Found {count} device(s).")
                                                } else if !probe.twain_error.is_empty() {
                                                    format!("Error: {}", probe.twain_error)
                                                } else {
                                                    "No TWAIN devices detected on this PC."
                                                        .to_string()
                                                };
                                                app.acquire_modal.selected_twain_idx =
                                                    if count == 0 { None } else { Some(0) };
                                                app.acquire_modal.twain_ds_files =
                                                    probe.twain_ds_files.clone();
                                                app.acquire_modal.twain_sources =
                                                    probe.twain_sources.clone();
                                                app.acquire_modal.sensor_probe = Some(probe);
                                            }
                                            Err(e) => {
                                                app.acquire_modal.twain_status =
                                                    format!("Scan failed: {e}");
                                            }
                                        }
                                    }
                                    ui.small(&app.acquire_modal.twain_status);
                                    for (i, src) in
                                        app.acquire_modal.twain_sources.clone().iter().enumerate()
                                    {
                                        let sel = app.acquire_modal.selected_twain_idx == Some(i);
                                        if ui
                                            .selectable_label(
                                                sel,
                                                format!(
                                                    "{} — {}",
                                                    src.product_name, src.manufacturer
                                                ),
                                            )
                                            .clicked()
                                        {
                                            app.acquire_modal.selected_twain_idx = Some(i);
                                        }
                                    }
                                }
                                AcquireSourceTab::Simulator => {
                                    ui.label("Create a sample X-ray to practice mounting or test saving.");
                                    ui.add_space(4.0);
                                    for kind in PhantomKind::ALL {
                                        ui.radio_value(
                                            &mut app.acquire_modal.selected_phantom,
                                            kind,
                                            kind.label(),
                                        );
                                    }
                                    ui.add_space(6.0);
                                    let can_sim = !live_readonly && has_patient;
                                    if theme::primary_button_enabled(
                                        ui,
                                        can_sim,
                                        "Take Sample X-Ray",
                                    )
                                    .clicked()
                                    {
                                        if let Some(sid) = app.ensure_active_study() {
                                            let kind = app.acquire_modal.selected_phantom;
                                            let var = app.acquire_modal.phantom_variant;
                                            app.acquire_modal.phantom_variant = var.wrapping_add(1);
                                            let raw = generate_synthetic_radiograph(kind, var);
                                            let fname =
                                                format!("sim_{:?}_{}.png", kind, var).to_lowercase();
                                            let spacing = Some((
                                                app.config.default_mm_per_px,
                                                app.config.default_mm_per_px,
                                            ));
                                            match app.store_radiograph_into_study(
                                                sid,
                                                raw,
                                                &fname,
                                                kind.body_part(),
                                                spacing,
                                                None,
                                            ) {
                                                Ok(id) => {
                                                    app.assign_to_active_mount_slot(id);
                                                    app.status_message =
                                                        format!("Captured {}", kind.label());
                                                }
                                                Err(e) => {
                                                    app.status_message =
                                                        format!("Capture failed: {e}");
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        });
                    },
                );

                ui.add_space(gap);

                // RIGHT COLUMN: Clean Template Map
                ui.allocate_ui_with_layout(
                    Vec2::new(right_w, 0.0),
                    egui::Layout::top_down(egui::Align::Min),
                    |right| {
                        right.set_max_width(right_w);
                        theme::section_card().show(right, |ui| {
                            ui.set_max_width((right_w - 28.0).max(220.0));
                            ui.horizontal(|ui| {
                                ui.strong("3. Where the Next Image Goes");
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        if has_patient && ui.small_button("View Mount").clicked() {
                                            app.layout = ViewLayout::Mount;
                                        }
                                    },
                                );
                            });
                            ui.small("Click any box to choose which slot receives the next X-ray.");
                            ui.add_space(6.0);

                            let map_w = (right_w - 30.0).max(220.0);
                            let canvas_size = Vec2::new(map_w, 370.0);
                            let (canvas_rect, _) =
                                ui.allocate_exact_size(canvas_size, Sense::hover());
                            let painter = ui.painter_at(canvas_rect);
                            painter.rect_filled(canvas_rect, CornerRadius::same(6), theme::BG_CANVAS);
                            painter.rect_stroke(
                                canvas_rect,
                                CornerRadius::same(6),
                                Stroke::new(1.0_f32, theme::BORDER_SUBTLE),
                                egui::StrokeKind::Inside,
                            );

                            if let Some(mount) =
                                app.mount_templates.get(app.active_mount_idx).cloned()
                            {
                                for (i, slot) in mount.slots.iter().enumerate() {
                                    let sr = Rect::from_min_size(
                                        Pos2::new(
                                            canvas_rect.min.x + slot.rect[0] * canvas_rect.width(),
                                            canvas_rect.min.y + slot.rect[1] * canvas_rect.height(),
                                        ),
                                        Vec2::new(
                                            slot.rect[2] * canvas_rect.width(),
                                            slot.rect[3] * canvas_rect.height(),
                                        ),
                                    )
                                    .shrink(3.0);
                                    let is_armed = i == app.active_mount_slot;
                                    let border = if is_armed && armed {
                                        theme::SUCCESS
                                    } else if is_armed {
                                        theme::ACCENT
                                    } else if slot.assigned_image_id.is_some() {
                                        theme::SUCCESS
                                    } else {
                                        theme::BORDER_STRONG
                                    };
                                    painter.rect_filled(sr, CornerRadius::same(6), theme::BG_PANEL);

                                    let resp = ui.interact(
                                        sr,
                                        ui.id().with(("acq_slot_pick", i)),
                                        Sense::click(),
                                    );
                                    if resp.clicked() {
                                        app.active_mount_slot = i;
                                    }

                                    if let Some(img_id) = slot.assigned_image_id {
                                        if let Some(tex) = app.get_or_render_texture_throttled(
                                            ui.ctx(),
                                            img_id,
                                            true,
                                        ) {
                                            let inner = sr.shrink(3.0);
                                            let ts = tex.size_vec2();
                                            let scale = (inner.width() / ts.x)
                                                .min(inner.height() / ts.y);
                                            let ir =
                                                Rect::from_center_size(inner.center(), ts * scale);
                                            painter.image(
                                                tex.id(),
                                                ir,
                                                Rect::from_min_max(
                                                    Pos2::ZERO,
                                                    Pos2::new(1.0, 1.0),
                                                ),
                                                Color32::WHITE,
                                            );
                                        }
                                    } else {
                                        painter.text(
                                            sr.center(),
                                            Align2::CENTER_CENTER,
                                            format!("#{}\n{}", i + 1, slot.label),
                                            FontId::proportional(11.5),
                                            if is_armed && armed {
                                                theme::SUCCESS
                                            } else if is_armed {
                                                theme::ACCENT
                                            } else {
                                                theme::TEXT_MUTED
                                            },
                                        );
                                    }

                                    painter.rect_stroke(
                                        sr,
                                        CornerRadius::same(6),
                                        Stroke::new(
                                            if is_armed { 2.5_f32 } else { 1.0_f32 },
                                            border,
                                        ),
                                        egui::StrokeKind::Inside,
                                    );
                                    if is_armed {
                                        let badge = Rect::from_min_size(
                                            sr.min + Vec2::new(5.0, 5.0),
                                            Vec2::new(46.0, 18.0),
                                        );
                                        painter.rect_filled(
                                            badge,
                                            CornerRadius::same(4),
                                            if armed {
                                                theme::SUCCESS
                                            } else {
                                                theme::ACCENT_FILL
                                            },
                                        );
                                        painter.text(
                                            badge.center(),
                                            Align2::CENTER_CENTER,
                                            "NEXT",
                                            FontId::proportional(9.5),
                                            Color32::WHITE,
                                        );
                                    }
                                }
                            }

                            ui.add_space(8.0);
                            ui.horizontal(|ui| {
                                if ui.button("< Back to Patient Images").clicked() {
                                    app.layout = ViewLayout::Grid;
                                }
                                if ui.button("Start Different Exam").clicked() {
                                    app.acquire_modal.session_started = false;
                                }
                            });
                        });
                    },
                );
            });
        });
}

fn show_acquire_new_take_picker(
    app: &mut TigerApp,
    ui: &mut Ui,
    live_readonly: bool,
    has_patient: bool,
) {
    egui::ScrollArea::vertical()
        .id_salt("acquire_new_take_scroll")
        .show(ui, |ui| {
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.heading("Start a New X-Ray / Photo Take");
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if let Some(pat) = app
                        .patients
                        .iter()
                        .find(|p| Some(p.id) == app.selected_patient_id)
                    {
                        ui.colored_label(
                            theme::ACCENT,
                            format!("Patient: {} [ID: {}]", pat.display_name(), pat.patient_id_number),
                        );
                    } else {
                        ui.colored_label(theme::WARNING, "Select a patient first to save captures");
                    }
                });
            });
            ui.small("Choose what kind of exam you are taking today. Every selection starts a fresh, empty mount so you never accidentally overwrite a previous X-ray.");
            ui.add_space(6.0);

            if live_readonly {
                theme::section_card().show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.colored_label(theme::WARNING, "Saving Is Turned Off");
                        ui.label("You can preview templates, or turn on saving before taking X-rays.");
                        if theme::primary_button(ui, "Turn On Saving").clicked() {
                            app.settings_open = true;
                        }
                    });
                });
                ui.add_space(6.0);
            } else if app.is_live_server_mode() && app.config.server.allow_sql_writes {
                theme::section_card().show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.colored_label(theme::SUCCESS, "Ready to Save to Server");
                        ui.small("New X-rays and photos will save directly to the selected patient's chart.");
                    });
                });
                ui.add_space(6.0);
            }

            // Optional action to intentionally retake / add to the currently selected exam
            if has_patient && app.selected_study_id.is_some() {
                if let Some(cur_st) = app
                    .studies
                    .iter()
                    .find(|s| Some(s.id) == app.selected_study_id)
                    .cloned()
                {
                    theme::section_card().show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.label(format!(
                                "Current exam: {} ({}, {} image(s))",
                                cur_st.study_description,
                                cur_st.study_date.format("%m/%d/%Y"),
                                app.images.len()
                            ));
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    if ui.button("Continue / Retake in Current Exam").clicked() {
                                        app.acquire_modal.session_started = true;
                                    }
                                },
                            );
                        });
                    });
                    ui.add_space(8.0);
                }
            }

            let templates = app.mount_templates.clone();
            let standard: Vec<(usize, MountTemplate)> = templates
                .iter()
                .enumerate()
                .filter(|(_, m)| !m.is_custom)
                .map(|(i, m)| (i, m.clone()))
                .collect();
            let custom: Vec<(usize, MountTemplate)> = templates
                .iter()
                .enumerate()
                .filter(|(_, m)| m.is_custom)
                .map(|(i, m)| (i, m.clone()))
                .collect();

            let mut chosen_idx: Option<usize> = None;

            ui.strong("Standard Dental Setups");
            ui.add_space(4.0);
            draw_template_picker_grid(ui, "acq_std_grid", &standard, &mut chosen_idx);

            ui.add_space(12.0);
            ui.horizontal(|ui| {
                ui.strong("My Custom Templates");
                if ui.small_button("+ Create New Template").clicked() {
                    app.layout = ViewLayout::Templates;
                }
            });
            ui.add_space(4.0);
            if custom.is_empty() {
                theme::section_card().show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.small("No custom templates yet. Create your own layout (e.g. 2 PAs + 2 BWs, implant check, endo series).");
                        if theme::primary_button(ui, "Open Template Builder").clicked() {
                            app.layout = ViewLayout::Templates;
                        }
                    });
                });
            } else {
                draw_template_picker_grid(ui, "acq_custom_grid", &custom, &mut chosen_idx);
            }

            if let Some(idx) = chosen_idx {
                app.start_new_acquire_session(idx);
            }

            ui.add_space(10.0);
            ui.horizontal(|ui| {
                if ui.button("< Back to Images").clicked() {
                    app.layout = ViewLayout::Grid;
                }
            });
        });
}

fn draw_template_picker_grid(
    ui: &mut Ui,
    grid_id: &str,
    items: &[(usize, MountTemplate)],
    chosen_idx: &mut Option<usize>,
) {
    let card_w = 215.0_f32;
    let card_h = 132.0_f32;
    let avail_w = ui.available_width().max(card_w);
    let cols = ((avail_w / (card_w + 10.0)).floor() as usize).max(1);

    egui::Grid::new(grid_id)
        .spacing([10.0, 10.0])
        .show(ui, |ui| {
            for (pos, (tpl_idx, tpl)) in items.iter().enumerate() {
                let (rect, resp) =
                    ui.allocate_exact_size(Vec2::new(card_w, card_h), Sense::click());
                let painter = ui.painter_at(rect);
                let hovered = resp.hovered();
                let fill = if hovered {
                    theme::BG_WIDGET_HOVER
                } else {
                    theme::BG_CARD
                };
                let border = if hovered {
                    theme::ACCENT
                } else {
                    theme::BORDER_SUBTLE
                };
                painter.rect_filled(rect, CornerRadius::same(8), fill);
                painter.rect_stroke(
                    rect,
                    CornerRadius::same(8),
                    Stroke::new(if hovered { 2.0_f32 } else { 1.0_f32 }, border),
                    egui::StrokeKind::Inside,
                );

                // Mini wireframe preview of the template's slots
                let prev = Rect::from_min_max(
                    rect.min + Vec2::new(10.0, 10.0),
                    Pos2::new(rect.max.x - 10.0, rect.min.y + 72.0),
                );
                painter.rect_filled(prev, CornerRadius::same(4), theme::BG_CANVAS);
                for slot in &tpl.slots {
                    let sr = Rect::from_min_size(
                        Pos2::new(
                            prev.min.x + slot.rect[0] * prev.width(),
                            prev.min.y + slot.rect[1] * prev.height(),
                        ),
                        Vec2::new(
                            (slot.rect[2] * prev.width()).max(4.0),
                            (slot.rect[3] * prev.height()).max(4.0),
                        ),
                    )
                    .shrink(1.0);
                    painter.rect_filled(
                        sr,
                        CornerRadius::same(2),
                        if hovered {
                            Color32::from_rgb(35, 110, 158)
                        } else {
                            theme::BG_WIDGET
                        },
                    );
                    painter.rect_stroke(
                        sr,
                        CornerRadius::same(2),
                        Stroke::new(0.8_f32, theme::BORDER_STRONG),
                        egui::StrokeKind::Inside,
                    );
                }

                let title = if tpl.is_custom {
                    format!("* {}", tpl.name)
                } else {
                    tpl.name.clone()
                };
                painter.text(
                    Pos2::new(rect.min.x + 10.0, rect.min.y + 88.0),
                    Align2::LEFT_CENTER,
                    title,
                    FontId::proportional(13.0),
                    theme::TEXT_PRIMARY,
                );
                painter.text(
                    Pos2::new(rect.min.x + 10.0, rect.min.y + 111.0),
                    Align2::LEFT_CENTER,
                    format!("{} — {} slot(s)", tpl.category, tpl.slots.len()),
                    FontId::proportional(11.0),
                    if hovered {
                        theme::ACCENT
                    } else {
                        theme::TEXT_MUTED
                    },
                );

                if resp.clicked() {
                    *chosen_idx = Some(*tpl_idx);
                }

                if (pos + 1) % cols == 0 {
                    ui.end_row();
                }
            }
        });
}

fn show_template_builder_viewport(app: &mut TigerApp, ui: &mut Ui) {
    egui::ScrollArea::vertical()
        .id_salt("tpl_builder_scroll")
        .show(ui, |ui| {
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.heading("Dental X-Ray Template Builder");
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button("< Back to Images").clicked() {
                        app.layout = ViewLayout::Grid;
                    }
                    if app.selected_patient_id.is_some() && ui.button("Open Mount View").clicked() {
                        app.layout = ViewLayout::Mount;
                    }
                });
            });
            ui.small("Create custom mount layouts or clone any standard preset. Drag boxes to reposition and drag the cyan corner handle to resize.");
            ui.add_space(6.0);

            theme::section_card().show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    if ui.button("New Blank Template").clicked() {
                        app.template_editor.template =
                            MountTemplate::new_custom("Custom Dental Layout");
                        app.template_editor.selected_slot = 0;
                        app.template_editor.status = "Created blank custom template".into();
                    }
                    if ui.button("Clone Active Template").clicked() {
                        if let Some(cur) = app.mount_templates.get(app.active_mount_idx) {
                            let name = format!("{} (Custom)", cur.name);
                            app.template_editor.template = cur.clone_as_custom(name);
                            app.template_editor.selected_slot = 0;
                            app.template_editor.status = "Cloned active template".into();
                        }
                    }
                    ui.separator();
                    ui.label("Edit existing:");
                    let presets_and_custom = app.mount_templates.clone();
                    egui::ComboBox::from_id_salt("tpl_dock_pick")
                        .selected_text(&app.template_editor.template.name)
                        .width(240.0)
                        .show_ui(ui, |ui| {
                            for tpl in &presets_and_custom {
                                if ui
                                    .selectable_label(
                                        app.template_editor.template.id == tpl.id,
                                        if tpl.is_custom {
                                            format!("* {}", tpl.name)
                                        } else {
                                            tpl.name.clone()
                                        },
                                    )
                                    .clicked()
                                {
                                    if tpl.is_custom {
                                        app.template_editor.template = tpl.clone();
                                        app.template_editor.status =
                                            "Editing custom template".into();
                                    } else {
                                        app.template_editor.template =
                                            tpl.clone_as_custom(format!("{} (Custom)", tpl.name));
                                        app.template_editor.status =
                                            "Cloned preset into editable custom copy".into();
                                    }
                                    app.template_editor.selected_slot = 0;
                                }
                            }
                        });
                });
            });
            ui.add_space(8.0);

            ui.columns(2, |cols| {
                // Left column: metadata & slot inspector
                let left = &mut cols[0];
                theme::section_card().show(left, |ui| {
                    ui.horizontal(|ui| {
                        ui.label("Template Name:");
                        ui.text_edit_singleline(&mut app.template_editor.template.name);
                    });
                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        if ui.button("+ Add Slot").clicked() {
                            let idx = app.template_editor.template.slots.len();
                            let x = 0.04 + ((idx % 4) as f32) * 0.23;
                            let y = 0.06 + ((idx / 4) as f32) * 0.30;
                            app.template_editor.template.slots.push(MountSlot {
                                index: idx,
                                label: format!("Slot {}", idx + 1),
                                body_part: "TOOTH".into(),
                                tooth_number: String::new(),
                                rect: [x.min(0.75), y.min(0.70), 0.21, 0.26],
                                assigned_image_id: None,
                            });
                            app.template_editor.selected_slot = idx;
                        }
                        if ui
                            .add_enabled(
                                app.template_editor.template.slots.len() > 1,
                                egui::Button::new("Delete Slot"),
                            )
                            .clicked()
                        {
                            let sel = app
                                .template_editor
                                .selected_slot
                                .min(app.template_editor.template.slots.len() - 1);
                            app.template_editor.template.slots.remove(sel);
                            for (i, s) in app.template_editor.template.slots.iter_mut().enumerate() {
                                s.index = i;
                            }
                            app.template_editor.selected_slot =
                                sel.min(app.template_editor.template.slots.len() - 1);
                        }
                    });

                    ui.separator();
                    if let Some(slot) = app
                        .template_editor
                        .template
                        .slots
                        .get_mut(app.template_editor.selected_slot)
                    {
                        ui.strong(format!("Selected Slot #{}", slot.index + 1));
                        egui::Grid::new("tpl_dock_slot_grid")
                            .num_columns(2)
                            .spacing([10.0, 6.0])
                            .show(ui, |ui| {
                                ui.label("Label:");
                                ui.text_edit_singleline(&mut slot.label);
                                ui.end_row();
                                ui.label("Tooth #:");
                                ui.text_edit_singleline(&mut slot.tooth_number);
                                ui.end_row();
                                ui.label("Body Part:");
                                ui.text_edit_singleline(&mut slot.body_part);
                                ui.end_row();
                                ui.label("X (0..1):");
                                ui.add(
                                    egui::DragValue::new(&mut slot.rect[0])
                                        .speed(0.01)
                                        .range(0.0..=0.95),
                                );
                                ui.end_row();
                                ui.label("Y (0..1):");
                                ui.add(
                                    egui::DragValue::new(&mut slot.rect[1])
                                        .speed(0.01)
                                        .range(0.0..=0.95),
                                );
                                ui.end_row();
                                ui.label("Width:");
                                ui.add(
                                    egui::DragValue::new(&mut slot.rect[2])
                                        .speed(0.01)
                                        .range(0.05..=1.0),
                                );
                                ui.end_row();
                                ui.label("Height:");
                                ui.add(
                                    egui::DragValue::new(&mut slot.rect[3])
                                        .speed(0.01)
                                        .range(0.05..=1.0),
                                );
                                ui.end_row();
                            });
                    }

                    ui.separator();
                    ui.horizontal(|ui| {
                        if theme::primary_button(ui, "Save Custom Template").clicked() {
                            if app.template_editor.template.name.trim().is_empty() {
                                app.template_editor.template.name = "Custom Template".into();
                            }
                            match app.db.upsert_custom_template(&app.template_editor.template) {
                                Ok(_) => {
                                    let saved_id = app.template_editor.template.id.clone();
                                    app.refresh_mount_templates();
                                    if let Some(idx) =
                                        app.mount_templates.iter().position(|m| m.id == saved_id)
                                    {
                                        app.active_mount_idx = idx;
                                    }
                                    app.save_current_study_mount();
                                    app.template_editor.status = "Saved custom template!".into();
                                    app.status_message = format!(
                                        "Saved template '{}'",
                                        app.template_editor.template.name
                                    );
                                }
                                Err(e) => {
                                    app.template_editor.status = format!("Save failed: {e}");
                                }
                            }
                        }
                        let can_del = app
                            .mount_templates
                            .iter()
                            .any(|m| m.id == app.template_editor.template.id && m.is_custom);
                        if ui
                            .add_enabled(can_del, egui::Button::new("Delete Custom"))
                            .clicked()
                        {
                            let del_id = app.template_editor.template.id.clone();
                            let _ = app.db.delete_custom_template(&del_id);
                            app.refresh_mount_templates();
                            app.template_editor.template =
                                MountTemplate::new_custom("Custom Dental Layout");
                            app.template_editor.status = "Deleted custom template".into();
                        }
                    });
                    if !app.template_editor.status.is_empty() {
                        ui.add_space(4.0);
                        ui.colored_label(theme::SUCCESS, &app.template_editor.status);
                    }
                });

                // Right column: Interactive drag-and-resize layout canvas
                let right = &mut cols[1];
                theme::section_card().show(right, |ui| {
                    ui.small("Drag boxes to position slots | Drag bottom-right cyan handle to resize");
                    ui.add_space(4.0);
                    let canvas_size = Vec2::new(ui.available_width().max(260.0), 420.0);
                    let (canvas_rect, _) = ui.allocate_exact_size(canvas_size, Sense::hover());
                    let painter = ui.painter_at(canvas_rect);
                    painter.rect_filled(canvas_rect, CornerRadius::same(6), theme::BG_CANVAS);
                    painter.rect_stroke(
                        canvas_rect,
                        CornerRadius::same(6),
                        Stroke::new(1.0_f32, theme::BORDER_SUBTLE),
                        egui::StrokeKind::Inside,
                    );

                    let slots_len = app.template_editor.template.slots.len();
                    for i in 0..slots_len {
                        let s = app.template_editor.template.slots[i].clone();
                        let sr = Rect::from_min_size(
                            Pos2::new(
                                canvas_rect.min.x + s.rect[0] * canvas_rect.width(),
                                canvas_rect.min.y + s.rect[1] * canvas_rect.height(),
                            ),
                            Vec2::new(
                                s.rect[2] * canvas_rect.width(),
                                s.rect[3] * canvas_rect.height(),
                            ),
                        );
                        let is_sel = i == app.template_editor.selected_slot;
                        let border_col = if is_sel {
                            theme::ACCENT
                        } else {
                            theme::BORDER_STRONG
                        };
                        painter.rect_filled(sr, CornerRadius::same(5), theme::BG_PANEL);
                        painter.rect_stroke(
                            sr,
                            CornerRadius::same(5),
                            Stroke::new(if is_sel { 2.0_f32 } else { 1.0_f32 }, border_col),
                            egui::StrokeKind::Inside,
                        );
                        painter.text(
                            sr.center(),
                            Align2::CENTER_CENTER,
                            format!("#{} {}", i + 1, s.label),
                            FontId::proportional(11.5),
                            theme::TEXT_PRIMARY,
                        );

                        let handle_rect = Rect::from_min_max(sr.max - Vec2::splat(13.0), sr.max);
                        painter.rect_filled(handle_rect, CornerRadius::same(3), theme::ACCENT);

                        let h_resp = ui.interact(
                            handle_rect,
                            ui.id().with(("tpl_dock_resize", i)),
                            Sense::drag(),
                        );
                        if h_resp.drag_started() {
                            app.template_editor.selected_slot = i;
                        }
                        if h_resp.dragged() {
                            let d = h_resp.drag_delta();
                            let slot = &mut app.template_editor.template.slots[i];
                            slot.rect[2] = (slot.rect[2] + d.x / canvas_rect.width())
                                .clamp(0.06, 1.0 - slot.rect[0]);
                            slot.rect[3] = (slot.rect[3] + d.y / canvas_rect.height())
                                .clamp(0.06, 1.0 - slot.rect[1]);
                        }

                        let b_resp = ui.interact(
                            sr,
                            ui.id().with(("tpl_dock_move", i)),
                            Sense::click_and_drag(),
                        );
                        if b_resp.clicked() || b_resp.drag_started() {
                            app.template_editor.selected_slot = i;
                        }
                        if b_resp.dragged() && !h_resp.dragged() {
                            let d = b_resp.drag_delta();
                            let slot = &mut app.template_editor.template.slots[i];
                            slot.rect[0] = (slot.rect[0] + d.x / canvas_rect.width())
                                .clamp(0.0, 1.0 - slot.rect[2]);
                            slot.rect[1] = (slot.rect[1] + d.y / canvas_rect.height())
                                .clamp(0.0, 1.0 - slot.rect[3]);
                        }
                    }
                });
            });
        });
}
