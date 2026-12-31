//! Diff tiga arah: base (state DB) × lokal (scan) × remote (scan).
//!
//! Mengembalikan **rencana** — daftar [`Operation`] terurut aman untuk
//! antrean, plus konflik yang sengaja tidak disentuh. Fungsi ini murni:
//! tanpa jaringan, tanpa disk, tanpa state DB. Semua keputusan tidak
//! aman-instan ada di sini, di satu tempat yang bisa diuji tabel demi tabel.
//!
//! Kebijakan (spec §3–§4):
//! - berubah di satu sisi → salin sisi itu ke sisi lain;
//! - berubah di dua sisi dengan isi berbeda → **konflik keep both** (M4):
//!   versi server disimpan sebagai salinan `(conflict <waktu>)`, versi
//!   lokal tetap di path aslinya, keduanya ditandai konflik di state
//!   dan dibekukan sampai resolusi manual memilih versi;
//! - berubah di dua sisi dengan hash sama → cukup segarkan base;
//! - terhapus di satu sisi & tak berubah di sisi lain → hapus sisi seberang;
//! - terhapus vs disunting → suntingan dipertahankan + konflik dicatat
//!   dan dibekukan di state. Sisi remote yang disunting tetap diunduh
//!   (tidak ada yang ditimpa — lokal kosong di path itu), sisi lokal
//!   yang disunting tetap di tempat;
//! - entri berstatus konflik di state DB **dibekukan**: tidak ada
//!   operasi otomatis apa pun untuk path itu sampai resolusi manual;
//! - path di bawah folder jeda (`.ravaapause`) tidak disentuh sama sekali.
//!
//! Rename/pindah file terdeteksi khusus: sisi remote lewat `server_id`
//! yang sama di path lain; sisi lokal lewat hash+size yang sama dengan
//! base di path lain. Rename *folder* tidak dideteksi sebagai folder —
//! ia jatuh ke buat-baru + pindah/download per file + sampah folder lama.
//! Hasil akhirnya sama, hanya tidak seefisien rename folder sejati.

use crate::engine::queue::Operation;
use crate::engine::scan::{is_paused_path, parent_rel, LocalEntry, RemoteSnapshot};
use crate::state::{epoch_now_secs, Entry, EntryKind, EntryState};
use std::collections::{BTreeMap, BTreeSet, HashSet};

/// Jenis konflik yang dilaporkan (eksekusi tidak menimpanya).
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
pub enum ConflictKind {
    /// Berubah di kedua sisi dengan isi berbeda.
    ChangeChange,
    /// Terhapus di satu sisi, disunting di sisi lain.
    DeleteVsEdit,
    /// Di-rename/di-pindah di server sementara lokal disunting di path lama.
    RemoteRenameVsLocalEdit,
}

/// Satu konflik tercatat dari satu siklus diff.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct Conflict {
    /// Path tempat konflik terjadi.
    pub path: String,
    /// Jenis konflik.
    pub kind: ConflictKind,
    /// Penjelasan satu baris untuk CLI/UI.
    pub detail: String,
}

impl Conflict {
    /// Baris laporan untuk CLI.
    pub fn describe(&self) -> String {
        format!("conflict ({:?}) {} — {}", self.kind, self.path, self.detail)
    }
}

/// Hasil diff: operasi terurut untuk dieksekusi antrean + konflik.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SyncPlan {
    /// Operasi dalam urutan aman: folder dulu, rename sebelum isi,
    /// penghapusan terakhir (anak sebelum induk).
    pub ops: Vec<Operation>,
    /// Konflik yang tidak dieksekusi apa pun.
    pub conflicts: Vec<Conflict>,
}

impl SyncPlan {
    /// Jumlah operasi yang harus masuk antrean jaringan/disk.
    pub fn queueable_count(&self) -> usize {
        self.ops.iter().filter(|op| op.is_queueable()).count()
    }

    /// Benar-benar kosong (tidak ada operasi dan tidak ada konflik).
    pub fn is_empty(&self) -> bool {
        self.ops.is_empty() && self.conflicts.is_empty()
    }
}

/// Berubahkah isi lokal dibanding base? (Folder: keberadaan saja.)
fn local_changed(local: &LocalEntry, base: &Entry) -> bool {
    match local.kind {
        EntryKind::Folder => false,
        EntryKind::File => local.content_hash != base.content_hash,
    }
}

/// Berubahkah isi remote dibanding base?
///
/// Hash adalah bukti utama bila kedua sisi memilikinya. Bila hash server
/// `null` (tidak diketahui), sinyalnya ukuran lalu `updatedAt`. Rename
/// murni di server menaikkan `updatedAt`, tetapi executor rename lokal
/// sudah menyamakan `updatedAt` di base — jadi rename tidak terlihat
/// sebagai perubahan isi.
fn remote_changed(remote: &RemoteSnapshot, base: &Entry) -> bool {
    if remote.kind == EntryKind::Folder {
        return false;
    }
    if let (Some(rh), Some(bh)) = (&remote.content_hash, &base.content_hash) {
        return rh != bh;
    }
    if let (Some(rs), Some(bs)) = (remote.size, base.size) {
        if rs != bs {
            return true;
        }
    }
    if let (Some(ru), Some(bu)) = (&remote.updated_at_remote, &base.updated_at_remote) {
        return ru != bu;
    }
    false
}

fn download_op(path: &str, remote: &RemoteSnapshot, mark_conflict: bool) -> Operation {
    Operation::Download {
        path: path.to_string(),
        server_id: remote.server_id.clone(),
        expected_size: remote.size,
        expected_hash: remote.content_hash.clone(),
        updated_at_remote: remote.updated_at_remote.clone(),
        mark_conflict,
    }
}

/// Cap waktu dari ISO server (`2026-12-31T10:00:00.000Z` → `2026-12-31 10-00`),
/// divalidasi digit per posisi; `None` bila bentuknya tak dikenal.
pub(crate) fn conflict_stamp_from_iso(updated: &str) -> Option<String> {
    let bytes = updated.as_bytes();
    if bytes.len() < 16
        || bytes[4] != b'-'
        || bytes[7] != b'-'
        || bytes[10] != b'T'
        || bytes[13] != b':'
    {
        return None;
    }
    let digits = |range: std::ops::Range<usize>| -> Option<String> {
        let part = &updated[range];
        part.chars()
            .all(|c| c.is_ascii_digit())
            .then(|| part.to_string())
    };
    Some(format!(
        "{}-{}-{} {}-{}",
        digits(0..4)?,
        digits(5..7)?,
        digits(8..10)?,
        digits(11..13)?,
        digits(14..16)?
    ))
}

/// Cap waktu UTC dari epoch detik (algoritma civil-from-days Hinnant),
/// untuk salinan konflik bila `updatedAt` server tak terbaca.
pub(crate) fn conflict_stamp_from_epoch(secs: i64) -> String {
    let days = secs.div_euclid(86_400);
    let secs_of_day = secs.rem_euclid(86_400);
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let mut year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    if month <= 2 {
        year += 1;
    }
    format!(
        "{year:04}-{month:02}-{day:02} {:02}-{:02}",
        secs_of_day / 3600,
        (secs_of_day % 3600) / 60
    )
}

/// Nama salinan konflik untuk `path`: `nama (conflict <cap>).ext`
/// (spec §4). Cap diambil dari `updatedAt` server bila terbaca —
/// deterministik antar-siklus (kunci deduplikasi antrean) — selain itu
/// dari waktu sekarang UTC. Tabrakan nama diberi nomor `2`, `3`, …
pub fn conflict_copy_path(
    path: &str,
    remote_updated: Option<&str>,
    now_epoch_secs: i64,
    occupied: &BTreeSet<String>,
) -> String {
    let stamp = remote_updated
        .and_then(conflict_stamp_from_iso)
        .unwrap_or_else(|| conflict_stamp_from_epoch(now_epoch_secs));
    let (parent, leaf) = match path.rsplit_once('/') {
        Some((parent, leaf)) => (Some(parent), leaf),
        None => (None, path),
    };
    let (stem, ext) = match leaf.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() && !ext.is_empty() => (stem, Some(ext)),
        _ => (leaf, None),
    };
    let make = |n: u32| {
        let labeled_stem = if n <= 1 {
            format!("{stem} (conflict {stamp})")
        } else {
            format!("{stem} (conflict {stamp} {n})")
        };
        let name = match ext {
            Some(ext) => format!("{labeled_stem}.{ext}"),
            None => labeled_stem,
        };
        match parent {
            Some(parent) => format!("{parent}/{name}"),
            None => name,
        }
    };
    let mut candidate = make(1);
    let mut n = 2_u32;
    while occupied.contains(&candidate) {
        candidate = make(n);
        n += 1;
    }
    candidate
}

fn conflict(path: &str, kind: ConflictKind, detail: &str) -> Conflict {
    Conflict {
        path: path.to_string(),
        kind,
        detail: detail.to_string(),
    }
}

/// Urutan eksekusi antar-jenis operasi (folder → rename → isi → hapus).
fn op_rank(op: &Operation) -> u8 {
    match op {
        Operation::CreateFolderRemote { .. } => 0,
        Operation::CreateFolderLocal { .. } => 1,
        Operation::RenameLocal { .. } => 2,
        Operation::MoveRemote { .. } => 3,
        Operation::Upload { .. } | Operation::ResolveLocal { .. } | Operation::KeepBoth { .. } => 4,
        Operation::Download { .. }
        | Operation::PreserveRemoteCopy { .. }
        | Operation::ResolveRemote { .. } => 5,
        Operation::RefreshState { .. } | Operation::MarkConflict { .. } => 6,
        Operation::TrashRemote { .. } => 7,
        Operation::DeleteLocal { .. } => 8,
        Operation::DropBase { .. } => 9,
    }
}

fn path_depth(path: &str) -> usize {
    path.split('/').count()
}

/// Bangun rencana sync dari base + kedua scan.
///
/// Konsumsi rename: path yang sudah terekspos sebagai asal/tujuan rename
/// terdeteksi dikeluarkan dari klasifikasi per-path, supaya tidak muncul
/// dua kali sebagai "baru + hilang" sekaligus.
pub fn build_plan(
    base: &BTreeMap<String, Entry>,
    local: &BTreeMap<String, LocalEntry>,
    remote: &BTreeMap<String, RemoteSnapshot>,
    paused_prefixes: &[String],
) -> SyncPlan {
    let mut ops: Vec<Operation> = Vec::new();
    let mut conflicts: Vec<Conflict> = Vec::new();
    let mut consumed_base: HashSet<String> = HashSet::new();
    let mut consumed_local: HashSet<String> = HashSet::new();
    let mut consumed_remote: HashSet<String> = HashSet::new();
    // Nama yang sudah dipakai kedua sisi — untuk penamaan salinan konflik.
    let occupied_names: BTreeSet<String> = local.keys().chain(remote.keys()).cloned().collect();
    let is_paused = |p: &str| is_paused_path(p, paused_prefixes);

    // ── Deteksi rename/pindah sisi remote (file, via server_id) ──────
    let remote_file_by_id: std::collections::HashMap<&str, &RemoteSnapshot> = remote
        .values()
        .filter(|r| r.kind == EntryKind::File)
        .map(|r| (r.server_id.as_str(), r))
        .collect();
    let base_files: Vec<(&String, &Entry)> = base
        .iter()
        .filter(|(_, e)| e.kind == EntryKind::File)
        .collect();
    for &(path_b, entry_b) in &base_files {
        let Some(server_id) = entry_b.server_id.clone() else {
            continue;
        };
        let Some(snap_r) = remote_file_by_id.get(server_id.as_str()) else {
            continue;
        };
        let path_r = snap_r.path.clone();
        if path_r == *path_b || local.contains_key(&path_r) {
            // Path sama: bukan rename. Tujuan rename terisi lokal: jangan
            // pernah rename menimpa file lokal — biarkan klasifikasi
            // per-path yang memutuskan (kemungkinan konflik).
            continue;
        }
        if entry_b.state == EntryState::Conflict || is_paused(path_b) || is_paused(&path_r) {
            // Konflik tercatat dibekukan sampai resolusi manual; folder
            // dijeda juga tidak disentuh deteksi rename.
            continue;
        }
        let remote_was_changed = remote_changed(snap_r, entry_b);
        match local.get(path_b) {
            Some(local_b) if !local_changed(local_b, entry_b) => {
                ops.push(Operation::RenameLocal {
                    from: path_b.clone(),
                    to: path_r.clone(),
                    server_id: server_id.clone(),
                    updated_at_remote: snap_r.updated_at_remote.clone(),
                });
                if remote_was_changed {
                    // Isi remote ikut berubah: rename lokal dulu (urutan
                    // antrean menjamin), lalu download isi terbarunya.
                    ops.push(download_op(&path_r, snap_r, false));
                }
            }
            Some(_) => {
                conflicts.push(conflict(
                    path_b,
                    ConflictKind::RemoteRenameVsLocalEdit,
                    "renamed on server, edited locally — both versions kept",
                ));
            }
            None => {
                if remote_was_changed {
                    conflicts.push(conflict(
                        &path_r,
                        ConflictKind::DeleteVsEdit,
                        "deleted locally, edited on server — server edit downloaded",
                    ));
                    ops.push(download_op(&path_r, snap_r, false));
                } else {
                    // Hapus lokal menang atas rename server.
                    ops.push(Operation::TrashRemote {
                        path: path_r.clone(),
                        server_id: server_id.clone(),
                        kind: EntryKind::File,
                    });
                }
            }
        }
        consumed_base.insert(path_b.clone());
        consumed_remote.insert(path_r);
        if local.contains_key(path_b) {
            consumed_local.insert(path_b.clone());
        }
    }

    // ── Deteksi rename/pindah sisi lokal (file, via hash+size) ───────
    for &(path_b, entry_b) in &base_files {
        if consumed_base.contains(path_b)
            || local.contains_key(path_b)
            || entry_b.state == EntryState::Conflict
            || is_paused(path_b)
        {
            continue;
        }
        let Some(hash) = entry_b.content_hash.clone() else {
            continue;
        };
        let Some(server_id) = entry_b.server_id.clone() else {
            continue;
        };
        let candidate: Option<String> = local
            .iter()
            .filter(|(p, l)| {
                l.kind == EntryKind::File
                    && !is_paused(p)
                    && !consumed_local.contains(*p)
                    && !base.contains_key(*p)
                    && !remote.contains_key(*p)
                    && l.content_hash.as_ref() == Some(&hash)
                    && l.size == entry_b.size
            })
            .map(|(p, _)| p.clone())
            .next();
        let Some(path_l) = candidate else {
            continue;
        };
        let Some(snap_r) = remote.get(path_b) else {
            continue;
        };
        if snap_r.server_id != server_id {
            continue;
        }
        // Isi lokal sama persis dengan base — ini murni pindah/rename,
        // bukan suntingan yang menyamar.
        ops.push(Operation::MoveRemote {
            server_id: server_id.clone(),
            from_path: path_b.clone(),
            to_path: path_l.clone(),
        });
        if remote_changed(snap_r, entry_b) {
            // Isi server ikut berubah: setelah pindah, unduh versi terbaru
            // ke path baru. Tidak ada isi lokal yang hilang (hash sama base).
            ops.push(download_op(&path_l, snap_r, false));
        }
        consumed_base.insert(path_b.clone());
        consumed_local.insert(path_l);
        consumed_remote.insert(path_b.clone());
    }

    // ── Klasifikasi per-path sisanya ─────────────────────────────────
    let all_paths: BTreeSet<&String> = base
        .keys()
        .chain(local.keys())
        .chain(remote.keys())
        .collect();
    for path in all_paths {
        let b = base.get(path).filter(|_| !consumed_base.contains(path));
        let l = local.get(path).filter(|_| !consumed_local.contains(path));
        let r = remote.get(path).filter(|_| !consumed_remote.contains(path));

        if b.is_none() && l.is_none() && r.is_none() {
            // Path ini sudah ditangani deteksi rename di atas.
            continue;
        }

        if is_paused_path(path, paused_prefixes) {
            // Folder dijeda (`.ravaapause`): tidak ada operasi, tidak
            // ada laporan konflik — apa yang menumpuk diselesaikan
            // siklus pertama sesudah jeda dicabut.
            continue;
        }

        if let Some(base_entry) = b {
            if base_entry.state == EntryState::Conflict {
                // Konflik tercatat dibekukan: tidak ada transfer/hapus
                // otomatis sampai resolusi manual (M4). Entri salinan
                // konflik (server_id None) diam saja — yang dilaporkan
                // hanya orisinalnya.
                if base_entry.server_id.is_some() {
                    let (kind, detail) = if r.is_none() || l.is_none() {
                        (
                            ConflictKind::DeleteVsEdit,
                            "unresolved conflict (deleted on one side) — choose a version manually",
                        )
                    } else {
                        (
                            ConflictKind::ChangeChange,
                            "keep-both conflict not yet resolved — local version at this path, server copy in the (conflict …) file",
                        )
                    };
                    conflicts.push(conflict(path, kind, detail));
                }
                continue;
            }
        }

        // Jenis entri berbeda antar-sisi di path sama (file vs folder):
        // terlalu berbahaya untuk diterka — laporkan sebagai konflik.
        let mut kinds: HashSet<EntryKind> = HashSet::new();
        if let Some(e) = b {
            kinds.insert(e.kind);
        }
        if let Some(e) = l {
            kinds.insert(e.kind);
        }
        if let Some(e) = r {
            kinds.insert(e.kind);
        }
        if kinds.len() > 1 {
            conflicts.push(conflict(
                path,
                ConflictKind::ChangeChange,
                "jenis entri berbeda antar-sisi (file vs folder)",
            ));
            continue;
        }

        match (b, l, r) {
            (None, Some(l), None) => match l.kind {
                EntryKind::Folder => ops.push(Operation::CreateFolderRemote { path: path.clone() }),
                EntryKind::File => ops.push(Operation::Upload {
                    path: path.clone(),
                    folder_path: parent_rel(path),
                    overwrite: false,
                }),
            },
            (None, None, Some(r)) => match r.kind {
                EntryKind::Folder => ops.push(Operation::CreateFolderLocal {
                    path: path.clone(),
                    server_id: r.server_id.clone(),
                    updated_at_remote: r.updated_at_remote.clone(),
                }),
                EntryKind::File => ops.push(download_op(path, r, false)),
            },
            (Some(b), Some(l), None) => {
                if local_changed(l, b) {
                    conflicts.push(conflict(
                        path,
                        ConflictKind::DeleteVsEdit,
                        "deleted on server, edited locally — local version kept",
                    ));
                    // Bekukan di state DB: siklus berikutnya tidak
                    // mencoba menghapus/mengupload apa pun untuk path
                    // ini sampai resolusi manual (M4).
                    ops.push(Operation::MarkConflict {
                        path: path.clone(),
                        server_id: b.server_id.clone(),
                        kind: b.kind,
                        content_hash: b.content_hash.clone(),
                        size: b.size,
                        updated_at_remote: b.updated_at_remote.clone(),
                    });
                } else {
                    ops.push(Operation::DeleteLocal {
                        path: path.clone(),
                        kind: l.kind,
                    });
                }
            }
            (Some(b), None, Some(r)) => {
                if remote_changed(r, b) {
                    conflicts.push(conflict(
                        path,
                        ConflictKind::DeleteVsEdit,
                        "deleted locally, edited on server — server edit downloaded",
                    ));
                    if r.kind == EntryKind::File {
                        // Suntingan menang dan terunduh, tetapi entri
                        // ditandai konflik agar pengguna yang menghapus
                        // lokal melihat dan mengonfirmasi (M4 gate).
                        ops.push(download_op(path, r, true));
                    }
                } else {
                    ops.push(Operation::TrashRemote {
                        path: path.clone(),
                        server_id: r.server_id.clone(),
                        kind: r.kind,
                    });
                }
            }
            (Some(b), Some(l), Some(r)) => {
                let local_was_changed = local_changed(l, b);
                let remote_was_changed = remote_changed(r, b);
                match (local_was_changed, remote_was_changed) {
                    (false, false) => {}
                    (true, false) => {
                        if l.kind == EntryKind::File {
                            ops.push(Operation::Upload {
                                path: path.clone(),
                                folder_path: parent_rel(path),
                                overwrite: true,
                            });
                        }
                    }
                    (false, true) => {
                        if r.kind == EntryKind::File {
                            ops.push(download_op(path, r, false));
                        }
                    }
                    (true, true) => {
                        let same_content = l.kind == EntryKind::File
                            && l.content_hash.is_some()
                            && l.content_hash == r.content_hash;
                        if same_content || l.kind == EntryKind::Folder {
                            // Isi terbukti sama (atau folder tanpa isi):
                            // majukan base saja, tanpa transfer.
                            ops.push(Operation::RefreshState {
                                path: path.clone(),
                                server_id: r.server_id.clone(),
                                kind: r.kind,
                                content_hash: r
                                    .content_hash
                                    .clone()
                                    .or_else(|| l.content_hash.clone()),
                                size: r.size.or(l.size),
                                updated_at_remote: r.updated_at_remote.clone(),
                            });
                        } else {
                            // Keep both (M4): versi server disimpan
                            // sebagai salinan `(conflict <waktu>)`, versi
                            // lokal tetap di path aslinya. Ke kanan-jalan
                            // eksekusi menandai keduanya konflik di state
                            // sehingga siklus berikut membeku sampai
                            // resolusi manual — tidak ada loop salinan.
                            let copy_path = conflict_copy_path(
                                path,
                                r.updated_at_remote.as_deref(),
                                epoch_now_secs(),
                                &occupied_names,
                            );
                            ops.push(Operation::PreserveRemoteCopy {
                                path: path.clone(),
                                copy_path,
                                server_id: r.server_id.clone(),
                                expected_size: r.size,
                                expected_hash: r.content_hash.clone(),
                                updated_at_remote: r.updated_at_remote.clone(),
                            });
                            conflicts.push(conflict(
                                path,
                                ConflictKind::ChangeChange,
                                "edited on both sides — server version saved as a conflict copy, local version stays at this path",
                            ));
                        }
                    }
                }
            }
            (Some(_), None, None) => ops.push(Operation::DropBase { path: path.clone() }),
            (None, Some(l), Some(r)) => {
                // Baru di kedua sisi pada path yang sama.
                let same_content = l.kind == EntryKind::File
                    && l.content_hash.is_some()
                    && l.content_hash == r.content_hash;
                if same_content || (l.kind == EntryKind::Folder && r.kind == EntryKind::Folder) {
                    ops.push(Operation::RefreshState {
                        path: path.clone(),
                        server_id: r.server_id.clone(),
                        kind: r.kind,
                        content_hash: r.content_hash.clone().or_else(|| l.content_hash.clone()),
                        size: r.size.or(l.size),
                        updated_at_remote: r.updated_at_remote.clone(),
                    });
                } else if l.kind == EntryKind::File {
                    // Sama seperti ubah-dua-sisi: pertahankan keduanya.
                    let copy_path = conflict_copy_path(
                        path,
                        r.updated_at_remote.as_deref(),
                        epoch_now_secs(),
                        &occupied_names,
                    );
                    ops.push(Operation::PreserveRemoteCopy {
                        path: path.clone(),
                        copy_path,
                        server_id: r.server_id.clone(),
                        expected_size: r.size,
                        expected_hash: r.content_hash.clone(),
                        updated_at_remote: r.updated_at_remote.clone(),
                    });
                    conflicts.push(conflict(
                        path,
                        ConflictKind::ChangeChange,
                        "new on both sides with different content — server version saved as a conflict copy",
                    ));
                } else {
                    conflicts.push(conflict(
                        path,
                        ConflictKind::ChangeChange,
                        "new on both sides with different content",
                    ));
                }
            }
            (None, None, None) => {} // sudah di-skip di atas; dipertahankan demi kelengkapan match
        }
    }

    // Folder yang berisi konflik tidak boleh ikut terhapus/ter-trash:
    // isi yang dipertahankan harus tetap punya induknya.
    ops.retain(|op| match op {
        Operation::DeleteLocal {
            path,
            kind: EntryKind::Folder,
        }
        | Operation::TrashRemote {
            path,
            kind: EntryKind::Folder,
            ..
        } => {
            let prefix = format!("{path}/");
            !conflicts.iter().any(|c| c.path.starts_with(&prefix))
        }
        _ => true,
    });

    // Urutan aman: jenis operasi → kedalaman (folder dibuat induk dulu;
    // penghapusan anak dulu) → path.
    ops.sort_by(|a, b| {
        let (rank_a, rank_b) = (op_rank(a), op_rank(b));
        rank_a.cmp(&rank_b).then_with(|| {
            let (depth_a, depth_b) = (path_depth(a.primary_path()), path_depth(b.primary_path()));
            if rank_a >= 7 {
                depth_b.cmp(&depth_a)
            } else {
                depth_a.cmp(&depth_b)
            }
            .then_with(|| a.primary_path().cmp(b.primary_path()))
        })
    });

    SyncPlan { ops, conflicts }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::EntryState;
    use std::path::PathBuf;

    fn base_entry(
        path: &str,
        kind: EntryKind,
        server_id: &str,
        hash: Option<&str>,
        size: Option<i64>,
        updated: Option<&str>,
    ) -> Entry {
        Entry {
            path: path.into(),
            server_id: Some(server_id.into()),
            kind,
            content_hash: hash.map(str::to_string),
            size,
            mtime_local: Some(1_700_000_000_000),
            updated_at_remote: updated.map(str::to_string),
            state: EntryState::Synced,
        }
    }

    fn local_entry(
        path: &str,
        kind: EntryKind,
        hash: Option<&str>,
        size: Option<i64>,
    ) -> LocalEntry {
        LocalEntry {
            path: path.into(),
            abs_path: PathBuf::from(format!("/tmp/sync/{path}")),
            kind,
            size,
            mtime_local: Some(1_700_000_000_000),
            content_hash: hash.map(str::to_string),
            paused: false,
        }
    }

    fn remote_entry(
        path: &str,
        kind: EntryKind,
        server_id: &str,
        hash: Option<&str>,
        size: Option<i64>,
        updated: Option<&str>,
    ) -> RemoteSnapshot {
        RemoteSnapshot {
            path: path.into(),
            server_id: server_id.into(),
            kind,
            content_hash: hash.map(str::to_string),
            size,
            updated_at_remote: updated.map(str::to_string),
        }
    }

    fn maps(
        base: Vec<Entry>,
        local: Vec<LocalEntry>,
        remote: Vec<RemoteSnapshot>,
    ) -> (
        BTreeMap<String, Entry>,
        BTreeMap<String, LocalEntry>,
        BTreeMap<String, RemoteSnapshot>,
    ) {
        (
            base.into_iter().map(|e| (e.path.clone(), e)).collect(),
            local.into_iter().map(|e| (e.path.clone(), e)).collect(),
            remote.into_iter().map(|e| (e.path.clone(), e)).collect(),
        )
    }

    fn kinds(plan: &SyncPlan) -> Vec<&'static str> {
        plan.ops.iter().map(Operation::kind_name).collect()
    }

    #[test]
    fn baru_lokal_upload_baru_remote_download() {
        let (base, local, remote) = maps(
            vec![],
            vec![
                local_entry("baru.txt", EntryKind::File, Some("h1"), Some(3)),
                local_entry("FolderBaru", EntryKind::Folder, None, None),
            ],
            vec![
                remote_entry(
                    "asing.txt",
                    EntryKind::File,
                    "f9",
                    Some("h9"),
                    Some(4),
                    None,
                ),
                remote_entry("FolderAsing", EntryKind::Folder, "d9", None, None, None),
            ],
        );
        let plan = build_plan(&base, &local, &remote, &[]);
        assert_eq!(
            kinds(&plan),
            vec![
                "create_folder_remote",
                "create_folder_local",
                "upload",
                "download"
            ]
        );
        assert!(plan.conflicts.is_empty());
    }

    #[test]
    fn sunting_satu_sisi_menyalin_ke_sisi_lain() {
        let (base, local, remote) = maps(
            vec![
                base_entry(
                    "a.txt",
                    EntryKind::File,
                    "f1",
                    Some("h-lama"),
                    Some(3),
                    Some("t1"),
                ),
                base_entry(
                    "b.txt",
                    EntryKind::File,
                    "f2",
                    Some("h-lama"),
                    Some(3),
                    Some("t1"),
                ),
            ],
            vec![
                local_entry("a.txt", EntryKind::File, Some("h-baru-lokal"), Some(9)),
                local_entry("b.txt", EntryKind::File, Some("h-lama"), Some(3)),
            ],
            vec![
                remote_entry(
                    "a.txt",
                    EntryKind::File,
                    "f1",
                    Some("h-lama"),
                    Some(3),
                    Some("t1"),
                ),
                remote_entry(
                    "b.txt",
                    EntryKind::File,
                    "f2",
                    Some("h-baru-remote"),
                    Some(8),
                    Some("t2"),
                ),
            ],
        );
        let plan = build_plan(&base, &local, &remote, &[]);
        assert_eq!(kinds(&plan), vec!["upload", "download"]);
        assert!(matches!(
            plan.ops[0],
            Operation::Upload {
                overwrite: true,
                ..
            }
        ));
    }

    #[test]
    fn sunting_dua_sisi_konflik_keep_both_tanpa_timpa() {
        let (base, local, remote) = maps(
            vec![base_entry(
                "a.txt",
                EntryKind::File,
                "f1",
                Some("h0"),
                Some(3),
                Some("t1"),
            )],
            vec![local_entry(
                "a.txt",
                EntryKind::File,
                Some("h-lokal"),
                Some(5),
            )],
            vec![remote_entry(
                "a.txt",
                EntryKind::File,
                "f1",
                Some("h-remote"),
                Some(6),
                Some("2026-12-31T10:00:00.000Z"),
            )],
        );
        let plan = build_plan(&base, &local, &remote, &[]);
        // Tidak ada upload/download yang menimpa path asli; satu-satunya
        // operasi adalah menyimpan salinan konflik versi server.
        assert_eq!(kinds(&plan), vec!["preserve_remote_copy"]);
        match &plan.ops[0] {
            Operation::PreserveRemoteCopy {
                path, copy_path, ..
            } => {
                assert_eq!(path, "a.txt");
                assert_eq!(copy_path, "a (conflict 2026-12-31 10-00).txt");
            }
            other => panic!("tak terduga: {other:?}"),
        }
        assert_eq!(plan.conflicts.len(), 1);
        assert_eq!(plan.conflicts[0].kind, ConflictKind::ChangeChange);
    }

    #[test]
    fn sunting_dua_sisi_hash_sama_cukup_refresh() {
        let (base, local, remote) = maps(
            vec![base_entry(
                "a.txt",
                EntryKind::File,
                "f1",
                Some("h0"),
                Some(3),
                Some("t1"),
            )],
            vec![local_entry(
                "a.txt",
                EntryKind::File,
                Some("h-sama"),
                Some(7),
            )],
            vec![remote_entry(
                "a.txt",
                EntryKind::File,
                "f1",
                Some("h-sama"),
                Some(7),
                Some("t2"),
            )],
        );
        let plan = build_plan(&base, &local, &remote, &[]);
        assert_eq!(kinds(&plan), vec!["refresh_state"]);
        assert!(plan.conflicts.is_empty());
    }

    #[test]
    fn hapus_satu_sisi_menghapus_sisi_lain() {
        let (base, local, remote) = maps(
            vec![
                base_entry(
                    "hilang-di-remote.txt",
                    EntryKind::File,
                    "f1",
                    Some("h"),
                    Some(3),
                    Some("t1"),
                ),
                base_entry(
                    "hilang-di-lokal.txt",
                    EntryKind::File,
                    "f2",
                    Some("h"),
                    Some(3),
                    Some("t1"),
                ),
                base_entry(
                    "hilang-di-keduanya.txt",
                    EntryKind::File,
                    "f3",
                    Some("h"),
                    Some(3),
                    Some("t1"),
                ),
            ],
            vec![local_entry(
                "hilang-di-remote.txt",
                EntryKind::File,
                Some("h"),
                Some(3),
            )],
            vec![remote_entry(
                "hilang-di-lokal.txt",
                EntryKind::File,
                "f2",
                Some("h"),
                Some(3),
                Some("t1"),
            )],
        );
        let plan = build_plan(&base, &local, &remote, &[]);
        assert_eq!(
            kinds(&plan),
            vec!["trash_remote", "delete_local", "drop_base"]
        );
    }

    #[test]
    fn hapus_vs_sunting_suntingan_dimenangkan() {
        let (base, local, remote) = maps(
            vec![
                base_entry(
                    "tetap-lokal.txt",
                    EntryKind::File,
                    "f1",
                    Some("h0"),
                    Some(3),
                    Some("t1"),
                ),
                base_entry(
                    "tetap-remote.txt",
                    EntryKind::File,
                    "f2",
                    Some("h0"),
                    Some(3),
                    Some("t1"),
                ),
            ],
            vec![local_entry(
                "tetap-lokal.txt",
                EntryKind::File,
                Some("h-baru"),
                Some(9),
            )],
            vec![remote_entry(
                "tetap-remote.txt",
                EntryKind::File,
                "f2",
                Some("h-baru"),
                Some(7),
                Some("t2"),
            )],
        );
        let plan = build_plan(&base, &local, &remote, &[]);
        // Lokal dipertahankan + ditandai konflik; remote diunduh dan
        // ikut ditandai konflik (mark_conflict pada Download).
        assert_eq!(kinds(&plan), vec!["download", "mark_conflict"]);
        assert!(matches!(
            plan.ops[0],
            Operation::Download {
                mark_conflict: true,
                ..
            }
        ));
        assert_eq!(plan.conflicts.len(), 2);
        assert!(plan
            .conflicts
            .iter()
            .all(|c| c.kind == ConflictKind::DeleteVsEdit));
    }

    #[test]
    fn rename_remote_rename_lokal_lokal() {
        let (base, local, remote) = maps(
            vec![base_entry(
                "lama.txt",
                EntryKind::File,
                "f1",
                Some("h"),
                Some(3),
                Some("t1"),
            )],
            vec![local_entry("lama.txt", EntryKind::File, Some("h"), Some(3))],
            vec![remote_entry(
                "baru.txt",
                EntryKind::File,
                "f1",
                Some("h"),
                Some(3),
                Some("t2"),
            )],
        );
        let plan = build_plan(&base, &local, &remote, &[]);
        assert_eq!(kinds(&plan), vec!["rename_local"]);
        assert!(plan.conflicts.is_empty());
    }

    #[test]
    fn rename_dan_sunting_remote_rename_lalu_download() {
        let (base, local, remote) = maps(
            vec![base_entry(
                "lama.txt",
                EntryKind::File,
                "f1",
                Some("h0"),
                Some(3),
                Some("t1"),
            )],
            vec![local_entry(
                "lama.txt",
                EntryKind::File,
                Some("h0"),
                Some(3),
            )],
            vec![remote_entry(
                "baru.txt",
                EntryKind::File,
                "f1",
                Some("h9"),
                Some(8),
                Some("t2"),
            )],
        );
        let plan = build_plan(&base, &local, &remote, &[]);
        assert_eq!(kinds(&plan), vec!["rename_local", "download"]);
    }

    #[test]
    fn rename_lokal_pindah_di_server() {
        let (base, local, remote) = maps(
            vec![
                base_entry(
                    "Dokumen/lama.txt",
                    EntryKind::File,
                    "f1",
                    Some("h"),
                    Some(3),
                    Some("t1"),
                ),
                base_entry("Dokumen", EntryKind::Folder, "d1", None, None, Some("t1")),
            ],
            vec![
                local_entry("Dokumen", EntryKind::Folder, None, None),
                local_entry("Dokumen/baru.txt", EntryKind::File, Some("h"), Some(3)),
            ],
            vec![
                remote_entry("Dokumen", EntryKind::Folder, "d1", None, None, Some("t1")),
                remote_entry(
                    "Dokumen/lama.txt",
                    EntryKind::File,
                    "f1",
                    Some("h"),
                    Some(3),
                    Some("t1"),
                ),
            ],
        );
        let plan = build_plan(&base, &local, &remote, &[]);
        assert_eq!(kinds(&plan), vec!["move_remote"]);
        match &plan.ops[0] {
            Operation::MoveRemote {
                from_path, to_path, ..
            } => {
                assert_eq!(from_path, "Dokumen/lama.txt");
                assert_eq!(to_path, "Dokumen/baru.txt");
            }
            other => panic!("tak terduga: {other:?}"),
        }
    }

    #[test]
    fn rename_remote_vs_sunting_lokal_konflik() {
        let (base, local, remote) = maps(
            vec![base_entry(
                "lama.txt",
                EntryKind::File,
                "f1",
                Some("h0"),
                Some(3),
                Some("t1"),
            )],
            vec![local_entry(
                "lama.txt",
                EntryKind::File,
                Some("h-lokal"),
                Some(9),
            )],
            vec![remote_entry(
                "baru.txt",
                EntryKind::File,
                "f1",
                Some("h0"),
                Some(3),
                Some("t2"),
            )],
        );
        let plan = build_plan(&base, &local, &remote, &[]);
        assert!(plan.ops.is_empty());
        assert_eq!(plan.conflicts.len(), 1);
        assert_eq!(
            plan.conflicts[0].kind,
            ConflictKind::RemoteRenameVsLocalEdit
        );
        assert_eq!(plan.conflicts[0].path, "lama.txt");
    }

    #[test]
    fn folder_berkonflik_tidak_ikut_terhapus() {
        // Folder hilang di remote; isinya disunting lokal → file konflik,
        // folder lokal tidak boleh ikut dihapus.
        let (base, local, remote) = maps(
            vec![
                base_entry("Map", EntryKind::Folder, "d1", None, None, Some("t1")),
                base_entry(
                    "Map/isi.txt",
                    EntryKind::File,
                    "f1",
                    Some("h0"),
                    Some(3),
                    Some("t1"),
                ),
            ],
            vec![
                local_entry("Map", EntryKind::Folder, None, None),
                local_entry("Map/isi.txt", EntryKind::File, Some("h-baru"), Some(9)),
            ],
            vec![],
        );
        let plan = build_plan(&base, &local, &remote, &[]);
        assert!(
            plan.ops
                .iter()
                .all(|op| !matches!(op, Operation::DeleteLocal { path, .. } if path == "Map")),
            "folder induk konflik tidak boleh dihapus: {:?}",
            plan.ops
        );
        assert_eq!(plan.conflicts.len(), 1);
    }

    #[test]
    fn konflik_tercatat_dibekukan_tanpa_operasi() {
        // Base orisinal berstatus konflik (hash sudah versi remote) +
        // entri salinan konfliknya. Apa pun isi kedua sisi sekarang,
        // tidak ada operasi otomatis — hanya laporan untuk orisinal.
        let mut original = base_entry(
            "a.txt",
            EntryKind::File,
            "f1",
            Some("h-remote"),
            Some(6),
            Some("t2"),
        );
        original.state = EntryState::Conflict;
        let mut copy = Entry::new_file("a (conflict 2026-12-31 10-00).txt");
        copy.content_hash = Some("h-remote".into());
        copy.size = Some(6);
        copy.state = EntryState::Conflict;
        let (base, local, remote) = maps(
            vec![original, copy],
            vec![
                local_entry("a.txt", EntryKind::File, Some("h-lokal"), Some(5)),
                local_entry(
                    "a (conflict 2026-12-31 10-00).txt",
                    EntryKind::File,
                    Some("h-remote"),
                    Some(6),
                ),
            ],
            vec![remote_entry(
                "a.txt",
                EntryKind::File,
                "f1",
                Some("h-remote"),
                Some(6),
                Some("t2"),
            )],
        );
        let plan = build_plan(&base, &local, &remote, &[]);
        assert!(
            plan.ops.is_empty(),
            "konflik tercatat tidak boleh disentuh: {:?}",
            plan.ops
        );
        assert_eq!(
            plan.conflicts.len(),
            1,
            "hanya orisinal dilaporkan: {:?}",
            plan.conflicts
        );
        assert_eq!(plan.conflicts[0].path, "a.txt");
    }

    #[test]
    fn folder_jeda_tidak_disentuh_sama_sekali() {
        let (base, local, remote) = maps(
            vec![base_entry(
                "Dijeda/lama.txt",
                EntryKind::File,
                "f1",
                Some("h0"),
                Some(3),
                Some("t1"),
            )],
            vec![
                local_entry(
                    "Dijeda/lama.txt",
                    EntryKind::File,
                    Some("h-baru-lokal"),
                    Some(9),
                ),
                local_entry("Dijeda/baru.txt", EntryKind::File, Some("hb"), Some(2)),
                local_entry("bebas.txt", EntryKind::File, Some("hx"), Some(2)),
            ],
            vec![
                remote_entry(
                    "Dijeda/lama.txt",
                    EntryKind::File,
                    "f1",
                    Some("h-baru-remote"),
                    Some(8),
                    Some("t2"),
                ),
                remote_entry(
                    "Dijeda/asing.txt",
                    EntryKind::File,
                    "f9",
                    Some("hz"),
                    Some(2),
                    Some("t2"),
                ),
            ],
        );
        let paused = vec!["Dijeda".to_string()];
        let plan = build_plan(&base, &local, &remote, &paused);
        // Semua path Dijeda/ dibekukan (termasuk konfliknya yang
        // mengendap); hanya file bebas yang direncanakan.
        assert_eq!(kinds(&plan), vec!["upload"]);
        assert_eq!(plan.ops[0].primary_path(), "bebas.txt");
        assert!(plan.conflicts.is_empty());
    }

    #[test]
    fn baru_di_kedua_sisi_isi_beda_keep_both() {
        let (base, local, remote) = maps(
            vec![],
            vec![local_entry(
                "sama.txt",
                EntryKind::File,
                Some("h-lokal"),
                Some(5),
            )],
            vec![remote_entry(
                "sama.txt",
                EntryKind::File,
                "f9",
                Some("h-remote"),
                Some(6),
                Some("2027-01-05T08:30:00.000Z"),
            )],
        );
        let plan = build_plan(&base, &local, &remote, &[]);
        assert_eq!(kinds(&plan), vec!["preserve_remote_copy"]);
        assert_eq!(plan.conflicts.len(), 1);
    }

    #[test]
    fn nama_salinan_konflik_cap_dan_tabrakan() {
        // Cap dari updatedAt server (pola spec §4).
        assert_eq!(
            conflict_stamp_from_iso("2026-12-31T10:00:00.000Z").as_deref(),
            Some("2026-12-31 10-00")
        );
        assert_eq!(conflict_stamp_from_iso("bukan-iso"), None);
        // Fallback epoch: 2026-12-31 10:00 UTC = 1798711200.
        assert_eq!(conflict_stamp_from_epoch(1_798_711_200), "2026-12-31 10-00");
        assert_eq!(conflict_stamp_from_epoch(0), "1970-01-01 00-00");

        let occupied: BTreeSet<String> = ["Dokumen/a (conflict 2026-12-31 10-00).txt".to_string()]
            .into_iter()
            .collect();
        assert_eq!(
            conflict_copy_path(
                "Dokumen/a.txt",
                Some("2026-12-31T10:00:00.000Z"),
                0,
                &occupied
            ),
            "Dokumen/a (conflict 2026-12-31 10-00 2).txt"
        );
        assert_eq!(
            conflict_copy_path("README", None, 1_798_711_200, &BTreeSet::new()),
            "README (conflict 2026-12-31 10-00)"
        );
        assert_eq!(
            conflict_copy_path("arsip.tar.gz", None, 1_798_711_200, &BTreeSet::new()),
            "arsip.tar (conflict 2026-12-31 10-00).gz"
        );
    }

    #[test]
    fn tak_ada_perubahan_rencana_kosong() {
        let (base, local, remote) = maps(
            vec![
                base_entry("Dokumen", EntryKind::Folder, "d1", None, None, Some("t1")),
                base_entry(
                    "Dokumen/a.txt",
                    EntryKind::File,
                    "f1",
                    Some("h"),
                    Some(3),
                    Some("t1"),
                ),
            ],
            vec![
                local_entry("Dokumen", EntryKind::Folder, None, None),
                local_entry("Dokumen/a.txt", EntryKind::File, Some("h"), Some(3)),
            ],
            vec![
                remote_entry("Dokumen", EntryKind::Folder, "d1", None, None, Some("t1")),
                // updatedAt remote bergeser (mis. rename di web) tapi hash
                // sama → bukan perubahan isi.
                remote_entry(
                    "Dokumen/a.txt",
                    EntryKind::File,
                    "f1",
                    Some("h"),
                    Some(3),
                    Some("t9"),
                ),
            ],
        );
        let plan = build_plan(&base, &local, &remote, &[]);
        assert!(plan.is_empty(), "rencana harus kosong: {plan:?}");
    }
}
