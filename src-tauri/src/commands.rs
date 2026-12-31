//! Perintah Tauri untuk UI — **tipis**: validasi + teruskan ke
//! `SyncService`/library engine, lalu bentuk hasil untuk frontend.
//! Tidak ada logika sync, jaringan, atau konflik di sini; semua di
//! library yang sama dengan CLI Milestone 1.
//!
//! Token hanya transit sesaat dari form Pengaturan ke keyring OS.
//! Tidak ada perintah yang mengembalikan token ke frontend.

use ravaa_drive_desktop::autostart;
use ravaa_drive_desktop::client::{FileVersionsResponse, SharedWithMe, StorageStats, UserInfo};
use ravaa_drive_desktop::engine::service::{ConflictChoice, ServiceStatus, SyncService};
use ravaa_drive_desktop::engine::sync::{QueueExecutionReport, SyncReport};
use ravaa_drive_desktop::token_store;
use serde::Serialize;
use std::path::PathBuf;
use std::sync::Arc;

/// Subset config yang aman ditampilkan UI (tanpa token).
#[derive(Debug, Serialize)]
pub struct PublicConfig {
    /// URL server aktif.
    pub server_url: String,
    /// Folder lokal sinkron.
    pub sync_root: String,
    /// Folder sinkron default (`~/Ravaa Drive`) untuk tombol reset UI.
    pub default_sync_root: String,
    /// Label sumber token ("keyring OS", "environment", …).
    pub token_source: String,
    /// Apakah token sudah diatur (boolean saja — bukan isinya).
    pub token_present: bool,
    /// Apakah sedang dijeda.
    pub paused: bool,
}

fn public_config(service: &SyncService) -> PublicConfig {
    let cfg = service.config_snapshot();
    PublicConfig {
        server_url: cfg.server_url.clone(),
        sync_root: cfg.sync_root.display().to_string(),
        default_sync_root: ravaa_drive_desktop::config::expand_home(std::path::Path::new(
            "~/Ravaa Drive",
        ))
        .display()
        .to_string(),
        token_source: cfg.token_source.label().to_string(),
        token_present: !cfg.token.trim().is_empty(),
        paused: service.is_paused(),
    }
}

/// Status ringkas: antrean, konflik, jeda (dari state DB lokal).
#[tauri::command]
pub async fn get_status(
    state: tauri::State<'_, Arc<SyncService>>,
) -> Result<ServiceStatus, String> {
    state.status().await.map_err(|e| e.to_string())
}

/// Uji koneksi + identitas token saat ini.
#[tauri::command]
pub async fn get_me(state: tauri::State<'_, Arc<SyncService>>) -> Result<UserInfo, String> {
    state.me().await.map_err(|e| e.to_string())
}

/// Jalankan satu siklus sync penuh sekarang (engine yang sama dengan CLI).
#[tauri::command]
pub async fn sync_now(state: tauri::State<'_, Arc<SyncService>>) -> Result<SyncReport, String> {
    state.sync_now().await.map_err(|e| e.to_string())
}

/// Selesaikan satu konflik tercatat dengan pilihan manual pengguna.
/// `choice`: `"local"` | `"remote"` | `"keep_both"`.
#[tauri::command]
pub async fn resolve_conflict(
    state: tauri::State<'_, Arc<SyncService>>,
    path: String,
    choice: String,
) -> Result<QueueExecutionReport, String> {
    let choice = match choice.as_str() {
        "local" => ConflictChoice::Local,
        "remote" => ConflictChoice::Remote,
        "keep_both" => ConflictChoice::KeepBoth,
        other => return Err(format!("pilihan resolusi tidak dikenal: {other}")),
    };
    state
        .resolve_conflict(&path, choice)
        .await
        .map_err(|e| e.to_string())
}

/// Daftar folder selective sync saat ini (`None` mencapai frontend
/// sebagai null = semua folder).
#[tauri::command]
pub fn get_selective_roots(
    state: tauri::State<'_, Arc<SyncService>>,
) -> Result<Option<Vec<String>>, String> {
    state.selective_roots().map_err(|e| e.to_string())
}

/// Atur selective sync (kosong = cabut pilihan, semua folder).
/// Folder yang dicabut dibekukan apa adanya di kedua sisi.
#[tauri::command]
pub fn set_selective_roots(
    state: tauri::State<'_, Arc<SyncService>>,
    roots: Vec<String>,
) -> Result<Option<Vec<String>>, String> {
    state.set_selective_roots(roots).map_err(|e| e.to_string())
}

/// Setelah login/simpan kredensial berhasil, jalankan sync pertama
/// di latar belakang bila token sudah ada — folder langsung terisi
/// dari server tanpa pengguna harus menekan Sync now secara manual.
fn spawn_initial_sync(state: &Arc<SyncService>) {
    if state.config_snapshot().token.trim().is_empty() {
        return;
    }
    let service = state.clone();
    tauri::async_runtime::spawn(async move {
        let _ = service.sync_now().await;
    });
}

/// Login email+password: server membuat token perangkat baru, disimpan
/// ke keyring OS, langsung berlaku. Password hanya transit di memori.
/// `sync_root` dari form diterapkan dulu (folder dibuat otomatis),
/// lalu sync pertama berjalan di latar belakang sesudah sukses.
#[tauri::command]
pub async fn login(
    state: tauri::State<'_, Arc<SyncService>>,
    server_url: String,
    email: String,
    password: String,
    sync_root: String,
) -> Result<UserInfo, String> {
    let root = sync_root.trim();
    if !root.is_empty() {
        state.set_sync_root(PathBuf::from(root));
    }
    let user = state
        .login_and_store(&server_url, &email, &password)
        .await
        .map_err(|e| e.to_string())?;
    spawn_initial_sync(state.inner());
    Ok(user)
}

/// Keluar akun: hapus token perangkat dari keyring OS untuk server
/// aktif dan kosongkan client di memori (engine ikut dijeda).
#[tauri::command]
pub fn logout(state: tauri::State<'_, Arc<SyncService>>) -> Result<(), String> {
    state.logout().map_err(|e| e.to_string())
}

/// Sematkan folder sinkron ke sidebar file manager OS (Linux: bookmark
/// GTK/KDE; platform lain saat ini `false` — lihat modul `bookmarks`).
#[tauri::command]
pub fn pin_to_sidebar(state: tauri::State<'_, Arc<SyncService>>) -> Result<bool, String> {
    state.pin_sync_root_to_sidebar().map_err(|e| e.to_string())
}

/// Statistik penyimpanan akun (meter kuota di sidebar UI).
#[tauri::command]
pub async fn get_storage_stats(
    state: tauri::State<'_, Arc<SyncService>>,
) -> Result<StorageStats, String> {
    state.storage_stats().await.map_err(|e| e.to_string())
}

/// Daftar "Dibagikan ke saya" dari server (tab Dibagikan).
#[tauri::command]
pub async fn get_shared_with_me(
    state: tauri::State<'_, Arc<SyncService>>,
) -> Result<SharedWithMe, String> {
    state.list_shared_with_me().await.map_err(|e| e.to_string())
}

/// Unduh salinan satu berkas shared ke ~/Downloads/Ravaa.
#[tauri::command]
pub async fn download_shared_file(
    state: tauri::State<'_, Arc<SyncService>>,
    file_id: String,
    filename: String,
) -> Result<String, String> {
    state
        .download_shared_file(&file_id, &filename)
        .await
        .map_err(|e| e.to_string())
}

/// Unduh rekursif satu folder shared ke ~/Downloads/Ravaa.
#[tauri::command]
pub async fn download_shared_folder(
    state: tauri::State<'_, Arc<SyncService>>,
    folder_id: String,
    name: String,
) -> Result<String, String> {
    state
        .download_shared_folder(&folder_id, &name)
        .await
        .map_err(|e| e.to_string())
}

/// Daftar versi server untuk satu berkas tersinkron (tab Riwayat).
#[tauri::command]
pub async fn get_file_versions(
    state: tauri::State<'_, Arc<SyncService>>,
    path: String,
) -> Result<FileVersionsResponse, String> {
    state.list_versions(&path).await.map_err(|e| e.to_string())
}

/// Pulihkan versi lama: server menukar isinya, lalu unduhan antrean
/// mengambilnya ke lokal. Mengembalikan laporan eksekusi antrean.
#[tauri::command]
pub async fn restore_file_version(
    state: tauri::State<'_, Arc<SyncService>>,
    path: String,
    version_id: String,
) -> Result<QueueExecutionReport, String> {
    state
        .restore_version(&path, &version_id)
        .await
        .map_err(|e| e.to_string())
}

/// Unduh satu versi lama sebagai salinan lokal `(versi <tanggal>)`;
/// mengembalikan path relatif salinannya.
#[tauri::command]
pub async fn download_file_version(
    state: tauri::State<'_, Arc<SyncService>>,
    path: String,
    version_id: String,
) -> Result<String, String> {
    state
        .download_version_copy(&path, &version_id)
        .await
        .map_err(|e| e.to_string())
}

/// Jeda/lanjutkan sinkronisasi manual.
#[tauri::command]
pub fn set_paused(state: tauri::State<'_, Arc<SyncService>>, paused: bool) -> bool {
    state.set_paused(paused);
    state.is_paused()
}

/// Config publik untuk form Pengaturan.
#[tauri::command]
pub fn get_public_config(state: tauri::State<'_, Arc<SyncService>>) -> PublicConfig {
    public_config(&state)
}

/// Simpan pengaturan dari form Pengaturan.
///
/// Token yang diisi form disimpan **hanya ke keyring OS** (per URL
/// server), lalu langsung berlaku di service tanpa restart. Form
/// mengosongkan field token sesudah simpan — UI tidak pernah menerima
/// token kembali.
#[tauri::command]
pub fn save_settings(
    state: tauri::State<'_, Arc<SyncService>>,
    server_url: String,
    token: Option<String>,
    sync_root: String,
) -> Result<PublicConfig, String> {
    let token_input = token
        .map(|t| t.trim().to_string())
        .filter(|t| !t.is_empty());
    if let Some(token) = &token_input {
        token_store::set_token(&server_url, token)
            .map_err(|e| token_store::friendly_message(&e))?;
    }
    state
        .apply_credentials(server_url, token_input)
        .map_err(|e| e.to_string())?;
    let root = sync_root.trim();
    if !root.is_empty() {
        let root_path = PathBuf::from(root);
        std::fs::create_dir_all(&root_path).map_err(|e| {
            format!(
                "Tidak bisa membuat folder sinkron {}: {e}",
                root_path.display()
            )
        })?;
        state.set_sync_root(root_path);
    }
    // Token sudah ada (baru disimpan / keyring): isi folder dari
    // server langsung di latar belakang, seperti selesai login.
    spawn_initial_sync(state.inner());
    Ok(public_config(&state))
}

/// Status autostart saat login untuk binary yang sedang berjalan.
#[tauri::command]
pub fn get_autostart() -> Result<bool, String> {
    let exec = autostart::current_exe_path().map_err(|e| e.to_string())?;
    Ok(autostart::is_enabled(&exec))
}

/// Pasang/lepas autostart saat login.
#[tauri::command]
pub fn set_autostart(enabled: bool) -> Result<bool, String> {
    let exec = autostart::current_exe_path().map_err(|e| e.to_string())?;
    autostart::set_enabled(enabled, &exec).map_err(|e| e.to_string())?;
    Ok(autostart::is_enabled(&exec))
}

/// Buka folder sinkron di file manager OS.
#[tauri::command]
pub fn open_sync_root(state: tauri::State<'_, Arc<SyncService>>) -> Result<(), String> {
    let root = state.config_snapshot().sync_root;
    std::fs::create_dir_all(&root)
        .map_err(|e| format!("Tidak bisa membuat folder sinkron {}: {e}", root.display()))?;
    let mut cmd = if cfg!(target_os = "windows") {
        let mut c = std::process::Command::new("explorer");
        c.arg(&root);
        c
    } else if cfg!(target_os = "macos") {
        let mut c = std::process::Command::new("open");
        c.arg(&root);
        c
    } else {
        let mut c = std::process::Command::new("xdg-open");
        c.arg(&root);
        c
    };
    cmd.spawn().map_err(|e| e.to_string())?;
    Ok(())
}
