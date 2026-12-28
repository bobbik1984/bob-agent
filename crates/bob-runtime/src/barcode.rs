//! Pure-Rust QR / Aztec / PDF417 / Barcode decoder & IATA BCBP boarding pass parser.
//!
//! Ported and upgraded from legacy `bob-agent` (`barcode.rs`) so Main Chat,
//! Ticket Wallet, `bob-node` (Linux), Windows Desktop, and Android APK all share
//! identical bit-exact QR/barcode decoding without any external native libraries.

use base64::Engine;
use image::{DynamicImage, GenericImageView, GrayImage};
use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct BarcodeResult {
    pub data: String,
    pub format: String,
    pub points: Vec<(f32, f32)>,
    pub bcbp_info: Option<BoardingPassInfo>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct BoardingPassInfo {
    pub passenger_name: String,
    pub pnr: String,
    pub origin: String,
    pub destination: String,
    pub carrier: String,
    pub flight_number: String,
    pub date: String,
    pub seat: String,
}

fn try_decode_gray(gray: &GrayImage) -> Option<BarcodeResult> {
    let width = gray.width();
    let height = gray.height();
    if width < 16 || height < 16 {
        return None;
    }
    let raw = gray.as_raw();

    // Strategy 1: Standard TryHarder on raw luma.
    let mut hints = rxing::DecodeHints::default();
    hints.TryHarder = Some(true);
    if let Ok(result) =
        rxing::helpers::detect_in_luma_with_hints(raw.clone(), width, height, None, &mut hints)
    {
        return Some(build_barcode_result(result));
    }

    // Strategy 2: Filtered luma (more tolerant on screenshots & camera photos).
    let mut hints2 = rxing::DecodeHints::default();
    hints2.TryHarder = Some(true);
    if let Ok(result) = rxing::helpers::detect_in_luma_filtered_with_hints(
        raw.clone(),
        width,
        height,
        None,
        &mut hints2,
    ) {
        return Some(build_barcode_result(result));
    }

    // Strategy 3: Inverted luma (handles dark-mode QR cards with light modules on dark bg).
    let inverted: Vec<u8> = raw.iter().map(|&px| 255u8.saturating_sub(px)).collect();
    let mut hints3 = rxing::DecodeHints::default();
    hints3.TryHarder = Some(true);
    if let Ok(result) =
        rxing::helpers::detect_in_luma_with_hints(inverted, width, height, None, &mut hints3)
    {
        return Some(build_barcode_result(result));
    }

    None
}

fn decode_dynamic_image(img: &DynamicImage) -> Result<BarcodeResult, String> {
    let gray = img.to_luma8();
    if let Some(res) = try_decode_gray(&gray) {
        return Ok(res);
    }

    // Strategy 4: Multi-region crops for full phone boarding-pass screenshots where the QR
    // occupies a smaller sub-card (bottom half, center square, middle band, top half).
    let (w, h) = img.dimensions();
    if w >= 120 && h >= 120 {
        let crops: [(u32, u32, u32, u32); 4] = [
            (0, h / 3, w, h - h / 3),
            (0, h / 2, w, h - h / 2),
            (w / 6, h / 6, (w * 2) / 3, (h * 2) / 3),
            (0, 0, w, h / 2),
        ];
        for (cx, cy, cw, ch) in crops {
            if cw < 32 || ch < 32 {
                continue;
            }
            let sub = img.crop_imm(cx, cy, cw, ch).to_luma8();
            if let Some(mut res) = try_decode_gray(&sub) {
                for pt in &mut res.points {
                    pt.0 += cx as f32;
                    pt.1 += cy as f32;
                }
                return Ok(res);
            }
        }
    }

    Err("NO_BARCODE_OR_QR_FOUND".to_string())
}

pub fn decode_barcode_from_base64(base64_or_data_url: &str) -> Result<BarcodeResult, String> {
    let trimmed = base64_or_data_url.trim();
    let pure_b64 = if let Some(rest) = trimmed.strip_prefix("data:") {
        rest.split_once(";base64,")
            .map(|(_, b)| b.trim())
            .unwrap_or(trimmed)
    } else {
        trimmed
    };
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(pure_b64)
        .map_err(|e| format!("BASE64_DECODE_ERROR: {e}"))?;
    let img =
        image::load_from_memory(&bytes).map_err(|e| format!("IMAGE_DECODE_ERROR: {e}"))?;
    decode_dynamic_image(&img)
}

pub fn decode_barcode_from_path(image_path: &Path) -> Result<BarcodeResult, String> {
    let img = image::open(image_path).map_err(|e| format!("IMAGE_OPEN_ERROR: {e}"))?;
    decode_dynamic_image(&img)
}

fn build_barcode_result(result: rxing::RXingResult) -> BarcodeResult {
    let format_str = format!("{:?}", result.getBarcodeFormat()).to_lowercase();
    let data = result.getText().to_string();
    let bcbp_info = if matches!(format_str.as_str(), "pdf_417" | "aztec" | "qr_code") {
        parse_bcbp(&data)
    } else {
        None
    };
    let points = result
        .getRXingResultPoints()
        .iter()
        .map(|p| (p.x, p.y))
        .collect();

    BarcodeResult {
        data,
        format: format_str,
        points,
        bcbp_info,
    }
}

/// Parses standard IATA Resolution 792 Bar Coded Boarding Pass (BCBP) strings.
pub fn parse_bcbp(raw: &str) -> Option<BoardingPassInfo> {
    let chars: Vec<char> = raw.chars().collect();
    if chars.len() < 58 || chars[0] != 'M' {
        return None;
    }
    let slice = |start: usize, len: usize| -> String {
        chars
            .iter()
            .skip(start)
            .take(len)
            .collect::<String>()
            .trim()
            .to_string()
    };
    let origin = slice(30, 3);
    let destination = slice(33, 3);
    if !origin.chars().all(|c| c.is_ascii_uppercase())
        || !destination.chars().all(|c| c.is_ascii_uppercase())
    {
        return None;
    }
    Some(BoardingPassInfo {
        passenger_name: slice(2, 20),
        pnr: slice(23, 7),
        origin,
        destination,
        carrier: slice(36, 3),
        flight_number: slice(39, 5),
        date: slice(44, 3),
        seat: slice(48, 4),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{ImageFormat, Luma};
    use rxing::Writer;
    use std::io::Cursor;

    #[test]
    fn roundtrip_decodes_qr_and_parses_iata_bcbp() {
        let payload = "M1HE/WEI              EABCDEF SZXTSNMF 8366 363Y014A0042 100";
        let writer = rxing::qrcode::QRCodeWriter::default();
        let matrix = writer
            .encode(payload, &rxing::BarcodeFormat::QR_CODE, 280, 280)
            .expect("encode qr matrix");

        let mut gray = GrayImage::new(matrix.width(), matrix.height());
        for y in 0..matrix.height() {
            for x in 0..matrix.width() {
                let px = if matrix.get(x, y) { 0u8 } else { 255u8 };
                gray.put_pixel(x, y, Luma([px]));
            }
        }
        let mut png_bytes = Vec::new();
        DynamicImage::ImageLuma8(gray)
            .write_to(&mut Cursor::new(&mut png_bytes), ImageFormat::Png)
            .expect("encode png");
        let b64 = base64::engine::general_purpose::STANDARD.encode(&png_bytes);

        let decoded = decode_barcode_from_base64(&b64).expect("decode qr from base64");
        assert_eq!(decoded.format, "qr_code");
        assert_eq!(decoded.data, payload);
        let bcbp = decoded.bcbp_info.expect("parsed IATA BCBP info");
        assert_eq!(bcbp.passenger_name, "HE/WEI");
        assert_eq!(bcbp.origin, "SZX");
        assert_eq!(bcbp.destination, "TSN");
        assert_eq!(bcbp.carrier, "MF");
        assert_eq!(bcbp.flight_number, "8366");
        assert_eq!(bcbp.seat, "014A");
    }

    #[test]
    fn roundtrip_decodes_url_qr_code() {
        let payload = "https://bobbik.org/boarding/MF8366?ticket=731-2325771545";
        let writer = rxing::qrcode::QRCodeWriter::default();
        let matrix = writer
            .encode(payload, &rxing::BarcodeFormat::QR_CODE, 260, 260)
            .expect("encode url qr");
        let mut gray = GrayImage::new(matrix.width(), matrix.height());
        for y in 0..matrix.height() {
            for x in 0..matrix.width() {
                let px = if matrix.get(x, y) { 0u8 } else { 255u8 };
                gray.put_pixel(x, y, Luma([px]));
            }
        }
        let mut png_bytes = Vec::new();
        DynamicImage::ImageLuma8(gray)
            .write_to(&mut Cursor::new(&mut png_bytes), ImageFormat::Png)
            .expect("encode png");
        let b64 = base64::engine::general_purpose::STANDARD.encode(&png_bytes);

        let decoded = decode_barcode_from_base64(&b64).expect("decode url qr");
        assert_eq!(decoded.data, payload);
        assert!(decoded.bcbp_info.is_none());
    }
}
