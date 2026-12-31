# Pengembangan

Cara membuild ada di [README](../README.md#build-dari-kode).

## Cara kerja

| Crate | Isi |
|---|---|
| `crates/proto` | Pesan, pemecahan frame, kirim ulang, laju, kualitas. Logika murni tanpa I/O, jadi mudah diuji. |
| `crates/media` | Yang bergantung pada sistem. Windows: capture DXGI, H.264 di GPU, tampilan D3D11, input. Mac, di `mac/`: ScreenCaptureKit, encoder VideoToolbox, input CGEvent, serta jendela dan decode lewat AVFoundation. Android: `android.rs`, decode lewat MediaCodec. |
| `crates/net` | QUIC lewat `iroh`, penemuan mDNS, pencarian ID, pairing PIN, dan peniru jaringan buruk. |
| `crates/server` | Server internet: relay dan daftar ID. Tidak bergantung pada Windows. |
| `crates/app` | Host, viewer, dan aplikasinya: `core.rs` menggerakkan, `ui/` menggambar dengan `egui`, `cli.rs` baris perintah. `service.rs` dan `agent.rs` untuk layar kunci dan layar login. |
| `crates/android` | Jembatan JNI antara inti dan aplikasi Kotlin di `android/`. |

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
- **PC di LAN baru hilang dari daftar setelah diam 15 detik** (`lan.rs`). Multicast di WiFi sering hilang beberapa
  detik. `iroh-mdns-address-lookup` menyerah setelah dua detik dan tidak selalu mengabarkan saat PC-nya kembali, jadi
  yang dipakai langsung `swarm-discovery`, lewat semua kartu jaringan, dengan format yang sama dengan versi 0.1.0.
- **PC hanya mengaku online bila relay-nya tersambung.** Sambungan lewat internet selalu dimulai dari relay, jadi
  terdaftar di server saja tidak cukup.
- **Sesi dilaporkan oleh PC yang diremote** (`report` di `rendezvous.rs`), lewat koneksi pendaftaran yang memang selalu
  terbuka, dan hanya saat sesinya mulai, berpindah jalur, atau selesai. Server tidak bisa menyimpulkannya sendiri, karena
  P2P dan LAN tidak melewatinya. Identitas yang mengendalikan sengaja tidak ikut, dan `admin.rs` menyamarkan ID sebelum
  keluar dari server.
- **TCP lewat nginx, UDP langsung.** nginx tidak perlu tahu soal UDP, dan jaringan yang hanya mengizinkan HTTPS tetap
  bisa memakai relay.
- **Isian pesan baru hanya ditambahkan di akhir** (`msg.rs`), jadi versi lama dan baru tetap saling mengerti. Jenis
  pesan baru hanya dikirim ke pihak yang sudah mengumumkan bahwa ia mengenalnya, seperti `Input::Text`.
- **Kata dari keyboard HP bisa berubah selama ditulis**, sedangkan PC hanya mengenal ketikan. `Draft` di `Typing.kt`
  menghapus dan mengetik ulang seperlunya, dan klik atau tombol panah mengakhiri kata itu.
- **Pembaruan dibaca dari `versi.json` di rilis terbaru** (`update.rs`), saat dibuka lalu tiap 6 jam. Unduhan hanya
  dipasang bila ukuran dan SHA-256-nya cocok. Windows memakai pemasang yang sama dengan pemasangan biasa, Mac menukar
  paket aplikasinya (`mac.rs`), dan Android menyerahkannya ke pemasang sistem. Kepercayaannya sama dengan unduhan
  pertama: HTTPS ke GitHub.
- **File hanya memakai sisa jaringan** (`Spare` di `rate.rs`). Ia mundur di antrean 15 ms, sebelum video terganggu, dan
  menunggu selama masih ada video yang antre di host. Di jaringan yang penuh oleh video, file tetap maju sekitar 20 KB
  per detik.
- **Tiap kiriman file punya aliran QUIC sendiri di sambungan sesi** (`files.rs`), jadi ikut jalur P2P, enkripsi, dan
  izinnya. Yang boleh mengendalikan boleh memindahkan file; yang hanya melihat tidak.
- **Kiriman dilanjutkan dari byte terakhir** setelah sesinya tersambung lagi. Penerima mengingat bagian yang sudah tiba,
  dan nama aslinya baru dipakai setelah filenya lengkap.
- **File diambil lewat pemilih file di layar host**, bukan daftar folder jarak jauh. Viewer hanya menerima yang ia minta
  atau setujui, dan hasilnya ditandai sebagai unduhan supaya Windows dan macOS memeriksanya.
- **Transfer punya dua jalur, kirim dan ambil**, yang berjalan bersamaan; di dalam satu jalur tetap satu per satu. Tiap
  arah memakai jatah jaringan di ujung yang berbeda, jadi keduanya tidak saling berebut (`Spare`).
- **Kiriman dari orang di host ditawarkan dulu.** Viewer membuka `Errand::Wait` dan menunggu; host menjawab dengan nama dan
  ukurannya, dan isinya baru dikirim setelah diterima. Yang sudah diterima dilanjutkan lewat `Errand::Take` setelah
  sesinya putus. Ini tidak bergantung pada izin mengendalikan, karena yang memulai orang di host sendiri.
- **Sisa waktu dihitung dari rata-rata lima detik** dan dibulatkan, supaya angkanya tidak naik turun terus. Baru muncul
  setelah dua detik.
- **File dari HP dikirim sebagai file yang sudah terbuka** (`Wish::Give`), karena Android memberi isi, bukan letaknya. Yang
  hanya bisa dibaca berurutan disalin dulu, supaya kiriman yang terputus bisa dilanjutkan dari tengah.
- **Clipboard menumpang aliran yang sama dengan file** (`clip.rs`), dan semuanya dibuka viewer. `Errand::Watch` menunggu
  sampai ada yang disalin di host; `Errand::Copied` membawa salinan viewer dan baru dijawab setelah terpasang, jadi HP
  bisa langsung menekan Ctrl+V. Yang di atas 16 KB hanya memakai sisa jaringan, dan ditinggalkan bila ada salinan baru.
- **Clipboard hanya berpindah selama jendela sesinya dipakai.** Sesi di latar belakang tidak menimpa apa pun, dan isi
  clipboard host dari sebelum sesinya dipakai tidak pernah dikirim. Isi clipboard viewer dikirim begitu jendelanya dibuka,
  supaya yang sudah disalin sebelumnya bisa langsung ditempel.
- **Perubahan clipboard dilihat dari hitungannya**, lima kali per detik dan hanya selama sesi. Isi yang terakhir berpindah
  diingat, supaya tidak dikirim balik tanpa henti, misalnya bila host dan viewer ada di komputer yang sama.
- **Layar HP adalah touchpad**, bukan layar sentuh. Kursornya digambar di HP (`Viewport.kt`) dan posisinya dikirim sebagai
  titik mutlak, jadi tidak menunggu jaringan dan host lama pun mengenalnya.
- **Layar Mac dikirim dalam HD** (`picture` di `bar.rs`), tidak pernah lebih kasar dari ukuran tampilannya. macOS yang
  mengecilkannya di GPU; piksel Retina selebihnya hanya memboroskan jaringan, RAM, dan decoder HP.
- **Laju encoder Mac diatur VideoToolbox**, dalam mode latensi rendah bila ada, bukan QP per frame seperti di Windows.
- **Ctrl kiri menjadi Command di Mac yang dikendalikan** (`mac_key`), kebalikan dari Mac yang mengendalikan Windows.
- **Nama file dari PC lain selalu dibersihkan** (`safe_name`), jadi tidak bisa menunjuk ke luar folder tujuannya.
- **Antrean ke penampil dibatasi dua detik video**, dan frame untuk kirim ulang 8 MB. Bila penampil macet, frame dibuang
  dan keyframe diminta.
- **Huruf memakai milik sistem**, tanpa bawaan `egui`, supaya exe lebih kecil.
- **CRT ditautkan statis** (`.cargo/config.toml`), supaya exe tidak butuh VCRUNTIME140.dll.
- **Selama sesi, kedua komputer ditahan supaya tidak tidur** (`awake.rs`). Hanya menonton atau menunggu file tidak dihitung
  sistem sebagai pemakaian. Di host layarnya ikut ditahan, karena layar yang padam tidak memberi gambar sama sekali; di
  viewer hanya sistemnya, dan hanya selama tersambung.
- **"Tetap siap" menunggu kabar listrik dari sistem**, tidak memeriksanya berkala, dan tidak menahan apa pun saat memakai
  baterai atau saat FalDesk tidak menerima koneksi. Bawaannya mati, karena menambah pemakaian listrik.
- **PIN tidak pernah dikirim** (SPAKE2). Lima tebakan salah mengunci pairing, makin lama tiap kali.
- **Login tersimpan bukan kata sandi** (`trust.rs`). Host mencatat kunci publik viewer, yang kepemilikannya sudah
  dibuktikan TLS di setiap sambungan. Viewer mencatat kunci publik host, jadi PC lain dengan nama atau ID yang sama
  tidak bisa menyamar.
- **Izin sekali pakai bertahan 5 menit setelah jaringan putus**, supaya gangguan sebentar tidak bertanya lagi. Viewer yang
  pamit, diputuskan, atau digantikan langsung kehilangan izinnya.
- **Permintaan izin dibatasi**: satu dalam satu waktu, hilang setelah 60 detik, dan terkunci makin lama setelah lima yang
  tidak disetujui. Kartunya tidak pernah mengambil fokus, dan klik dalam 0,7 detik pertama diabaikan, supaya tidak
  terjawab tanpa sengaja.
- **Kemampuan masuk tanpa PIN diketahui dari ALPN.** Viewer menawarkan `faldesk/1` dan `faldesk/0`; host lama memilih yang
  kedua, dan viewer langsung tahu bahwa di sana hanya bisa memakai PIN.
- **Ikon baki, kartu izin, dan tombol tamu punya thread sendiri** (`desk.rs`), karena jendela utama tidak digambar selagi
  tersembunyi. Keadaannya selalu dibaca ulang dari inti, bukan dikirim. FalDesk kedua dan pemasang menghubungi yang sedang
  berjalan lewat jendela baki itu, bukan lewat jendela utama.
- **Penghapusan menutup FalDesk tanpa bertanya, pemasangan tidak** (`close_other` dan `end_other` di `window.rs`). Yang
  menghapus sudah menyetujuinya, sedangkan pembaruan tidak boleh memutus sesi orang. FalDesk baru ditutup setelah izin
  administrator diberikan, dan yang tidak menjawab dalam 5 detik dihentikan paksa.
- **Layar hitam adalah jendela penutup** (`cover.rs`) yang dikecualikan dari tangkapan dan ditembus klik. Efek warna
  Windows (Magnification API) juga menghitamkan menu Start, tapi ikut tertangkap, dan gamma nol bertahan walau FalDesk
  mogok. Jendela hilang bersama prosesnya. Menu dan tooltip muncul di atasnya, jadi penutup dinaikkan lagi tiap ada yang
  muncul.
- **Layar kunci, layar login, dan UAC dilihat lewat pembantu** (`agent.rs`) yang dijalankan Windows service (`service.rs`)
  sebagai SYSTEM. Jaringan, file, dan izin tetap di FalDesk pengguna, supaya yang berhak sistem sesedikit mungkin. Gambarnya
  dibagi sebagai tekstur GPU (`share.rs`), jadi tidak pernah lewat RAM dan sesinya tidak putus. Di Windows 11 tirai layar
  kunci (jam dan gambar latar) masih tampil di layar biasa; baru halaman masuknya yang butuh pembantu.
- **Selama pembantu ada, semua input lewat dia**, karena Windows melarang aplikasi biasa mengklik jendela milik administrator.
- **Pembantu dan FalDesk saling memeriksa.** Pipanya hanya bisa dibuat sistem, dan pembantu hanya melayani exe yang sama di
  Program Files. Folder data pengguna hanya dibaca, tidak pernah ditulisi oleh proses sistem.
- **Di layar login pembantu yang menerima koneksi**, dengan identitas pengguna yang menyalakannya, tanpa PIN, file, atau
  clipboard. Begitu FalDesk pengguna berjalan, pembantu pamit dan viewer menyambung ulang sendiri. Bila sudah ada yang
  masuk, juga lewat Remote Desktop, ia tidak pernah menerima koneksi, supaya satu identitas tidak dipakai dua proses.
- **Paket bangun dikirim dari dalam jaringan PC tujuan** (`wake.rs`), karena tidak bisa melewati router. Host lain diminta
  lewat `ToHost::Wake`, yang tidak membuka sesi dan tidak menggeser tamunya.
- **Layar hitam bertahan saat jaringan putus**, dan hilang saat sesinya diakhiri, izinnya dicabut, atau PC-nya dikunci.
  Mengunci PC sekaligus mengakhiri sesi, supaya pemiliknya selalu punya jalan keluar tanpa membuka isi layarnya.
- **Monitor yang diputar ditegakkan di host** (`capture.rs`), karena Windows memberi gambarnya sebelum diputar. Penampil
  tidak perlu tahu, dan monitor biasa tidak melewati langkah ini.

## Baris perintah

`faldesk-cli.exe` melakukan hal yang sama dengan aplikasinya, tanpa jendela utama; lihat `faldesk-cli help`.

## Menguji

```powershell
cargo test --workspace
```

Ikon dibuat ulang dari `crates/app/assets/icon.svg` dengan `python crates/app/assets/make-icons.py`.

Tes yang membaca layar atau menggerakkan mouse sungguhan harus diminta:

```powershell
cargo test --workspace -- --ignored --test-threads 1
```

Di HP Android, pasang versi pengembangan dengan `bash android/build.sh debug` lalu `adb install -r
target/android/FalDesk.apk`. Host dengan layar contoh, yang mencatat input alih-alih menjalankannya:

```powershell
$env:RF_INPUT_LOG = "1"; cargo run -p faldesk --bin faldesk-cli -- host --pin 123456 --sample-screen
```

Pembaruan dari dalam aplikasi, tanpa merilis: taruh exe atau APK versi lebih tinggi di satu folder, buat datanya
dengan `bash packaging/versi.sh`, lalu bagikan folder itu lewat HTTP. Build pengembangan memeriksa alamat di
`update.txt` di folder datanya, dan `RF_ALONE` membuatnya bisa berdampingan dengan FalDesk yang sedang dipakai.

Server di belakang nginx sungguhan, dengan konfigurasi yang dipasang di VPS:

```powershell
$env:RF_NGINX = "C:/laragon/bin/nginx/nginx-1.30.4/nginx.exe"; cargo test -p rf-server
```

Host dan viewer lengkap lewat jaringan buruk buatan:

```powershell
faldesk-cli bench --kbps 1500 --delay 20 --loss 1
faldesk-cli bench --kbps 8000 --file 5
```

`--file` mengambil file dari host selama layar bergulir, dan `--back` mengirimnya ke arah sebaliknya. Folder tujuan bisa
diganti dengan `FALDESK_DOWNLOADS`. `--both` menjalankan kedua arah sekaligus.

Potret semua keadaan antarmuka dengan data contoh, hanya di build pengembangan:

```powershell
$env:RF_SHOTS = "folder"; cargo run -p faldesk --bin FalDesk
cargo run -p faldesk --bin FalDesk -- --setup
```

Kode Mac bisa diperiksa dari Windows, tanpa hasil yang bisa dijalankan, dengan
`bash packaging/macos/check-from-windows.sh` di Git Bash.

## Hasil ukur

Versi rilis (`FalDesk.exe` 17,5 MB), Intel UHD 620 dengan daya baterai, 1920x1080. Isinya halaman teks yang digulir terus, lalu diam.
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

RAM host (private): 4 MB saat menunggu, sekitar 150 MB selama sesi, dan kembali ke 13-17 MB sesudahnya. Encoder GPU harus
dimatikan lewat `IMFShutdown`; bila hanya dilepas, tiap sesi meninggalkan sekitar 94 MB (`media/tests/release.rs`).

Menggulir sambil mengambil file dari host:

| Jaringan | Gulir tanpa file | Gulir sambil transfer | Laju file |
|---|---|---|---|
| Satu PC, tanpa batas | 58 fps | 57 fps | 50 MB per detik |
| 8 Mbps, 1% paket hilang | 58 fps | 54 fps | 0,5 MB per detik |
| 8 Mbps, 1% paket hilang, dua arah | 58 fps | 55 fps | ambil 0,4 dan kirim 0,7 MB per detik |
| 1,5 Mbps, RTT 40 ms | 27 fps | 23 fps | di bawah 0,1 MB per detik |

## Batasan saat ini

- Versi Mac belum pernah dipakai orang di Mac sungguhan. Encoder, sesi, transfer file, relay, dan pencarian di jaringan
  lokal lolos tes di Mac milik GitHub Actions; tangkapan layar asli, mouse, keyboard, dan jendelanya belum.
- Touchpad, transfer file, tawaran dari PC, tombol Tempel, tombol ↻, dan layar hitam dari Android belum dicoba di HP; gerakannya baru diuji dengan sentuhan tiruan.
- Android baru diuji di satu HP (vivo V2207, Android 14), dan hanya dibuat untuk arm64. Di Android 10 ke bawah,
  keyboard mengecilkan gambar alih-alih menggesernya.
- Mac yang dikendalikan perlu izin Perekaman Layar dan Aksesibilitas. Tanpa tanda tangan Developer ID, macOS bisa
  melupakannya tiap FalDesk diperbarui. Layar kunci dan layar login tidak bisa dikendalikan.
- Dari Mac ke Mac, Control kiri terbaca sebagai Command; yang menjadi Control adalah Command kanan.
- Baru diuji di satu PC (host, viewer, dan server di mesin yang sama) dengan GPU Intel. NVIDIA, AMD, dan dua PC fisik belum.
- Halaman admin baru diuji di PC ini, termasuk lewat nginx. Pemasangan kata sandinya oleh `install.sh` belum dicoba di VPS.
- P2P menembus NAT di internet sungguhan belum diuji.
- PC di LAN tidak saling terlihat bila WiFi-nya mengisolasi klien, misalnya WiFi tamu. ID tetap bisa dipakai lewat
  internet.
- Izin mengendalikan atau melihat saja berlaku untuk siapa pun yang tersambung, belum bisa dibedakan per viewer.
- Service sudah dicoba di satu PC (Windows 11): dipasang, dijalankan, dihapus, halaman masuk di layar kunci terlihat, dan UAC
  terlihat serta bisa dijawab dari jauh, semuanya tanpa sesinya putus. Memasukkan PIN sungguhan di halaman masuk belum
  dicoba, dan layar login setelah PC dinyalakan ulang baru diuji dengan layar tiruan.
- Membangunkan PC baru diuji sampai paketnya terkirim ke jaringan, belum sampai PC sungguhan terbangun. PC yang dimatikan
  lewat Shut down tidak bisa dibangunkan.
- Dengan beberapa pengguna yang masuk bergantian (Switch user), yang bisa dihubungi hanya FalDesk pengguna yang layarnya tampil.
- Ctrl+Alt+Del tidak bisa dikirim, jadi PC kantor yang memintanya di layar login tidak bisa dimasuki.
- Di Mac belum bisa mulai otomatis.
- Siapa pun yang tahu PIN bisa menyimpan loginnya sendiri. Itu terlihat di kartu tamu dan di Pengaturan, tapi tidak
  ditanyakan dulu.
- Nama di kartu izin dikirim oleh PC yang meminta dan tidak bisa dipastikan kebenarannya.
- Kartu izin belum bisa dijawab dengan keyboard atau dibaca pembaca layar.
- Orang yang tahu ID host bisa mengunci pairing sementara dengan sengaja memasukkan PIN salah.
- Layar UAC dan jendela milik administrator hanya bisa dikendalikan bila **Bisa dikendalikan saat terkunci** menyala.
- Tombol Windows, Alt+Tab, dan Ctrl+Alt+Del masih ditangkap PC pengendali.
- Bentuk kursor mengikuti PC pengendali, bukan host. Di Android selalu panah, dan letaknya tidak ikut berubah bila
  mouse digerakkan orang di host.
- Warna dikirim 4:2:0, jadi teks kecil berwarna bisa sedikit pudar di tepinya.
- Clipboard hanya membawa teks polos sampai 4 MB dan gambar sampai 8K; huruf tebal, tabel, dan file tidak ikut.
- macOS versi baru bisa bertanya dulu sebelum FalDesk boleh membaca clipboard. Itu belum pernah dilihat di Mac sungguhan.
- Belum ada audio.
- Layar hitam tidak menutupi menu Start, Pencarian, dan pemberitahuan, karena Windows menaruhnya di lapisan yang lebih tinggi;
  itu butuh Windows service. Mouse dan keyboard di host tidak dikunci. Mac belum bisa dihitamkan.
- Monitor yang diputar baru diuji dengan putaran tiruan di GPU Intel, belum dengan monitor yang sungguh diputar.
- Tautan simbolik di dalam folder dilewati saat transfer file. Dari HP hanya file yang bisa dikirim, bukan folder.
- PIN acak tiap kali aplikasi dibuka. Kunci identitas disimpan di `%LOCALAPPDATA%\FalDesk` tanpa enkripsi tambahan, jadi
  siapa pun yang bisa menyalin `viewer.key` dari akun Windows itu bisa memakai login yang tersimpan.
- APK ditandatangani dengan kunci sendiri, tapi pengembangnya belum terdaftar di Google.
- Exe dan dmg belum ditandatangani. Windows memberi peringatan, dan Mac menolak sampai diizinkan di Privacy & Security.
