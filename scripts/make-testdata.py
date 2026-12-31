#!/usr/bin/env python3
"""計測用のテキストファイルを作る（docs/PLAN.md M0「テスト用のファイル」）。

    python3 scripts/make-testdata.py <出力先ディレクトリ>

作るもの（UTF-8、改行 LF、毎回同じ内容）:

    1mb.txt              1 MiB 前後
    10mb.txt             10 MiB 前後
    small/01.txt〜20.txt  2 KB 弱（17 行）を 20 個

1 行は 100〜121 バイト（平均 112 バイト）で、行番号、漢字・かな・カタカナ・全角記号、英数字が混ざる。
行ごとに文面を変えるのは、同じ行ばかりだと整形のコストが実際より軽く見えるため。
"""

import sys
from pathlib import Path

# 4 種類の文面を順に使う。どれも行番号と合わせて 100 バイト前後になる。
PHRASES = [
    "自動保存とタブ復元の確認用の行です。The quick brown fox jumps over 42 lazy dogs.",
    "メモ帳の本文：ひらがな、カタカナ、漢字（藍・墨）を含む。Lorem ipsum dolor sit amet.",
    "改行コードは LF、文字コードは UTF-8。省メモリで軽快に動くことを確認する 0123456789",
    "見えている行だけを整形する。cosmic-text + softbuffer + winit / Rust 1.x build #7",
]


def lines():
    number = 1
    while True:
        yield f"{number:06d} {PHRASES[number % len(PHRASES)]}\n".encode()
        number += 1


def write(path: Path, size: int) -> None:
    written = 0
    with path.open("wb") as out:
        for line in lines():
            if written + len(line) > size:
                break
            out.write(line)
            written += len(line)
    print(f"{path}: {written} bytes")


def main() -> int:
    if len(sys.argv) != 2:
        print(__doc__, file=sys.stderr)
        return 2
    root = Path(sys.argv[1])
    (root / "small").mkdir(parents=True, exist_ok=True)
    write(root / "1mb.txt", 1 << 20)
    write(root / "10mb.txt", 10 << 20)
    for index in range(1, 21):
        write(root / "small" / f"{index:02d}.txt", 2000)
    return 0


if __name__ == "__main__":
    sys.exit(main())
