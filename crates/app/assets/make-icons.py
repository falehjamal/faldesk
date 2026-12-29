"""Membuat ikon Windows (icon.ico), Mac (FalDesk.icns), dan logo di jendela dari kedua SVG. Butuh Pillow dan Microsoft Edge.

    python crates/app/assets/make-icons.py
"""
import pathlib, struct, subprocess, tempfile
from io import BytesIO
from PIL import Image

HERE = pathlib.Path(__file__).resolve().parent
EDGE = r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe"


def render(svg):
    with tempfile.TemporaryDirectory(ignore_cleanup_errors=True) as t:
        page, shot = pathlib.Path(t, "p.html"), pathlib.Path(t, "p.png")
        page.write_text(f'<style>body{{margin:0}}svg{{display:block;width:1024px;height:1024px}}</style>{(HERE / svg).read_text()}')
        subprocess.run([EDGE, "--headless", "--disable-gpu", "--hide-scrollbars", "--force-device-scale-factor=1", "--window-size=1024,1024",
                        "--default-background-color=00000000", f"--user-data-dir={t}/profil", f"--screenshot={shot}", page.as_uri()], check=True, capture_output=True)
        return Image.open(BytesIO(shot.read_bytes())).convert("RGBA")


big, small = render("icon.svg"), render("icon-small.svg")
pick = lambda n: (small if n < 32 else big).resize((n, n), Image.LANCZOS)
sizes, entries, body = (16, 20, 24, 32, 40, 48, 64, 96, 128, 256), b"", b""
for n in sizes:
    b = BytesIO()
    if n == 256:
        pick(n).save(b, "PNG", optimize=True)
        data = b.getvalue()
    else:
        # Bitmap biasa: sebagian komponen Windows hanya menerima PNG di ukuran 256.
        pick(n).save(b, "ICO", sizes=[(n, n)], bitmap_format="bmp")
        data = b.getvalue()[22:]
    entries += struct.pack("<BBBBHHII", n % 256, n % 256, 0, 0, 1, 32, len(data), 6 + 16 * len(sizes) + len(body))
    body += data
(HERE / "icon.ico").write_bytes(struct.pack("<HHH", 0, 1, len(sizes)) + entries + body)
(HERE / "icon-128.rgba").write_bytes(pick(128).tobytes())

# Ikon Mac: kotaknya 824 dari 1024 dengan ruang kosong di sekelilingnya, sesuai
# pedoman Apple, supaya sama besar dengan ikon lain di Dock.
mac = Image.new("RGBA", (1024, 1024))
mac.paste(big.crop((16, 16, 1008, 1008)).resize((824, 824), Image.LANCZOS), (100, 100))
mac.save(HERE.parents[2] / "packaging" / "macos" / "FalDesk.icns")
