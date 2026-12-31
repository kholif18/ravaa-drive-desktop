//! Library engine `ravaa-drive-desktop` (Milestone 0–1, lihat `ROADMAP.md`).
//!
//! Pemisahan ini disengaja: **engine tidak tahu soal UI**. Binary CLI
//! (`src/main.rs`) dan UI Tauri (Milestone 2) sama-sama hanya memanggil
//! library ini — tidak boleh ada logika sync ganda di lapisan UI.
//!
//! Batas keras arsitektur (jangan dilanggar; lengkapnya di
//! `docs/DESKTOP-MVP.md` dan `.opencode/agent/AGENT.md`):
//! - folder lokal biasa + sync engine, **bukan** drive virtual / mount WebDAV;
//! - transport = API HTTPS + Bearer `ravaa_…`, bukan WebDAV;
//! - konflik tidak pernah menimpa diam-diam (kebijakan *keep both*);
//! - state DB hanya maju setelah server mengonfirmasi;
//! - token tidak pernah plaintext di log/config — keyring OS mulai M2,
//!   mode dev M0 hanya env / file `rt.txt` mode 600 (lihat [`config`]).

pub mod autostart;
pub mod bookmarks;
pub mod client;
pub mod config;
pub mod engine;
pub mod state;
pub mod token_store;
