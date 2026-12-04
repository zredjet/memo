#!/usr/bin/env python3
"""アプリのアイコンを作る（docs/DECISIONS.md D43）。

使い方（リポジトリの直下で）:
    python3 scripts/make-icons.py [--preview <ディレクトリ>]

crates/app/icons/Shitagaki.icns（macOS の .app）と crates/app/icons/shitagaki.ico（Windows の exe）を書き直す。
どちらも生成物だが、ビルドに Python を要らなくするためにリポジトリに入れておく。デザインを変えたら、これを動かして両方を入れ直す。
--preview を付けると、大きさごとの PNG もそこへ書く（見比べるため）。

デザインは「紙と行」（白い紙に文字の行とカーソル）。macOS は藍色の角丸の板に紙を載せ、Windows は紙だけ。
形は角の丸い四角だけなので、外の道具（SVG の描画など）を使わず、ここで直接描く。
- 座標は 1024 × 1024 の升目で書き、大きさごとに縮めて描く（縮めた画像を作らない）。
- 64px 以下では、縁を画素の境目にそろえ、線の太さを 1px 以上にする（小さいアイコンがにじまないように）。
- 縁のなめらかさは、画素の中心から形の縁までの距離で決める（1px の幅でぼかす）。
色はこのアイコンのために選んだ値。Aizome の値は使わない（Aizome の値は crates/app/src/theme/aizome.rs の外に書かない）。
macOS 26 は、角丸の板の形のアイコンを OS の形で切り抜き、縁の光と影を付けて出す（docs/M6-RESULTS.md）。
板の外に影を描くと、形が合わないと見なされるおそれがあるので、板の影は描かない。
"""

import argparse
import math
import struct
import zlib
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
OUT = ROOT / "crates/app/icons"

PLATE_TOP = (0x2A, 0x44, 0x70)
PLATE_BOTTOM = (0x1A, 0x2C, 0x4C)
PAPER = (0xFF, 0xFF, 0xFF)
LINE = (0xC3, 0xC9, 0xD3)
# 小さいアイコンの行。白の上で見えるように濃くする。
LINE_SMALL = (0x9A, 0xA3, 0xB0)
CARET = (0x2F, 0x63, 0xB3)
PAPER_EDGE = (0x7D, 0x87, 0x96)
SHADOW = (0, 0, 0)

# 縁を画素にそろえる大きさの上限。
SNAP_MAX = 64

# macOS の .icns に入れるもの（種類、画素の大きさ）。すべて PNG。
# 等倍の 16 と 32 は入れない（OS が 2 倍のものを縮めて使う）。macOS 26 で確かめたこと（docs/M6-RESULTS.md「4」）:
# - 等倍の 16 と 32 を入れると、その大きさで出すとき（Retina でない画面）だけ、灰色の板の上に縮めて置かれる（形を問わない）。
# - PNG で入れる種類（icp4、icp5）は、ImageIO が正しく読まない（色の乱れた画像になる）。
ICNS_ENTRIES = [
    (b"ic11", 32),  # 16 の 2 倍
    (b"ic12", 64),  # 32 の 2 倍
    (b"ic07", 128),
    (b"ic13", 256),  # 128 の 2 倍
    (b"ic08", 256),
    (b"ic14", 512),  # 256 の 2 倍
    (b"ic09", 512),
    (b"ic10", 1024),  # 512 の 2 倍
]
# Windows の .ico に入れる大きさ。表示の倍率（100〜250%）ごとの小さいアイコンと、エクスプローラーの大きいアイコン（256）。
ICO_SIZES = [16, 20, 24, 32, 40, 48, 64, 256]


class Canvas:
    """RGBA（0〜1 の実数、乗算していないアルファ）の画素の並び。"""

    def __init__(self, size):
        self.size = size
        self.pixels = [[0.0, 0.0, 0.0, 0.0] for _ in range(size * size)]
        self.scale = size / 1024
        self.snap = size <= SNAP_MAX

    def edge(self, value):
        """1024 の升目の座標を、この大きさの画素の座標にする。小さいときは境目にそろえる。"""
        scaled = value * self.scale
        return float(round(scaled)) if self.snap else scaled

    def thickness(self, value):
        """1024 の升目の太さを、この大きさの太さにする。小さいときは 1px 以上の整数にする。"""
        scaled = value * self.scale
        return float(max(1, round(scaled))) if self.snap else scaled

    def blend(self, index, color, alpha):
        if alpha <= 0:
            return
        pixel = self.pixels[index]
        rest = pixel[3] * (1 - alpha)
        out = alpha + rest
        for channel in range(3):
            pixel[channel] = (color[channel] / 255 * alpha + pixel[channel] * rest) / out
        pixel[3] = out

    def rect(self, x0, y0, x1, y1, radius, color, opacity=1.0, soften=0.0, offset=(0.0, 0.0)):
        """角の丸い四角（画素の座標）を塗る。`color` は色か、縦の位置（0〜1）から色を返す関数。
        `soften` を付けると、縁をその幅でぼかす（影）。"""
        ox, oy = offset
        x0, y0, x1, y1 = x0 + ox, y0 + oy, x1 + ox, y1 + oy
        radius = min(radius, (x1 - x0) / 2, (y1 - y0) / 2)
        cx, cy = (x0 + x1) / 2, (y0 + y1) / 2
        hx, hy = (x1 - x0) / 2 - radius, (y1 - y0) / 2 - radius
        reach = soften + 1
        top = max(0, int(math.floor(y0 - reach)))
        bottom = min(self.size, int(math.ceil(y1 + reach)))
        left = max(0, int(math.floor(x0 - reach)))
        right = min(self.size, int(math.ceil(x1 + reach)))
        for y in range(top, bottom):
            py = abs(y + 0.5 - cy) - hy
            fill = color((y + 0.5 - y0) / (y1 - y0)) if callable(color) else color
            for x in range(left, right):
                px = abs(x + 0.5 - cx) - hx
                # 角の丸い四角までの距離（中は負）。
                outside = math.hypot(max(px, 0), max(py, 0))
                distance = outside + min(max(px, py), 0) - radius
                if soften > 0:
                    coverage = 1 - smoothstep(-soften, soften, distance)
                else:
                    coverage = min(max(0.5 - distance, 0.0), 1.0)
                self.blend(y * self.size + x, fill, coverage * opacity)

    def rgba(self, y):
        """1 行分の画素（RGBA、0〜255）。"""
        return [
            [round(min(max(value, 0.0), 1.0) * 255) for value in pixel]
            for pixel in self.pixels[y * self.size : (y + 1) * self.size]
        ]

    def png(self):
        rows = bytearray()
        for y in range(self.size):
            rows.append(0)
            for pixel in self.rgba(y):
                rows.extend(pixel)
        return png(self.size, bytes(rows))

    def dib(self):
        """.ico の中のビットマップ（BITMAPINFOHEADER、32 ビットの BGRA を下の行から、続けて 1 ビットのマスク）。
        マスクは透明な画素で 1。高さはビットマップとマスクを合わせた 2 倍で書く決まり。"""
        size = self.size
        header = struct.pack("<IiiHHIIiiII", 40, size, size * 2, 1, 32, 0, 0, 0, 0, 0, 0)
        colors = bytearray()
        mask = bytearray()
        mask_row = (size + 31) // 32 * 4
        for y in reversed(range(size)):
            bits = bytearray(mask_row)
            for x, (r, g, b, a) in enumerate(self.rgba(y)):
                colors.extend((b, g, r, a))
                if a == 0:
                    bits[x // 8] |= 0x80 >> (x % 8)
            mask.extend(bits)
        return header + bytes(colors) + bytes(mask)


def smoothstep(edge0, edge1, value):
    t = min(max((value - edge0) / (edge1 - edge0), 0.0), 1.0)
    return t * t * (3 - 2 * t)


def gradient(top, bottom):
    return lambda t: tuple(a + (b - a) * min(max(t, 0.0), 1.0) for a, b in zip(top, bottom))


def png(size, rows):
    def chunk(kind, data):
        body = kind + data
        return struct.pack(">I", len(data)) + body + struct.pack(">I", zlib.crc32(body))

    header = struct.pack(">IIBBBBB", size, size, 8, 6, 0, 0, 0)  # 8 ビット、RGBA
    return (
        b"\x89PNG\r\n\x1a\n"
        + chunk(b"IHDR", header)
        + chunk(b"IDAT", zlib.compress(rows, 9))
        + chunk(b"IEND", b"")
    )


def lines(canvas, x, top, step, widths, height, color):
    """紙の上の文字の行。最後の行の終わりの位置を返す。"""
    end = 0.0
    for index, width in enumerate(widths):
        y0 = canvas.edge(top + step * index)
        y1 = y0 + canvas.thickness(height)
        x0 = canvas.edge(x)
        x1 = canvas.edge(x + width)
        canvas.rect(x0, y0, x1, y1, (y1 - y0) / 2, color)
        end = x1
    return end


def macos(size):
    """macOS: 藍色の角丸の板に、影の付いた紙。"""
    canvas = Canvas(size)
    e = canvas.edge
    # 板。1024 の升目で 824 × 824（macOS のアイコンの決まりの大きさ）。小さいときも画素にそろえない。
    # macOS 26 は板の形を OS の形と比べて、合わなければ灰色の板の上に縮めて置くので、どの大きさでも同じ形のまま縮める。
    s = canvas.scale
    canvas.rect(100 * s, 100 * s, 924 * s, 924 * s, 185 * s, gradient(PLATE_TOP, PLATE_BOTTOM))
    paper = (e(272), e(212), e(752), e(812))
    if not canvas.snap:
        canvas.rect(*paper, 40 * canvas.scale, SHADOW, 0.28, soften=24 * canvas.scale, offset=(0, 10 * canvas.scale))
    canvas.rect(*paper, 40 * canvas.scale, PAPER)
    small = size <= 32
    # 小さいときは行を 3 本にして、間を空ける。
    if small:
        end = lines(canvas, 340, 330, 130, [344, 276, 150], 40, LINE_SMALL)
        caret_top, caret_height = 540, 150
    else:
        end = lines(canvas, 340, 320, 94, [344, 276, 320, 150], 34, LINE)
        caret_top, caret_height = 580, 80
    caret_x = end + canvas.thickness(24)
    canvas.rect(caret_x, e(caret_top), caret_x + canvas.thickness(26), e(caret_top + caret_height), 0, CARET)
    return canvas


def windows(size):
    """Windows: 縁取りのある紙だけ（エクスプローラーとタスクバーのアイコンは板を持たないものが多い）。"""
    canvas = Canvas(size)
    e = canvas.edge
    border = canvas.thickness(28)
    x0, y0, x1, y1 = e(176), e(72), e(848), e(952)
    radius = 60 * canvas.scale
    canvas.rect(x0, y0, x1, y1, radius, PAPER_EDGE)
    canvas.rect(x0 + border, y0 + border, x1 - border, y1 - border, max(radius - border, 0), PAPER)
    small = size <= 24
    if small:
        end = lines(canvas, 300, 250, 210, [420, 340, 160], 70, LINE_SMALL)
        caret_top, caret_height = 640, 160
    else:
        end = lines(canvas, 276, 230, 150, [472, 380, 440, 200], 56, LINE)
        caret_top, caret_height = 652, 112
    caret_x = end + canvas.thickness(36)
    canvas.rect(caret_x, e(caret_top), caret_x + canvas.thickness(44), e(caret_top + caret_height), 0, CARET)
    return canvas


def icns(entries):
    body = b"".join(kind + struct.pack(">I", len(data) + 8) + data for kind, data in entries)
    return b"icns" + struct.pack(">I", len(body) + 8) + body


def ico(images):
    """.ico。`images` は（大きさ、画像のバイト列）の並び。"""
    header = struct.pack("<HHH", 0, 1, len(images))
    offset = len(header) + 16 * len(images)
    entries = b""
    for size, data in images:
        # 幅と高さの 0 は 256 を表す。
        side = 0 if size >= 256 else size
        entries += struct.pack("<BBBBHHII", side, side, 0, 0, 1, 32, len(data), offset)
        offset += len(data)
    return header + entries + b"".join(data for _, data in images)


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--preview", type=Path, help="大きさごとの PNG を書くディレクトリ")
    args = parser.parse_args()

    mac = {}
    for _, size in ICNS_ENTRIES:
        if size not in mac:
            mac[size] = macos(size).png()
    # 256 は PNG、それより小さいものはビットマップで入れる（Windows のアイコンの慣習。古い読み方でも読める）。
    win = {}
    for size in ICO_SIZES:
        canvas = windows(size)
        win[size] = (canvas.png() if size >= 256 else canvas.dib(), canvas.png())

    OUT.mkdir(parents=True, exist_ok=True)
    (OUT / "Shitagaki.icns").write_bytes(icns([(kind, mac[size]) for kind, size in ICNS_ENTRIES]))
    (OUT / "shitagaki.ico").write_bytes(ico([(size, win[size][0]) for size in ICO_SIZES]))
    print((OUT / "Shitagaki.icns").relative_to(ROOT).as_posix())
    print((OUT / "shitagaki.ico").relative_to(ROOT).as_posix())

    if args.preview:
        args.preview.mkdir(parents=True, exist_ok=True)
        for size, data in mac.items():
            (args.preview / f"macos-{size}.png").write_bytes(data)
        for size, (_, preview) in win.items():
            (args.preview / f"windows-{size}.png").write_bytes(preview)


if __name__ == "__main__":
    main()
