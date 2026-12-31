# Ravaa Drive Desktop — Spesifikasi MVP (Windows, sync dua arah + offline)

Dokumen desain untuk aplikasi desktop pertama Ravaa Drive. Fokus: **Windows**
(titik nyeri yang sedang dialami: WebDAV `net use` memberi ikon tanda tanya
dan tidak connect setelah restart). Linux/macOS menyusul dengan pola sama.

Aplikasi desktop **bukan** mount jaringan dan bukan sekadar bungkus web.
Ia adalah *sync client*: folder lokal biasa (`Documents\Ravaa Drive`) yang
selalu bisa dibuka offline, disinkronkan dua arah saat online.

## 1. Keputusan terpenting: folder lokal, bukan drive virtual

| | Folder lokal + sync engine (dipilih) | Drive virtual (ProjFS/Dokan/FUSE) |
|---|---|---|
| Offline | File benar-benar ada di disk, selalu bisa dibuka | Perlu placeholder + hydration; banyak aplikasi bingung |
| Explorer sidebar | Folder biasa, bisa di-pin ke Quick Access | Drive letter; Windows sering menampilkan tanda tanya/X merah |
| Kompleksitas | Rendah — tidak butuh driver/signing kernel | Tinggi — driver, signing, kebijakan OS |
| Contoh | Nextcloud Desktop, Dropbox lama | Google Drive for Desktop, OneDrive Files On-Demand |

Sync engine folder lokal adalah alasan Nextcloud Desktop & Dropbox bisa
diandalkan offline. Drive virtual adalah sumber kegagalan persis seperti
yang sedang dialami lewat WebDAV Windows sekarang.

## 2. Arsitektur

```
┌─────────────────────────────┐        HTTPS         ┌──────────────────┐
│  Ravaa Desktop (Tauri 2)    │ ───────────────────▶ │  Ravaa Server    │
│                             │  Bearer ravaa_…      │  /api/files*     │
│  ┌───────────────────────┐  │  (bukan WebDAV)      │  /api/folders    │
│  │ Sync engine (Rust)    │  │                      │  /webdav (tetap) │
│  │  - watcher (notify)   │  └──────────────────────┘
│  │  - antrean operasi    │
│  │  - state DB (SQLite)  │        ┌──────────────────┐
│  └───────────────────────┘        │ OS keyring       │
│  UI Tauri: status, konflik,       │ token ravaa_…    │
│  pause/resume, pilih folder       └──────────────────┘
└─────────────────────────────┘
        │
        ▼ file nyata di disk
  %USERPROFILE%\Ravaa Drive\   ← bisa dibuka offline, di-pin ke Quick Access
```

- **UI**: Tauri 2 + React (pakai ulang frontend yang ada sebisa mungkin),
  jendela kecil: status koneksi, progres sinkron, daftar konflik, tombol
  Pause/Resume, pilih folder lokal.
- **Sync engine**: modul Rust di dalam aplikasi Tauri (bukan proses terpisah
  pada MVP). Bertugas: scan, watcher, antrean, retry, state DB lokal.
- **Transport**: API Ravaa yang sudah ada — bukan WebDAV.
  `GET /api/files?folderId=…` (list), `POST /api/files/upload` (multipart),
  `GET /api/files/{id}/raw` (download, mendukung Range),
  `POST /api/folders`, `PATCH /api/files/{id}` (rename/trash),
  `POST /api/files/bulk-move`, `POST /api/files/bulk-delete`, `POST /api/files/copy`.
  Auth: `Authorization: Bearer ravaa_…` — pola yang sudah dipakai SDK
  `RavaDriveClient` di `frontend/src/lib/api.ts` dan didukung
  `auth::resolve_token` di server.
- **State lokal**: satu file SQLite di `%APPDATA%\RavaaDrive\state.db`
  berisi peta `path lokal ↔ id server ↔ hash/mtime/size terakhir sinkron`.
  Inilah yang membuat diff tiga arah (base/remote/lokal) mungkin — inti
  dari sync dua arah yang aman.
- **Token**: dibuat per perangkat dari panel admin (`Desktop PC ini` dst.),
  disimpan di **Windows Credential Manager** (DPAPI), tidak pernah plaintext.
  Dicabut dari server = akses desktop mesin itu langsung mati.

## 3. Cara kerja sinkronisasi (MVP)

Setiap siklus (saat file berubah dan berkala, misalnya tiap 60 detik):

1. **Scan lokal**: enumerasi folder sync, hitung hash (SHA-256) bila mtime/size berubah.
2. **Scan remote**: rekursi `/api/files` dari root (atau folder terpilih) —
   MVP memakai listing lengkap; optimasi delta menyusul bila folder besar.
3. **Diff tiga arah** terhadap state DB terakhir:
   - baru di lokal → upload; baru di remote → download.
   - berubah hanya di satu sisi → salin sisi itu ke sisi lain.
   - berubah di dua sisi → **konflik** (lihat §4).
   - terhapus di satu sisi & tidak berubah di sisi lain → hapus di sisi seberang (soft-delete/trash di server).
   - terhapus di satu sisi & berubah di sisi lain → konflik (dijaga, tidak hilang diam-diam).
4. **Eksekusi lewat antrean persisten**: urutan folder dulu, rename sebelum
   isi, operasi atomik per file (tulis ke `.part` lalu rename). Gagal di
   tengah → antrean tetap di DB, retry dengan backoff; aplikasi ditutup
   paksa pun tidak ada yang hilang.
5. **Update state DB hanya setelah server mengonfirmasi** — tidak ada
   asumsi "sudah tersinkron".

**Offline**: semua operasi lokal selalu berhasil di disk lokal. Antrean
menampung upload/delete/rename sampai koneksi pulih, lalu dikirim.
Saat offline aplikasi menampilkan status "Offline — akan disinkronkan",
bukan error.

## 4. Kebijakan konflik (jangan pernah menimpa diam-diam)

- Kedua versi dipertahankan: file lokal menjadi sumber kebenaran sementara,
  salinan remote disimpan sebagai `nama (konflik 2026-12-31 10-00).ext`
  (atau sebaliknya, dengan dialog di UI untuk memilih).
- MVP: **keep both** otomatis + daftar konflik di UI. "Last write wins"
  tanpa jejak dilarang — itu penyebab data hilang yang paling umum.
- Hapus vs sunting → suntingan menang, penghapusan ditunda dan dilaporkan,
  bukan file terhapus diam-diam.

## 5. Yang SENGAJA di luar MVP

- Drive virtual / Files On-Demand (placeholder tanpa unduh penuh).
- Selective sync per folder (sinkronkan hanya sebagian) — fase 2.
- Sharing/permissions, notes, calendar, foto — hanya `drive` scope.
- Linux/macOS — menyusul polanya sama; engine sync-nya dipakai ulang.
- Auto-update & installer bertanda tangan — MVP cukup installer sederhana;
  signing menyusul sebelum distribusi publik.

## 6. Kebutuhan server (hampir nol)

Server saat ini **sudah cukup**: listing, upload multipart, raw+Range
download, folders, trash, copy/move, dan token API per perangkat semuanya
sudah ada dan terdaftar di `docs.rs`. Dua hal kecil yang mungkin perlu
ditambahkan belakangan (bukan blocker MVP):

1. Filter/parameter listing menurut `updatedAt` agar remote scan tidak
   perlu memuat semua file setiap siklus pada folder sangat besar.
2. Endpoint `HEAD`/metadata ringan per file bila listing lengkap terasa berat.

WebDAV **tetap dipertahankan** untuk file manager biasa (Dolphin/Finder/
Explorer) — aplikasi desktop adalah jalur terpisah untuk sync penuh.

## 7. Tahapan implementasi yang disarankan

| Fase | Isi | Bukti selesai |
|---|---|---|
| 0 | Skeleton Tauri 2 (Windows) + login Bearer + simpan token DPAPI + pilih folder lokal | Login jalan, folder terpilih |
| 1 | Scan dua sisi + diff + download/upload pertama, **tanpa watcher** (tombol *Sync now*) | Folder lokal penuh terisi dari server; file baru ter-upload |
| 2 | Watcher (`notify`), antrean persisten, offline queue, retry/backoff | Ubah file saat offline → tersinkron otomatis setelah online |
| 3 | Konflik keep-both + UI daftar konflik, tray icon, autostart (login) | Konflik tidak menimpa; app jalan sendiri tiap Windows menyala |
| 4 | Rename/move/delete dua arah teruji, selective sync, Linux/macOS | Paritas perilaku lintas OS |

## 8. Risiko & catatan jujur

- **Ukuran folder besar**: listing penuh tiap siklus tidak skalabel —
  maka fase 1 sengaja mulai dari sana agar cepat terbukti, lalu dioptimasi.
- **Hash SHA-256 tiap file berubah** memang ada biaya CPU; dimitigasi
  dengan memeriksa mtime/size dulu dan hanya hash yang berubah.
- **Windows Defender / antivirus** kadang memblokir watcher + rename cepat;
  antrean persisten + retry adalah pertahanan utamanya.
- **Token bocor = akses drive penuh**: scope dibatasi `drive`, bisa dicabut
  per perangkat, dan disimpan di Credential Manager — bukan file biasa.
- Ini pekerjaan sebesar aplikasi sungguhan (fase 0–3 adalah MVP yang bisa
  dipakai harian), bukan sekadar "bungkus WebDAV jadi exe".
