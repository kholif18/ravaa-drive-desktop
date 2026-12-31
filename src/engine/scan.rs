//! Scan dua sisi (Milestone 1): lokal dan remote, keduanya dibaca murni.
//!
//! - Lokal: walk folder sinkron. Hash SHA-256 hanya dihitung untuk file
//!   yang size/mtime-nya berubah dari state DB (*base*); sisanya memakai
//!   hash base. Sampah yang diabaikan sejak M1: direktori `.git`, file
//!   `.part` milik engine sendiri, lock file Office `~$*`, dan symlink
//!   (tidak diikuti — bisa menunjuk keluar folder sinkron).
//! - Remote: listing rekursif lewat [`crate::client::ServerClient`]
//!   (cursor + sapuan folder anti-terpotong ada di client), lalu pohon
//!   datar itu diubah jadi peta `path → snapshot` untuk diff tiga arah.

use crate::client::{ClientError, RemoteFolder, RemoteTree, ServerClient};
use crate::state::{Entry, EntryKind};
use sha2::Digest;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};
use tokio::io::AsyncReadExt;

/// Ukuran buffer baca streaming hash (file besar tidak dimuat ke RAM).
const HASH_BUFFER_BYTES: usize = 64 * 1024;

/// Error scan.
#[derive(Debug, thiserror::Error)]
pub enum ScanError {
    /// Folder sinkron tidak ada / bukan direktori / gagal dibaca.
    #[error("local scan: {0}")]
    Io(String),
    /// Dua entri remote memetakan ke path lokal yang sama — server tidak
    /// seharusnya begini (nama unik per folder); berhenti daripada
    /// menebak mana yang benar.
    #[error("duplicate remote path: {0}")]
    DuplicateRemotePath(String),
    /// Entri remote menunjuk folder induk yang tidak ada di pohon.
    #[error("remote parent not found for: {0}")]
    OrphanRemote(String),
}

/// Snapshot satu entri lokal hasil scan.
#[derive(Debug, Clone, PartialEq)]
pub struct LocalEntry {
    /// Path relatif terhadap folder sinkron, pemisah `/`.
    pub path: String,
    /// Path absolut di disk (untuk dibaca engine, tidak masuk state DB).
    pub abs_path: PathBuf,
    /// File atau folder.
    pub kind: EntryKind,
    /// Ukuran byte (file saja; folder `None`).
    pub size: Option<i64>,
    /// mtime epoch milidetik.
    pub mtime_local: Option<i64>,
    /// SHA-256 hex (file saja). Selalu terisi untuk file: dari hitungan
    /// baru, atau dipakai ulang dari base bila size+mtime tak berubah.
    pub content_hash: Option<String>,
    /// Berada di bawah folder berpenanda `.ravaapause` (jeda per folder, M4).
    pub paused: bool,
}

/// Snapshot satu entri remote (setelah pohon datar dipetakan ke path).
#[derive(Debug, Clone, PartialEq)]
pub struct RemoteSnapshot {
    /// Path relatif terhadap root server, pemisah `/`.
    pub path: String,
    /// ID di server.
    pub server_id: String,
    /// File atau folder.
    pub kind: EntryKind,
    /// Hash server; `None` = server tidak tahu (`null` di API) —
    /// perlakukan sebagai "tidak diketahui", bukan "berbeda".
    pub content_hash: Option<String>,
    /// Ukuran byte (file saja).
    pub size: Option<i64>,
    /// `updatedAt` server (ISO apa adanya).
    pub updated_at_remote: Option<String>,
}

/// Scan remote: seluruh pohon dari root server (atau dari `root` bila diisi).
///
/// Hasil mentahnya (daftar datar) diubah engine menjadi peta path lewat
/// [`remote_tree_to_paths`].
pub async fn scan_remote(
    client: &ServerClient,
    root: Option<&str>,
) -> Result<RemoteTree, ClientError> {
    client.list_tree(root).await
}

/// SHA-256 satu file lokal sebagai hex (huruf kecil), dibaca streaming.
///
/// Hasilnya dibandingkan dengan `contentHash` server. `contentHash`
/// server boleh `None` ("tidak diketahui") — pemanggil tidak boleh
/// menyimpulkan hash lokal "berbeda" hanya dari ketiadaan itu.
pub async fn hash_file_sha256(path: &Path) -> Result<String, std::io::Error> {
    let mut file = tokio::fs::File::open(path).await?;
    let mut hasher = sha2::Sha256::new();
    let mut buffer = vec![0_u8; HASH_BUFFER_BYTES];
    loop {
        let read = file.read(&mut buffer).await?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(hex::encode(hasher.finalize()))
}

/// Epoch milidetik dari `SystemTime`; waktu sebelum 1970 → 0 (defensif,
/// mtime file di folder sinkron praktis selalu sesudah itu).
pub fn epoch_millis(time: SystemTime) -> i64 {
    time.duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// Path relatif posix dari `path` terhadap `root` (komponen digabung `/`
/// di semua OS agar state DB deterministik lintas platform).
fn rel_posix(root: &Path, path: &Path) -> String {
    match path.strip_prefix(root) {
        Ok(rel) => rel
            .components()
            .map(|c| c.as_os_str().to_string_lossy().into_owned())
            .collect::<Vec<_>>()
            .join("/"),
        Err(_) => path.to_string_lossy().replace('\\', "/"),
    }
}

/// Induk satu path relatif; `None` bila path di root.
pub fn parent_rel(path: &str) -> Option<String> {
    path.rsplit_once('/')
        .map(|(parent, _)| parent.to_string())
        .filter(|p| !p.is_empty())
}

/// Nama leaf (komponen terakhir) satu path relatif.
pub fn leaf_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

/// Pecah nama leaf jadi (stem, ekstensi) di titik terakhir; ekstensi
/// `None` bila tidak ada titik atau titik berada di awal/akhir nama.
pub fn split_stem_ext(leaf: &str) -> (&str, Option<&str>) {
    match leaf.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() && !ext.is_empty() => (stem, Some(ext)),
        _ => (leaf, None),
    }
}

/// Aturan abaikan (M1, dilengkapi M3) — daftar sengaja kecil dan eksplisit;
/// pola per-folder (`.ravaaignore`) adalah Milestone 4. Yang diabaikan di
/// sini adalah sampah yang *pasti* bukan konten pengguna:
/// - komponen direktori `.git` (isi repo di dalam folder sinkron),
/// - file `*.part` (unduhan engine sendiri yang belum selesai),
/// - lock file aplikasi: Office `~$…`, LibreOffice `.~lock.…#`,
/// - sampah OS: `.DS_Store`, `desktop.ini`, `Thumbs.db`.
fn is_ignored(rel_path: &str) -> bool {
    let parts: Vec<&str> = rel_path.split('/').collect();
    if parts.contains(&".git") {
        return true;
    }
    let Some(leaf) = parts.last() else {
        return false;
    };
    leaf.ends_with(".part")
        || leaf.starts_with("~$")
        || leaf.starts_with(".~lock.")
        || matches!(
            *leaf,
            ".DS_Store" | "desktop.ini" | "Thumbs.db" | ".ravaaignore" | ".ravaapause"
        )
}

/// Nama file pola abaikan per folder (Milestone 4).
pub const IGNORE_FILE_NAME: &str = ".ravaaignore";
/// Nama file penanda jeda sinkron per folder (Milestone 4).
pub const PAUSE_FILE_NAME: &str = ".ravaapause";

/// Satu pola dari `.ravaaignore` — gitignore-lite yang disengaja kecil:
///
/// - baris kosong dan `#` adalah komentar; negasi `!` **tidak** didukung;
/// - pola tanpa `/` mencocokkan nama berkas/folder di kedalaman mana pun
///   di bawah folder pemilik `.ravaaignore`;
/// - pola dengan `/` (atau awalan `/`) dijangkarkan ke folder pemiliknya;
/// - `*` dan `?` adalah wildcard dalam satu segmen, `**` melintasi segmen;
/// - pola berakhiran `/` hanya untuk folder — dan folder yang cocok
///   mengabaikan seluruh isinya.
///
/// File `.ravaaignore` itu sendiri tidak pernah disinkronkan.
#[derive(Debug, Clone, PartialEq)]
pub struct IgnorePattern {
    /// Folder pemilik relatif terhadap root sinkron (`""` = root).
    pub base_dir: String,
    /// Pola setelah normalisasi (tanpa `/` penutup/awalan).
    pub pattern: String,
    /// Hanya cocok untuk folder.
    pub dir_only: bool,
    /// Jangkar ke `base_dir` (pola mengandung `/` atau berawalan `/`).
    pub anchored: bool,
}

impl IgnorePattern {
    /// Apakah pola ini mengabaikan `rel` (atau leluhur foldernya)?
    pub fn matches(&self, rel: &str, is_dir: bool) -> bool {
        let rel_to_base = if self.base_dir.is_empty() {
            rel
        } else if let Some(rest) = rel.strip_prefix(&format!("{}/", self.base_dir)) {
            rest
        } else {
            return false;
        };
        if rel_to_base.is_empty() {
            return false;
        }
        let segs: Vec<&str> = rel_to_base.split('/').collect();
        // Uji path itu sendiri dan setiap leluhurnya: pola yang cocok
        // dengan sebuah folder mengabaikan seluruh subtree-nya.
        for end in 1..=segs.len() {
            let cand = &segs[..end];
            let cand_is_dir = end < segs.len() || is_dir;
            if self.dir_only && !cand_is_dir {
                continue;
            }
            if self.anchored {
                let pat_segs: Vec<&str> = self.pattern.split('/').collect();
                if path_match(&pat_segs, cand) {
                    return true;
                }
            } else if let Some(last) = cand.last() {
                if segment_match(&self.pattern, last) {
                    return true;
                }
            }
        }
        false
    }
}

/// Parse isi satu `.ravaaignore` menjadi pola (base = folder pemiliknya).
pub fn parse_ignore_content(base_dir: &str, content: &str) -> Vec<IgnorePattern> {
    let mut out = Vec::new();
    for line in content.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let dir_only = line.ends_with('/');
        let stripped = line.trim_end_matches('/');
        let mut anchored = false;
        let pat = if let Some(rest) = stripped.strip_prefix('/') {
            anchored = true;
            rest
        } else {
            stripped
        };
        if pat.is_empty() {
            continue;
        }
        if pat.contains('/') {
            anchored = true;
        }
        out.push(IgnorePattern {
            base_dir: base_dir.to_string(),
            pattern: pat.to_string(),
            dir_only,
            anchored,
        });
    }
    out
}

/// Wildcard satu segmen (`*`, `?`) — pencocokan greedy klasik.
fn segment_match(pattern: &str, text: &str) -> bool {
    let p: Vec<char> = pattern.chars().collect();
    let t: Vec<char> = text.chars().collect();
    let (mut pi, mut ti) = (0_usize, 0_usize);
    let (mut star_at, mut star_text) = (usize::MAX, 0_usize);
    while ti < t.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == t[ti]) {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star_at = pi;
            star_text = ti;
            pi += 1;
        } else if star_at != usize::MAX {
            pi = star_at + 1;
            star_text += 1;
            ti = star_text;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}

/// Pencocokan path per-segmen dengan dukungan segmen `**`
/// (melintasi nol atau lebih segmen).
fn path_match(pat_segs: &[&str], path_segs: &[&str]) -> bool {
    if pat_segs.is_empty() {
        return path_segs.is_empty();
    }
    if pat_segs[0] == "**" {
        return (0..=path_segs.len()).any(|skip| path_match(&pat_segs[1..], &path_segs[skip..]));
    }
    if path_segs.is_empty() {
        return false;
    }
    segment_match(pat_segs[0], path_segs[0]) && path_match(&pat_segs[1..], &path_segs[1..])
}

/// Apakah `rel` berada di bawah (atau sama dengan) salah satu prefiks?
/// Prefiks kosong (`""`, penanda di root) menjeda semuanya.
pub fn is_paused_path(rel: &str, paused_prefixes: &[String]) -> bool {
    paused_prefixes
        .iter()
        .any(|prefix| prefix.is_empty() || rel == prefix || rel.starts_with(&format!("{prefix}/")))
}

/// Daftar folder relatif yang sedang dijeda (mengandung `.ravaapause`).
/// Root ditandai `""`. Jalan sendiri (walk direktori saja) supaya bisa
/// dipakai bersama path yang sudah terhapus lokal sekalipun.
pub fn find_paused_dirs(root: &Path) -> Result<Vec<String>, ScanError> {
    if !root.is_dir() {
        return Ok(Vec::new());
    }
    let mut out = Vec::new();
    let walker = walkdir::WalkDir::new(root).follow_links(false);
    for item in walker {
        let entry = item.map_err(|e| ScanError::Io(e.to_string()))?;
        if !entry.file_type().is_dir() {
            continue;
        }
        let rel = rel_posix(root, entry.path());
        if rel.split('/').any(|part| part == ".git") {
            continue;
        }
        if entry.path().join(PAUSE_FILE_NAME).is_file() {
            out.push(rel);
        }
    }
    out.sort();
    Ok(out)
}

/// Entri mentah pass-1 scan (sebelum filter pola & hashing).
struct RawEntry {
    rel: String,
    abs_path: PathBuf,
    kind: EntryKind,
    size: Option<i64>,
    mtime_local: Option<i64>,
}

/// Scan lokal folder sinkron terhadap `base` (state tersinkron terakhir).
///
/// Dua pass: (1) kumpulkan entri mentah + direktori (untuk membaca
/// `.ravaaignore` per folder dan `.ravaapause`); (2) buang yang cocok
/// pola, tandai yang dijeda, lalu hash file yang berubah.
///
/// Hash dipakai ulang dari base hanya bila path sama, size sama, dan
/// mtime sama — persis gerbang hemat CPU di spec §8. Selain itu file
/// di-hash streaming sekarang juga, supaya diff punya hash untuk
/// dibandingkan. File `.ravaaignore`/`.ravaapause` sendiri tidak pernah
/// menjadi entri sinkron.
pub async fn scan_local(
    root: &Path,
    base: &BTreeMap<String, Entry>,
) -> Result<BTreeMap<String, LocalEntry>, ScanError> {
    if !root.is_dir() {
        return Err(ScanError::Io(format!(
            "sync folder missing or not a directory: {}",
            root.display()
        )));
    }

    // Pass 1: entri mentah + daftar direktori.
    let mut raw: Vec<RawEntry> = Vec::new();
    let mut dirs: Vec<String> = vec![String::new()];
    let walker = walkdir::WalkDir::new(root).follow_links(false);
    for item in walker {
        let entry = item.map_err(|e| ScanError::Io(e.to_string()))?;
        let path = entry.path();
        if path == root {
            continue;
        }
        let rel = rel_posix(root, path);
        if rel.is_empty() || is_ignored(&rel) {
            continue;
        }
        let file_type = entry.file_type();
        if file_type.is_symlink() {
            // Tidak diikuti: symlink bisa menunjuk keluar folder sinkron.
            continue;
        }
        let metadata = entry.metadata().map_err(|e| ScanError::Io(e.to_string()))?;
        if file_type.is_dir() {
            dirs.push(rel.clone());
            raw.push(RawEntry {
                rel,
                abs_path: path.to_path_buf(),
                kind: EntryKind::Folder,
                size: None,
                mtime_local: metadata.modified().ok().map(epoch_millis),
            });
        } else if file_type.is_file() {
            raw.push(RawEntry {
                rel,
                abs_path: path.to_path_buf(),
                kind: EntryKind::File,
                size: i64::try_from(metadata.len()).ok(),
                mtime_local: metadata.modified().ok().map(epoch_millis),
            });
        }
        // Tipe lain (fifo/socket/dll.) diabaikan diam-diam.
    }

    // Pola abaikan dari setiap `.ravaaignore` yang ada di pohon.
    let mut patterns: Vec<IgnorePattern> = Vec::new();
    for dir in &dirs {
        let file = if dir.is_empty() {
            root.join(IGNORE_FILE_NAME)
        } else {
            dir.split('/')
                .fold(root.to_path_buf(), |acc, part| acc.join(part))
                .join(IGNORE_FILE_NAME)
        };
        if file.is_file() {
            let content = std::fs::read_to_string(&file)
                .map_err(|e| ScanError::Io(format!("baca {}: {e}", file.display())))?;
            patterns.extend(parse_ignore_content(dir, &content));
        }
    }

    // Folder yang dijeda (marker di folder itu sendiri).
    let paused_dirs: Vec<String> = dirs
        .iter()
        .filter(|dir| {
            let marker = if dir.is_empty() {
                root.join(PAUSE_FILE_NAME)
            } else {
                dir.split('/')
                    .fold(root.to_path_buf(), |acc, part| acc.join(part))
                    .join(PAUSE_FILE_NAME)
            };
            marker.is_file()
        })
        .cloned()
        .collect();

    // Pass 2: filter pola + hash yang berubah.
    let mut out: BTreeMap<String, LocalEntry> = BTreeMap::new();
    for entry in raw {
        let is_dir = entry.kind == EntryKind::Folder;
        if patterns.iter().any(|p| p.matches(&entry.rel, is_dir)) {
            continue;
        }
        let paused = is_paused_path(&entry.rel, &paused_dirs);
        let content_hash = if entry.kind == EntryKind::File {
            let reusable = base.get(&entry.rel).and_then(|b| {
                if b.kind == EntryKind::File
                    && b.size == entry.size
                    && b.mtime_local == entry.mtime_local
                    && b.content_hash.is_some()
                {
                    b.content_hash.clone()
                } else {
                    None
                }
            });
            Some(match reusable {
                Some(hash) => hash,
                None => hash_file_sha256(&entry.abs_path).await.map_err(|e| {
                    ScanError::Io(format!("hash {}: {e}", entry.abs_path.display()))
                })?,
            })
        } else {
            None
        };
        out.insert(
            entry.rel.clone(),
            LocalEntry {
                path: entry.rel,
                abs_path: entry.abs_path,
                kind: entry.kind,
                size: entry.size,
                mtime_local: entry.mtime_local,
                content_hash,
                paused,
            },
        );
    }
    Ok(out)
}

/// Ubah pohon remote datar menjadi peta `path → RemoteSnapshot`.
///
/// Folder diselesaikan rekursif lewat `parentId` (dengan deteksi siklus);
/// file ditempatkan di path induknya. Path ganda atau induk hilang adalah
/// error keras — dalam kedua kasus itu, menebak akan salah lebih diam-diam
/// daripada gagal di sini.
pub fn remote_tree_to_paths(
    tree: &RemoteTree,
) -> Result<BTreeMap<String, RemoteSnapshot>, ScanError> {
    let folder_by_id: HashMap<&str, &RemoteFolder> =
        tree.folders.iter().map(|f| (f.id.as_str(), f)).collect();

    let mut memo: HashMap<String, String> = HashMap::new();
    let mut visiting: HashSet<String> = HashSet::new();

    fn folder_path(
        id: &str,
        by_id: &HashMap<&str, &RemoteFolder>,
        memo: &mut HashMap<String, String>,
        visiting: &mut HashSet<String>,
    ) -> Result<String, ScanError> {
        if let Some(path) = memo.get(id) {
            return Ok(path.clone());
        }
        if !visiting.insert(id.to_string()) {
            return Err(ScanError::OrphanRemote(format!(
                "siklus folder remote pada id {id}"
            )));
        }
        let folder = by_id
            .get(id)
            .ok_or_else(|| ScanError::OrphanRemote(format!("folder id {id}")))?;
        let result = match &folder.parent_id {
            None => Ok(folder.name.clone()),
            Some(parent_id) => {
                let parent = folder_path(parent_id, by_id, memo, visiting)?;
                Ok(format!("{parent}/{}", folder.name))
            }
        };
        visiting.remove(id);
        let path = result?;
        memo.insert(id.to_string(), path.clone());
        Ok(path)
    }

    let mut out: BTreeMap<String, RemoteSnapshot> = BTreeMap::new();
    let mut insert = |snapshot: RemoteSnapshot| -> Result<(), ScanError> {
        if out.contains_key(&snapshot.path) {
            return Err(ScanError::DuplicateRemotePath(snapshot.path.clone()));
        }
        out.insert(snapshot.path.clone(), snapshot);
        Ok(())
    };

    for folder in &tree.folders {
        let path = folder_path(&folder.id, &folder_by_id, &mut memo, &mut visiting)?;
        insert(RemoteSnapshot {
            path,
            server_id: folder.id.clone(),
            kind: EntryKind::Folder,
            content_hash: None,
            size: None,
            updated_at_remote: folder.updated_at.clone(),
        })?;
    }
    for file in &tree.files {
        let path = match &file.folder_id {
            None => file.name.clone(),
            Some(parent_id) => {
                let parent = folder_path(parent_id, &folder_by_id, &mut memo, &mut visiting)
                    .map_err(|_| {
                        ScanError::OrphanRemote(format!(
                            "file {} (folderId {parent_id})",
                            file.name
                        ))
                    })?;
                format!("{parent}/{}", file.name)
            }
        };
        insert(RemoteSnapshot {
            path,
            server_id: file.id.clone(),
            kind: EntryKind::File,
            content_hash: file.content_hash.clone(),
            size: Some(file.file_size),
            updated_at_remote: file.updated_at.clone(),
        })?;
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::{RemoteFile, RemoteFolder};
    use tokio::io::AsyncWriteExt;

    #[tokio::test]
    async fn hash_dikenal_untuk_abcd() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("abc.txt");
        let mut f = tokio::fs::File::create(&path).await.expect("buat file");
        f.write_all(b"abc").await.expect("tulis");
        drop(f);
        // Vektor uji SHA-256 standar untuk "abc".
        assert_eq!(
            hash_file_sha256(&path).await.expect("hash"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[tokio::test]
    async fn hash_file_kosong() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("kosong");
        tokio::fs::write(&path, b"").await.expect("tulis kosong");
        assert_eq!(
            hash_file_sha256(&path).await.expect("hash"),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
    }

    #[tokio::test]
    async fn hash_file_tidak_ada_adalah_error_io() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("tidak-ada.txt");
        assert!(hash_file_sha256(&path).await.is_err());
    }

    #[tokio::test]
    async fn scan_lokal_struktur_dan_abaikan_sampah() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path();
        std::fs::create_dir_all(root.join("Dokumen/sub")).expect("mkdir");
        std::fs::create_dir_all(root.join("FolderKosong")).expect("mkdir kosong");
        std::fs::create_dir_all(root.join(".git/objects")).expect("mkdir git");
        std::fs::write(root.join("Dokumen/halo.txt"), b"abc").expect("tulis halo");
        std::fs::write(root.join("Dokumen/sub/catatan.md"), b"# catatan").expect("tulis catatan");
        std::fs::write(root.join("Dokumen/halo.txt.part"), b"sebagian").expect("tulis part");
        std::fs::write(root.join("~$halo.docx"), b"lock").expect("tulis lock office");
        std::fs::write(root.join(".~lock.halo.docx#"), b"lock").expect("tulis lock libreoffice");
        std::fs::write(root.join(".DS_Store"), b"sampah os").expect("tulis ds_store");
        std::fs::write(root.join(".git/objects/abc"), b"git").expect("tulis git");

        let base = BTreeMap::new();
        let local = scan_local(root, &base).await.expect("scan");
        let paths: Vec<&str> = local.keys().map(String::as_str).collect();
        assert_eq!(
            paths,
            vec![
                "Dokumen",
                "Dokumen/halo.txt",
                "Dokumen/sub",
                "Dokumen/sub/catatan.md",
                "FolderKosong"
            ],
            ".part, ~$ dan .git harus diabaikan; folder kosong tetap ada"
        );
        let halo = &local["Dokumen/halo.txt"];
        assert_eq!(halo.kind, EntryKind::File);
        assert_eq!(halo.size, Some(3));
        assert_eq!(
            halo.content_hash.as_deref(),
            Some("ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad")
        );
        assert_eq!(local["FolderKosong"].kind, EntryKind::Folder);
    }

    #[tokio::test]
    async fn scan_lokal_hash_dipakai_ulang_dari_base() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path();
        std::fs::write(root.join("a.txt"), b"abc").expect("tulis");
        let first = scan_local(root, &BTreeMap::new()).await.expect("scan 1");
        let scanned = &first["a.txt"];

        // Base dengan hash sentinel tapi size+mtime persis: hasil scan
        // harus sentinel itu — bukti hash tidak dihitung ulang.
        let mut base_entry = Entry::new_file("a.txt");
        base_entry.size = scanned.size;
        base_entry.mtime_local = scanned.mtime_local;
        base_entry.content_hash = Some("sentinel-hash".into());
        let base: BTreeMap<String, Entry> =
            [("a.txt".to_string(), base_entry)].into_iter().collect();
        let second = scan_local(root, &base).await.expect("scan 2");
        assert_eq!(
            second["a.txt"].content_hash.as_deref(),
            Some("sentinel-hash")
        );

        // Size berubah (mtime boleh sama) → hash wajib dihitung ulang.
        let mut stale = Entry::new_file("a.txt");
        stale.size = Some(999);
        stale.mtime_local = scanned.mtime_local;
        stale.content_hash = Some("sentinel-hash".into());
        let base2: BTreeMap<String, Entry> = [("a.txt".to_string(), stale)].into_iter().collect();
        let third = scan_local(root, &base2).await.expect("scan 3");
        assert_eq!(
            third["a.txt"].content_hash.as_deref(),
            Some("ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad")
        );
    }

    #[tokio::test]
    async fn scan_lokal_root_hilang_adalah_error() {
        let dir = tempfile::tempdir().expect("tempdir");
        let missing = dir.path().join("tidak-ada");
        assert!(matches!(
            scan_local(&missing, &BTreeMap::new()).await,
            Err(ScanError::Io(_))
        ));
    }

    #[tokio::test]
    async fn scan_lokal_ravaaignore_dan_jeda_per_folder() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path();
        std::fs::create_dir_all(root.join("build")).expect("mkdir build");
        std::fs::create_dir_all(root.join("sub/inner")).expect("mkdir sub");
        std::fs::create_dir_all(root.join("Dijeda")).expect("mkdir dijeda");
        std::fs::write(root.join(".ravaaignore"), "*.log\nbuild/\n/raiz.txt\n")
            .expect("ignore root");
        std::fs::write(root.join("sub/.ravaaignore"), "inner/\n*.tmp\n").expect("ignore sub");
        std::fs::write(root.join("Dijeda/.ravaapause"), "").expect("marker jeda");
        for rel in [
            "keep.txt",
            "a.log",
            "raiz.txt",
            "build/x.txt",
            "sub/keep2.txt",
            "sub/deep.tmp",
            "sub/inner/y.txt",
            "Dijeda/p.txt",
        ] {
            let path = root.join(rel);
            std::fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
            std::fs::write(&path, b"isi").expect("tulis");
        }

        let local = scan_local(root, &BTreeMap::new()).await.expect("scan");
        let keys: Vec<&str> = local.keys().map(String::as_str).collect();
        assert_eq!(
            keys,
            vec!["Dijeda", "Dijeda/p.txt", "keep.txt", "sub", "sub/keep2.txt"],
            "pola *.log, build/, /raiz.txt (jangkar), inner/ dan *.tmp per-folder harus menyaring; file konfigurasi sendiri ikut tersaring"
        );
        assert!(
            local["Dijeda/p.txt"].paused,
            "isi folder jeda bertanda paused"
        );
        assert!(local["Dijeda"].paused);
        assert!(!local["keep.txt"].paused);

        let paused = find_paused_dirs(root).expect("cari jeda");
        assert_eq!(paused, vec!["Dijeda".to_string()]);
        assert!(is_paused_path("Dijeda/p.txt", &paused));
        assert!(is_paused_path("apa/pun.txt", &["".to_string()]));
        assert!(!is_paused_path("Dijeda2/p.txt", &paused));
    }

    #[test]
    fn pola_abaikan_parse_dan_cocok() {
        let patterns = parse_ignore_content("", "*.log\nbuild/\n/abs.txt\n# komentar\n\n");
        assert_eq!(patterns.len(), 3);
        assert!(patterns[0].matches("x/y.log", false));
        assert!(!patterns[0].matches("x/y.txt", false));
        assert!(patterns[1].matches("build", true));
        assert!(
            patterns[1].matches("build/kelas.rs", false),
            "folder cocok mengabaikan isi"
        );
        assert!(
            !patterns[1].matches("build", false),
            "berakhiran / hanya folder"
        );
        assert!(patterns[2].anchored && patterns[2].matches("abs.txt", false));
        assert!(
            !patterns[2].matches("sub/abs.txt", false),
            "jangkar / hanya di root base"
        );

        let nested = parse_ignore_content("sub", "inner/\n");
        assert!(nested[0].matches("sub/inner", true));
        assert!(
            !nested[0].matches("inner", true),
            "pola sub tidak berlaku di luar sub"
        );
        assert!(!nested[0].matches("sub2/inner", true));
    }

    fn remote_file(id: &str, name: &str, folder_id: Option<&str>, size: i64) -> RemoteFile {
        RemoteFile {
            id: id.into(),
            name: name.into(),
            folder_id: folder_id.map(str::to_string),
            owner_id: None,
            mime_type: Some("text/plain".into()),
            file_size: size,
            content_hash: Some("hashnya".into()),
            created_at: None,
            updated_at: Some("2026-12-31T10:00:00.000Z".into()),
            is_trashed: false,
        }
    }

    fn remote_folder(id: &str, name: &str, parent_id: Option<&str>) -> RemoteFolder {
        RemoteFolder {
            id: id.into(),
            name: name.into(),
            parent_id: parent_id.map(str::to_string),
            owner_id: None,
            is_trashed: false,
            created_at: None,
            updated_at: Some("2026-12-31T09:00:00.000Z".into()),
            cnt_files: None,
            cnt_children: None,
        }
    }

    #[test]
    fn pohon_remote_menjadi_peta_path() {
        let tree = RemoteTree {
            folders: vec![
                remote_folder("d2", "Sub", Some("d1")),
                remote_folder("d1", "Dokumen", None),
                remote_folder("d3", "Kosong", None),
            ],
            files: vec![
                remote_file("f2", "catatan.md", Some("d2"), 9),
                remote_file("f1", "halo.txt", Some("d1"), 3),
                remote_file("f3", "akar.txt", None, 5),
            ],
        };
        let paths = remote_tree_to_paths(&tree).expect("petakan");
        let keys: Vec<&str> = paths.keys().map(String::as_str).collect();
        assert_eq!(
            keys,
            vec![
                "Dokumen",
                "Dokumen/Sub",
                "Dokumen/Sub/catatan.md",
                "Dokumen/halo.txt",
                "Kosong",
                "akar.txt"
            ]
        );
        assert_eq!(paths["Dokumen/Sub/catatan.md"].server_id, "f2");
        assert_eq!(paths["Dokumen/Sub/catatan.md"].size, Some(9));
        assert_eq!(paths["Kosong"].kind, EntryKind::Folder);
    }

    #[test]
    fn pohon_remote_induk_hilang_dan_path_ganda_ditolak() {
        let orphan = RemoteTree {
            folders: vec![],
            files: vec![remote_file("f1", "x.txt", Some("tidak-ada"), 1)],
        };
        assert!(matches!(
            remote_tree_to_paths(&orphan),
            Err(ScanError::OrphanRemote(_))
        ));

        let duplicate = RemoteTree {
            folders: vec![],
            files: vec![
                remote_file("f1", "sama.txt", None, 1),
                remote_file("f2", "sama.txt", None, 2),
            ],
        };
        assert!(matches!(
            remote_tree_to_paths(&duplicate),
            Err(ScanError::DuplicateRemotePath(_))
        ));
    }

    #[test]
    fn parent_dan_leaf_path() {
        assert_eq!(parent_rel("a/b/c.txt").as_deref(), Some("a/b"));
        assert_eq!(parent_rel("a.txt"), None);
        assert_eq!(leaf_name("a/b/c.txt"), "c.txt");
        assert_eq!(leaf_name("a.txt"), "a.txt");
    }
}
