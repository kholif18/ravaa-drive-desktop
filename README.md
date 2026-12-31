# Ravaa Drive Desktop

Aplikasi desktop untuk Ravaa Drive: satu folder lokal biasa di komputermu
(default `~/Ravaa Drive`, di Windows `Documents\Ravaa Drive`) yang
disinkronkan dua arah ke server `ravaa-drive-rs` lewat API resmi server.
File benar-benar ada di disk, jadi selalu bisa dibuka saat offline, muncul
di sidebar file manager seperti folder biasa, dan perubahanmu terunggah
otomatis begitu kembali online. Sebaliknya, perubahan di server dan dari
perangkat lain terunduh otomatis.

![Ravaa Drive Desktop](docs/preview.png)

## Kegunaan

- **Sinkron dua arah tanpa ribet.** Buat, ubah, pindah, dan hapus file di
  folder lokal seperti biasa dari Explorer/Finder/Nautilus. Engine
  memantau perubahan (watcher + scan berkala), mengunggah yang baru, dan
  mengunduh perubahan dari server.
- **Offline-first.** Saat tidak terhubung, semua operasi lokal masuk
  antrean persisten di state database lokal dan terkirim otomatis begitu
  koneksi pulih. Tidak ada asumsi "pasti terkirim" — state hanya maju
  setelah server mengonfirmasi.
- **Konflik tidak pernah menimpa diam-diam.** Bila file berubah di dua
  sisi sekaligus, kedua versi dipertahankan (salinan lawan diberi label
  waktu) dan tercatat di tab Conflicts untuk dipilih manual: versi lokal,
  versi server, atau simpan keduanya.
- **Riwayat versi file.** Setiap unggahan yang menimpa menyimpan versi
  lama di server. Dari tab History kamu bisa melihat daftarnya,
  memulihkan isi versi lama, atau mengunduhnya sebagai salinan.
- **Shared with me.** Berkas dan folder yang dibagikan pengguna lain
  kepadamu tampil di tab *Shared with me*; unduh salinannya ke
  `~/Downloads/Ravaa` (salinan tidak ikut terunggah ke drive-mu).
- **Kuota penyimpanan.** Footer sidebar menampilkan pemakaian akun
  (terpakai dari total) yang dihitung server dari berkas aktif dan
  versinya.
- **Pengaturan lanjutan secukupnya.** Selective sync per folder,
  `.ravaaignore` untuk pola abaikan, `.ravaapause` untuk menjeda folder
  tertentu, autostart, dan token per perangkat yang hanya disimpan di
  keyring OS.
- **Update dari dalam aplikasi.** Release ditandatangani dan diterbitkan
  lewat GitHub Releases; AppImage (Linux) dan installer NSIS (Windows)
  bisa memperbarui diri langsung dari Settings. Paket `.deb`/`.rpm`
  diperbarui dengan mengunduh paket terbaru.
- **Folder kosong ikut dipertahankan**, sama seperti di server.

## Bukan ini

- Bukan drive virtual (bukan ProjFS/Dokan/FUSE) dan bukan mount WebDAV.
  Alasannya sederhana: file lokal asli selalu bisa dibuka offline dan
  tidak bergantung pada mount yang bisa gagal tersambung. Akses WebDAV
  di server tetap ada untuk file manager biasa — jalur terpisah.
- Bukan pengganti web UI server. Administrasi akun, pembuatan pengguna,
  dan pengelolaan share milikmu sendiri (*My Shares*) tetap dilakukan
  dari web.

## Cara kerja singkat

- Transport adalah API HTTPS server dengan Bearer token `ravaa_...`
  scope `drive`: listing dengan cursor pagination, upload multipart,
  download raw dengan Range, serta endpoint folder, rename, trash,
  copy/move, versi file, shared, dan statistik penyimpanan yang sudah ada.
- Engine membandingkan tiga sisi — lokal, state terakhir tersinkron
  (*base*), dan remote — berbasis hash SHA-256 (hash server boleh kosong,
  diperlakukan sebagai tidak diketahui, bukan "sama").
- Semua operasi masuk antrean persisten SQLite dan dieksekusi dari sana:
  unduhan ditulis ke file `.part` lalu di-rename; update state DB terjadi
  bersamaan setelah server mengonfirmasi.
- Satu aplikasi melayani satu akun aktif dalam satu waktu. Ganti akun
  lewat Sign out lalu Sign in sebagai pengguna lain di Settings; token
  lama dihapus dari keyring dan state sinkron akun lama dibuang (berkas
  lokalmu tidak disentuh).

## Instalasi

Unduh installer terbaru dari halaman GitHub Releases repo ini:
Windows `.exe` (NSIS) atau Linux AppImage/`.deb`/`.rpm` (x86_64).
macOS belum didukung.

Langkah pertama:

1. Jalankan aplikasi, buka **Settings**.
2. Isi URL server Ravaa Drive milikmu.
3. Sign in dengan email dan password akunmu — token perangkat dibuat
   otomatis dan hanya disimpan di keyring OS (Windows Credential
   Manager, Linux Secret Service, macOS Keychain). Alternatifnya,
   tempel token perangkat yang dibuat admin di panel server.
4. Folder sinkron dibuat otomatis bila belum ada; sesuaikan lewat
   *Choose…* bila perlu. Isi folder akan disinkronkan dari server.

Variabel lingkungan untuk CLI/dev opsional: `RAVA_SERVER_URL`,
`RAVA_TOKEN`, `RAVA_TOKEN_FILE`, `RAVA_SYNC_DIR`, `RAVA_STATE_DB`.

## Menjalankan dari source

Prasyarat: Rust toolchain, Node.js/npm. Di Linux juga perlu
`webkit2gtk-4.1`, `gtk3`, `libsoup3`, `librsvg`, dan
`libayatana-appindicator` (di Arch:
`pacman -S webkit2gtk-4.1 gtk3 libsoup3 librsvg libayatana-appindicator`).
Di Windows cukup WebView2 Runtime.

```bash
export PATH=$HOME/.local/bin:$HOME/.cargo/bin:$PATH
cargo test                                        # unit + integration vs fixture lokal
cd ui && npm install && npm run build
cd .. && cargo build --workspace                  # engine CLI + shell Tauri
cd src-tauri && ../ui/node_modules/.bin/tauri dev
```

CLI yang sama memakai engine yang sama dengan aplikasi:

```bash
./target/debug/ravaa-drive-desktop whoami     # uji login (GET /api/auth/me)
./target/debug/ravaa-drive-desktop list       # listing rekursif remote
./target/debug/ravaa-drive-desktop plan       # rencana sync (laporan saja)
./target/debug/ravaa-drive-desktop sync       # satu siklus sync dua arah
./target/debug/ravaa-drive-desktop status     # antrean & konflik (lokal)
./target/debug/ravaa-drive-desktop watch      # daemon watcher (Ctrl-C berhenti)
./target/debug/ravaa-drive-desktop selective list|set <folder...> | clear
./target/debug/ravaa-drive-desktop token set|status|delete
./target/debug/ravaa-drive-desktop autostart on|off|status
```

## Status

Versi saat ini `v0.1.6` untuk Windows dan Linux. Rincian tahapan ada di
[`ROADMAP.md`](ROADMAP.md) dan spesifikasi desain di
[`docs/DESKTOP-MVP.md`](docs/DESKTOP-MVP.md).

Batasan saat ini: belum ada dukungan macOS, pengelolaan *My Shares* dan
penghapusan versi lama masih dari web/server, dan listing remote masih
penuh tiap siklus (listing inkremental berdasarkan `updatedAt` direncanakan
di server bila folder tumbuh besar).
