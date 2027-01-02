# Tanda tangan aplikasi

Supaya FalDesk tidak diperingatkan atau ditolak saat dipasang. Sertifikatnya terikat pada identitas orang atau badan hukum, jadi
harus diurus pemilik proyek. Workflow rilis sudah siap: begitu isian di bawah ada, rilis berikutnya ditandatangani sendiri.

**Yang tidak bisa dijanjikan:** tidak ada sertifikat yang membuat aplikasi pasti lolos dari semua antivirus. Di Windows, aplikasi
yang sudah ditandatangani pun masih bisa diperingatkan beberapa minggu, sampai cukup banyak orang memasangnya. Bedanya, kepercayaan
itu lalu terbawa ke versi berikutnya; tanpa tanda tangan, tiap versi mulai dari nol.

| Sistem | Yang perlu diurus | Biaya | Hasilnya |
|---|---|---|---|
| Windows | SignPath Foundation | Gratis, bila diterima | Nama penerbit tampil; peringatan hilang bertahap |
| Mac | Apple Developer Program | 99 USD per tahun | Terbuka tanpa ditolak |
| Android | Android Developer Console | 25 USD sekali | Tetap bisa dipasang setelah Google mewajibkannya |
| Linux | Tidak ada | - | `.deb` tidak diperiksa seperti ini |

## Windows

[SignPath Foundation](https://signpath.org/) menandatangani proyek open source tanpa biaya, dan penerbit yang tampil adalah
"SignPath Foundation". Mereka yang memutuskan menerima atau tidak, dan meminta proyeknya sudah dikenal. Syaratnya ada di
[halaman ini](https://signpath.org/terms), antara lain lisensi open source (FalDesk memakai MIT), verifikasi dua langkah di
GitHub, dan halaman "Code signing policy" di situs proyek.

1. Daftar lewat **Apply** di signpath.org.
2. Setelah diterima, buat proyek `faldesk` dengan kebijakan `release-signing`, dan sambungkan ke repo GitHub ini. Artefaknya
   berupa zip berisi satu exe: `FalDesk.exe` atau `FalDesk-Win7.exe`.
3. Di GitHub (Settings, Secrets and variables, Actions) isi secret `SIGNPATH_API_TOKEN` dan **variable** `SIGNPATH_ORGANIZATION_ID`.
4. Saat merilis, setujui dua permintaan tanda tangan di SignPath. Workflow menunggu paling lama dua jam.

Bila ditolak: sertifikat OV atas nama sendiri (sekitar 150-300 USD per tahun, dari Sectigo, GlobalSign, atau DigiCert), yang kuncinya
harus di token atau HSM; langkahnya di workflow perlu disesuaikan dengan penjualnya. Jangan membayar lebih untuk EV hanya demi
SmartScreen, karena kelebihannya di sana sudah dihapus Microsoft. Azure Artifact Signing belum melayani Indonesia.

Bila antivirus tertentu salah menandai FalDesk, laporkan berkasnya ke pembuatnya; untuk Microsoft Defender di
[wdsi/filesubmission](https://www.microsoft.com/en-us/wdsi/filesubmission).

## Mac

1. Daftar [Apple Developer Program](https://developer.apple.com/programs/).
2. Buat sertifikat **Developer ID Application**, lalu ekspor beserta kuncinya dari Keychain Access sebagai `.p12`.
3. Di App Store Connect (Users and Access, Integrations) buat kunci API dengan peran Developer, dan unduh `.p8`-nya.
4. Isi secret:

   | Secret | Isi |
   |---|---|
   | `MAC_CERTIFICATE` | berkas `.p12` dalam base64 |
   | `MAC_CERTIFICATE_PASSWORD` | sandi `.p12` itu |
   | `APPLE_API_KEY` | berkas `.p8` dalam base64 |
   | `APPLE_API_KEY_ID`, `APPLE_API_ISSUER` | tertulis di halaman kunci API itu |

Ini juga membuat macOS tidak lagi melupakan izin Perekaman Layar tiap FalDesk diperbarui.

## Android

APK-nya sudah ditandatangani dengan kunci tetap. Yang belum ada adalah pendaftaran pengembangnya. Sejak 30 September 2026 Google
mewajibkannya di Indonesia untuk aplikasi dari toko tertentu, dan unduhan langsung dari situs belum termasuk; perluasannya dijadwalkan 2027
([keterangan Google](https://developer.android.com/developer-verification/guides/faq)).

1. Daftar di [Android Developer Console](https://android.google.com/developerconsole) dengan akun **Full Distribution**, lalu
   verifikasi identitas. Akun Limited gratis, tapi hanya untuk 50 perangkat.
2. Daftarkan nama paket `id.faleh.faldesk` dengan mengunggah APK yang ditandatangani kunci rilis yang sekarang.

Peringatan "sumber tidak dikenal" tetap muncul selama FalDesk tidak dipasang lewat Play Store.

## Memeriksa hasilnya

```powershell
Get-AuthenticodeSignature FalDesk.exe
```

```sh
spctl --assess --type open --context context:primary-signature --verbose FalDesk.dmg
```
