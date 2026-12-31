# Roadmap — ravaa-drive-desktop

Acuan desain: `docs/DESKTOP-MVP.md`. Konvensi kerja: `.opencode/agent/AGENT.md`.
Prinsip urutan: **engine dulu, UI belakangan; buktikan sinkron di Linux dev,
kirim ke Windows setelah engine terbukti** — build Tauri Windows dari Linux
sulit (butuh toolchain MSVC/WebView2), jadi paket Windows dibuat di mesin
Windows atau CI `windows-latest`. Engine-nya sendiri platform-agnostik.

## Cara mulai (sesi pertama di repo ini)

1. Buka AI agent **di dalam folder ini** (`~/Projects/ravaa-drive-desktop`)
   agar `.opencode/agent/AGENT.md` termuat otomatis.
2. Baca `docs/DESKTOP-MVP.md` §1–§4, kerjakan Milestone 0.
3. Jangan mulai dari UI. UI tanpa engine yang terbukti hanya jadi pajangan.

---

## Milestone 0 — Fondasi & kontrak API ✅ gerbang: client terbukti vs server

- [x] Struktur crate: library engine (`src/engine/`, `src/client.rs`,
      `src/state.rs`) terpisah dari binary/UI tipis.
- [x] API client: `GET /api/auth/me` (Bearer), listing rekursif dengan cursor
      (`GET /api/files?folderId=&limit=100&cursor=`), download `raw` streaming,
      upload multipart streaming (tanpa muat file besar ke RAM).
- [x] State DB SQLite v1: tabel `entries` (path ↔ server_id ↔ hash/size/mtime)
      dan `queue` (op, payload, attempts, next_retry, last_error) + `meta`.
- [x] Config dev: URL server + folder lokal + token dari env/file `rt.txt`
      (mode 600). Belum keyring — itu Milestone 2.

  Bukti: `tests/m0_server_fixture.rs` (server fixture lokal: auth, listing
  rekursif incl. >100 file+subfolder, upload, download+Range) + CLI
  `whoami`/`list` terverifikasi manual. 23 unit test + 1 integration lulus;
  `cargo fmt --check` & clippy `-D warnings` bersih.

**Selesai bila:** test integrasi melawan server fixture lokal bisa melisting
pohon sama dengan UI web, dan `contentHash`/`fileSize`/`updatedAt` terbaca benar
(`fileSize` string → parse `i64`).

## Milestone 1 — Sync manual CLI (bukti engine) ✅ gerbang: dua arah jalan

- [x] Scan lokal: walk folder, hash SHA-256 hanya untuk file yang
      mtime/size-nya berubah dari state.
- [x] Diff tiga arah (lokal vs base vs remote) mode **laporan saja** dulu:
      tampilkan rencana operasi tanpa mengeksekusi.
- [x] Eksekusi lewat antrean persisten: folder baru, upload, download
      (`.part` → rename), rename (`PATCH`), trash, pindah (`bulk-move`).
- [x] Perintah: `sync` (sekali jalan), `status` (isi antrean & konflik).

  Bukti: `tests/m1_sync_engine.rs` (dua arah, rename/pindah kedua arah,
  hapus file+folder kedua arah, konflik tidak menimpa, restart di tengah
  antrean) + smoke CLI `plan`/`sync`/`status`. Rename folder jatuh ke
  buat-baru + transfer per file (hasil sama, tidak seefisien rename
  folder sejati). Upload besar tetap multipart streaming; endpoint chunk
  belum dipakai.

**Selesai bila:** file baru di lokal ter-upload; file baru di server
ter-download; ubah satu sisi tersalin ke sisi lain; matikan proses di
tengah antrean lalu jalankan lagi — tidak ada yang hilang/duplikat.

**Catatan besar:** upload file besar lewat endpoint chunk yang sudah ada
di server (`POST /api/files/chunk`) bila multipart tunggal terasa berat —
jangan mendesain protokol baru.

## Milestone 2 — UI Tauri tipis + token aman + autostart

- [x] Shell Tauri 2: jendela status (terhubung/offline, progres, antrean),
      pilih folder lokal, tombol *Sync now*, Pause/Resume.
- [x] Token pindah ke **keyring OS** (Windows Credential Manager / Linux
      Secret Service). File `rt.txt` hanya sisa dev.
- [x] Autostart: Linux `systemd --user` / `.desktop`; Windows entri *Run*
      registry atau Task Scheduler *at logon* (bukan service).
- [x] Tray icon dengan status dasar (idle / syncing / offline / konflik).

  Bukti: shell `src-tauri/` + UI `ui/` (React+Vite+Tailwind) di atas
  `SyncService` library — perintah UI memanggil engine M1 yang sama.
  Token keyring terbukti roundtrip di sesi ini (`ksecretd`): CLI
  `token set|status|delete`; urutan config sekarang env → keyring →
  `rt.txt`. Autostart Linux `.desktop` terbukti buat/hapus via CLI
  `autostart on|off|status`; Windows memakai nilai `Run` registry
  (kode `cfg(windows)`, belum teruji di Windows). Folder lokal dipilih
  via field teks path (dialog native menyusul). Aplikasi Tauri
  dijalankan sebagai smoke GUI (window + tray hidup 55 dtk tanpa error
  engine) — klik manual *Sync now* di jendela dan siklus login penuh
  adalah bukti manual berikutnya di sesi desktop. Deps sistem Linux
  (`webkit2gtk-4.1` dkk.) di mesin dev ini dipasang user-space di
  `~/.local/opt/tauri-deps` (tanpa sudo); helper WebKit butuh bind
  mount namespace hanya untuk smoke run tersebut — di sistem normal
  cukup `pacman -S webkit2gtk-4.1` (Arch) seperti biasa.

**Selesai bila:** app jalan tiap login sendiri di Linux dev; klik *Sync now*
menjalankan engine yang sama dengan CLI Milestone 1 (bukan logika ganda).

## Milestone 3 — Watcher & offline queue yang tangguh

- [x] Watcher `notify` + debounce: event hanya memicu scan+enqueue,
      **tidak** langsung jaringan.
- [x] Offline queue: semua operasi lokal masuk antrean persisten; flush
      otomatis saat online dengan backoff eksponensial.
- [x] Scan berkala (mis. 60 dtk) sebagai jaring pengaman event yang hilang.
- [x] Abaikan sampah: `.git`, file `.part` engine sendiri, `~$*` Office,
      lock file aplikasi.

  Bukti: daemon `engine/watch.rs` (event→debounce→siklus `SyncService`
  yang sama; tick berkala 60 dtk; folder ganti di Pengaturan diawasi
  ulang; CLI `watch` dengan Ctrl-C). `tests/m3_watch_offline.rs`:
  server dimatikan → edit/tambah/hapus lokal → daemon tetap hidup →
  server naik → semua tersinkron sendiri; operasi antrean yang gagal
  offline ter-flush sesudah backoff; rename massal direktori benar
  isinya. Saat offline daemon sengaja **tidak** enqueue buta dari diff
  lokal saja — flush antrean lama tetap jalan, perubahan lokal
  ditemukan scan siklus pertama setelah online (aman dari tabrakan
  konflik). Sampah scan kini termasuk lock LibreOffice `.~lock.`
  dan file OS (`.DS_Store`/`desktop.ini`/`Thumbs.db`).

**Selesai bila:** ubah/hapus file saat offline → hidupkan jaringan →
tersinkron tanpa campur tangan; rename massal (`git checkout`) tetap ketemu
oleh scan berkala.

## Milestone 4 — Konflik & pengalaman pengguna

- [x] Konflik *keep both*: `nama (konflik <waktu>).ext` + tercatat di state.
- [x] UI daftar konflik dengan resolusi manual (pilih versi).
- [x] Hapus-vs-sunting: suntingan menang, penghapusan dilaporkan.
- [x] Pola abaikan per folder (mis. `.ravaaignore`) dan jeda sinkron per folder.

  Bukti: `tests/m4_conflicts.rs` — ubah-dua-sisi membuat salinan
  `(konflik <waktu>)` dari `updatedAt` server, keduanya dibekukan di
  state (siklus berikut tidak membuat salinan baru), resolusi
  Remote/Local/KeepBoth terverifikasi isi kedua sisinya; hapus-vs-
  sunting dua arah selamat + teresolusi; `.ravaaignore` menyaring
  `*.log`/`build/`; `.ravaapause` membekukan folder dua arah sampai
  penanda dicabut (konflik yang mengendap lalu muncul normal).
  UI: seksi konflik dengan tombol *Pakai versi lokal/server/Simpan
  keduanya* per berkas + daftar folder dijeda dari status.

**Selesai bila:** skenario ubah-dua-sisi dan hapus-vs-sunting otomatis di
test tidak menimpa/menghapus apa pun diam-diam.

## Milestone 5 — Distribusi & parity OS

- [x] Paket Windows di mesin Windows/CI `windows-latest`; Linux AppImage/deb;
      macOS menyusul (engine dipakai ulang, hanya lapisan autostart/keyring beda).
- [x] Installer + auto-update bertanda tangan dari GitHub Releases;
      code signing OS (Authenticode Windows) belum ada.

  Bukti & batas jujur: paket Linux `.deb` terbukti dibangun lokal
  (`tauri build --bundles deb`, 6,5 MB, isinya binary + `.desktop` +
  ikon terverifikasi `dpkg-deb -c`); AppImage gagal dibangun di mesin
  dev ini (`linuxdeploy` tanpa library sistem penuh) tetapi berhasil
  di CI. CI `.github/workflows/build.yml` (`windows-latest` /
  `ubuntu-24.04`, tag `v*` → GitHub Release) **sudah jalan hijau**
  (run 52907823717): Release v0.1.0 berisi `.msi` + `setup.exe`
  (Windows), `.deb` + `.rpm` + `.AppImage` (Linux) — jalan pertama
  gagal soal cwd `beforeBuildCommand` dan `icon.ico`, keduanya
  diperbaiki (commit `a5d39f9`, `5085b26`). Keputusan terbaru:
  **fokus Linux + Windows dulu — macOS di-skip untuk sekarang**
  (dikeluarkan dari matrix CI; menyusul, engine-nya sama). Code
  signing belum ada (SmartScreen akan memperingatkan; tidak wajib
  di M5). Gerbang "install sekali di Windows lalu autostart tiap
  menyalakan laptop" secara mekanisme sudah lengkap (installer CI +
  autostart registry M2) tetapi belum terverifikasi di mesin Windows
  sungguhan — VM Windows untuk itu disiapkan terpisah.
- [x] Selective sync per folder (opt-in) — hanya setelah Milestone 4 stabil.

  Bukti: `tests/m5_selective_sync.rs` — hanya folder terpilih yang
  masuk diff (dua arah); folder tak terpilih dibekukan di kedua sisi
  dan mencabut/memasang pilihan tidak menghapus apa pun. Tersimpan di
  state DB (`selective_sync_roots`), diatur via CLI `selective
  list|set|clear` dan field Pengaturan UI.
- [ ] Optimasi server bila perlu: listing inkremental menurut `updatedAt`
      (perubahan kecil di repo server, lewat proses normal di sana).

  Belum dikerjakan dan tidak memblokir: client masih listing penuh per
  siklus (cukup untuk folder skala saat ini). Perubahan semacam itu
  milik repo server dan harus lewat proses normal di sana, bukan
  diubah dari repo desktop ini.

**Selesai bila:** pengguna Windows bisa install sekali lalu folder sinkron
muncul tiap menyalakan laptop tanpa `net use`/WebDAV sama sekali.

---

## Jalan menuju Rilis Final 1.0

Posisi sekarang (`v0.1.7`): fitur inti lengkap — sinkron dua arah +
offline, watcher, konflik keep-both + resolusi manual, riwayat versi,
Shared with me (unduh salinan), selective sync, token keyring, tray,
autostart, updater bertanda tangan. Yang tersisa menuju **final** bukan
fitur besar, melainkan keputusan scope, stabilisasi lewat pemakaian
nyata, dan disiplin rilis.

### Fase 0 — Kunci keputusan scope (sebelum coding apa pun)

- [ ] Platform final: kunci **Windows + Linux saja untuk 1.0** (macOS
      resmi di luar scope), atau tambah macOS sekarang (biaya: artefak
      CI tidak masalah, tetapi perlu notarization Apple untuk lolos
      Gatekeeper dengan mulus).
- [ ] Code signing Windows: beli sertifikat Authenticode + timestamp
      (biaya tahunan) **atau** terima peringatan SmartScreen untuk rilis
      personal. Catatan: signature updater Tauri yang sudah ada berbeda
      dari code signing OS — yang ini soal reputasi publisher di Windows.
- [ ] Fitur opsional masuk/tidak ke 1.0: pengelolaan *My Shares* di
      desktop, hapus versi lama dari UI History, pin folder ke sidebar
      Windows. Keputusan dicatat di sini; selebihnya masuk backlog
      pasca-1.0. Multi-akun simultan dalam satu aplikasi: **tidak**
      (ganti akun berurutan lewat Sign out sudah cukup).

### Fase 1 — Stabilisasi (soak test, bagian terlama)

- [ ] Pemakaian harian nyata 2–4 minggu di host Linux + VM Windows:
      folder kerja asli, edit dari dua perangkat, offline–online,
      restart mesin, konflik sungguhan. Semua temuan dicatat sebagai
      daftar bug; tidak ada fitur baru dibuka selama fase ini.
- [ ] Uji tepi berisiko tinggi:
  - state DB hilang/rusak (rename `state.db` → sync pertama tidak boleh
    duplikat/hilang; beda isi dua sisi menjadi konflik, bukan timpa);
  - file besar: tentukan batas nyaman upload multipart tunggal vs
    endpoint chunk server yang sudah ada (`POST /api/files/chunk`),
    jangan desain protokol baru;
  - skala folder: catat waktu siklus pada 1 rb dan 10 rb berkas —
    listing penuh per siklus adalah batas yang diketahui; listing
    inkremental menurut `updatedAt` hanya dikerjakan di repo server
    lewat proses normal di sana bila benar-benar jadi bottleneck;
  - nama unicode/spasi/panjang, permission read-only, disk penuh,
    server mati di tengah transfer (antrean harus pulih sendiri).
- [ ] Uji install bersih per platform: Windows 11 (install → login →
      autostart → update in-app → uninstall: cek sisa entri autostart,
      token keyring, dan state DB), Linux AppImage + `.deb` (Debian/
      Ubuntu) + `.rpm` (Fedora) smoke test.

### Fase 2 — Kandidat Rilis (RC)

- [ ] **Feature freeze**: hanya perbaikan bug Fase 1.
- [ ] Tag `v1.0.0-rc.1`, CI hijau, pasang di mesin utama + VM, soak
      singkat 3–7 hari.
- [ ] Release notes ditulis manusia per rilis (fitur, perbaikan,
      catatan upgrade), checksum artefak dicantumkan di halaman Release.
- [ ] Dokumentasi disinkronkan dengan perilaku aktual: README
      (install per OS, troubleshooting token/SmartScreen/lokasi state
      DB dan cara membackup-nya) dan `docs/DESKTOP-MVP.md`.

### Fase 3 — Final 1.0 (gerbang go/no-go, semua harus "ya")

- [ ] Tidak ada bug kehilangan data terbuka; kebijakan konflik
      terverifikasi manual lewat UI di dunia nyata.
- [ ] Upgrade `0.1.7 → 1.0.0` mulus termasuk migrasi state DB; uji
      backup dan pulihkan folder sinkron dari nol.
- [ ] Updater terbukti end-to-end (versi lama → versi baru) di Windows
      dan Linux.
- [ ] README akurat untuk pengguna baru tanpa bantuan sesi developer.

Tag `v1.0.0` sekali terbit **tidak digerakkan** — perbaikan sesudahnya
adalah patch `1.0.1`, `1.0.2`, dst. Bila terpaksa membangun ulang tag
yang sama (mis. sebelum ada pengguna), lakukan sekali secara sadar:
hapus release + tag, tag ulang di commit final, bangun ulang penuh,
dan verifikasi `latest.json` sesudahnya.

### Fase 4 — Pasca-1.0

- [ ] Kebijakan patch: bugfix → patch, fitur → minor; tidak ada
      perubahan perilaku diam-diam.
- [ ] Saluran laporan bug yang ringan: issue GitHub + ekspor log/status
      tanpa token (tidak ada telemetri diam-diam).
- [ ] Backlog pasca-final: macOS, *My Shares* di desktop, hapus versi
      lama dari UI, pin sidebar Windows, listing inkremental di server.

Perkiraan waktu bersifat kalender, bukan jam coding: Fase 0 sekali
duduk, Fase 1–2 didominasi masa soak. Langkah terdekat sekarang:
kunci Fase 0, mulai soak `v0.1.7` sebagai pemakaian harian, dan
kerjakan tiga uji berisiko dulu (state DB hilang, file besar,
install bersih).

## Sengaja TIDAK dikerjakan sampai stabil

- Drive virtual (ProjFS/Dokan/FUSE/FileProvider) dan Files On-Demand.
- Transport WebDAV untuk sync (WebDAV tetap jalur file-manager biasa).
- Auto-update, sharing/permissions, notes/calendar di desktop.
- Linux/macOS UI sebelum engine Windows/Linux dev terbukti (Milestone 1–3).
