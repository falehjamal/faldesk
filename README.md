<img src="crates/app/assets/icon.svg" width="96" alt="">

# FalDesk

**Lightweight. Fast. Reliable.**

Mengendalikan PC Windows dari Windows atau Mac, ditulis dengan Rust. Di LAN bekerja tanpa server dan tanpa internet.
Di luar LAN memakai P2P, atau relay milik sendiri bila P2P tidak bisa. Jalurnya dipilih otomatis dan
berpindah tanpa memutus sesi. Ini masih prototipe.

## Memakai

Buka `FalDesk.exe`. Saat pertama kali, pilih **Pasang**, atau **Pakai tanpa memasang** untuk sekali pakai. Pemasangan
butuh izin administrator sekali, untuk menaruhnya di Program Files dan membuka Windows Firewall. Exe versi baru
menawarkan **Perbarui**; menghapusnya lewat Setelan Windows, Aplikasi. ID dan pengaturan tidak ikut terhapus.

Bagian kiri menampilkan ID dan PIN PC ini, bagian kanan PC lain yang bisa dikendalikan. Pilih PC dari daftar, atau
ketik ID atau namanya, lalu masukkan PIN yang tampil di PC itu.

- **Mengendalikan / Melihat saja** dan **Terima koneksi** berlaku seketika, juga saat sesi sedang berjalan.
- Saat ada yang tersambung, namanya tampil di kiri dengan tombol **Putuskan**.
- Di layar penuh, bilah kontrol muncul saat kursor menyentuh tepi atas.
- Bila dipakai tanpa memasang dan Windows Firewall bertanya, izinkan untuk jenis jaringan yang dipakai.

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

## Server internet

Satu VPS kecil dengan IP publik. Server hanya memasangkan ID dengan PC dan meneruskan data terenkripsi; ia tidak bisa
melihat layar atau PIN.

### Di belakang nginx (Ubuntu atau Debian, x86_64)

1. Arahkan domain ke VPS dengan A record. Jangan lewat proxy seperti Cloudflare, karena UDP tidak bisa lewat sana.
2. Buka di firewall panel VPS: TCP 80, TCP 443, UDP 443, dan UDP 444.
3. Di VPS:

```sh
curl -fL https://github.com/falehjamal/faldesk/releases/download/server/faldesk-server.tar.gz | tar xz
sudo ./faldesk-server/install.sh faldesk.faleh.id email@kamu.com
```

Skrip itu memasang nginx dan certbot bila belum ada, server sebagai layanan systemd `faldesk`, halaman unduhan di
domain itu, dan HTTPS. Situs nginx lain tidak disentuh. Memperbarui: jalankan dua baris yang sama lagi. Di akhir ia
mencetak **kode server**, yang bisa dilihat lagi dengan `sudo cat /var/lib/faldesk/kode.txt`.

Cadangkan `/var/lib/faldesk/server.key` dan `ids.txt`. Kunci itu ada di semua aplikasi yang sudah dibagikan, jadi bila
hilang semuanya harus diganti.

| Keperluan | Perintah |
|---|---|
| Keadaan | `systemctl status faldesk` |
| Catatan | `journalctl -u faldesk -n 50` |
| Mulai ulang | `sudo systemctl restart faldesk` |

Setiap PC yang membuka FalDesk memakai dua sambungan nginx selama terbuka. Bawaan Ubuntu 768 per inti CPU, jadi
naikkan `worker_connections` di `/etc/nginx/nginx.conf` sebelum ada ratusan PC yang terbuka bersamaan.

### Tanpa nginx dan tanpa domain

```sh
cargo build --release -p rf-server
sudo ./target/release/faldesk-server --public IP_PUBLIK --data /var/lib/faldesk
```

TCP dan UDP di 443, serta UDP 444. Kode server dicetak saat mulai, dan bisa ditempel di Pengaturan aplikasi yang tidak
membawa kode bawaan.

## Merilis

1. Sekali saja: simpan kode server sebagai secret `FALDESK_SERVER` di GitHub (Settings, Secrets and variables, Actions).
2. Naikkan `version` di `Cargo.toml`, lalu kirim tag dengan nomor yang sama:

```sh
git tag v0.1.0
git push origin v0.1.0
```

`.github/workflows/release.yml` membuat `FalDesk.exe` dan `FalDesk.dmg` yang sudah membawa kode server, lalu
menerbitkannya. Tautan di halaman unduhan selalu menuju rilis terbaru. Untuk mencoba tanpa menerbitkan, jalankan
workflow **Rilis** dari tab Actions. Server punya workflow sendiri, `server.yml`, yang jalan saat kodenya berubah.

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
- **Kode server memuat kunci server**, dan sambungan diperiksa langsung terhadap kunci itu (`server_code.rs`). Di
  belakang nginx, TCP memakai sertifikat domain seperti situs biasa, tapi pencarian ID dan isi sesi tetap diperiksa
  terhadap kunci, bukan terhadap CA.
- **TCP lewat nginx, UDP langsung.** nginx tidak perlu tahu soal UDP, dan jaringan yang hanya mengizinkan HTTPS tetap
  bisa memakai relay.
- **CRT ditautkan statis** (`.cargo/config.toml`), supaya exe tidak butuh VCRUNTIME140.dll.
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

Server di belakang nginx sungguhan, dengan konfigurasi yang dipasang di VPS:

```powershell
$env:RF_NGINX = "C:/laragon/bin/nginx/nginx-1.30.4/nginx.exe"; cargo test -p rf-server
```

Host dan viewer lengkap lewat jaringan buruk buatan:

```powershell
faldesk-cli bench --kbps 1500 --delay 20 --loss 1
```

Potret semua keadaan antarmuka dengan data contoh, hanya di build pengembangan:

```powershell
$env:RF_SHOTS = "folder"; cargo run -p faldesk --bin FalDesk
cargo run -p faldesk --bin FalDesk -- --setup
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
- P2P menembus NAT di internet sungguhan belum diuji.
- Izin mengendalikan atau melihat saja berlaku untuk siapa pun yang tersambung, belum bisa dibedakan per viewer.
- Menutup jendela utama menghentikan host; belum ada ikon di area notifikasi atau mulai otomatis bersama Windows.
- Orang yang tahu ID host bisa mengunci pairing sementara dengan sengaja memasukkan PIN salah.
- Layar UAC dan layar login tidak bisa dikendalikan; itu butuh Windows service.
- Tombol Windows, Alt+Tab, dan Ctrl+Alt+Del masih ditangkap PC pengendali.
- Bentuk kursor mengikuti PC pengendali, bukan host.
- Warna dikirim 4:2:0, jadi teks kecil berwarna bisa sedikit pudar di tepinya.
- Belum ada clipboard, transfer file, audio, dan monitor yang diputar.
- PIN acak tiap kali aplikasi dibuka. Kunci identitas disimpan di `%LOCALAPPDATA%\FalDesk` tanpa enkripsi tambahan.
- Exe dan dmg belum ditandatangani. Windows memberi peringatan, dan Mac menolak sampai diizinkan di Privacy & Security.
