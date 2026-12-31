//! State DB lokal SQLite v1 — jantung sinkronisasi dua arah (spec §2–§3).
//!
//! Tabel inti:
//! - `entries`: peta path lokal ↔ id server ↔ hash/size/mtime terakhir
//!   yang **terkonfirmasi server**. Inilah *base* untuk diff tiga arah.
//! - `queue`: antrean operasi persisten (upload/download/rename/…).
//!   Aplikasi ditutup paksa di tengah antrean pun tidak ada operasi yang
//!   hilang — antrean inilah sumber kebenaran "yang belum selesai".
//! - `meta`: pasangan kunci-nilai (mis. `schema_version`).
//!
//! Aturan transaksi yang tidak boleh dilanggar:
//! **server OK → tulis `entries` → hapus baris `queue`, dalam satu
//! transaksi** ([`StateDb::complete_op`]). State tidak pernah maju hanya
//! karena operasi "sepertinya terkirim" — di situlah data hilang senyap.
//!
//! Folder kosong dipertahankan: `entries.kind = 'folder'` mencatat folder
//! walau isinya kosong, karena di server folder adalah entitas tersendiri.

use rusqlite::{params, Connection};
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

/// Versi skema yang ditulis modul ini (`meta.schema_version` + pragma).
pub const SCHEMA_VERSION: i64 = 1;

/// Error state DB.
#[derive(Debug, thiserror::Error)]
pub enum StateError {
    /// Error SQLite / IO rusqlite.
    #[error("state db: {0}")]
    Db(#[from] rusqlite::Error),
    /// Error IO saat menyiapkan direktori state DB.
    #[error("state db io: {0}")]
    Io(#[from] std::io::Error),
    /// Versi skema di file lebih baru daripada yang dikenal kode ini.
    #[error(
        "state db schema version in file is {found}, this code only knows up to {SCHEMA_VERSION}"
    )]
    SchemaTooNew {
        /// Versi yang ditemukan di file.
        found: i64,
    },
    /// Payload antrean bukan JSON object — ditolak saat enqueue agar
    /// operasi rusak tidak pernah masuk antrean persisten.
    #[error("queue payload must be a JSON object: {0}")]
    InvalidPayload(String),
    /// Mutex koneksi beracun (thread panik saat memegang lock). DB harus
    /// dianggap tidak konsisten oleh pemanggil; UI harus restart.
    #[error("state db is locked by a panicked thread — restart the app")]
    Poisoned,
}

/// Jenis entri di `entries`.
/// `Serialize`/`Deserialize` dipakai payload antrean (`engine::queue::Operation`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum EntryKind {
    /// File biasa.
    File,
    /// Folder (termasuk folder kosong).
    Folder,
}

impl EntryKind {
    fn as_str(self) -> &'static str {
        match self {
            EntryKind::File => "file",
            EntryKind::Folder => "folder",
        }
    }

    fn from_db(text: &str) -> Self {
        if text == "folder" {
            EntryKind::Folder
        } else {
            EntryKind::File
        }
    }
}

/// Status sinkronisasi satu entri.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntryState {
    /// Terakhir tersinkron dan terkonfirmasi server.
    Synced,
    /// Konflik *keep both* tercatat, menunggu resolusi manual (M4).
    /// Entri konflik **tidak** boleh menimpa versi mana pun diam-diam.
    Conflict,
}

impl EntryState {
    fn as_str(self) -> &'static str {
        match self {
            EntryState::Synced => "synced",
            EntryState::Conflict => "conflict",
        }
    }

    fn from_db(text: &str) -> Self {
        if text == "conflict" {
            EntryState::Conflict
        } else {
            EntryState::Synced
        }
    }
}

/// Satu baris `entries`: keadaan terakhir-sinkron satu path lokal.
///
/// `path` adalah path relatif terhadap folder sinkron dengan pemisah `/`
/// (deterministik lintas OS; Windows memakai `\` di disk, state memakai `/`).
#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    /// Path relatif terhadap folder sinkron, pemisah `/`.
    pub path: String,
    /// ID di server; `None` = belum pernah terkonfirmasi server.
    pub server_id: Option<String>,
    /// File atau folder.
    pub kind: EntryKind,
    /// SHA-256 konten terakhir tersinkron (hex). `None` = tidak diketahui —
    /// jangan pernah memperlakukannya sebagai "pasti sama".
    pub content_hash: Option<String>,
    /// Ukuran byte terakhir tersinkron.
    pub size: Option<i64>,
    /// mtime lokal terakhir tersinkron (epoch milidetik).
    pub mtime_local: Option<i64>,
    /// `updatedAt` server terakhir tersinkron (teks ISO apa adanya).
    pub updated_at_remote: Option<String>,
    /// Status sinkron entri.
    pub state: EntryState,
}

impl Entry {
    /// Entri baru file yang belum tersinkron (dipakai sebelum upsert pertama).
    pub fn new_file(path: impl Into<String>) -> Self {
        Self {
            path: path.into(),
            server_id: None,
            kind: EntryKind::File,
            content_hash: None,
            size: None,
            mtime_local: None,
            updated_at_remote: None,
            state: EntryState::Synced,
        }
    }

    /// Entri baru folder yang belum tersinkron.
    pub fn new_folder(path: impl Into<String>) -> Self {
        Self {
            kind: EntryKind::Folder,
            ..Self::new_file(path)
        }
    }
}

/// Satu baris `queue`: operasi yang belum selesai (belum dikonfirmasi server).
#[derive(Debug, Clone, PartialEq)]
pub struct QueueRecord {
    /// ID antrean (menentukan urutan eksekusi).
    pub id: i64,
    /// Nama operasi (`upload`, `download`, `rename`, `trash`,
    /// `create_folder`, `move`, `copy`, …). String bebas di M0 — tipe
    /// payload per operasi didefinisikan engine saat M1 mengeksekusinya.
    pub op: String,
    /// Payload JSON (selalu object). Harus cukup untuk menjalankan ulang
    /// operasi setelah restart tanpa bertanya ke memori.
    pub payload_json: String,
    /// Berapa kali operasi ini sudah gagal.
    pub attempts: i64,
    /// Epoch detik retry berikutnya; `None` = boleh segera.
    pub next_retry_at: Option<i64>,
    /// Pesan kegagalan terakhir untuk UI/diagnosis.
    pub last_error: Option<String>,
    /// Epoch detik operasi dibuat.
    pub created_at: i64,
}

/// Satu catatan aktivitas sync selesai (untuk panel Aktivitas UI).
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct ActivityRecord {
    /// ID baris (menentukan urutan terbaru).
    pub id: i64,
    /// Epoch detik kejadian.
    pub ts: i64,
    /// Nama operasi (`queue.op`).
    pub op: String,
    /// Path utama operasi.
    pub path: String,
    /// Baris laporan operasi (hasil `describe`).
    pub detail: String,
}

/// Batas catatan aktivitas yang disimpan (terbaru dipertahankan).
pub const ACTIVITY_KEEP_LIMIT: i64 = 200;

/// Detik epoch sekarang (untuk `next_retry_at`/atribusi antrean).
pub fn epoch_now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// Buka/tangani state DB.
///
/// `Connection` rusqlite hanya `Send`, tidak `Sync` — maka koneksi
/// dibungkus `Mutex` sendiri di sini. Setiap metode mengunci sebentar
/// untuk satu operasi sinkron (transaksi mengunci selama transaksi,
/// yang murni sinkron), sehingga `&StateDb` aman dipakai bersama oleh
/// UI/command async tanpa pernah memegang lock lintas `.await`.
/// Inilah yang membuat future sync bisa `Send` di runtime multi-thread.
pub struct StateDb {
    conn: std::sync::Mutex<Connection>,
}

impl StateDb {
    /// Buka (dan buat bila belum ada) state DB di `path`.
    /// Folder induk dibuat bila belum ada. Skema v1 dibuat atomik.
    pub fn open(path: &Path) -> Result<Self, StateError> {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)?;
            }
        }
        let conn = Connection::open(path)?;
        Self::init(conn)
    }

    /// State DB in-memory — hanya untuk test (tiap test terisolasi).
    pub fn open_in_memory() -> Result<Self, StateError> {
        Self::init(Connection::open_in_memory()?)
    }

    fn init(conn: Connection) -> Result<Self, StateError> {
        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA foreign_keys = ON;
             PRAGMA busy_timeout = 5000;",
        )?;
        let version: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
        if version > SCHEMA_VERSION {
            return Err(StateError::SchemaTooNew { found: version });
        }
        // Schema dibuat idempotent agar reopen DB lama (v1) aman.
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS meta (
                 key   TEXT PRIMARY KEY,
                 value TEXT NOT NULL
             );
             CREATE TABLE IF NOT EXISTS entries (
                 path              TEXT PRIMARY KEY,
                 server_id         TEXT,
                 kind              TEXT NOT NULL DEFAULT 'file'
                                     CHECK (kind IN ('file', 'folder')),
                 content_hash      TEXT,
                 size              INTEGER,
                 mtime_local       INTEGER,
                 updated_at_remote TEXT,
                 state             TEXT NOT NULL DEFAULT 'synced'
                                     CHECK (state IN ('synced', 'conflict'))
             );
             CREATE UNIQUE INDEX IF NOT EXISTS idx_entries_server_id
                 ON entries (server_id) WHERE server_id IS NOT NULL;
             CREATE TABLE IF NOT EXISTS queue (
                 id            INTEGER PRIMARY KEY AUTOINCREMENT,
                 op            TEXT NOT NULL,
                 payload_json  TEXT NOT NULL,
                 attempts      INTEGER NOT NULL DEFAULT 0,
                 next_retry_at INTEGER,
                 last_error    TEXT,
                 created_at    INTEGER NOT NULL
             );
             CREATE INDEX IF NOT EXISTS idx_queue_due
                 ON queue (next_retry_at, id);
             CREATE TABLE IF NOT EXISTS activity (
                 id     INTEGER PRIMARY KEY AUTOINCREMENT,
                 ts     INTEGER NOT NULL,
                 op     TEXT NOT NULL,
                 path   TEXT NOT NULL,
                 detail TEXT NOT NULL
             );",
        )?;
        conn.execute_batch(&format!("PRAGMA user_version = {SCHEMA_VERSION};"))?;
        conn.execute(
            "INSERT INTO meta (key, value) VALUES ('schema_version', ?1)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![SCHEMA_VERSION.to_string()],
        )?;
        Ok(Self {
            conn: std::sync::Mutex::new(conn),
        })
    }

    /// Kunci koneksi sebentar untuk satu operasi sinkron DB.
    /// Lock tidak pernah dipegang lintas `.await` (semua pemanggil sinkron).
    fn lock_conn(&self) -> Result<std::sync::MutexGuard<'_, Connection>, StateError> {
        self.conn.lock().map_err(|_| StateError::Poisoned)
    }

    // ── meta ──────────────────────────────────────────────────────────

    /// Baca nilai meta; `None` bila kunci belum ada.
    pub fn get_meta(&self, key: &str) -> Result<Option<String>, StateError> {
        let conn = self.lock_conn()?;
        let mut stmt = conn.prepare("SELECT value FROM meta WHERE key = ?1")?;
        let mut rows = stmt.query(params![key])?;
        Ok(match rows.next()? {
            Some(row) => Some(row.get(0)?),
            None => None,
        })
    }

    /// Hapus satu kunci meta (tidak ada = tetap sukses).
    pub fn delete_meta(&self, key: &str) -> Result<(), StateError> {
        let conn = self.lock_conn()?;
        conn.execute("DELETE FROM meta WHERE key = ?1", params![key])?;
        Ok(())
    }

    /// Tulis nilai meta (upsert).
    pub fn set_meta(&self, key: &str, value: &str) -> Result<(), StateError> {
        let conn = self.lock_conn()?;
        conn.execute(
            "INSERT INTO meta (key, value) VALUES (?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![key, value],
        )?;
        Ok(())
    }

    /// Kosongkan seluruh keadaan sinkron (entri + antrean + aktivitas)
    /// dalam satu transaksi — dipakai saat akun/server berganti agar
    /// catatan akun lama tidak ikut mendiff drive akun baru. Berkas
    /// lokal TIDAK disentuh; siklus berikut mendamaikan dari nol
    /// berdasar hash (isi sama = segar, beda dua sisi = konflik aman).
    pub fn clear_sync_state(&self) -> Result<(), StateError> {
        let conn = self.lock_conn()?;
        conn.execute_batch("DELETE FROM entries; DELETE FROM queue; DELETE FROM activity;")?;
        Ok(())
    }

    // ── entries ───────────────────────────────────────────────────────

    /// Simpan/perbarui satu entri (key: `path`).
    pub fn upsert_entry(&self, entry: &Entry) -> Result<(), StateError> {
        let conn = self.lock_conn()?;
        conn.execute(
            "INSERT INTO entries (path, server_id, kind, content_hash, size,
                                  mtime_local, updated_at_remote, state)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
             ON CONFLICT(path) DO UPDATE SET
                 server_id = excluded.server_id,
                 kind = excluded.kind,
                 content_hash = excluded.content_hash,
                 size = excluded.size,
                 mtime_local = excluded.mtime_local,
                 updated_at_remote = excluded.updated_at_remote,
                 state = excluded.state",
            entry_params(entry),
        )?;
        Ok(())
    }

    /// Ambil satu entri berdasarkan path; `None` bila belum tercatat
    /// (path baru di salah satu sisi).
    pub fn get_entry(&self, path: &str) -> Result<Option<Entry>, StateError> {
        let conn = self.lock_conn()?;
        let mut stmt = conn.prepare(
            "SELECT path, server_id, kind, content_hash, size, mtime_local,
                    updated_at_remote, state
             FROM entries WHERE path = ?1",
        )?;
        let mut rows = stmt.query(params![path])?;
        Ok(match rows.next()? {
            Some(row) => Some(row_to_entry(row)?),
            None => None,
        })
    }

    /// Semua entri, terurut path (deterministik untuk diff & test).
    pub fn list_entries(&self) -> Result<Vec<Entry>, StateError> {
        let conn = self.lock_conn()?;
        let mut stmt = conn.prepare(
            "SELECT path, server_id, kind, content_hash, size, mtime_local,
                    updated_at_remote, state
             FROM entries ORDER BY path ASC",
        )?;
        let mut rows = stmt.query([])?;
        let mut out = Vec::new();
        while let Some(row) = rows.next()? {
            out.push(row_to_entry(row)?);
        }
        Ok(out)
    }

    /// Hapus satu entri (mis. setelah trash/delete terkonfirmasi server).
    pub fn delete_entry(&self, path: &str) -> Result<(), StateError> {
        let conn = self.lock_conn()?;
        conn.execute("DELETE FROM entries WHERE path = ?1", params![path])?;
        Ok(())
    }

    // ── queue ─────────────────────────────────────────────────────────

    /// Masukkan operasi ke antrean persisten; kembalikan id-nya.
    ///
    /// Payload wajib JSON object — operasi yang rusak lebih baik gagal
    /// sekarang daripada ditemukan rusak setelah restart.
    pub fn enqueue(
        &self,
        op: &str,
        payload_json: &str,
        created_at: i64,
    ) -> Result<i64, StateError> {
        let conn = self.lock_conn()?;
        let parsed: serde_json::Value = serde_json::from_str(payload_json)
            .map_err(|e| StateError::InvalidPayload(e.to_string()))?;
        if !parsed.is_object() {
            return Err(StateError::InvalidPayload(
                "queue payload is not a JSON object".to_string(),
            ));
        }
        if op.trim().is_empty() {
            return Err(StateError::InvalidPayload("empty op name".to_string()));
        }
        conn.execute(
            "INSERT INTO queue (op, payload_json, attempts, next_retry_at, last_error, created_at)
             VALUES (?1, ?2, 0, NULL, NULL, ?3)",
            params![op, payload_json, created_at],
        )?;
        Ok(conn.last_insert_rowid())
    }

    /// Operasi yang sudah jatuh tempo (`next_retry_at` NULL atau ≤ `now`),
    /// terurut id (urutan enqueue = urutan eksekusi; folder didahulukan
    /// sudah diatur pemanggil saat enqueue, spec §3 langkah 4).
    pub fn list_due(&self, now_epoch: i64, limit: i64) -> Result<Vec<QueueRecord>, StateError> {
        let conn = self.lock_conn()?;
        let mut stmt = conn.prepare(
            "SELECT id, op, payload_json, attempts, next_retry_at, last_error, created_at
             FROM queue
             WHERE next_retry_at IS NULL OR next_retry_at <= ?1
             ORDER BY id ASC
             LIMIT ?2",
        )?;
        let mut rows = stmt.query(params![now_epoch, limit])?;
        let mut out = Vec::new();
        while let Some(row) = rows.next()? {
            out.push(row_to_queue(row)?);
        }
        Ok(out)
    }

    /// Semua operasi yang belum selesai (untuk `status`, M1).
    pub fn list_queue(&self) -> Result<Vec<QueueRecord>, StateError> {
        let conn = self.lock_conn()?;
        let mut stmt = conn.prepare(
            "SELECT id, op, payload_json, attempts, next_retry_at, last_error, created_at
             FROM queue ORDER BY id ASC",
        )?;
        let mut rows = stmt.query([])?;
        let mut out = Vec::new();
        while let Some(row) = rows.next()? {
            out.push(row_to_queue(row)?);
        }
        Ok(out)
    }

    /// Tandai satu operasi gagal: `attempts + 1` dan jadwal retry berikutnya
    /// dengan backoff eksponensial (kebijakan di [`crate::engine::queue`]).
    ///
    /// Kegagalan **tidak** menghapus antrean dan **tidak** memajukan state —
    /// operasi tetap di DB sampai server mengonfirmasi sukses.
    pub fn record_failure(
        &self,
        queue_id: i64,
        error: &str,
        now_epoch: i64,
    ) -> Result<QueueRecord, StateError> {
        let conn = self.lock_conn()?;
        let current = conn
            .query_row(
                "SELECT attempts FROM queue WHERE id = ?1",
                params![queue_id],
                |r| r.get::<_, i64>(0),
            )
            .map_err(|e| match e {
                rusqlite::Error::QueryReturnedNoRows => {
                    StateError::InvalidPayload(format!("queue operation id {queue_id} not found"))
                }
                other => StateError::Db(other),
            })?;
        let attempts = current + 1;
        let next_retry = crate::engine::queue::next_retry_at(attempts, now_epoch);
        conn.execute(
            "UPDATE queue SET attempts = ?2, next_retry_at = ?3, last_error = ?4
             WHERE id = ?1",
            params![queue_id, attempts, next_retry, error],
        )?;
        // Kembalikan baris terbaru apa adanya (jangan rekonstruksi manual).
        let record = conn.query_row(
            "SELECT id, op, payload_json, attempts, next_retry_at, last_error, created_at
             FROM queue WHERE id = ?1",
            params![queue_id],
            row_to_queue,
        )?;
        Ok(record)
    }

    /// Catat satu aktivitas sync yang selesai (panel Aktivitas UI).
    /// Hanya yang terbaru yang dipertahankan ([`ACTIVITY_KEEP_LIMIT`]).
    pub fn log_activity(
        &self,
        op: &str,
        path: &str,
        detail: &str,
        ts: i64,
    ) -> Result<(), StateError> {
        let conn = self.lock_conn()?;
        conn.execute(
            "INSERT INTO activity (ts, op, path, detail) VALUES (?1, ?2, ?3, ?4)",
            params![ts, op, path, detail],
        )?;
        conn.execute(
            "DELETE FROM activity WHERE id NOT IN \
             (SELECT id FROM activity ORDER BY id DESC LIMIT ?1)",
            params![ACTIVITY_KEEP_LIMIT],
        )?;
        Ok(())
    }

    /// Catatan aktivitas terbaru dulu (sesuai urutan kejadian terbalik).
    pub fn list_activity(&self, limit: i64) -> Result<Vec<ActivityRecord>, StateError> {
        let conn = self.lock_conn()?;
        let mut stmt = conn
            .prepare("SELECT id, ts, op, path, detail FROM activity ORDER BY id DESC LIMIT ?1")?;
        let mut rows = stmt.query(params![limit])?;
        let mut out = Vec::new();
        while let Some(row) = rows.next()? {
            out.push(ActivityRecord {
                id: row.get(0)?,
                ts: row.get(1)?,
                op: row.get(2)?,
                path: row.get(3)?,
                detail: row.get(4)?,
            });
        }
        Ok(out)
    }

    /// Selesaikan satu operasi **setelah server mengonfirmasi**, dalam satu
    /// transaksi: (opsional) upsert entri hasil, lalu hapus baris antrean.
    ///
    /// Ini satu-satunya jalur sah menuju "selesai": bila proses mati di
    /// tengah, transaksi utuh tidak ter-commit — operasi tetap di antrean
    /// dan akan dijalankan ulang (idempoten adalah tanggung jawab engine
    /// per-op, M1), bukan hilang diam-diam.
    pub fn complete_op(&self, queue_id: i64, entry: Option<&Entry>) -> Result<(), StateError> {
        let mut conn = self.lock_conn()?;
        let tx = conn.transaction()?;
        if let Some(entry) = entry {
            upsert_entry_in_tx(&tx, entry)?;
        }
        tx.execute("DELETE FROM queue WHERE id = ?1", params![queue_id])?;
        tx.commit()?;
        Ok(())
    }

    /// Seperti [`StateDb::complete_op`] untuk operasi hapus yang sudah
    /// dikonfirmasi: entri hasil dihapus **dan** baris antrean dihapus
    /// dalam satu transaksi — tidak ada keadaan setengah di antara keduanya.
    pub fn complete_op_and_delete_entry(
        &self,
        queue_id: i64,
        path: &str,
    ) -> Result<(), StateError> {
        let mut conn = self.lock_conn()?;
        let tx = conn.transaction()?;
        tx.execute("DELETE FROM entries WHERE path = ?1", params![path])?;
        tx.execute("DELETE FROM queue WHERE id = ?1", params![queue_id])?;
        tx.commit()?;
        Ok(())
    }

    /// Selesaikan operasi yang menghasilkan **dua** entri sekaligus
    /// dalam satu transaksi (konflik keep-both: entri asli yang ditandai
    /// konflik + entri salinan konfliknya; resolusi *keep both*: orisinal
    /// + salinan yang kini tersinkron sebagai file tersendiri).
    pub fn complete_op_upsert_two(
        &self,
        queue_id: i64,
        first: &Entry,
        second: &Entry,
    ) -> Result<(), StateError> {
        let mut conn = self.lock_conn()?;
        let tx = conn.transaction()?;
        upsert_entry_in_tx(&tx, first)?;
        upsert_entry_in_tx(&tx, second)?;
        tx.execute("DELETE FROM queue WHERE id = ?1", params![queue_id])?;
        tx.commit()?;
        Ok(())
    }

    /// Selesaikan operasi yang menyimpan satu entri **dan** menghapus
    /// entri lain dalam satu transaksi (resolusi konflik: versi pilihan
    /// tersimpan, salinan konfliknya dibuang dari state).
    pub fn complete_op_upsert_and_delete(
        &self,
        queue_id: i64,
        entry: &Entry,
        delete_path: Option<&str>,
    ) -> Result<(), StateError> {
        let mut conn = self.lock_conn()?;
        let tx = conn.transaction()?;
        upsert_entry_in_tx(&tx, entry)?;
        if let Some(path) = delete_path {
            tx.execute("DELETE FROM entries WHERE path = ?1", params![path])?;
        }
        tx.execute("DELETE FROM queue WHERE id = ?1", params![queue_id])?;
        tx.commit()?;
        Ok(())
    }

    /// Seperti [`StateDb::complete_op`] untuk rename/pindah yang sudah
    /// dikonfirmasi (lokal maupun server): entri path lama dihapus, entri
    /// path baru disimpan, antrean dibersihkan — satu transaksi.
    pub fn complete_op_move_entry(
        &self,
        queue_id: i64,
        from_path: &str,
        entry: &Entry,
    ) -> Result<(), StateError> {
        let mut conn = self.lock_conn()?;
        let tx = conn.transaction()?;
        tx.execute("DELETE FROM entries WHERE path = ?1", params![from_path])?;
        upsert_entry_in_tx(&tx, entry)?;
        tx.execute("DELETE FROM queue WHERE id = ?1", params![queue_id])?;
        tx.commit()?;
        Ok(())
    }
}

/// Upsert satu entri di dalam transaksi pemanggil (dipakai semua jalur
/// `complete_op*` agar bentuk SQL-nya tidak pernah bercabang).
fn upsert_entry_in_tx(
    tx: &rusqlite::Transaction<'_>,
    entry: &Entry,
) -> Result<(), rusqlite::Error> {
    tx.execute(
        "INSERT INTO entries (path, server_id, kind, content_hash, size,
                              mtime_local, updated_at_remote, state)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
         ON CONFLICT(path) DO UPDATE SET
             server_id = excluded.server_id,
             kind = excluded.kind,
             content_hash = excluded.content_hash,
             size = excluded.size,
             mtime_local = excluded.mtime_local,
             updated_at_remote = excluded.updated_at_remote,
             state = excluded.state",
        entry_params(entry),
    )?;
    Ok(())
}

/// Parameter SQL bersama antara upsert biasa dan transaksional.
fn entry_params(entry: &Entry) -> impl rusqlite::Params {
    rusqlite::params_from_iter(vec![
        rusqlite::types::Value::Text(entry.path.clone()),
        opt_text(&entry.server_id),
        rusqlite::types::Value::Text(entry.kind.as_str().to_string()),
        opt_text(&entry.content_hash),
        entry.size.map_or(
            rusqlite::types::Value::Null,
            rusqlite::types::Value::Integer,
        ),
        entry.mtime_local.map_or(
            rusqlite::types::Value::Null,
            rusqlite::types::Value::Integer,
        ),
        opt_text(&entry.updated_at_remote),
        rusqlite::types::Value::Text(entry.state.as_str().to_string()),
    ])
}

fn opt_text(value: &Option<String>) -> rusqlite::types::Value {
    match value {
        Some(s) => rusqlite::types::Value::Text(s.clone()),
        None => rusqlite::types::Value::Null,
    }
}

fn row_to_entry(row: &rusqlite::Row<'_>) -> Result<Entry, rusqlite::Error> {
    Ok(Entry {
        path: row.get(0)?,
        server_id: row.get(1)?,
        kind: EntryKind::from_db(&row.get::<_, String>(2)?),
        content_hash: row.get(3)?,
        size: row.get(4)?,
        mtime_local: row.get(5)?,
        updated_at_remote: row.get(6)?,
        state: EntryState::from_db(&row.get::<_, String>(7)?),
    })
}

fn row_to_queue(row: &rusqlite::Row<'_>) -> Result<QueueRecord, rusqlite::Error> {
    Ok(QueueRecord {
        id: row.get(0)?,
        op: row.get(1)?,
        payload_json: row.get(2)?,
        attempts: row.get(3)?,
        next_retry_at: row.get(4)?,
        last_error: row.get(5)?,
        created_at: row.get(6)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_entry() -> Entry {
        Entry {
            path: "Dokumen/halo.txt".into(),
            server_id: Some("file-1".into()),
            kind: EntryKind::File,
            content_hash: Some("ba7816bf".into()),
            size: Some(3),
            mtime_local: Some(1_700_000_000_000),
            updated_at_remote: Some("2026-12-31T10:00:00.000Z".into()),
            state: EntryState::Synced,
        }
    }

    #[test]
    fn upsert_get_list_delete_entry() {
        let db = StateDb::open_in_memory().expect("db memory");
        db.upsert_entry(&sample_entry()).expect("upsert");
        let got = db.get_entry("Dokumen/halo.txt").expect("get").expect("ada");
        assert_eq!(got, sample_entry());
        assert!(db.get_entry("tidak/ada").expect("get kosong").is_none());

        let mut folder = sample_entry();
        folder.path = "Dokumen".into();
        folder.kind = EntryKind::Folder;
        folder.server_id = Some("dir-1".into());
        folder.content_hash = None;
        db.upsert_entry(&folder).expect("upsert folder");

        let all = db.list_entries().expect("list");
        assert_eq!(all.len(), 2);
        assert_eq!(all[0].path, "Dokumen"); // terurut path

        // Upsert id yang sama menimpa baris yang sama, bukan duplikat.
        let mut changed = sample_entry();
        changed.size = Some(99);
        db.upsert_entry(&changed).expect("upsert ulang");
        assert_eq!(db.list_entries().expect("list").len(), 2);
        assert_eq!(
            db.get_entry("Dokumen/halo.txt")
                .expect("get")
                .expect("ada")
                .size,
            Some(99)
        );

        db.delete_entry("Dokumen/halo.txt").expect("delete");
        assert!(db.get_entry("Dokumen/halo.txt").expect("get").is_none());
    }

    #[test]
    fn meta_dan_versi_skema() {
        let db = StateDb::open_in_memory().expect("db memory");
        assert_eq!(
            db.get_meta("schema_version").expect("meta"),
            Some("1".to_string())
        );
        db.set_meta("server_url", "http://127.0.0.1:2713")
            .expect("set meta");
        assert_eq!(
            db.get_meta("server_url").expect("meta"),
            Some("http://127.0.0.1:2713".to_string())
        );
        assert_eq!(db.get_meta("tidak-ada").expect("meta"), None);
        db.delete_meta("server_url").expect("hapus meta");
        assert_eq!(db.get_meta("server_url").expect("meta"), None);
        db.delete_meta("server_url")
            .expect("hapus meta kedua tetap aman");
    }

    #[test]
    fn queue_enqueue_due_retry_dan_selesai() {
        let db = StateDb::open_in_memory().expect("db memory");
        let now = 1_700_000_000;
        let id1 = db
            .enqueue("upload", r#"{"path":"a.txt"}"#, now)
            .expect("enqueue 1");
        let id2 = db
            .enqueue("download", r#"{"id":"f1","path":"b.txt"}"#, now)
            .expect("enqueue 2");
        assert!(id2 > id1);

        let due = db.list_due(now, 10).expect("due");
        assert_eq!(due.len(), 2);
        assert_eq!(due[0].id, id1); // urutan antrean dipertahankan

        // Gagal sekali → attempts naik, retry di masa depan, belum due.
        let failed = db
            .record_failure(id1, "jaringan putus", now)
            .expect("gagal");
        assert_eq!(failed.attempts, 1);
        let next = failed.next_retry_at.expect("jadwal retry");
        assert!(next > now, "retry harus di masa depan");
        let due_now = db.list_due(now, 10).expect("due");
        assert_eq!(due_now.len(), 1);
        assert_eq!(due_now[0].id, id2);
        // Saat waktunya tiba, operasi gagal itu due lagi.
        let due_later = db.list_due(next, 10).expect("due nanti");
        assert!(due_later.iter().any(|r| r.id == id1));
        assert_eq!(
            due_later
                .iter()
                .find(|r| r.id == id1)
                .expect("ada")
                .last_error
                .as_deref(),
            Some("jaringan putus")
        );

        // Selesai (setelah konfirmasi server): antrean hilang, entri maju,
        // dalam satu operasi transaksional.
        let mut entry = Entry::new_file("a.txt");
        entry.server_id = Some("f-baru".into());
        db.complete_op(id1, Some(&entry)).expect("complete");
        assert!(db.list_queue().expect("queue").iter().all(|r| r.id != id1));
        assert_eq!(
            db.get_entry("a.txt")
                .expect("get")
                .expect("ada")
                .server_id
                .as_deref(),
            Some("f-baru")
        );

        // Operasi lain tidak tersentuh.
        assert_eq!(db.list_queue().expect("queue").len(), 1);
    }

    #[test]
    fn queue_menolak_payload_rusak() {
        let db = StateDb::open_in_memory().expect("db memory");
        assert!(matches!(
            db.enqueue("upload", "bukan json", 0),
            Err(StateError::InvalidPayload(_))
        ));
        assert!(matches!(
            db.enqueue("upload", r#"["array"]"#, 0),
            Err(StateError::InvalidPayload(_))
        ));
        assert!(matches!(
            db.enqueue("  ", r#"{"path":"x"}"#, 0),
            Err(StateError::InvalidPayload(_))
        ));
    }

    #[test]
    fn complete_upsert_two_dan_upsert_and_delete_transaksional() {
        let db = StateDb::open_in_memory().expect("db memory");
        let mut original = sample_entry();
        original.state = EntryState::Conflict;
        let mut copy = Entry::new_file("Dokumen/halo (conflict 2026-12-31 10-00).txt");
        copy.content_hash = Some("hash-remote".into());
        copy.state = EntryState::Conflict;
        let q1 = db
            .enqueue("preserve_remote_copy", r#"{"path":"Dokumen/halo.txt"}"#, 1)
            .expect("enqueue copy");
        db.complete_op_upsert_two(q1, &original, &copy)
            .expect("selesai dua entri");
        assert_eq!(
            db.get_entry("Dokumen/halo.txt")
                .expect("get")
                .expect("ada")
                .state,
            EntryState::Conflict
        );
        assert!(db.get_entry(&copy.path).expect("get copy").is_some());
        assert!(db.list_queue().expect("queue").is_empty());

        // Resolusi: upsert entri pilihan + buang salinan, satu transaksi.
        let mut resolved = original.clone();
        resolved.state = EntryState::Synced;
        resolved.content_hash = Some("hash-remote".into());
        let q2 = db
            .enqueue("resolve_remote", r#"{"path":"Dokumen/halo.txt"}"#, 2)
            .expect("enqueue resolve");
        db.complete_op_upsert_and_delete(q2, &resolved, Some(&copy.path))
            .expect("selesai resolve");
        assert_eq!(
            db.get_entry("Dokumen/halo.txt")
                .expect("get")
                .expect("ada")
                .state,
            EntryState::Synced
        );
        assert!(db.get_entry(&copy.path).expect("get copy").is_none());
        assert!(db.list_queue().expect("queue").is_empty());
    }

    #[test]
    fn aktivitas_tercatat_urut_dan_terbatas() {
        let db = StateDb::open_in_memory().expect("db memory");
        db.log_activity("upload", "a.txt", "upload baru a.txt", 100)
            .expect("log a");
        db.log_activity("download", "b.txt", "download b.txt", 200)
            .expect("log b");
        let list = db.list_activity(10).expect("list");
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].path, "b.txt", "terbaru dulu");
        assert_eq!(list[0].ts, 200);
        assert_eq!(list[1].detail, "upload baru a.txt");

        for i in 0..205_i64 {
            db.log_activity("upload", &format!("p{i}.txt"), "detail", 300 + i)
                .expect("log massal");
        }
        let trimmed = db.list_activity(500).expect("list trimmed");
        assert_eq!(trimmed.len() as i64, ACTIVITY_KEEP_LIMIT);
        assert_eq!(trimmed[0].path, "p204.txt");
    }

    #[test]
    fn db_file_persisten_antar_buka() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("state.db");
        {
            let db = StateDb::open(&path).expect("buka pertama");
            db.upsert_entry(&sample_entry()).expect("upsert");
            let id = db
                .enqueue("upload", r#"{"path":"Dokumen/halo.txt"}"#, 42)
                .expect("enqueue");
            assert_eq!(id, 1);
        }
        // Buka ulang (simulasi restart aplikasi): entries + queue utuh.
        let db = StateDb::open(&path).expect("buka ulang");
        assert_eq!(
            db.get_entry("Dokumen/halo.txt").expect("get").expect("ada"),
            sample_entry()
        );
        let queue = db.list_queue().expect("queue");
        assert_eq!(queue.len(), 1);
        assert_eq!(queue[0].op, "upload");
    }
}
