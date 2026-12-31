#!/bin/bash
# Memasang atau memperbarui server FalDesk di Ubuntu atau Debian, di belakang nginx.
#
#   sudo ./install.sh faldesk.faleh.id [email]
#
# Email dipakai Let's Encrypt untuk memberi tahu bila sertifikat bermasalah.
# Aman dijalankan berulang kali: kunci server dan daftar ID tidak pernah diganti,
# dan situs nginx lain tidak disentuh.
set -euo pipefail
cd "$(dirname "$0")"
domain=${1:-} email=${2:-}
step() { printf '\n== %s\n' "$*"; }
stop() { printf '\nBERHENTI: %s\n' "$*" >&2; exit 1; }

[[ $domain =~ ^[a-z0-9.-]+\.[a-z]+$ ]] || stop "sebutkan domainnya, misalnya: sudo ./install.sh faldesk.faleh.id email@kamu.com"
[ "$(id -u)" = 0 ] || stop "jalankan dengan sudo."
[ "$(uname -m)" = x86_64 ] || stop "server ini $(uname -m); yang tersedia baru x86_64."
command -v apt-get >/dev/null || stop "skrip ini hanya untuk Ubuntu dan Debian."

step "Memeriksa domain dan port"
ip=$(getent ahostsv4 "$domain" | awk 'NR == 1 { print $1 }' || true)
[ -n "$ip" ] || stop "$domain belum mengarah ke mana pun. Buat A record ke IP server ini, tunggu beberapa menit, lalu ulangi."
echo "$domain mengarah ke $ip"
if ! ip -4 -o addr | grep -qwF "$ip"; then
	echo "Catatan: $ip bukan alamat yang terpasang langsung di server ini. Itu wajar bila VPS-nya memakai NAT."
	echo "Bila domainnya lewat proxy Cloudflare, matikan proxy-nya (awan abu-abu), karena UDP tidak bisa lewat sana."
fi
for p in 443 444; do
	who=$(ss -Hlunp "sport = :$p" | grep -v faldesk-server || true)
	[ -z "$who" ] || stop "UDP $p sudah dipakai program lain. Bila itu nginx, matikan HTTP/3 (listen ... quic) dulu.
$who"
done
who=$(ss -Hltnp "sport = :80 or sport = :443" | grep -v nginx || true)
[ -z "$who" ] || stop "TCP 80 atau 443 dipegang program selain nginx.
$who"

step "Memasang nginx dan certbot"
if command -v nginx >/dev/null && command -v certbot >/dev/null && dpkg -s python3-certbot-nginx >/dev/null 2>&1; then
	echo "Sudah ada."
else
	export DEBIAN_FRONTEND=noninteractive
	apt-get update -q
	apt-get install -y -q nginx certbot python3-certbot-nginx curl
fi

if [ -d /etc/nginx/sites-enabled ]; then site=/etc/nginx/sites-available/faldesk; else site=/etc/nginx/conf.d/faldesk.conf; fi
used=$(grep -rlE "server_name[^;]*[[:space:]]${domain//./\\.}[[:space:];]" /etc/nginx/ 2>/dev/null | grep -vE '/faldesk(\.conf)?$' || true)
[ -z "$used" ] || stop "$domain sudah dipakai di konfigurasi nginx lain. Hapus dulu dari berkas ini, lalu ulangi.
$used"

step "Memasang server FalDesk"
id faldesk >/dev/null 2>&1 || useradd --system --home-dir /var/lib/faldesk --no-create-home --shell /usr/sbin/nologin faldesk
install -m 755 faldesk-server /usr/local/bin/faldesk-server
sed "s/__DOMAIN__/$domain/" faldesk.service >/etc/systemd/system/faldesk.service
systemctl daemon-reload
systemctl enable -q faldesk
rm -f /var/lib/faldesk/kode.txt
systemctl restart faldesk
ok=
for _ in $(seq 30); do
	if curl -fs -o /dev/null http://127.0.0.1:3340/ping && [ -s /var/lib/faldesk/kode.txt ]; then ok=1; break; fi
	sleep 0.5
done
[ -n "$ok" ] || { journalctl -u faldesk -n 20 --no-pager >&2; stop "server tidak mau berjalan; sebabnya ada di atas."; }
echo "Berjalan."

step "Mengatur nginx"
install -d /var/www/faldesk
# Kata sandi halaman admin dibuat sekali. Yang disimpan hanya sidiknya, dan sandinya
# acak 24 huruf, jadi berkas ini aman dibaca nginx apa pun nama penggunanya.
admin=
if [ ! -s /etc/nginx/faldesk-admin ]; then
	admin=$(openssl rand -hex 12)
	printf 'admin:%s\n' "$(printf '%s' "$admin" | openssl passwd -apr1 -stdin)" >/etc/nginx/faldesk-admin
	chmod 644 /etc/nginx/faldesk-admin
	echo "Halaman admin: nama pengguna admin, kata sandi $admin"
fi
cp -r web/. /var/www/faldesk/
sed "s/__DOMAIN__/$domain/" nginx.conf >"$site"
[ "$site" = /etc/nginx/conf.d/faldesk.conf ] || ln -sfn "$site" /etc/nginx/sites-enabled/faldesk
if ! nginx -t; then
	rm -f "$site" /etc/nginx/sites-enabled/faldesk
	stop "konfigurasi nginx ditolak; sebabnya ada di atas. Situs FalDesk sudah dilepas lagi, situs lain tetap jalan."
fi
systemctl reload-or-restart nginx

if command -v ufw >/dev/null && ufw status | grep -q '^Status: active'; then
	step "Membuka firewall (ufw)"
	for r in 80/tcp 443/tcp 443/udp 444/udp; do ufw allow "$r" >/dev/null; echo "$r"; done
fi

step "Memasang HTTPS"
if [ -n "$email" ]; then who=(-m "$email" --no-eff-email); else who=(--register-unsafely-without-email); fi
certbot --nginx -d "$domain" --non-interactive --agree-tos --redirect --keep-until-expiring "${who[@]}" ||
	stop "sertifikat gagal dibuat. Pastikan A record sudah benar dan TCP 80 serta 443 terbuka di panel VPS, lalu ulangi."
curl -fsS -o /dev/null "https://$domain/ping" || stop "https://$domain belum menjawab. Periksa firewall di panel VPS, lalu ulangi."

cat <<END

== Selesai
Server berjalan di https://$domain dan menyala sendiri saat VPS dinyalakan ulang.

Buka juga UDP 443 dan UDP 444 bila panel VPS punya firewall sendiri.

Kode server, untuk ditanam di aplikasi:

$(cat /var/lib/faldesk/kode.txt)

Lihat lagi kapan saja:   sudo cat /var/lib/faldesk/kode.txt
Cadangkan kunci ini:     /var/lib/faldesk/server.key dan ids.txt
Bila hilang, semua aplikasi yang sudah dibagikan tidak bisa memakai internet lagi.

Halaman admin:           https://$domain/admin
END
if [ -n "$admin" ]; then
	echo "Nama pengguna:           admin"
	echo "Kata sandi:              $admin"
	echo "Simpan sekarang, karena tidak ditampilkan lagi."
else
	echo "Kata sandinya tetap yang lama. Untuk menggantinya: sudo rm /etc/nginx/faldesk-admin, lalu jalankan skrip ini lagi."
fi
