# ravaa-drive-desktop

Aplikasi desktop Ravaa Drive — **sync dua arah + offline** untuk Windows (Linux/macOS menyusul).

Folder lokal biasa (`Documents\Ravaa Drive`), bukan drive virtual/WebDAV mount:
file benar-benar ada di disk sehingga selalu bisa dibuka offline, muncul di
sidebar file manager, dan dikirim/diambil otomatis saat online.

Repo ini **terpisah** dari server `ravaa-drive-rs`. Server tidak diubah untuk
MVP — client ini memakai API yang sudah ada:

- `GET /api/files?folderId=…` — listing (cursor pagination, maks 100/halaman)
- `POST /api/files/upload` — multipart upload (field `file`, `folderId`, `mode`)
- `GET /api/files/{id}/raw` — download (Range didukung)
- `POST /api/folders`, `PATCH /api/files/{id}`, `/copy`, `/bulk-move`, `/bulk-delete`
- Metadata per file sudah membawa `contentHash`, `fileSize`, `updatedAt`, `mimeType`
- Auth: `Authorization: Bearer ravaa_…` (token per perangkat, scope `drive`)

## Status

**Roadmap M0–M5 selesai dibangun** (fondasi API → sync CLI dua arah →
UI Tauri + keyring + autostart + tray → watcher/offline daemon →
konflik keep-both + resolusi manual → selective sync + paket
distribusi/CI). Yang tersisa sebagai tindak lanjut, bukan fitur baru:
menjalankan workflow CI sekali (repo belum di-push) untuk membuktikan
paket Windows/macOS, verifikasi install + autostart di mesin Windows
sungguhan, dan optimasi listing inkremental di server bila folder
tumbuh besar. Detail per milestone ada di `ROADMAP.md`.
Lihat `ROADMAP.md` untuk tahapan dan `docs/DESKTOP-MVP.md` untuk
spesifikasi lengkap: arsitektur, kebijakan konflik, dan tahapan.

### Menjalankan dev (CLI)

```bash
export PATH=$HOME/.local/bin:$HOME/.cargo/bin:$PATH
cargo build
# Token dev: env (didahulukan) atau file ./rt.txt mode 600 (isi: token saja)
export RAVA_SERVER_URL="http://127.0.0.1:2713"   # default bila kosong
export RAVA_TOKEN="ravaa_..."                    # token perangkat scope drive
./target/debug/ravaa-drive-desktop whoami        # uji login (GET /api/auth/me)
./target/debug/ravaa-drive-desktop list          # listing rekursif remote
./target/debug/ravaa-drive-desktop plan          # rencana sync (laporan saja)
./target/debug/ravaa-drive-desktop sync          # satu siklus sync dua arah
./target/debug/ravaa-drive-desktop status        # antrean & konflik (lokal)
./target/debug/ravaa-drive-desktop watch         # daemon: sync otomatis (Ctrl-C berhenti)
./target/debug/ravaa-drive-desktop selective list|set <folder...> | clear  # selective sync

cargo test   # unit + integration vs server fixture lokal
# Fixture mencari binary server di $RAVA_SERVER_BIN, lalu fallback ke
# ~/Projects/ravaa-drive-rs/target/debug/ravaa-drive (skip jelas bila tak ada).
```

State DB dev default di `~/.local/share/ravaa-drive/state.db` (Linux);
timpa dengan `RAVA_STATE_DB`. Urutan sumber token: env `RAVA_TOKEN` →
**keyring OS** → file `rt.txt` (mode 600, sisa dev).

### Selective sync per folder (Milestone 5, opt-in)

Default-nya **semua** folder disinkronkan. Pilihan folder terpilih
disimpan di state DB dan hanya subtree itu yang masuk diff:

```bash
./target/debug/ravaa-drive-desktop selective set Dokumen Foto/Keluarga
./target/debug/ravaa-drive-desktop selective list
./target/debug/ravaa-drive-desktop selective clear   # kembali semua folder
```

Folder yang tidak terpilih **dibekukan apa adanya di kedua sisi** —
tidak diunduh, tidak diunggah, dan mencabut/mengubah pilihan tidak
pernah menghapus file di sisi mana pun. Di UI ada field teks daftar
folder (satu per baris) di Pengaturan.

Token ke keyring + autostart dari CLI (di mesin dev Linux ini terbukti
jalan melawan `ksecretd`):

```bash
printf 'ravaa_...\n' | ./target/debug/ravaa-drive-desktop token set   # dari stdin
./target/debug/ravaa-drive-desktop token status                       # hanya prefiks
./target/debug/ravaa-drive-desktop autostart on|off|status
```

### Menjalankan UI Tauri (Milestone 2)

Prasyarat Linux: `webkit2gtk-4.1`, `gtk3`, `libsoup3`, `librsvg`,
`libayatana-appindicator` (Arch: `pacman -S webkit2gtk-4.1 gtk3 libsoup3 librsvg libayatana-appindicator`).
Di Windows cukup WebView2 Runtime.

```bash
cd ui && npm install && npm run build
cd .. && cargo build --workspace   # engine CLI + shell Tauri
cd src-tauri && ../ui/node_modules/.bin/tauri dev
```

Catatan mesin dev Linux ini saja: deps Tauri dipasang user-space di
`~/.local/opt/tauri-deps` (tanpa sudo), jadi build/run perlu
`PKG_CONFIG_PATH=$HOME/.local/opt/tauri-deps/usr/lib/pkgconfig PKG_CONFIG_SYSROOT_DIR=$HOME/.local/opt/tauri-deps LD_LIBRARY_PATH=$HOME/.local/opt/tauri-deps/usr/lib`,
dan menjalankan GUI-nya butuh bind-mount helper WebKit via namespace
(`unshare -rm`) karena helper dicari di `/usr/lib/...`. Di mesin normal
dengan paket sistem terpasang, semua itu tidak perlu.

Paket installer dibangun CI (`.github/workflows/build.yml`) untuk
**Linux dan Windows dulu** (macOS di-skip untuk sekarang, menyusul):
push tag `v*` membuat GitHub Release berisi bundle Windows
(`windows-latest`) dan Linux (deb/rpm/AppImage); jalan manual dari
tab Actions hanya menghasilkan artefak. Lokal: `tauri build`
(dari `src-tauri/`) menghasilkan bundle sesuai OS mesin ini. Belum ada
code signing — Windows SmartScreen akan memperingatkan publisher tak
dikenal sampai signing menyusul.

## Bukan ini

- Bukan WebDAV (itu untuk Dolphin/Nautilus/Finder/Explorer biasa di server).
- Bukan drive virtual ProjFS/Dokan — sengaja folder lokal agar offline andal.
