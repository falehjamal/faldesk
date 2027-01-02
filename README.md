<div align="center">

<img src="crates/app/assets/icon.svg" width="96" alt="">

# FalDesk

**Remote desktop yang ringan, cepat, dan open source.**

Kendalikan PC Windows, Mac, atau Linux dari komputer lain atau HP Android. Ditulis dengan Rust.

[Unduh](https://github.com/falehjamal/faldesk/releases/latest) · [Situs](https://faldesk.faleh.id) · [Laporkan masalah](https://github.com/falehjamal/faldesk/issues)

<picture>
  <source srcset="packaging/server/web/app-dark.png" media="(prefers-color-scheme: dark)">
  <img src="packaging/server/web/app-light.png" width="760" alt="Jendela utama FalDesk: ID dan PIN PC ini di kiri, daftar PC lain di kanan">
</picture>

</div>

## Fitur

- **Satu berkas.** Bisa dipasang atau langsung dipakai, tanpa akun.
- **Tanpa server di jaringan lokal.** PC lain di jaringan yang sama ditemukan otomatis.
- **Lewat internet** dengan P2P, atau relay di [server milik sendiri](docs/server.md) bila P2P tidak bisa.
- **Transfer file dan folder** dari kedua sisi, dua arah sekaligus, lengkap dengan sisa waktunya. Layar tetap lancar selama
  file berjalan, atau file yang didahulukan bila Anda memilihnya.
- **Salin-tempel antar komputer.** Teks dan gambar yang disalin di satu komputer bisa langsung ditempel di yang lain.
- **Teks tetap tajam** di jaringan lambat; yang dikurangi fps, bukan ketajaman.
- **Tetap siap di latar belakang.** Jendela yang ditutup menyisakan ikon di dekat jam, dan PC tetap bisa dikendalikan.
- **Tidak tertidur di tengah sesi**, dan bisa disetel supaya selalu siap dihubungi selama tercolok listrik.
- **Bisa dikendalikan saat terkunci** (Windows), termasuk di layar login setelah PC dinyalakan ulang.
- **Membangunkan PC yang tidur** saat Anda menyambung ke sana.
- **PIN, password permanen, izin, atau login tersimpan.** Orang di PC tujuan bisa mengizinkan dengan satu klik.
- **Sampai lima orang sekaligus** di satu PC. ID dan PIN-nya tetap terlihat untuk yang berikutnya.
- **Lewat VPN** dengan ID seperti biasa, atau langsung dengan alamat IP-nya.
- **Terenkripsi.** Relay tidak bisa melihat layar, dan PIN tidak pernah dikirim. Lihat [yang diketahui server](#yang-diketahui-server).

## Instalasi

Unduh dari [halaman rilis](https://github.com/falehjamal/faldesk/releases/latest):

| Sistem | Berkas | Cara |
|---|---|---|
| Windows 10 atau 11, 64-bit | `FalDesk.exe` | Buka, lalu pilih **Pasang** atau **Pakai tanpa memasang** |
| Mac (macOS 12.3 ke atas) | `FalDesk.dmg` | Buka, lalu seret FalDesk ke Applications |
| Windows 7 SP1, 8, atau 8.1, 64-bit | `FalDesk-Win7.exe` | Sama seperti Windows 10; lihat [bedanya](#windows-7-dan-linux) |
| Ubuntu 22.04, Debian 12, Linux Mint 21 ke atas, 64-bit | `FalDesk.deb` | Buka dengan pengelola aplikasi, atau `sudo apt install ./FalDesk.deb` |
| Android 8 ke atas, 64-bit | `FalDesk.apk` | Buka, lalu izinkan browser memasang aplikasi |

Aplikasinya belum ditandatangani ([persiapannya](docs/tanda-tangan.md)), jadi sistem akan memberi peringatan saat pertama dibuka:

- **Windows:** pilih **More info**, lalu **Run anyway**.
- **Mac:** buka **System Settings > Privacy & Security**, lalu pilih **Open Anyway**. Izinkan juga akses jaringan lokal.
- **Android:** FalDesk belum ada di Play Store. Mulai 2027, Android bisa menahan aplikasi dari pengembang
  yang belum terdaftar di Google sampai diizinkan lewat Opsi pengembang.

FalDesk menawarkan versi baru sendiri (mulai versi 0.2.0). Sejak 0.7.1 tawarannya muncul walau FalDesk tidak pernah ditutup,
bisa dimatikan dengan **Jangan tampilkan lagi**, dan versi baru bisa dicari sendiri lewat **Cek pembaruan** di Pengaturan.
Yang dipasang selalu versi terbaru saat itu, tidak satu per satu. Di versi lama, tawaran yang sudah lama tampil bisa memasang versi
di tengahnya; tutup FalDesk sepenuhnya lalu buka lagi sebelum memperbarui, atau unduh langsung dari situs.

Untuk menghapus di Windows, buka Setelan Windows, **Aplikasi**, cari FalDesk, lalu pilih **Hapus instalan**. FalDesk yang masih
terbuka ditutup sendiri, dan yang dipasangnya di Windows ikut dihapus. Bila dulu memilih **Pakai tanpa memasang**, FalDesk tidak ada di daftar itu; pilih **Keluar** dari
ikonnya di dekat jam, lalu hapus `FalDesk.exe`.

## Memakai

1. Buka FalDesk di kedua komputer.
2. Pilih PC tujuan dari daftar, atau ketik ID, nama, atau alamat IP-nya.
3. Masukkan PIN yang tampil di PC tujuan, atau pilih **Minta izin tanpa PIN** dan tunggu orang di sana memilih
   **Izinkan**.

| Memasukkan PIN | PC yang sedang dikendalikan |
|---|---|
| ![Kotak untuk memasukkan PIN PC tujuan](docs/gambar/pin.png) | ![ID dan PIN tetap tampil, dan yang tersambung ada di bawahnya](docs/gambar/dikendalikan.png) |

Bila Windows Firewall bertanya, izinkan. Di layar penuh, bilah kontrol muncul saat kursor menyentuh tepi atas.

**Transfer file.** Seret file atau folder ke jendela sesi untuk mengirimnya, atau pilih **File**. Untuk mengambil, pilih
**File**, lalu **Ambil file**, dan pilih filenya di layar komputer tujuan. Dari HP keduanya lewat tombol **File**, dan
kirimannya tetap berjalan walau FalDesk ditinggalkan. Semuanya masuk ke folder Downloads, tidak ada yang ditimpa, dan
kiriman yang terputus dilanjutkan sendiri. Mengirim dan mengambil bisa berjalan bersamaan, dan masing-masing bisa
dibatalkan sendiri. Kedua sisi perlu FalDesk yang mengenal transfer file (Windows sejak 0.4.0, Mac
dan Android sejak 0.5.0), dan komputer tujuan harus mengizinkan **Mengendalikan**.

Orang di komputer yang dikendalikan juga bisa mengirim: pilih tombol kirim file di samping nama tamunya di jendela utama
FalDesk, atau seret file atau folder ke sana untuk mengirimnya ke semua tamu. Yang mengendalikan melihat nama dan ukurannya dulu, lalu memilih **Terima** atau menolaknya; di Mac lewat
tombol **File**, dan di HP dengan mengetuk kabarnya. Ini perlu FalDesk 0.6.0 atau lebih baru di kedua sisi.

Biasanya file hanya memakai sisa jaringan, supaya layar tetap lancar. Bila file lebih penting, pilih **File**, lalu
**Prioritaskan transfer file**. Selama file dari komputer tujuan berjalan, gerakan di layarnya jadi lebih patah-patah. Pilihan ini
bisa diubah di tengah kiriman, berlaku sampai sesinya ditutup, dan perlu FalDesk 0.7.1 atau lebih baru di kedua sisi.

**Salin-tempel.** Salin teks atau gambar di satu komputer, lalu tempel di yang lain seperti biasa. Isinya hanya berpindah
selama jendela sesinya sedang dipakai, dan hanya bila boleh **Mengendalikan**. Dari HP, pilih **Tempel** untuk menempelkan
salinan HP di komputer itu; yang disalin di sana masuk sendiri ke clipboard HP. Salinan yang ditandai rahasia oleh
pengelola password tidak ikut. Bisa dimatikan di Pengaturan, dan kedua sisi perlu FalDesk 0.6.0 atau lebih baru.

**Mac yang dikendalikan.** macOS meminta dua izin, dan FalDesk mengantar Anda ke halamannya: **Perekaman Layar** supaya
layarnya terlihat, dan **Aksesibilitas** supaya mouse dan keyboard bisa dipakai. Setelah FalDesk diperbarui, macOS bisa
menganggapnya aplikasi baru; bila izinnya tampak menyala tapi tidak bekerja, hapus FalDesk dari kedua daftar itu lalu
izinkan lagi. Menutup jendela hanya menyimpannya ke Dock; untuk berhenti, tekan Cmd+Q.

**Beberapa orang sekaligus.** Sampai lima orang bisa tersambung ke satu PC, masing-masing dengan laju yang sesuai jaringannya.
Semua yang diizinkan **Mengendalikan** memakai mouse dan keyboard yang sama, jadi sebaiknya bergantian. Di PC itu tiap tamu bisa
diputuskan sendiri-sendiri. Tiap tamu menambah pemakaian prosesor, kartu grafis, dan jaringan di PC yang dikendalikan. Yang
membatasi adalah PC tujuan, jadi cukup di sana yang memakai FalDesk 0.7.1 atau lebih baru.

**Password permanen.** Buat di Pengaturan PC tujuan, minimal 8 huruf atau angka. Saat menyambung, pilih **Password permanen** di
kotak PIN. PIN tetap berlaku di sampingnya. Password tidak berganti sendiri, jadi pakai yang sulit ditebak, dan hapus bila tidak
dipakai. Kedua sisi perlu FalDesk 0.7.1 atau lebih baru.

**Lewat VPN.**

- Bila PC tujuan terhubung ke internet, pakai **ID** seperti biasa. VPN kantor yang memeriksa HTTPS didukung sejak 0.7.1.
- Bila kedua PC hanya terhubung lewat VPN, ketik **alamat IP** PC tujuan di VPN itu, misalnya `10.8.0.5`. VPN biasanya tidak
  meneruskan pencarian otomatis, jadi PC-nya tidak muncul di daftar. Kedua sisi perlu FalDesk 0.7.1 atau lebih baru, dan VPN serta
  firewall-nya harus mengizinkan UDP antar PC.

**Masuk tanpa PIN.** Nyalakan **Simpan login** saat mengisi PIN, atau centang **Selalu izinkan PC ini** di kartu izin.
Berikutnya cukup klik nama PC-nya. Daftar yang boleh masuk ada di Pengaturan PC tujuan, dan bisa dihapus kapan saja.

**Tetap siap.** Selama sesi berjalan, kedua komputer tidak tidur sendiri. Di luar itu, PC yang tertidur tidak bisa dihubungi
sampai ada yang menyalakannya. Untuk mencegahnya, buka Pengaturan PC tujuan, bagian **Tetap siap**, lalu nyalakan yang
diperlukan:

- **PC ini tidak tidur selama tercolok listrik.** Layarnya tetap boleh mati. Saat memakai baterai tidurnya seperti biasa, dan
  menutup laptop atau memilih Tidur tetap menidurkannya.
- **Buka sendiri saat Windows dinyalakan.** FalDesk jalan tanpa jendela begitu Anda masuk ke Windows.
- **Bisa dikendalikan saat terkunci.** Layar kunci, pertanyaan izin administrator, dan jendela milik administrator ikut bisa
  dikendalikan. Setelah PC dinyalakan ulang, PC itu juga bisa dihubungi dari layar login, tapi hanya dengan login
  yang tersimpan di sana atau password permanen. FalDesk harus dipasang, dan Windows meminta izin administrator satu kali.

**Membangunkan PC yang tidur.** Pilih PC-nya seperti biasa. Bila tidak menjawab, FalDesk mencoba membangunkannya sampai 90 detik.
Syaratnya:

- Pernah tersambung ke PC itu dengan FalDesk 0.6.0 atau lebih baru.
- Ada perangkat dengan FalDesk yang menyala di jaringan yang sama dengannya: komputer atau HP yang Anda pakai, atau PC lain
  yang login Anda tersimpan di sana.
- Kartu jaringan PC itu boleh membangunkan komputer (**Wake on Magic Packet** di Device Manager, dan **Wake on LAN** di BIOS).
  Kabel LAN paling bisa diandalkan; lewat WiFi tergantung perangkatnya.

Yang bisa dibangunkan hanya PC yang tidur atau hibernasi. Windows tidak mendukungnya setelah **Shut down**. Setelah bangun
biasanya PC-nya terkunci, jadi nyalakan juga **Bisa dikendalikan saat terkunci**.

**Layar hitam (Windows 10 versi 2004 ke atas).** Supaya orang di dekat PC tujuan tidak melihat yang Anda kerjakan. Nyalakan
dulu izinnya di Pengaturan PC itu, lalu pilih **Layar hitam** di jendela sesi; di Mac lewat tombol **File**, dan di HP lewat
tombol ↻. Monitornya hitam sampai Anda memilihnya lagi atau mengakhiri sesi, dan tetap hitam bila jaringannya putus. Di
sana tertulis siapa yang memakainya. Orang di PC itu bisa mengambil alih dengan **Windows+L**: sesinya berakhir dan PC-nya
terkunci. Menu Start, Pencarian, dan pemberitahuan Windows masih bisa terlihat, dan mouse serta keyboard di sana tetap
berfungsi. Kedua sisi perlu FalDesk 0.6.0 atau lebih baru.

**Di latar belakang (Windows).** Menutup jendela tidak menghentikan FalDesk. Ikonnya ada di dekat jam, di balik panah
kecil; klik untuk membuka, klik kanan untuk berhenti menerima koneksi atau **Keluar**. Selama ada yang tersambung, tombol
kecil di tepi kanan layar menunjukkan siapa, dan bisa memutuskannya. Tombol itu bisa digeser naik turun.

### Windows 7 dan Linux

Di keduanya video dikerjakan prosesor (OpenH264), bukan kartu grafis. Pemakaian prosesornya lebih besar, dan di komputer
yang lambat gerakannya dikurangi supaya teksnya tetap tajam. Resolusi di atas 3840x2160 belum bisa dikirim dari sana.

| | Windows 7, 8, 8.1 | Linux, sesi X11 | Linux, sesi Wayland |
|---|---|---|---|
| Mengendalikan komputer lain | Ya | Ya | Ya, lewat XWayland |
| Dikendalikan | Ya | Ya | Ya di GNOME dan KDE Plasma, setelah diizinkan sekali |
| Kirim file dan salin-tempel | Ya | Ya | Ya; di KDE yang dikendalikan, salin-tempel belum bisa diandalkan |
| Ikon di dekat jam, buka sendiri saat dinyalakan | Ya | Belum | Belum |
| Layar hitam, layar kunci, layar login | Belum | Layar kunci ikut terlihat bila digambar di sesi yang sama | Belum. Di GNOME gambarnya berhenti selama layar terkunci |

- **Windows 7** perlu Service Pack 1. `FalDesk.exe` yang biasa tidak bisa dibuka di sana, dan `FalDesk-Win7.exe` tidak
  disarankan untuk Windows 10 atau 11.
- **Linux dengan Wayland** perlu izin sekali sebelum bisa dikendalikan. Tekan **Izinkan** di FalDesk, lalu di dialog yang
  muncul nyalakan *Allow Remote Interaction* (GNOME mematikannya sejak awal), biarkan *Remember This Selection* menyala,
  pilih layarnya, dan tekan *Share*. Di KDE Plasma cukup tekan *Approve*. Sesudah itu PC-nya bisa dihubungi tanpa ada orang, juga setelah dinyalakan ulang,
  selama akunnya sudah masuk dan layarnya tidak terkunci. Desktop lama yang belum bisa mengingat
  izin bertanya lagi tiap FalDesk dibuka.
- **Sway, Hyprland, dan desktop Wayland lain** yang tidak menyediakan izin mengendalikan hanya bisa dipakai untuk
  mengendalikan. Untuk dikendalikan, pilih sesi Xorg atau X11 di layar login bila ada.
- **Menutup jendela di Linux** menghentikan FalDesk, setelah bertanya. Kecilkan jendelanya supaya PC tetap bisa dikendalikan.
- File dikirim lewat tombol **File**; menyeret file ke jendela sesi belum bisa di Linux.

### Yang diketahui server

Selama terhubung ke internet, FalDesk memberi tahu server:

- ID, sistem (Windows, Mac, atau Linux), dan versi FalDesk di PC itu, selama PC-nya online.
- Selama PC itu diremote: sudah berapa lama, jalurnya (LAN, P2P, atau relay), dan sistem perangkat yang mengendalikan.

Pengelola server melihatnya di halaman admin dengan ID disamarkan, misalnya `482 ••• 117`. Nama PC, isi layar, ketikan, file,
clipboard, dan siapa yang mengendalikan tidak dilaporkan. Keterangan sesi hanya ada di memori server dan hilang begitu sesinya
selesai; yang disimpan hanya jumlah PC online dan jumlah percobaan sambung per hari, serta daftar ID supaya ID Anda tidak
berubah. Seperti layanan internet lain, server juga melihat alamat IP yang menyambung dan ID yang dicari. Keduanya hanya
dipakai untuk membatasi dan menghitung pencarian, lalu dibuang dalam belasan menit. Tanpa kode server, FalDesk hanya
bekerja di jaringan lokal dan tidak melapor ke mana pun.

<details>
<summary>Touchpad di Android</summary>

Layar HP menjadi touchpad: letak jari tidak berpengaruh, semuanya terjadi di tempat kursor.

| Di HP | Di PC |
|---|---|
| Ketuk, ketuk dua kali | Klik, klik ganda |
| Ketuk dengan dua jari, atau tahan | Klik kanan |
| Tahan lalu geser | Seret |
| Geser satu jari | Gerakkan kursor; makin cepat jarinya, makin jauh kursornya |
| Geser dua jari | Gulir |
| Cubit | Perbesar, sampai 6 kali; gambarnya bergeser mengikuti kursor |
| Tombol keyboard di kiri atas | Mengetik, serta Ctrl, Alt, Shift, Win, Esc, Tab, panah, dan F1 sampai F12 |
| Tombol Tempel | Menempelkan yang disalin di HP |
| Tombol ↻ | Memilih landscape, portrait, atau membalik gambarnya 180°, dan menghitamkan layar PC itu |

Tekan Kembali dua kali untuk mengakhiri sesi.

</details>

<details>
<summary>Tombol keyboard antara Windows dan Mac</summary>

Mengendalikan Windows dari Mac:

| Di Mac | Di Windows |
|---|---|
| Command kiri | Ctrl, jadi Cmd+C dan Cmd+V langsung bekerja |
| Command kanan | tombol Windows |
| Option, Control, Shift | Alt, Ctrl, Shift |
| Control+Command+F | tidak dikirim; layar penuh di Mac |

Mengendalikan Mac dari Windows atau HP:

| Di Windows atau HP | Di Mac |
|---|---|
| Ctrl kiri | Command, jadi Ctrl+C dan Ctrl+V langsung bekerja |
| Ctrl kanan, atau tombol Win di HP | Control |
| Alt, Shift | Option, Shift |

</details>

## Build dari kode

Perlu [Rust](https://rustup.rs) versi stabil, ditambah Visual Studio Build Tools (C++) di Windows atau Xcode Command
Line Tools di Mac. Untuk Windows 7 dan Linux perlu juga `nasm`, dan di Linux `gcc` serta `g++`. Untuk Android perlu Android Studio dengan NDK 28, dan
`rustup target add aarch64-linux-android`.

```sh
git clone https://github.com/falehjamal/faldesk.git
cd faldesk
```

| Sistem | Perintah | Hasil |
|---|---|---|
| Windows | `cargo build --release -p faldesk` | `target/release/FalDesk.exe` |
| Windows 7 | `bash packaging/win7/build.sh` di Git Bash | `target/win7/FalDesk-Win7.exe` |
| Linux | `bash packaging/linux/build.sh` | `target/linux/FalDesk.deb` |
| Mac | `bash packaging/macos/build.sh` | `target/macos/FalDesk.dmg` |
| Android | `bash android/build.sh release` | `target/android/FalDesk.apk` |

Hasil build sendiri bekerja di jaringan lokal. Untuk internet, pasang [server sendiri](docs/server.md) lalu tempel
kodenya di Pengaturan.

## Status

FalDesk masih prototipe. Yang perlu diketahui:

- Versi Mac sudah lolos tes otomatis, tapi belum pernah dicoba orang di Mac sungguhan.
- Versi Windows 7 dan Linux masih baru. Yang Windows 7 belum pernah dicoba di Windows 7 sungguhan. Yang Linux sudah dicoba
  di GNOME 50 dan KDE Plasma 6.6 tanpa monitor, tapi belum di komputer Linux sungguhan.
- Android hanya bisa mengendalikan. Belum ada audio.
- Layar UAC dan layar login Windows belum bisa dikendalikan.

Daftar lengkapnya ada di [batasan saat ini](docs/pengembangan.md#batasan-saat-ini).

## Berkontribusi

Laporan masalah dan pull request diterima. Untuk perubahan besar, buka issue dulu supaya bisa dibahas. Sebelum
mengirim, jalankan:

```sh
cargo test --workspace
```

Susunan kode dan alasan di baliknya ada di [docs/pengembangan.md](docs/pengembangan.md).

## Lisensi

[MIT](LICENSE)
