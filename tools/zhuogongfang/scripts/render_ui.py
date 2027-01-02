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


def bg_of(node):
    """把宿主给的 bg 描述串变成 (颜色, 图像)"""
    bg = node.get("bg")
    if not bg:
        return None, None
    if bg.startswith("#"):
        h = bg[1:]
        try:
            v = int(h, 16)
        except ValueError:
            return None, None
        if len(h) == 8:
            return (v >> 16 & 255, v >> 8 & 255, v & 255), None
        return (v >> 16 & 255, v >> 8 & 255, v & 255), None
    if bg.startswith("png9:"):
        import io
        raw = bytes.fromhex(bg[5:])
        try:
            im = Image.open(io.BytesIO(raw)).convert("RGBA")
        except Exception:
            return None, None
        inner, pads = strip_nine(im)
        inner.info["nine_pad"] = pads
        return None, inner
    if bg.startswith("png:"):
        import io
        raw = bytes.fromhex(bg[4:])
        try:
            return None, Image.open(io.BytesIO(raw)).convert("RGBA")
        except Exception:
            return None, None
    return None, None


def is_marker(px):
    r, g, b, a = px
    return a == 0 or (r == 0 and g == 0 and b == 0)


def strip_nine(im):
    """去掉 1 像素标记边，按 bottom/right 的 content 段算出内边距"""
    w, h = im.size
    if w < 3 or h < 3:
        return im, (0, 0, 0, 0)
    px = im.load()
    edge = [px[x, 0] for x in range(w)] + [px[x, h - 1] for x in range(w)]
    edge += [px[0, y] for y in range(h)] + [px[w - 1, y] for y in range(h)]
    if not any(is_marker(v) for v in edge):
        return im, (0, 0, 0, 0)
    bottom = [x for x in range(1, w - 1) if is_marker(px[x, h - 1])]
    right = [y for y in range(1, h - 1) if is_marker(px[w - 1, y])]
    inner = im.crop((1, 1, w - 1, h - 1))
    pad_l = max(0, min(bottom) - 1) if bottom else 0
    pad_r = max(0, w - 2 - max(bottom)) if bottom else 0
    pad_t = max(0, min(right) - 1) if right else 0
    pad_b = max(0, h - 2 - max(right)) if right else 0
    return inner, (pad_l, pad_t, pad_r, pad_b)


def hex_rgb(s):
    """#aarrggbb → (r, g, b)，解析失败返回 None"""
    if not s or not s.startswith("#"):
        return None
    h = s[1:]
    try:
        v = int(h, 16)
    except ValueError:
        return None
    return (v >> 16 & 255, v >> 8 & 255, v & 255)


def tile_into(base, img, box, pad=2):
    """把 drawable 放大后平铺进矩形（box = [x0, y0, x1, y1]）"""
    x0, y0, x1, y1 = box
    step_x = max(img.width * 4, 8)
    step_y = max(img.height * 4, 8)
    tile = img.resize((step_x, step_y))
    x = x0 + pad
    while x < x1 - pad:
        y = y0 + pad
        while y < y1 - pad:
            base.paste(tile, (x, y))
            y += step_y
        x += step_x


def layout(node, draw, x, y, w):
    """递归排版：容器纵向堆叠子视图，文本控件画文字块（可带背景）。返回新的 y。"""
    ty = node.get("type", "?")
    text = node.get("text")
    color, img = bg_of(node)
    if ty in ("TextView", "Button", "EditText") and text:
        sp = node.get("sp")
        px = 30 if not sp else max(14, min(56, int(round(float(sp) * 1.875))))
        f = font(px)
        pads = node.get("pad") or [None, None, None, None]
        dpad = [int(round(float(v) * 1.875)) if v else 0 for v in pads]
        pad_l, pad_t, pad_r, pad_b = dpad
        lines = wrap(draw, text, f, w - pad_l - pad_r - 20)
        lh = 48
        box_h = lh * len(lines) + 28 + pad_t + pad_b
        h_dp = node.get("h")
        if h_dp:
            box_h = max(box_h, int(round(float(h_dp) * 1.875)))
        draw.rounded_rectangle([x, y, x + w, y + box_h], radius=16,
                               fill=color or (255, 255, 255),
                               outline=(224, 227, 235), width=2)
        pl = pt = pr = pb = 0
        if img is not None:
            pl, pt, pr, pb = img.info.get("nine_pad", (0, 0, 0, 0))
            if any((pl, pt, pr, pb)):
                draw._image.paste(img.resize((w, box_h)), (x, y))
            else:
                tile_into(draw._image, img, [x, y, x + w, y + box_h])
        ty_ = y + 14 + pt + pad_t
        fill = hex_rgb(node.get("fg")) or ((255, 255, 255) if img is not None else DARK)
        g = (node.get("gravity") or "").lower()
        for ln in lines:
            tx = x + 20 + pl + pad_l
            if "center" in g:
                tx = x + (w - int(draw.textlength(ln, font=f))) // 2
            elif "right" in g or "end" in g:
                tx = x + w - int(draw.textlength(ln, font=f)) - 20 - pr - pad_r
            draw.text((tx, ty_), ln, font=f, fill=fill)
            ty_ += lh
        return y + box_h + 18
    if ty in ("LinearLayout", "FrameLayout", "RelativeLayout"):
        y += 8
        for c in node.get("children", []):
            y = layout(c, draw, x, y, w)
        return y + 8
    if color or img:
        box_h = 56
        draw.rounded_rectangle([x, y, x + w, y + box_h], radius=12,
                               fill=color or (255, 255, 255),
                               outline=(224, 227, 235), width=2)
        if img is not None:
            tile_into(draw._image, img, [x, y, x + w, y + box_h])
        draw.text((x + 12, y + 16), "[%s]" % ty, font=font(20), fill=(255, 255, 255))
        return y + box_h + 14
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
