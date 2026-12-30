/// Geometric measurement calculations in image-pixel coordinates and calibrated millimeters.

pub fn pixel_distance(p1: [f32; 2], p2: [f32; 2]) -> f64 {
    let dx = (p2[0] - p1[0]) as f64;
    let dy = (p2[1] - p1[1]) as f64;
    (dx * dx + dy * dy).sqrt()
}

pub fn format_distance(
    p1: [f32; 2],
    p2: [f32; 2],
    pixel_spacing_mm: Option<(f64, f64)>,
    default_mm_per_px: f64,
    magnification_factor: Option<f64>,
) -> String {
    let mag = magnification_factor.filter(|m| *m > 0.0).unwrap_or(1.0);
    let (sx, sy, estimated) = match pixel_spacing_mm {
        Some((x, y)) if x > 0.0 && y > 0.0 => (x, y, false),
        _ if default_mm_per_px > 0.0 => (default_mm_per_px, default_mm_per_px, true),
        _ => return format!("{:.1} px", pixel_distance(p1, p2)),
    };
    let dx_mm = ((p2[0] - p1[0]) as f64 * sx) / mag;
    let dy_mm = ((p2[1] - p1[1]) as f64 * sy) / mag;
    let mm = (dx_mm * dx_mm + dy_mm * dy_mm).sqrt();
    let suffix = if estimated { " (est.)" } else { "" };
    if mm >= 10.0 {
        format!("{:.1} mm ({:.2} cm){}", mm, mm / 10.0, suffix)
    } else {
        format!("{:.2} mm{}", mm, suffix)
    }
}

/// Compact distance string for clean exported burn-in labels (e.g. `8.10 mm` or `12.4 mm`).
pub fn format_distance_short(
    p1: [f32; 2],
    p2: [f32; 2],
    pixel_spacing_mm: Option<(f64, f64)>,
    default_mm_per_px: f64,
    magnification_factor: Option<f64>,
) -> String {
    let mag = magnification_factor.filter(|m| *m > 0.0).unwrap_or(1.0);
    let (sx, sy) = match pixel_spacing_mm {
        Some((x, y)) if x > 0.0 && y > 0.0 => (x, y),
        _ if default_mm_per_px > 0.0 => (default_mm_per_px, default_mm_per_px),
        _ => return format!("{:.0} px", pixel_distance(p1, p2)),
    };
    let dx_mm = ((p2[0] - p1[0]) as f64 * sx) / mag;
    let dy_mm = ((p2[1] - p1[1]) as f64 * sy) / mag;
    let mm = (dx_mm * dx_mm + dy_mm * dy_mm).sqrt();
    if mm >= 10.0 {
        format!("{:.1} mm", mm)
    } else {
        format!("{:.2} mm", mm)
    }
}

/// Angle in degrees at `vertex` between segments `vertex -> p1` and `vertex -> p2`.
pub fn angle_degrees(p1: [f32; 2], vertex: [f32; 2], p2: [f32; 2]) -> f64 {
    let v1x = (p1[0] - vertex[0]) as f64;
    let v1y = (p1[1] - vertex[1]) as f64;
    let v2x = (p2[0] - vertex[0]) as f64;
    let v2y = (p2[1] - vertex[1]) as f64;
    let mag1 = (v1x * v1x + v1y * v1y).sqrt();
    let mag2 = (v2x * v2x + v2y * v2y).sqrt();
    if mag1 < 1e-6 || mag2 < 1e-6 {
        return 0.0;
    }
    let cos_theta = ((v1x * v2x + v1y * v2y) / (mag1 * mag2)).clamp(-1.0, 1.0);
    cos_theta.acos().to_degrees()
}

/// Acute Cobb angle in degrees between two lines `(a1, a2)` and `(b1, b2)`.
pub fn cobb_angle_degrees(a1: [f32; 2], a2: [f32; 2], b1: [f32; 2], b2: [f32; 2]) -> f64 {
    let v1x = (a2[0] - a1[0]) as f64;
    let v1y = (a2[1] - a1[1]) as f64;
    let v2x = (b2[0] - b1[0]) as f64;
    let v2y = (b2[1] - b1[1]) as f64;
    let mag1 = (v1x * v1x + v1y * v1y).sqrt();
    let mag2 = (v2x * v2x + v2y * v2y).sqrt();
    if mag1 < 1e-6 || mag2 < 1e-6 {
        return 0.0;
    }
    let cos_theta = ((v1x * v2x + v1y * v2y).abs() / (mag1 * mag2)).clamp(0.0, 1.0);
    cos_theta.acos().to_degrees()
}

/// Computes isotropic pixel spacing `(mm/px, mm/px)` from a calibration line of `known_mm`.
pub fn calibrate_pixel_spacing(p1: [f32; 2], p2: [f32; 2], known_mm: f64) -> Option<(f64, f64)> {
    let px = pixel_distance(p1, p2);
    if px <= 1e-3 || known_mm <= 0.0 {
        return None;
    }
    let mm_per_px = known_mm / px;
    Some((mm_per_px, mm_per_px))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_angle_and_cobb() {
        let a = angle_degrees([10.0, 0.0], [0.0, 0.0], [0.0, 10.0]);
        assert!((a - 90.0).abs() < 1e-4);

        let c = cobb_angle_degrees([0.0, 0.0], [10.0, 0.0], [0.0, 10.0], [10.0, 10.0]);
        assert!(c.abs() < 1e-4);
    }

    #[test]
    fn test_calibration() {
        let sp = calibrate_pixel_spacing([0.0, 0.0], [100.0, 0.0], 25.0).unwrap();
        assert!((sp.0 - 0.25).abs() < 1e-6);

        let cal = format_distance([0.0, 0.0], [100.0, 0.0], Some(sp), 0.03, None);
        assert!(cal.contains("25.0 mm"));
        assert!(!cal.contains("px"));

        let est = format_distance([0.0, 0.0], [100.0, 0.0], None, 0.03, None);
        assert!(est.contains("3.00 mm (est.)"));
    }
}
