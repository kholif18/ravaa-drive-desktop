---
name: agent
description: Panduan konvensi proyek ravaa-drive-desktop (Tauri 2 + Rust) — sync dua arah + offline ke server ravaa-drive-rs. Struktur direktori, batas keras (engine sync bukan mount, bukan WebDAV), kontrak API server, state lokal, kebijakan konflik, dan checklist verifikasi. Triggers pada "ravaa desktop", "sync", "offline", "konflik", "state db", "token perangkat".
mode: all
color: "#38bdf8"
---

# Ravaa-Drive-Desktop — AI Agent Guide

Panduan otoritatif untuk mengembangkan repo ini. Spesifikasi lengkap ada di
`docs/DESKTOP-MVP.md` — baca itu dulu sebelum menyentuh engine sync.

## Ringkasan proyek

Aplikasi desktop Ravaa Drive: **folder lokal biasa** (`Documents\Ravaa Drive`
di Windows, `~/Ravaa Drive` di Linux/macOS) yang disinkronkan dua arah ke
server `ravaa-drive-rs` lewat API resmi (bukan WebDAV). File benar-benar ada
di disk sehingga selalu bisa dibuka **offline**; saat online, perubahan
lokal terunggah dan perubahan server terunduh otomatis.

- **Bahasa user**: Bahasa Indonesia → balas dalam Bahasa Indonesia.
- **Git policy**: JANGAN commit/push kecuali user eksplisit minta.
- Repo ini **terpisah** dari server. Server (`~/Projects/ravaa-drive-rs`)
  tidak diubah untuk desktop MVP — desktop adalah *klien* murni.

## Batas keras arsitektur (jangan dilanggar)

1. **Folder lokal + sync engine.** BUKAN drive virtual (ProjFS/Dokan/FUSE),
   BUKAN mount WebDAV (`net use`, `davfs2`, `rclone mount`). Alasannya
   tertulis di `docs/DESKTOP-MVP.md` §1 — drive virtual adalah sumber
   ikon tanda-tanya & kegagalan auto-connect di Windows.
2. **Transport = API HTTPS + Bearer `ravaa_…`**, BUKAN WebDAV. WebDAV di
   server tetap ada untuk file manager biasa (Dolphin/Finder/Explorer) —
   jalur terpisah, jangan dicampur ke engine sync.
3. **Konflik tidak pernah menimpa diam-diam.** Kebijakan: *keep both*
   (§4 spec) — file lawan disimpan sebagai `nama (konflik <waktu>).ext`
   dan tercatat untuk UI. "Last write wins" tanpa jejak dilarang.
4. **State hanya maju setelah server mengonfirmasi.** Tidak ada asumsi
   "pasti terkirim" — antrean persisten di DB lokal adalah sumber kebenaran
   operasi yang belum selesai.
5. **Token di keyring OS** (Windows Credential Manager/SQLite terenkripsi
   DPAPI), tidak pernah plaintext di config/file biasa.

## Tech stack (target)

| Lapis | Teknologi |
|---|---|
| UI | Tauri 2 + React + Vite + Tailwind (pola sama seperti SPA server) |
| Engine | Rust: `tokio`, `reqwest` (HTTP+multipart+Range), `notify` (watcher), `rusqlite` (state DB), `keyring` |
| State | SQLite lokal `%APPDATA%\RavaaDrive\state.db` (Win) / `~/.local/share/ravaa-drive/` |
| Auth | Bearer `ravaa_…` per perangkat (dibuat di panel admin server, scope `drive`) |

## Struktur direktori (target)

```
ravaa-drive-desktop/
├── docs/DESKTOP-MVP.md       # spesifikasi (sumber kebenaran desain)
├── .opencode/
│   ├── agent/AGENT.md        # file ini
│   └── skills/*/SKILL.md     # panduan per tugas (sync-engine, api-client, ...)
├── src-tauri/                # backend Rust Tauri (perintah UI <-> engine)
│   ├── src/
│   │   ├── lib.rs            # titik masuk Tauri
│   │   ├── commands.rs       # #[tauri::command] untuk UI
│   │   └── engine/           # sync engine (scan, diff, antrean, watcher)
│   └── tauri.conf.json
├── ui/                       # frontend React (Vite)
│   └── src/                  # halaman: status, konflik, pengaturan
└── Cargo.toml                # workspace desktop
```

## Kontrak API server (yang dipakai — jangan mengarang endpoint baru)

Semua di `https://<server>` dengan `Authorization: Bearer ravaa_…`:

| Kebutuhan | Endpoint server |
|---|---|
| Uji login / identitas | `GET /api/auth/me`, `POST /api/auth/mobile-login` |
| Listing folder | `GET /api/files?folderId=&limit=&cursor=` (maks 100/halaman) |
| Metadata (diff) | field per file: `id`, `name`, `contentHash`, `fileSize`, `mimeType`, `updatedAt`, `folderId` |
| Upload | `POST /api/files/upload` multipart (`file`, `folderId`, `mode`) |
| Download | `GET /api/files/{id}/raw` (Range didukung) |
| Folder baru / rename / trash | `POST /api/folders`, `PATCH /api/files/{id}` |
| Salin / pindah | `POST /api/files/copy`, `POST /api/files/bulk-move` |

Bentuk respons selalu `{success:true,data:…}` / `{success:false,error:…}`;
`fileSize`/`storageUsed` tetap **string**. Detail pola client ada di skill
`api-client`.

## Data model lokal — gotchas

- **State DB adalah jantungnya**: tabel inti minimal `entries(path, server_id,
  content_hash, size, mtime_local, updated_at_remote, state)` dan
  `queue(id, op, payload_json, attempts, next_retry_at, last_error)`.
- **Diff tiga arah**: bandingkan lokal vs *base* (state terakhir tersinkron)
  vs remote. Berubah di dua sisi = konflik (§4 spec). Terhapus di satu sisi
  + berubah di sisi lain = konflik, **bukan** hapus diam-diam.
- **Hash dulu baru putuskan**: mtime/size berubah → hitung SHA-256 lokal;
  bandingkan dengan `contentHash` server (boleh `null` — perlakukan sebagai
  "tidak diketahui", unduh hash bila perlu, jangan menebak sama).
- **Operasi atomic**: tulis unduhan ke `nama.part` lalu rename; operasi
  antrean diikuti update state DB **dalam transaksi yang sama**.
- **Folder kosong** dipertahankan (server punya Folder, bukan hanya file).

## Aturan penulisan kode

- Doc comment `///`/`//!` dalam **Bahasa Indonesia**, menjelaskan *kenapa*
  (terutama di sekitar kebijakan konflik, antrean, dan retry).
- Jangan `unwrap()` di jalur sinkronisasi — kesalahan jaringan/disk adalah
  keadaan normal: kembalikan `Result` dan masukkan ke antrean retry.
- Watcher tidak boleh langsung menyentuh jaringan: event filesystem hanya
  memicu *scan + enqueue*; eksekusi selalu lewat antrean persisten.
- Nama: modul/fungsi `snake_case`, tipe `PascalCase`, konstanta
  `SCREAMING_SNAKE_CASE`, file `snake_case.rs`.

## Perintah

```bash
export PATH=$HOME/.local/bin:$HOME/.cargo/bin:$PATH   # toolchain mesin dev
cargo build                                            # engine
cargo test                                             # unit + integration
cd ui && npm run build                                 # UI Tauri
cargo tauri dev                                        # jalankan aplikasi (setelah tauri terpasang)
```

## Checklist verifikasi (sebelum selesai)

- [ ] `cargo fmt --check` bersih; `cargo clippy --all-targets -- -D warnings` exit 0
- [ ] `cargo test` lulus (termasuk skenario konflik & offline di skill `testing`)
- [ ] Tidak ada `unwrap()` baru di jalur watcher/engine
- [ ] Token tidak pernah ditulis plaintext (hanya keyring) dan tidak pernah di-log
- [ ] Offline: operasi lokal masuk antrean, ter-flush otomatis saat online
- [ ] Konflik tidak menimpa: kedua versi ada + tercatat di UI/state DB

## Troubleshooting

- **Ikon/placeholder aneh di Explorer** — pastikan yang jalan adalah engine
  folder lokal, bukan sisa mount WebDAV/`net use` lama (hapus mapping lama:
  `net use R: /delete`).
- **File tidak tersinkron padahal "sukses"** — state DB maju sebelum server
  konfirmasi; periksa transaksi antrean → state.
- **Watcher melewatkan perubahan massal** (mis. `git checkout`) — debounce
  terlalu agresif; andalkan scan berkala sebagai jaring pengaman.
- **401 terus** — token dicabut di server / salah server (token lokal tidak
  berlaku di server lain); buat token per perangkat di server yang dituju.
