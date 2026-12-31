//! Orkestrasi satu siklus sync manual (Milestone 1): resume antrean →
//! scan+diff → enqueue → eksekusi. Dipakai CLI `sync`; UI/watcher M2/M3
//! akan memanggil fungsi yang sama (tidak ada jalur eksekusi kedua).
//!
//! Urutan siklus disengaja:
//! 1. antrean lama dijalankan dulu (restart di tengah jalan melanjutkan
//!    pekerjaan kemarin, bukan membuangnya);
//! 2. rencana baru dibangun dari scan segar (base sesudah langkah 1);
//! 3. operasi rencana masuk antrean — deduplikasi terhadap antrean yang
//!    ada supaya sync berulang tidak menggandakan operasi yang sama;
//! 4. `refresh_state`/`drop_base` diselesaikan langsung ke state
//!    (tanpa jaringan; buktinya sudah ada di hash kedua sisi);
//! 5. antrean dijalankan lagi sampai yang due habis.
//!
//! Kegagalan satu operasi tidak menghentikan operasi lain (masing-masing
//! punya retry/backoff sendiri di antrean). Pengecualian: `401` — token
//! dicabut/kedaluwarsa berarti seluruh sesi mati; siklus berhenti,
//! antrean utuh, state tidak maju.

use crate::client::{ClientError, RemoteFile, ServerClient};
use crate::engine::diff::{build_plan, Conflict, SyncPlan};
use crate::engine::queue::Operation;
use crate::engine::scan::{
    epoch_millis, find_paused_dirs, hash_file_sha256, leaf_name, parent_rel, remote_tree_to_paths,
    scan_local, scan_remote, ScanError,
};
use crate::state::{epoch_now_secs, Entry, EntryKind, EntryState, StateDb, StateError};
use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};

/// Error orkestrasi sync.
#[derive(Debug, thiserror::Error)]
pub enum SyncError {
    /// Error API/jaringan server (termasuk 401 khusus).
    #[error(transparent)]
    Client(#[from] ClientError),
    /// Error state DB.
    #[error(transparent)]
    State(#[from] StateError),
    /// Error scan lokal/remote.
    #[error(transparent)]
    Scan(#[from] ScanError),
    /// Error IO lain (membuat folder sinkron, dsb.).
    #[error(transparent)]
    Io(#[from] std::io::Error),
    /// Kondisi lain yang dilaporkan apa adanya.
    #[error("{0}")]
    Message(String),
}

/// Kegagalan satu operasi antrean pada satu putaran eksekusi.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct QueueFailure {
    /// ID baris antrean.
    pub queue_id: i64,
    /// Nama operasi (`queue.op`).
    pub op: String,
    /// Pesan kegagalan (juga tersimpan di `queue.last_error`).
    pub error: String,
}

/// Laporan eksekusi antrean (satu panggilan [`execute_due_queue`]).
#[derive(Debug, Default, Clone, PartialEq, serde::Serialize)]
pub struct QueueExecutionReport {
    /// Operasi yang selesai (terkonfirmasi) pada putaran ini.
    pub completed: usize,
    /// Operasi yang gagal dan tetap di antrean untuk retry.
    pub failures: Vec<QueueFailure>,
}

/// Laporan satu siklus [`run_sync`] penuh.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct SyncReport {
    /// Jumlah operasi rencana segar (termasuk refresh/drop).
    pub planned_ops: usize,
    /// Operasi baru yang masuk antrean pada siklus ini.
    pub enqueued: usize,
    /// Total operasi antrean yang diselesaikan sesi ini (resume + baru).
    pub completed: usize,
    /// Kegagalan operasi pada sesi ini (tetap di antrean, retry terjadwal).
    pub failures: Vec<QueueFailure>,
    /// Entri yang base-nya disegarkan tanpa transfer.
    pub refreshed: usize,
    /// Entri yang dibuang dari base (hilang di kedua sisi).
    pub dropped: usize,
    /// Entri yang ditandai konflik di state pada siklus ini (M4).
    pub marked_conflicts: usize,
    /// Konflik dari rencana segar — tidak ada yang ditimpa karenanya.
    pub conflicts: Vec<Conflict>,
    /// Sisa isi antrean setelah siklus (retry mendatang / belum due).
    pub pending_queue: usize,
}

/// Hasil internal satu handler operasi: cara menuntaskan transaksi state.
enum Completion {
    Upsert(Entry),
    UpsertTwo(Entry, Entry),
    UpsertAndDelete {
        entry: Entry,
        delete_path: Option<String>,
    },
    DeleteEntry(String),
    MoveEntry {
        from: String,
        entry: Entry,
    },
    None,
}

/// Error satu handler operasi.
#[derive(Debug, thiserror::Error)]
enum DispatchError {
    /// Error API/jaringan (401 terdeteksi pemanggil dari varian ini).
    #[error(transparent)]
    Client(#[from] ClientError),
    /// Error baca/tulis disk lokal.
    #[error(transparent)]
    Io(#[from] std::io::Error),
    /// Error state DB saat handler membaca (lookup induk/entri).
    #[error(transparent)]
    State(#[from] StateError),
    /// Kegagalan terstruktur lain (tidak ditemukan, verifikasi gagal…).
    #[error("{0}")]
    Message(String),
}

fn dispatch_message(text: impl Into<String>) -> DispatchError {
    DispatchError::Message(text.into())
}

/// Path absolut untuk path relatif sinkron (pemisah `/` di state).
fn abs_path(root: &Path, rel: &str) -> PathBuf {
    rel.split('/')
        .filter(|part| !part.is_empty())
        .fold(root.to_path_buf(), |acc, part| acc.join(part))
}

/// Path `.part` untuk satu file tujuan: `<nama>.part` di folder yang sama
/// (rename dalam direktori yang sama selalu atomik di-filesystem yang sama).
fn part_path(dest: &Path) -> PathBuf {
    let mut os = dest.as_os_str().to_owned();
    os.push(".part");
    PathBuf::from(os)
}

/// ID server folder induk; `None` (root) → `None`.
///
/// Bila induk belum terkonfirmasi server (entri tak ada / tanpa server_id),
/// operasi gagal sebagai Message agar masuk retry — antrean mengeksekusi
/// berurutan, operasi pembuat folder induk selalu lebih dulu di rencana.
fn server_id_for_parent(
    state: &StateDb,
    parent_path: Option<&str>,
) -> Result<Option<String>, DispatchError> {
    match parent_path {
        None => Ok(None),
        Some(parent) => {
            let entry = state.get_entry(parent)?.ok_or_else(|| {
                dispatch_message(format!("parent folder is not in state: {parent}"))
            })?;
            entry
                .server_id
                .ok_or_else(|| {
                    dispatch_message(format!(
                        "parent folder is not yet confirmed on the server: {parent}"
                    ))
                })
                .map(Some)
        }
    }
}

/// Kunci meta state DB untuk selective sync (Milestone 5).
pub const SELECTIVE_ROOTS_META_KEY: &str = "selective_sync_roots";

/// Baca daftar folder terpilih selective sync dari state DB.
/// `None` = selective sync nonaktif (semua folder disinkronkan — default).
pub fn selective_roots(state: &StateDb) -> Result<Option<Vec<String>>, SyncError> {
    match state.get_meta(SELECTIVE_ROOTS_META_KEY)? {
        None => Ok(None),
        Some(raw) => {
            let parsed: Vec<String> = serde_json::from_str(&raw)
                .map_err(|e| SyncError::Message(format!("meta selective_sync_roots rusak: {e}")))?;
            Ok(Some(parsed))
        }
    }
}

/// Normalisasi satu pemilih folder: trim, `\`→`/`, tanpa leading/trailing
/// slash; `""`/`.` berarti root. Segmen `..` dan kosong di tengah ditolak
/// (pemilih harus path relatif bersih di dalam folder sinkron).
fn normalize_selector(raw: &str) -> Result<String, SyncError> {
    let trimmed = raw.trim().replace('\\', "/");
    let trimmed = trimmed.trim_matches('/');
    if trimmed.is_empty() || trimmed == "." {
        return Ok(String::new());
    }
    if trimmed.split('/').any(|seg| seg.is_empty() || seg == "..") {
        return Err(SyncError::Message(format!(
            "invalid folder selector (must be a clean relative path): {raw:?}"
        )));
    }
    Ok(trimmed.to_string())
}

/// Tulis (atau cabut dengan `None`) daftar selective sync di state DB.
/// Daftar kosong setelah normalisasi diperlakukan sebagai cabut —
/// tidak ada keadaan "pilih tidak ada folder" yang membingungkan.
pub fn set_selective_roots(
    state: &StateDb,
    roots: Option<&[String]>,
) -> Result<Option<Vec<String>>, SyncError> {
    let Some(list) = roots else {
        state.delete_meta(SELECTIVE_ROOTS_META_KEY)?;
        return Ok(None);
    };
    let mut normalized: Vec<String> = Vec::new();
    for raw in list {
        let n = normalize_selector(raw)?;
        if !normalized.contains(&n) {
            normalized.push(n);
        }
    }
    if normalized.is_empty() {
        state.delete_meta(SELECTIVE_ROOTS_META_KEY)?;
        return Ok(None);
    }
    let json = serde_json::to_string(&normalized)
        .map_err(|e| SyncError::Message(format!("failed to serialize selective roots: {e}")))?;
    state.set_meta(SELECTIVE_ROOTS_META_KEY, &json)?;
    Ok(Some(normalized))
}

/// Apakah `path` termasuk salah satu folder terpilih?
/// Pemilih `""` (root) memilih semuanya.
fn is_selected(path: &str, roots: &[String]) -> bool {
    roots
        .iter()
        .any(|root| root.is_empty() || path == root || path.starts_with(&format!("{root}/")))
}

/// Buat rencana sync dari scan segar — tanpa enqueue/eksekusi apa pun.
/// Inilah mode laporan CLI `plan`.
pub async fn collect_plan(
    client: &ServerClient,
    state: &StateDb,
    root: &Path,
) -> Result<SyncPlan, SyncError> {
    let base: BTreeMap<String, Entry> = state
        .list_entries()?
        .into_iter()
        .map(|e| (e.path.clone(), e))
        .collect();
    let mut local = scan_local(root, &base).await?;
    let tree = scan_remote(client, None).await?;
    let mut remote = remote_tree_to_paths(&tree)?;
    let mut base = base;
    // Selective sync (opt-in, M5): hanya path di bawah folder terpilih
    // yang masuk diff. Yang di luar dibekukan apa adanya — tidak
    // diupload, tidak diunduh, tidak dihapus di kedua sisi — sampai
    // dipilih lagi. Mencabut pilihan tidak menghapus apa pun.
    if let Some(roots) = selective_roots(state)? {
        base.retain(|path, _| is_selected(path, &roots));
        local.retain(|path, _| is_selected(path, &roots));
        remote.retain(|path, _| is_selected(path, &roots));
    }
    let paused_prefixes = find_paused_dirs(root)?;
    Ok(build_plan(&base, &local, &remote, &paused_prefixes))
}

/// Masukkan operasi queueable dari rencana ke antrean persisten.
///
/// Deduplikasi terhadap isi antrean sekarang (op + payload persis sama
/// tidak dimasukkan ulang) — kunci anti-duplikat saat sync dijalankan
/// berulang selama operasi lama masih menunggu retry.
pub fn enqueue_plan(state: &StateDb, plan: &SyncPlan) -> Result<usize, SyncError> {
    let mut existing: HashSet<(String, String)> = state
        .list_queue()?
        .into_iter()
        .map(|r| (r.op, r.payload_json))
        .collect();
    let now = epoch_now_secs();
    let mut enqueued = 0_usize;
    for op in plan.ops.iter().filter(|op| op.is_queueable()) {
        let payload = serde_json::to_string(op)
            .map_err(|e| SyncError::Message(format!("failed to serialize operation: {e}")))?;
        let key = (op.kind_name().to_string(), payload.clone());
        if existing.insert(key) {
            state.enqueue(op.kind_name(), &payload, now)?;
            enqueued += 1;
        }
    }
    Ok(enqueued)
}

/// Bangun rencana segar dan masukkan operasinya ke antrean (tanpa eksekusi).
/// Dipisah dari [`run_sync`] agar batas simpannya terlihat jelas di test:
/// enqueue dulu, baru eksekusi — proses mati di antaranya pun aman.
pub async fn plan_and_enqueue(
    client: &ServerClient,
    state: &StateDb,
    root: &Path,
) -> Result<(SyncPlan, usize), SyncError> {
    let plan = collect_plan(client, state, root).await?;
    let enqueued = enqueue_plan(state, &plan)?;
    Ok((plan, enqueued))
}

/// File terunduh yang sudah terverifikasi penuh (isi + metadata).
struct DownloadedFile {
    hash: String,
    size: Option<i64>,
    mtime_local: Option<i64>,
}

/// Upload satu file + bangun entri Synced-nya.
/// Hash & metadata dicatat **sebelum** upload: entri state harus
/// menggambarkan byte yang persis kita kirim.
async fn upload_and_entry(
    client: &ServerClient,
    state: &StateDb,
    root: &Path,
    path: &str,
    folder_path: Option<&str>,
    overwrite: bool,
) -> Result<Entry, DispatchError> {
    let abs = abs_path(root, path);
    let metadata = tokio::fs::metadata(&abs).await?;
    if !metadata.is_file() {
        return Err(dispatch_message(format!(
            "local file missing or not a file: {path}"
        )));
    }
    let content_hash = hash_file_sha256(&abs).await?;
    let parent_sid = server_id_for_parent(state, folder_path)?;
    let mode = if overwrite { Some("overwrite") } else { None };
    let uploaded = client
        .upload_file(&abs, parent_sid.as_deref(), mode)
        .await?;
    Ok(Entry {
        path: path.to_string(),
        server_id: Some(uploaded.id),
        kind: EntryKind::File,
        content_hash: Some(content_hash),
        size: i64::try_from(metadata.len()).ok(),
        mtime_local: metadata.modified().ok().map(epoch_millis),
        updated_at_remote: uploaded.updated_at,
        state: EntryState::Synced,
    })
}

/// Download `server_id` ke `dest` lewat `.part` + verifikasi + rename.
/// Resume dari `.part` lama hanya bila ukuran server belum menyusut.
/// Tujuan tidak disentuh sampai isi terverifikasi (ukuran, dan hash
/// bila server mengetahuinya); gagal verifikasi membuang `.part`.
async fn download_verified(
    client: &ServerClient,
    server_id: &str,
    dest: &Path,
    expected_size: Option<i64>,
    expected_hash: Option<&str>,
) -> Result<DownloadedFile, DispatchError> {
    if let Some(parent) = dest.parent() {
        tokio::fs::create_dir_all(parent).await?;
    }
    let part = part_path(dest);
    let mut resume_from = tokio::fs::metadata(&part)
        .await
        .map(|m| m.len())
        .unwrap_or(0);
    if let Some(expected) = expected_size {
        if expected >= 0 && resume_from > expected as u64 {
            // Server menyusut sejak .part dibuat: resume hanya akan
            // mencampur dua versi. Buang, mulai dari nol.
            let _ = tokio::fs::remove_file(&part).await;
            resume_from = 0;
        }
    }
    client
        .download_raw_to_file(server_id, &part, resume_from)
        .await?;
    let part_len = tokio::fs::metadata(&part).await?.len();
    if let Some(expected) = expected_size {
        if expected < 0 || part_len != expected as u64 {
            let _ = tokio::fs::remove_file(&part).await;
            return Err(dispatch_message(format!(
                "download size mismatch for {} ({part_len} != {expected})",
                dest.display()
            )));
        }
    }
    let hash = hash_file_sha256(&part).await?;
    if let Some(expected_hash) = expected_hash {
        if hash != expected_hash {
            let _ = tokio::fs::remove_file(&part).await;
            return Err(dispatch_message(format!(
                "download hash mismatch for {} with the server",
                dest.display()
            )));
        }
    }
    if dest.exists() {
        if dest.is_dir() {
            return Err(dispatch_message(format!(
                "download destination is a folder: {}",
                dest.display()
            )));
        }
        tokio::fs::remove_file(dest).await?;
    }
    tokio::fs::rename(&part, dest).await?;
    let dest_meta = tokio::fs::metadata(dest).await?;
    Ok(DownloadedFile {
        hash,
        size: i64::try_from(dest_meta.len()).ok(),
        mtime_local: dest_meta.modified().ok().map(epoch_millis),
    })
}

/// Hapus satu file; tidak ada di disk bukan error (idempotent retry).
async fn remove_file_if_exists(path: &Path) -> Result<(), DispatchError> {
    match tokio::fs::remove_file(path).await {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(DispatchError::Io(e)),
    }
}

/// Terapkan satu handler operasi; kembalikan cara menuntaskan state-nya.
/// Transaksi state-nya sendiri dilakukan pemanggil lewat `complete_op*`.
async fn dispatch(
    client: &ServerClient,
    state: &StateDb,
    root: &Path,
    op: &Operation,
) -> Result<Completion, DispatchError> {
    match op {
        Operation::CreateFolderRemote { path } => {
            let parent_sid = server_id_for_parent(state, parent_rel(path).as_deref())?;
            let folder = client
                .create_folder(leaf_name(path), parent_sid.as_deref())
                .await?;
            Ok(Completion::Upsert(Entry {
                path: path.clone(),
                server_id: Some(folder.id),
                kind: EntryKind::Folder,
                content_hash: None,
                size: None,
                mtime_local: None,
                updated_at_remote: folder.updated_at,
                state: crate::state::EntryState::Synced,
            }))
        }
        Operation::CreateFolderLocal {
            path,
            server_id,
            updated_at_remote,
        } => {
            tokio::fs::create_dir_all(abs_path(root, path)).await?;
            Ok(Completion::Upsert(Entry {
                path: path.clone(),
                server_id: Some(server_id.clone()),
                kind: EntryKind::Folder,
                content_hash: None,
                size: None,
                mtime_local: None,
                updated_at_remote: updated_at_remote.clone(),
                state: crate::state::EntryState::Synced,
            }))
        }
        Operation::Upload {
            path,
            folder_path,
            overwrite,
        } => Ok(Completion::Upsert(
            upload_and_entry(
                client,
                state,
                root,
                path,
                folder_path.as_deref(),
                *overwrite,
            )
            .await?,
        )),
        Operation::Download {
            path,
            server_id,
            expected_size,
            expected_hash,
            updated_at_remote,
            mark_conflict,
        } => {
            let dest = abs_path(root, path);
            let downloaded = download_verified(
                client,
                server_id,
                &dest,
                *expected_size,
                expected_hash.as_deref(),
            )
            .await?;
            Ok(Completion::Upsert(Entry {
                path: path.clone(),
                server_id: Some(server_id.clone()),
                kind: EntryKind::File,
                content_hash: Some(downloaded.hash),
                size: downloaded.size,
                mtime_local: downloaded.mtime_local,
                updated_at_remote: updated_at_remote.clone(),
                state: if *mark_conflict {
                    EntryState::Conflict
                } else {
                    EntryState::Synced
                },
            }))
        }
        Operation::PreserveRemoteCopy {
            path,
            copy_path,
            server_id,
            expected_size,
            expected_hash,
            updated_at_remote,
        } => {
            let dest = abs_path(root, copy_path);
            // Retry setelah mati tepat sesudah rename: salinan sudah ada
            // utuh — verifikasi isinya dan anggap selesai, jangan unduh
            // ulang menimpa.
            let downloaded = if dest.is_file() {
                let existing_hash = hash_file_sha256(&dest).await?;
                let meta = tokio::fs::metadata(&dest).await?;
                let matches = match expected_hash {
                    Some(expected) => existing_hash == *expected,
                    None => expected_size
                        .map(|e| e >= 0 && meta.len() == e as u64)
                        .unwrap_or(true),
                };
                if !matches {
                    return Err(dispatch_message(format!(
                        "conflict copy already exists with different content: {copy_path}"
                    )));
                }
                DownloadedFile {
                    hash: existing_hash,
                    size: i64::try_from(meta.len()).ok(),
                    mtime_local: meta.modified().ok().map(epoch_millis),
                }
            } else {
                download_verified(
                    client,
                    server_id,
                    &dest,
                    *expected_size,
                    expected_hash.as_deref(),
                )
                .await?
            };
            Ok(Completion::UpsertTwo(
                Entry {
                    path: path.clone(),
                    server_id: Some(server_id.clone()),
                    kind: EntryKind::File,
                    content_hash: Some(downloaded.hash.clone()),
                    size: expected_size.or(downloaded.size),
                    mtime_local: None,
                    updated_at_remote: updated_at_remote.clone(),
                    state: EntryState::Conflict,
                },
                Entry {
                    path: copy_path.clone(),
                    server_id: None,
                    kind: EntryKind::File,
                    content_hash: Some(downloaded.hash),
                    size: downloaded.size,
                    mtime_local: downloaded.mtime_local,
                    updated_at_remote: updated_at_remote.clone(),
                    state: EntryState::Conflict,
                },
            ))
        }
        Operation::ResolveLocal { path, copy_path } => {
            // Pakai versi lokal: orisinal ditimpa di server (mode
            // overwrite aman juga bila server sudah tidak punya file
            // itu — server membuat file baru), lalu salinan dibuang.
            let entry =
                upload_and_entry(client, state, root, path, parent_rel(path).as_deref(), true)
                    .await?;
            if let Some(copy) = copy_path {
                remove_file_if_exists(&abs_path(root, copy)).await?;
            }
            Ok(Completion::UpsertAndDelete {
                entry,
                delete_path: copy_path.clone(),
            })
        }
        Operation::ResolveRemote {
            path,
            copy_path,
            server_id,
            expected_size,
            expected_hash,
            updated_at_remote,
        } => {
            let dest = abs_path(root, path);
            let downloaded = download_verified(
                client,
                server_id,
                &dest,
                *expected_size,
                expected_hash.as_deref(),
            )
            .await?;
            if let Some(copy) = copy_path {
                remove_file_if_exists(&abs_path(root, copy)).await?;
            }
            Ok(Completion::UpsertAndDelete {
                entry: Entry {
                    path: path.clone(),
                    server_id: Some(server_id.clone()),
                    kind: EntryKind::File,
                    content_hash: Some(downloaded.hash),
                    size: downloaded.size,
                    mtime_local: downloaded.mtime_local,
                    updated_at_remote: updated_at_remote.clone(),
                    state: EntryState::Synced,
                },
                delete_path: copy_path.clone(),
            })
        }
        Operation::KeepBoth { path, copy_path } => {
            // Salinan dulu (file baru), orisinal kemudian — retry aman:
            // upload salinan kedua ber-409 ditoleransi bila listing
            // server membuktikan salinan itu memang hasil percobaan lalu.
            let copy_abs = abs_path(root, copy_path);
            let copy_meta = tokio::fs::metadata(&copy_abs).await?;
            if !copy_meta.is_file() {
                return Err(dispatch_message(format!(
                    "conflict copy missing or not a file: {copy_path}"
                )));
            }
            let copy_hash = hash_file_sha256(&copy_abs).await?;
            let copy_parent_sid = server_id_for_parent(state, parent_rel(copy_path).as_deref())?;
            let (copy_sid, copy_updated) = match client
                .upload_file(&copy_abs, copy_parent_sid.as_deref(), None)
                .await
            {
                Ok(uploaded) => (uploaded.id, uploaded.updated_at),
                Err(ClientError::Api { status: 409, .. }) => {
                    let listing = client.list_folder_all(copy_parent_sid.as_deref()).await?;
                    let found: Option<&RemoteFile> = listing.files.iter().find(|f| {
                        f.name == leaf_name(copy_path) && f.file_size == copy_meta.len() as i64
                    });
                    match found {
                        Some(f) => (f.id.clone(), f.updated_at.clone()),
                        None => {
                            return Err(dispatch_message(format!(
                                    "conflict copy upload rejected by server (409) and copy not found in listing: {copy_path}"
                                )));
                        }
                    }
                }
                Err(e) => return Err(DispatchError::Client(e)),
            };
            let copy_entry = Entry {
                path: copy_path.clone(),
                server_id: Some(copy_sid),
                kind: EntryKind::File,
                content_hash: Some(copy_hash),
                size: i64::try_from(copy_meta.len()).ok(),
                mtime_local: copy_meta.modified().ok().map(epoch_millis),
                updated_at_remote: copy_updated,
                state: EntryState::Synced,
            };
            let original_entry =
                upload_and_entry(client, state, root, path, parent_rel(path).as_deref(), true)
                    .await?;
            Ok(Completion::UpsertTwo(original_entry, copy_entry))
        }
        Operation::DeleteLocal { path, kind } => {
            let abs = abs_path(root, path);
            let result = match kind {
                EntryKind::File => tokio::fs::remove_file(&abs).await,
                EntryKind::Folder => tokio::fs::remove_dir(&abs).await,
            };
            match result {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(DispatchError::Io(e)),
            }
            Ok(Completion::DeleteEntry(path.clone()))
        }
        Operation::TrashRemote {
            path,
            server_id,
            kind,
        } => {
            match kind {
                EntryKind::File => {
                    client.trash_file(server_id).await?;
                }
                EntryKind::Folder => {
                    client.trash_folder(server_id).await?;
                }
            }
            Ok(Completion::DeleteEntry(path.clone()))
        }
        Operation::RenameLocal {
            from,
            to,
            server_id: _,
            updated_at_remote,
        } => {
            let from_abs = abs_path(root, from);
            let to_abs = abs_path(root, to);
            if from_abs.exists() {
                if to_abs.exists() {
                    // Rename tidak boleh menimpa file lokal apa pun.
                    return Err(dispatch_message(format!(
                        "local rename destination already exists: {to}"
                    )));
                }
                if let Some(parent) = to_abs.parent() {
                    tokio::fs::create_dir_all(parent).await?;
                }
                tokio::fs::rename(&from_abs, &to_abs).await?;
            } else if !to_abs.exists() {
                return Err(dispatch_message(format!(
                    "local rename source not found: {from}"
                )));
            }
            // Jalan kedua di atas = rename sudah terjadi pada percobaan
            // sebelumnya yang mati sebelum complete_op (restart-safe).
            let mut entry = state
                .get_entry(from)?
                .ok_or_else(|| dispatch_message(format!("origin entry is not in state: {from}")))?;
            entry.path = to.clone();
            if updated_at_remote.is_some() {
                entry.updated_at_remote = updated_at_remote.clone();
            }
            Ok(Completion::MoveEntry {
                from: from.clone(),
                entry,
            })
        }
        Operation::MoveRemote {
            server_id,
            from_path,
            to_path,
        } => {
            let mut entry = state.get_entry(from_path)?.ok_or_else(|| {
                dispatch_message(format!("origin entry is not in state: {from_path}"))
            })?;
            let from_parent = parent_rel(from_path);
            let to_parent = parent_rel(to_path);
            if from_parent != to_parent {
                let target_sid = server_id_for_parent(state, to_parent.as_deref())?;
                let moved = client
                    .bulk_move(std::slice::from_ref(server_id), target_sid.as_deref())
                    .await?;
                if moved.moved < 1 {
                    return Err(dispatch_message(format!(
                        "server did not move {from_path} (moved=0)"
                    )));
                }
            }
            if leaf_name(from_path) != leaf_name(to_path) {
                let renamed = client.rename_file(server_id, leaf_name(to_path)).await?;
                if let Some(updated) = renamed.updated_at {
                    entry.updated_at_remote = Some(updated);
                }
            }
            entry.path = to_path.clone();
            Ok(Completion::MoveEntry {
                from: from_path.clone(),
                entry,
            })
        }
        // Refresh/Drop tidak pernah di-dispatch (tidak masuk antrean).
        Operation::RefreshState { .. }
        | Operation::DropBase { .. }
        | Operation::MarkConflict { .. } => Ok(Completion::None),
    }
}

/// Jalankan semua operasi antrean yang sudah jatuh tempo, satu per satu.
///
/// Selesai → transaksi `complete_op*` (state maju hanya sekarang).
/// Gagal → `record_failure` (antrean tetap, retry terjadwal), lanjut ke
/// operasi berikutnya. `401` → catat kegagalan lalu abort seluruh siklus.
pub async fn execute_due_queue(
    client: &ServerClient,
    state: &StateDb,
    root: &Path,
) -> Result<QueueExecutionReport, SyncError> {
    let now = epoch_now_secs();
    let due = state.list_due(now, 10_000)?;
    let mut report = QueueExecutionReport::default();
    for record in due {
        let op: Operation = match serde_json::from_str(&record.payload_json) {
            Ok(op) => op,
            Err(e) => {
                let message = format!("corrupt queue payload: {e}");
                state.record_failure(record.id, &message, now)?;
                report.failures.push(QueueFailure {
                    queue_id: record.id,
                    op: record.op.clone(),
                    error: message,
                });
                continue;
            }
        };
        if !op.is_queueable() {
            state.complete_op(record.id, None)?;
            report.completed += 1;
            let _ = state.log_activity(&record.op, op.primary_path(), &op.describe(), now);
            continue;
        }
        match dispatch(client, state, root, &op).await {
            Ok(Completion::Upsert(entry)) => {
                state.complete_op(record.id, Some(&entry))?;
                report.completed += 1;
                let _ = state.log_activity(&record.op, op.primary_path(), &op.describe(), now);
            }
            Ok(Completion::UpsertTwo(first, second)) => {
                state.complete_op_upsert_two(record.id, &first, &second)?;
                report.completed += 1;
                let _ = state.log_activity(&record.op, op.primary_path(), &op.describe(), now);
            }
            Ok(Completion::UpsertAndDelete { entry, delete_path }) => {
                state.complete_op_upsert_and_delete(record.id, &entry, delete_path.as_deref())?;
                report.completed += 1;
                let _ = state.log_activity(&record.op, op.primary_path(), &op.describe(), now);
            }
            Ok(Completion::DeleteEntry(path)) => {
                state.complete_op_and_delete_entry(record.id, &path)?;
                report.completed += 1;
                let _ = state.log_activity(&record.op, op.primary_path(), &op.describe(), now);
            }
            Ok(Completion::MoveEntry { from, entry }) => {
                state.complete_op_move_entry(record.id, &from, &entry)?;
                report.completed += 1;
                let _ = state.log_activity(&record.op, op.primary_path(), &op.describe(), now);
            }
            Ok(Completion::None) => {
                state.complete_op(record.id, None)?;
                report.completed += 1;
                let _ = state.log_activity(&record.op, op.primary_path(), &op.describe(), now);
            }
            Err(DispatchError::Client(ClientError::Unauthorized(message))) => {
                let text = format!("401: {message}");
                state.record_failure(record.id, &text, now)?;
                return Err(SyncError::Client(ClientError::Unauthorized(message)));
            }
            Err(err) => {
                let message = err.to_string();
                state.record_failure(record.id, &message, now)?;
                report.failures.push(QueueFailure {
                    queue_id: record.id,
                    op: record.op.clone(),
                    error: message,
                });
            }
        }
    }
    Ok(report)
}

/// Selesaikan operasi tanpa jaringan (`refresh_state`/`drop_base`)
/// langsung ke state DB. Aman tanpa antrean: buktinya (hash sama di kedua
/// sisi / sama-sama hilang) sudah terkonfirmasi oleh scan itu sendiri.
fn apply_direct_state_ops(
    state: &StateDb,
    plan: &SyncPlan,
) -> Result<(usize, usize, usize), SyncError> {
    let (mut refreshed, mut dropped, mut marked) = (0_usize, 0_usize, 0_usize);
    for op in &plan.ops {
        match op {
            Operation::RefreshState {
                path,
                server_id,
                kind,
                content_hash,
                size,
                updated_at_remote,
            } => {
                let existing_mtime = state.get_entry(path)?.and_then(|e| e.mtime_local);
                state.upsert_entry(&Entry {
                    path: path.clone(),
                    server_id: Some(server_id.clone()),
                    kind: *kind,
                    content_hash: content_hash.clone(),
                    size: *size,
                    mtime_local: existing_mtime,
                    updated_at_remote: updated_at_remote.clone(),
                    state: crate::state::EntryState::Synced,
                })?;
                refreshed += 1;
            }
            Operation::DropBase { path } => {
                state.delete_entry(path)?;
                dropped += 1;
            }
            Operation::MarkConflict {
                path,
                server_id,
                kind,
                content_hash,
                size,
                updated_at_remote,
            } => {
                // Bekukan entri apa adanya (metadata base dipertahankan),
                // hanya statusnya yang menjadi konflik.
                let existing_mtime = state.get_entry(path)?.and_then(|e| e.mtime_local);
                state.upsert_entry(&Entry {
                    path: path.clone(),
                    server_id: server_id.clone(),
                    kind: *kind,
                    content_hash: content_hash.clone(),
                    size: *size,
                    mtime_local: existing_mtime,
                    updated_at_remote: updated_at_remote.clone(),
                    state: EntryState::Conflict,
                })?;
                marked += 1;
            }
            _ => {}
        }
    }
    Ok((refreshed, dropped, marked))
}

/// Satu siklus sync manual penuh (CLI `sync`): resume → plan+enqueue →
/// refresh/drop → eksekusi. Folder sinkron dibuat bila belum ada.
pub async fn run_sync(
    client: &ServerClient,
    state: &StateDb,
    root: &Path,
) -> Result<SyncReport, SyncError> {
    tokio::fs::create_dir_all(root).await?;

    let mut completed = 0_usize;
    let mut failures: Vec<QueueFailure> = Vec::new();

    let resumed = execute_due_queue(client, state, root).await?;
    completed += resumed.completed;
    failures.extend(resumed.failures);

    let (plan, enqueued) = plan_and_enqueue(client, state, root).await?;
    let (refreshed, dropped, marked_conflicts) = apply_direct_state_ops(state, &plan)?;

    let executed = execute_due_queue(client, state, root).await?;
    completed += executed.completed;
    failures.extend(executed.failures);

    let pending_queue = state.list_queue()?.len();
    // Catat waktu siklus berhasil jalan (untuk indikator UI "terakhir
    // sinkron"). Best-effort: gagal tulis meta tidak menggagalkan sync.
    let _ = state.set_meta("last_sync_at", &epoch_now_secs().to_string());
    Ok(SyncReport {
        planned_ops: plan.ops.len(),
        enqueued,
        completed,
        failures,
        refreshed,
        dropped,
        marked_conflicts,
        conflicts: plan.conflicts,
        pending_queue,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::EntryState;

    async fn dummy_client() -> ServerClient {
        ServerClient::new("http://127.0.0.1:1", "ravaa_dummy-untuk-test-handler-lokal")
            .expect("client dummy")
    }

    fn enqueue_op(db: &StateDb, op: &Operation) -> i64 {
        let payload = serde_json::to_string(op).expect("serialisasi op test");
        db.enqueue(op.kind_name(), &payload, epoch_now_secs())
            .expect("enqueue op test")
    }

    #[tokio::test]
    async fn executor_lokal_buat_folder_dan_rename() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path().join("sync");
        std::fs::create_dir_all(&root).expect("mkdir root");
        std::fs::write(root.join("lama.txt"), b"isi").expect("tulis lama");
        let db = StateDb::open_in_memory().expect("db");
        let mut old = Entry::new_file("lama.txt");
        old.server_id = Some("f1".into());
        old.content_hash = Some("hash".into());
        db.upsert_entry(&old).expect("upsert lama");

        enqueue_op(
            &db,
            &Operation::CreateFolderLocal {
                path: "Baru".into(),
                server_id: "d1".into(),
                updated_at_remote: None,
            },
        );
        enqueue_op(
            &db,
            &Operation::RenameLocal {
                from: "lama.txt".into(),
                to: "baru.txt".into(),
                server_id: "f1".into(),
                updated_at_remote: Some("t-baru".into()),
            },
        );

        let client = dummy_client().await;
        let report = execute_due_queue(&client, &db, &root)
            .await
            .expect("execute");
        assert_eq!(report.completed, 2);
        assert!(report.failures.is_empty());
        assert!(root.join("Baru").is_dir());
        assert!(!root.join("lama.txt").exists());
        assert_eq!(
            std::fs::read(root.join("baru.txt")).expect("baca baru"),
            b"isi"
        );
        // State ikut pindah dalam transaksi yang sama.
        assert!(db.get_entry("lama.txt").expect("get").is_none());
        let moved = db.get_entry("baru.txt").expect("get").expect("ada");
        assert_eq!(moved.server_id.as_deref(), Some("f1"));
        assert_eq!(moved.updated_at_remote.as_deref(), Some("t-baru"));
        assert!(db.list_queue().expect("queue").is_empty());
    }

    #[tokio::test]
    async fn executor_upload_file_hilang_masuk_retry_bukan_selesai() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path().join("sync");
        std::fs::create_dir_all(&root).expect("mkdir root");
        let db = StateDb::open_in_memory().expect("db");
        let queue_id = enqueue_op(
            &db,
            &Operation::Upload {
                path: "tidak-ada.txt".into(),
                folder_path: None,
                overwrite: false,
            },
        );

        let client = dummy_client().await;
        let report = execute_due_queue(&client, &db, &root)
            .await
            .expect("execute tetap jalan");
        assert_eq!(report.completed, 0);
        assert_eq!(report.failures.len(), 1);
        assert_eq!(report.failures[0].queue_id, queue_id);
        // Antrean tetap ada dengan attempts naik — tidak hilang, tidak selesai.
        let queue = db.list_queue().expect("queue");
        assert_eq!(queue.len(), 1);
        assert_eq!(queue[0].attempts, 1);
        assert!(queue[0].last_error.is_some());
        assert!(db.get_entry("tidak-ada.txt").expect("get").is_none());
    }

    #[tokio::test]
    async fn executor_delete_local_menghapus_file_dan_entri() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path().join("sync");
        std::fs::create_dir_all(&root).expect("mkdir root");
        std::fs::write(root.join("hapus.txt"), b"x").expect("tulis");
        let db = StateDb::open_in_memory().expect("db");
        let mut entry = Entry::new_file("hapus.txt");
        entry.server_id = Some("f1".into());
        entry.state = EntryState::Synced;
        db.upsert_entry(&entry).expect("upsert");
        enqueue_op(
            &db,
            &Operation::DeleteLocal {
                path: "hapus.txt".into(),
                kind: EntryKind::File,
            },
        );

        let client = dummy_client().await;
        let report = execute_due_queue(&client, &db, &root)
            .await
            .expect("execute");
        assert_eq!(report.completed, 1);
        assert!(!root.join("hapus.txt").exists());
        assert!(db.get_entry("hapus.txt").expect("get").is_none());
        assert!(db.list_queue().expect("queue").is_empty());
    }
}
