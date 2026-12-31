---
name: frontend-design
description: Standar desain UI desktop Ravaa Drive (Tauri 2 + React + Tailwind) — layout app-shell untuk halaman daftar (atas tetap terlihat, kartu fleksibel mengikuti window, scroll internal di dalam kartu), gaya tombol ala window native, teks Settings minimal, dan bahasa UI Inggris mengikuti web. Use saat menambah/mengubah halaman UI, tombol, atau layout apa pun. Triggers pada "ui", "ux", "layout", "halaman baru", "scroll", "tombol", "hover", "settings".
---

# Frontend Design — Standar UI Ravaa Drive Desktop

Baca juga `.opencode/agent/AGENT.md` bagian "Standar layout halaman UI".
Standar ini lahir dari perbaikan berulang: halaman yang tadinya satu
scroll besar (kartu atas hilang ikut ter-scroll, kartu daftar berhenti di
tengah menyisakan ruang kosong) kini mengikuti pola di bawah. **Halaman
daftar baru wajib mengikuti pola ini sejak awal**, bukan diperbaiki
belakangan.

## Konteks

- **App-shell**: root aplikasi `h-screen overflow-hidden`; sidebar tetap
  (lebar bisa di-resize pengguna), area konten di kanannya yang men-scroll.
- **Tema**: token warna mengikuti web Ravaa Drive di server
  (`--bg`, `--fg`, `--accent`, `--card-*`, `--btn-*` di `ui/src/index.css`),
  mode gelap/terang via `data-theme` di `<html>`.
- **Bahasa UI: Inggris**, sama dengan web (Status, Conflicts, History,
  Shared with me, Settings). Jangan campur label Indonesia.

## Pola wajib halaman daftar (Status, History, Shared with me, halaman baru)

```jsx
<div className="flex min-h-0 flex-1 flex-col gap-4">
  <header className="shrink-0">…judul + tombol refresh…</header>
  <section className="grid shrink-0 …">…kartu ringkasan…</section>
  <section className="flex shrink-0 flex-wrap gap-2">…tombol aksi…</section>

  {/* Daftar sekunder (mis. Pending queue): ringkas, scroll internal terbatas */}
  <section className={`${glassPanel} flex shrink-0 flex-col`}>
    <h2>…</h2>
    <ul className="mt-2 max-h-40 overflow-y-auto pr-1">…</ul>
  </section>

  {/* Daftar utama: fleksibel mengisi sisa lebar + tinggi window */}
  <section className={`${glassPanel} flex min-h-0 flex-1 flex-col`}>
    <h2>…</h2>
    <ul className="mt-2 min-h-0 flex-1 overflow-y-auto pr-1">…</ul>
  </section>
</div>
```

Aturannya:

1. Bagian atas (header, kartu statistik, tombol aksi) **selalu terlihat** —
   tidak ikut ter-scroll oleh isi daftar yang panjang.
2. Kartu daftar utama **mengisi sisa ruang window** (lebar penuh area
   konten, tinggi sampai tepi bawah) — bukan tingginya mengikuti isi.
3. Yang men-scroll adalah **daftar di dalam kartu**
   (`min-h-0 flex-1 overflow-y-auto`), bukan seluruh halaman. Kartu lain
   (panel, dialog) mengikuti pola root `flex min-h-0 flex-1 flex-col`.
4. Daftar sekunder tetap ringkas di atas area fleksibel dengan
   `max-h-40 overflow-y-auto`; jangan biarkan ia mendorong kartu utama
   keluar window.
5. Tidak ada overflow horizontal: rantai `min-w-0` dari root sampai item,
   nama/path panjang memakai `truncate` atau `break-all`.
6. Rujukan implementasi: History (pertama), Status (statistik diam +
   Recent activity fleksibel), Shared with me (daftar folder+berkas dalam
   satu area scroll). Halaman daftar berikutnya meniru ketiganya.

Pengecualian: halaman form panjang seperti **Settings** boleh scroll
halaman. Teks di Settings tetap minimal — judul kartu, label, kontrol;
tanpa paragraf petunjuk bertele-tele dan tanpa path personal absolut
(tampilkan bentuk universal seperti `~/Ravaa Drive` atau jangan tampilkan).

## Tombol

- **Hover hanya warna** (solid lebih terang/`--btn-bg-hover`): tidak ada
  geser posisi, scale, lift, atau glow — tombol aplikasi desktop diam di
  tempatnya.
- **Active** (sedang ditekan): solid lebih gelap + `inset` shadow
  (tenggelam), tetap tanpa berpindah.
- **Sesudah diklik/fokus keyboard**: garis aksen tipis di *dalam* tombol
  (`outline-offset: -4px`), bukan halo ring ala web.
- Radius: tombol utama/navigasi `rounded-xl`, tombol ikon kecil
  `rounded-lg`, kartu/panel `rounded-2xl`. Jangan terlalu kotak
  (2–3px terasa lancip) dan jangan terlalu bulat (`rounded-2xl` pada
  tombol pendek menjadi pill).
- Aksi destruktif/keluar (Sign out): kelas `.btn-danger` merah solid,
  hover merah lebih gelap.
- Semua varian di atas terpusat di `ui/src/index.css`
  (`.btn-glass`, `.btn-accent`, `.btn-danger`, `.nav-item`) — jangan
  mengarang gaya tombol baru per halaman.

## Checklist halaman baru

- [ ] Root halaman memakai pola `flex min-h-0 flex-1 flex-col`;
      bagian atas `shrink-0`, kartu daftar `flex-1 min-h-0`.
- [ ] Daftar panjang menjadi scroll internal kartu; uji dengan window
      pendek dan daftar panjang — kartu statistik/header tetap terlihat.
- [ ] Tidak ada overflow horizontal dengan path/nama sangat panjang.
- [ ] Label UI Inggris mengikuti istilah web; placeholder memakai contoh
      universal (`drive.example.com`, `name@example.com`,
      `~/Ravaa Drive`), tidak pernah path absolut mesin sendiri.
- [ ] `npm run build` di `ui/` lulus.
