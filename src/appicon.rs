//! The app icon (`assets/icon.ico`), decoded for the window and the tray.

const ICO: &[u8] = include_bytes!("../assets/icon.ico");

/// RGBA pixels of the icon entry closest to `size` px: the smallest at least
/// that big, else the largest. `None` if the file holds no usable PNG entry.
pub fn rgba(size: u32) -> Option<(Vec<u8>, u32, u32)> {
    let u16_at = |o: usize| ICO.get(o..o + 2).map(|b| u16::from_le_bytes([b[0], b[1]]));
    let u32_at = |o: usize| ICO.get(o..o + 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]));

    let count = u16_at(4)? as usize;
    let mut entries: Vec<(u32, usize, usize)> = (0..count)
        .filter_map(|i| {
            let e = 6 + 16 * i;
            let w = match *ICO.get(e)? {
                0 => 256,
                w => w as u32,
            };
            Some((w, u32_at(e + 12)? as usize, u32_at(e + 8)? as usize))
        })
        .collect();
    entries.sort_by_key(|e| e.0);
    let (_, off, len) = entries
        .iter()
        .find(|e| e.0 >= size)
        .or(entries.last())
        .copied()?;
    decode_png(ICO.get(off..off + len)?)
}

fn decode_png(bytes: &[u8]) -> Option<(Vec<u8>, u32, u32)> {
    let mut dec = png::Decoder::new(std::io::Cursor::new(bytes));
    dec.set_transformations(png::Transformations::normalize_to_color8());
    let mut reader = dec.read_info().ok()?;
    let mut buf = vec![0; reader.output_buffer_size()?];
    let info = reader.next_frame(&mut buf).ok()?;
    let px = &buf[..info.buffer_size()];
    let rgba = match info.color_type {
        png::ColorType::Rgba => px.to_vec(),
        png::ColorType::Rgb => px.chunks_exact(3).flat_map(|p| [p[0], p[1], p[2], 255]).collect(),
        png::ColorType::GrayscaleAlpha => px.chunks_exact(2).flat_map(|p| [p[0], p[0], p[0], p[1]]).collect(),
        png::ColorType::Grayscale => px.iter().flat_map(|&g| [g, g, g, 255]).collect(),
        png::ColorType::Indexed => return None,
    };
    Some((rgba, info.width, info.height))
}

/// Paint a red dot in the bottom-right corner: the tray's "muted" badge.
pub fn add_muted_badge(rgba: &mut [u8], w: u32, h: u32) {
    let r = w as f32 * 0.22;
    let (cx, cy) = (w as f32 - r - 0.5, h as f32 - r - 0.5);
    for y in 0..h {
        for x in 0..w {
            let d = ((x as f32 - cx).powi(2) + (y as f32 - cy).powi(2)).sqrt();
            let i = ((y * w + x) * 4) as usize;
            if d <= r {
                rgba[i..i + 4].copy_from_slice(&[224, 60, 60, 255]);
            } else if d <= r + w as f32 * 0.06 {
                // thin dark ring so the dot reads on any icon colour
                rgba[i..i + 4].copy_from_slice(&[20, 20, 20, 255]);
            }
        }
    }
}
