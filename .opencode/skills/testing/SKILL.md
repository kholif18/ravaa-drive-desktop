---
name: testing
description: Panduan menguji ravaa-drive-desktop — unit test diff/queue, skenario offline & konflik dengan server fixture lokal, dan gate verifikasi. Use saat menulis test baru, "test sync gagal", "konflik tidak terdeteksi". Triggers pada "testing", "test", "skenario offline", "konflik", "fixture".
---

# Testing — Desktop Sync

Prinsip: **tidak ada test yang menimpa server sungguhan.** Semua skenario
berjalan melawan fixture server lokal yang dibuang setelah tes.

## Pola fixture

- Jalankan server lokal terisolasi (DB SQLite temp + port acak) untuk
  integration test engine: seed user, buat token perangkat, lalu arahkan
  client desktop ke sana.
- Unit test murni untuk logika tanpa jaringan: `diff`, `queue` (SQLite
  `:memory:`), dan kebijakan konflik — ini yang paling sering menangkap bug.
- Skenario wajib (integration):
  1. Download awal (folder lokal kosong ← server berisi).
  2. Upload file baru lokal → muncul di server.
  3. **Offline**: putus jaringan, ubah/hapus lokal, sambung lagi → antrean flush.
  4. **Konflik**: ubah file yang sama di dua sisi → keep-both, tidak ada yang hilang.
  5. Hapus vs sunting → suntingan menang + laporan, bukan hapus senyap.
  6. App dimatikan di tengah antrean → restart melanjutkan dari DB persisten.

## Gate sebelum bilang selesai

```bash
export PATH=$HOME/.local/bin:$HOME/.cargo/bin:$PATH
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
cd ui && npm run build
```

## Jebakan umum

- Test yang hanya mengandalkan *timing watcher* akan flaky — paksa siklus
  scan eksplisit (`Sync now`) di test, uji watcher terpisah dengan timeout logis.
- Jangan uji dengan jam dinding: konflik memakai cap berdasarkan
  `updatedAt` server & mtime lokal yang dikendalikan fixture.
- State DB antar-test harus terisolasi (path temp), jangan berbagi
  `%APPDATA%` sungguhan.
