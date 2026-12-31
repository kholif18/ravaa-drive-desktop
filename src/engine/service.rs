//! Service engine untuk UI (Milestone 2) — satu pemilik state yang
//! dipakai perintah Tauri, tray, dan tombol *Sync now*.
//!
//! CLI Milestone 1 dan UI memakai siklus yang persis sama
//! ([`super::sync::run_sync`]); service ini hanya membungkusnya dengan:
//! - kepemilikan client + [`StateDb`] yang aman dipakai bersama
//!   (state DB mengunci koneksinya sendiri per operasi sinkron);
//! - status ringkas untuk UI/tray (jumlah antrean, konflik, jeda);
//! - flag Pause/Resume dan penggantian kredensial saat runtime
//!   (token baru dari Pengaturan langsung berlaku tanpa restart app).
//!
//! Batas keras tetap sama: watcher/UI tidak menyentuh jaringan langsung;
//! semua lewat antrean persisten di state DB.

use crate::client::{
    ClientError, FileVersionsResponse, ServerClient, SharedWithMe, StorageStats, UserInfo,
};
use crate::config::{DevConfig, TokenSource};
use crate::engine::queue::Operation;
use crate::engine::scan::{
    find_paused_dirs, is_paused_path, leaf_name, parent_rel, remote_tree_to_paths, scan_local,
    scan_remote,
};
use crate::engine::sync::{
    execute_due_queue, run_sync, QueueExecutionReport, SyncError, SyncReport,
};
use crate::state::{epoch_now_secs, Entry, EntryKind, EntryState, StateDb};
use serde::Serialize;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::RwLock;

/// Error service.
#[derive(Debug, thiserror::Error)]
pub enum ServiceError {
    /// Error konfigurasi/client construction.
    #[error("{0}")]
    Message(String),
    /// Error siklus sync.
    #[error(transparent)]
    Sync(#[from] SyncError),
    /// Error state DB saat membaca status.
    #[error(transparent)]
    State(#[from] crate::state::StateError),
}

impl From<ClientError> for ServiceError {
    fn from(err: ClientError) -> Self {
        ServiceError::Message(err.to_string())
    }
}

impl From<crate::engine::scan::ScanError> for ServiceError {
    fn from(err: crate::engine::scan::ScanError) -> Self {
        ServiceError::Sync(SyncError::Scan(err))
    }
}

/// Pesan manusiawi untuk kegagalan terhubung ke server — jauh lebih
/// berguna di UI daripada teks mentah reqwest
/// ("error sending request for url …").
fn friendly_transport_message(server_url: &str) -> String {
    format!(
        "Could not connect to the server ({server_url}) — check the server URL \
         in Settings, your internet/VPN connection, and that the Ravaa server is running"
    )
}

/// Terjemahkan error client saat berhadapan dengan pengguna:
/// transport → petunjuk periksa URL/jaringan; 401 → sesi berakhir.
fn map_client_error(err: ClientError, server_url: &str) -> ServiceError {
    match err {
        ClientError::Transport(_) => ServiceError::Message(friendly_transport_message(server_url)),
        ClientError::Unauthorized(message) => ServiceError::Message(format!(
            "session ended / token rejected by server (401): {message} — sign in again in Settings"
        )),
        other => ServiceError::Message(other.to_string()),
    }
}

/// Terjemahkan detail aktivitas lama (tersimpan di DB sebelum string
/// tampil berbahasa Inggris) saat dibaca untuk UI — baris DB lama
/// tidak ditulis ulang, hanya tampilannya yang dialihkan. Cocokkan
/// awalan template lama + segmen nama salinan `(versi …)`/`(konflik …)`.
fn translate_legacy_activity(detail: &str) -> String {
    const PREFIXES: &[(&str, &str)] = &[
        ("unduh salinan versi ke ", "download version copy to "),
        ("unduh folder shared ke ", "download shared folder to "),
        ("unduh shared ke ", "download shared copy to "),
        ("buat folder di server", "create folder on server"),
        ("buat folder lokal", "create local folder"),
        ("upload (timpa server)", "upload (overwrite server)"),
        ("upload baru", "new upload"),
        ("simpan salinan konflik", "save conflict copy"),
        ("tandai konflik", "mark conflict"),
        ("resolusi: simpan keduanya", "resolve: keep both"),
        ("resolusi: pakai lokal", "resolve: use local"),
        ("resolusi: pakai server", "resolve: use server"),
        ("hapus lokal", "delete local"),
        ("trash di server", "trash on server"),
        ("rename lokal (dari server)", "rename local (from server)"),
        ("pindah di server", "move on server"),
        ("segarkan state (sama)", "refresh state (unchanged)"),
        ("buang dari state", "drop from state"),
    ];
    let mut out = detail.to_string();
    for (old, new) in PREFIXES {
        if let Some(rest) = out.strip_prefix(old) {
            out = format!("{new}{rest}");
            break;
        }
    }
    out = out
        .replace("(versi ", "(version ")
        .replace("(konflik ", "(conflict ");
    if let Some(pos) = out.rfind(" berkas)") {
        out.replace_range(pos..pos + " berkas)".len(), " files)");
    }
    out
}

/// Pilihan resolusi konflik manual (Milestone 4).
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConflictChoice {
    /// Pakai versi lokal di path asli (upload menimpa server).
    Local,
    /// Pakai versi server (download menimpa lokal).
    Remote,
    /// Simpan keduanya: salinan konflik menjadi file tersendiri yang
    /// ikut tersinkron, orisinal memakai versi lokal.
    KeepBoth,
}

/// Cari path salinan konflik milik satu orisinal tercatat:
/// entri konflik tanpa server_id, satu folder, stem sama, berawalan
/// `"<stem> (konflik "`. `None` bila tidak ada salinan.
pub fn find_conflict_copy(entries: &[Entry], path: &str) -> Option<String> {
    let leaf = leaf_name(path);
    let stem = match leaf.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() && !ext.is_empty() => stem,
        _ => leaf,
    };
    // Salinan lama memakai label "(konflik ...)" — tetap dikenali
    // agar resolusi salinan yang dibuat versi sebelumnya tidak rusak.
    let prefixes = [format!("{stem} (conflict "), format!("{stem} (konflik ")];
    entries
        .iter()
        .filter(|e| {
            e.state == EntryState::Conflict
                && e.server_id.is_none()
                && e.kind == EntryKind::File
                && parent_rel(&e.path) == parent_rel(path)
                && prefixes.iter().any(|p| leaf_name(&e.path).starts_with(p))
        })
        .map(|e| e.path.clone())
        .next()
}

/// Ringkasan antrean untuk satu baris UI.
#[derive(Debug, Clone, Serialize)]
pub struct QueueStatusItem {
    /// ID antrean.
    pub id: i64,
    /// Label operasi (hasil `describe`, bukan payload mentah).
    pub label: String,
    /// Berapa kali gagal.
    pub attempts: i64,
    /// Epoch detik retry berikut; `null` = segera.
    pub next_retry_at: Option<i64>,
    /// Error terakhir bila ada.
    pub last_error: Option<String>,
}

/// Satu konflik orisinal untuk UI (path + salinannya bila ada).
#[derive(Debug, Clone, Serialize)]
pub struct ConflictStatus {
    /// Path file berkonflik.
    pub path: String,
    /// Path salinan `(konflik <waktu>)` berisi versi lawan, bila ada.
    pub copy_path: Option<String>,
}

/// Satu berkas tersinkron untuk browser Riwayat di UI.
#[derive(Debug, Clone, Serialize)]
pub struct SyncedFileItem {
    /// Path relatif sinkron.
    pub path: String,
    /// Ukuran byte terakhir tersinkron.
    pub size: Option<i64>,
    /// `updatedAt` server terakhir tersinkron.
    pub updated_at_remote: Option<String>,
}

/// Status lengkap untuk jendela utama UI — tanpa token apa pun.
#[derive(Debug, Clone, Serialize)]
pub struct ServiceStatus {
    /// URL server yang sedang dipakai.
    pub server_url: String,
    /// Folder lokal sinkron.
    pub sync_root: PathBuf,
    /// Sumber token (env/keyring/file) — label saja, bukan isinya.
    pub token_source: String,
    /// Apakah jeda aktif (sync manual ditolak).
    pub paused: bool,
    /// Apakah siklus sync sedang berjalan sekarang (dari backend).
    pub syncing: bool,
    /// Epoch detik sync terakhir yang berhasil jalan; `null` bila belum pernah.
    pub last_sync_at: Option<i64>,
    /// Jumlah entri tersinkron di state (file + folder).
    pub entries: usize,
    /// Jumlah file tersinkron saja (tanpa folder) — angka utama kartu
    /// "Tersinkron" di UI, yang ditanyakan pengguna sebagai
    /// "berapa file tersinkron".
    pub files_synced: usize,
    /// Konflik orisinal yang tercatat di state (+ salinannya).
    pub conflicts: Vec<ConflictStatus>,
    /// Semua path salinan konflik (entri konflik tanpa server_id).
    pub conflict_copies: Vec<String>,
    /// Folder yang dijeda sinkronnya (penanda `.ravaapause`); `""` = root.
    pub paused_prefixes: Vec<String>,
    /// Selective sync aktif: hanya folder ini yang disinkronkan.
    /// `None` = semua folder (default).
    pub selective_roots: Option<Vec<String>>,
    /// Operasi antrean yang belum selesai.
    pub queue: Vec<QueueStatusItem>,
    /// Aktivitas sync terakhir selesai (terbaru dulu) untuk panel UI.
    pub recent_activity: Vec<crate::state::ActivityRecord>,
    /// Berkas tersinkron (untuk browser Riwayat versi di UI).
    pub files: Vec<SyncedFileItem>,
}

/// Direktori unduhan salinan shared: `$RAVA_DOWNLOADS_DIR/Ravaa` bila
/// env diset (uji), selain itu `~/Downloads/Ravaa`. Di luar folder
/// sinkron supaya salinan yang diunduh tidak ikut ter-upload/diff.
fn downloads_dir() -> PathBuf {
    if let Ok(override_dir) = std::env::var("RAVA_DOWNLOADS_DIR") {
        let trimmed = override_dir.trim();
        if !trimmed.is_empty() {
            return crate::config::expand_home(std::path::Path::new(trimmed)).join("Ravaa");
        }
    }
    crate::config::expand_home(std::path::Path::new("~/Downloads")).join("Ravaa")
}

/// Nama berkas aman dari nama server (leaf saja, fallback bila kosong).
fn safe_leaf_name(name: &str) -> String {
    std::path::Path::new(name)
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .filter(|n| !n.trim().is_empty())
        .unwrap_or_else(|| "tanpa-nama".to_string())
}

/// Service engine yang dipegang UI/Tauri sebagai managed state.
pub struct SyncService {
    config: RwLock<DevConfig>,
    /// `None` = belum ada token (UI pertama jalan; Pengaturan mengisinya).
    /// Service tetap bisa dibuka untuk status/Pengaturan dalam keadaan ini.
    client: RwLock<Option<ServerClient>>,
    /// State DB mengunci koneksinya sendiri per operasi (lihat `state.rs`),
    /// jadi tanpa mutex tambahan di sini cukup `Send + Sync`.
    state: StateDb,
    paused: AtomicBool,
    syncing: AtomicBool,
}

impl SyncService {
    /// Buat service dari config (client dibangun dari token+URL-nya).
    pub fn new(config: DevConfig) -> Result<Self, ServiceError> {
        let client = if config.token.trim().is_empty() {
            None
        } else {
            Some(
                ServerClient::new(&config.server_url, &config.token)
                    .map_err(|e| ServiceError::Message(e.to_string()))?,
            )
        };
        let state = StateDb::open(&config.state_db_path)?;
        // Folder sinkron dibuat otomatis di awal — pengguna tidak
        // boleh menabrak "folder does not exist" hanya karena
        // aplikasi belum pernah menjalankan siklus sync.
        std::fs::create_dir_all(&config.sync_root).map_err(|e| {
            ServiceError::Message(format!(
                "Failed to create sync folder {}: {e}",
                config.sync_root.display()
            ))
        })?;
        Ok(Self {
            config: RwLock::new(config),
            client: RwLock::new(client),
            state,
            paused: AtomicBool::new(false),
            syncing: AtomicBool::new(false),
        })
    }

    /// Snapshot config saat ini (token ikut — hanya untuk pemakaian
    /// internal program, jangan pernah diserialisasi ke UI/log).
    pub fn config_snapshot(&self) -> DevConfig {
        self.config.read().expect("config lock beracun").clone()
    }

    /// Ambil client di luar lock (clone murah) untuk awaitable apapun.
    fn client_snapshot(&self) -> Option<ServerClient> {
        self.client.read().expect("client lock beracun").clone()
    }

    /// Client aktif atau error jelas bila token belum diatur.
    fn require_client(&self) -> Result<ServerClient, ServiceError> {
        self.client_snapshot().ok_or_else(|| {
            ServiceError::Message(
                "token is not set — fill in Settings (server + device token) first".to_string(),
            )
        })
    }

    /// Jedakan/meneruskan sinkronisasi manual.
    pub fn set_paused(&self, paused: bool) {
        self.paused.store(paused, Ordering::SeqCst);
    }

    /// Status jeda saat ini.
    pub fn is_paused(&self) -> bool {
        self.paused.load(Ordering::SeqCst)
    }

    /// Apakah siklus sync sedang berjalan sekarang.
    pub fn is_syncing(&self) -> bool {
        self.syncing.load(Ordering::SeqCst)
    }

    /// Ganti URL server + token saat runtime (dari Pengaturan UI setelah
    /// token disimpan ke keyring). Token `None` mempertahankan yang lama
    /// (mis. hanya ganti URL dengan token keyring yang sudah ada —
    /// pemanggil wajib memastikan token itu memang untuk URL baru).
    pub fn apply_credentials(
        &self,
        server_url: String,
        token: Option<String>,
    ) -> Result<(), ServiceError> {
        // Token yang dikirim eksplisit tapi kosong adalah kesalahan
        // pemanggil — jangan sampai "terhapus" diam-diam jadi None.
        if let Some(t) = &token {
            if t.trim().is_empty() {
                return Err(ServiceError::Message(
                    "empty token was not applied".to_string(),
                ));
            }
        }
        let mut config = self.config.write().expect("config lock beracun");
        // Akun/server berganti bila token eksplisit berbeda dari token
        // berjalan, atau URL server berubah saat token lama ada.
        let account_changed = !config.token.trim().is_empty()
            && (token.as_deref().is_some_and(|t| t != config.token.as_str())
                || crate::config::trim_trailing_slash(&server_url)
                    != crate::config::trim_trailing_slash(&config.server_url));
        // Token tak dikirim pemanggil: pertahankan token berjalan, atau
        // bila belum punya, ambil dari keyring untuk URL ini (mis.
        // token diset lewat CLI/sesi sebelumnya untuk server yang sama).
        let new_token = match token {
            Some(t) => t,
            None => {
                if config.token.trim().is_empty() {
                    crate::token_store::get_token(&server_url)
                        .ok()
                        .flatten()
                        .unwrap_or_default()
                } else {
                    config.token.clone()
                }
            }
        };
        // Token tetap kosong hanya sah saat memang belum diatur sama
        // sekali (UI baru menyimpan URL/folder); selain itu client wajib
        // terbangun sebelum config apa pun diubah.
        let new_client = if new_token.trim().is_empty() {
            None
        } else {
            Some(
                ServerClient::new(&server_url, &new_token)
                    .map_err(|e| ServiceError::Message(e.to_string()))?,
            )
        };
        // Akun/server baru: buang keadaan sinkron akun lama (berkas
        // lokal tetap; siklus berikut mendamaikan dari nol via hash).
        if account_changed {
            self.state.clear_sync_state()?;
        }
        config.server_url = crate::config::trim_trailing_slash(&server_url);
        config.token = new_token;
        if config.token.trim().is_empty() {
            config.token_source = TokenSource::None;
        } else {
            config.token_source = TokenSource::Keyring;
        }
        *self.client.write().expect("client lock beracun") = new_client;
        // Ingat URL server (bukan token — itu di keyring) agar restart
        // aplikasi bisa menemukan kembali token keyring untuk URL ini.
        self.state.set_meta("ui_server_url", &config.server_url)?;
        Ok(())
    }

    /// Keluar dari akun saat ini: hapus token perangkat dari keyring OS
    /// untuk server ini, kosongkan client di memori, dan jedakan engine
    /// agar siklus latar tidak terus gagal. Berkas lokal dan state DB
    /// dipertahankan — masuk lagi sebagai akun yang sama melanjutkan
    /// seperti biasa; bila akun/server berbeda, `apply_credentials`
    /// membuang keadaan lama saat token baru diterapkan.
    pub fn logout(&self) -> Result<(), ServiceError> {
        let server_url = self.config_snapshot().server_url;
        crate::token_store::delete_token(&server_url)
            .map_err(|e| ServiceError::Message(crate::token_store::friendly_message(&e)))?;
        {
            let mut config = self.config.write().expect("config lock beracun");
            config.token.clear();
            config.token_source = TokenSource::None;
        }
        *self.client.write().expect("client lock beracun") = None;
        self.set_paused(true);
        Ok(())
    }

    /// Ganti folder lokal sinkron saat runtime (dari pemilih folder UI).
    /// State DB tidak dipindah — pengguna yang mengganti folder di tengah
    /// jalan seharusnya membiarkan siklus berikutnya mendamaikan isinya
    /// lewat diff (file yang sama di tempat baru terbaca sebagai baru).
    pub fn set_sync_root(&self, root: PathBuf) {
        // Folder pilihan dibuat otomatis (best-effort di sini; jalur
        // simpan/buka-folder di UI melaporkan kegagalannya secara eksplisit).
        let _ = std::fs::create_dir_all(&root);
        self.config.write().expect("config lock beracun").sync_root = root.clone();
        // Best-effort: ingat folder pilihan agar restart aplikasi
        // kembali ke folder yang sama (kegagalan tulis tidak fatal).
        let _ = self
            .state
            .set_meta("ui_sync_root", &root.display().to_string());
    }

    /// Status ringkas untuk UI/tray: antrean, konflik, jeda.
    pub async fn status(&self) -> Result<ServiceStatus, ServiceError> {
        let config = self.config_snapshot();
        let db = &self.state;
        let entries = db.list_entries()?;
        let conflicts = entries
            .iter()
            .filter(|e| e.state == EntryState::Conflict && e.server_id.is_some())
            .map(|e| ConflictStatus {
                copy_path: find_conflict_copy(&entries, &e.path),
                path: e.path.clone(),
            })
            .collect::<Vec<_>>();
        let conflict_copies = entries
            .iter()
            .filter(|e| e.state == EntryState::Conflict && e.server_id.is_none())
            .map(|e| e.path.clone())
            .collect::<Vec<_>>();
        let paused_prefixes = find_paused_dirs(&config.sync_root).unwrap_or_default();
        let selective = crate::engine::sync::selective_roots(&self.state)?;
        let last_sync_at = self
            .state
            .get_meta("last_sync_at")?
            .and_then(|s| s.trim().parse::<i64>().ok());
        let recent_activity = db
            .list_activity(20)?
            .into_iter()
            .map(|mut record| {
                record.detail = translate_legacy_activity(&record.detail);
                record
            })
            .collect::<Vec<_>>();
        let files = entries
            .iter()
            .filter(|e| e.kind == EntryKind::File)
            .map(|e| SyncedFileItem {
                path: e.path.clone(),
                size: e.size,
                updated_at_remote: e.updated_at_remote.clone(),
            })
            .collect::<Vec<_>>();
        let queue = db
            .list_queue()?
            .into_iter()
            .map(|record| QueueStatusItem {
                label: serde_json::from_str::<Operation>(&record.payload_json)
                    .map(|op| op.describe())
                    .unwrap_or_else(|_| record.op.clone()),
                id: record.id,
                attempts: record.attempts,
                next_retry_at: record.next_retry_at,
                last_error: record.last_error,
            })
            .collect();
        Ok(ServiceStatus {
            server_url: config.server_url,
            sync_root: config.sync_root,
            token_source: config.token_source.label().to_string(),
            paused: self.is_paused(),
            syncing: self.is_syncing(),
            last_sync_at,
            entries: entries.len(),
            files_synced: entries
                .iter()
                .filter(|e| e.kind == crate::state::EntryKind::File)
                .count(),
            conflicts,
            conflict_copies,
            paused_prefixes,
            selective_roots: selective,
            queue,
            recent_activity,
            files,
        })
    }

    /// Daftar folder selective sync saat ini (`None` = semua folder).
    pub fn selective_roots(&self) -> Result<Option<Vec<String>>, ServiceError> {
        Ok(crate::engine::sync::selective_roots(&self.state)?)
    }

    /// Atur selective sync (Milestone 5, opt-in): daftar kosong mencabut
    /// pilihan (semua folder). Folder yang dicabut dari pilihan dibekukan
    /// apa adanya — tidak dihapus di kedua sisi oleh engine.
    pub fn set_selective_roots(
        &self,
        roots: Vec<String>,
    ) -> Result<Option<Vec<String>>, ServiceError> {
        if roots.is_empty() {
            Ok(crate::engine::sync::set_selective_roots(&self.state, None)?)
        } else {
            Ok(crate::engine::sync::set_selective_roots(
                &self.state,
                Some(&roots),
            )?)
        }
    }

    /// Login email+password ke server: token perangkat baru dibuat
    /// server (`POST /api/auth/mobile-login`), disimpan **hanya** ke
    /// keyring OS, lalu langsung berlaku di service ini.
    ///
    /// Inilah jalur pengguna perorangan (selain token manual dari panel
    /// admin untuk perangkat bersama). Password hanya hidup di memori
    /// selama panggilan ini dan tidak pernah disimpan/dilog.
    pub async fn login_and_store(
        &self,
        server_url: &str,
        email: &str,
        password: &str,
    ) -> Result<UserInfo, ServiceError> {
        let device_name = format!("Ravaa Drive Desktop ({})", std::env::consts::OS);
        let login = ServerClient::mobile_login(server_url, email, password, &device_name)
            .await
            .map_err(|e| match e {
                ClientError::Unauthorized(message) => ServiceError::Message(format!(
                    "login rejected by server — check email/password: {message}"
                )),
                ClientError::Transport(_) => {
                    ServiceError::Message(friendly_transport_message(server_url))
                }
                other => ServiceError::Sync(SyncError::Client(other)),
            })?;
        crate::token_store::set_token(server_url, &login.token)
            .map_err(|e| ServiceError::Message(crate::token_store::friendly_message(&e)))?;
        self.apply_credentials(server_url.to_string(), Some(login.token))?;
        // Sesi baru selalu mulai aktif (logout sengaja menjeda engine).
        self.set_paused(false);
        Ok(login.user)
    }

    /// Sematkan folder sinkron saat ini ke sidebar file manager OS.
    /// Mengembalikan `true` bila platform menulis bookmark (Linux);
    /// platform lain untuk sekarang `false` (lihat modul `bookmarks`).
    pub fn pin_sync_root_to_sidebar(&self) -> Result<bool, ServiceError> {
        let root = self.config_snapshot().sync_root;
        crate::bookmarks::pin_to_file_manager_sidebar(&root)
            .map_err(|e| ServiceError::Message(e.to_string()))
    }

    /// Statistik penyimpanan akun (terpakai/total dihitung live server).
    pub async fn storage_stats(&self) -> Result<StorageStats, ServiceError> {
        let client = self.require_client()?;
        let server_url = self.config_snapshot().server_url;
        client
            .storage_stats()
            .await
            .map_err(|e| map_client_error(e, &server_url))
    }

    /// Uji koneksi/token saat ini (`GET /api/auth/me`).
    pub async fn me(&self) -> Result<UserInfo, ServiceError> {
        let client = self.require_client()?;
        let server_url = self.config_snapshot().server_url;
        client
            .me()
            .await
            .map_err(|e| map_client_error(e, &server_url))
    }

    /// Selesaikan satu konflik tercatat dengan pilihan manual pengguna
    /// (Milestone 4). Memvalidasi pilihan terhadap keadaan segar
    /// (salinan konflik ditemukan dari state, versi server dari scan
    /// remote), mengantrekan **satu** operasi komposit idempoten, lalu
    /// mengeksekusinya lewat antrean yang sama seperti operasi lain.
    /// Mengembalikan laporan eksekusi antrean (operasi bisa tetap
    /// tertunda bila offline — resolusi selesai saat flush berikutnya).
    pub async fn resolve_conflict(
        &self,
        path: &str,
        choice: ConflictChoice,
    ) -> Result<QueueExecutionReport, ServiceError> {
        if self.is_paused() {
            return Err(ServiceError::Message(
                "sync is paused — resume first to resolve conflicts".to_string(),
            ));
        }
        let config = self.config_snapshot();
        let root = config.sync_root.clone();
        let paused = find_paused_dirs(&root).unwrap_or_default();
        if is_paused_path(path, &paused) {
            return Err(ServiceError::Message(format!(
                "{path} is in a paused folder (.ravaapause) — unpause it first"
            )));
        }
        let client = self.require_client()?;

        let entries = self.state.list_entries()?;
        let base = entries
            .iter()
            .find(|e| e.path == path)
            .ok_or_else(|| ServiceError::Message(format!("no recorded entry for {path}")))?;
        if base.state != EntryState::Conflict || base.server_id.is_none() {
            return Err(ServiceError::Message(format!(
                "{path} is not a recorded conflict that can be resolved"
            )));
        }
        let copy_path = find_conflict_copy(&entries, path);

        let tree = scan_remote(&client, None).await?;
        let remote_map = remote_tree_to_paths(&tree)?;
        let remote = remote_map.get(path);

        let base_map: std::collections::BTreeMap<String, Entry> =
            entries.into_iter().map(|e| (e.path.clone(), e)).collect();
        let local_map = scan_local(&root, &base_map).await?;
        let local_is_file = local_map
            .get(path)
            .map(|e| e.kind == EntryKind::File)
            .unwrap_or(false);

        let op = match choice {
            ConflictChoice::Local => {
                if !local_is_file {
                    return Err(ServiceError::Message(format!(
                        "local version of {path} does not exist to choose"
                    )));
                }
                Operation::ResolveLocal {
                    path: path.to_string(),
                    copy_path,
                }
            }
            ConflictChoice::Remote => {
                let Some(remote) = remote else {
                    return Err(ServiceError::Message(format!(
                        "server version of {path} does not exist (already deleted on server) — use the local version"
                    )));
                };
                if remote.kind != EntryKind::File {
                    return Err(ServiceError::Message(format!(
                        "{path} on the server is not a file"
                    )));
                }
                Operation::ResolveRemote {
                    path: path.to_string(),
                    copy_path,
                    server_id: remote.server_id.clone(),
                    expected_size: remote.size,
                    expected_hash: remote.content_hash.clone(),
                    updated_at_remote: remote.updated_at_remote.clone(),
                }
            }
            ConflictChoice::KeepBoth => {
                let Some(copy) = copy_path else {
                    return Err(ServiceError::Message(format!(
                        "no conflict copy for {path} to keep both of"
                    )));
                };
                if !local_is_file || remote.is_none() {
                    return Err(ServiceError::Message(format!(
                        "keep both needs a local and a server version — one is missing for {path}"
                    )));
                }
                Operation::KeepBoth {
                    path: path.to_string(),
                    copy_path: copy,
                }
            }
        };

        let payload = serde_json::to_string(&op)
            .map_err(|e| ServiceError::Message(format!("resolution serialization failed: {e}")))?;
        let already_queued = self
            .state
            .list_queue()?
            .iter()
            .any(|r| r.payload_json == payload);
        if !already_queued {
            self.state
                .enqueue(op.kind_name(), &payload, epoch_now_secs())?;
        }
        Ok(execute_due_queue(&client, &self.state, &root).await?)
    }

    /// ID server + URL untuk satu path berkas tercatat; menolak path
    /// yang bukan berkas tersinkron atau sedang konflik (konflik harus
    /// diselesaikan dulu lewat jalur resolusi).
    fn server_file_for_path(&self, path: &str) -> Result<(String, String), ServiceError> {
        let entry = self
            .state
            .get_entry(path)?
            .ok_or_else(|| ServiceError::Message(format!("no recorded entry for {path}")))?;
        if entry.kind != EntryKind::File {
            return Err(ServiceError::Message(format!("{path} is not a file")));
        }
        if entry.state == EntryState::Conflict {
            return Err(ServiceError::Message(format!(
                "{path} is in conflict — resolve it first via the Conflicts tab"
            )));
        }
        let server_id = entry.server_id.ok_or_else(|| {
            ServiceError::Message(format!("{path} is not yet confirmed on the server"))
        })?;
        Ok((server_id, self.config_snapshot().server_url))
    }

    /// Daftar versi server untuk satu berkas tersinkron (tab Riwayat).
    pub async fn list_versions(&self, path: &str) -> Result<FileVersionsResponse, ServiceError> {
        let (server_id, server_url) = self.server_file_for_path(path)?;
        let client = self.require_client()?;
        client
            .list_versions(&server_id)
            .await
            .map_err(|e| map_client_error(e, &server_url))
    }

    /// Pulihkan versi lama menjadi isi file saat ini: server menukar
    /// byte-nya (isi sekarang menjadi versi baru, jadi tetap bisa
    /// dibatalkan), lalu antrean download mengambilnya ke lokal —
    /// file lokal langsung menjadi versi tersebut sesudah operasi ini.
    pub async fn restore_version(
        &self,
        path: &str,
        version_id: &str,
    ) -> Result<QueueExecutionReport, ServiceError> {
        if self.is_paused() {
            return Err(ServiceError::Message(
                "sync is paused — resume first to restore a version".to_string(),
            ));
        }
        let (server_id, server_url) = self.server_file_for_path(path)?;
        let client = self.require_client()?;
        let root = self.config_snapshot().sync_root;
        let updated = client
            .restore_version(&server_id, version_id)
            .await
            .map_err(|e| map_client_error(e, &server_url))?;
        let op = Operation::Download {
            path: path.to_string(),
            server_id: server_id.clone(),
            expected_size: Some(updated.file_size),
            expected_hash: updated.content_hash.clone(),
            updated_at_remote: updated.updated_at.clone(),
            mark_conflict: false,
        };
        let payload = serde_json::to_string(&op)
            .map_err(|e| ServiceError::Message(format!("download serialization failed: {e}")))?;
        let already_queued = self
            .state
            .list_queue()?
            .iter()
            .any(|r| r.payload_json == payload);
        if !already_queued {
            self.state
                .enqueue(op.kind_name(), &payload, epoch_now_secs())?;
        }
        Ok(execute_due_queue(&client, &self.state, &root).await?)
    }

    /// Unduh satu versi lama sebagai salinan lokal
    /// `nama (versi <tanggal>).ext` di folder yang sama — tanpa
    /// mengubah file asli maupun isi server. Salinan dicatat
    /// sebagai entri konflik tanpa server (state `Conflict`,
    /// `server_id` None) sehingga dibekukan oleh diff: tidak
    /// ter-upload otomatis di siklus berikutnya, hanya untuk
    /// ditengok lokal (menghapusnya manual membersihkannya).
    /// Mengembalikan path relatif salinannya.
    pub async fn download_version_copy(
        &self,
        path: &str,
        version_id: &str,
    ) -> Result<String, ServiceError> {
        let (server_id, server_url) = self.server_file_for_path(path)?;
        let client = self.require_client()?;
        let root = self.config_snapshot().sync_root;
        let versions = client
            .list_versions(&server_id)
            .await
            .map_err(|e| map_client_error(e, &server_url))?;
        let version = versions
            .versions
            .iter()
            .find(|v| v.id == version_id)
            .ok_or_else(|| {
                ServiceError::Message(format!(
                    "version {version_id} was not found on the server for {path}"
                ))
            })?;
        let stamp = version
            .created_at
            .as_deref()
            .and_then(crate::engine::diff::conflict_stamp_from_iso)
            .unwrap_or_else(|| crate::engine::diff::conflict_stamp_from_epoch(epoch_now_secs()));
        let (parent, leaf) = match path.rsplit_once('/') {
            Some((parent, leaf)) => (Some(parent.to_string()), leaf.to_string()),
            None => (None, path.to_string()),
        };
        let (stem, ext) = match leaf.rsplit_once('.') {
            Some((stem, ext)) if !stem.is_empty() && !ext.is_empty() => {
                (stem.to_string(), Some(ext.to_string()))
            }
            _ => (leaf.clone(), None),
        };
        let make_name = |n: u32| {
            let labeled = if n <= 1 {
                format!("{stem} (version {stamp})")
            } else {
                format!("{stem} (version {stamp} {n})")
            };
            let name = match &ext {
                Some(ext) => format!("{labeled}.{ext}"),
                None => labeled,
            };
            match &parent {
                Some(parent) => format!("{parent}/{name}"),
                None => name,
            }
        };
        let mut candidate = make_name(1);
        let mut n = 2_u32;
        while root.join(&candidate).exists() {
            candidate = make_name(n);
            n += 1;
        }
        let dest = root.join(&candidate);
        client
            .download_version_to_file(&server_id, version_id, &dest)
            .await
            .map_err(|e| map_client_error(e, &server_url))?;
        let dest_meta = std::fs::metadata(&dest)
            .map_err(|e| ServiceError::Message(format!("copy metadata failed: {e}")))?;
        let dest_hash = crate::engine::scan::hash_file_sha256(&dest)
            .await
            .map_err(|e| ServiceError::Message(format!("copy hash failed: {e}")))?;
        self.state.upsert_entry(&Entry {
            path: candidate.clone(),
            server_id: None,
            kind: EntryKind::File,
            content_hash: Some(dest_hash),
            size: i64::try_from(dest_meta.len()).ok(),
            mtime_local: dest_meta
                .modified()
                .ok()
                .map(crate::engine::scan::epoch_millis),
            updated_at_remote: None,
            state: EntryState::Conflict,
        })?;
        let _ = self.state.log_activity(
            "download_version",
            path,
            &format!("download version copy to {candidate}"),
            epoch_now_secs(),
        );
        Ok(candidate)
    }

    /// Daftar "Dibagikan ke saya" dari server (berkas + folder).
    pub async fn list_shared_with_me(&self) -> Result<SharedWithMe, ServiceError> {
        let client = self.require_client()?;
        let server_url = self.config_snapshot().server_url;
        client
            .list_shared_with_me()
            .await
            .map_err(|e| map_client_error(e, &server_url))
    }

    /// Unduh satu berkas shared sebagai salinan lokal di
    /// `~/Downloads/Ravaa/<nama>`. Tidak mengubah server maupun
    /// folder sinkron. Mengembalikan path absolut salinannya.
    pub async fn download_shared_file(
        &self,
        file_id: &str,
        filename: &str,
    ) -> Result<String, ServiceError> {
        let client = self.require_client()?;
        let server_url = self.config_snapshot().server_url;
        let dir = downloads_dir();
        tokio::fs::create_dir_all(&dir).await.map_err(|e| {
            ServiceError::Message(format!("Failed to create {}: {e}", dir.display()))
        })?;
        let leaf = safe_leaf_name(filename);
        let (stem, ext) = match leaf.rsplit_once('.') {
            Some((stem, ext)) if !stem.is_empty() && !ext.is_empty() => {
                (stem.to_string(), Some(ext.to_string()))
            }
            _ => (leaf.clone(), None),
        };
        let mut candidate = leaf.clone();
        let mut n = 2_u32;
        while dir.join(&candidate).exists() {
            candidate = match &ext {
                Some(ext) => format!("{stem} ({n}).{ext}"),
                None => format!("{stem} ({n})"),
            };
            n += 1;
        }
        let dest = dir.join(&candidate);
        client
            .download_raw_to_file(file_id, &dest, 0)
            .await
            .map_err(|e| map_client_error(e, &server_url))?;
        let _ = self.state.log_activity(
            "download_shared",
            &leaf,
            &format!("download shared copy to {}", dest.display()),
            epoch_now_secs(),
        );
        Ok(dest.display().to_string())
    }

    /// Unduh rekursif satu folder shared ke `~/Downloads/Ravaa/<nama>/`.
    /// Mengembalikan path absolut folder tujuan.
    pub async fn download_shared_folder(
        &self,
        folder_id: &str,
        name: &str,
    ) -> Result<String, ServiceError> {
        let client = self.require_client()?;
        let server_url = self.config_snapshot().server_url;
        let dir = downloads_dir();
        tokio::fs::create_dir_all(&dir).await.map_err(|e| {
            ServiceError::Message(format!("Failed to create {}: {e}", dir.display()))
        })?;
        let leaf = safe_leaf_name(name);
        let mut dest = dir.join(&leaf);
        let mut n = 2_u32;
        while dest.exists() {
            dest = dir.join(format!("{leaf} ({n})"));
            n += 1;
        }
        let count = Self::download_folder_recursive(&client, &server_url, folder_id, &dest).await?;
        let _ = self.state.log_activity(
            "download_shared_folder",
            &leaf,
            &format!(
                "download shared folder to {} ({count} files)",
                dest.display()
            ),
            epoch_now_secs(),
        );
        Ok(dest.display().to_string())
    }

    /// Unduh rekursif isi satu folder server ke direktori lokal.
    async fn download_folder_recursive(
        client: &ServerClient,
        server_url: &str,
        folder_id: &str,
        dest_dir: &std::path::Path,
    ) -> Result<u64, ServiceError> {
        tokio::fs::create_dir_all(dest_dir).await.map_err(|e| {
            ServiceError::Message(format!("Failed to create {}: {e}", dest_dir.display()))
        })?;
        let listing = client
            .list_folder_all(Some(folder_id))
            .await
            .map_err(|e| map_client_error(e, server_url))?;
        let mut count: u64 = 0;
        for file in &listing.files {
            let dest = dest_dir.join(safe_leaf_name(&file.name));
            client
                .download_raw_to_file(&file.id, &dest, 0)
                .await
                .map_err(|e| map_client_error(e, server_url))?;
            count += 1;
        }
        for sub in &listing.folders {
            count += Box::pin(Self::download_folder_recursive(
                client,
                server_url,
                &sub.id,
                &dest_dir.join(safe_leaf_name(&sub.name)),
            ))
            .await?;
        }
        Ok(count)
    }

    /// Jalankan satu siklus sync penuh sekarang.
    ///
    /// Menolak bila sedang dijeda — pemanggil menampilkan pesan jeda,
    /// bukan menjalankan engine diam-diam di belakang pause.
    pub async fn sync_now(&self) -> Result<SyncReport, ServiceError> {
        if self.is_paused() {
            return Err(ServiceError::Message(
                "sync is paused — resume first to use Sync now".to_string(),
            ));
        }
        let config = self.config_snapshot();
        let client = self.require_client()?;
        self.syncing.store(true, Ordering::SeqCst);
        let result = run_sync(&client, &self.state, &config.sync_root)
            .await
            .map_err(|e| match e {
                SyncError::Client(ClientError::Transport(_)) => {
                    ServiceError::Message(friendly_transport_message(&config.server_url))
                }
                other => ServiceError::Sync(other),
            });
        self.syncing.store(false, Ordering::SeqCst);
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::TokenSource;

    fn test_config(dir: &std::path::Path) -> DevConfig {
        DevConfig {
            server_url: "http://127.0.0.1:1".into(),
            sync_root: dir.join("sync"),
            token: "ravaa_dummy-untuk-test-service".into(),
            token_source: TokenSource::Env,
            state_db_path: dir.join("state.db"),
        }
    }

    #[tokio::test]
    async fn service_status_awal_dan_pause() {
        let dir = tempfile::tempdir().expect("tempdir");
        let service = SyncService::new(test_config(dir.path())).expect("service baru");
        let status = service.status().await.expect("status");
        assert_eq!(status.entries, 0);
        assert_eq!(status.files_synced, 0);
        assert!(status.queue.is_empty());
        assert!(!status.paused);

        service.set_paused(true);
        assert!(service.is_paused());
        let err = service
            .sync_now()
            .await
            .expect_err("harus ditolak saat pause");
        assert!(err.to_string().contains("paused"), "{err}");

        service.set_paused(false);
        assert!(!service.is_paused());

        // Sync ke server mati (port 1 di config test) gagal dengan
        // pesan manusiawi, dan flag syncing reset sesudahnya.
        let err = service
            .sync_now()
            .await
            .expect_err("server mati harus gagal");
        assert!(err.to_string().contains("Could not connect"), "{err}");
        assert!(
            !service.is_syncing(),
            "flag syncing harus reset sesudah gagal"
        );
        let after = service.status().await.expect("status");
        assert!(!after.syncing);
    }

    #[tokio::test]
    async fn service_belum_ada_token_tetap_bisa_dibuka() {
        // UI pertama kali jalan belum punya token: status/Pengaturan
        // harus tetap bisa dibuka, hanya sync/me yang menolak dengan jelas.
        let dir = tempfile::tempdir().expect("tempdir");
        let mut config = test_config(dir.path());
        config.token = String::new();
        config.token_source = TokenSource::None;
        let service = SyncService::new(config).expect("service tanpa token");
        assert!(service.status().await.expect("status").queue.is_empty());
        let err = service
            .sync_now()
            .await
            .expect_err("sync tanpa token harus gagal");
        assert!(err.to_string().contains("not set"), "{err}");

        // Lalu kredensial pertama bisa diterapkan tanpa restart service.
        service
            .apply_credentials(
                "http://127.0.0.1:2713".into(),
                Some("ravaa_token-pertama".into()),
            )
            .expect("apply token pertama");
        assert_eq!(service.config_snapshot().token_source, TokenSource::Keyring);
    }

    #[tokio::test]
    async fn ganti_akun_membuang_state_lama_tapi_token_sama_menjaga() {
        let dir = tempfile::tempdir().expect("tempdir");
        let service = SyncService::new(test_config(dir.path())).expect("service baru");
        service
            .state
            .upsert_entry(&crate::state::Entry::new_file("a.txt"))
            .expect("insert entri");
        // Token sama persis: state dipertahankan.
        let current = service.config_snapshot().token;
        service
            .apply_credentials("http://127.0.0.1:1".into(), Some(current))
            .expect("apply token sama");
        assert!(service.state.get_entry("a.txt").expect("get").is_some());
        // Token berbeda (akun lain): state lama dibuang.
        service
            .apply_credentials(
                "http://127.0.0.1:1".into(),
                Some("ravaa_token-akun-lain".into()),
            )
            .expect("apply token lain");
        assert!(service.state.get_entry("a.txt").expect("get").is_none());
    }

    #[test]
    fn aktivitas_lama_diterjemahkan_saat_dibaca() {
        // Baris DB lama (sebelum string UI Inggris) dialihkan tampilannya.
        assert_eq!(
            translate_legacy_activity(
                "unduh salinan versi ke Folder Dari Windows/Test (versi 2026-12-31 07-54).txt"
            ),
            "download version copy to Folder Dari Windows/Test (version 2026-12-31 07-54).txt"
        );
        assert_eq!(
            translate_legacy_activity("upload baru               a.txt"),
            "new upload               a.txt"
        );
        assert_eq!(
            translate_legacy_activity("unduh folder shared ke Tim (3 berkas)"),
            "download shared folder to Tim (3 files)"
        );
        // Baris baru (sudah Inggris) tidak berubah.
        assert_eq!(
            translate_legacy_activity("download                  a.txt"),
            "download                  a.txt"
        );
    }

    #[tokio::test]
    async fn service_selective_roots_set_get_clear() {
        let dir = tempfile::tempdir().expect("tempdir");
        let service = SyncService::new(test_config(dir.path())).expect("service baru");
        assert_eq!(service.selective_roots().expect("get awal"), None);

        let stored = service
            .set_selective_roots(vec!["/Dokumen/".into(), "Foto".into(), "Dokumen".into()])
            .expect("set roots");
        assert_eq!(
            stored,
            Some(vec!["Dokumen".to_string(), "Foto".to_string()]),
            "normalisasi: slash dibuang dan duplikat digabung"
        );
        assert_eq!(service.selective_roots().expect("get sesudah set"), stored);
        let status = service.status().await.expect("status");
        assert_eq!(status.selective_roots, stored);

        assert!(service
            .set_selective_roots(vec!["../kabur".into()])
            .is_err());
        assert_eq!(
            service.selective_roots().expect("get sesudah gagal"),
            stored,
            "set yang gagal tidak boleh mengubah pilihan lama"
        );

        let cleared = service.set_selective_roots(vec![]).expect("clear");
        assert_eq!(cleared, None);
        assert_eq!(service.selective_roots().expect("get sesudah clear"), None);
    }

    #[tokio::test]
    async fn service_membuat_folder_sinkron_otomatis() {
        let dir = tempfile::tempdir().expect("tempdir");
        let mut config = test_config(dir.path());
        config.sync_root = dir.path().join("belum").join("ada");
        assert!(!config.sync_root.exists());
        let service = SyncService::new(config).expect("service baru");
        assert!(
            dir.path().join("belum/ada").is_dir(),
            "folder sinkron harus dibuat otomatis saat service dibuat"
        );

        let other = dir.path().join("pilihan-baru");
        service.set_sync_root(other.clone());
        assert!(other.is_dir(), "folder pilihan baru juga dibuat otomatis");
    }

    #[tokio::test]
    async fn versi_ditolak_untuk_entri_konflik() {
        let dir = tempfile::tempdir().expect("tempdir");
        let service = SyncService::new(test_config(dir.path())).expect("service baru");
        let mut entry = Entry::new_file("konflik.txt");
        entry.server_id = Some("f1".into());
        entry.state = EntryState::Conflict;
        service.state.upsert_entry(&entry).expect("upsert konflik");
        let err = service
            .list_versions("konflik.txt")
            .await
            .expect_err("konflik harus ditolak untuk riwayat");
        assert!(err.to_string().contains("is in conflict"), "{err}");
    }

    #[tokio::test]
    async fn login_ke_server_mati_pesannya_manusiawi() {
        let dir = tempfile::tempdir().expect("tempdir");
        let service = SyncService::new(test_config(dir.path())).expect("service baru");
        let err = service
            .login_and_store("http://127.0.0.1:1", "a@b.id", "salah")
            .await
            .expect_err("login ke port mati harus gagal");
        let text = err.to_string();
        assert!(text.contains("Could not connect"), "{text}");
        assert!(text.contains("127.0.0.1:1"), "{text}");
        assert!(
            !text.contains("transport:"),
            "teks mentah reqwest bocor: {text}"
        );
    }

    #[tokio::test]
    async fn service_ganti_kredensial_tanpa_restart() {
        let dir = tempfile::tempdir().expect("tempdir");
        let service = SyncService::new(test_config(dir.path())).expect("service baru");
        service
            .apply_credentials(
                "http://127.0.0.1:2713/".into(),
                Some("ravaa_token-baru".into()),
            )
            .expect("apply kredensial");
        let cfg = service.config_snapshot();
        assert_eq!(cfg.server_url, "http://127.0.0.1:2713");
        assert_eq!(cfg.token_source, TokenSource::Keyring);
        // URL tersimpan di meta agar restart aplikasi bisa menemukan
        // kembali token keyring untuk URL yang sama.
        assert_eq!(
            service.state.get_meta("ui_server_url").expect("meta"),
            Some("http://127.0.0.1:2713".to_string())
        );

        // Token kosong ditolak dan state lama tidak rusak.
        assert!(service
            .apply_credentials("http://127.0.0.1:2713".into(), Some("  ".into()))
            .is_err());
        let cfg2 = service.config_snapshot();
        assert_eq!(cfg2.token, cfg.token);
    }
}
