# Pengembangan

Cara membuild ada di [README](../README.md#build-dari-kode).

## Cara kerja

| Crate | Isi |
|---|---|
| `crates/proto` | Pesan, pemecahan frame, kirim ulang, laju, kualitas. Logika murni tanpa I/O, jadi mudah diuji. |
| `crates/media` | Yang bergantung pada sistem. Windows: capture DXGI, H.264 di GPU, tampilan D3D11, input. Mac, di `mac/`: ScreenCaptureKit, encoder VideoToolbox, input CGEvent, serta jendela dan decode lewat AVFoundation. Android: `android.rs`, decode lewat MediaCodec. Linux dan Windows 7: video di CPU lewat OpenH264 di `soft/`, dengan tangkapan, jendela, dan input masing-masing di `linux/` (X11, serta Wayland lewat `portal.rs` dan `pipe.rs`) dan `win7/` (GDI). |
| `crates/net` | QUIC lewat `iroh`, penemuan mDNS, pencarian ID, pairing PIN, dan peniru jaringan buruk. |
| `crates/server` | Server internet: relay dan daftar ID. Tidak bergantung pada Windows. |
| `crates/app` | Host, viewer, dan aplikasinya: `core.rs` menggerakkan, `ui/` menggambar dengan `egui`, `cli.rs` baris perintah. `service.rs` dan `agent.rs` untuk layar kunci dan layar login. |
| `crates/android` | Jembatan JNI antara inti dan aplikasi Kotlin di `android/`. |

Keputusan yang tidak terlihat langsung dari kodenya:

- **Ketajaman didahulukan, fps mengalah.** QP dipilih sendiri per frame (`quality.rs`). Pengatur bitrate bawaan
  encoder membuat teks buram beberapa detik di bandwidth rendah.
- **Di bawah 5 Mbps, layar diam ditajamkan per pita** (`pipeline.rs`, hanya di Windows 10 dan 11). Tiap pita langsung tajam, bukan seluruh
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
- **Pembaruan dibaca dari `versi.json` di rilis terbaru** (`update.rs`), saat dibuka lalu tiap jam. Unduhan hanya
  dipasang bila ukuran dan SHA-256-nya cocok. Versinya diperiksa lagi tepat sebelum mengunduh (`newest`): sampai 0.7.0 tawaran yang ditunda
  berhari-hari tetap memasang versi lama itu, walau yang lebih baru sudah terbit. Windows memakai pemasang yang sama dengan pemasangan biasa, Mac menukar
  paket aplikasinya (`mac.rs`), dan Android menyerahkannya ke pemasang sistem. Kepercayaannya sama dengan unduhan
  pertama: HTTPS ke GitHub.
- **File hanya memakai sisa jaringan** (`Spare` di `rate.rs`). Ia mundur di antrean 15 ms, sebelum video terganggu, dan
  menunggu selama masih ada video yang antre di host. Di jaringan yang penuh oleh video, file tetap maju sekitar 20 KB
  per detik.
- **File bisa didahulukan** (`ToHost::Rush`, `rush` di `Spare`). File lalu baru mundur di antrean 40 ms, tidak menunggu video, dan
  host membatasi videonya 0,5 sampai 1,5 Mbps selama ada file yang keluar (kurang dari itu di jaringan lambat; lihat `RUSH_FLOOR`, yang lebih besar di Mac). Ambang 40 ms sama dengan ambang `RateController`, jadi video yang
  mengalah lebih dulu. Laju video sebelumnya diingat, supaya layar langsung tajam lagi sesudahnya. Pilihannya milik viewer, hidup
  selama sesi, dan dikirim ulang setelah menyambung ulang.
- **Dialog versi baru memunculkan jendelanya sendiri**, sekali untuk tiap versi dan tidak di tengah sesi, karena FalDesk bisa
  berhari-hari hanya di baki. Yang memilih tidak ditawari lagi tetap melihat tombolnya di jendela utama.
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
- **Windows 7 punya exe sendiri** (`packaging/win7/build.sh`, cfg `soft`). Desktop Duplication, `MFCreateDXGIDeviceManager`, dan
  video Direct3D 11 baru ada sejak Windows 8, jadi semuanya harus lewat CPU. Pustaka standar Rust-nya juga harus dari target
  `win7`, yang hanya dirawat sukarela (tier 3). Digabung ke satu exe berarti pengguna Windows 10 dan 11 ikut menanggung
  ukuran dan risikonya.
- **Impor exe Windows 7 diperiksa terhadap daftar** (`packaging/win7/impor.txt`), karena satu fungsi yang tidak dikenal
  membuat Windows menolak membuka exe-nya. Yang baru di Windows 10 dicari saat berjalan (`dpi.rs`), dan `combase.dll` dialihkan
  ke `ole32.dll` (`win7/older.rs`).
- **Encoder CPU memakai QP per frame yang sama dengan GPU** (`soft/pipeline.rs`), tanpa penajaman per pita, karena decoder
  bayangannya akan memakai CPU juga. fps-nya dibatasi supaya encoder memakai paling banyak 60% waktu satu alur.
- **Layar diam diubah setitik sebelum ditajamkan di CPU** (`nudge`). OpenH264 melewati blok yang sama persis dengan frame
  sebelumnya walau masih buram, jadi tanpa itu halaman yang pertama kali dikirim buram tidak pernah menajam.
- **Windows 7 tidak mengabarkan perubahan layar**, jadi layarnya diambil 30 kali per detik dan dibandingkan, lalu 15 kali
  setelah diam dua detik. Di Linux server X yang mengabarkannya (DAMAGE), jadi layar diam tidak memakai CPU.
- **Jendela di Linux selalu X11**, di Wayland lewat XWayland. Satu jalan untuk semua desktop, dan jendela sesi mendapat kode
  tombol fisik.
- **Layar Wayland dilihat dan digerakkan lewat portal** (`linux/portal.rs`), karena hanya itu yang sama di GNOME dan KDE.
  Gambarnya lewat PipeWire (`linux/pipe.rs`), yang dimuat saat berjalan: tanpa berkas header saat dibangun, dan FalDesk tetap
  bisa dibuka di Linux tanpa PipeWire. Yang diminta memori biasa, bukan DMA-BUF, karena encoder-nya di CPU.
- **Izin Wayland diminta sekali**, di `wayland.txt`, berupa kode pemulihan yang diganti portal tiap kali dipakai. FalDesk mendaftar
  sebagai `faldesk`, jadi izinnya tetap dikenal dari mana pun ia dibuka; itu butuh `faldesk.desktop` terpasang. Desktop yang tidak
  bisa mengingat izin ditahan sesinya selama FalDesk terbuka.
- **`WAYLAND_DISPLAY` dihapus saat FalDesk dibuka** (`init_process`), karena bila ada, OpenGL memilih Wayland dan menolak jendela X11-nya.
- **Input Wayland dikirim satu per satu**, masing-masing menunggu jawaban (1-3 ms), di thread sendiri. Portal mengerjakan tiap
  panggilan di thread berbeda; bila dikirim beruntun, klik dan ketikan tertukar urutannya.
- **Sesi Wayland yang lama ditutup bergantian dengan pembukaan yang baru** (`GONE`). Saat satu koneksi putus, portal mengunci semua
  sesi; bila tepat saat itu ia sedang menyiapkan aliran gambar, keduanya saling menunggu sampai 25 detik, di GNOME maupun KDE. Itu
  terjadi setiap kali tamu baru datang saat yang lama pergi. Ada tesnya.
- **Satu takik roda dikirim sebagai 10 di KDE** (`raw_wheel`). Portal KDE sampai Plasma 6.8 meneruskan hitungan takik sebagai jarak,
  jadi tanpa ini rodanya nyaris tidak bergerak. Kode KDE sesudahnya sudah benar, maka versi KWin diperiksa.
- **Saat sesi Wayland dibuka, kursor digeser satu piksel ke kanan** dan tombol kosong ditekan. Itu menyalakan layar yang padam dan
  memunculkan mouse serta keyboard di komputer yang tidak punya keduanya. Kembali ke kiri bisa mengenai sudut yang membuka ikhtisar
  GNOME.
- **Paket Linux berupa `.deb`**, dibuat di Ubuntu 22.04 supaya glibc-nya cukup tua. Dibanding AppImage, ia bisa dipasang dengan
  klik dua kali, membawa menu dan ikonnya, dan memasang sendiri yang dibutuhkannya. Pembaruannya lewat `pkexec apt-get`.
- **Huruf yang tidak ada di tata letak keyboard Linux** dipinjamkan tombol kosong (`Letters` di `linux/input.rs`), lalu
  dikembalikan saat sesinya selesai.
- **Di Linux menutup jendela menghentikan FalDesk**, setelah bertanya, karena belum ada ikon baki untuk membukanya lagi.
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
- **Beberapa tamu berbagi satu tangkapan layar, tapi tidak encoder-nya** (`stage` di `host.rs`). Windows hanya mengizinkan satu
  Desktop Duplication per monitor di satu proses. Encoder bersama berarti tamu dengan jaringan terburuk menentukan gambar semua
  orang. Tidak ada thread tangkap sendiri: siapa pun yang lebih dulu butuh gambar yang menangkapnya, jadi sesi tunggal tidak berubah.
  Di Mac, Linux, dan Windows 7 tiap tamu menangkap sendiri.
- **Jendela QUIC dihitung dari jumlah jatah semua sesi** (`Pool` di `cc.rs`), karena `iroh` tidak memberi tahu sambungan mana yang
  sedang dihitung. Jendela itu hanya batas atas; laju tiap sesi tetap diatur `RateController` miliknya.
- **Server hanya diberi tahu tamu pertama**, karena yang dihitungnya PC yang diremote, bukan jumlah orangnya.
- **Password permanen diolah Argon2 dengan kunci publik host sebagai garam** (`stretch` di `pair.rs`), lalu dipakai SPAKE2 seperti PIN.
  Yang disimpan di `password.txt` hanya hasilnya. Hasil itu cukup untuk masuk ke PC itu, seperti `viewer.key`, tapi tidak
  membocorkan password yang mungkin dipakai di tempat lain.
- **Alamat IP dijawab di port UDP 47470** (`knock.rs`), karena QUIC `iroh` harus tahu kunci tujuannya dulu dan portnya berganti-ganti.
  Jawabannya tidak dipercaya: PC palsu gagal di PIN, password, atau login tersimpan. Pertanyaannya selalu lebih panjang dari
  jawabannya, supaya portnya tidak bisa dipakai membanjiri orang lain.
- **Relay juga menerima CA yang dipasang di sistem** (`server_code.rs`), karena VPN dan firewall kantor sering membuka HTTPS. Yang
  terbaca di sana hanya lalu lintas yang sudah terenkripsi sampai ujung. Unduhan pembaruan tetap hanya mempercayai CA publik.
- **PIN tidak pernah dikirim** (SPAKE2). Lima tebakan salah mengunci pairing, makin lama tiap kali.
- **Login tersimpan bukan kata sandi** (`trust.rs`). Host mencatat kunci publik viewer, yang kepemilikannya sudah
  dibuktikan TLS di setiap sambungan. Viewer mencatat kunci publik host, jadi PC lain dengan nama atau ID yang sama
  tidak bisa menyamar.
- **Izin sekali pakai bertahan 5 menit setelah jaringan putus**, supaya gangguan sebentar tidak bertanya lagi. Viewer yang
  pamit atau diputuskan langsung kehilangan izinnya.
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
- **Di layar login pembantu yang menerima koneksi**, dengan identitas pengguna yang menyalakannya, hanya untuk login tersimpan dan
  password permanen, tanpa file atau clipboard. Begitu FalDesk pengguna berjalan, pembantu pamit dan viewer menyambung ulang sendiri. Bila sudah ada yang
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

Jalur video CPU (Windows 7 dan Linux) bisa dites di Windows 10 atau 11, dengan `nasm` terpasang:

```powershell
cargo test -p rf-media -p faldesk --lib --test cpu --features rf-media/win7,faldesk/win7 --target-dir target/win7-uji
```

Layar Wayland dites di desktop sungguhan, atau di `gnome-shell --headless --virtual-monitor 1920x1080` dengan PipeWire, WirePlumber, dan
portalnya berjalan. Untuk KDE `kwin_wayland --virtual --xwayland`, yang hanya mau membagi layar bila ada kartu grafis; `modprobe vgem`
memberi yang tiruan. Yang pertama kali harus dijawab orang; sesudah itu izinnya diingat di berkas `RF_KEEP`. Tes ini tidak ada di CI.

```bash
RF_KEEP=~/izin-uji.txt cargo test -p rf-media --test wayland -- --ignored --nocapture --test-threads 1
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
diganti dengan `FALDESK_DOWNLOADS`. `--both` menjalankan kedua arah sekaligus, dan `--rush` mendahulukan filenya. `--guests 2` menambah dua tamu yang
ikut menonton lewat jaringan serupa.

Potret semua keadaan antarmuka dengan data contoh, hanya di build pengembangan:

```powershell
$env:RF_SHOTS = "folder"; cargo run -p faldesk --bin FalDesk
cargo run -p faldesk --bin FalDesk -- --setup
```

Kode Mac bisa diperiksa dari Windows, tanpa hasil yang bisa dijalankan, dengan
`bash packaging/macos/check-from-windows.sh` di Git Bash.

## Hasil ukur

Versi rilis (`FalDesk.exe` 17,7 MB), Intel UHD 620 dengan daya baterai, 1920x1080. Isinya halaman teks yang digulir terus, lalu diam.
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

Mengambil file dari host, biasa dan didahulukan (`--rush`, versi 0.7.1):

| Jaringan | Biasa | Didahulukan |
|---|---|---|
| 8 Mbps, 1% paket hilang, 5 MB | 10-14 detik, 54 fps | 6,6 detik, 30 fps |
| 50 Mbps, RTT 80 ms, 20 MB | 7,0 detik, 50 fps | 6,1 detik, 28 fps |
| 1,5 Mbps, RTT 40 ms, 1 MB | lebih dari 20 detik, 25 fps | 10 detik, 13 fps |
| Satu PC, tanpa batas, 300 MB | 6,7 detik, 59 fps | 6,3 detik, 41 fps |

Yang terakhir dibatasi prosesor, bukan jaringan. Selama didahulukan, delay layar p95 naik sampai 140-255 ms di tiga jaringan pertama.

Beberapa tamu sekaligus, semuanya menonton layar yang bergulir di satu PC tanpa batas jaringan (`--guests`, versi 0.7.1):

| Tamu | Gulir di tamu pertama | Delay (median) | Tambahan RAM |
|---|---|---|---|
| 1 | 57 fps | 14 ms | - |
| 2 | 56 fps | 13 ms | 116 MB |
| 3 | 59 fps | 12 ms | 228 MB |
| 5 | 50 fps | 22 ms | 455 MB |

Tambahan RAM-nya termasuk sisi penontonnya, yang berjalan di proses yang sama. CPU naik sekitar setengahnya untuk tiap tamu.

### Di CPU (Linux dan Windows 7)

Prosesor i7-8665U, 1920x1080, halaman teks yang sama tapi hurufnya berbeda, jadi angkanya tidak bisa dibandingkan langsung
dengan tabel di atas. Encode satu frame sekitar 13 ms.

| Sistem | Jaringan | Gulir | Delay (median) | Tajam saat diam |
|---|---|---|---|---|
| Linux di WSL | LAN | 48 fps | 19 ms | 40 dB |
| Linux di WSL | 8 Mbps, 5% paket hilang | 43 fps | 26 ms | 40 dB |
| Versi Windows 7 di Windows 11 | LAN | 36 fps | 28 ms | 40 dB |
| Versi Windows 7 di Windows 11 | 8 Mbps, 5% paket hilang | 32 fps | 36 ms | 40 dB |
| Versi Windows 7 di Windows 11 | 1,5 Mbps, RTT 40 ms, 1% hilang | 25 fps | 88 ms | 40 dB |

`FalDesk-Win7.exe` 17,9 MB, `faldesk` untuk Linux 21,6 MB, dan `FalDesk.deb` 7,1 MB. Saat jendelanya terbuka tanpa sesi, RAM-nya sekitar 42 MB dengan
OpenGL di CPU.

Menangkap layar Wayland, GNOME 50 di WSL yang sama dengan OpenGL di CPU: terbuka dalam 0,15 detik, sampai 43 gambar per detik, dan
saat layarnya diam tidak ada gambar yang dikirim dengan CPU sekitar 0,4%. RAM host (private) 2 MB saat menunggu, sekitar 130 MB selama
sesi, dan 5 MB sesudahnya. Di KDE Plasma 6.6 angkanya serupa: terbuka dalam 0,13 detik dan 36 gambar per detik. Tamu baru yang datang
tepat saat yang lama pergi melihat layar dalam 0,06-0,15 detik di keduanya.

## Batasan saat ini

- Versi Windows 7 belum pernah dijalankan di Windows 7, 8, atau 8.1. Yang sudah: jalur videonya lolos tes di Windows 11, dan
  semua fungsi yang diimpornya ada di Windows 7 menurut keterangan Microsoft.
- Di Windows 7 layar kunci, UAC, layar login, dan layar hitam tidak bisa dikendalikan. Kartu grafis tanpa OpenGL 2.0, misalnya di
  mesin virtual tanpa driver, tidak bisa menampilkan jendela utamanya.
- Di X11, layarnya harus memakai warna 24 bit.
- Di Wayland yang bisa dikendalikan hanya desktop dengan portal `RemoteDesktop`: GNOME, KDE Plasma, dan menurut keterangannya COSMIC.
  Sway dan desktop wlroots lain, serta Hyprland, hanya bisa membagi layar, jadi di sana host menolak.
- GNOME menghentikan semua akses jarak jauh selama layarnya terkunci. Sesinya menyambung sendiri setelah dibuka. Layar login tidak
  pernah bisa.
- Di Wayland hanya satu monitor, yang dipilih di dialog izinnya. Bila monitor itu tidak ada lagi, desktopnya bertanya ulang.
- GNOME Wayland tidak mengetik huruf yang tidak ada di tata letak keyboard host, misalnya é atau emoji dari HP.
- KDE Wayland yang dikendalikan belum berbagi clipboard: KWin hanya meneruskannya ke aplikasi X11 yang sedang dipakai. Jalannya
  portal `Clipboard`, yang belum dipakai.
- Wayland baru diuji di GNOME 50 (`gnome-shell --headless`) dan KDE Plasma 6.6 (`kwin_wayland --virtual`), keduanya tanpa monitor di
  WSL. Komputer sungguhan, skala pecahan, monitor yang diputar, kunci layar KDE, serta GNOME dan Plasma versi lain belum diuji.
- Di Linux belum ada ikon baki, mulai otomatis, layar hitam, dan seret file ke jendela sesi. Gulir halus dari touchpad dibulatkan
  ke takik roda.
- Linux hanya untuk prosesor x86-64, dan paketnya hanya untuk keluarga Debian.
- OpenH264 dikompilasi dari sumber, jadi lisensi paten H.264 yang ditanggung Cisco untuk berkas buatannya tidak ikut berlaku.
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
- File yang didahulukan baru diukur dengan jaringan tiruan di satu PC, belum di WiFi atau internet sungguhan. Pilihannya di menu Mac,
  Linux, dan Android belum dicoba di perangkatnya.
- Paling banyak lima tamu sekaligus. Di Wayland, Mac, dan Windows 7 lebih dari satu tamu belum pernah dicoba.
- Dua orang yang mengendalikan bersamaan berebut kursor yang sama; belum ada penunjuk siapa yang sedang memakainya.
- Di layar kunci, tombol yang ditahan seorang tamu ikut dilepas saat tamu lain pergi, karena pembantunya hanya satu.
- Menyambung lewat alamat IP hanya untuk IPv4, dan host harus versi 0.7.1 ke atas. Bila dua pengguna Windows membuka FalDesk di satu PC,
  hanya yang pertama yang menjawab.
- VPN yang hanya mengizinkan internet lewat proxy HTTP belum didukung, dan pembaruan tidak bisa diunduh di balik VPN yang membuka HTTPS.
- Exe dan dmg belum ditandatangani; lihat [tanda-tangan.md](tanda-tangan.md). Windows memberi peringatan, dan Mac menolak sampai diizinkan di Privacy & Security.
