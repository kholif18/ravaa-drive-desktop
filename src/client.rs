//! API client ke server `ravaa-drive-rs` (Milestone 0).
//!
//! Kontrak yang dipakai **persis** seperti di server — jangan mengarang
//! endpoint baru (daftar lengkap: skill `api-client`). Bentuk respons
//! selalu `{success:true,data:…}` / `{success:false,error:…}`, dan angka
//! besar seperti `fileSize` tetap **string** di JSON → di-parse eksplisit
//! ke `i64` di sini ([`de_i64_lenient`]).
//!
//! Aturan keras client:
//! - token hanya hidup di memori, tidak pernah di-log (termasuk `Debug`);
//! - `401` adalah error khusus [`ClientError::Unauthorized`] — pemanggil
//!   harus berhenti dan meminta sambung ulang, bukan retry buta;
//! - kegagalan jaringan dikembalikan sebagai `Err` ke lapisan antrean
//!   (Milestone 1) untuk backoff; retry **tidak** dilakukan di sini;
//! - upload/download streaming dari/ke disk — file besar tidak dimuat ke RAM.

use serde::{Deserialize, Deserializer};
use serde_json::{json, Value};
use std::collections::{HashSet, VecDeque};
use std::fmt;
use std::path::Path;
use std::time::Duration;
use tokio::io::AsyncWriteExt;

/// Ukuran halaman listing maksimum yang diterima server (`limit` di-cap 100).
pub const LIST_PAGE_LIMIT: u16 = 100;

/// Error client API.
#[derive(Debug, thiserror::Error)]
pub enum ClientError {
    /// Konfigurasi client tidak valid (URL/token kosong, dsb.).
    #[error("invalid client configuration: {0}")]
    InvalidConfig(String),
    /// Gagal jaringan / transport HTTP.
    #[error("transport: {0}")]
    Transport(#[from] reqwest::Error),
    /// Error baca/tulis file lokal saat streaming.
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
    /// Server menolak token (401): token dicabut/kedaluwarsa/salah server.
    /// Pemanggil wajib berhenti dan menampilkan "sesi berakhir — sambungkan ulang".
    #[error("unauthenticated (401): {0}")]
    Unauthorized(String),
    /// Server menjawab `{success:false,error:…}` atau status non-2xx.
    #[error("api (http {status}): {message}")]
    Api {
        /// Status HTTP dari server.
        status: u16,
        /// Pesan `error` dari server (sudah dipotong).
        message: String,
    },
    /// Respons server tidak sesuai kontrak yang diharapkan.
    #[error("server response doesn't match the expected contract: {0}")]
    Malformed(String),
}

/// Identitas user dari `GET /api/auth/me` (atau `mobile-login`).
#[derive(Debug, Clone, Deserialize, serde::Serialize)]
pub struct UserInfo {
    /// ID user di server.
    pub id: String,
    /// Email user.
    pub email: String,
    /// Nama lengkap; server boleh mengirim `null`.
    #[serde(rename = "fullName", default)]
    pub full_name: Option<String>,
    /// Path avatar bila ada.
    #[serde(rename = "avatarPath", default)]
    pub avatar_path: Option<String>,
    /// Peran (`admin`/`user`) bila server mengirimnya.
    #[serde(default)]
    pub role: Option<String>,
    /// Kuota penyimpanan (string BigInt dari server).
    #[serde(rename = "storageLimit", default)]
    pub storage_limit: Option<String>,
    /// Pemakaian penyimpanan (string BigInt dari server).
    #[serde(rename = "storageUsed", default)]
    pub storage_used: Option<String>,
}

/// Hasil `POST /api/auth/mobile-login` — jalur bootstrap dev/test.
///
/// Token resmi per perangkat dibuat user di panel admin server (scope
/// `drive`) lalu disimpan di keyring (M2). Endpoint ini dipakai di M0
/// hanya agar fixture/integration test bisa memperoleh token tanpa UI;
/// password hanya hidup di memori selama panggilan ini.
#[derive(Debug, Clone, Deserialize)]
pub struct MobileLogin {
    /// Token `ravaa_…` yang baru dibuat server.
    pub token: String,
    /// User pemilik token.
    pub user: UserInfo,
    /// Scope token dari server (mobile-login server: drive,notes,tasks,photos).
    #[serde(default)]
    pub scopes: Vec<String>,
    /// Prefiks token untuk identifikasi di panel server.
    #[serde(default)]
    pub prefix: Option<String>,
}

/// Metadata satu file dari listing server.
#[derive(Debug, Clone, PartialEq, Deserialize, serde::Serialize)]
pub struct RemoteFile {
    /// ID file di server.
    pub id: String,
    /// Nama file (leaf saja, tanpa path folder).
    pub name: String,
    /// Folder pemilik; `null` = root.
    #[serde(rename = "folderId", default)]
    pub folder_id: Option<String>,
    /// Pemilik file.
    #[serde(rename = "ownerId", default)]
    pub owner_id: Option<String>,
    /// MIME type dari server.
    #[serde(rename = "mimeType", default)]
    pub mime_type: Option<String>,
    /// Ukuran byte. Server mengirim **string** — lihat [`de_i64_lenient`].
    #[serde(rename = "fileSize", default, deserialize_with = "de_i64_lenient")]
    pub file_size: i64,
    /// Hash konten SHA-256 hex; server boleh mengirim `null` (mis. setelah
    /// overwrite). `None` berarti "tidak diketahui", **bukan** "berbeda".
    #[serde(rename = "contentHash", default)]
    pub content_hash: Option<String>,
    /// Waktu dibuat (ISO dari server).
    #[serde(rename = "createdAt", default)]
    pub created_at: Option<String>,
    /// Waktu terakhir diubah di server (ISO).
    #[serde(rename = "updatedAt", default)]
    pub updated_at: Option<String>,
    /// Status sampah (listing normal selalu `false`).
    #[serde(rename = "isTrashed", default)]
    pub is_trashed: bool,
}

/// Metadata satu folder dari listing server.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct RemoteFolder {
    /// ID folder di server.
    pub id: String,
    /// Nama folder.
    pub name: String,
    /// Folder induk; `null` = root.
    #[serde(rename = "parentId", default)]
    pub parent_id: Option<String>,
    /// Pemilik folder.
    #[serde(rename = "ownerId", default)]
    pub owner_id: Option<String>,
    /// Status sampah.
    #[serde(rename = "isTrashed", default)]
    pub is_trashed: bool,
    /// Waktu dibuat (ISO dari server).
    #[serde(rename = "createdAt", default)]
    pub created_at: Option<String>,
    /// Waktu terakhir diubah (ISO dari server).
    #[serde(rename = "updatedAt", default)]
    pub updated_at: Option<String>,
    /// Jumlah file langsung di dalamnya (seluruh relasi, tanpa filter trash).
    #[serde(rename = "cntFiles", default, deserialize_with = "de_opt_i64_lenient")]
    pub cnt_files: Option<i64>,
    /// Jumlah subfolder langsung.
    #[serde(
        rename = "cntChildren",
        default,
        deserialize_with = "de_opt_i64_lenient"
    )]
    pub cnt_children: Option<i64>,
}

/// Satu halaman `GET /api/files`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct ListPage {
    /// File pada halaman ini.
    #[serde(default)]
    pub files: Vec<RemoteFile>,
    /// Folder pada halaman ini.
    #[serde(default)]
    pub folders: Vec<RemoteFolder>,
    /// Cursor halaman berikut; `null` bila server menganggap habis.
    #[serde(rename = "nextCursor", default)]
    pub next_cursor: Option<String>,
}

/// Seluruh isi satu folder (semua halaman digabung + deduplikasi).
#[derive(Debug, Clone, Default)]
pub struct FolderListing {
    /// File di dalam folder itu.
    pub files: Vec<RemoteFile>,
    /// Subfolder langsungnya.
    pub folders: Vec<RemoteFolder>,
}

/// Pohon remote hasil listing rekursif dari satu folder akar.
#[derive(Debug, Clone, Default)]
pub struct RemoteTree {
    /// Semua file di pohon (semua kedalaman).
    pub files: Vec<RemoteFile>,
    /// Semua folder di pohon (semua kedalaman; folder kosong tetap ada).
    pub folders: Vec<RemoteFolder>,
}

/// Satu versi lama file dari `GET /api/files/{id}/versions`.
/// `fileSize` di server tetap string (BigInt) — parse sama seperti file.
#[derive(Debug, Clone, PartialEq, serde::Serialize, Deserialize)]
pub struct FileVersion {
    /// ID versi.
    pub id: String,
    /// ID file pemilik.
    #[serde(rename = "fileId", default)]
    pub file_id: Option<String>,
    /// Path penyimpanan server (tidak ditampilkan ke pengguna).
    #[serde(default)]
    pub file_path: Option<String>,
    /// Lokasi storage server (tidak ditampilkan ke pengguna).
    #[serde(rename = "storageLocation", default)]
    pub storage_location: Option<String>,
    /// Ukuran byte versi ini.
    #[serde(rename = "fileSize", default, deserialize_with = "de_i64_lenient")]
    pub file_size: i64,
    /// MIME type versi ini.
    #[serde(rename = "mimeType", default)]
    pub mime_type: Option<String>,
    /// Waktu versi dibuat (ISO dari server) — kunci nama salinan lokal.
    #[serde(rename = "createdAt", default)]
    pub created_at: Option<String>,
}

/// Respons daftar versi: file saat ini + semua versi lama (terbaru dulu).
#[derive(Debug, Clone, PartialEq, serde::Serialize, Deserialize)]
pub struct FileVersionsResponse {
    /// File saat ini (metadata penuh ala listing).
    pub current: RemoteFile,
    /// Versi-versi lama, terbaru dulu.
    #[serde(default)]
    pub versions: Vec<FileVersion>,
    /// Apakah pengguna pemilik (boleh menghapus versi) — UI saat ini
    /// menampilkan info saja; penghapusan versi belum diekspos.
    #[serde(rename = "canDeleteVersions", default)]
    pub can_delete_versions: bool,
}

/// Statistik penyimpanan akun dari `GET /api/files/storage-stats`.
/// Server menghitungnya **live** dari berkas aktif + versi — kolom
/// `User.storageUsed` tidak pernah diperbarui saat upload (quirk lama),
/// jadi angka dari sini yang benar untuk meter kuota UI.
#[derive(Debug, Clone, PartialEq, serde::Serialize, Deserialize)]
pub struct StorageStats {
    /// Total byte terpakai (berkas aktif + semua versinya).
    #[serde(default, deserialize_with = "de_i64_lenient")]
    pub used: i64,
    /// Batas byte akun (fallback server 5 GiB bila kolom 0).
    #[serde(default, deserialize_with = "de_i64_lenient")]
    pub limit: i64,
    /// Jumlah berkas aktif.
    #[serde(rename = "totalFiles", default)]
    pub total_files: i64,
}

/// Pengguna yang membagikan item (enrichment `share.sharedBy`).
#[derive(Debug, Clone, PartialEq, serde::Serialize, Deserialize)]
pub struct SharedBy {
    /// ID pengguna pemilik.
    #[serde(default)]
    pub id: Option<String>,
    /// Nama lengkap pemilik.
    #[serde(rename = "fullName", default)]
    pub full_name: Option<String>,
    /// Email pemilik.
    #[serde(default)]
    pub email: Option<String>,
}

/// Metadata share per item (`share` pada respons shared).
#[derive(Debug, Clone, PartialEq, serde::Serialize, Deserialize)]
pub struct ShareMeta {
    /// ID baris share.
    #[serde(default)]
    pub id: Option<String>,
    /// Izin: `view` / `edit` (apa adanya dari server).
    #[serde(default)]
    pub permission: Option<String>,
    /// Waktu share dibuat (ISO).
    #[serde(rename = "createdAt", default)]
    pub created_at: Option<String>,
    /// Siapa yang membagikan.
    #[serde(rename = "sharedBy", default)]
    pub shared_by: Option<SharedBy>,
}

/// Satu berkas pada "Dibagikan ke saya" (file_json + metadata share).
#[derive(Debug, Clone, PartialEq, serde::Serialize, Deserialize)]
pub struct SharedFile {
    /// Metadata berkas itu sendiri.
    #[serde(flatten)]
    pub file: RemoteFile,
    /// Metadata share-nya.
    #[serde(default)]
    pub share: Option<ShareMeta>,
}

/// Hitungan isi folder pada respons shared (`_count`).
#[derive(Debug, Clone, PartialEq, serde::Serialize, Deserialize)]
pub struct SharedFolderCount {
    /// Jumlah berkas langsung (non-trashed) di dalamnya.
    #[serde(default)]
    pub files: i64,
}

/// Satu folder pada "Dibagikan ke saya".
#[derive(Debug, Clone, PartialEq, serde::Serialize, Deserialize)]
pub struct SharedFolder {
    /// ID folder.
    pub id: String,
    /// Nama folder.
    pub name: String,
    /// Waktu dibuat (ISO).
    #[serde(rename = "createdAt", default)]
    pub created_at: Option<String>,
    /// Jumlah berkas langsung di dalamnya.
    #[serde(rename = "_count", default)]
    pub count: Option<SharedFolderCount>,
    /// Metadata share-nya.
    #[serde(default)]
    pub share: Option<ShareMeta>,
}

/// Respons `GET /api/files/shared`.
#[derive(Debug, Clone, PartialEq, serde::Serialize, Deserialize)]
pub struct SharedWithMe {
    /// Berkas yang dibagikan langsung (di luar folder-share agar tidak dobel).
    #[serde(default)]
    pub files: Vec<SharedFile>,
    /// Folder yang dibagikan.
    #[serde(default)]
    pub folders: Vec<SharedFolder>,
}

/// Hasil `POST /api/files/bulk-move`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct BulkMoveResult {
    /// Jumlah item yang benar-benar dipindah server.
    pub moved: i64,
    /// Folder tujuan menurut server (`null` = root).
    #[serde(rename = "targetFolderId", default)]
    pub target_folder_id: Option<String>,
}

/// Hasil download streaming.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DownloadOutcome {
    /// Byte yang ditulis pada panggilan ini.
    pub bytes_written: u64,
    /// Offset awal yang benar-benar dipakai (0 bila server mengabaikan Range).
    pub resumed_from: u64,
    /// Status HTTP server (200 = penuh, 206 = parsial dari Range).
    pub http_status: u16,
}

/// Client API server. Token disimpan di memori saja.
///
/// `Clone` murah (handle HTTP reqwest + string) — dipakai service UI
/// untuk melepas client dari lock sebelum await panjang.
#[derive(Clone)]
pub struct ServerClient {
    http: reqwest::Client,
    base_url: String,
    token: String,
}

impl fmt::Debug for ServerClient {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ServerClient")
            .field("base_url", &self.base_url)
            .field("token", &"<redacted>")
            .finish()
    }
}

/// HTTP client bersama: tanpa timeout total (download/upload besar boleh
/// lama; batasnya antrean M1), connect timeout pendek agar kegagalan
/// jaringan cepat masuk antrean retry, bukan menggantung.
fn build_http_client() -> Result<reqwest::Client, ClientError> {
    reqwest::Client::builder()
        .user_agent(concat!("ravaa-drive-desktop/", env!("CARGO_PKG_VERSION")))
        .connect_timeout(Duration::from_secs(15))
        .build()
        .map_err(ClientError::Transport)
}

/// Parse angka yang di server berbentuk string BigInt (`"12345"`),
/// tetapi terima juga number JSON dan `null` (→ 0) agar perubahan kecil
/// di server tidak langsung mematahkan client. String yang tidak valid
/// tetap error — itu melanggar kontrak dan harus ketahuan.
fn de_i64_lenient<'de, D>(deserializer: D) -> Result<i64, D::Error>
where
    D: Deserializer<'de>,
{
    Ok(de_opt_i64_lenient(deserializer)?.unwrap_or(0))
}

/// Versi [`Option`] dari [`de_i64_lenient`].
fn de_opt_i64_lenient<'de, D>(deserializer: D) -> Result<Option<i64>, D::Error>
where
    D: Deserializer<'de>,
{
    let value = Option::<Value>::deserialize(deserializer)?;
    match value {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Number(n)) => n
            .as_i64()
            .or_else(|| n.as_u64().and_then(|u| i64::try_from(u).ok()))
            .map(Some)
            .ok_or_else(|| serde::de::Error::custom("angka di luar rentang i64")),
        Some(Value::String(s)) => {
            let t = s.trim();
            if t.is_empty() {
                Ok(None)
            } else {
                t.parse::<i64>()
                    .map(Some)
                    .map_err(|_| serde::de::Error::custom("invalid numeric string"))
            }
        }
        Some(other) => Err(serde::de::Error::custom(format!(
            "tipe tak terduga untuk angka: {}",
            other
                .as_object()
                .map(|_| "object")
                .or_else(|| other.as_array().map(|_| "array"))
                .unwrap_or("bool")
        ))),
    }
}

/// Pesan `error` dari body `{success:false,error:…}`, dipotong aman.
fn extract_error_message(body: &str) -> String {
    if let Ok(value) = serde_json::from_str::<Value>(body) {
        if let Some(msg) = value.get("error").and_then(Value::as_str) {
            return truncate(msg, 300);
        }
    }
    let trimmed = body.trim();
    if trimmed.is_empty() {
        "empty response".to_string()
    } else {
        truncate(trimmed, 300)
    }
}

/// Potong teks pada batas char (pesan server masuk log lokal).
fn truncate(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        text.to_string()
    } else {
        let mut out: String = text.chars().take(max_chars).collect();
        out.push('…');
        out
    }
}

impl ServerClient {
    /// Buat client untuk `base_url` dengan Bearer `token`.
    ///
    /// `base_url` divalidasi sebagai URL dan slash penutup dibuang.
    /// Token kosong ditolak; token tidak divalidasi lebih jauh di sini
    /// (server yang memutuskan valid/tidaknya lewat 401).
    pub fn new(base_url: &str, token: &str) -> Result<Self, ClientError> {
        let trimmed = base_url.trim().trim_end_matches('/');
        if trimmed.is_empty() {
            return Err(ClientError::InvalidConfig("empty server URL".to_string()));
        }
        reqwest::Url::parse(trimmed)
            .map_err(|e| ClientError::InvalidConfig(format!("invalid server URL: {e}")))?;
        let token = token.trim();
        if token.is_empty() {
            return Err(ClientError::InvalidConfig("empty token".to_string()));
        }
        Ok(Self {
            http: build_http_client()?,
            base_url: trimmed.to_string(),
            token: token.to_string(),
        })
    }

    /// URL dasar server (tanpa slash penutup) — aman untuk log/status UI.
    pub fn base_url(&self) -> &str {
        &self.base_url
    }

    fn url(&self, path: &str) -> String {
        format!("{}{}", self.base_url, path)
    }

    /// Login email+password → token baru (`POST /api/auth/mobile-login`).
    ///
    /// Panggilan publik tanpa Bearer. Dipakai untuk bootstrap dev dan
    /// integration test fixture; jalur produk tetap token per perangkat
    /// dari panel admin yang disimpan di keyring (M2).
    pub async fn mobile_login(
        base_url: &str,
        email: &str,
        password: &str,
        device_name: &str,
    ) -> Result<MobileLogin, ClientError> {
        let trimmed = base_url.trim().trim_end_matches('/');
        reqwest::Url::parse(trimmed)
            .map_err(|e| ClientError::InvalidConfig(format!("invalid server URL: {e}")))?;
        let http = build_http_client()?;
        let resp = http
            .post(format!("{trimmed}/api/auth/mobile-login"))
            .json(&json!({
                "email": email,
                "password": password,
                "deviceName": device_name,
            }))
            .send()
            .await?;
        let data = parse_envelope(resp).await?;
        serde_json::from_value(data).map_err(|e| {
            ClientError::Malformed(format!("unexpected shape of mobile-login data: {e}"))
        })
    }

    /// Uji login: `GET /api/auth/me` → identitas user token ini.
    pub async fn me(&self) -> Result<UserInfo, ClientError> {
        let data = self.get_data("/api/auth/me").await?;
        let user = data.get("user").cloned().ok_or_else(|| {
            ClientError::Malformed("data from /api/auth/me is missing the user field".into())
        })?;
        serde_json::from_value(user)
            .map_err(|e| ClientError::Malformed(format!("unexpected shape of user data: {e}")))
    }

    /// Satu halaman listing: `GET /api/files?folderId=&limit=&cursor=`.
    ///
    /// `folder_id = None` / `"root"` berarti root (sama seperti server).
    /// `limit` di-clamp ke 1..=100 (server meng-cap 100; nilai 0 di server
    /// menghasilkan halaman kosong yang bisa membuat loop tak berujung).
    pub async fn list_page(
        &self,
        folder_id: Option<&str>,
        cursor: Option<&str>,
        limit: u16,
    ) -> Result<ListPage, ClientError> {
        let limit = limit.clamp(1, LIST_PAGE_LIMIT);
        let mut query: Vec<(&str, String)> = vec![("limit", limit.to_string())];
        if let Some(fid) = folder_id.filter(|f| !f.is_empty() && *f != "root") {
            query.push(("folderId", fid.to_string()));
        }
        if let Some(c) = cursor.filter(|c| !c.is_empty()) {
            query.push(("cursor", c.to_string()));
        }
        let resp = self
            .http
            .get(self.url("/api/files"))
            .bearer_auth(&self.token)
            .query(&query)
            .send()
            .await?;
        let data = parse_envelope(resp).await?;
        serde_json::from_value(data)
            .map_err(|e| ClientError::Malformed(format!("unexpected shape of listing data: {e}")))
    }

    /// Seluruh isi satu folder: ikuti `nextCursor` sampai habis.
    ///
    /// Quirk server yang ditangani di sini (lihat `list.rs` server):
    /// cursor yang sama diterapkan **independen** ke query files dan
    /// folders, dan `nextCursor` adalah id item terakhir *files* dulu.
    /// Akibatnya, bila satu folder punya >100 file **dan** >100 subfolder,
    /// rantai cursor biasa kehilangan subfolder setelah halaman pertama
    /// (cursor berupa id file membuat query folders kosong). Karena
    /// kehilangan folder = kehilangan seluruh isinya saat sync, kasus itu
    /// dideteksi ([`folder_sweep_cursor`]) dan disapu khusus memakai
    /// cursor id folder terakhir — query files lalu kosong, query folders
    /// lanjut dengan benar. Hasil tetap deduplikasi per id.
    pub async fn list_folder_all(
        &self,
        folder_id: Option<&str>,
    ) -> Result<FolderListing, ClientError> {
        let mut out = FolderListing::default();
        let mut seen_files: HashSet<String> = HashSet::new();
        let mut seen_folders: HashSet<String> = HashSet::new();
        let mut sweep_cursor: Option<String> = None;

        // Rantai utama mengikuti nextCursor.
        let mut cursor: Option<String> = None;
        let mut visited_cursors: HashSet<String> = HashSet::new();
        loop {
            if let Some(c) = &cursor {
                if !visited_cursors.insert(c.clone()) {
                    return Err(ClientError::Malformed(
                        "repeated pagination cursor (server is not advancing)".into(),
                    ));
                }
            }
            let page = self
                .list_page(folder_id, cursor.as_deref(), LIST_PAGE_LIMIT)
                .await?;
            if sweep_cursor.is_none() {
                sweep_cursor = folder_sweep_cursor(&page, LIST_PAGE_LIMIT);
            }
            let next = page.next_cursor.clone();
            push_files(&mut out.files, &mut seen_files, page.files);
            push_folders(&mut out.folders, &mut seen_folders, page.folders);
            match next {
                Some(n) if !n.is_empty() => cursor = Some(n),
                _ => break,
            }
        }

        // Sapuan folder bila rantai utama terdeteksi memotong subfolder.
        if let Some(start) = sweep_cursor {
            let mut cursor = Some(start);
            let mut visited: HashSet<String> = HashSet::new();
            while let Some(cur) = cursor.clone() {
                if !visited.insert(cur.clone()) {
                    return Err(ClientError::Malformed(
                        "repeated folder-sweep cursor (server is not advancing)".into(),
                    ));
                }
                let page = self
                    .list_page(folder_id, Some(&cur), LIST_PAGE_LIMIT)
                    .await?;
                let page_folder_count = page.folders.len();
                let last_folder_id = page.folders.last().map(|f| f.id.clone());
                push_files(&mut out.files, &mut seen_files, page.files);
                push_folders(&mut out.folders, &mut seen_folders, page.folders);
                if page_folder_count < LIST_PAGE_LIMIT as usize {
                    break;
                }
                match last_folder_id {
                    Some(last) if last != cur => cursor = Some(last),
                    _ => break,
                }
            }
        }

        Ok(out)
    }

    /// Listing rekursif dari `root` (default root server bila `None`):
    /// BFS per folder memakai [`ServerClient::list_folder_all`].
    ///
    /// Folder kosong ikut terkumpul (server memodelkan folder sebagai
    /// entitas tersendiri, bukan sekadar awalan path file).
    pub async fn list_tree(&self, root: Option<&str>) -> Result<RemoteTree, ClientError> {
        let mut tree = RemoteTree::default();
        let mut seen_files: HashSet<String> = HashSet::new();
        let mut seen_folders: HashSet<String> = HashSet::new();
        let mut visited_folders: HashSet<String> = HashSet::new();
        if let Some(id) = root.filter(|r| !r.is_empty()) {
            visited_folders.insert(id.to_string());
        }
        let mut queue: VecDeque<Option<String>> = VecDeque::new();
        queue.push_back(root.map(|s| s.to_string()));

        while let Some(folder_id) = queue.pop_front() {
            let listing = self.list_folder_all(folder_id.as_deref()).await?;
            push_files(&mut tree.files, &mut seen_files, listing.files);
            for folder in listing.folders {
                let is_new = seen_folders.insert(folder.id.clone());
                if is_new {
                    let child_id = folder.id.clone();
                    tree.folders.push(folder);
                    // Setiap folder hanya dikunjungi sekali; siklus di
                    // data server (seharusnya tak ada) tidak membuat loop.
                    if visited_folders.insert(child_id.clone()) {
                        queue.push_back(Some(child_id));
                    }
                }
            }
        }
        Ok(tree)
    }

    /// Buat folder: `POST /api/folders` `{name, parentId}` → folder baru.
    pub async fn create_folder(
        &self,
        name: &str,
        parent_id: Option<&str>,
    ) -> Result<RemoteFolder, ClientError> {
        let resp = self
            .http
            .post(self.url("/api/folders"))
            .bearer_auth(&self.token)
            .json(&json!({
                "name": name,
                "parentId": parent_id.filter(|p| !p.is_empty()),
            }))
            .send()
            .await?;
        let data = parse_envelope(resp).await?;
        let folder = data.get("folder").cloned().ok_or_else(|| {
            ClientError::Malformed("data from POST /api/folders is missing the folder field".into())
        })?;
        serde_json::from_value(folder)
            .map_err(|e| ClientError::Malformed(format!("unexpected shape of folder data: {e}")))
    }

    /// Rename satu file: `PATCH /api/files/{id}` `{name}` → file terbaru.
    ///
    /// Respons server: `data.file`. Dipakai eksekusi antrean M1 untuk
    /// rename sisi lokal yang terdeteksi diff.
    pub async fn rename_file(&self, file_id: &str, name: &str) -> Result<RemoteFile, ClientError> {
        let resp = self
            .http
            .patch(self.url(&format!("/api/files/{file_id}")))
            .bearer_auth(&self.token)
            .json(&json!({ "name": name }))
            .send()
            .await?;
        let data = parse_envelope(resp).await?;
        let file = data.get("file").cloned().ok_or_else(|| {
            ClientError::Malformed("data from PATCH file is missing the file field".into())
        })?;
        serde_json::from_value(file).map_err(|e| {
            ClientError::Malformed(format!("unexpected shape of rename result data: {e}"))
        })
    }

    /// Trash satu file (soft-delete): `PATCH /api/files/{id}` `{isTrashed:true}`.
    ///
    /// Ini "hapus" versi sinkronisasi — bukan DELETE permanen. File hilang
    /// dari listing normal tapi masih bisa direstorasi dari trash server.
    pub async fn trash_file(&self, file_id: &str) -> Result<RemoteFile, ClientError> {
        let resp = self
            .http
            .patch(self.url(&format!("/api/files/{file_id}")))
            .bearer_auth(&self.token)
            .json(&json!({ "isTrashed": true }))
            .send()
            .await?;
        let data = parse_envelope(resp).await?;
        let file = data.get("file").cloned().ok_or_else(|| {
            ClientError::Malformed("data from trash file is missing the file field".into())
        })?;
        serde_json::from_value(file).map_err(|e| {
            ClientError::Malformed(format!("unexpected shape of trash result data: {e}"))
        })
    }

    /// Trash satu folder (soft-delete): `DELETE /api/folders/{id}`.
    ///
    /// Server hanya menandai foldernya; isi yang masih ada di dalamnya
    /// tidak ikut ter-trash — engine mentrash anak-anaknya lebih dulu
    /// (urutan diff: penghapusan anak sebelum induk).
    pub async fn trash_folder(&self, folder_id: &str) -> Result<(), ClientError> {
        let resp = self
            .http
            .delete(self.url(&format!("/api/folders/{folder_id}")))
            .bearer_auth(&self.token)
            .send()
            .await?;
        parse_envelope(resp).await?;
        Ok(())
    }

    /// Pindah file/folder ke folder lain: `POST /api/files/bulk-move`
    /// `{ids, folderId}` (`folderId: null` = root) → jumlah yang pindah.
    ///
    /// Server diam-diam melewati item yang tidak bisa dipindah (mis.
    /// sudah trash), jadi `moved == 0` wajib diperlakukan pemanggil
    /// sebagai kegagalan — bukan sukses senyap.
    pub async fn bulk_move(
        &self,
        ids: &[String],
        folder_id: Option<&str>,
    ) -> Result<BulkMoveResult, ClientError> {
        let resp = self
            .http
            .post(self.url("/api/files/bulk-move"))
            .bearer_auth(&self.token)
            .json(&json!({
                "ids": ids,
                "folderId": folder_id.filter(|f| !f.is_empty()),
            }))
            .send()
            .await?;
        let data = parse_envelope(resp).await?;
        serde_json::from_value(data)
            .map_err(|e| ClientError::Malformed(format!("unexpected shape of bulk-move data: {e}")))
    }

    /// Upload satu file: `POST /api/files/upload` multipart streaming.
    ///
    /// File dibaca dari disk sebagai stream (bukan dimuat ke RAM) lewat
    /// `Part::stream_with_length`. `mode` diteruskan apa adanya ke server
    /// (`overwrite` / `keep-both`); tanpa mode, nama yang sudah ada di
    /// server menghasilkan 409 — client **tidak** memutuskan diam-diam,
    /// keputusan konflik adalah ranah diff/antrean engine (M1/M4).
    pub async fn upload_file(
        &self,
        local_path: &Path,
        folder_id: Option<&str>,
        mode: Option<&str>,
    ) -> Result<RemoteFile, ClientError> {
        let metadata = tokio::fs::metadata(local_path).await?;
        if !metadata.is_file() {
            return Err(ClientError::InvalidConfig(format!(
                "not a file: {}",
                local_path.display()
            )));
        }
        let file_name = local_path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .filter(|n| !n.is_empty())
            .ok_or_else(|| {
                ClientError::InvalidConfig(format!("empty file name: {}", local_path.display()))
            })?;
        let file = tokio::fs::File::open(local_path).await?;
        let part =
            reqwest::multipart::Part::stream_with_length(reqwest::Body::from(file), metadata.len())
                .file_name(file_name)
                .mime_str(&guess_mime(local_path))?;
        let mut form = reqwest::multipart::Form::new();
        if let Some(fid) = folder_id.filter(|f| !f.is_empty() && *f != "root") {
            form = form.text("folderId", fid.to_string());
        }
        if let Some(m) = mode.filter(|m| !m.is_empty()) {
            form = form.text("mode", m.to_string());
        }
        form = form.part("file", part);

        let resp = self
            .http
            .post(self.url("/api/files/upload"))
            .bearer_auth(&self.token)
            .multipart(form)
            .send()
            .await?;
        let data = parse_envelope(resp).await?;
        let file = data.get("file").cloned().ok_or_else(|| {
            ClientError::Malformed("data from upload is missing the file field".into())
        })?;
        serde_json::from_value(file).map_err(|e| {
            ClientError::Malformed(format!("unexpected shape of upload file data: {e}"))
        })
    }

    /// Berkas & folder yang dibagikan kepadaku: `GET /api/files/shared`.
    pub async fn list_shared_with_me(&self) -> Result<SharedWithMe, ClientError> {
        let data = self.get_data("/api/files/shared").await?;
        serde_json::from_value(data).map_err(|e| {
            ClientError::Malformed(format!("unexpected shape of shared-with-me data: {e}"))
        })
    }

    /// Bagikan item ke pengguna lain: `POST /api/files/bulk-share`
    /// `{ids, email, permission}`. Dipakai test & fondasi My Shares.
    pub async fn bulk_share(
        &self,
        ids: &[String],
        email: &str,
        permission: &str,
    ) -> Result<(), ClientError> {
        let resp = self
            .http
            .post(self.url("/api/files/bulk-share"))
            .bearer_auth(&self.token)
            .json(&json!({ "ids": ids, "email": email, "permission": permission }))
            .send()
            .await?;
        parse_envelope(resp).await?;
        Ok(())
    }

    /// Statistik penyimpanan akun: `GET /api/files/storage-stats`.
    pub async fn storage_stats(&self) -> Result<StorageStats, ClientError> {
        let data = self.get_data("/api/files/storage-stats").await?;
        serde_json::from_value(data).map_err(|e| {
            ClientError::Malformed(format!("unexpected shape of storage-stats data: {e}"))
        })
    }

    /// Daftar versi satu file: `GET /api/files/{id}/versions`.
    pub async fn list_versions(&self, file_id: &str) -> Result<FileVersionsResponse, ClientError> {
        let data = self
            .get_data(&format!("/api/files/{file_id}/versions"))
            .await?;
        serde_json::from_value(data).map_err(|e| {
            ClientError::Malformed(format!("unexpected shape of version list data: {e}"))
        })
    }

    /// Pulihkan satu versi menjadi isi file saat ini di server:
    /// `POST /api/files/{id}/versions/{versionId}/restore`
    /// (server juga menerima path tanpa `/restore` — komentar di server).
    /// Byte lama menjadi versi baru, jadi restore bisa dibatalkan
    /// dengan cara yang sama. Mengembalikan file terbaru dari server.
    pub async fn restore_version(
        &self,
        file_id: &str,
        version_id: &str,
    ) -> Result<RemoteFile, ClientError> {
        let resp = self
            .http
            .post(self.url(&format!(
                "/api/files/{file_id}/versions/{version_id}/restore"
            )))
            .bearer_auth(&self.token)
            .send()
            .await?;
        let data = parse_envelope(resp).await?;
        let file = data.get("file").cloned().ok_or_else(|| {
            ClientError::Malformed("data from version restore is missing the file field".into())
        })?;
        serde_json::from_value(file).map_err(|e| {
            ClientError::Malformed(format!("unexpected shape of restore result data: {e}"))
        })
    }

    /// Unduh byte satu versi lama ke file lokal `dest`:
    /// `GET /api/files/{id}/versions/{versionId}/download` streaming.
    /// Tidak mengubah apa pun di server maupun file asli di folder sinkron.
    pub async fn download_version_to_file(
        &self,
        file_id: &str,
        version_id: &str,
        dest: &Path,
    ) -> Result<u64, ClientError> {
        if let Some(parent) = dest.parent() {
            if !parent.as_os_str().is_empty() {
                tokio::fs::create_dir_all(parent).await?;
            }
        }
        let resp = self
            .http
            .get(self.url(&format!(
                "/api/files/{file_id}/versions/{version_id}/download"
            )))
            .bearer_auth(&self.token)
            .send()
            .await?;
        let status = resp.status();
        if status == reqwest::StatusCode::UNAUTHORIZED {
            let body = resp.text().await.unwrap_or_default();
            return Err(ClientError::Unauthorized(extract_error_message(&body)));
        }
        if !status.is_success() {
            let body = resp.text().await.unwrap_or_default();
            return Err(ClientError::Api {
                status: status.as_u16(),
                message: extract_error_message(&body),
            });
        }
        let mut resp = resp;
        let mut file = tokio::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .open(dest)
            .await?;
        let mut written: u64 = 0;
        while let Some(chunk) = resp.chunk().await? {
            file.write_all(&chunk).await?;
            written += chunk.len() as u64;
        }
        file.flush().await?;
        Ok(written)
    }

    /// Download `GET /api/files/{id}/raw` streaming ke file `dest`.
    ///
    /// `resume_from > 0` meminta `Range: bytes=<n>-` (server mendukung):
    /// bila server membalas 206, stream **ditambahkan** ke file; bila
    /// server mengabaikan Range (200), file ditulis ulang dari awal —
    /// jangan pernah menempelkan stream penuh ke `.part` lama.
    /// Pemanggil bertanggung jawab atas penamaan `.part` + rename atomik
    /// (engine M1); fungsi ini hanya melakukan transfer byte.
    pub async fn download_raw_to_file(
        &self,
        file_id: &str,
        dest: &Path,
        resume_from: u64,
    ) -> Result<DownloadOutcome, ClientError> {
        if let Some(parent) = dest.parent() {
            if !parent.as_os_str().is_empty() {
                tokio::fs::create_dir_all(parent).await?;
            }
        }
        let mut request = self
            .http
            .get(self.url(&format!("/api/files/{file_id}/raw")))
            .bearer_auth(&self.token);
        if resume_from > 0 {
            request = request.header(reqwest::header::RANGE, format!("bytes={resume_from}-"));
        }
        let mut resp = request.send().await?;
        let status = resp.status();

        if status == reqwest::StatusCode::UNAUTHORIZED {
            let body = resp.text().await.unwrap_or_default();
            return Err(ClientError::Unauthorized(extract_error_message(&body)));
        }
        let append = resume_from > 0 && status == reqwest::StatusCode::PARTIAL_CONTENT;
        if !status.is_success()
            || (resume_from > 0
                && status != reqwest::StatusCode::PARTIAL_CONTENT
                && status != reqwest::StatusCode::OK)
        {
            let body = resp.text().await.unwrap_or_default();
            return Err(ClientError::Api {
                status: status.as_u16(),
                message: extract_error_message(&body),
            });
        }

        let mut options = tokio::fs::OpenOptions::new();
        options.write(true).create(true);
        if append {
            options.append(true);
        } else {
            options.truncate(true);
        }
        let mut file = options.open(dest).await?;

        let mut bytes_written: u64 = 0;
        while let Some(chunk) = resp.chunk().await? {
            file.write_all(&chunk).await?;
            bytes_written += chunk.len() as u64;
        }
        file.flush().await?;

        Ok(DownloadOutcome {
            bytes_written,
            resumed_from: if append { resume_from } else { 0 },
            http_status: status.as_u16(),
        })
    }

    /// GET + parse envelope `{success,data}` → `data`.
    async fn get_data(&self, path: &str) -> Result<Value, ClientError> {
        let resp = self
            .http
            .get(self.url(path))
            .bearer_auth(&self.token)
            .send()
            .await?;
        parse_envelope(resp).await
    }
}

/// Parse envelope respons JSON API: cabang sukses / 401 / error server.
async fn parse_envelope(resp: reqwest::Response) -> Result<Value, ClientError> {
    let status = resp.status();
    let body = resp.text().await?;
    if status == reqwest::StatusCode::UNAUTHORIZED {
        return Err(ClientError::Unauthorized(extract_error_message(&body)));
    }
    let value: Value = serde_json::from_str(&body).map_err(|e| {
        ClientError::Malformed(format!(
            "response body is not JSON (http {}): {e}",
            status.as_u16()
        ))
    })?;
    match value.get("success").and_then(Value::as_bool) {
        Some(true) if status.is_success() => Ok(value.get("data").cloned().unwrap_or(Value::Null)),
        Some(true) => Err(ClientError::Api {
            status: status.as_u16(),
            message: extract_error_message(&body),
        }),
        Some(false) => Err(ClientError::Api {
            status: status.as_u16(),
            message: extract_error_message(&body),
        }),
        None => Err(ClientError::Malformed(format!(
            "response is missing the success field (http {})",
            status.as_u16()
        ))),
    }
}

/// Tambahkan file yang id-nya belum ada (deduplikasi pagination quirk).
fn push_files(out: &mut Vec<RemoteFile>, seen: &mut HashSet<String>, incoming: Vec<RemoteFile>) {
    for file in incoming {
        if seen.insert(file.id.clone()) {
            out.push(file);
        }
    }
}

/// Tambahkan folder yang id-nya belum ada.
fn push_folders(
    out: &mut Vec<RemoteFolder>,
    seen: &mut HashSet<String>,
    incoming: Vec<RemoteFolder>,
) {
    for folder in incoming {
        if seen.insert(folder.id.clone()) {
            out.push(folder);
        }
    }
}

/// Deteksi kebutuhan sapuan folder pada satu halaman (lihat dokumen
/// [`ServerClient::list_folder_all`]). Mengembalikan id folder terakhir
/// halaman itu sebagai cursor awal sapuan bila terdeteksi.
fn folder_sweep_cursor(page: &ListPage, limit: u16) -> Option<String> {
    if page.folders.len() != limit as usize {
        return None;
    }
    let next = page.next_cursor.as_ref()?;
    // Cursor dari server adalah id file terakhir bila files penuh —
    // tepat kasus berbahaya: halaman berikut tidak memuat folder sama sekali.
    if page.files.iter().any(|f| &f.id == next) {
        page.folders.last().map(|f| f.id.clone())
    } else {
        None
    }
}

/// Tebakan MIME minimal dari ekstensi untuk part multipart.
/// Server memakai header ini (`file.type` lama); kosong pun server jatuh
/// ke `application/octet-stream`, jadi tebakan yang meleset tidak fatal.
fn guess_mime(path: &Path) -> String {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    let mime = match ext.as_str() {
        "txt" => "text/plain",
        "md" => "text/markdown",
        "html" | "htm" => "text/html",
        "css" => "text/css",
        "js" | "mjs" => "text/javascript",
        "json" => "application/json",
        "csv" => "text/csv",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "svg" => "image/svg+xml",
        "pdf" => "application/pdf",
        "zip" => "application/zip",
        "mp3" => "audio/mpeg",
        "mp4" => "video/mp4",
        _ => "application/octet-stream",
    };
    mime.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn remote_file(id: &str) -> RemoteFile {
        RemoteFile {
            id: id.into(),
            name: format!("{id}.txt"),
            folder_id: None,
            owner_id: None,
            mime_type: Some("text/plain".into()),
            file_size: 3,
            content_hash: None,
            created_at: None,
            updated_at: None,
            is_trashed: false,
        }
    }

    fn remote_folder(id: &str) -> RemoteFolder {
        RemoteFolder {
            id: id.into(),
            name: id.into(),
            parent_id: None,
            owner_id: None,
            is_trashed: false,
            created_at: None,
            updated_at: None,
            cnt_files: None,
            cnt_children: None,
        }
    }

    #[test]
    fn file_size_string_diparse_ke_i64() {
        // Bentuk persis dari server: fileSize string, contentHash null.
        let value = serde_json::json!({
            "id": "f1",
            "name": "halo.txt",
            "folderId": null,
            "ownerId": "u1",
            "mimeType": "text/plain",
            "fileSize": "12345",
            "isStarred": false,
            "isTrashed": false,
            "contentHash": null,
            "createdAt": "2026-12-31T10:00:00.000Z",
            "updatedAt": "2026-12-31T11:00:00.000Z"
        });
        let file: RemoteFile = serde_json::from_value(value).expect("parse file");
        assert_eq!(file.file_size, 12345);
        assert_eq!(file.content_hash, None);
        assert_eq!(file.updated_at.as_deref(), Some("2026-12-31T11:00:00.000Z"));

        // Number JSON juga diterima (defensif terhadap perubahan server).
        let value2 = serde_json::json!({ "id": "f2", "name": "b", "fileSize": 7 });
        let file2: RemoteFile = serde_json::from_value(value2).expect("parse file number");
        assert_eq!(file2.file_size, 7);
    }

    #[test]
    fn folder_count_bulat_atau_string() {
        let value = serde_json::json!({
            "id": "d1", "name": "Dokumen", "parentId": null,
            "cntFiles": 12, "cntChildren": "3"
        });
        let folder: RemoteFolder = serde_json::from_value(value).expect("parse folder");
        assert_eq!(folder.cnt_files, Some(12));
        assert_eq!(folder.cnt_children, Some(3));
    }

    #[test]
    fn deteksi_sapuan_folder_hanya_pada_cursor_file() {
        // Files penuh + folders penuh, cursor = file terakhir → bahaya.
        let page = ListPage {
            files: vec![remote_file("f-1"), remote_file("f-2")],
            folders: vec![remote_folder("d-1"), remote_folder("d-2")],
            next_cursor: Some("f-2".into()),
        };
        assert_eq!(folder_sweep_cursor(&page, 2), Some("d-2".into()));

        // Files tidak penuh, cursor = folder terakhir → rantai aman.
        let page = ListPage {
            files: vec![remote_file("f-1")],
            folders: vec![remote_folder("d-1"), remote_folder("d-2")],
            next_cursor: Some("d-2".into()),
        };
        assert_eq!(folder_sweep_cursor(&page, 2), None);

        // Folders tidak penuh → tak ada yang terpotong.
        let page = ListPage {
            files: vec![remote_file("f-1"), remote_file("f-2")],
            folders: vec![remote_folder("d-1")],
            next_cursor: Some("f-2".into()),
        };
        assert_eq!(folder_sweep_cursor(&page, 2), None);
    }

    #[test]
    fn client_debug_merahasiakan_token() {
        let client = ServerClient::new("http://127.0.0.1:2713/", "ravaa_RAHASIA").expect("client");
        assert_eq!(client.base_url(), "http://127.0.0.1:2713");
        let dbg = format!("{client:?}");
        assert!(!dbg.contains("RAHASIA"), "token bocor: {dbg}");
    }

    #[test]
    fn client_menolak_token_dan_url_kosong() {
        assert!(matches!(
            ServerClient::new("http://127.0.0.1:2713", "  "),
            Err(ClientError::InvalidConfig(_))
        ));
        assert!(matches!(
            ServerClient::new("bukan url sama sekali", "ravaa_x"),
            Err(ClientError::InvalidConfig(_))
        ));
    }

    #[test]
    fn parse_daftar_versi_dari_server() {
        // Bentuk persis respons server: current ringkas (fileSize string)
        // + versions (fileSize string, createdAt ISO).
        let value = serde_json::json!({
            "current": {
                "id": "f1", "name": "sejarah.txt", "fileSize": "20",
                "mimeType": "text/plain", "updatedAt": "2026-12-31T10:00:00.000Z",
                "ownerId": "u1"
            },
            "versions": [
                {
                    "id": "v2", "fileId": "f1", "filePath": "u1_abcd.txt",
                    "storageLocation": null, "fileSize": "8",
                    "mimeType": "text/plain", "createdAt": "2026-12-30T09:00:00.000Z"
                },
                {
                    "id": "v1", "fileId": "f1", "filePath": "u1_efgh.txt",
                    "storageLocation": null, "fileSize": "5",
                    "mimeType": "text/plain", "createdAt": "2026-12-29T09:00:00.000Z"
                }
            ],
            "canDeleteVersions": true
        });
        let resp: FileVersionsResponse = serde_json::from_value(value).expect("parse versi");
        assert_eq!(resp.current.file_size, 20);
        assert_eq!(resp.versions.len(), 2);
        assert_eq!(resp.versions[0].file_size, 8);
        assert_eq!(
            resp.versions[0].created_at.as_deref(),
            Some("2026-12-30T09:00:00.000Z")
        );
        assert!(resp.can_delete_versions);
    }

    #[test]
    fn parse_storage_stats_number_dan_string() {
        // Server mengirim number (json_number), tapi deserializer kita
        // juga menerima string BigInt bila suatu saat berubah.
        let by_number: StorageStats = serde_json::from_value(
            serde_json::json!({"used": 12345, "limit": 5368709120_i64, "totalFiles": 7}),
        )
        .expect("parse number");
        assert_eq!(by_number.used, 12345);
        assert_eq!(by_number.limit, 5_368_709_120);
        assert_eq!(by_number.total_files, 7);
        let by_string: StorageStats = serde_json::from_value(
            serde_json::json!({"used": "999", "limit": "1024", "totalFiles": 1}),
        )
        .expect("parse string");
        assert_eq!(by_string.used, 999);
    }

    #[test]
    fn parse_shared_with_me_dari_server() {
        // Bentuk persis respons server: files = file_json + share,
        // folders = {id,name,createdAt,_count,share}.
        let value = serde_json::json!({
            "files": [{
                "id": "f1", "name": "laporan.txt", "folderId": "d1",
                "ownerId": "u2", "filePath": "x", "storageLocation": null,
                "mimeType": "text/plain", "fileSize": "42", "isStarred": false,
                "isTrashed": false, "contentHash": null,
                "createdAt": "2026-12-30T09:00:00.000Z", "updatedAt": "2026-12-30T09:00:00.000Z",
                "share": {
                    "id": "s1", "permission": "view",
                    "createdAt": "2026-12-30T10:00:00.000Z",
                    "sharedBy": {"id": "u2", "fullName": "Dua", "email": "dua@contoh.id"},
                    "sharedWithGroupId": null
                }
            }],
            "folders": [{
                "id": "d9", "name": "Tim", "createdAt": "2026-12-29T09:00:00.000Z",
                "_count": {"files": 3, "children": 0},
                "share": {"id": "s2", "permission": "edit", "createdAt": "2026-12-29T10:00:00.000Z",
                          "sharedBy": {"id": "u2", "fullName": "Dua", "email": null}, "sharedWithGroupId": null}
            }]
        });
        let resp: SharedWithMe = serde_json::from_value(value).expect("parse shared");
        assert_eq!(resp.files.len(), 1);
        assert_eq!(resp.files[0].file.name, "laporan.txt");
        assert_eq!(resp.files[0].file.file_size, 42);
        assert_eq!(
            resp.files[0]
                .share
                .as_ref()
                .and_then(|s| s.permission.as_deref()),
            Some("view")
        );
        assert_eq!(
            resp.files[0]
                .share
                .as_ref()
                .and_then(|s| s.shared_by.as_ref())
                .and_then(|b| b.email.as_deref()),
            Some("dua@contoh.id")
        );
        assert_eq!(resp.folders.len(), 1);
        assert_eq!(resp.folders[0].count.as_ref().map(|c| c.files), Some(3));
    }

    #[test]
    fn serialisasi_ke_ui_memakai_camelcase_server() {
        // Kontrak UI (App.jsx): struct cermin-server ini diserialisasi
        // dengan nama camelCase server (`fileSize`, `updatedAt`, …),
        // BUKAN snake_case Rust. Aman dari regresi "Saat ini: —" di
        // tab Riwayat/Dibagikan yang dulu membaca `file_size`.
        let file = RemoteFile {
            id: "f1".into(),
            name: "laporan.txt".into(),
            folder_id: None,
            owner_id: Some("u1".into()),
            mime_type: Some("text/plain".into()),
            file_size: 42,
            content_hash: Some("abc".into()),
            created_at: Some("2026-12-30T09:00:00.000Z".into()),
            updated_at: Some("2026-12-30T10:00:00.000Z".into()),
            is_trashed: false,
        };
        let v = serde_json::to_value(&file).expect("serialisasi RemoteFile");
        assert_eq!(v["fileSize"], 42);
        assert_eq!(v["updatedAt"], "2026-12-30T10:00:00.000Z");
        assert_eq!(v["mimeType"], "text/plain");
        assert!(
            v.get("file_size").is_none(),
            "kunci UI harus camelCase: {v}"
        );

        let versi = FileVersion {
            id: "v1".into(),
            file_id: Some("f1".into()),
            file_path: None,
            storage_location: None,
            file_size: 7,
            mime_type: Some("text/plain".into()),
            created_at: Some("2026-12-29T09:00:00.000Z".into()),
        };
        let v = serde_json::to_value(&versi).expect("serialisasi FileVersion");
        assert_eq!(v["fileSize"], 7);
        assert_eq!(v["createdAt"], "2026-12-29T09:00:00.000Z");
        assert_eq!(v["mimeType"], "text/plain");

        let folder = SharedFolder {
            id: "d1".into(),
            name: "Tim".into(),
            created_at: Some("2026-12-29T09:00:00.000Z".into()),
            count: Some(SharedFolderCount { files: 3 }),
            share: None,
        };
        let v = serde_json::to_value(&folder).expect("serialisasi SharedFolder");
        assert_eq!(v["_count"]["files"], 3);
        assert!(v.get("count").is_none(), "hitung folder harus _count: {v}");
    }

    #[test]
    fn tebak_mime_umum() {
        assert_eq!(guess_mime(Path::new("a.TXT")), "text/plain");
        assert_eq!(guess_mime(Path::new("a.md")), "text/markdown");
        assert_eq!(
            guess_mime(Path::new("tanpa-ext")),
            "application/octet-stream"
        );
    }
}
