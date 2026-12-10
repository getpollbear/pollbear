//! The smallest PNG writer that works: the pixels are stored as they are,
//! not compressed. The self-test uses it on Windows to save pictures of the
//! card, where no encoder comes with the bindings this crate already uses.

/// An image of `width` by `height` pixels as the bytes of a PNG file. `rgb`
/// holds three bytes a pixel, rows from the top.
pub(crate) fn encode_rgb(width: u32, height: u32, rgb: &[u8]) -> Vec<u8> {
    let row = width as usize * 3;
    // Every row starts with its filter type, which is none.
    let mut raw = Vec::with_capacity((row + 1) * height as usize);
    for line in rgb.chunks_exact(row.max(1)).take(height as usize) {
        raw.push(0);
        raw.extend_from_slice(line);
    }

    // A zlib stream made of stored blocks, which hold 65535 bytes at most.
    let mut data = vec![0x78, 0x01];
    let mut blocks = raw.chunks(0xFFFF).peekable();
    if blocks.peek().is_none() {
        data.extend_from_slice(&[1, 0, 0, 0xFF, 0xFF]);
    }
    while let Some(block) = blocks.next() {
        let length = block.len() as u16;
        data.push(u8::from(blocks.peek().is_none()));
        data.extend_from_slice(&length.to_le_bytes());
        data.extend_from_slice(&(!length).to_le_bytes());
        data.extend_from_slice(block);
    }
    data.extend_from_slice(&adler32(&raw).to_be_bytes());

    let mut header = Vec::with_capacity(13);
    header.extend_from_slice(&width.to_be_bytes());
    header.extend_from_slice(&height.to_be_bytes());
    // Eight bits a channel, red green blue, and nothing else out of the
    // ordinary.
    header.extend_from_slice(&[8, 2, 0, 0, 0]);

    let mut png = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
    chunk(&mut png, b"IHDR", &header);
    chunk(&mut png, b"IDAT", &data);
    chunk(&mut png, b"IEND", &[]);
    png
}

/// Add one chunk: its length, its name, what it holds, and a checksum of
/// the last two.
fn chunk(png: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
    png.extend_from_slice(&(data.len() as u32).to_be_bytes());
    let start = png.len();
    png.extend_from_slice(kind);
    png.extend_from_slice(data);
    let checksum = crc32(&png[start..]);
    png.extend_from_slice(&checksum.to_be_bytes());
}

fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = !0u32;
    for byte in bytes {
        crc ^= u32::from(*byte);
        for _ in 0..8 {
            crc = if crc & 1 == 1 {
                (crc >> 1) ^ 0xEDB8_8320
            } else {
                crc >> 1
            };
        }
    }
    !crc
}

fn adler32(bytes: &[u8]) -> u32 {
    let (mut a, mut b) = (1u32, 0u32);
    for byte in bytes {
        a = (a + u32::from(*byte)) % 65_521;
        b = (b + a) % 65_521;
    }
    b << 16 | a
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_checksums_match_their_published_examples() {
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
        assert_eq!(crc32(b""), 0);
        assert_eq!(adler32(b"Wikipedia"), 0x11E6_0398);
        assert_eq!(adler32(b""), 1);
    }

    /// The chunks of a PNG: name and contents, with each checksum checked.
    fn chunks(png: &[u8]) -> Vec<(String, Vec<u8>)> {
        assert_eq!(&png[..8], [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]);
        let mut found = Vec::new();
        let mut at = 8;
        while at < png.len() {
            let length = u32::from_be_bytes(png[at..at + 4].try_into().unwrap()) as usize;
            let body = &png[at + 4..at + 8 + length];
            let stored =
                u32::from_be_bytes(png[at + 8 + length..at + 12 + length].try_into().unwrap());
            assert_eq!(crc32(body), stored);
            found.push((
                String::from_utf8(body[..4].to_vec()).unwrap(),
                body[4..].to_vec(),
            ));
            at += 12 + length;
        }
        found
    }

    /// Undo the zlib wrapping of stored blocks.
    fn unstore(data: &[u8]) -> Vec<u8> {
        assert_eq!(&data[..2], [0x78, 0x01]);
        let mut raw = Vec::new();
        let mut at = 2;
        loop {
            let last = data[at] == 1;
            let length = u16::from_le_bytes([data[at + 1], data[at + 2]]);
            let check = u16::from_le_bytes([data[at + 3], data[at + 4]]);
            assert_eq!(check, !length);
            raw.extend_from_slice(&data[at + 5..at + 5 + length as usize]);
            at += 5 + length as usize;
            if last {
                break;
            }
        }
        assert_eq!(data[at..], adler32(&raw).to_be_bytes());
        raw
    }

    #[test]
    fn a_small_picture_holds_its_size_and_every_pixel() {
        // Two by two: red, green, blue, white.
        let rgb = [255, 0, 0, 0, 255, 0, 0, 0, 255, 255, 255, 255];
        let found = chunks(&encode_rgb(2, 2, &rgb));
        let names: Vec<&str> = found.iter().map(|(name, _)| name.as_str()).collect();
        assert_eq!(names, ["IHDR", "IDAT", "IEND"]);
        assert_eq!(found[0].1, [0, 0, 0, 2, 0, 0, 0, 2, 8, 2, 0, 0, 0]);
        assert_eq!(
            unstore(&found[1].1),
            [0, 255, 0, 0, 0, 255, 0, 0, 0, 0, 255, 255, 255, 255]
        );
        assert!(found[2].1.is_empty());
    }

    #[test]
    fn a_picture_too_big_for_one_block_is_split() {
        // A card at twice the size: well over 65535 bytes.
        let (width, height) = (600u32, 232u32);
        let rgb: Vec<u8> = (0..width * height * 3).map(|i| (i % 251) as u8).collect();
        let found = chunks(&encode_rgb(width, height, &rgb));
        let raw = unstore(&found[1].1);
        assert_eq!(raw.len(), (width as usize * 3 + 1) * height as usize);
        // Every row is there, behind its filter byte.
        for (index, row) in raw.chunks(width as usize * 3 + 1).enumerate() {
            assert_eq!(row[0], 0);
            let start = index * width as usize * 3;
            assert_eq!(row[1..], rgb[start..start + width as usize * 3]);
        }
    }
}
