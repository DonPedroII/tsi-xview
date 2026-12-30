use tv_core::RawRadiograph;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PhantomKind {
    DentalBitewing,
    DentalPeriapical,
    DentalPanoramic,
    DentalCeph,
}

impl PhantomKind {
    pub const ALL: [PhantomKind; 4] = [
        PhantomKind::DentalBitewing,
        PhantomKind::DentalPeriapical,
        PhantomKind::DentalPanoramic,
        PhantomKind::DentalCeph,
    ];

    pub fn label(self) -> &'static str {
        match self {
            PhantomKind::DentalBitewing => "Dental Bitewing (12-bit)",
            PhantomKind::DentalPeriapical => "Dental Periapical PA (12-bit)",
            PhantomKind::DentalPanoramic => "Dental Panoramic (12-bit)",
            PhantomKind::DentalCeph => "Dental Cephalometric (12-bit)",
        }
    }

    pub fn body_part(self) -> &'static str {
        match self {
            PhantomKind::DentalBitewing | PhantomKind::DentalPeriapical => "TOOTH",
            PhantomKind::DentalPanoramic => "JAW",
            PhantomKind::DentalCeph => "SKULL",
        }
    }
}

/// Generates a synthetic 12-bit dental radiograph (`0..=4095`) so capture,
/// millimeter ruler, templates, and PACS export work without physical sensors.
pub fn generate_synthetic_radiograph(kind: PhantomKind, variant: u32) -> RawRadiograph {
    let (w, h) = match kind {
        PhantomKind::DentalPanoramic => (960u32, 460u32),
        PhantomKind::DentalCeph => (640u32, 560u32),
        _ => (640u32, 512u32),
    };
    let mut pixels = vec![0u16; (w * h) as usize];

    let wf = w as f32;
    let hf = h as f32;
    let shift = ((variant % 5) as f32 - 2.0) * 8.0;

    for y in 0..h {
        for x in 0..w {
            let nx = (x as f32 - wf * 0.5 + shift) / (wf * 0.5);
            let ny = (y as f32 - hf * 0.5) / (hf * 0.5);

            let intensity: f32 = match kind {
                PhantomKind::DentalBitewing => {
                    let crown_band = (-((ny.abs() - 0.22) * 5.0).powi(2)).exp() * 1250.0;
                    let tooth_wave = (nx * 14.0).cos();
                    let enamel = if tooth_wave > -0.2 {
                        (tooth_wave + 0.2) * 1450.0
                    } else {
                        0.0
                    };
                    let pulp = if tooth_wave > 0.75 && ny.abs() > 0.15 && ny.abs() < 0.45 {
                        -650.0
                    } else {
                        0.0
                    };
                    (750.0 + crown_band + enamel + pulp).clamp(100.0, 4020.0)
                }
                PhantomKind::DentalPeriapical => {
                    // Alveolar bone + vertical roots + crowns
                    let bone = if ny > -0.1 { 950.0 } else { 250.0 };
                    let tooth_wave = (nx * 11.0).cos();
                    let root = if tooth_wave > -0.15 && ny > -0.55 && ny < 0.65 {
                        let taper = 1.0 - ((ny + 0.2).max(0.0) * 0.7).min(0.8);
                        (tooth_wave + 0.2) * 1500.0 * taper
                    } else {
                        0.0
                    };
                    let canal = if tooth_wave > 0.82 && ny > -0.35 && ny < 0.50 {
                        -550.0
                    } else {
                        0.0
                    };
                    (550.0 + bone + root + canal).clamp(100.0, 4020.0)
                }
                PhantomKind::DentalPanoramic => {
                    // Curved dental arch + mandibular ramus + sinus dark zones
                    let arch_y = 0.08 + 0.22 * (nx * nx);
                    let arch_band = (-((ny - arch_y) * 5.5).powi(2)).exp() * 1350.0;
                    let teeth = ((nx * 26.0).cos().max(-0.2) + 0.2)
                        * (-((ny - arch_y) * 10.0).powi(2)).exp()
                        * 1100.0;
                    let ramus = (-((nx.abs() - 0.76) * 7.0).powi(2) - ((ny + 0.05) * 2.2).powi(2)).exp()
                        * 1250.0;
                    let sinus = (-((nx.abs() - 0.32) * 6.0).powi(2) - ((ny + 0.32) * 5.0).powi(2)).exp()
                        * 600.0;
                    (700.0 + arch_band + teeth + ramus - sinus).clamp(120.0, 4000.0)
                }
                PhantomKind::DentalCeph => {
                    // Lateral skull profile, cranial vault, maxilla/mandible, C-spine
                    let cranium = (-((nx + 0.15) * 2.2).powi(2) - ((ny + 0.28) * 2.4).powi(2)).exp() * 1450.0;
                    let jaw = (-((nx - 0.22) * 3.8).powi(2) - ((ny - 0.24) * 4.5).powi(2)).exp() * 1350.0;
                    let spine = (-((nx + 0.32) * 7.0).powi(2)).exp()
                        * if ny > 0.05 { 1450.0 } else { 0.0 };
                    (600.0 + cranium + jaw + spine).clamp(100.0, 3980.0)
                }
            };

            let hash = ((x.wrapping_mul(73856093) ^ y.wrapping_mul(19349663) ^ variant.wrapping_mul(83492791)) % 97) as f32 - 48.0;
            let val = (intensity + hash).round().clamp(0.0, 4095.0) as u16;
            pixels[(y * w + x) as usize] = val;
        }
    }

    RawRadiograph::from_u16(w, h, 12, pixels).expect("valid synthetic buffer")
}
