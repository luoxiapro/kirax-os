#!/usr/bin/env python3
"""把 zgf ui 输出的视图树 JSON 渲染成一张手机屏幕 PNG（演示用渲染器）。

用法: zgf ui app.apk --activity C | python3 scripts/render_ui.py out.png
"""
import json
import sys

from PIL import Image, ImageDraw, ImageFont

W, H = 720, 1280
BG = (250, 250, 252)
DARK = (24, 26, 32)
GRAY = (120, 126, 140)
ACCENT = (63, 106, 214)

FONT_PATHS = [
    "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
    "/usr/share/fonts/opentype/noto/NotoSerifCJK-Regular.ttc",
    "/usr/share/fonts/truetype/arphic/uming.ttc",
]


def font(size):
    for p in FONT_PATHS:
        try:
            return ImageFont.truetype(p, size)
        except OSError:
            continue
    return ImageFont.load_default()


def wrap(draw, text, f, max_w):
    lines, cur = [], ""
    for ch in text:
        if draw.textlength(cur + ch, font=f) <= max_w:
            cur += ch
        else:
            lines.append(cur)
            cur = ch
    if cur:
        lines.append(cur)
    return lines


def layout(node, draw, x, y, w):
    """递归排版：容器纵向堆叠子视图，TextView 画文字块。返回新的 y。"""
    ty = node.get("type", "?")
    if ty == "TextView" and node.get("text"):
        f = font(30)
        lines = wrap(draw, node["text"], f, w)
        lh = 48
        box_h = lh * len(lines) + 28
        draw.rounded_rectangle([x, y, x + w, y + box_h], radius=16, fill=(255, 255, 255),
                               outline=(224, 227, 235), width=2)
        ty_ = y + 14
        for ln in lines:
            draw.text((x + 20, ty_), ln, font=f, fill=DARK)
            ty_ += lh
        return y + box_h + 18
    if ty in ("LinearLayout", "FrameLayout", "RelativeLayout"):
        y += 8
        for c in node.get("children", []):
            y = layout(c, draw, x, y, w)
        return y + 8
    label = "[%s]" % ty
    draw.text((x, y), label, font=font(24), fill=GRAY)
    return y + 34


def main():
    out = sys.argv[1] if len(sys.argv) > 1 else "ui.png"
    tree = json.load(sys.stdin)

    img = Image.new("RGB", (W, H), BG)
    d = ImageDraw.Draw(img)

    # 状态栏
    d.rectangle([0, 0, W, 56], fill=ACCENT)
    d.text((24, 16), "KiraX OS", font=font(22), fill=(255, 255, 255))
    d.text((W - 130, 16), "2027-01-01", font=font(20), fill=(255, 255, 255))

    # 标题栏
    d.text((32, 84), "卓工坊", font=font(40), fill=DARK)
    d.text((32, 136), "com.zgf.demo / MainActivity", font=font(20), fill=GRAY)
    d.line([32, 176, W - 32, 176], fill=(228, 231, 240), width=2)

    y = 196
    if tree is None:
        d.text((32, y), "未调用 setContentView", font=font(26), fill=GRAY)
    else:
        y = layout(tree, d, 32, y, W - 64)

    # 底部：说明这是解释器输出的视图树渲染
    d.line([32, H - 92, W - 32, H - 92], fill=(228, 231, 240), width=2)
    d.text((32, H - 76), "视图树由 kirax-dex 解释器执行 onCreate 后输出", font=font(19), fill=GRAY)
    d.text((32, H - 48), "zgf ui  ->  render_ui.py", font=font(19), fill=GRAY)

    img.save(out)
    print("written %s" % out)


if __name__ == "__main__":
    main()
