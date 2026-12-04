// [LAYER: INFRASTRUCTURE]
//! Infrastructure adapters: R2 coherence primitives, HCASOBJ compression kernel,
//! MediaStore, and HEAV3NS-PRESS bridge.

pub mod cas_codec;
pub mod media_store;
pub mod press_bridge;
pub mod r2_coherence;

pub use cas_codec::{decode_cas_object, encode_cas_object, CasObjectHeader};
pub use media_store::{sniff_image_format, MediaStore, MAX_IMAGE_BYTES};
pub use press_bridge::PressBridge;
pub use r2_coherence::{acquire_lock_at, atomic_write_file, DiskFileLock};
