// SPDX-FileCopyrightText: 2026 Rinaldi Widianto
// SPDX-License-Identifier: AGPL-3.0-only

//! The `.artim` container: a fixed header followed by the flat ROM image.
//!
//! ```text
//! offset  size  field
//!      0     8  magic, the ASCII bytes "ARTISAIM"
//!      8     2  format version, 1 for now          (big-endian)
//!     10     4  image length in bytes              (big-endian)
//!     14    32  SHA3-256 of the image bytes
//!     46     N  the image itself, exactly as `customasm` emitted it
//! ```
//!
//! The length covers the image only, so it is `file_len - HEADER_LEN` and never
//! becomes self-referential: a header that counted itself would have to be hashed
//! before its own length was known.
//!
//! Two decisions worth seeing before they harden:
//!
//! The numeric fields are **big-endian**, unlike everything ArtISA executes. This
//! is a container format read by a loader, not an instruction stream, and it is
//! what makes a hexdump readable: version 1 shows up as `00 01` and a 0x1234-byte
//! image as `00 00 12 34`. Flipping it later is a two-line change in `pack` and in
//! the loader, but every `.artim` file written before the flip becomes invalid, so
//! flip it now or not at all.
//!
//! `HEADER_LEN` is 46, so the image starts at a byte offset that is **not** a
//! multiple of 4 -- ArtISA fetches 4 bytes at a time and traps on `addr & 3 != 0`.
//! That is harmless as long as the loader copies the image to ROM offset 0, which
//! is what `Memory::new` does; it would stop being harmless the day something
//! executes an image in place at its file offset. If that ever matters, pad the
//! header to 48 and say so in this comment.

use sha3::{Digest, Sha3_256};
use thiserror::Error;

/// The first eight bytes of every `.artim` file.
pub const MAGIC: [u8; 8] = *b"ARTISAIM";

/// Container format version, independent of the crate version and of the ISA.
pub const VERSION: u16 = 1;

/// Length of a SHA3-256 digest in bytes.
pub const DIGEST_LEN: usize = 32;

/// `MAGIC` + version + length + digest.
pub const HEADER_LEN: usize = MAGIC.len() + size_of::<u16>() + size_of::<u32>() + DIGEST_LEN;

/// Why an image could not be packed.
#[derive(Debug, Error)]
pub enum PackError {
    #[error(
        "image is {0} bytes, which does not fit the 32-bit length field \
         (ROM is 64 MiB, so this should be unreachable)"
    )]
    TooLarge(usize),
}

/// Wraps a flat ROM image in an `.artim` header and returns the whole file.
///
/// The digest covers `image` alone; the header is not hashed, so the checksum
/// never depends on itself and can be verified before anything is trusted.
pub fn pack(image: &[u8]) -> Result<Vec<u8>, PackError> {
    let length = u32::try_from(image.len()).map_err(|_| PackError::TooLarge(image.len()))?;

    let mut out = Vec::with_capacity(HEADER_LEN + image.len());
    out.extend_from_slice(&MAGIC);
    out.extend_from_slice(&VERSION.to_be_bytes());
    out.extend_from_slice(&length.to_be_bytes());
    out.extend_from_slice(&Sha3_256::digest(image));
    out.extend_from_slice(image);

    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    const IMAGE: &[u8] = b"\x01\x00\x00\x0e\xff\x00\x00\xff";

    #[test]
    fn layout_is_magic_version_length_digest_image() {
        let packed = pack(IMAGE).unwrap();

        assert_eq!(packed.len(), HEADER_LEN + IMAGE.len());
        assert_eq!(&packed[0..8], b"ARTISAIM");
        assert_eq!(&packed[8..10], &[0x00, 0x01]);
        assert_eq!(&packed[10..14], &[0x00, 0x00, 0x00, 0x08]);
        assert_eq!(&packed[HEADER_LEN..], IMAGE);
    }

    #[test]
    fn digest_covers_the_image_and_matches_sha3_256() {
        let packed = pack(IMAGE).unwrap();
        let digest = Sha3_256::digest(IMAGE);

        assert_eq!(&packed[14..46], digest.as_slice());
        assert_eq!(digest.len(), DIGEST_LEN);
    }

    #[test]
    fn digest_changes_with_the_image() {
        let a = pack(IMAGE).unwrap();
        let b = pack(b"\x01\x00\x00\x0e\xff\x00\x00\xfe").unwrap();

        assert_ne!(&a[14..46], &b[14..46]);
    }

    #[test]
    fn version_is_one() {
        assert_eq!(VERSION, 1);
        assert_eq!(HEADER_LEN, 46);
    }
}
