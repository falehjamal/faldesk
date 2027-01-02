# Server internet

Hanya perlu bila FalDesk dipakai di luar satu jaringan lokal.

Satu VPS kecil dengan IP publik. Server memasangkan ID dengan PC, meneruskan data terenkripsi, dan menghitung PC yang
online serta yang sedang diremote. Ia tidak bisa melihat layar atau PIN.

## Di belakang nginx (Ubuntu atau Debian, x86_64)

1. Arahkan domain ke VPS dengan A record. Jangan lewat proxy seperti Cloudflare, karena UDP tidak bisa lewat sana.
2. Buka di firewall panel VPS: TCP 80, TCP 443, UDP 443, dan UDP 444.
3. Di VPS:

```sh
curl -fL https://github.com/falehjamal/faldesk/releases/download/server/faldesk-server.tar.gz | tar xz
sudo ./faldesk-server/install.sh domain-kamu.com email@kamu.com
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

## Halaman admin

`https://domain-kamu.com/admin`, dengan nama pengguna `admin`. Kata sandinya dibuat dan ditampilkan satu kali oleh `install.sh`,
saat pertama dipasang atau diperbarui dari versi yang belum memilikinya. Untuk menggantinya:

```sh
sudo rm /etc/nginx/faldesk-admin
sudo ./faldesk-server/install.sh domain-kamu.com email@kamu.com
```

| Angka | Asalnya |
|---|---|
| PC online, versi yang online | PC yang sedang terhubung ke server. HP tidak dihitung, karena tidak mendaftar. |
| Sedang diremote | Laporan PC yang diremote. FalDesk 0.6.0 dan yang lebih lama belum melapor. |
| Percobaan sambung | Pencarian ID yang terdaftar, sejak pukul 00.00 WIB. Yang diulang dalam dua menit dihitung satu. |
| Unduhan | Dibaca browser langsung dari GitHub, bukan dari server ini. |

Percobaan hari ini dan grafiknya disimpan di `angka.txt`, hanya jumlahnya. Layanannya sendiri (`--admin 127.0.0.1:3341`) tidak
meminta kata sandi, jadi jangan dibuka ke luar tanpa nginx.

## Tanpa nginx dan tanpa domain

```sh
cargo build --release -p rf-server
sudo ./target/release/faldesk-server --public IP_PUBLIK --data /var/lib/faldesk
```

TCP dan UDP di 443, serta UDP 444. Kode server dicetak saat mulai, dan bisa ditempel di Pengaturan aplikasi yang tidak
membawa kode bawaan.

## Merilis

1. Sekali saja, simpan tiga secret di GitHub (Settings, Secrets and variables, Actions):

   | Secret | Isi |
   |---|---|
   | `FALDESK_SERVER` | kode server |
   | `ANDROID_KEYSTORE` | berkas keystore PKCS12 dengan alias `faldesk`, dalam base64 |
   | `ANDROID_KEYSTORE_PASSWORD` | sandi keystore itu |

   Cadangkan keystore-nya. Android hanya menerima pembaruan yang ditandatangani kunci yang sama, jadi bila hilang semua
   pengguna harus menghapus lalu memasang ulang.
   Untuk menandatangani aplikasi Windows dan Mac, lihat [tanda-tangan.md](tanda-tangan.md).
2. Naikkan `version` di `Cargo.toml`, lalu kirim tag dengan nomor yang sama:

```sh
git tag v0.1.0
git push origin v0.1.0
```

[`release.yml`](../.github/workflows/release.yml) membuat `FalDesk.exe`, `FalDesk-Win7.exe`, `FalDesk.dmg`, `FalDesk.deb`, dan `FalDesk.apk` yang
sudah membawa kode server, beserta `versi.json` yang membuat aplikasi terpasang menawarkan versi itu, lalu menerbitkannya. Tautan di halaman unduhan selalu menuju rilis terbaru, dan nomor versinya dibaca dari GitHub saat halaman dibuka. Workflow yang
sama menguji dan membuat semuanya tanpa menerbitkan setiap kode aplikasi berubah di `main`, atau lewat **Run workflow** di tab Actions. Server punya workflow sendiri, `server.yml`, yang jalan saat kodenya berubah.
