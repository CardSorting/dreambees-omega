// [LAYER: DOMAIN]
//! Domain layer barrel. Zero I/O, zero infrastructure/ui dependencies.

pub mod errors;
pub mod store;
pub mod workload;

pub use errors::FabricError;
pub use store::*;
pub use workload::*;
