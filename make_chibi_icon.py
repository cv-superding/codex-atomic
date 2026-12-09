from pathlib import Path
from PIL import Image, ImageDraw
import base64, io

root = Path(__file__).parent
src = root / "Transform_the_provided_charact_2026-12-09T07-17-45.png"

img = Image.open(src).convert("RGBA")
print("source size:", img.size)

# Remove the bottom-right AI watermark strip: crop bottom 80px, keep a centered square.
w, h = img.size
crop_h = h - 80
side = min(w, crop_h)
left = (w - side) // 2
top = (crop_h - side) // 2
img = img.crop((left, top, left + side, top + side)).resize((1024, 1024), Image.LANCZOS)

# Save clean full-size PNG
img.save(root / "icon-chibi.png")

# Rounded-square icon (transparent outside), 1024 master then downscale
def rounded(im, size, radius_ratio=0.22):
    im = im.resize((size, size), Image.LANCZOS)
    mask = Image.new("L", (size, size), 0)
    d = ImageDraw.Draw(mask)
    r = int(size * radius_ratio)
    d.rounded_rectangle([0, 0, size - 1, size - 1], radius=r, fill=255)
    out = Image.new("RGBA", (size, size), (0, 0, 0, 0))
    out.paste(im, (0, 0), mask)
    return out

master = rounded(img, 1024)
master.save(root / "icon-chibi-rounded.png")

# ICO with multiple sizes
master.save(root / "icon.ico", sizes=[(256, 256), (128, 128), (64, 64), (48, 48), (32, 32), (16, 16)])

# Small PNG for data URI (256px keeps exe reasonable)
small = rounded(img, 256)
buf = io.BytesIO()
small.save(buf, format="PNG", optimize=True)
png_bytes = buf.getvalue()
uri = "data:image/png;base64," + base64.b64encode(png_bytes).decode()
(root / "icon_datauri.txt").write_text(uri, encoding="utf-8")
print("icon-chibi.png / icon-chibi-rounded.png / icon.ico / icon_datauri.txt written")
print("data uri length:", len(uri), "png bytes:", len(png_bytes))
