use qrcode::{Color, QrCode};

/// Generates an RGBA8 QR code image buffer with a 2-module white quiet zone.
/// Returns `(width, height, rgba_bytes)`.
pub fn render_qr_rgba(data: &str, scale: u32) -> Option<(u32, u32, Vec<u8>)> {
    let trimmed = data.trim();
    if trimmed.is_empty() {
        return None;
    }
    let code = QrCode::new(trimmed.as_bytes()).ok()?;
    let modules = code.width() as u32;
    let quiet = 2u32;
    let total_modules = modules + quiet * 2;
    let scale = scale.max(2);
    let size = total_modules * scale;
    let mut buf = vec![255u8; (size * size * 4) as usize];

    for my in 0..modules {
        for mx in 0..modules {
            if code[(mx as usize, my as usize)] == Color::Dark {
                let x0 = (mx + quiet) * scale;
                let y0 = (my + quiet) * scale;
                for dy in 0..scale {
                    let row = ((y0 + dy) * size) as usize;
                    for dx in 0..scale {
                        let idx = (row + (x0 + dx) as usize) * 4;
                        buf[idx] = 20;
                        buf[idx + 1] = 23;
                        buf[idx + 2] = 31;
                        buf[idx + 3] = 255;
                    }
                }
            }
        }
    }

    Some((size, size, buf))
}
