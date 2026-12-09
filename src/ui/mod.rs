// [LAYER: UI]
//! Modular UI layer adapters: workload admission guards, anti-buffered SSE streaming,
//! media delivery (`Range`/`ETag`/`304`), storefront/checkout handlers, and admin control plane.

pub mod admin_api;
pub mod media_api;
pub mod sse;
pub mod store_api;
pub mod workload_guard;

pub use workload_guard::AppState;
