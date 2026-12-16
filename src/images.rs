//! Container, type and dimension checks shared by all upload paths.
// Only declare a browser preview candidate for an allowlisted raster header,
// bounded dimensions and a matching MIME. This is not a malware scanner and
// does not attempt to decode user content in the Hub.
fn jpeg_dimensions(data: &[u8]) -> Option<(u32, u32)> {
    if !data.starts_with(&[255, 216]) {
        return None;
    }
    let mut rest = &data[2..];
    let mut frame = None;
    while rest.len() >= 4 && rest[0] == 255 {
        if rest[1] == 255 {
            rest = &rest[1..];
            continue;
        }
        let tag = rest[1];
        let len = u16::from_be_bytes([rest[2], rest[3]]) as usize;
        if len < 2 || len + 2 > rest.len() {
            return None;
        }
        if matches!(tag,0xc0..=0xc3|0xc5..=0xc7|0xc9..=0xcb|0xcd..=0xcf) {
            if frame.is_some() || len < 8 {
                return None;
            }
            let h = u16::from_be_bytes([rest[5], rest[6]]);
            let w = u16::from_be_bytes([rest[7], rest[8]]);
            frame = Some((w.into(), h.into()));
        }
        if tag == 0xda {
            return frame.filter(|_| len >= 6 && rest.len() > len + 4);
        }
        rest = &rest[2 + len..];
    }
    None
}

// VP8X stores the canvas size, not the dimensions of its contained bitstream.
// Check each intrinsic frame against the same limit for automatically displayed images.
fn webp_frame(chunk: &[u8]) -> Option<(u32, u32)> {
    let le16 = |n: usize| u16::from_le_bytes([chunk[n], chunk[n + 1]]) as u32;
    match chunk.get(..4)? {
        b"VP8L" if chunk.len() >= 13 && chunk[8] == 0x2f => {
            let bits = u32::from_le_bytes(chunk[9..13].try_into().ok()?);
            Some(((bits & 0x3fff) + 1, ((bits >> 14) & 0x3fff) + 1))
        }
        b"VP8 " if chunk.len() >= 18 && &chunk[11..14] == b"\x9d\x01\x2a" => {
            Some((le16(14) & 0x3fff, le16(16) & 0x3fff))
        }
        _ => None,
    }
}

fn inspect_head(bytes: &[u8], size: usize, max_edge: u32) -> Option<(&'static str, (u32, u32))> {
    let bounded = |kind, (w, h): (u32, u32)| {
        ((1..=max_edge).contains(&w)
            && (1..=max_edge).contains(&h)
            && u64::from(w) * u64::from(h) <= 24_000_000)
            .then_some((kind, (w, h)))
    };
    let le16 = |n: usize| u16::from_le_bytes([bytes[n], bytes[n + 1]]) as u32;
    let le24 = |n: usize| le16(n) + ((bytes[n + 2] as u32) << 16);
    let be32 = |n: usize| u32::from_be_bytes([bytes[n], bytes[n + 1], bytes[n + 2], bytes[n + 3]]);
    if bytes.len() >= 45 && bytes.starts_with(b"\x89PNG\r\n\x1a\n\x00\x00\x00\x0dIHDR") {
        return bounded("image/png", (be32(16), be32(20)));
    }
    if bytes.len() >= 14 && (bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a")) {
        return bounded("image/gif", (le16(6), le16(8)));
    }
    if let Some(size) = jpeg_dimensions(bytes) {
        return bounded("image/jpeg", size);
    }
    if bytes.len() >= 25
        && &bytes[..4] == b"RIFF"
        && &bytes[8..12] == b"WEBP"
        && u32::from_le_bytes(bytes[4..8].try_into().ok()?) as usize == size - 8
    {
        let size = match &bytes[12..16] {
            b"VP8X" if bytes.len() >= 30 => (le24(24) + 1, le24(27) + 1),
            _ => webp_frame(&bytes[12..])?,
        };
        return bounded("image/webp", size);
    }
    None
}

pub(super) fn raster_head(bytes: &[u8], size: usize) -> Option<&'static str> {
    inspect_head(bytes, size, 8192).map(|(mime, _)| mime)
}

pub(super) fn raster_end(mime: &str, suffix: &[u8]) -> bool {
    match mime {
        "image/jpeg" => suffix.ends_with(&[255, 217]),
        "image/gif" => suffix.ends_with(&[0x3b]),
        "image/png" => suffix.ends_with(b"\x00\x00\x00\x00IEND\xae\x42\x60\x82"),
        "image/webp" => true,
        _ => false,
    }
}

fn inspect(bytes: &[u8], max_edge: u32) -> Option<(&'static str, (u32, u32))> {
    inspect_head(bytes, bytes.len(), max_edge).filter(|(mime, _)| raster_end(mime, bytes))
}

pub(super) fn raster(bytes: &[u8], max_edge: u32) -> Option<&'static str> {
    inspect(bytes, max_edge).map(|(mime, _)| mime)
}

// Avatars and thumbnails load automatically. Unlike opt-in previews, require a single still
// frame. Check the container without allocating a decoder on a free Worker.
fn still_png(mut chunks: &[u8]) -> bool {
    let mut pixels = false;
    while chunks.len() >= 12 {
        let size = u32::from_be_bytes(chunks[..4].try_into().unwrap()) as usize;
        if size > chunks.len() - 12 {
            return false;
        }
        match &chunks[4..8] {
            b"acTL" | b"fcTL" | b"fdAT" | b"IHDR" => return false,
            b"IDAT" => pixels |= size > 0,
            b"IEND" => return pixels && chunks.len() == 12,
            _ => (),
        }
        chunks = &chunks[size + 12..];
    }
    false
}

fn still_webp(mut chunks: &[u8], canvas: (u32, u32)) -> bool {
    let mut pixels = false;
    let mut first = true;
    while chunks.len() >= 8 {
        let size = u32::from_le_bytes(chunks[4..8].try_into().unwrap()) as usize;
        if size > chunks.len() - 8 {
            return false;
        }
        let end = 8 + size + (size & 1);
        if end > chunks.len() {
            return false;
        }
        match &chunks[..4] {
            b"ANIM" | b"ANMF" => return false,
            b"VP8X" if !first || size != 10 || chunks[8] & 2 != 0 => return false,
            b"VP8 " | b"VP8L" => {
                if pixels || webp_frame(&chunks[..8 + size]) != Some(canvas) {
                    return false;
                }
                pixels = true;
            }
            _ => (),
        }
        first = false;
        chunks = &chunks[end..];
    }
    pixels && chunks.is_empty()
}

pub(super) fn still(data: &[u8], mime: &str, max_edge: u32) -> Option<(u32, u32)> {
    let (kind, size) = inspect(data, max_edge)?;
    if kind != mime {
        return None;
    }
    let valid = match kind {
        "image/png" => still_png(&data[33..]),
        "image/webp" => still_webp(&data[12..], size),
        "image/jpeg" => true,
        _ => false,
    };
    valid.then_some(size)
}
