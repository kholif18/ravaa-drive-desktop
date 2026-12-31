---
name: quality-deploy
description: Quality gate, toolchain mesin ini, menjalankan app desktop, dan catatan distribusi Windows untuk ravaa-drive-desktop. Use saat build gagal, "cara jalankan", verifikasi akhir, atau menyiapkan installer Windows. Triggers pada "quality", "build gagal", "tauri dev", "installer", "distribusi".
---

# Quality Gate, Build & Distribusi

## Toolchain mesin dev ini (tanpa sudo)

Sama seperti repo server: Rust via rustup user-space, Node user-space.

```bash
export PATH=$HOME/.local/bin:$HOME/.cargo/bin:$PATH
command -v cargo node npm
```

Untuk Tauri di Linux perlu juga: `webkit2gtk-4.1`, `gtk3`, `libayatana-appindicator`
(sesuai distro) — bila `cargo tauri dev` gagal di pencarian pkg-config, itu
biasanya yang kurang. Di Windows perlu **WebView2 Runtime** (biasanya sudah ada).

## Quality gate (WAJIB lulus sebelum bilang selesai)

```bash
export PATH=$HOME/.local/bin:$HOME/.cargo/bin:$PATH
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
cd ui && npm run build
```

## Menjalankan

```bash
cargo tauri dev        # mode pengembangan (UI + engine hidup)
cargo tauri build      # bundle produksi (Windows: .msi/.exe; Linux: AppImage/deb)
```

## Distribusi Windows (catatan jujur)

- MVP: installer sederhana (`cargo tauri build`) cukup untuk dipakai pribadi.
- **Belum bertanda tangan digital** ⇒ SmartScreen akan memperingatkan
  "unknown publisher" — normal untuk helper pribadi; signing menyusul
  sebelum distribusi publik (di luar MVP, lihat `docs/DESKTOP-MVP.md` §5).
- Autostart MVP: entri *Run* di registry user atau Task Scheduler *at logon*
  yang menjalankan binary desktop — bukan service Windows.

## Troubleshooting cepat

| Gejala | Penyebab umum |
|---|---|
| `pkg-config` tidak menemukan `webkit2gtk` | dependensi Tauri Linux belum terpasang |
| App terbuka tapi sync tidak jalan | token belum masuk keyring / salah server — cek UI Pengaturan |
| File tersinkron lambat setelah ubah massal | andalkan scan berkala; watcher saja memang bisa melewatkan event |
| State DB korup setelah crash | transaksi antrean harus atomik — periksa `queue.rs` |
