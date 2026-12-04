// [LAYER: INFRASTRUCTURE]
//! Strict `HCASOBJ` v1 Compression Data Kernel (zero legacy compatibility).
//!
//! Single-allocation encoding, zero-allocation header hash validation, exact-capacity
//! bounded zlib decompression, and mandatory SHA-256 verification on every read.

use std::io::{Read, Write};

use flate2::read::ZlibDecoder;
use flate2::write::ZlibEncoder;
use flate2::Compression;
use sha2::{Digest, Sha256};

use crate::domain::FabricError;

pub const CAS_OBJ_MAGIC: [u8; 8] = *b"HCASOBJ\0";
pub const CAS_OBJ_VERSION: u8 = 1;
pub const CAS_ENCODING_RAW: u8 = 0;
pub const CAS_ENCODING_COMPRESSED: u8 = 1;
pub const CAS_CODEC_NONE: u8 = 0;
pub const CAS_CODEC_ZLIB: u8 = 1;
pub const CAS_HEADER_LEN: usize = 60;
const INCOMPRESSIBLE_THRESHOLD_BYTES: usize = 16;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CasObjectHeader {
    pub version: u8,
    pub encoding: u8,
    pub codec_id: u8,
    pub raw_len: u64,
    pub payload_len: u64,
    pub raw_sha256: [u8; 32],
}

impl CasObjectHeader {
    #[inline]
    pub fn encode(&self) -> [u8; CAS_HEADER_LEN] {
        let mut out = [0u8; CAS_HEADER_LEN];
        out[0..8].copy_from_slice(&CAS_OBJ_MAGIC);
        out[8] = self.version;
        out[9] = self.encoding;
        out[10] = self.codec_id;
        out[11] = 0;
        out[12..20].copy_from_slice(&self.raw_len.to_be_bytes());
        out[20..28].copy_from_slice(&self.payload_len.to_be_bytes());
        out[28..60].copy_from_slice(&self.raw_sha256);
        out
    }

    pub fn decode_and_validate(
        bytes: &[u8; CAS_HEADER_LEN],
        actual_len: u64,
        expected_sha256: Option<&str>,
    ) -> Result<Self, FabricError> {
        if bytes[0..8] != CAS_OBJ_MAGIC {
            return Err(FabricError::Internal(
                "CAS_CORRUPT_HEADER: invalid HCASOBJ magic".to_string(),
            ));
        }
        let version = bytes[8];
        if version != CAS_OBJ_VERSION {
            return Err(FabricError::Internal(format!(
                "CAS_UNSUPPORTED_VERSION: unsupported format version {version}"
            )));
        }
        let (encoding, codec_id, flags) = (bytes[9], bytes[10], bytes[11]);
        if flags != 0 {
            return Err(FabricError::Internal(format!(
                "CAS_CORRUPT_HEADER: non-zero reserved flags {flags}"
            )));
        }
        match (encoding, codec_id) {
            (CAS_ENCODING_RAW, CAS_CODEC_NONE) | (CAS_ENCODING_COMPRESSED, CAS_CODEC_ZLIB) => {}
            _ => {
                return Err(FabricError::Internal(format!(
                    "CAS_UNSUPPORTED_CODEC: invalid encoding={encoding} codec_id={codec_id}"
                )));
            }
        }
        let raw_len = u64::from_be_bytes(bytes[12..20].try_into().unwrap());
        let payload_len = u64::from_be_bytes(bytes[20..28].try_into().unwrap());
        let mut raw_sha256 = [0u8; 32];
        raw_sha256.copy_from_slice(&bytes[28..60]);

        if encoding == CAS_ENCODING_RAW && payload_len != raw_len {
            return Err(FabricError::Internal(format!(
                "CAS_INVALID_LENGTH: raw payload_len ({payload_len}) != raw_len ({raw_len})"
            )));
        }
        let expected_total_len = (CAS_HEADER_LEN as u64)
            .checked_add(payload_len)
            .ok_or_else(|| FabricError::Internal("CAS_INVALID_LENGTH: overflow".to_string()))?;
        if actual_len != expected_total_len {
            return Err(FabricError::Internal(format!(
                "CAS_TRUNCATED_OR_TRAILING: object length ({actual_len}) != header+payload ({expected_total_len})"
            )));
        }
        if let Some(exp) = expected_sha256 {
            let mut exp_bytes = [0u8; 32];
            hex::decode_to_slice(exp, &mut exp_bytes).map_err(|_| {
                FabricError::Internal(format!("CAS_HASH_MISMATCH: invalid hex '{exp}'"))
            })?;
            if raw_sha256 != exp_bytes {
                return Err(FabricError::Internal(format!(
                    "CAS_HASH_MISMATCH: header sha256 ({}) != expected ({exp})",
                    hex::encode(raw_sha256)
                )));
            }
        }
        Ok(Self {
            version,
            encoding,
            codec_id,
            raw_len,
            payload_len,
            raw_sha256,
        })
    }

    #[inline]
    pub fn sha256_hex(&self) -> String {
        hex::encode(self.raw_sha256)
    }

    #[inline]
    pub fn is_compressed(&self) -> bool {
        self.encoding == CAS_ENCODING_COMPRESSED
    }
}

/// Encodes `raw` into an `HCASOBJ` v1 frame using a single buffer allocation.
pub fn encode_cas_object(raw: &[u8]) -> Result<(Vec<u8>, CasObjectHeader), FabricError> {
    let raw_sha256: [u8; 32] = Sha256::digest(raw).into();
    let raw_len = raw.len() as u64;

    let mut frame = Vec::with_capacity(CAS_HEADER_LEN + raw.len());
    frame.resize(CAS_HEADER_LEN, 0);

    let (encoding, codec_id, payload_len) = if raw.len() > INCOMPRESSIBLE_THRESHOLD_BYTES {
        let mut enc = ZlibEncoder::new(frame, Compression::fast());
        enc.write_all(raw)
            .map_err(|e| FabricError::Internal(format!("CAS_COMPRESS_FAILED: {e}")))?;
        frame = enc
            .finish()
            .map_err(|e| FabricError::Internal(format!("CAS_COMPRESS_FINISH_FAILED: {e}")))?;
        let comp_len = frame.len() - CAS_HEADER_LEN;
        if comp_len < raw.len() {
            (CAS_ENCODING_COMPRESSED, CAS_CODEC_ZLIB, comp_len as u64)
        } else {
            frame.truncate(CAS_HEADER_LEN);
            frame.extend_from_slice(raw);
            (CAS_ENCODING_RAW, CAS_CODEC_NONE, raw_len)
        }
    } else {
        frame.extend_from_slice(raw);
        (CAS_ENCODING_RAW, CAS_CODEC_NONE, raw_len)
    };

    let header = CasObjectHeader {
        version: CAS_OBJ_VERSION,
        encoding,
        codec_id,
        raw_len,
        payload_len,
        raw_sha256,
    };
    frame[..CAS_HEADER_LEN].copy_from_slice(&header.encode());
    Ok((frame, header))
}

/// Strictly decodes an `HCASOBJ` v1 frame and verifies length + SHA-256 invariants.
pub fn decode_cas_object(
    encoded: &[u8],
    expected_sha256: Option<&str>,
) -> Result<(Vec<u8>, CasObjectHeader), FabricError> {
    if encoded.len() < CAS_HEADER_LEN {
        return Err(FabricError::Internal(
            "CAS_CORRUPT_HEADER: truncated HCASOBJ header".to_string(),
        ));
    }

    let hdr_bytes: &[u8; CAS_HEADER_LEN] = encoded[..CAS_HEADER_LEN].try_into().unwrap();
    let header =
        CasObjectHeader::decode_and_validate(hdr_bytes, encoded.len() as u64, expected_sha256)?;
    let payload = &encoded[CAS_HEADER_LEN..];

    let raw = match header.encoding {
        CAS_ENCODING_RAW => payload.to_vec(),
        CAS_ENCODING_COMPRESSED => {
            let cap = usize::try_from(header.raw_len).map_err(|_| {
                FabricError::Internal("CAS_INVALID_LENGTH: raw_len exceeds usize".to_string())
            })?;
            let mut out = Vec::with_capacity(cap.min(16 * 1024 * 1024));
            let mut decoder = ZlibDecoder::new(payload);
            {
                let mut limited = (&mut decoder).take(header.raw_len.saturating_add(1));
                limited
                    .read_to_end(&mut out)
                    .map_err(|e| FabricError::Internal(format!("CAS_DECOMPRESS_FAILED: {e}")))?;
            }
            if out.len() as u64 > header.raw_len {
                return Err(FabricError::Internal(
                    "CAS_INVALID_LENGTH: decompressed bytes exceeded declared raw_len".to_string(),
                ));
            }
            if out.len() as u64 != header.raw_len {
                return Err(FabricError::Internal(format!(
                    "CAS_TRUNCATED_STREAM: decompressed ({}) != declared ({})",
                    out.len(),
                    header.raw_len
                )));
            }
            if decoder.total_in() != header.payload_len {
                return Err(FabricError::Internal(format!(
                    "CAS_TRAILING_DATA: compressed stream consumed {} != payload_len {}",
                    decoder.total_in(),
                    header.payload_len
                )));
            }
            out
        }
        _ => unreachable!("validated in decode_and_validate"),
    };

    let actual_sha: [u8; 32] = Sha256::digest(&raw).into();
    if actual_sha != header.raw_sha256 {
        return Err(FabricError::Internal(format!(
            "CAS_HASH_MISMATCH: decoded sha256 ({}) != header ({})",
            hex::encode(actual_sha),
            header.sha256_hex()
        )));
    }

    Ok((raw, header))
}
