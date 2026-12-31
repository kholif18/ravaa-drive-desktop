---
name: ravaa-drive-desktop
description: Guide utama mengembangkan ravaa-drive-desktop (Tauri 2 + Rust sync engine dua arah + offline) — struktur modul, server kontrak API, state DB lokal, dan langkah verifikasi. Use saat menulis/mengubah kode desktop, "tambah fitur sync", "engine", "watcher", "konflik", "token perangkat". Triggers pada "desktop", "sync", "offline", "tauri", "engine".
---

# Ravaa-Drive-Desktop — Guide Utama

Baca `docs/DESKTOP-MVP.md` (spesifikasi) dan `.opencode/agent/AGENT.md`
(konvensi + batas keras) sebelum mengubah kode.

## Peta cepat

```
src-tauri/src/
├── lib.rs            # entry Tauri: setup tray, perintah, autostart engine
├── commands.rs       # #[tauri::command] dipanggil UI (status, pause, sync now)
└── engine/
    ├── mod.rs        # orkestrasi siklus sync
    ├── scan.rs       # enumerasi lokal (hash bila berubah) + remote (rekursi API)
    ├── diff.rs       # diff tiga arah -> daftar operasi / konflik
    ├── queue.rs      # antrean persisten (SQLite) + retry/backoff
    ├── client.rs     # HTTP ke server (Bearer ravaa_…) — lihat skill api-client
    ├── state.rs      # state DB lokal (entries + queue), migrasi skema
    └── watcher.rs    # notify -> debounce -> enqueue scan
ui/src/               # React: halaman Status, Konflik, Pengaturan
```

## Prinsip yang tidak boleh dilanggar

1. **Folder lokal, bukan mount.** Tidak ada ProjFS/Dokan/FUSE/WebDAV di jalur sync.
2. **Antrean dulu, jaringan belakangan.** Watcher hanya mengantrekan; eksekusi
   selalu lewat `queue.rs` yang persisten.
3. **State mengikuti konfirmasi server.** Urutan wajib:
   server OK → tulis state DB → hapus dari antrean (satu transaksi).
4. **Konflik = keep both.** Jangan pernah menimpa salah satu sisi diam-diam.
5. **Token di keyring**, tidak pernah plaintext/log.

## Alur satu siklus sync

`scan lokal + scan remote → diff tiga arah → operasi di antrean → eksekusi
(download ke .part lalu rename; upload multipart) → update state`.
Detail operasi & kebijakan ada di `docs/DESKTOP-MVP.md` §3–§4 dan skill
`sync-engine`.

## Verifikasi

```bash
export PATH=$HOME/.local/bin:$HOME/.cargo/bin:$PATH
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
cd ui && npm run build
```
