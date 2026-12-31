//! Antrean operasi persisten: kebijakan retry + tipe operasi (Milestone 1).
//!
//! Penyimpanan antrean ada di [`crate::state::StateDb`]; modul ini
//! mendefinisikan (a) jadwal backoff dan (b) bentuk payload operasi yang
//! disimpan sebagai JSON di kolom `queue.payload_json`.
//!
//! Prinsip keras:
//! - operasi yang gagal **tetap** di antrean (state tidak maju) dan dicoba
//!   lagi dengan jeda tumbuh, sampai server mengonfirmasi;
//! - antrean tidak pernah dibuang karena "terlalu lama gagal" — itu tugas
//!   UI menampilkan sebagai butuh perhatian;
//! - payload harus cukup lengkap untuk menjalankan ulang operasi setelah
//!   restart proses tanpa bertanya ke memori (makanya path/ID/metadata
//!   hasil rencana diff ikut disimpan, bukan hanya nama operasinya).
//!
//! Tiga varian **tidak** masuk antrean jaringan: `RefreshState` (kedua sisi
//! terbukti berisi konten yang sama, cukup majukan base), `DropBase`
//! (kedua sisi sudah tidak punya entri itu), dan `MarkConflict`
//! (penandaan konflik murni di state DB, M4). Ketiganya diselesaikan
//! langsung ke state DB oleh orkestrasi sync — lihat `engine::sync`.

use crate::state::EntryKind;
use serde::{Deserialize, Serialize};

/// Jeda awal retry dalam detik (percobaan gagal pertama).
pub const BASE_RETRY_DELAY_SECS: i64 = 5;
/// Jeda maksimum antar-retry (1 jam): cukup jarang untuk tidak
/// membebani server/baterai, cukup sering untuk ter-flush sendiri
/// segera setelah jaringan pulih dalam skala menit.
pub const MAX_RETRY_DELAY_SECS: i64 = 3600;

/// Jeda retry setelah `attempts` kegagalan (attempts ≥ 1):
/// 5, 10, 20, 40, … detik, dibatasi [`MAX_RETRY_DELAY_SECS`].
/// `attempts <= 0` diperlakukan sebagai kegagalan pertama (defensif).
pub fn retry_delay_secs(attempts: i64) -> i64 {
    let exp = attempts.saturating_sub(1).clamp(0, 20);
    let multiplier = 1_i64.checked_shl(exp as u32).unwrap_or(i64::MAX);
    BASE_RETRY_DELAY_SECS
        .saturating_mul(multiplier)
        .min(MAX_RETRY_DELAY_SECS)
}

/// Waktu retry berikutnya (epoch detik) untuk `now` + jeda backoff.
pub fn next_retry_at(attempts: i64, now_epoch: i64) -> i64 {
    now_epoch.saturating_add(retry_delay_secs(attempts))
}

/// Satu operasi sinkronisasi yang direncanakan diff dan dieksekusi
/// antrean. Enum ini adalah payload JSON antrean — menambah varian baru
/// berarti menambah cabang executor di `engine::sync`, bukan tambal sulam.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Operation {
    /// Buat folder baru di server untuk path lokal ini.
    CreateFolderRemote {
        /// Path folder lokal yang baru.
        path: String,
    },
    /// Buat folder lokal (dari folder baru di server).
    CreateFolderLocal {
        /// Path folder di server.
        path: String,
        /// ID folder server (untuk entri state setelah mkdir).
        server_id: String,
        /// `updatedAt` server saat direncanakan (untuk entri state).
        updated_at_remote: Option<String>,
    },
    /// Upload file lokal ke server (`folder_path=None` = root server).
    Upload {
        /// Path file lokal.
        path: String,
        /// Path folder induk lokal (server-id dicari dari state saat eksekusi).
        folder_path: Option<String>,
        /// `true` = timpa versi server (`mode=overwrite`, buat versi baru
        /// di server); `false` = file baru (tanpa mode — server menolak
        /// 409 bila nama ternyata sudah ada).
        overwrite: bool,
    },
    /// Download file server ke path lokal (via `.part` lalu rename).
    Download {
        /// Path tujuan lokal.
        path: String,
        /// ID file di server.
        server_id: String,
        /// Ukuran server saat direncanakan (verifikasi unduhan).
        expected_size: Option<i64>,
        /// Hash server saat direncanakan; `None` = server tak tahu, maka
        /// verifikasi hanya lewat ukuran + hash hitungan lokal disimpan.
        expected_hash: Option<String>,
        /// `updatedAt` server saat direncanakan (untuk entri state).
        updated_at_remote: Option<String>,
        /// Hasil unduhan adalah pihak "suntingan menang" pada konflik
        /// hapus-vs-sunting: entri dimark conflict (dibekukan) alih-alih
        /// langsung synced, menunggu pilihan manual (M4).
        #[serde(default)]
        mark_conflict: bool,
    },
    /// Simpan salinan versi server sebagai file `(conflict <waktu>)` di
    /// samping file lokal — inti *keep both* untuk ubah-dua-sisi (M4).
    /// Selesai dengan dua entri konflik: orisinal (metadata server) +
    /// salinan (server_id None).
    PreserveRemoteCopy {
        /// Path file asli yang berkonflik.
        path: String,
        /// Path salinan konflik tujuan.
        copy_path: String,
        /// ID file di server.
        server_id: String,
        /// Ukuran server saat direncanakan (verifikasi).
        expected_size: Option<i64>,
        /// Hash server saat direncanakan (verifikasi bila diketahui).
        expected_hash: Option<String>,
        /// `updatedAt` server (cap nama salinan + entri state).
        updated_at_remote: Option<String>,
    },
    /// Tandai entri sebagai konflik di state DB (tanpa transfer).
    /// Untuk hapus-vs-sunting sisi lokal yang menang dipertahankan.
    /// **Tidak** masuk antrean jaringan.
    MarkConflict {
        /// Path entri.
        path: String,
        /// ID di server bila masih ada (None untuk salinan lokal murni).
        server_id: Option<String>,
        /// File atau folder.
        kind: EntryKind,
        /// Hash base yang dipertahankan dalam penandaan.
        content_hash: Option<String>,
        /// Ukuran base yang dipertahankan.
        size: Option<i64>,
        /// `updatedAt` base yang dipertahankan.
        updated_at_remote: Option<String>,
    },
    /// Resolusi konflik: pakai versi lokal. Composite idempoten —
    /// upload orisinal (timpa bila masih ada di server), lalu buang
    /// salinan konflik (file + entri) dalam operasi yang sama.
    ResolveLocal {
        /// Path file berkonflik.
        path: String,
        /// Path salinan konflik bila ada.
        copy_path: Option<String>,
    },
    /// Resolusi konflik: pakai versi server. Composite idempoten —
    /// download orisinal, lalu buang salinan konflik.
    ResolveRemote {
        /// Path file berkonflik.
        path: String,
        /// Path salinan konflik bila ada.
        copy_path: Option<String>,
        /// ID file di server.
        server_id: String,
        /// Ukuran server (verifikasi unduhan).
        expected_size: Option<i64>,
        /// Hash server (verifikasi bila diketahui).
        expected_hash: Option<String>,
        /// `updatedAt` server untuk entri hasil.
        updated_at_remote: Option<String>,
    },
    /// Resolusi konflik: simpan keduanya sebagai file tersendiri.
    /// Composite: upload salinan dulu (file baru, 409 pada retry
    /// ditoleransi terverifikasi), lalu upload orisinal menimpa server.
    KeepBoth {
        /// Path file asli berkonflik.
        path: String,
        /// Path salinan konflik yang menjadi file tersendiri.
        copy_path: String,
    },
    /// Hapus entri lokal (file/folder sudah hilang di server).
    DeleteLocal {
        /// Path lokal yang dihapus.
        path: String,
        /// File atau folder.
        kind: EntryKind,
    },
    /// Trash entri di server (soft-delete; file/folder lokal sudah hilang).
    TrashRemote {
        /// Path entri.
        path: String,
        /// ID di server.
        server_id: String,
        /// File atau folder.
        kind: EntryKind,
    },
    /// Server me-rename/memindah file ini; terapkan rename di lokal.
    RenameLocal {
        /// Path lama lokal.
        from: String,
        /// Path baru di server.
        to: String,
        /// ID file di server.
        server_id: String,
        /// `updatedAt` server saat direncanakan (agar state tak tertinggal).
        updated_at_remote: Option<String>,
    },
    /// Lokal me-rename/memindah file; terapkan di server (bulk-move
    /// dan/atau rename PATCH sesuai perbedaan folder/nama).
    MoveRemote {
        /// ID file di server.
        server_id: String,
        /// Path lama.
        from_path: String,
        /// Path baru.
        to_path: String,
    },
    /// Kedua sisi terbukti sama — majukan base tanpa transfer.
    /// **Tidak** masuk antrean jaringan.
    RefreshState {
        /// Path entri.
        path: String,
        /// ID di server.
        server_id: String,
        /// File atau folder.
        kind: EntryKind,
        /// Hash bersama (bila diketahui).
        content_hash: Option<String>,
        /// Ukuran bersama (bila diketahui).
        size: Option<i64>,
        /// `updatedAt` server dari snapshot terbaru.
        updated_at_remote: Option<String>,
    },
    /// Kedua sisi sudah tidak punya entri ini — hapus dari base.
    /// **Tidak** masuk antrean jaringan.
    DropBase {
        /// Path entri yang didrop from state.
        path: String,
    },
}

impl Operation {
    /// Nama operasi untuk kolom `queue.op` dan tampilan status.
    pub fn kind_name(&self) -> &'static str {
        match self {
            Operation::CreateFolderRemote { .. } => "create_folder_remote",
            Operation::CreateFolderLocal { .. } => "create_folder_local",
            Operation::Upload { .. } => "upload",
            Operation::Download { .. } => "download",
            Operation::PreserveRemoteCopy { .. } => "preserve_remote_copy",
            Operation::MarkConflict { .. } => "mark_conflict",
            Operation::ResolveLocal { .. } => "resolve_local",
            Operation::ResolveRemote { .. } => "resolve_remote",
            Operation::KeepBoth { .. } => "keep_both",
            Operation::DeleteLocal { .. } => "delete_local",
            Operation::TrashRemote { .. } => "trash_remote",
            Operation::RenameLocal { .. } => "rename_local",
            Operation::MoveRemote { .. } => "move_remote",
            Operation::RefreshState { .. } => "refresh_state",
            Operation::DropBase { .. } => "drop_base",
        }
    }

    /// Path utama operasi (untuk pengurutan & laporan).
    pub fn primary_path(&self) -> &str {
        match self {
            Operation::CreateFolderRemote { path } => path,
            Operation::CreateFolderLocal { path, .. } => path,
            Operation::Upload { path, .. } => path,
            Operation::Download { path, .. } => path,
            Operation::PreserveRemoteCopy { path, .. } => path,
            Operation::MarkConflict { path, .. } => path,
            Operation::ResolveLocal { path, .. } => path,
            Operation::ResolveRemote { path, .. } => path,
            Operation::KeepBoth { path, .. } => path,
            Operation::DeleteLocal { path, .. } => path,
            Operation::TrashRemote { path, .. } => path,
            Operation::RenameLocal { to, .. } => to,
            Operation::MoveRemote { to_path, .. } => to_path,
            Operation::RefreshState { path, .. } => path,
            Operation::DropBase { path } => path,
        }
    }

    /// Apakah operasi ini harus masuk antrean persisten (dan dieksekusi
    /// lewat sana), atau diselesaikan langsung ke state DB.
    pub fn is_queueable(&self) -> bool {
        !matches!(
            self,
            Operation::RefreshState { .. }
                | Operation::DropBase { .. }
                | Operation::MarkConflict { .. }
        )
    }

    /// Satu baris laporan Bahasa Indonesia untuk CLI `plan`/`status`.
    pub fn describe(&self) -> String {
        match self {
            Operation::CreateFolderRemote { path } => {
                format!("create folder on server      {path}")
            }
            Operation::CreateFolderLocal { path, .. } => {
                format!("create local folder         {path}")
            }
            Operation::Upload {
                path, overwrite, ..
            } => {
                if *overwrite {
                    format!("upload (overwrite server)     {path}")
                } else {
                    format!("new upload               {path}")
                }
            }
            Operation::Download { path, .. } => format!("download                  {path}"),
            Operation::PreserveRemoteCopy {
                path, copy_path, ..
            } => {
                format!("save conflict copy     {path} -> {copy_path}")
            }
            Operation::MarkConflict { path, .. } => {
                format!("mark conflict            {path}")
            }
            Operation::ResolveLocal { path, .. } => {
                format!("resolve: use local      {path}")
            }
            Operation::ResolveRemote { path, .. } => {
                format!("resolve: use server     {path}")
            }
            Operation::KeepBoth {
                path, copy_path, ..
            } => {
                format!("resolve: keep both  {path} + {copy_path}")
            }
            Operation::DeleteLocal { path, kind } => {
                format!("delete local ({kind:?})      {path}")
            }
            Operation::TrashRemote { path, kind, .. } => {
                format!("trash on server ({kind:?}) {path}")
            }
            Operation::RenameLocal { from, to, .. } => {
                format!("rename local (from server) {from} -> {to}")
            }
            Operation::MoveRemote {
                from_path, to_path, ..
            } => {
                format!("move on server           {from_path} -> {to_path}")
            }
            Operation::RefreshState { path, .. } => {
                format!("refresh state (unchanged)      {path}")
            }
            Operation::DropBase { path } => format!("drop from state           {path}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backoff_tumbuh_eksponensial() {
        assert_eq!(retry_delay_secs(1), 5);
        assert_eq!(retry_delay_secs(2), 10);
        assert_eq!(retry_delay_secs(3), 20);
        assert_eq!(retry_delay_secs(4), 40);
        assert_eq!(retry_delay_secs(5), 80);
    }

    #[test]
    fn backoff_terbatas_maksimum() {
        assert_eq!(retry_delay_secs(100), MAX_RETRY_DELAY_SECS);
        assert_eq!(retry_delay_secs(i64::MAX), MAX_RETRY_DELAY_SECS);
    }

    #[test]
    fn attempts_nol_dianggap_kegagalan_pertama() {
        assert_eq!(retry_delay_secs(0), 5);
        assert_eq!(retry_delay_secs(-3), 5);
    }

    #[test]
    fn next_retry_dari_now() {
        assert_eq!(next_retry_at(1, 1_000), 1_005);
        assert_eq!(next_retry_at(3, 1_000), 1_020);
    }

    #[test]
    fn operasi_roundtrip_json_untuk_antrean() {
        // Payload antrean harus bertahan persis lewat JSON (restart proses).
        let ops = vec![
            Operation::Upload {
                path: "a/b.txt".into(),
                folder_path: Some("a".into()),
                overwrite: true,
            },
            Operation::Download {
                path: "c.txt".into(),
                server_id: "f1".into(),
                expected_size: Some(12),
                expected_hash: None,
                updated_at_remote: Some("2026-12-31T00:00:00Z".into()),
                mark_conflict: true,
            },
            Operation::PreserveRemoteCopy {
                path: "c.txt".into(),
                copy_path: "c (conflict 2026-12-31 10-00).txt".into(),
                server_id: "f1".into(),
                expected_size: Some(12),
                expected_hash: Some("abc".into()),
                updated_at_remote: Some("2026-12-31T10:00:00Z".into()),
            },
            Operation::KeepBoth {
                path: "c.txt".into(),
                copy_path: "c (conflict 2026-12-31 10-00).txt".into(),
            },
            Operation::TrashRemote {
                path: "d".into(),
                server_id: "d1".into(),
                kind: EntryKind::Folder,
            },
            Operation::RenameLocal {
                from: "lama.txt".into(),
                to: "baru.txt".into(),
                server_id: "f9".into(),
                updated_at_remote: None,
            },
        ];
        for op in ops {
            let json = serde_json::to_string(&op).expect("serialisasi");
            let back: Operation = serde_json::from_str(&json).expect("deserialisasi");
            assert_eq!(back, op);
            assert!(back.is_queueable());
            assert!(!back.kind_name().is_empty());
        }
        let refresh = Operation::DropBase { path: "x".into() };
        assert!(!refresh.is_queueable());
    }
}
