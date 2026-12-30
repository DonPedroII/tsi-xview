use crate::measure::{angle_degrees, cobb_angle_degrees, format_distance_short};
use crate::model::{ImageAdjustments, OverlayItem};
use anyhow::{Context, Result};
use image::{DynamicImage, GrayImage, ImageBuffer, Luma, RgbImage, Rgba, RgbaImage};
use std::io::Cursor;
use std::path::Path;

/// Raw radiograph or clinical photo buffer preserving up to 16-bit monochrome dynamic range
/// and optional 8-bit RGB channels for true-color dental/orthodontic photos.
#[derive(Debug, Clone)]
pub struct RawRadiograph {
    pub width: u32,
    pub height: u32,
    pub bits_stored: u16,
    /// Normalized monochrome intensity values stored as `u16` (`0..=max_val`).
    pub pixels: Vec<u16>,
    /// Optional packed RGB8 buffer (`width * height * 3`) present only when the image has true color.
    pub color_rgb: Option<Vec<u8>>,
}

fn has_true_color_rgb8(rgb: &[u8]) -> bool {
    rgb.chunks_exact(3)
        .any(|c| c[0].abs_diff(c[1]) > 2 || c[1].abs_diff(c[2]) > 2)
}

fn infer_bits_stored_16(pixels: &[u16]) -> u16 {
    let max_v = pixels.iter().copied().max().unwrap_or(0);
    if max_v > 255 && max_v <= 4095 {
        12
    } else if max_v > 4095 && max_v <= 16383 {
        14
    } else {
        16
    }
}

fn rgb8_to_luma_u16(rgb: &[u8]) -> Vec<u16> {
    rgb.chunks_exact(3)
        .map(|c| ((299u32 * c[0] as u32 + 587u32 * c[1] as u32 + 114u32 * c[2] as u32 + 500) / 1000) as u16)
        .collect()
}

fn cmyk8_to_rgb8(cmyk: &[u8]) -> Vec<u8> {
    let mut rgb = Vec::with_capacity((cmyk.len() / 4) * 3);
    for px in cmyk.chunks_exact(4) {
        let c = px[0] as f32 / 255.0;
        let m = px[1] as f32 / 255.0;
        let y = px[2] as f32 / 255.0;
        let k = px[3] as f32 / 255.0;
        let r = (255.0 * (1.0 - c) * (1.0 - k)).round().clamp(0.0, 255.0) as u8;
        let g = (255.0 * (1.0 - m) * (1.0 - k)).round().clamp(0.0, 255.0) as u8;
        let b = (255.0 * (1.0 - y) * (1.0 - k)).round().clamp(0.0, 255.0) as u8;
        rgb.push(r);
        rgb.push(g);
        rgb.push(b);
    }
    rgb
}

fn ycbcr8_to_rgb8(ycbcr: &[u8]) -> Vec<u8> {
    let mut rgb = Vec::with_capacity((ycbcr.len() / 3) * 3);
    for px in ycbcr.chunks_exact(3) {
        let y = px[0] as f32;
        let cb = px[1] as f32 - 128.0;
        let cr = px[2] as f32 - 128.0;
        let r = (y + 1.402 * cr).round().clamp(0.0, 255.0) as u8;
        let g = (y - 0.344136 * cb - 0.714136 * cr).round().clamp(0.0, 255.0) as u8;
        let b = (y + 1.772 * cb).round().clamp(0.0, 255.0) as u8;
        rgb.push(r);
        rgb.push(g);
        rgb.push(b);
    }
    rgb
}

fn unpack_sub_byte_row(row: &[u8], width: usize, bits: u8) -> Vec<u8> {
    let mut out = Vec::with_capacity(width);
    let mask = ((1u16 << bits) - 1) as u8;
    let per_byte = (8 / bits) as usize;
    for x in 0..width {
        let byte_idx = x / per_byte;
        let bit_idx = x % per_byte;
        let shift = 8 - bits * ((bit_idx as u8) + 1);
        let val = row.get(byte_idx).map(|&b| (b >> shift) & mask).unwrap_or(0);
        out.push(val);
    }
    out
}

fn deinterleave_planar_bytes(bytes: &[u8], width: usize, height: usize, planes: usize, plane_stride: usize, sample_bytes: usize) -> Vec<u8> {
    let expected_row = width * sample_bytes;
    let mut out = vec![0u8; width * height * planes * sample_bytes];
    for p in 0..planes {
        let p_off = p * plane_stride;
        for y in 0..height {
            let src_row_off = p_off + y * expected_row;
            if src_row_off + expected_row > bytes.len() {
                break;
            }
            for x in 0..width {
                let s = src_row_off + x * sample_bytes;
                let d = ((y * width + x) * planes + p) * sample_bytes;
                out[d..d + sample_bytes].copy_from_slice(&bytes[s..s + sample_bytes]);
            }
        }
    }
    out
}

/// Rewrites IFD0 tag 262 (`PhotometricInterpretation`) from `3` (`RGBPalette`) to `1` (`BlackIsZero`)
/// so the `tiff` crate can decode strip/tile compression and return raw palette indices.
fn patch_tiff_ifd0_photometric_to_black_is_zero(bytes: &mut [u8]) -> bool {
    if bytes.len() < 8 {
        return false;
    }
    let le = match &bytes[0..2] {
        b"II" => true,
        b"MM" => false,
        _ => return false,
    };
    let read_u16 = |buf: &[u8], off: usize| -> Option<u16> {
        let s = buf.get(off..off + 2)?;
        let a: [u8; 2] = s.try_into().ok()?;
        Some(if le { u16::from_le_bytes(a) } else { u16::from_be_bytes(a) })
    };
    let read_u32 = |buf: &[u8], off: usize| -> Option<u32> {
        let s = buf.get(off..off + 4)?;
        let a: [u8; 4] = s.try_into().ok()?;
        Some(if le { u32::from_le_bytes(a) } else { u32::from_be_bytes(a) })
    };
    let read_u64 = |buf: &[u8], off: usize| -> Option<u64> {
        let s = buf.get(off..off + 8)?;
        let a: [u8; 8] = s.try_into().ok()?;
        Some(if le { u64::from_le_bytes(a) } else { u64::from_be_bytes(a) })
    };

    let Some(magic) = read_u16(bytes, 2) else {
        return false;
    };
    if magic == 42 {
        let Some(ifd_off) = read_u32(bytes, 4).map(|v| v as usize) else {
            return false;
        };
        let Some(count) = read_u16(bytes, ifd_off).map(|v| v as usize) else {
            return false;
        };
        for i in 0..count {
            let entry = ifd_off + 2 + i * 12;
            let Some(tag) = read_u16(bytes, entry) else {
                break;
            };
            if tag == 262 {
                let Some(field_type) = read_u16(bytes, entry + 2) else {
                    return false;
                };
                match field_type {
                    3 => {
                        if read_u16(bytes, entry + 8) == Some(3) {
                            let v = if le { 1u16.to_le_bytes() } else { 1u16.to_be_bytes() };
                            bytes[entry + 8..entry + 10].copy_from_slice(&v);
                            return true;
                        }
                    }
                    4 => {
                        if read_u32(bytes, entry + 8) == Some(3) {
                            let v = if le { 1u32.to_le_bytes() } else { 1u32.to_be_bytes() };
                            bytes[entry + 8..entry + 12].copy_from_slice(&v);
                            return true;
                        }
                    }
                    _ => {}
                }
                return false;
            }
        }
    } else if magic == 43 && bytes.len() >= 16 {
        let Some(ifd_off) = read_u64(bytes, 8).and_then(|v| usize::try_from(v).ok()) else {
            return false;
        };
        let Some(count) = read_u64(bytes, ifd_off).and_then(|v| usize::try_from(v).ok()) else {
            return false;
        };
        for i in 0..count {
            let entry = ifd_off + 8 + i * 20;
            let Some(tag) = read_u16(bytes, entry) else {
                break;
            };
            if tag == 262 {
                let Some(field_type) = read_u16(bytes, entry + 2) else {
                    return false;
                };
                match field_type {
                    3 => {
                        if read_u16(bytes, entry + 12) == Some(3) {
                            let v = if le { 1u16.to_le_bytes() } else { 1u16.to_be_bytes() };
                            bytes[entry + 12..entry + 14].copy_from_slice(&v);
                            return true;
                        }
                    }
                    4 => {
                        if read_u32(bytes, entry + 12) == Some(3) {
                            let v = if le { 1u32.to_le_bytes() } else { 1u32.to_be_bytes() };
                            bytes[entry + 12..entry + 16].copy_from_slice(&v);
                            return true;
                        }
                    }
                    16 => {
                        if read_u64(bytes, entry + 12) == Some(3) {
                            let v = if le { 1u64.to_le_bytes() } else { 1u64.to_be_bytes() };
                            bytes[entry + 12..entry + 20].copy_from_slice(&v);
                            return true;
                        }
                    }
                    _ => {}
                }
                return false;
            }
        }
    }
    false
}

fn decode_jpeg_bytes(bytes: &[u8]) -> Result<RawRadiograph> {
    if let Ok(img) = image::load_from_memory_with_format(bytes, image::ImageFormat::Jpeg) {
        return Ok(RawRadiograph::from_dynamic_image(&img));
    }
    let mut dec = jpeg_decoder::Decoder::new(Cursor::new(bytes));
    let buf = dec.decode().context("failed to decode JPEG stream")?;
    let info = dec.info().context("missing JPEG frame info")?;
    let w = info.width as u32;
    let h = info.height as u32;
    match info.pixel_format {
        jpeg_decoder::PixelFormat::L8 => {
            RawRadiograph::from_u16(w, h, 8, buf.into_iter().map(|v| v as u16).collect())
        }
        jpeg_decoder::PixelFormat::L16 => {
            let pixels: Vec<u16> = buf
                .chunks_exact(2)
                .map(|c| u16::from_ne_bytes([c[0], c[1]]))
                .collect();
            let bits = infer_bits_stored_16(&pixels);
            RawRadiograph::from_u16(w, h, bits, pixels)
        }
        jpeg_decoder::PixelFormat::RGB24 => RawRadiograph::from_rgb8(w, h, buf),
        jpeg_decoder::PixelFormat::CMYK32 => {
            let rgb = cmyk8_to_rgb8(&buf);
            RawRadiograph::from_rgb8(w, h, rgb)
        }
    }
}

fn decode_uncompressed_12bit_tiff(
    bytes: &[u8],
    width: u32,
    height: u32,
    photometric: u16,
    offsets: &[u64],
    counts: &[u64],
) -> Result<RawRadiograph> {
    let total = (width as usize) * (height as usize);
    let mut pixels = Vec::with_capacity(total);
    for (&off, &cnt) in offsets.iter().zip(counts.iter()) {
        let start = usize::try_from(off).context("strip offset overflow")?;
        let len = usize::try_from(cnt).context("strip length overflow")?;
        let end = start.checked_add(len).context("strip range overflow")?;
        let slice = bytes
            .get(start..end)
            .context("TIFF 12-bit strip outside file bounds")?;
        let mut i = 0;
        while i + 2 < slice.len() && pixels.len() < total {
            let b0 = slice[i] as u16;
            let b1 = slice[i + 1] as u16;
            let b2 = slice[i + 2] as u16;
            let p0 = (b0 << 4) | (b1 >> 4);
            pixels.push(p0);
            if pixels.len() < total {
                let p1 = ((b1 & 0x0F) << 8) | b2;
                pixels.push(p1);
            }
            i += 3;
        }
    }
    if pixels.len() < total {
        pixels.resize(total, 0);
    } else if pixels.len() > total {
        pixels.truncate(total);
    }
    if photometric == 0 {
        for p in &mut pixels {
            *p = 4095u16.saturating_sub(*p);
        }
    }
    RawRadiograph::from_u16(width, height, 12, pixels)
}

fn decode_palette_tiff(
    bytes: &[u8],
    width: u32,
    height: u32,
    bits_per_sample: u16,
    colormap: Option<Vec<u16>>,
    limits: tiff::decoder::Limits,
) -> Result<RawRadiograph> {
    let mut patched = bytes.to_vec();
    if !patch_tiff_ifd0_photometric_to_black_is_zero(&mut patched) {
        anyhow::bail!("could not patch TIFF PhotometricInterpretation tag for palette decode");
    }
    let mut dec = tiff::decoder::Decoder::new(Cursor::new(&patched))
        .context("failed to reopen patched palette TIFF")?
        .with_limits(limits);
    let mut result = tiff::decoder::DecodingResult::U8(Vec::new());
    dec.read_image_to_buffer(&mut result)
        .context("failed to decode palette TIFF pixel indices")?;

    let w = width as usize;
    let h = height as usize;
    let total = w * h;
    let indices: Vec<usize> = match result {
        tiff::decoder::DecodingResult::U8(buf) => {
            if bits_per_sample > 0 && bits_per_sample < 8 {
                let bpp = bits_per_sample as u8;
                let row_bytes = (w * (bpp as usize)).div_ceil(8);
                let mut out = Vec::with_capacity(total);
                for y in 0..h {
                    let start = y * row_bytes;
                    let end = (start + row_bytes).min(buf.len());
                    let row = &buf[start..end];
                    for v in unpack_sub_byte_row(row, w, bpp) {
                        out.push(v as usize);
                    }
                }
                out
            } else {
                buf.into_iter().take(total).map(|v| v as usize).collect()
            }
        }
        tiff::decoder::DecodingResult::U16(buf) => {
            buf.into_iter().take(total).map(|v| v as usize).collect()
        }
        _ => anyhow::bail!("unsupported palette TIFF index sample type"),
    };

    if indices.len() != total {
        anyhow::bail!(
            "decoded palette TIFF index count {} does not match {}x{}",
            indices.len(),
            width,
            height
        );
    }

    let Some(cmap) = colormap.filter(|c| c.len() >= 3) else {
        let pixels: Vec<u16> = indices.into_iter().map(|i| i.min(u16::MAX as usize) as u16).collect();
        return RawRadiograph::from_u16(width, height, bits_per_sample.clamp(8, 16), pixels);
    };

    let n = cmap.len() / 3;
    let max_c = cmap.iter().copied().max().unwrap_or(0);
    let is_gray = (0..n).all(|k| cmap[k] == cmap[n + k] && cmap[k] == cmap[2 * n + k]);
    if is_gray {
        let is_8bit_scaled = max_c <= 255
            || cmap[..n]
                .iter()
                .all(|&v| (v & 0xFF) == 0 || (v >> 8) == (v & 0xFF));
        if is_8bit_scaled {
            let pixels: Vec<u16> = indices
                .into_iter()
                .map(|idx| {
                    let v = cmap[idx.min(n - 1)];
                    if max_c > 255 {
                        v >> 8
                    } else {
                        v
                    }
                })
                .collect();
            RawRadiograph::from_u16(width, height, 8, pixels)
        } else {
            let pixels: Vec<u16> = indices
                .into_iter()
                .map(|idx| cmap[idx.min(n - 1)])
                .collect();
            let bits = infer_bits_stored_16(&pixels);
            RawRadiograph::from_u16(width, height, bits, pixels)
        }
    } else {
        let mut rgb = Vec::with_capacity(total * 3);
        for idx in indices {
            let k = idx.min(n - 1);
            let r = cmap[k];
            let g = cmap[n + k];
            let b = cmap[2 * n + k];
            if max_c > 255 {
                rgb.push((r >> 8) as u8);
                rgb.push((g >> 8) as u8);
                rgb.push((b >> 8) as u8);
            } else {
                rgb.push(r as u8);
                rgb.push(g as u8);
                rgb.push(b as u8);
            }
        }
        RawRadiograph::from_rgb8(width, height, rgb)
    }
}

fn decode_tiff_bytes(bytes: &[u8]) -> Result<RawRadiograph> {
    let mut limits = tiff::decoder::Limits::default();
    limits.decoding_buffer_size = 512 * 1024 * 1024;
    limits.intermediate_buffer_size = 256 * 1024 * 1024;

    let mut probe = tiff::decoder::Decoder::new(Cursor::new(bytes))
        .context("failed to parse TIFF header")?
        .with_limits(limits.clone());

    let (width, height) = probe.dimensions().context("failed to read TIFF dimensions")?;
    let photometric = probe
        .find_tag_unsigned::<u16>(tiff::tags::Tag::PhotometricInterpretation)
        .ok()
        .flatten()
        .unwrap_or(1);
    let bits_per_sample = probe
        .find_tag_unsigned::<u16>(tiff::tags::Tag::BitsPerSample)
        .ok()
        .flatten()
        .unwrap_or(8);
    let compression = probe
        .find_tag_unsigned::<u16>(tiff::tags::Tag::Compression)
        .ok()
        .flatten()
        .unwrap_or(1);

    if photometric == 3 {
        let colormap = probe
            .find_tag_unsigned_vec::<u16>(tiff::tags::Tag::ColorMap)
            .ok()
            .flatten();
        return decode_palette_tiff(bytes, width, height, bits_per_sample, colormap, limits);
    }

    let strip_offsets = probe
        .find_tag_unsigned_vec::<u64>(tiff::tags::Tag::StripOffsets)
        .ok()
        .flatten();
    let strip_counts = probe
        .find_tag_unsigned_vec::<u64>(tiff::tags::Tag::StripByteCounts)
        .ok()
        .flatten();

    let decode_res: Result<RawRadiograph> = (|| {
        let color_type = probe.colortype().context("unsupported TIFF color type")?;
        let mut result = tiff::decoder::DecodingResult::U8(Vec::new());
        let layout = probe
            .read_image_to_buffer(&mut result)
            .context("failed to read TIFF pixels")?;
        let w = width as usize;
        let h = height as usize;
        let total = w * h;
        let planes = layout.planes.max(1);
        let plane_stride = layout.plane_stride.map(|n| n.get()).unwrap_or(0);

        match (color_type, result) {
            (tiff::ColorType::Gray(b), tiff::decoder::DecodingResult::U8(buf)) if b < 8 => {
                let row_bytes = (w * (b as usize)).div_ceil(8);
                let max_sample = ((1u16 << b) - 1).max(1);
                let mut pixels = Vec::with_capacity(total);
                for y in 0..h {
                    let start = y * row_bytes;
                    let end = (start + row_bytes).min(buf.len());
                    for v in unpack_sub_byte_row(&buf[start..end], w, b) {
                        pixels.push(((v as u16) * 255) / max_sample);
                    }
                }
                RawRadiograph::from_u16(width, height, 8, pixels)
            }
            (tiff::ColorType::Gray(8), tiff::decoder::DecodingResult::U8(buf)) => {
                let pixels: Vec<u16> = buf.into_iter().take(total).map(|v| v as u16).collect();
                RawRadiograph::from_u16(width, height, 8, pixels)
            }
            (tiff::ColorType::Gray(16), tiff::decoder::DecodingResult::U16(buf)) => {
                let pixels: Vec<u16> = buf.into_iter().take(total).collect();
                let bits = infer_bits_stored_16(&pixels);
                RawRadiograph::from_u16(width, height, bits, pixels)
            }
            (tiff::ColorType::Gray(32), tiff::decoder::DecodingResult::U32(buf)) => {
                let max_v = buf.iter().copied().max().unwrap_or(1).max(1) as f64;
                let pixels: Vec<u16> = buf
                    .into_iter()
                    .take(total)
                    .map(|v| ((v as f64 / max_v) * 65535.0).round().clamp(0.0, 65535.0) as u16)
                    .collect();
                RawRadiograph::from_u16(width, height, 16, pixels)
            }
            (tiff::ColorType::Gray(32), tiff::decoder::DecodingResult::F32(buf)) => {
                let mut min_v = f32::INFINITY;
                let mut max_v = f32::NEG_INFINITY;
                for &v in buf.iter().take(total) {
                    if v.is_finite() {
                        min_v = min_v.min(v);
                        max_v = max_v.max(v);
                    }
                }
                let span = (max_v - min_v).max(1e-6);
                let pixels: Vec<u16> = buf
                    .into_iter()
                    .take(total)
                    .map(|v| {
                        if v.is_finite() {
                            (((v - min_v) / span) * 65535.0).round().clamp(0.0, 65535.0) as u16
                        } else {
                            0
                        }
                    })
                    .collect();
                RawRadiograph::from_u16(width, height, 16, pixels)
            }
            (tiff::ColorType::RGB(8), tiff::decoder::DecodingResult::U8(buf)) => {
                let rgb = if planes >= 3 && plane_stride > 0 {
                    deinterleave_planar_bytes(&buf, w, h, 3, plane_stride, 1)
                } else {
                    buf.into_iter().take(total * 3).collect()
                };
                RawRadiograph::from_rgb8(width, height, rgb)
            }
            (tiff::ColorType::RGBA(8), tiff::decoder::DecodingResult::U8(buf)) => {
                let rgba = if planes >= 4 && plane_stride > 0 {
                    deinterleave_planar_bytes(&buf, w, h, 4, plane_stride, 1)
                } else {
                    buf
                };
                let mut rgb = Vec::with_capacity(total * 3);
                for px in rgba.chunks_exact(4).take(total) {
                    rgb.push(px[0]);
                    rgb.push(px[1]);
                    rgb.push(px[2]);
                }
                RawRadiograph::from_rgb8(width, height, rgb)
            }
            (tiff::ColorType::RGB(16), tiff::decoder::DecodingResult::U16(buf)) => {
                let vals = if planes >= 3 && plane_stride > 0 {
                    let raw_bytes: Vec<u8> = buf.iter().flat_map(|v| v.to_ne_bytes()).collect();
                    let inter = deinterleave_planar_bytes(&raw_bytes, w, h, 3, plane_stride, 2);
                    inter
                        .chunks_exact(2)
                        .map(|c| u16::from_ne_bytes([c[0], c[1]]))
                        .collect()
                } else {
                    buf
                };
                let is_mono = vals
                    .chunks_exact(3)
                    .take(total)
                    .all(|c| c[0].abs_diff(c[1]) <= 512 && c[1].abs_diff(c[2]) <= 512);
                if is_mono {
                    let pixels: Vec<u16> = vals
                        .chunks_exact(3)
                        .take(total)
                        .map(|c| ((c[0] as u32 + c[1] as u32 + c[2] as u32) / 3) as u16)
                        .collect();
                    let bits = infer_bits_stored_16(&pixels);
                    RawRadiograph::from_u16(width, height, bits, pixels)
                } else {
                    let mut rgb = Vec::with_capacity(total * 3);
                    for c in vals.chunks_exact(3).take(total) {
                        rgb.push((c[0] >> 8) as u8);
                        rgb.push((c[1] >> 8) as u8);
                        rgb.push((c[2] >> 8) as u8);
                    }
                    RawRadiograph::from_rgb8(width, height, rgb)
                }
            }
            (tiff::ColorType::RGBA(16), tiff::decoder::DecodingResult::U16(buf)) => {
                let vals = if planes >= 4 && plane_stride > 0 {
                    let raw_bytes: Vec<u8> = buf.iter().flat_map(|v| v.to_ne_bytes()).collect();
                    let inter = deinterleave_planar_bytes(&raw_bytes, w, h, 4, plane_stride, 2);
                    inter
                        .chunks_exact(2)
                        .map(|c| u16::from_ne_bytes([c[0], c[1]]))
                        .collect()
                } else {
                    buf
                };
                let is_mono = vals
                    .chunks_exact(4)
                    .take(total)
                    .all(|c| c[0].abs_diff(c[1]) <= 512 && c[1].abs_diff(c[2]) <= 512);
                if is_mono {
                    let pixels: Vec<u16> = vals
                        .chunks_exact(4)
                        .take(total)
                        .map(|c| ((c[0] as u32 + c[1] as u32 + c[2] as u32) / 3) as u16)
                        .collect();
                    let bits = infer_bits_stored_16(&pixels);
                    RawRadiograph::from_u16(width, height, bits, pixels)
                } else {
                    let mut rgb = Vec::with_capacity(total * 3);
                    for c in vals.chunks_exact(4).take(total) {
                        rgb.push((c[0] >> 8) as u8);
                        rgb.push((c[1] >> 8) as u8);
                        rgb.push((c[2] >> 8) as u8);
                    }
                    RawRadiograph::from_rgb8(width, height, rgb)
                }
            }
            (tiff::ColorType::GrayA(8), tiff::decoder::DecodingResult::U8(buf)) => {
                let pixels: Vec<u16> = buf.chunks_exact(2).take(total).map(|c| c[0] as u16).collect();
                RawRadiograph::from_u16(width, height, 8, pixels)
            }
            (tiff::ColorType::GrayA(16), tiff::decoder::DecodingResult::U16(buf)) => {
                let pixels: Vec<u16> = buf.chunks_exact(2).take(total).map(|c| c[0]).collect();
                let bits = infer_bits_stored_16(&pixels);
                RawRadiograph::from_u16(width, height, bits, pixels)
            }
            (tiff::ColorType::CMYK(8), tiff::decoder::DecodingResult::U8(buf)) => {
                let rgb = cmyk8_to_rgb8(&buf[..(total * 4).min(buf.len())]);
                RawRadiograph::from_rgb8(width, height, rgb)
            }
            (tiff::ColorType::CMYKA(8), tiff::decoder::DecodingResult::U8(buf)) => {
                let mut cmyk = Vec::with_capacity(total * 4);
                for px in buf.chunks_exact(5).take(total) {
                    cmyk.extend_from_slice(&px[..4]);
                }
                let rgb = cmyk8_to_rgb8(&cmyk);
                RawRadiograph::from_rgb8(width, height, rgb)
            }
            (tiff::ColorType::YCbCr(8), tiff::decoder::DecodingResult::U8(buf)) => {
                let rgb = ycbcr8_to_rgb8(&buf[..(total * 3).min(buf.len())]);
                RawRadiograph::from_rgb8(width, height, rgb)
            }
            (tiff::ColorType::Multiband { num_samples, .. }, tiff::decoder::DecodingResult::U8(buf)) => {
                let ns = (num_samples as usize).max(1);
                let pixels: Vec<u16> = buf.chunks_exact(ns).take(total).map(|c| c[0] as u16).collect();
                RawRadiograph::from_u16(width, height, 8, pixels)
            }
            (tiff::ColorType::Multiband { num_samples, .. }, tiff::decoder::DecodingResult::U16(buf)) => {
                let ns = (num_samples as usize).max(1);
                let pixels: Vec<u16> = buf.chunks_exact(ns).take(total).map(|c| c[0]).collect();
                let bits = infer_bits_stored_16(&pixels);
                RawRadiograph::from_u16(width, height, bits, pixels)
            }
            (ct, _) => anyhow::bail!("unsupported TIFF color/sample layout: {ct:?}"),
        }
    })();

    if decode_res.is_ok() {
        return decode_res;
    }

    // Fallback 1: uncompressed 12-bit packed strips (3 bytes -> 2 pixels)
    if bits_per_sample == 12 && compression == 1 {
        if let (Some(offsets), Some(counts)) = (strip_offsets.as_deref(), strip_counts.as_deref()) {
            if let Ok(raw) = decode_uncompressed_12bit_tiff(bytes, width, height, photometric, offsets, counts) {
                return Ok(raw);
            }
        }
    }

    // Fallback 2: embedded JPEG stream inside legacy JPEG-in-TIFF (Compression = 6)
    if bytes.len() > 12 {
        for pos in 8..(bytes.len() - 3) {
            if bytes[pos] == 0xFF && bytes[pos + 1] == 0xD8 && bytes[pos + 2] == 0xFF {
                if let Ok(raw) = decode_jpeg_bytes(&bytes[pos..]) {
                    return Ok(raw);
                }
            }
        }
    }

    decode_res
}

impl RawRadiograph {
    pub fn from_u16(width: u32, height: u32, bits_stored: u16, pixels: Vec<u16>) -> Result<Self> {
        let expected = (width as usize) * (height as usize);
        if pixels.len() != expected {
            anyhow::bail!(
                "pixel buffer length {} does not match {}x{} ({})",
                pixels.len(),
                width,
                height,
                expected
            );
        }
        Ok(Self {
            width,
            height,
            bits_stored: bits_stored.clamp(8, 16),
            pixels,
            color_rgb: None,
        })
    }

    pub fn from_rgb8(width: u32, height: u32, rgb: Vec<u8>) -> Result<Self> {
        let expected = (width as usize) * (height as usize) * 3;
        if rgb.len() != expected {
            anyhow::bail!(
                "RGB buffer length {} does not match {}x{}x3 ({})",
                rgb.len(),
                width,
                height,
                expected
            );
        }
        let pixels = rgb8_to_luma_u16(&rgb);
        let color_rgb = if has_true_color_rgb8(&rgb) {
            Some(rgb)
        } else {
            None
        };
        Ok(Self {
            width,
            height,
            bits_stored: 8,
            pixels,
            color_rgb,
        })
    }

    pub fn from_dynamic_image(img: &DynamicImage) -> Self {
        match img {
            DynamicImage::ImageLuma16(gray16) => {
                let (w, h) = gray16.dimensions();
                let pixels = gray16.as_raw().clone();
                let bits_stored = infer_bits_stored_16(&pixels);
                Self {
                    width: w,
                    height: h,
                    bits_stored,
                    pixels,
                    color_rgb: None,
                }
            }
            DynamicImage::ImageLumaA16(la16) => {
                let (w, h) = la16.dimensions();
                let pixels: Vec<u16> = la16.as_raw().chunks_exact(2).map(|c| c[0]).collect();
                let bits_stored = infer_bits_stored_16(&pixels);
                Self {
                    width: w,
                    height: h,
                    bits_stored,
                    pixels,
                    color_rgb: None,
                }
            }
            DynamicImage::ImageLuma8(gray8) => {
                let (w, h) = gray8.dimensions();
                let pixels = gray8.as_raw().iter().map(|&v| v as u16).collect();
                Self {
                    width: w,
                    height: h,
                    bits_stored: 8,
                    pixels,
                    color_rgb: None,
                }
            }
            DynamicImage::ImageLumaA8(la8) => {
                let (w, h) = la8.dimensions();
                let pixels = la8.as_raw().chunks_exact(2).map(|c| c[0] as u16).collect();
                Self {
                    width: w,
                    height: h,
                    bits_stored: 8,
                    pixels,
                    color_rgb: None,
                }
            }
            DynamicImage::ImageRgb16(rgb16) => {
                let (w, h) = rgb16.dimensions();
                let raw = rgb16.as_raw();
                let is_mono = raw
                    .chunks_exact(3)
                    .all(|c| c[0].abs_diff(c[1]) <= 512 && c[1].abs_diff(c[2]) <= 512);
                if is_mono {
                    let pixels: Vec<u16> = raw
                        .chunks_exact(3)
                        .map(|c| ((c[0] as u32 + c[1] as u32 + c[2] as u32) / 3) as u16)
                        .collect();
                    let bits_stored = infer_bits_stored_16(&pixels);
                    Self {
                        width: w,
                        height: h,
                        bits_stored,
                        pixels,
                        color_rgb: None,
                    }
                } else {
                    let rgb8: Vec<u8> = raw.iter().map(|&v| (v >> 8) as u8).collect();
                    Self::from_rgb8(w, h, rgb8).expect("valid rgb16 conversion")
                }
            }
            DynamicImage::ImageRgba16(rgba16) => {
                let (w, h) = rgba16.dimensions();
                let raw = rgba16.as_raw();
                let is_mono = raw
                    .chunks_exact(4)
                    .all(|c| c[0].abs_diff(c[1]) <= 512 && c[1].abs_diff(c[2]) <= 512);
                if is_mono {
                    let pixels: Vec<u16> = raw
                        .chunks_exact(4)
                        .map(|c| ((c[0] as u32 + c[1] as u32 + c[2] as u32) / 3) as u16)
                        .collect();
                    let bits_stored = infer_bits_stored_16(&pixels);
                    Self {
                        width: w,
                        height: h,
                        bits_stored,
                        pixels,
                        color_rgb: None,
                    }
                } else {
                    let mut rgb8 = Vec::with_capacity((w as usize) * (h as usize) * 3);
                    for c in raw.chunks_exact(4) {
                        rgb8.push((c[0] >> 8) as u8);
                        rgb8.push((c[1] >> 8) as u8);
                        rgb8.push((c[2] >> 8) as u8);
                    }
                    Self::from_rgb8(w, h, rgb8).expect("valid rgba16 conversion")
                }
            }
            _ => {
                let rgb8 = img.to_rgb8();
                let (w, h) = rgb8.dimensions();
                Self::from_rgb8(w, h, rgb8.into_raw()).expect("valid rgb8 conversion")
            }
        }
    }

    pub fn load_from_bytes(bytes: &[u8]) -> Result<Self> {
        if bytes.starts_with(b"II*\0")
            || bytes.starts_with(b"MM\0*")
            || bytes.starts_with(b"II+\0")
            || bytes.starts_with(b"MM\0+")
        {
            return decode_tiff_bytes(bytes);
        }
        if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
            return decode_jpeg_bytes(bytes);
        }
        let img = image::load_from_memory(bytes)
            .context("unrecognized or unsupported image format")?;
        Ok(Self::from_dynamic_image(&img))
    }

    pub fn load_standard_image(path: impl AsRef<Path>) -> Result<Self> {
        let p = path.as_ref();
        let bytes = std::fs::read(p)
            .with_context(|| format!("failed to read image {}", p.display()))?;
        Self::load_from_bytes(&bytes)
            .with_context(|| format!("failed to decode image {}", p.display()))
    }

    pub fn default_window_level(&self) -> (f32, f32) {
        if self.color_rgb.is_some() {
            (127.5, 255.0)
        } else {
            self.auto_window_level()
        }
    }

    pub fn max_possible_value(&self) -> u16 {
        ((1u32 << self.bits_stored.clamp(8, 16)) - 1) as u16
    }

    /// Computes a 256-bin intensity histogram and `(min, max)` sample values.
    pub fn histogram_256(&self) -> ([u32; 256], u16, u16) {
        let mut bins = [0u32; 256];
        if self.pixels.is_empty() {
            return (bins, 0, 0);
        }
        let mut min_v = u16::MAX;
        let mut max_v = u16::MIN;
        for &p in &self.pixels {
            if p < min_v {
                min_v = p;
            }
            if p > max_v {
                max_v = p;
            }
        }
        let span = (max_v as f32 - min_v as f32).max(1.0);
        for &p in &self.pixels {
            let idx = (((p - min_v) as f32 / span) * 255.0).clamp(0.0, 255.0) as usize;
            bins[idx] += 1;
        }
        (bins, min_v, max_v)
    }

    /// Computes sensible default `(window_center, window_width)` using 1%-99% percentiles.
    pub fn auto_window_level(&self) -> (f32, f32) {
        if self.pixels.is_empty() {
            return (128.0, 255.0);
        }
        let (bins, min_v, max_v) = self.histogram_256();
        let total = self.pixels.len() as u32;
        let low_target = total / 100;
        let high_target = (total * 99) / 100;

        let mut acc = 0u32;
        let mut low_bin = 0usize;
        let mut high_bin = 255usize;
        for (i, &c) in bins.iter().enumerate() {
            acc += c;
            if acc >= low_target {
                low_bin = i;
                break;
            }
        }
        acc = 0;
        for (i, &c) in bins.iter().enumerate() {
            acc += c;
            if acc >= high_target {
                high_bin = i;
                break;
            }
        }
        let span = (max_v - min_v).max(1) as f32;
        let low_val = min_v as f32 + (low_bin as f32 / 255.0) * span;
        let high_val = min_v as f32 + (high_bin as f32 / 255.0) * span;
        let width = (high_val - low_val).max(4.0);
        let center = (low_val + high_val) * 0.5;
        (center, width)
    }

    /// Builds a 16-bit-safe LUT (`max_val + 1` entries) mapping raw values to `0..=255`.
    pub fn build_lut(&self, adj: &ImageAdjustments) -> Vec<u8> {
        let size = (self.max_possible_value() as usize) + 1;
        let mut lut = vec![0u8; size];
        let half_w = (adj.window_width.max(1.0)) * 0.5;
        let low = adj.window_center - half_w;
        let high = adj.window_center + half_w;
        let span = (high - low).max(1.0);
        let inv_gamma = 1.0 / adj.gamma.clamp(0.1, 5.0);

        for (i, out) in lut.iter_mut().enumerate() {
            let mut norm = ((i as f32) - low) / span;
            norm = norm.clamp(0.0, 1.0);
            // Apply contrast around 0.5 and brightness offset
            norm = (norm - 0.5) * adj.contrast + 0.5 + adj.brightness;
            norm = norm.clamp(0.0, 1.0);
            if (inv_gamma - 1.0).abs() > 1e-4 {
                norm = norm.powf(inv_gamma);
            }
            if adj.invert {
                norm = 1.0 - norm;
            }
            *out = (norm * 255.0).round().clamp(0.0, 255.0) as u8;
        }
        lut
    }

    /// Renders the radiograph or color photo into an RGBA8 buffer after LUT, optional sharpen, and orientation.
    pub fn render_rgba8(&self, adj: &ImageAdjustments) -> (u32, u32, Vec<u8>) {
        let lut = self.build_lut(adj);
        let w = self.width as usize;
        let h = self.height as usize;

        if let Some(ref rgb) = self.color_rgb {
            if rgb.len() == w * h * 3 {
                let mut mapped: Vec<u8> = rgb
                    .iter()
                    .map(|&b| lut[(b as usize).min(lut.len() - 1)])
                    .collect();
                if adj.sharpen > 0.01 && w >= 3 && h >= 3 {
                    mapped = apply_unsharp_rgb(&mapped, w, h, adj.sharpen);
                }
                let (out_w, out_h, oriented) =
                    apply_orientation_rgb(&mapped, w, h, adj.rotation_deg, adj.flip_h, adj.flip_v);
                let mut rgba = Vec::with_capacity(out_w * out_h * 4);
                for px in oriented.chunks_exact(3) {
                    rgba.push(px[0]);
                    rgba.push(px[1]);
                    rgba.push(px[2]);
                    rgba.push(255);
                }
                return (out_w as u32, out_h as u32, rgba);
            }
        }

        let mut gray = Vec::with_capacity(w * h);
        for &p in &self.pixels {
            let idx = (p as usize).min(lut.len() - 1);
            gray.push(lut[idx]);
        }

        if adj.sharpen > 0.01 && w >= 3 && h >= 3 {
            gray = apply_unsharp(&gray, w, h, adj.sharpen);
        }

        let (out_w, out_h, oriented) =
            apply_orientation(&gray, w, h, adj.rotation_deg, adj.flip_h, adj.flip_v);
        let mut rgba = Vec::with_capacity(out_w * out_h * 4);
        for g in oriented {
            rgba.push(g);
            rgba.push(g);
            rgba.push(g);
            rgba.push(255);
        }
        (out_w as u32, out_h as u32, rgba)
    }

    /// Exports the rendered radiograph as PNG/JPEG/TIFF, optionally burning overlays into the image.
    pub fn export_rendered(
        &self,
        out_path: impl AsRef<Path>,
        adj: &ImageAdjustments,
        overlays: &[OverlayItem],
        pixel_spacing_mm: Option<(f64, f64)>,
        magnification_factor: Option<f64>,
        embed_overlays: bool,
    ) -> Result<()> {
        self.export_rendered_with_pitch(
            out_path,
            adj,
            overlays,
            pixel_spacing_mm,
            0.03,
            magnification_factor,
            embed_overlays,
        )
    }

    /// Exports the rendered radiograph using the workstation's default sensor pitch for ruler burn-in.
    #[allow(clippy::too_many_arguments)]
    pub fn export_rendered_with_pitch(
        &self,
        out_path: impl AsRef<Path>,
        adj: &ImageAdjustments,
        overlays: &[OverlayItem],
        pixel_spacing_mm: Option<(f64, f64)>,
        default_mm_per_px: f64,
        magnification_factor: Option<f64>,
        embed_overlays: bool,
    ) -> Result<()> {
        let (w, h, rgba) = self.render_rgba8(adj);
        let mut img: RgbaImage = ImageBuffer::from_raw(w, h, rgba)
            .context("failed to assemble export image buffer")?;
        if embed_overlays && !overlays.is_empty() {
            burn_overlays_rgba(
                &mut img,
                overlays,
                pixel_spacing_mm,
                default_mm_per_px,
                magnification_factor,
            );
        }
        let ext = out_path
            .as_ref()
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        if ext == "jpg" || ext == "jpeg" {
            DynamicImage::ImageRgba8(img).to_rgb8().save(out_path.as_ref())?;
        } else {
            img.save(out_path.as_ref())?;
        }
        Ok(())
    }

    /// Saves a monochrome radiograph as an uncompressed 8-bit grayscale Palette TIFF (`.tig`),
    /// matching the standard format expected on legacy imaging shares (or RGB TIFF for color photos).
    pub fn save_tig_file(&self, path: impl AsRef<Path>, adj: &ImageAdjustments) -> Result<()> {
        if let Some(ref rgb) = self.color_rgb {
            if rgb.len() == (self.width as usize) * (self.height as usize) * 3 {
                let img: RgbImage = ImageBuffer::from_raw(self.width, self.height, rgb.clone())
                    .context("invalid RGB8 pixel buffer")?;
                img.save_with_format(path.as_ref(), image::ImageFormat::Tiff)
                    .with_context(|| format!("failed to save color .tig {}", path.as_ref().display()))?;
                return Ok(());
            }
        }
        let lut = self.build_lut(adj);
        let w = self.width;
        let h = self.height;
        let mut gray8 = Vec::with_capacity((w as usize) * (h as usize));
        for &p in &self.pixels {
            let idx = (p as usize).min(lut.len() - 1);
            gray8.push(lut[idx]);
        }
        let bytes = encode_grayscale_palette_tiff(w, h, &gray8);
        std::fs::write(path.as_ref(), &bytes)
            .with_context(|| format!("failed to write .tig {}", path.as_ref().display()))?;
        Ok(())
    }

    /// Saves raw 16-bit/8-bit PNG (or RGB8 PNG for true-color photos) into the local study archive.
    pub fn save_raw_png(&self, path: impl AsRef<Path>) -> Result<()> {
        if let Some(ref rgb) = self.color_rgb {
            if rgb.len() == (self.width as usize) * (self.height as usize) * 3 {
                let img: RgbImage = ImageBuffer::from_raw(self.width, self.height, rgb.clone())
                    .context("invalid RGB8 pixel buffer")?;
                img.save(path.as_ref())?;
                return Ok(());
            }
        }
        if self.bits_stored > 8 {
            let img: ImageBuffer<Luma<u16>, Vec<u16>> =
                ImageBuffer::from_raw(self.width, self.height, self.pixels.clone())
                    .context("invalid u16 pixel buffer")?;
            img.save(path.as_ref())?;
        } else {
            let bytes: Vec<u8> = self.pixels.iter().map(|&v| v.min(255) as u8).collect();
            let img: GrayImage =
                ImageBuffer::from_raw(self.width, self.height, bytes)
                    .context("invalid u8 pixel buffer")?;
            img.save(path.as_ref())?;
        }
        Ok(())
    }
}

/// Encodes an uncompressed 8-bit Little-Endian Palette TIFF (`PhotometricInterpretation = 3`,
/// grayscale `ColorMap` `r=g=b=k*256`) matching standard `.tig` radiographs on clinic servers.
fn encode_grayscale_palette_tiff(w: u32, h: u32, pixels: &[u8]) -> Vec<u8> {
    let mut buf = Vec::with_capacity(2048 + pixels.len());
    buf.extend_from_slice(b"II");
    buf.extend_from_slice(&42u16.to_le_bytes());
    buf.extend_from_slice(&8u32.to_le_bytes());

    let num_entries: u16 = 13;
    let ifd_size = 2 + (num_entries as usize) * 12 + 4;
    let xres_off = 8 + ifd_size;
    let yres_off = xres_off + 8;
    let cmap_off = yres_off + 8;
    let cmap_len = 768 * 2;
    let px_off = cmap_off + cmap_len;
    let px_len = pixels.len() as u32;

    let push_entry = |out: &mut Vec<u8>, tag: u16, ftype: u16, count: u32, val: u32| {
        out.extend_from_slice(&tag.to_le_bytes());
        out.extend_from_slice(&ftype.to_le_bytes());
        out.extend_from_slice(&count.to_le_bytes());
        out.extend_from_slice(&val.to_le_bytes());
    };

    buf.extend_from_slice(&num_entries.to_le_bytes());
    push_entry(&mut buf, 254, 4, 1, 0); // NewSubfileType = 0
    push_entry(&mut buf, 256, 4, 1, w); // ImageWidth
    push_entry(&mut buf, 257, 4, 1, h); // ImageLength
    push_entry(&mut buf, 258, 3, 1, 8); // BitsPerSample = 8
    push_entry(&mut buf, 259, 3, 1, 1); // Compression = None
    push_entry(&mut buf, 262, 3, 1, 3); // PhotometricInterpretation = RGBPalette
    push_entry(&mut buf, 273, 4, 1, px_off as u32); // StripOffsets
    push_entry(&mut buf, 277, 3, 1, 1); // SamplesPerPixel = 1
    push_entry(&mut buf, 278, 4, 1, h); // RowsPerStrip = h
    push_entry(&mut buf, 279, 4, 1, px_len); // StripByteCounts
    push_entry(&mut buf, 282, 5, 1, xres_off as u32); // XResolution
    push_entry(&mut buf, 283, 5, 1, yres_off as u32); // YResolution
    push_entry(&mut buf, 320, 3, 768, cmap_off as u32); // ColorMap
    buf.extend_from_slice(&0u32.to_le_bytes()); // Next IFD = 0

    // XResolution & YResolution (96/1)
    buf.extend_from_slice(&96u32.to_le_bytes());
    buf.extend_from_slice(&1u32.to_le_bytes());
    buf.extend_from_slice(&96u32.to_le_bytes());
    buf.extend_from_slice(&1u32.to_le_bytes());

    // Grayscale ColorMap (r, g, b planes, 256 u16 each)
    for _ch in 0..3 {
        for k in 0u16..256 {
            buf.extend_from_slice(&(k * 256).to_le_bytes());
        }
    }
    buf.extend_from_slice(pixels);
    buf
}

fn apply_unsharp(src: &[u8], w: usize, h: usize, amount: f32) -> Vec<u8> {
    let mut dst = src.to_vec();
    let k = amount.clamp(0.0, 2.5);
    for y in 1..(h - 1) {
        let row = y * w;
        for x in 1..(w - 1) {
            let idx = row + x;
            let blur = (src[idx - w - 1] as i32
                + src[idx - w] as i32
                + src[idx - w + 1] as i32
                + src[idx - 1] as i32
                + src[idx] as i32
                + src[idx + 1] as i32
                + src[idx + w - 1] as i32
                + src[idx + w] as i32
                + src[idx + w + 1] as i32) as f32
                / 9.0;
            let val = src[idx] as f32 + k * (src[idx] as f32 - blur);
            dst[idx] = val.round().clamp(0.0, 255.0) as u8;
        }
    }
    dst
}

fn apply_unsharp_rgb(src: &[u8], w: usize, h: usize, amount: f32) -> Vec<u8> {
    let mut dst = src.to_vec();
    let k = amount.clamp(0.0, 2.5);
    let stride = w * 3;
    for y in 1..(h - 1) {
        for x in 1..(w - 1) {
            let base = y * stride + x * 3;
            for c in 0..3 {
                let idx = base + c;
                let blur = (src[idx - stride - 3] as i32
                    + src[idx - stride] as i32
                    + src[idx - stride + 3] as i32
                    + src[idx - 3] as i32
                    + src[idx] as i32
                    + src[idx + 3] as i32
                    + src[idx + stride - 3] as i32
                    + src[idx + stride] as i32
                    + src[idx + stride + 3] as i32) as f32
                    / 9.0;
                let val = src[idx] as f32 + k * (src[idx] as f32 - blur);
                dst[idx] = val.round().clamp(0.0, 255.0) as u8;
            }
        }
    }
    dst
}

fn apply_orientation(
    src: &[u8],
    w: usize,
    h: usize,
    rotation_deg: u16,
    flip_h: bool,
    flip_v: bool,
) -> (usize, usize, Vec<u8>) {
    let rot = (rotation_deg / 90) % 4;
    let (out_w, out_h) = if rot % 2 == 1 { (h, w) } else { (w, h) };
    let mut out = vec![0u8; out_w * out_h];

    for y in 0..h {
        for x in 0..w {
            let sx = if flip_h { w - 1 - x } else { x };
            let sy = if flip_v { h - 1 - y } else { y };
            let (dx, dy) = match rot {
                0 => (sx, sy),
                1 => (h - 1 - sy, sx),
                2 => (w - 1 - sx, h - 1 - sy),
                _ => (sy, w - 1 - sx),
            };
            out[dy * out_w + dx] = src[y * w + x];
        }
    }
    (out_w, out_h, out)
}

fn apply_orientation_rgb(
    src: &[u8],
    w: usize,
    h: usize,
    rotation_deg: u16,
    flip_h: bool,
    flip_v: bool,
) -> (usize, usize, Vec<u8>) {
    let rot = (rotation_deg / 90) % 4;
    let (out_w, out_h) = if rot % 2 == 1 { (h, w) } else { (w, h) };
    let mut out = vec![0u8; out_w * out_h * 3];

    for y in 0..h {
        for x in 0..w {
            let sx = if flip_h { w - 1 - x } else { x };
            let sy = if flip_v { h - 1 - y } else { y };
            let (dx, dy) = match rot {
                0 => (sx, sy),
                1 => (h - 1 - sy, sx),
                2 => (w - 1 - sx, h - 1 - sy),
                _ => (sy, w - 1 - sx),
            };
            let s_off = (y * w + x) * 3;
            let d_off = (dy * out_w + dx) * 3;
            out[d_off..d_off + 3].copy_from_slice(&src[s_off..s_off + 3]);
        }
    }
    (out_w, out_h, out)
}

fn burn_overlays_rgba(
    img: &mut RgbaImage,
    overlays: &[OverlayItem],
    pixel_spacing_mm: Option<(f64, f64)>,
    default_mm_per_px: f64,
    magnification_factor: Option<f64>,
) {
    let min_dim = img.width().min(img.height());
    let stroke = ((min_dim as f32) / 360.0).round().clamp(2.0, 5.0) as i32;
    let font_scale = ((min_dim as f32) / 380.0).round().clamp(2.0, 5.0) as i32;
    let halo_col = Rgba([0, 0, 0, 220]);

    for item in overlays {
        match item {
            OverlayItem::Ruler { p1, p2, color, .. } => {
                let col = Rgba(*color);
                draw_thick_line(img, *p1, *p2, halo_col, stroke + 2);
                draw_thick_line(img, *p1, *p2, col, stroke);
                draw_disc(img, *p1, stroke + 4, halo_col);
                draw_disc(img, *p2, stroke + 4, halo_col);
                draw_disc(img, *p1, stroke + 2, col);
                draw_disc(img, *p2, stroke + 2, col);
                let label = format_distance_short(
                    *p1,
                    *p2,
                    pixel_spacing_mm,
                    default_mm_per_px,
                    magnification_factor,
                );
                let (_tw, th) = measure_bitmap_text(&label, font_scale);
                let pad_y = font_scale + 2;
                let pill_h = (th + pad_y * 2) as f32;
                let mid_x = (p1[0] + p2[0]) * 0.5;
                let top_line_y = p1[1].min(p2[1]).min((p1[1] + p2[1]) * 0.5);
                let mut label_y = top_line_y - pill_h - (stroke as f32) - 8.0;
                if label_y < 4.0 {
                    label_y = p1[1].max(p2[1]) + (stroke as f32) + 8.0;
                }
                draw_label_pill(img, [mid_x, label_y], &label, col, font_scale, true);
            }
            OverlayItem::Angle {
                p1,
                vertex,
                p2,
                color,
                ..
            } => {
                let col = Rgba(*color);
                draw_thick_line(img, *vertex, *p1, halo_col, stroke + 2);
                draw_thick_line(img, *vertex, *p2, halo_col, stroke + 2);
                draw_thick_line(img, *vertex, *p1, col, stroke);
                draw_thick_line(img, *vertex, *p2, col, stroke);
                draw_disc(img, *vertex, stroke + 4, halo_col);
                draw_disc(img, *vertex, stroke + 2, col);
                let deg = angle_degrees(*p1, *vertex, *p2);
                let label = format!("{:.1}°", deg);
                let pos = [vertex[0] + 12.0, vertex[1] - (font_scale * 7) as f32 - 14.0];
                draw_label_pill(img, pos, &label, col, font_scale, false);
            }
            OverlayItem::CobbAngle {
                line1_a,
                line1_b,
                line2_a,
                line2_b,
                color,
                ..
            } => {
                let col = Rgba(*color);
                draw_thick_line(img, *line1_a, *line1_b, halo_col, stroke + 2);
                draw_thick_line(img, *line2_a, *line2_b, halo_col, stroke + 2);
                draw_thick_line(img, *line1_a, *line1_b, col, stroke);
                draw_thick_line(img, *line2_a, *line2_b, col, stroke);
                let deg = cobb_angle_degrees(*line1_a, *line1_b, *line2_a, *line2_b);
                let label = format!("Cobb {:.1}°", deg);
                let mid = [
                    (line1_b[0] + line2_b[0]) * 0.5 + 8.0,
                    (line1_b[1] + line2_b[1]) * 0.5,
                ];
                draw_label_pill(img, mid, &label, col, font_scale, false);
            }
            OverlayItem::TextNote {
                pos, text, color, ..
            } => {
                draw_label_pill(img, *pos, text, Rgba(*color), font_scale, false);
            }
            OverlayItem::LateralityStamp {
                pos, label, color, ..
            } => {
                let col = Rgba(*color);
                let stamp_scale = (font_scale + 1).clamp(2, 7);
                let (tw, th) = measure_bitmap_text(label, stamp_scale);
                let pad = stamp_scale * 3;
                let x0 = (pos[0].round() as i32) - (tw / 2) - pad;
                let y0 = (pos[1].round() as i32) - (th / 2) - pad;
                let x1 = x0 + tw + pad * 2;
                let y1 = y0 + th + pad * 2;
                blend_rect(img, x0, y0, x1, y1, Rgba([0, 0, 0, 200]));
                draw_rect_border(img, x0, y0, x1, y1, col, stroke.max(1));
                draw_bitmap_text(img, x0 + pad, y0 + pad, label, col, stamp_scale);
            }
            OverlayItem::MaskRect { min, max, .. } => {
                let x0 = (min[0].min(max[0]).max(0.0) as u32).min(img.width());
                let x1 = (min[0].max(max[0]).max(0.0) as u32).min(img.width());
                let y0 = (min[1].min(max[1]).max(0.0) as u32).min(img.height());
                let y1 = (min[1].max(max[1]).max(0.0) as u32).min(img.height());
                for y in y0..y1 {
                    for x in x0..x1 {
                        img.put_pixel(x, y, Rgba([0, 0, 0, 255]));
                    }
                }
            }
        }
    }
}

fn draw_thick_line(img: &mut RgbaImage, p1: [f32; 2], p2: [f32; 2], color: Rgba<u8>, radius: i32) {
    let steps = ((p2[0] - p1[0]).abs().max((p2[1] - p1[1]).abs()) as i32).max(1);
    let w = img.width() as i32;
    let h = img.height() as i32;
    let r = (radius - 1).max(0);
    for i in 0..=steps {
        let t = i as f32 / steps as f32;
        let cx = (p1[0] + (p2[0] - p1[0]) * t).round() as i32;
        let cy = (p1[1] + (p2[1] - p1[1]) * t).round() as i32;
        for dy in -r..=r {
            for dx in -r..=r {
                let x = cx + dx;
                let y = cy + dy;
                if x >= 0 && x < w && y >= 0 && y < h {
                    img.put_pixel(x as u32, y as u32, color);
                }
            }
        }
    }
}

fn draw_disc(img: &mut RgbaImage, center: [f32; 2], radius: i32, color: Rgba<u8>) {
    let cx = center[0].round() as i32;
    let cy = center[1].round() as i32;
    let w = img.width() as i32;
    let h = img.height() as i32;
    let r2 = radius * radius;
    for dy in -radius..=radius {
        for dx in -radius..=radius {
            if dx * dx + dy * dy <= r2 {
                let x = cx + dx;
                let y = cy + dy;
                if x >= 0 && x < w && y >= 0 && y < h {
                    img.put_pixel(x as u32, y as u32, color);
                }
            }
        }
    }
}

fn blend_pixel(img: &mut RgbaImage, x: i32, y: i32, color: Rgba<u8>) {
    if x < 0 || y < 0 || x >= img.width() as i32 || y >= img.height() as i32 {
        return;
    }
    let dst = img.get_pixel(x as u32, y as u32);
    let a = color[3] as f32 / 255.0;
    let inv = 1.0 - a;
    let out = Rgba([
        (color[0] as f32 * a + dst[0] as f32 * inv).round().clamp(0.0, 255.0) as u8,
        (color[1] as f32 * a + dst[1] as f32 * inv).round().clamp(0.0, 255.0) as u8,
        (color[2] as f32 * a + dst[2] as f32 * inv).round().clamp(0.0, 255.0) as u8,
        255,
    ]);
    img.put_pixel(x as u32, y as u32, out);
}

fn blend_rect(img: &mut RgbaImage, x0: i32, y0: i32, x1: i32, y1: i32, color: Rgba<u8>) {
    let min_x = x0.max(0);
    let min_y = y0.max(0);
    let max_x = x1.min(img.width() as i32);
    let max_y = y1.min(img.height() as i32);
    for y in min_y..max_y {
        for x in min_x..max_x {
            blend_pixel(img, x, y, color);
        }
    }
}

fn draw_rect_border(
    img: &mut RgbaImage,
    x0: i32,
    y0: i32,
    x1: i32,
    y1: i32,
    color: Rgba<u8>,
    thickness: i32,
) {
    let t = thickness.max(1);
    for y in y0..(y0 + t) {
        for x in x0..x1 {
            blend_pixel(img, x, y, color);
        }
    }
    for y in (y1 - t)..y1 {
        for x in x0..x1 {
            blend_pixel(img, x, y, color);
        }
    }
    for y in y0..y1 {
        for x in x0..(x0 + t) {
            blend_pixel(img, x, y, color);
        }
        for x in (x1 - t)..x1 {
            blend_pixel(img, x, y, color);
        }
    }
}

fn draw_label_pill(
    img: &mut RgbaImage,
    pos: [f32; 2],
    text: &str,
    color: Rgba<u8>,
    scale: i32,
    centered: bool,
) {
    if text.is_empty() {
        return;
    }
    let (tw, th) = measure_bitmap_text(text, scale);
    let pad_x = scale * 2 + 2;
    let pad_y = scale + 2;
    let mut x0 = pos[0].round() as i32;
    if centered {
        x0 -= (tw + pad_x * 2) / 2;
    }
    let mut y0 = pos[1].round() as i32;
    let max_w = img.width() as i32;
    let max_h = img.height() as i32;
    x0 = x0.clamp(2, (max_w - tw - pad_x * 2 - 2).max(2));
    y0 = y0.clamp(2, (max_h - th - pad_y * 2 - 2).max(2));
    blend_rect(
        img,
        x0,
        y0,
        x0 + tw + pad_x * 2,
        y0 + th + pad_y * 2,
        Rgba([0, 0, 0, 200]),
    );
    draw_bitmap_text(img, x0 + pad_x, y0 + pad_y, text, color, scale);
}

fn measure_bitmap_text(text: &str, scale: i32) -> (i32, i32) {
    let mut max_w = 0i32;
    let mut lines = 1i32;
    let mut cur_chars = 0i32;
    for ch in text.chars() {
        if ch == '\n' {
            max_w = max_w.max(cur_chars * 6 * scale - scale);
            cur_chars = 0;
            lines += 1;
        } else {
            cur_chars += 1;
        }
    }
    max_w = max_w.max((cur_chars * 6 * scale - scale).max(0));
    let h = lines * 7 * scale + (lines - 1) * 2 * scale;
    (max_w, h)
}

fn draw_bitmap_text(img: &mut RgbaImage, start_x: i32, start_y: i32, text: &str, color: Rgba<u8>, scale: i32) {
    let mut x = start_x;
    let mut y = start_y;
    for ch in text.chars() {
        if ch == '\n' {
            x = start_x;
            y += 9 * scale;
            continue;
        }
        let glyph = glyph_5x7(ch);
        for (row_idx, &bits) in glyph.iter().enumerate() {
            for col_idx in 0..5 {
                if (bits & (1 << (4 - col_idx))) != 0 {
                    for sy in 0..scale {
                        for sx in 0..scale {
                            let px = x + (col_idx as i32) * scale + sx;
                            let py = y + (row_idx as i32) * scale + sy;
                            if px >= 0 && py >= 0 && px < img.width() as i32 && py < img.height() as i32 {
                                img.put_pixel(px as u32, py as u32, color);
                            }
                        }
                    }
                }
            }
        }
        x += 6 * scale;
    }
}

/// Crisp embedded 5×7 bitmap glyphs for measurement labels and annotations (zero external font deps).
fn glyph_5x7(ch: char) -> [u8; 7] {
    match ch.to_ascii_uppercase() {
        '0' => [0x0E, 0x11, 0x13, 0x15, 0x19, 0x11, 0x0E],
        '1' => [0x04, 0x0C, 0x04, 0x04, 0x04, 0x04, 0x0E],
        '2' => [0x0E, 0x11, 0x01, 0x02, 0x04, 0x08, 0x1F],
        '3' => [0x1F, 0x02, 0x04, 0x02, 0x01, 0x11, 0x0E],
        '4' => [0x02, 0x06, 0x0A, 0x12, 0x1F, 0x02, 0x02],
        '5' => [0x1F, 0x10, 0x1E, 0x01, 0x01, 0x11, 0x0E],
        '6' => [0x06, 0x08, 0x10, 0x1E, 0x11, 0x11, 0x0E],
        '7' => [0x1F, 0x01, 0x02, 0x04, 0x08, 0x08, 0x08],
        '8' => [0x0E, 0x11, 0x11, 0x0E, 0x11, 0x11, 0x0E],
        '9' => [0x0E, 0x11, 0x11, 0x0F, 0x01, 0x02, 0x0C],
        'A' => [0x0E, 0x11, 0x11, 0x1F, 0x11, 0x11, 0x11],
        'B' => [0x1E, 0x11, 0x11, 0x1E, 0x11, 0x11, 0x1E],
        'C' => [0x0E, 0x11, 0x10, 0x10, 0x10, 0x11, 0x0E],
        'D' => [0x1C, 0x12, 0x11, 0x11, 0x11, 0x12, 0x1C],
        'E' => [0x1F, 0x10, 0x10, 0x1E, 0x10, 0x10, 0x1F],
        'F' => [0x1F, 0x10, 0x10, 0x1E, 0x10, 0x10, 0x10],
        'G' => [0x0E, 0x11, 0x10, 0x17, 0x11, 0x11, 0x0F],
        'H' => [0x11, 0x11, 0x11, 0x1F, 0x11, 0x11, 0x11],
        'I' => [0x0E, 0x04, 0x04, 0x04, 0x04, 0x04, 0x0E],
        'J' => [0x07, 0x02, 0x02, 0x02, 0x02, 0x12, 0x0C],
        'K' => [0x11, 0x12, 0x14, 0x18, 0x14, 0x12, 0x11],
        'L' => [0x10, 0x10, 0x10, 0x10, 0x10, 0x10, 0x1F],
        'M' => [0x11, 0x1B, 0x15, 0x15, 0x11, 0x11, 0x11],
        'N' => [0x11, 0x11, 0x19, 0x15, 0x13, 0x11, 0x11],
        'O' => [0x0E, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0E],
        'P' => [0x1E, 0x11, 0x11, 0x1E, 0x10, 0x10, 0x10],
        'Q' => [0x0E, 0x11, 0x11, 0x11, 0x15, 0x12, 0x0D],
        'R' => [0x1E, 0x11, 0x11, 0x1E, 0x14, 0x12, 0x11],
        'S' => [0x0F, 0x10, 0x10, 0x0E, 0x01, 0x01, 0x1E],
        'T' => [0x1F, 0x04, 0x04, 0x04, 0x04, 0x04, 0x04],
        'U' => [0x11, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0E],
        'V' => [0x11, 0x11, 0x11, 0x11, 0x11, 0x0A, 0x04],
        'W' => [0x11, 0x11, 0x11, 0x15, 0x15, 0x1B, 0x11],
        'X' => [0x11, 0x11, 0x0A, 0x04, 0x0A, 0x11, 0x11],
        'Y' => [0x11, 0x11, 0x0A, 0x04, 0x04, 0x04, 0x04],
        'Z' => [0x1F, 0x01, 0x02, 0x04, 0x08, 0x10, 0x1F],
        '.' => [0x00, 0x00, 0x00, 0x00, 0x00, 0x0C, 0x0C],
        ',' => [0x00, 0x00, 0x00, 0x00, 0x0C, 0x04, 0x08],
        ':' => [0x00, 0x0C, 0x0C, 0x00, 0x0C, 0x0C, 0x00],
        '-' => [0x00, 0x00, 0x00, 0x1F, 0x00, 0x00, 0x00],
        '+' => [0x00, 0x04, 0x04, 0x1F, 0x04, 0x04, 0x00],
        '/' => [0x01, 0x02, 0x02, 0x04, 0x08, 0x08, 0x10],
        '(' => [0x02, 0x04, 0x08, 0x08, 0x08, 0x04, 0x02],
        ')' => [0x08, 0x04, 0x02, 0x02, 0x02, 0x04, 0x08],
        '#' => [0x0A, 0x0A, 0x1F, 0x0A, 0x1F, 0x0A, 0x0A],
        '°' => [0x06, 0x09, 0x09, 0x06, 0x00, 0x00, 0x00],
        '!' => [0x04, 0x04, 0x04, 0x04, 0x04, 0x00, 0x04],
        '?' => [0x0E, 0x11, 0x01, 0x02, 0x04, 0x00, 0x04],
        '%' => [0x19, 0x1A, 0x02, 0x04, 0x08, 0x0B, 0x13],
        '=' => [0x00, 0x00, 0x1F, 0x00, 0x1F, 0x00, 0x00],
        _ => [0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn build_palette_tiff_bytes(w: u32, h: u32, strip_pixels: &[u8]) -> Vec<u8> {
        let mut buf = Vec::new();
        // Little-endian classic TIFF header (8 bytes)
        buf.extend_from_slice(b"II");
        buf.extend_from_slice(&42u16.to_le_bytes());
        buf.extend_from_slice(&8u32.to_le_bytes());

        // 12 IFD entries -> 2 + 12*12 + 4 = 150 bytes (at offset 8..158)
        let num_entries: u16 = 12;
        let ifd_size = 2 + (num_entries as usize) * 12 + 4;
        let cmap_offset = 8 + ifd_size;
        let cmap_len = 768 * 2;
        let strips_offset = cmap_offset + cmap_len;
        let strip_off_arr_size = 8; // 2 u32 offsets
        let strip_cnt_arr_size = 8; // 2 u32 byte counts
        let pixel_data_offset = strips_offset + strip_off_arr_size + strip_cnt_arr_size;
        let rows_per_strip = h / 2;
        let half = (w * rows_per_strip) as usize;
        let s0_off = pixel_data_offset as u32;
        let s1_off = (pixel_data_offset + half) as u32;

        let push_entry = |out: &mut Vec<u8>, tag: u16, ftype: u16, count: u32, val: u32| {
            out.extend_from_slice(&tag.to_le_bytes());
            out.extend_from_slice(&ftype.to_le_bytes());
            out.extend_from_slice(&count.to_le_bytes());
            out.extend_from_slice(&val.to_le_bytes());
        };

        buf.extend_from_slice(&num_entries.to_le_bytes());
        push_entry(&mut buf, 256, 4, 1, w); // ImageWidth
        push_entry(&mut buf, 257, 4, 1, h); // ImageLength
        push_entry(&mut buf, 258, 3, 1, 8); // BitsPerSample
        push_entry(&mut buf, 259, 3, 1, 1); // Compression = None
        push_entry(&mut buf, 262, 3, 1, 3); // PhotometricInterpretation = RGBPalette
        push_entry(&mut buf, 273, 4, 2, strips_offset as u32); // StripOffsets
        push_entry(&mut buf, 277, 3, 1, 1); // SamplesPerPixel
        push_entry(&mut buf, 278, 4, 1, rows_per_strip); // RowsPerStrip
        push_entry(&mut buf, 279, 4, 2, (strips_offset + strip_off_arr_size) as u32); // StripByteCounts
        push_entry(&mut buf, 284, 3, 1, 1); // PlanarConfiguration = Chunky
        push_entry(&mut buf, 305, 2, 1, 0); // Placeholder ASCII NUL (empty)
        push_entry(&mut buf, 320, 3, 768, cmap_offset as u32); // ColorMap
        buf.extend_from_slice(&0u32.to_le_bytes()); // next IFD = 0

        // Grayscale ColorMap: r[k]=g[k]=b[k]=k*256
        for _ch in 0..3 {
            for k in 0u16..256 {
                buf.extend_from_slice(&(k * 256).to_le_bytes());
            }
        }
        buf.extend_from_slice(&s0_off.to_le_bytes());
        buf.extend_from_slice(&s1_off.to_le_bytes());
        buf.extend_from_slice(&(half as u32).to_le_bytes());
        buf.extend_from_slice(&(half as u32).to_le_bytes());
        buf.extend_from_slice(strip_pixels);
        buf
    }

    #[test]
    fn test_lut_invert_and_window() {
        let raw = RawRadiograph::from_u16(2, 2, 12, vec![0, 2048, 4095, 1024]).unwrap();
        let mut adj = ImageAdjustments {
            window_center: 2048.0,
            window_width: 4095.0,
            ..Default::default()
        };
        let (_, _, rgba) = raw.render_rgba8(&adj);
        assert_eq!(rgba[0], 0);
        assert!(rgba[8] >= 254);

        adj.invert = true;
        let (_, _, inv_rgba) = raw.render_rgba8(&adj);
        assert_eq!(inv_rgba[0], 255);
    }

    #[test]
    fn test_load_standard_image_magic_bytes_uid_extension() {
        let path = std::env::temp_dir().join(format!(
            "tv_core_magic_{}.998877",
            uuid::Uuid::new_v4()
        ));
        let mut gray = GrayImage::new(2, 2);
        gray.put_pixel(0, 0, Luma([10]));
        gray.put_pixel(1, 0, Luma([100]));
        gray.put_pixel(0, 1, Luma([200]));
        gray.put_pixel(1, 1, Luma([250]));
        gray.save_with_format(&path, image::ImageFormat::Png).unwrap();

        let loaded = RawRadiograph::load_standard_image(&path).unwrap();
        assert_eq!(loaded.width, 2);
        assert_eq!(loaded.height, 2);
        assert_eq!(loaded.bits_stored, 8);
        assert_eq!(loaded.pixels, vec![10, 100, 200, 250]);

        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn test_load_palette_tiff_tig() {
        let path = std::env::temp_dir().join(format!(
            "img_{}.tig",
            uuid::Uuid::new_v4().simple()
        ));
        let px: Vec<u8> = vec![0, 32, 64, 96, 128, 160, 192, 255];
        let tiff_bytes = build_palette_tiff_bytes(4, 2, &px);
        std::fs::write(&path, &tiff_bytes).unwrap();

        let loaded = RawRadiograph::load_standard_image(&path).unwrap();
        assert_eq!(loaded.width, 4);
        assert_eq!(loaded.height, 2);
        assert_eq!(loaded.bits_stored, 8);
        assert!(loaded.color_rgb.is_none());
        assert_eq!(loaded.pixels, vec![0, 32, 64, 96, 128, 160, 192, 255]);

        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn test_load_true_color_rgb_tig_and_render() {
        let path = std::env::temp_dir().join(format!(
            "img_color_{}.tig",
            uuid::Uuid::new_v4().simple()
        ));
        let mut img = RgbImage::new(2, 2);
        img.put_pixel(0, 0, image::Rgb([220, 40, 20]));
        img.put_pixel(1, 0, image::Rgb([30, 200, 50]));
        img.put_pixel(0, 1, image::Rgb([20, 60, 230]));
        img.put_pixel(1, 1, image::Rgb([180, 180, 180]));
        img.save_with_format(&path, image::ImageFormat::Tiff).unwrap();

        let loaded = RawRadiograph::load_standard_image(&path).unwrap();
        assert!(loaded.color_rgb.is_some());
        assert_eq!(loaded.default_window_level(), (127.5, 255.0));

        let adj = ImageAdjustments {
            window_center: 127.5,
            window_width: 255.0,
            ..Default::default()
        };
        let (_, _, rgba) = loaded.render_rgba8(&adj);
        assert!(rgba[0] > 200 && rgba[1] < 60 && rgba[2] < 40);
        assert!(rgba[4] < 50 && rgba[5] > 180 && rgba[6] < 70);

        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn test_load_16bit_tiff_tig_infers_12bit_depth() {
        let path = std::env::temp_dir().join(format!(
            "img_12bit_{}.tig",
            uuid::Uuid::new_v4().simple()
        ));
        let img: ImageBuffer<Luma<u16>, Vec<u16>> =
            ImageBuffer::from_raw(2, 2, vec![0, 1024, 2048, 4095]).unwrap();
        img.save_with_format(&path, image::ImageFormat::Tiff).unwrap();

        let loaded = RawRadiograph::load_standard_image(&path).unwrap();
        assert_eq!(loaded.width, 2);
        assert_eq!(loaded.height, 2);
        assert_eq!(loaded.bits_stored, 12);
        assert_eq!(loaded.pixels, vec![0, 1024, 2048, 4095]);

        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn test_export_rendered_burns_ruler_measurement_text() {
        let raw = RawRadiograph::from_u16(400, 300, 8, vec![20u16; 400 * 300]).unwrap();
        let adj = ImageAdjustments {
            window_center: 127.5,
            window_width: 255.0,
            ..Default::default()
        };
        let overlays = vec![OverlayItem::Ruler {
            id: uuid::Uuid::new_v4(),
            p1: [100.0, 150.0],
            p2: [300.0, 150.0],
            color: [0, 255, 180, 255],
        }];
        let out_path = std::env::temp_dir().join(format!(
            "tsi_export_ruler_{}.png",
            uuid::Uuid::new_v4().simple()
        ));
        raw.export_rendered_with_pitch(&out_path, &adj, &overlays, Some((0.05, 0.05)), 0.03, None, true)
            .unwrap();

        let exported = image::open(&out_path).unwrap().to_rgba8();
        let _ = std::fs::remove_file(&out_path);

        // Verify ruler measurement label pixels above y=150 (midpoint around x=200, y=128..142) were drawn in green-cyan
        let mut label_hits = 0usize;
        for y in 120..146 {
            for x in 150..250 {
                let p = exported.get_pixel(x, y);
                if p[1] > 180 && p[2] > 120 && p[0] < 80 {
                    label_hits += 1;
                }
            }
        }
        assert!(label_hits > 20, "expected burned-in ruler text pixels, got {label_hits}");
    }

    #[test]
    fn test_save_tig_file_palette_tiff_roundtrip() {
        let raw = RawRadiograph::from_u16(4, 2, 12, vec![0, 512, 1024, 1536, 2048, 2560, 3072, 4095])
            .unwrap();
        let adj = ImageAdjustments {
            window_center: 2047.5,
            window_width: 4095.0,
            ..Default::default()
        };
        let path = std::env::temp_dir().join(format!(
            "img_save_{}.tig",
            uuid::Uuid::new_v4().simple()
        ));
        raw.save_tig_file(&path, &adj).unwrap();
        let reloaded = RawRadiograph::load_standard_image(&path).unwrap();
        let _ = std::fs::remove_file(&path);
        assert_eq!(reloaded.width, 4);
        assert_eq!(reloaded.height, 2);
        assert_eq!(reloaded.bits_stored, 8);
        assert!(reloaded.color_rgb.is_none());
        assert_eq!(reloaded.pixels[0], 0);
        assert_eq!(reloaded.pixels[7], 255);
    }
}
