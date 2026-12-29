<img src="crates/app/assets/icon.svg" width="96" alt="">

# FalDesk

**Lightweight. Fast. Reliable.**

Mengendalikan PC Windows dari Windows atau Mac, ditulis dengan Rust. Di LAN bekerja tanpa server dan tanpa internet.
Di luar LAN memakai P2P, atau relay milik sendiri bila P2P tidak bisa. Jalurnya dipilih otomatis dan
berpindah tanpa memutus sesi. Ini masih prototipe.

## Memakai

Buka `FalDesk.exe` di kedua PC. Bagian kiri menampilkan ID dan PIN PC ini, bagian kanan PC lain yang bisa
dikendalikan. Pilih PC dari daftar, atau ketik ID atau namanya, lalu masukkan PIN yang tampil di PC itu.

- **Mengendalikan / Melihat saja** dan **Terima koneksi** berlaku seketika, juga saat sesi sedang berjalan.
- Saat ada yang tersambung, namanya tampil di kiri dengan tombol **Putuskan**.
- Di layar penuh, bilah kontrol muncul saat kursor menyentuh tepi atas.
- Saat Windows Firewall bertanya, izinkan untuk jenis jaringan yang dipakai.

`faldesk-cli.exe` melakukan hal yang sama tanpa jendela utama; lihat `faldesk-cli help`.

## Mac

Mac bisa mengendalikan PC Windows; Mac yang dikendalikan belum ada. Perlu macOS 12 ke atas, Apple Silicon atau
Intel. Salin folder proyek ini (tanpa `target`) ke Mac, lalu dengan Xcode Command Line Tools (`xcode-select --install`) dan Rust terpasang:

```sh
bash packaging/macos/build.sh
```

Hasilnya `target/macos/FalDesk.app` dan `FalDesk.dmg`. Saat pertama dibuka, izinkan akses jaringan lokal, kalau tidak
PC lain tidak akan terlihat. Tanpa sertifikat Developer ID, aplikasinya hanya untuk Mac tempat ia dibuat; cara
menandatanganinya ada di awal skrip.

| Di Mac | Di Windows |
|---|---|
| Command kiri | Ctrl, jadi Cmd+C dan Cmd+V langsung bekerja |
| Command kanan | tombol Windows |
| Option, Control, Shift | Alt, Ctrl, Shift |
| Control+Command+F | tidak dikirim; layar penuh di Mac |

Kode Mac bisa diperiksa dari Windows, tanpa hasil yang bisa dijalankan, dengan
`bash packaging/macos/check-from-windows.sh` di Git Bash.

## Mode internet

Butuh satu server kecil dengan IP publik. Domain tidak perlu. Di server Linux:

```sh
cargo build --release -p rf-server
sudo ./target/release/faldesk-server --public IP_PUBLIK --data /var/lib/faldesk
```

Buka TCP 443, UDP 443, dan UDP 444 di firewall server (`--port` untuk mengganti). Server mencetak
**kode server**. Tempel sekali di setiap PC lewat Pengaturan (ikon roda gigi), kolom Kode server.

Untuk produk jadi, tanam kodenya saat build lewat variabel `FALDESK_SERVER`, jadi pelanggan tidak perlu
mengatur apa pun. Cadangkan folder `--data`: kunci di dalamnya ada di semua aplikasi yang terpasang.

Server hanya memasangkan ID dengan PC dan meneruskan data terenkripsi. Ia tidak bisa melihat layar atau PIN.

## Cara kerja

| Crate | Isi |
|---|---|
| `crates/proto` | Pesan, pemecahan frame, kirim ulang, laju, kualitas. Logika murni tanpa I/O, jadi mudah diuji. |
| `crates/media` | Yang bergantung pada sistem. Windows: capture DXGI, H.264 di GPU, tampilan D3D11, input. Mac: `mac.rs`, jendela dan decode lewat AVFoundation. |
| `crates/net` | QUIC lewat `iroh`, penemuan mDNS, pencarian ID, pairing PIN, dan peniru jaringan buruk. |
| `crates/server` | Server internet: relay dan daftar ID. Tidak bergantung pada Windows. |
| `crates/app` | Host, viewer, dan aplikasinya: `core.rs` menggerakkan, `ui/` menggambar dengan `egui`, `cli.rs` baris perintah. |

Keputusan yang tidak terlihat langsung dari kodenya:

- **Ketajaman didahulukan, fps mengalah.** QP dipilih sendiri per frame (`quality.rs`). Pengatur bitrate bawaan
  encoder membuat teks buram beberapa detik di bandwidth rendah.
- **Di bawah 5 Mbps, layar diam ditajamkan per pita** (`pipeline.rs`). Tiap pita langsung tajam, bukan seluruh
  layar sedikit demi sedikit, yang butuh hampir dua kali lebih banyak data.
- **Tidak ada keyframe berkala.** Paket hilang diminta ulang; keyframe hanya bila itu gagal.
- **Laju diatur dari delay, bukan dari paket hilang.** Paket hilang tanpa antrean adalah gangguan WiFi biasa.
- **Relay selalu disiapkan sebagai cadangan**, juga saat sesi berjalan di LAN. Jalur langsung yang diam 2 detik
  ditinggalkan.
- **Host berhenti mengirim bila viewer diam 0,7 detik**, dan melepas semua tombol yang sedang ditahan.
- **Kode server memuat kunci server**, dan sambungan diperiksa langsung terhadap kunci itu (`server_code.rs`),
  bukan terhadap CA. Karena itu domain dan sertifikat berbayar tidak diperlukan.
- **PIN tidak pernah dikirim** (SPAKE2). Lima tebakan salah mengunci pairing, makin lama tiap kali.

## Menguji

```powershell
cargo test --workspace
```

Ikon dibuat ulang dari `crates/app/assets/icon.svg` dengan `python crates/app/assets/make-icons.py`.

Tes yang membaca layar atau menggerakkan mouse sungguhan harus diminta:

```powershell
cargo test --workspace -- --ignored --test-threads 1
```

Host dan viewer lengkap lewat jaringan buruk buatan:

```powershell
faldesk-cli bench --kbps 1500 --delay 20 --loss 1
```

Potret semua keadaan antarmuka dengan data contoh, hanya di build pengembangan:

```powershell
$env:RF_SHOTS = "folder"; cargo run -p faldesk --bin FalDesk
```

## Hasil ukur

Versi rilis (`FalDesk.exe` 22 MB), Intel UHD 620 dengan daya baterai, 1920x1080. Isinya halaman teks yang digulir terus, lalu diam.
Ketajaman dalam dB terhadap gambar asli; di atas 35 teks sulit dibedakan. Delay dihitung dari capture sampai
selesai decode.

| Jaringan | Gulir | Delay (median) | Tajam saat diam |
|---|---|---|---|
| LAN | 58 fps | 18 ms | 42 dB |
| 8 Mbps, 5% paket hilang | 39 fps | 30 ms | 42 dB |
| 1,5 Mbps, RTT 40 ms, 1% hilang | 27 fps | 87 ms | 37 dB |
| 500 kbps, RTT 80 ms, 1% hilang | 5 fps | 141 ms | 31-36 dB |

Jaringan putus 3 detik: gambar kembali 0,3 detik setelah pulih. Putus 10 detik: 2,3 detik, tanpa memasukkan PIN lagi.
LAN mati di tengah sesi: gambar berhenti sekitar 2 detik, lalu lanjut lewat relay tanpa menyambung ulang.

## Batasan saat ini

- Versi Mac sudah lolos pemeriksaan kompilator dan tes logikanya, tapi belum pernah dijalankan di Mac sungguhan.
- Mac belum bisa dikendalikan. Itu perlu ScreenCaptureKit, encoder VideoToolbox, dan CGEvent, serta izin Perekaman
  Layar dan Aksesibilitas dari pengguna.
- Baru diuji di satu PC (host, viewer, dan server di mesin yang sama) dengan GPU Intel. NVIDIA, AMD, dan dua PC fisik belum.
- P2P menembus NAT di internet sungguhan belum diuji, begitu juga menjalankan server di Linux.
- Izin mengendalikan atau melihat saja berlaku untuk siapa pun yang tersambung, belum bisa dibedakan per viewer.
- Menutup jendela utama menghentikan host; belum ada ikon di area notifikasi atau mulai otomatis bersama Windows.
- Orang yang tahu ID host bisa mengunci pairing sementara dengan sengaja memasukkan PIN salah.
- Layar UAC dan layar login tidak bisa dikendalikan; itu butuh Windows service.
- Tombol Windows, Alt+Tab, dan Ctrl+Alt+Del masih ditangkap PC pengendali.
- Bentuk kursor mengikuti PC pengendali, bukan host.
- Warna dikirim 4:2:0, jadi teks kecil berwarna bisa sedikit pudar di tepinya.
- Belum ada clipboard, transfer file, audio, dan monitor yang diputar.
- PIN acak tiap kali aplikasi dibuka. Kunci identitas disimpan di `%LOCALAPPDATA%\FalDesk` tanpa enkripsi tambahan.
- Exe belum ditandatangani, jadi SmartScreen atau antivirus bisa memberi peringatan.
