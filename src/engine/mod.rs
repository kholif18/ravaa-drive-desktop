//! Sync engine: scan → diff → antrean → eksekusi (detail di skill
//! `sync-engine`; spesifikasi `docs/DESKTOP-MVP.md` §3).
//!
//! Milestone 0 meletakkan fondasi (scan remote + hash, antrean
//! persisten). Milestone 1 melengkapinya menjadi siklus sync manual
//! yang bisa dibuktikan jalan dua arah: [`scan`] lokal+remote,
//! [`diff`] tiga arah, [`queue`] berisi tipe operasi + backoff, dan
//! [`sync`] sebagai orkestrasi resume→plan→enqueue→eksekusi.
//! Watcher daemon ([`watch`], Milestone 3) duduk di atas fondasi yang
//! sama: event hanya pemicu, scan berkala jaring pengaman, eksekusi
//! selalu lewat antrean persisten.

pub mod diff;
pub mod queue;
pub mod scan;
pub mod service;
pub mod sync;
pub mod watch;
