#!/usr/bin/env python3
"""Linux の仮想ディスプレイ（Xvfb）上のウィンドウへ、マウスとキーの操作を送る。

画面を人が操作できない環境で、タブのクリックや文字入力を確かめるための道具。
macOS / Windows では使えない。libX11 と libXtst が要る。IME は確かめられない。

  xvfb-run -a -s "-screen 0 1280x800x24" bash -c '
    target/debug/shitagaki a.txt b.txt &
    sleep 2
    scripts/xvfb-input.py move 270 18  click 270 18  type "hello"  key shift+Home
    import -window root shot.png
    kill %1'

コマンド（左から順に実行する。座標はディスプレイの左上から）:
  move X Y            マウスを動かす
  click X Y           左クリック。クリックしたウィンドウにキーボードのフォーカスも移す
  drag X1 Y1 X2 Y2    左ボタンを押したまま動かす
  wheel N             ホイール。正で下、負で上へ N 目盛り
  type TEXT           英小文字・数字・空白・ピリオドを打つ
  key [MOD+...]NAME   キーを 1 回押す。NAME は X のキー名（Return, BackSpace, Home, Next, a ...）、
                      MOD は shift / ctrl / alt
  sleep SECONDS       待つ

ウィンドウマネージャが無い Xvfb では、誰もフォーカスを移してくれない。キーを送る前に click をすること。
"""

import ctypes
import ctypes.util
import sys
import time

x11 = ctypes.CDLL(ctypes.util.find_library("X11"))
xtst = ctypes.CDLL(ctypes.util.find_library("Xtst"))
x11.XOpenDisplay.restype = ctypes.c_void_p
x11.XOpenDisplay.argtypes = [ctypes.c_char_p]
x11.XStringToKeysym.restype = ctypes.c_ulong
x11.XStringToKeysym.argtypes = [ctypes.c_char_p]
x11.XKeysymToKeycode.restype = ctypes.c_ubyte
x11.XKeysymToKeycode.argtypes = [ctypes.c_void_p, ctypes.c_ulong]
x11.XFlush.argtypes = [ctypes.c_void_p]
x11.XSync.argtypes = [ctypes.c_void_p, ctypes.c_int]
x11.XDefaultRootWindow.restype = ctypes.c_ulong
x11.XDefaultRootWindow.argtypes = [ctypes.c_void_p]
x11.XQueryPointer.argtypes = [
    ctypes.c_void_p,
    ctypes.c_ulong,
    ctypes.POINTER(ctypes.c_ulong),
    ctypes.POINTER(ctypes.c_ulong),
    ctypes.POINTER(ctypes.c_int),
    ctypes.POINTER(ctypes.c_int),
    ctypes.POINTER(ctypes.c_int),
    ctypes.POINTER(ctypes.c_int),
    ctypes.POINTER(ctypes.c_uint),
]
x11.XSetInputFocus.argtypes = [ctypes.c_void_p, ctypes.c_ulong, ctypes.c_int, ctypes.c_ulong]
xtst.XTestFakeMotionEvent.argtypes = [ctypes.c_void_p, ctypes.c_int, ctypes.c_int, ctypes.c_int, ctypes.c_ulong]
xtst.XTestFakeButtonEvent.argtypes = [ctypes.c_void_p, ctypes.c_uint, ctypes.c_int, ctypes.c_ulong]
xtst.XTestFakeKeyEvent.argtypes = [ctypes.c_void_p, ctypes.c_uint, ctypes.c_int, ctypes.c_ulong]

MODIFIERS = {"shift": "Shift_L", "ctrl": "Control_L", "alt": "Alt_L"}
TYPED = {" ": "space", ".": "period"}
PAUSE = 0.05

display = x11.XOpenDisplay(None)
if not display:
    sys.exit("ディスプレイに接続できません（DISPLAY を確認。xvfb-run の中で実行する）")


def settle():
    x11.XSync(display, 0)
    time.sleep(PAUSE)


def move(x, y):
    xtst.XTestFakeMotionEvent(display, -1, int(x), int(y), 0)
    settle()


def button(number, pressed):
    xtst.XTestFakeButtonEvent(display, number, 1 if pressed else 0, 0)
    settle()


def focus_window_under_pointer():
    """ウィンドウマネージャの代わりに、マウスの下のウィンドウへフォーカスを移す。"""
    root = x11.XDefaultRootWindow(display)
    child, ignored = ctypes.c_ulong(), ctypes.c_ulong()
    position = [ctypes.c_int() for _ in range(4)]
    mask = ctypes.c_uint()
    x11.XQueryPointer(
        display,
        root,
        ctypes.byref(ignored),
        ctypes.byref(child),
        *[ctypes.byref(value) for value in position],
        ctypes.byref(mask),
    )
    if child.value:
        revert_to_pointer_root = 1
        x11.XSetInputFocus(display, child.value, revert_to_pointer_root, 0)
        settle()


def keycode(name):
    keysym = x11.XStringToKeysym(name.encode())
    code = x11.XKeysymToKeycode(display, keysym) if keysym else 0
    if not code:
        sys.exit(f"キー名が分かりません: {name}")
    return code


def press(name, modifiers=()):
    codes = [keycode(MODIFIERS[m]) for m in modifiers]
    for code in codes:
        xtst.XTestFakeKeyEvent(display, code, 1, 0)
    main = keycode(name)
    xtst.XTestFakeKeyEvent(display, main, 1, 0)
    xtst.XTestFakeKeyEvent(display, main, 0, 0)
    for code in reversed(codes):
        xtst.XTestFakeKeyEvent(display, code, 0, 0)
    settle()


def main(args):
    args = list(args)

    def take(count):
        if len(args) < count:
            sys.exit("引数が足りません")
        values = args[:count]
        del args[:count]
        return values

    while args:
        command = args.pop(0)
        if command == "move":
            move(*take(2))
        elif command == "click":
            move(*take(2))
            button(1, True)
            button(1, False)
            focus_window_under_pointer()
        elif command == "drag":
            x1, y1, x2, y2 = take(4)
            move(x1, y1)
            button(1, True)
            move(x2, y2)
            button(1, False)
        elif command == "wheel":
            (count,) = take(1)
            number = 5 if int(count) > 0 else 4
            for _ in range(abs(int(count))):
                button(number, True)
                button(number, False)
        elif command == "type":
            (text,) = take(1)
            for char in text:
                if not (char.islower() or char.isdigit() or char in TYPED):
                    sys.exit(f"type で打てない文字です: {char!r}")
                press(TYPED.get(char, char))
        elif command == "key":
            (spec,) = take(1)
            *modifiers, name = spec.split("+")
            unknown = [m for m in modifiers if m not in MODIFIERS]
            if unknown:
                sys.exit(f"修飾キーが分かりません: {unknown[0]}")
            press(name, modifiers)
        elif command == "sleep":
            (seconds,) = take(1)
            time.sleep(float(seconds))
        else:
            sys.exit(f"コマンドが分かりません: {command}")


if __name__ == "__main__":
    if len(sys.argv) < 2 or sys.argv[1] in ("-h", "--help"):
        print(__doc__)
        sys.exit(0)
    main(sys.argv[1:])
