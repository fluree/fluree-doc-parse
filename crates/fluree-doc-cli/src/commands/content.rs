//! What a batch counts a document's content at before reading it: the
//! input of the memory each document is admitted at
//! ([`convert`](super::convert)'s `job_need`). Read from a few bytes of the
//! file, in memory that does not grow with it: the estimate is made before
//! the document has any room.

use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

/// A document's content, as far as a look at its file tells.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Content {
    /// A file read as it is stored: a PDF, an HTML page, an e-mail.
    Stored,
    /// A zip container (DOCX, XLSX, PPTX, ODF, EPUB), whose parts say they
    /// inflate to this many bytes in all.
    Unzipped(u64),
    /// An image of this many pixels.
    Pixels(u64),
    /// A zip container whose parts cannot be counted from its directory: a
    /// ZIP64 archive, more entries than [`MAX_ENTRIES`], a directory that
    /// does not read. Counted at the whole budget.
    Unknown,
}

/// The most entries of a zip directory counted. A container with more is
/// [`Content::Unknown`]: a document's own reader refuses far fewer.
pub(crate) const MAX_ENTRIES: u64 = 1 << 20;

/// The bytes of an image's start its header is looked for in: a JPEG's
/// size comes after its EXIF block, at most 64 KiB.
const HEADER_BYTES: u64 = 256 << 10;

/// What `path` holds, by its first bytes: a zip container's directory, an
/// image's header. A file that does not open is [`Content::Stored`]: it
/// fails on its own when it is read.
pub(crate) fn content_of(path: &Path) -> Content {
    let Ok(mut file) = std::fs::File::open(path) else {
        return Content::Stored;
    };
    let mut head = Vec::new();
    if (&mut file)
        .take(HEADER_BYTES)
        .read_to_end(&mut head)
        .is_err()
    {
        return Content::Stored;
    }
    if head.starts_with(b"PK\x03\x04") {
        return unzipped(&mut file).map_or(Content::Unknown, Content::Unzipped);
    }
    match fluree_doc_image::header(&head) {
        Ok(h) => Content::Pixels(u64::from(h.width) * u64::from(h.height)),
        Err(_) => Content::Stored,
    }
}

/// The bytes a zip archive's entries say they inflate to, read from its
/// central directory one entry at a time. `None` for an archive it does not
/// count: ZIP64, past [`MAX_ENTRIES`], or not read.
fn unzipped(file: &mut (impl Read + Seek)) -> Option<u64> {
    // The end of central directory record: 22 bytes, then a comment of at
    // most 64 KiB.
    let len = file.seek(SeekFrom::End(0)).ok()?;
    let tail_len = len.min(22 + 0xFFFF);
    file.seek(SeekFrom::Start(len - tail_len)).ok()?;
    let mut tail = vec![0; usize::try_from(tail_len).ok()?];
    file.read_exact(&mut tail).ok()?;
    let at = (0..tail.len().saturating_sub(21))
        .rev()
        .find(|&i| tail[i..].starts_with(b"PK\x05\x06"))?;
    let eocd = &tail[at..];
    let u16_at = |b: &[u8], i: usize| u64::from(u16::from_le_bytes([b[i], b[i + 1]]));
    let u32_at =
        |b: &[u8], i: usize| u64::from(u32::from_le_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]]));
    let entries = u16_at(eocd, 10);
    let offset = u32_at(eocd, 16);
    // ZIP64 marks its counts and offsets with all ones.
    if entries == 0xFFFF || offset == 0xFFFF_FFFF || entries > MAX_ENTRIES {
        return None;
    }
    file.seek(SeekFrom::Start(offset)).ok()?;
    let mut dir = std::io::BufReader::new(file);
    let mut total = 0u64;
    let mut record = [0u8; 46];
    for _ in 0..entries {
        dir.read_exact(&mut record).ok()?;
        if !record.starts_with(b"PK\x01\x02") {
            return None;
        }
        let size = u32_at(&record, 24);
        if size == 0xFFFF_FFFF {
            return None;
        }
        total = total.saturating_add(size);
        let skip = u16_at(&record, 28) + u16_at(&record, 30) + u16_at(&record, 32);
        std::io::copy(&mut (&mut dir).take(skip), &mut std::io::sink()).ok()?;
    }
    Some(total)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn scratch(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("fdoc-content-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir.join(name)
    }

    #[test]
    fn a_zip_container_is_counted_at_what_its_parts_inflate_to() {
        let path = scratch("parts.docx");
        let mut z = zip::ZipWriter::new(std::fs::File::create(&path).unwrap());
        let deflated = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated);
        z.start_file("word/document.xml", deflated).unwrap();
        z.write_all(&vec![b'a'; 3_000_000]).unwrap();
        z.start_file("word/styles.xml", deflated).unwrap();
        z.write_all(&vec![b'b'; 500_000]).unwrap();
        z.set_comment("a comment the end record is found past")
            .unwrap();
        z.finish().unwrap();
        assert!(std::fs::metadata(&path).unwrap().len() < 100_000);
        assert_eq!(content_of(&path), Content::Unzipped(3_500_000));
    }

    #[test]
    fn a_zip_whose_directory_does_not_read_is_not_counted() {
        let path = scratch("cut.xlsx");
        let mut z = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        z.start_file("a.xml", zip::write::SimpleFileOptions::default())
            .unwrap();
        z.write_all(b"<a/>").unwrap();
        let bytes = z.finish().unwrap().into_inner();
        // The directory's first record broken: its signature lost.
        let dir = bytes.windows(4).position(|w| w == b"PK\x01\x02").unwrap();
        let mut broken = bytes.clone();
        broken[dir] = b'X';
        std::fs::write(&path, &broken).unwrap();
        assert_eq!(content_of(&path), Content::Unknown);
        // Cut before its end record: none found.
        std::fs::write(&path, &bytes[..bytes.len() - 10]).unwrap();
        assert_eq!(content_of(&path), Content::Unknown);
    }

    #[test]
    fn an_image_is_counted_at_its_pixels_and_anything_else_as_stored() {
        let path = scratch("wide.png");
        let mut png = std::io::Cursor::new(Vec::new());
        image::GrayImage::new(3000, 2)
            .write_to(&mut png, image::ImageFormat::Png)
            .unwrap();
        std::fs::write(&path, png.into_inner()).unwrap();
        assert_eq!(content_of(&path), Content::Pixels(6000));
        let pdf = scratch("a.pdf");
        std::fs::write(&pdf, b"%PDF-1.7\n%%EOF\n").unwrap();
        assert_eq!(content_of(&pdf), Content::Stored);
        assert_eq!(content_of(&scratch("missing.html")), Content::Stored);
    }
}
