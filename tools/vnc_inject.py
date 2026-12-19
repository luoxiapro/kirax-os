#!/usr/bin/env python3
"""最小 RFB(VNC) 客户端：只做握手 + 注入鼠标/键盘事件。

用途：QEMU 的 HMP sendkey 与 QMP input-send-event 都要求设备绑定到
QemuConsole，在 ramfb 控制台下绑定不成立。改用真正的 VNC 客户端连上
QEMU 的 5900+N 端口，事件走「控制台 -> 输入层 -> virtio-input」正常路径。
"""
import socket
import struct
import sys
import threading
import time


def recv_exact(s, n):
    buf = b""
    while len(buf) < n:
        chunk = s.recv(n - len(buf))
        if not chunk:
            raise RuntimeError("连接断开")
        buf += chunk
    return buf


def handshake(s):
    ver = recv_exact(s, 12)
    print("server version:", ver.decode(errors="ignore").strip())
    s.sendall(b"RFB 003.008\n")

    n = recv_exact(s, 1)[0]
    types = list(recv_exact(s, n))
    print("security types:", types)
    if 1 not in types:
        raise RuntimeError("服务端不支持 None 认证: %s" % types)
    s.sendall(bytes([1]))  # None

    ok = struct.unpack(">I", recv_exact(s, 4))[0]
    print("security result:", ok)

    s.sendall(bytes([1]))  # ClientInit: shared

    w, h = struct.unpack(">HH", recv_exact(s, 4))
    pf = recv_exact(s, 16)
    name_len = struct.unpack(">I", recv_exact(s, 4))[0]
    name = recv_exact(s, name_len).decode(errors="ignore")
    print("desktop %dx%d name=%r" % (w, h, name))

    # 只接受 Raw 编码，便于直接丢弃
    s.sendall(struct.pack(">BBH", 2, 0, 1) + struct.pack(">i", 0))

    # 必须持续读走服务端推来的 FramebufferUpdate，否则 QEMU 写满 socket
    # 就会阻塞在自己的写路径上，不再处理我们发过去的指针事件。
    def drain():
        try:
            while True:
                if not s.recv(65536):
                    break
        except OSError:
            pass

    threading.Thread(target=drain, daemon=True).start()
    return w, h


def key_event(s, keysym, down=True):
    s.sendall(struct.pack(">BBHI", 4, 1 if down else 0, 0, keysym))


def pointer_event(s, mask, x, y):
    s.sendall(struct.pack(">BBHH", 5, mask, x, y))


def do_drag(s, w, h):
    """把光标移到标题栏，按住左键拖到右下，再松开"""
    x0, y0 = 400, 132
    # 分几步走过去，让 QEMU 把绝对坐标换算成相对位移逐个下发
    for x, y in [(460, 260), (400, 180), (400, 132)]:
        pointer_event(s, 0, x, y)
        time.sleep(0.9)
    # 再补一次同点事件把 QEMU 的输入队列冲干净，然后等光标真正落位
    time.sleep(1.0)
    pointer_event(s, 0, x0, y0)
    time.sleep(1.5)
    pointer_event(s, 1, x0, y0)          # 左键按下
    time.sleep(0.9)
    for x, y in [(470, 190), (560, 260), (650, 330), (720, 390)]:
        pointer_event(s, 1, x, y)        # 拖动中保持左键
        time.sleep(0.9)
    pointer_event(s, 0, 720, 390)        # 松开
    time.sleep(0.9)
    print("drag done: (400,132) -> (720,390)")


def do_move_window(s, w, h):
    """按 Tab 进入移动窗口模式，再拖鼠标把窗口挪走，最后关掉模式"""
    key_event(s, 0xFF09, True)      # Tab
    time.sleep(0.2)
    key_event(s, 0xFF09, False)
    time.sleep(0.9)
    cx, cy = w // 2, h // 2
    pointer_event(s, 0, cx, cy)
    time.sleep(0.8)
    for fx, fy in [(0.545, 0.545), (0.58, 0.58)]:
        pointer_event(s, 0, int(w * fx), int(h * fy))
        time.sleep(0.8)
    key_event(s, 0xFF09, True)      # Tab 关闭
    time.sleep(0.2)
    key_event(s, 0xFF09, False)
    time.sleep(0.6)
    print("window moved by pointer")


def do_click(s, tx, ty, ox=0, oy=0):
    """把指针送到 (tx,ty) 后单击。VNC 的相对指针会漂，用 ox/oy 做经验补偿。"""
    # QEMU 用相对位移下发，单次事件经常只走一半，多送几次让它收敛到位
    for _ in range(4):
        pointer_event(s, 0, tx + ox, ty + oy)
        time.sleep(0.7)
    pointer_event(s, 0, tx + ox, ty + oy)
    time.sleep(0.6)
    pointer_event(s, 1, tx + ox, ty + oy)
    time.sleep(0.5)
    pointer_event(s, 0, tx + ox, ty + oy)
    time.sleep(1.0)
    print("click at target (%d,%d) with offset (%d,%d)" % (tx, ty, ox, oy))


def main():
    host = "127.0.0.1"
    port = int(sys.argv[1]) if len(sys.argv) > 1 else 5950
    mode = sys.argv[2] if len(sys.argv) > 2 else "keys"
    s = socket.create_connection((host, port), timeout=10)
    w, h = handshake(s)

    if mode == "click":
        tx, ty = int(sys.argv[3]), int(sys.argv[4])
        ox = int(sys.argv[5]) if len(sys.argv) > 5 else 0
        oy = int(sys.argv[6]) if len(sys.argv) > 6 else 0
        do_click(s, tx, ty, ox, oy)
        s.close()
        return

    if mode == "movewin":
        do_move_window(s, w, h)
        time.sleep(0.8)
        s.close()
        return

    if mode == "drag":
        do_drag(s, w, h)
        time.sleep(0.8)
        s.close()
        return

    # 1) 鼠标：从中心出发，分几步走到右下
    cx, cy = w // 2, h // 2
    pointer_event(s, 0, cx, cy)
    time.sleep(0.3)
    for fx, fy in [(0.62, 0.58), (0.72, 0.66), (0.80, 0.74)]:
        pointer_event(s, 0, int(w * fx), int(h * fy))
        time.sleep(0.35)
    print("pointer moved to", int(w * 0.80), int(h * 0.74))

    # 2) 键盘：敲 a b c（keysym 与 ASCII 小写一致）
    for ch in "abc":
        key_event(s, ord(ch), True)
        time.sleep(0.12)
        key_event(s, ord(ch), False)
        time.sleep(0.25)
    print("keys sent: a b c")

    # 3) 留时间给 guest 轮询
    time.sleep(1.2)
    s.close()


if __name__ == "__main__":
    main()