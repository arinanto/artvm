// SPDX-FileCopyrightText: 2026 Rinaldi Widianto
// SPDX-License-Identifier: AGPL-3.0-only

//! The `.artim` container: a fixed header followed by the flat ROM image.
//!
//! ```text
//! offset  size  field
//!      0     8  magic, the ASCII bytes "ARTISAIM"
//!      8     2  format version, 3                  (big-endian)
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
//! what makes a hexdump readable: version 3 shows up as `00 03` and a 0x1234-byte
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

/// Container format version, independent of the crate version, but an
/// ISA-breaking change bumps it.
pub const VERSION: u16 = 3;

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

/// Why a file could not be accepted as an `.artim` image.
///
/// Every variant means the file is not something this build can run, and the
/// order they are checked in is the order the loader reports them: cheap
/// structural checks first, the hash last.
#[derive(Debug, Error, PartialEq)]
pub enum LoadError {
    #[error("file is {len} bytes, shorter than the {HEADER_LEN}-byte header")]
    Truncated { len: usize },

    #[error("not an .artim image: the first 8 bytes are not \"ARTISAIM\"")]
    BadMagic,

    #[error("unsupported image format version {found}; this build reads version {VERSION}")]
    UnsupportedVersion { found: u16 },

    #[error("header declares a {declared}-byte image, but {actual} bytes follow the header")]
    LengthMismatch { declared: usize, actual: usize },

    #[error("image digest does not match the SHA3-256 in the header; the file is corrupt")]
    DigestMismatch,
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

/// Validates an `.artim` file and returns the flat ROM image inside it.
///
/// The inverse of [`pack`], and deliberately zero-copy: the returned slice
/// borrows the caller's buffer, which is already a `Vec<u8>` from `fs::read`,
/// so a loaded image costs one allocation rather than two. `Memory::new` copies
/// it into ROM at offset 0 anyway, which is what keeps [`HEADER_LEN`] == 46 --
/// not a multiple of 4 -- harmless.
///
/// The checks run in this order, and each one exists to stop a specific kind of
/// accidental input from reaching the CPU:
///
/// 1. **Length**: fewer than [`HEADER_LEN`] bytes cannot even hold a header, so
///    nothing is read out of it. This is also what a 0-byte file hits.
/// 2. **Magic**: rejects a raw `.bin`, a truncated copy, or any other file. This
///    is the check whose failure is worth a hint in the caller's message.
/// 3. **Version**: a newer container may have fields this build would read as
///    image bytes, so the version has to be refused rather than guessed.
/// 4. **Length field**: must equal the bytes actually present. Both directions
///    are errors: a short file was truncated after packing, and a long one has
///    trailing bytes that are not part of the digest and would otherwise be
///    silently ignored.
/// 5. **Digest**: SHA3-256 over the image alone; the header is not hashed, so
///    this catches a changed payload, and nothing about the header. Only now,
///    because it is the one check that costs work proportional to the image.
///
/// The length is checked before the digest because a digest cannot notice a
/// missing tail: hashing whatever bytes are present would agree with itself.
/// The declared length is what makes truncation detectable at all, and the
/// trailing-byte case is the same check from the other side -- bytes past the
/// declared end are outside the digest, so accepting them would mean running an
/// image the header does not describe.
pub fn unpack(bytes: &[u8]) -> Result<&[u8], LoadError> {
    if bytes.len() < HEADER_LEN {
        return Err(LoadError::Truncated { len: bytes.len() });
    }

    if bytes[..MAGIC.len()] != MAGIC {
        return Err(LoadError::BadMagic);
    }

    // The header length is checked above, so every fixed-size field below is
    // guaranteed to be present; `try_into` is the type-level way to say that
    // without indexing arithmetic of its own.
    let version = u16::from_be_bytes(
        bytes[MAGIC.len()..MAGIC.len() + size_of::<u16>()]
            .try_into()
            .expect("header length was checked"),
    );
    if version != VERSION {
        return Err(LoadError::UnsupportedVersion { found: version });
    }

    let length_at = MAGIC.len() + size_of::<u16>();
    let declared = u32::from_be_bytes(
        bytes[length_at..length_at + size_of::<u32>()]
            .try_into()
            .expect("header length was checked"),
    ) as usize;

    let image = &bytes[HEADER_LEN..];
    if declared != image.len() {
        return Err(LoadError::LengthMismatch {
            declared,
            actual: image.len(),
        });
    }

    let digest = &bytes[length_at + size_of::<u32>()..HEADER_LEN];
    if Sha3_256::digest(image).as_slice() != digest {
        return Err(LoadError::DigestMismatch);
    }

    Ok(image)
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
        assert_eq!(&packed[8..10], &[0x00, 0x03]);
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
    fn version_is_three() {
        assert_eq!(VERSION, 3);
        assert_eq!(HEADER_LEN, 46);
    }

    #[test]
    fn unpack_reverses_pack() {
        let packed = pack(IMAGE).unwrap();

        assert_eq!(unpack(&packed).unwrap(), IMAGE);
    }

    #[test]
    fn unpack_rejects_a_file_shorter_than_a_header() {
        let packed = pack(IMAGE).unwrap();

        assert_eq!(
            unpack(&packed[..HEADER_LEN - 1]),
            Err(LoadError::Truncated {
                len: HEADER_LEN - 1
            })
        );
        assert_eq!(unpack(&[]), Err(LoadError::Truncated { len: 0 }));
    }

    #[test]
    fn unpack_rejects_a_raw_binary() {
        let mut raw = vec![0u8; HEADER_LEN];
        raw[..IMAGE.len()].copy_from_slice(IMAGE);

        assert_eq!(unpack(&raw), Err(LoadError::BadMagic));
    }

    #[test]
    fn unpack_rejects_an_unknown_version() {
        // Any version this build does not read. 4 rather than 3, which is what
        // VERSION currently is -- writing the accepted version here would make
        // the test assert that a good image is rejected.
        let mut packed = pack(IMAGE).unwrap();
        packed[8..10].copy_from_slice(&4u16.to_be_bytes());

        assert_eq!(
            unpack(&packed),
            Err(LoadError::UnsupportedVersion { found: 4 })
        );
    }

    #[test]
    fn unpack_rejects_a_length_that_disagrees_with_the_file() {
        // Trailing bytes: the header still describes a valid image, the file does
        // not. Silently ignoring them is the bug this check exists to prevent.
        let mut longer = pack(IMAGE).unwrap();
        longer.push(0xAA);
        assert_eq!(
            unpack(&longer),
            Err(LoadError::LengthMismatch {
                declared: IMAGE.len(),
                actual: IMAGE.len() + 1,
            })
        );

        // Truncated payload: the declared length no longer matches either.
        let packed = pack(IMAGE).unwrap();
        let shorter = &packed[..packed.len() - 1];
        assert_eq!(
            unpack(shorter),
            Err(LoadError::LengthMismatch {
                declared: IMAGE.len(),
                actual: IMAGE.len() - 1,
            })
        );

        // A forged length field is refused the same way, without hashing.
        let mut forged = pack(IMAGE).unwrap();
        forged[10..14].copy_from_slice(&99u32.to_be_bytes());
        assert_eq!(
            unpack(&forged),
            Err(LoadError::LengthMismatch {
                declared: 99,
                actual: IMAGE.len(),
            })
        );
    }

    #[test]
    fn unpack_rejects_a_corrupt_payload() {
        let mut packed = pack(IMAGE).unwrap();
        packed[HEADER_LEN] ^= 0xFF;

        assert_eq!(unpack(&packed), Err(LoadError::DigestMismatch));
    }

    #[test]
    fn unpack_rejects_a_corrupt_digest() {
        let mut packed = pack(IMAGE).unwrap();
        packed[14] ^= 0xFF;

        assert_eq!(unpack(&packed), Err(LoadError::DigestMismatch));
    }
}
