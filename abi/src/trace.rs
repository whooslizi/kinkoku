//! Process-wide counters for KINKOKU_TRACE.

use std::sync::atomic::AtomicU64;

pub static REQUESTS: AtomicU64 = AtomicU64::new(0);
pub static CONNECTIONS: AtomicU64 = AtomicU64::new(0);
pub static BYTES: AtomicU64 = AtomicU64::new(0);
