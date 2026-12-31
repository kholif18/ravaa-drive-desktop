---
name: sync-engine
description: Cara kerja sync engine ravaa-drive-desktop — scan lokal/remote, diff tiga arah, antrean persisten, watcher, offline, dan kebijakan konflik keep-both. Use saat mengubah logika sync, "kenapa file tidak tersinkron", "konflik", "offline queue", "watcher ketinggalan". Triggers pada "sync engine", "diff", "antrean", "offline", "konflik", "watcher", "state db".
---

# Sync Engine (scan → diff → antrean → eksekusi)

Spesifikasi penuh: `docs/DESKTOP-MVP.md` §3–§4. Skill ini adalah ringkasan
operasionalnya.

## Siklus

1. **Scan lokal**: walk folder sync. Untuk tiap file, bandingkan
   `size+mtime` dengan state DB; hanya yang berubah yang di-hash (SHA-256).
2. **Scan remote**: rekursi `GET /api/files?folderId=…` mengikuti cursor
   (maks 100/halaman). Pakai `contentHash`+`fileSize`+`updatedAt` dari respons.
3. **Diff tiga arah** (lokal vs *base* di state DB vs remote):
   - baru lokal → `upload`; baru remote → `download`
   - berubah satu sisi → salin ke sisi lain
   - berubah dua sisi → **konflik keep-both** (lihat bawah)
   - hilang satu sisi + tak berubah di sisi lain → hapus sisi seberang
     (di server = trash soft-delete)
   - hilang satu sisi + berubah di sisi lain → **konflik**, jangan hapus
4. **Enqueue** semua operasi ke tabel `queue` (persisten). Folder didahulukan.
5. **Eksekusi berurutan**: download → tulis `.part` → verifikasi size/hash →
   rename; upload → multipart → tunggu respons server. Gagal → `attempts++`,
   `next_retry_at` dengan backoff; jangan update state.
6. **Watchdog berkala** (mis. 60 dtk) menjalankan scan penuh sebagai jaring
   pengaman bila watcher melewatkan event (rename massal, `git checkout`).

## Watcher (`notify`)

- Event hanya memicu **debounce + scan**, tidak langsung jaringan.
- Abaikan direktori sampah OS (`.git`, `node_modules` bila di dalam folder
  sync, file `.part` milik engine sendiri, `~$*` milik Office).
- File yang sedang ditulis aplikasi lain: tunggu stabil (size tak berubah
  dalam jendela tenang) sebelum di-hash/di-upload.

## Offline

- Semua kegagalan jaringan = antrean tetap tinggal, status UI "Offline —
  akan disinkronkan". Retry otomatis dengan backoff eksponensial (cap wajar).
- Jangan pernah menghapus entri antrean karena "terlalu lama gagal":
  tampilkan di UI sebagai butuh perhatian.

## Konflik (keep both)

- Ubah dua sisi: sisi yang menang di path aslinya adalah yang **terakhir
  tersinkron aman**; salinan pihak lain ditulis sebagai
  `nama (konflik YYYY-MM-DD HH-mm).ext` dan dicatat (`entries.state='conflict'`).
- Hapus vs sunting: suntingan dipertahankan; penghapusan ditunda & dilaporkan.
- UI: daftar konflik dengan tombol pilih versi; resolusi manual menulis
  state secara eksplisit. Tidak ada resolusi senyap.

## Transaksi & keamanan data

- Update `entries` + hapus baris `queue` **dalam satu transaksi SQLite**.
- Unduhan tidak pernah menimpa file utuh langsung — `.part` + rename.
- Verifikasi `contentHash` server bila tersedia setelah download; mismatch →
  ulangi dari antrean, jangan tandai sinkron.
