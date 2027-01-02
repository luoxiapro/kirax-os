#!/usr/bin/env python3
"""生成一个最小但结构合法的 APK，用来给卓工坊做「真跑」样本。

产出 testdata/hello.apk：
  AndroidManifest.xml  二进制 AXML（manifest/application/activity + MAIN/LAUNCHER）
  classes.dex          Lcom/zgf/demo/Main; 两个静态方法
                         answer()I      -> 42
                         sumTo(I)I      -> 1+2+...+n

只依赖标准库；DEX 的 checksum/signature 按规范算，方便别的工具也能读。
"""

import hashlib
import os
import struct
import zipfile
import zlib

OUT = os.path.join(os.path.dirname(__file__), "..", "testdata", "hello.apk")


# ---------- DEX ----------
class Writer:
    def __init__(self):
        self.b = bytearray()

    def pad4(self):
        while len(self.b) % 4:
            self.b.append(0)

    def u16(self, v):
        self.b += struct.pack("<H", v)

    def u32(self, v):
        self.b += struct.pack("<I", v)

    def raw(self, d):
        self.b += d

    def here(self):
        return len(self.b)


def uleb(v):
    out = bytearray()
    while True:
        byte = v & 0x7F
        v >>= 7
        if v:
            out.append(byte | 0x80)
        else:
            out.append(byte)
            return bytes(out)


def mutf8(s):
    return s.encode("utf-8")


def build_dex():
    strings = [
        "Lcom/zgf/demo/Main;",  # 0
        "Ljava/lang/Object;",  # 1
        "I",  # 2
        "V",  # 3
        "answer",  # 4
        "sumTo",  # 5
        "()I",  # 6
        "(I)I",  # 7
        "Main.java",  # 8
        "[I",  # 9
        "sumArr",  # 10
        "pick",  # 11
        "arrProbe",  # 12
        "catchProbe",  # 13
        "Landroid/os/Bundle;",  # 14
        "Ljava/lang/StringBuilder;",  # 15
        "Ljava/lang/String;",  # 16
        "Ljava/lang/Integer;",  # 17
        "<init>",  # 18
        "append",  # 19
        "toString",  # 20
        "length",  # 21
        "onCreate",  # 22
        "(Landroid/os/Bundle;)V",  # 23
        "()Ljava/lang/StringBuilder;",  # 24
        "(Ljava/lang/String;)Ljava/lang/StringBuilder;",  # 25
        "()Ljava/lang/String;",  # 26
        "(I)Ljava/lang/String;",  # 27
        "(I)Ljava/lang/StringBuilder;",  # 28
        "KiraX ",  # 29
        "()V",  # 30
        "filledProbe",  # 31
        "fillProbe",  # 32
        "instanceProbe",  # 33
        "classProbe",  # 34
        "Landroid/widget/TextView;",  # 35
        "Landroid/widget/LinearLayout;",  # 36
        "Landroid/content/Context;",  # 37
        "Landroid/view/View;",  # 38
        "Ljava/lang/CharSequence;",  # 39
        "Landroid/app/Activity;",  # 40
        "setText",  # 41
        "setContentView",  # 42
        "(Landroid/content/Context;)V",  # 43
        "(Ljava/lang/CharSequence;)V",  # 44
        "(Landroid/view/View;)V",  # 45
        "KiraX 2027 桌面",  # 46
        "addView",  # 47
        "卓工坊 runtime v0.2",  # 48
        "floatProbe",  # 49
        "(I)V",  # 50
        "onBtnClick",  # 51
        "按钮被点了一下",  # 52
        "(I)Landroid/view/View;",  # 53
        "findViewById",  # 54
        "(Landroid/view/View;)V",  # 55 onBtnClick 原型
        "getSystemService",  # 56
        "(Ljava/lang/String;)Ljava/lang/Object;",  # 57
        "Landroid/os/Looper;",  # 58
        "getMainLooper",  # 59
        "()Landroid/os/Looper;",  # 60
        "layout_inflater",  # 61
        "Lcom/zgf/demo/Main$1;",  # 62 匿名内部类
        "Landroid/view/View$OnClickListener;",  # 63 接口
        "onClick",  # 64
        "setOnClickListener",  # 65
        "(Landroid/view/View$OnClickListener;)V",  # 66
        "监听器回调成功",  # 67
        "Lcom/zgf/demo/Base;",  # 68
        "Lcom/zgf/demo/Child;",  # 69
        "Base.java",  # 70
        "Child.java",  # 71
        "greet",  # 72
        "vcallProbe",  # 73
    ]
    s_index = {s: i for i, s in enumerate(strings)}
    types = [
        s_index["Lcom/zgf/demo/Main;"],
        s_index["Ljava/lang/Object;"],
        s_index["I"],
        s_index["V"],
        s_index["[I"],
        s_index["Landroid/os/Bundle;"],
        s_index["Ljava/lang/StringBuilder;"],
        s_index["Ljava/lang/String;"],
        s_index["Ljava/lang/Integer;"],
        s_index["Landroid/widget/TextView;"],
        s_index["Landroid/widget/LinearLayout;"],
        s_index["Landroid/content/Context;"],
        s_index["Landroid/view/View;"],
        s_index["Ljava/lang/CharSequence;"],
        s_index["Landroid/app/Activity;"],
        s_index["Landroid/os/Looper;"],
        s_index["Lcom/zgf/demo/Main$1;"],
        s_index["Landroid/view/View$OnClickListener;"],
        s_index["Lcom/zgf/demo/Base;"],   # 18 BASE
        s_index["Lcom/zgf/demo/Child;"],  # 19 CHILD
    ]
    BASE, CHILD = 18, 19
    # proto: (shorty_idx, return_type_idx, params)
    BUNDLE, SB, STR, INT = 5, 6, 7, 8
    TV, LL, CTX, VIEW, CHSEQ, ACT = 9, 10, 11, 12, 13, 14
    LOOPER = 15
    MAIN1 = 16
    OL = 17
    OBJ = 1
    protos = [
        (s_index["()I"], 2, []),                          # 0 ()I
        (s_index["(I)I"], 2, [2]),                        # 1 (I)I
        (s_index["(Landroid/os/Bundle;)V"], 3, [BUNDLE]),  # 2 onCreate 原型
        (s_index["()Ljava/lang/StringBuilder;"], SB, []),  # 3
        (s_index["(Ljava/lang/String;)Ljava/lang/StringBuilder;"], SB, [STR]),  # 4
        (s_index["()Ljava/lang/String;"], STR, []),        # 5
        (s_index["(I)Ljava/lang/String;"], STR, [2]),      # 6
        (s_index["(I)Ljava/lang/StringBuilder;"], SB, [2]),  # 7
        (s_index["()V"], 3, []),                          # 8 构造器原型
        (s_index["(Landroid/content/Context;)V"], 3, [CTX]),          # 9
        (s_index["(Ljava/lang/CharSequence;)V"], 3, [CHSEQ]),         # 10
        (s_index["(Landroid/view/View;)V"], 3, [VIEW]),               # 11
        (s_index["(I)V"], 3, [2]),                                    # 12 setContentView(int)
        (s_index["(I)Landroid/view/View;"], VIEW, [2]),               # 13 findViewById(int)View
        (s_index["(Landroid/view/View;)V"], 3, [VIEW]),               # 14 (View)V
        (s_index["(Ljava/lang/String;)Ljava/lang/Object;"], OBJ, [STR]),  # 15 getSystemService
        (s_index["()Landroid/os/Looper;"], LOOPER, []),                # 16 getMainLooper
        (s_index["(Landroid/view/View$OnClickListener;)V"], 3, [OL]),  # 17 setOnClickListener
    ]
    methods = [
        (0, 0, s_index["answer"]),  # class_idx, proto_idx, name_idx
        (0, 1, s_index["sumTo"]),
        (0, 1, s_index["sumArr"]),
        (0, 1, s_index["pick"]),
        (0, 1, s_index["arrProbe"]),
        (0, 1, s_index["catchProbe"]),
        (0, 2, s_index["onCreate"]),
        (0, 0, s_index["filledProbe"]),   # ()I
        (0, 0, s_index["fillProbe"]),     # ()I
        (0, 0, s_index["instanceProbe"]),  # ()I
        (0, 0, s_index["classProbe"]),     # ()I
        (0, 0, s_index["floatProbe"]),     # ()I
        (0, 14, s_index["onBtnClick"]),    # (View)V —— 布局里 android:onClick 指向它
        (0, 0, s_index["vcallProbe"]),     # ()I —— 验证按接收者真实类型派发
    ]
    # 外部方法 id 从 Main 的方法个数之后开始，动态算，别再手写魔数
    FB = len(methods)
    M_INIT, M_APPEND_I, M_APPEND_S = FB, FB + 1, FB + 2
    M_SB_TOSTRING, M_STR_LEN, M_INT_TOSTR = FB + 3, FB + 4, FB + 5
    M_TV_INIT, M_SETTEXT, M_SETCV = FB + 6, FB + 7, FB + 8
    M_LL_INIT, M_ADDVIEW = FB + 9, FB + 10
    # 外部类的方法只进 method_ids（供 invoke 解析），不进 Main 的 class_data
    foreign = [
        (SB, 8, s_index["<init>"]),
        (SB, 7, s_index["append"]),      # append(I)
        (SB, 4, s_index["append"]),      # append(String)
        (SB, 5, s_index["toString"]),
        (STR, 0, s_index["length"]),
        (INT, 6, s_index["toString"]),   # Integer.toString(I)
        (TV, 9, s_index["<init>"]),      # TextView.<init>(Context)V
        (TV, 10, s_index["setText"]),    # TextView.setText(CharSequence)V
        (ACT, 11, s_index["setContentView"]),  # Activity.setContentView(View)V
        (LL, 9, s_index["<init>"]),       # LinearLayout.<init>(Context)V
        (LL, 11, s_index["addView"]),     # addView(View)V
        (ACT, 12, s_index["setContentView"]),  # Activity.setContentView(int)V（走资源表）
        (VIEW, 13, s_index["findViewById"]),   # Activity.findViewById(int)View
        (CTX, 15, s_index["getSystemService"]),  # Context.getSystemService(String)
        (LOOPER, 16, s_index["getMainLooper"]),  # Looper.getMainLooper()
        (OBJ, 8, s_index["<init>"]),             # Object.<init>()V（内部类构造器里要调）
        (VIEW, 17, s_index["setOnClickListener"]),  # View.setOnClickListener(OnClickListener)
    ]
    M_TV_INIT, M_SETTEXT, M_SETCV = FB + 6, FB + 7, FB + 8
    M_LL_INIT, M_ADDVIEW = FB + 9, FB + 10
    M_SETCV_INT = FB + 11
    M_FINDVIEW = FB + 12
    M_GETSVC = FB + 13
    M_LOOPER = FB + 14
    M_OBJ_INIT = FB + 15
    M_SETLISTENER = FB + 16

    # 内部类方法 id：排在外来方法之后
    MI_INIT = FB + 17
    MI_ONCLICK = FB + 18
    tail = [(TV, 12, s_index["setText"])]  # TextView.setText(I)V（原型 12），排在所有已有方法之后
    inner_methods = [
        (MAIN1, 8, s_index["<init>"]),        # Main$1.<init>()V
        (MAIN1, 14, s_index["onClick"]),      # Main$1.onClick(View)V
    ]

    # 继承体系：Base.greet 返回 1，Child 覆写成 2；vcallProbe 用 Base 的 method id 去 invoke-virtual
    MB = MI_ONCLICK + 1
    MBG, MCG, MCI = MB, MB + 1, MB + 2
    extra_methods = [
        (BASE, 0, s_index["greet"]),        # Base.greet()I
        (CHILD, 0, s_index["greet"]),       # Child.greet()I（覆写）
        (CHILD, 8, s_index["<init>"]),      # Child.<init>()V
    ]
    code_vcall = struct.pack("<HHHHII", 1, 0, 0, 0, 0, 11) + struct.pack(
        "<HHHHHHHHHH", 0x0022, CHILD, 0x1070, MCI, 0x0000, 0x106E, MBG, 0x0000, 0x000A, 0x000F
    )[:22]
    code_base_greet = struct.pack("<HHHHII", 1, 0, 0, 0, 0, 2) + struct.pack("<HH", 0x0112, 0x000F)
    code_child_greet = struct.pack("<HHHHII", 1, 0, 0, 0, 0, 2) + struct.pack("<HH", 0x0212, 0x000F)
    code_child_init = struct.pack("<HHHHII", 1, 1, 0, 0, 0, 4) + struct.pack(
        "<HHH", 0x1070, M_OBJ_INIT, 0x0000
    ) + struct.pack("<H", 0x000E)

    code_answer = struct.pack("<HHHHII", 1, 0, 0, 0, 0, 3) + struct.pack(
        "<HHH", 0x0013, 0x002A, 0x000F
    )
    # const/16 v0, 42 ; return v0

    # sumTo: v0=sum v1=i, p0=v2
    insns = [
        0x0012,  # const/4 v0, 0
        0x1112,  # const/4 v1, 1
        0x1236,  # if-gt v1, v2, +6（22t：高半字节 A，低半字节 B）
        0x0006,
        0x01B0,  # add-int/2addr v0, v1（12x：高半字节 A=目的，低半字节 B=源）
        0x01D8,  # add-int/lit8 v1, v1, 1
        0x0101,  # add-int/lit8 v1, v1, #1（BB=寄存器, lit8=1）
        0xFB28,  # goto -5
        0x000F,  # return v0
    ]
    code_sum = struct.pack("<HHHHII", 3, 1, 0, 0, 0, len(insns)) + b"".join(
        struct.pack("<H", i) for i in insns
    )

    # sumArr: v0=数组 v1=i v2=和 v3=下标，p0=v4（registers=5, ins=1）
    #   arr = new int[n]; for (i=1; i<=n; i++) { arr[i-1] = i; sum += arr[i-1]; } return sum
    arr = [
        0x1112,        # u0  const/4  v1, 1
        0x2012,        # u1  const/4  v2, 0
        0x0423,        # u2  new-array v0, v4, [I（22c：A=0 高、B=4 低）
        4,               # u3 type_idx = 4 ([I)
        0x1436,        # u4  if-gt    v1, v4, +12 → 循环出口 u16（A=1, B=4）
        0x000C,        # u5
        0x03D8,        # u6  add-int/lit8 v3, v1, #-1（DEX 没有 sub-int/lit8，用加 -1）
        0x01FF,        # u7  （BB=1, lit8=-1）
        0x014B,        # u8  aput     v1, v0, v3（23x：A=1, B=0, C=3）
        0x0300,        # u9
        0x0344,        # u10 aget     v3, v0, v3（23x：A=3, B=0, C=3）
        0x0300,        # u11
        0x23B0,        # u12 add-int/2addr v2, v3（A=2 高、B=3 低）
        0x01D8,        # u13 add-int/lit8 v1, v1, #1（dest v1）
        0x0101,        # u14
        0xF528,        # u15 goto     -11（→ u4，10x 有符号字节）
        0x020F,        # u16 return   v2
    ]
    code_sumarr = struct.pack("<HHHHII", 5, 1, 0, 0, 0, len(arr)) + b"".join(
        struct.pack("<H", i) for i in arr
    )

    # pick: packed-switch，1→100、2→200，其余 -1（payload 在 u12，4 字节对齐）
    pick = [
        0x032B,        # u0  packed-switch v3, +12 → u12
        0x000C, 0x0000,  # u1-2 offset（i32）
        0x0F12,        # u3  const/4  v0, -1（A=0 高、lit4=0xF 低，符号扩展）
        0x000F,        # u4  return   v0
        0x0013, 0x0064,  # u5-6 const/16 v0, 100
        0x000F,        # u7  return   v0
        0x0013, 0x00C8,  # u8-9 const/16 v0, 200
        0x000F,        # u10 return   v0
        0x0000,        # u11 nop（对齐）
        0x0100,        # u12 payload ident
        0x0003,        # u13 size = 3
        0x0001, 0x0000,  # u14-15 first_key = 1
        0x0005, 0x0000,  # u16-17 target[0] → u5 (100)；switch 目标以 code unit 计
        0x0008, 0x0000,  # u18-19 target[1] → u8 (200)
        0x0003, 0x0000,  # u20-21 target[2] → u3 (-1)
    ]
    # arrProbe：int[] a = new int[n]; a[0] = 7; return a[0]（registers=3, ins=1 → 参数 v2）
    probe = [
        0x1712,          # u0 const/4  v1, 7（A=1 高、lit4=7 低）
        0x0223,          # u1 new-array v0, v2, [I（A=0, B=2）
        4,               # u2 type_idx ([I)
        0x014B,          # u3 aput     v1, v0, v0（23x：AA=1 值、BB=0 数组、CC=0 下标）
        0x0000,          # u4
        0x0144,          # u5 aget     v1, v0, v0
        0x0000,          # u6
        0x010F,          # u7 return   v1
    ]
    code_probe = struct.pack("<HHHHII", 3, 1, 0, 0, 0, len(probe)) + b"".join(
        struct.pack("<H", i) for i in probe
    )

    # catchProbe：try { int[] a = new int[1]; a[idx] = 1; return 0 } catch (任意) { return 99 }
    # registers=3, ins=1 → 参数 v2；tries_size=1，cover u3（aput），catch-all → u7
    catch_units = [
        0x1112,          # u0 const/4  v1, 1
        0x0123,          # u1 new-array v0, v1, [I
        4,               # u2 type_idx ([I)
        0x014B,          # u3 aput     v1, v0, v2
        0x0200,          # u4
        0x2012,          # u5 const/4  v2, 0
        0x020F,          # u6 return   v2
        0x0213, 0x0063,  # u7-8 const/16 v2, 99（AA=2）
        0x020F,          # u9 return   v2
    ]
    # code_item：头 16B + 指令 20B = 36（4 字节对齐）→ try_item 8B → handler list
    try_item = struct.pack("<IHH", 3, 1, 0)          # start=3, count=1, handler_off=0
    handler = uleb(1) + bytes([0x00]) + uleb(7)      # size=1, catch-all(type 0), addr=7
    code_catch = (
        struct.pack("<HHHHII", 3, 1, 0, 1, 0, len(catch_units))
        + b"".join(struct.pack("<H", i) for i in catch_units)
        + try_item
        + handler
    )

    # setText(I) 的 method id：排在 foreign + inner + extra 之后，前面 id 全不变
    MT_SETTEXT_I = FB + len(foreign) + len(inner_methods) + len(extra_methods)

    # onCreate(Landroid/os/Bundle;)V：真实会碰到的 java.lang 组合
    #   StringBuilder sb = new StringBuilder(); sb.append("KiraX "); sb.append(String.valueOf(2027));
    #   int n = sb.toString().length();
    # method_ids：Main 的 7 个占 0..6，外部方法从 7 起
    # Main 的方法占 0..8（9 个），外部方法从 9 起
    oncreate = [
        0x0022, SB,                       # u0-1 new-instance v0, StringBuilder
        0x1070, M_INIT, 0x0000,           # u2-4 invoke-direct {v0}, <init>()V
        0x011A, s_index["KiraX "],        # u5-6 const-string v1, "KiraX "
        0x206E, M_APPEND_S, 0x0010,       # u7-9 invoke-virtual {v0,v1}, append(String)
        0x000C,                           # u10 move-result-object v0
        0x0213, 2027,                     # u11-12 const/16 v2, 2027
        0x1071, M_INT_TOSTR, 0x0002,      # u13-15 invoke-static {v2}, Integer.toString(I)
        0x010C,                           # u16 move-result-object v1
        0x206E, M_APPEND_S, 0x0010,       # u17-19 invoke-virtual {v0,v1}, append(String)
        0x000C,                           # u20 move-result-object v0
        0x106E, M_SB_TOSTRING, 0x0000,    # u21-23 invoke-virtual {v0}, toString()
        0x010C,                           # u24 move-result-object v1
        0x106E, M_STR_LEN, 0x0000,        # u25-27 invoke-virtual {v1}, String.length()
        0x020A,                           # u28 move-result v2
        0x0022, LL,                       # new-instance v0, LinearLayout
        0x2070, M_LL_INIT, 0x0060,        # invoke-direct {v0, v6(this)}, <init>(Context)
        0x0122, TV,                       # new-instance v1, TextView
        0x2070, M_TV_INIT, 0x0061,        # invoke-direct {v1, v6(this)}, <init>(Context)
        0x021A, s_index["KiraX 2027 桌面"],  # const-string v2, "..."（A 在 byte1）
        0x206E, M_SETTEXT, 0x0021,        # invoke-virtual {v1, v2}, setText
        0x206E, M_ADDVIEW, 0x0010,        # invoke-virtual {v0, v1}, addView
        0x0322, TV,                       # new-instance v3, TextView
        0x2070, M_TV_INIT, 0x0063,        # invoke-direct {v3, v6(this)}, <init>(Context)
        0x041A, s_index["卓工坊 runtime v0.2"],  # const-string v4, "..."
        0x206E, M_SETTEXT, 0x0043,        # invoke-virtual {v3, v4}, setText
        0x206E, M_ADDVIEW, 0x0030,        # invoke-virtual {v0, v3}, addView
        0x206E, M_SETCV, 0x0006,          # invoke-virtual {v6(this), v0}, setContentView(View)
        0x0015, 0x7F01,                   # const/high16 v0, 0x7f010000（R.layout.main）
        0x206E, M_SETCV_INT, 0x0006,      # invoke-virtual {v6, v0}, setContentView(int)
        0x011A, s_index["layout_inflater"],  # const-string v1, "layout_inflater"
        0x206E, M_GETSVC, 0x0016,         # invoke-virtual {v6(this), v1}, getSystemService
        0x000C,                           # move-result-object v0
        0x0071, M_LOOPER, 0x0000,         # invoke-static {}, Looper.getMainLooper()
        0x000C,                           # move-result-object v0
        0x0014, 0x0003, 0x7F02,           # const v0, 0x7f020003（按钮 id）
        0x206E, M_FINDVIEW, 0x0006,       # invoke-virtual {v6, v0}, findViewById
        0x010C,                           # move-result-object v1（按钮）
        0x0222, MAIN1,                    # new-instance v2, Main$1（A 在整字节，别写成 0x0122=v1）
        0x1070, MI_INIT, 0x0002,          # invoke-direct {v2}, <init>()V
        0x206E, M_SETLISTENER, 0x0021,    # invoke-virtual {v1, v2}, setOnClickListener
        0x0214, 0x0001, 0x7F03,           # const v2, 0x7f030001（R.string.greeting）
        0x206E, MT_SETTEXT_I, 0x0021,     # invoke-virtual {v1, v2}, setText(int)
        0x000E,                           # return-void
    ]
    # ins=2：this + savedInstanceState（receivers 也算入参）；registers=6 让 this 落在 v4
    code_oncreate = struct.pack("<HHHHII", 8, 2, 0, 0, 0, len(oncreate)) + b"".join(
        struct.pack("<H", i) for i in oncreate
    )

    # filledProbe：filled-new-array {1,2,3} 后逐个 aget 求和 → 6
    filled = [
        0x0112, 0x1212, 0x2312,        # u0-2 const/4 v0/v1/v2 = 1,2,3
        0x3024, 4, 0x0210,  # u3-5 filled-new-array {v0,v1,v2}, [I（count=3，slots C=0,D=1,E=2）
        0x000C,                        # u6 move-result-object v0
        0x2012,                        # u7 const/4 v2, 0
        0x0144, 0x0200,                # u8-9  aget v1, v0, v2
        0x2112,                        # u10 const/4 v2, 1
        0x0344, 0x0200,                # u11-12 aget v3, v0, v2
        0x13B0,                        # u13 add-int/2addr v1, v3
        0x2212,                        # u14 const/4 v2, 2
        0x0344, 0x0200,                # u15-16 aget v3, v0, v2
        0x13B0,                        # u17 add-int/2addr v1, v3
        0x010F,                        # u18 return v1
    ]
    code_filled = struct.pack("<HHHHII", 4, 0, 0, 0, 0, len(filled)) + b"".join(
        struct.pack("<H", i) for i in filled
    )

    # fillProbe：new int[4] + fill-array-data{7,8,9,10} → 循环求和 34
    fill_units = [
        0x0412,                        # u0  const/4 v0, 4
        0x1023, 4,                     # u1-2 new-array v1, v0, [I
        0x0126, 0x0014, 0x0000,        # u3-5 fill-array-data v1, +20 units -> payload u23（offset 是 32 位）
        0x0012,                        # u6  const/4 v0, 0
        0x2012,                        # u7  const/4 v2, 0
        0x0344, 0x0201,                # u8-9  aget v3, v1, v2
        0x03B0,                        # u10 add-int/2addr v0, v3
        0x2112,                        # u11 const/4 v2, 1
        0x0344, 0x0201,                # u12-13 aget v3, v1, v2
        0x03B0,                        # u14 add-int/2addr v0, v3
        0x2212,                        # u15 const/4 v2, 2
        0x0344, 0x0201,                # u16-17 aget v3, v1, v2
        0x03B0,                        # u18 add-int/2addr v0, v3
        0x2312,                        # u19 const/4 v2, 3
        0x0344, 0x0201,                # u20-21 aget v3, v1, v2
        0x03B0,                        # u22 add-int/2addr v0, v3
        0x000F,                        # u23 return v0
        0x0300, 0x0004, 0x0004, 0x0000,
        7 & 0xFFFF, (7 >> 16) & 0xFFFF,
        8 & 0xFFFF, (8 >> 16) & 0xFFFF,
        9 & 0xFFFF, (9 >> 16) & 0xFFFF,
        10 & 0xFFFF, (10 >> 16) & 0xFFFF,
    ]
    code_fill = struct.pack("<HHHHII", 4, 0, 0, 0, 0, len(fill_units)) + b"".join(
        struct.pack("<H", i) for i in fill_units
    )

    # instanceProbe：new-instance Object 后判 instanceof Object -> 1
    inst_units = [
        0x0022, 1,     # u0-1 new-instance v0, Ljava/lang/Object;（A 在 byte1）
        0x1020, 1,     # u2-3 instance-of v1, v0, Ljava/lang/Object;（A=1,B=0）
        0x010F,        # u4   return v1
    ]
    code_inst = struct.pack("<HHHHII", 2, 0, 0, 0, 0, len(inst_units)) + b"".join(
        struct.pack("<H", i) for i in inst_units
    )

    # classProbe：const-class String 后判非空 -> 1
    class_units = [
        0x001C, 7,     # u0-1 const-class v0, Ljava/lang/String;
        0x1012,        # u2   const/4 v1, 0
        0x0038, 0x0004,  # u3-4 if-eqz v0, +4 units -> u7
        0x1112,        # u5   const/4 v1, 1
        0x010F,        # u6   return v1
        0x010F,        # u7   return v1
    ]
    code_class = struct.pack("<HHHHII", 2, 0, 0, 0, 0, len(class_units)) + b"".join(
        struct.pack("<H", i) for i in class_units
    )

    # floatProbe：(1.5 + 2.5) * 2.0 / 2.5 = 6.4 -> int 6；再 cmpl-float 与 1.5 比较得 1；合计 7
    flt_units = [
        0x0015, 0x3FC0,   # u0-1  const/high16 v0, 1.5f
        0x0115, 0x4020,   # u2-3  const/high16 v1, 2.5f（A 是整字节）
        0x02A6, 0x0100,   # u4-5  add-float v2, v0, v1   -> 4.0
        0x02A8, 0x0202,   # u6-7  mul-float v2, v2, v2   -> 16.0
        0x02A9, 0x0102,   # u8-9  div-float v2, v2, v1   -> 6.4
        0x1282,           # u10   float-to-int v1, v2     -> 6（A 高半字节）
        0x032D, 0x0002,   # u11-12 cmpl-float v3, v2, v0 -> 1（w1 = C<<8|B）
        0x13B0,           # u13   add-int/2addr v1, v3 -> 7（A 高半字节=1）
        0x010F,           # u14   return v1
    ]
    code_flt = struct.pack("<HHHHII", 4, 0, 0, 0, 0, len(flt_units)) + b"".join(
        struct.pack("<H", i) for i in flt_units
    )

    code_pick = struct.pack("<HHHHII", 4, 1, 0, 0, 0, len(pick)) + b"".join(
        struct.pack("<H", i) for i in pick
    )

    # onBtnClick(Landroid/view/View;)V：findViewById(标题) 后改文案，验证点击链路
    # registers=5, ins=2 → this=v3, view=v4
    btn_units = [
        0x0014, 0x0002, 0x7F02,           # u0-2 const v0, 0x7f020002（标题 TextView 的 id）
        0x206E, M_FINDVIEW, 0x0003,       # u3-5 invoke-virtual {v3(this), v0}, findViewById
        0x010C,                           # u6 move-result-object v1
        0x021A, s_index["按钮被点了一下"],  # u7-8 const-string v2, "..."
        0x206E, M_SETTEXT, 0x0021,        # u9-11 invoke-virtual {v1, v2}, setText
        0x000E,                           # u12 return-void
    ]
    code_btn = struct.pack("<HHHHII", 5, 2, 0, 0, 0, len(btn_units)) + b"".join(
        struct.pack("<H", i) for i in btn_units
    )

    # 内部类 Main$1：构造器与 onClick
    init_units = [0x1070, M_OBJ_INIT, 0x0000, 0x000E]  # invoke-direct {v0}, Object.<init>V; return-void
    code_init = struct.pack("<HHHHII", 1, 1, 0, 0, 0, len(init_units)) + b"".join(
        struct.pack("<H", i) for i in init_units
    )
    # onClick(View)V：registers=5, ins=2 → this=v3, view=v4
    oc_units = [
        0x0014, 0x0002, 0x7F02,           # const v0, 0x7f020002（标题 id）
        0x206E, M_FINDVIEW, 0x0003,       # invoke-virtual {v3(this), v0}, findViewById
        0x010C,                           # move-result-object v1
        0x021A, s_index["监听器回调成功"],  # const-string v2, "..."
        0x206E, M_SETTEXT, 0x0021,        # invoke-virtual {v1, v2}, setText
        0x000E,                           # return-void
    ]
    code_onclick = struct.pack("<HHHHII", 5, 2, 0, 0, 0, len(oc_units)) + b"".join(
        struct.pack("<H", i) for i in oc_units
    )

    w = Writer()
    w.raw(b"\x00" * 0x70)  # header 占位，最后回填

    # string_ids
    str_off_pos = w.here()
    w.raw(b"\x00" * (4 * len(strings)))
    str_offsets = []
    for s in strings:
        str_offsets.append(w.here())
        data = mutf8(s)
        w.raw(uleb(len(s)) + data + b"\x00")
    w.pad4()

    # type_ids
    type_off = w.here()
    for t in types:
        w.u32(t)

    # proto_ids
    proto_off = w.here()
    proto_param_off_pos = []
    for shorty, ret, params in protos:
        w.u32(shorty)
        w.u32(ret)
        proto_param_off_pos.append(w.here())
        w.u32(0)

    # method_ids
    method_off = w.here()
    for cls, proto, name in (methods + foreign + inner_methods + extra_methods + tail):
        w.u16(cls)
        w.u16(proto)
        w.u32(name)

    # type_list for (I)I
    param_lists = []
    for idx, (shorty, ret, params) in enumerate(protos):
        if not params:
            param_lists.append(0)
            continue
        w.pad4()
        off = w.here()
        w.u32(len(params))
        for p in params:
            w.u16(p)
        w.pad4()
        param_lists.append(off)

    # code_item 们
    code_offs = []
    for code in (code_answer, code_sum, code_sumarr, code_pick, code_probe, code_catch, code_oncreate, code_filled, code_fill, code_inst, code_class, code_flt, code_btn, code_vcall,
             code_init, code_onclick, code_base_greet, code_child_greet, code_child_init):
        w.pad4()
        code_offs.append(w.here())
        w.raw(code)

    # class_data（Main）
    w.pad4()
    class_data_main = w.here()
    w.raw(uleb(0))  # static fields
    w.raw(uleb(0))  # instance fields
    w.raw(uleb(len(methods)))  # direct methods
    w.raw(uleb(0))  # virtual methods
    prev = 0
    for i, (cls, proto, name) in enumerate(methods):
        diff = i - prev
        prev = i
        w.raw(uleb(diff))
        w.raw(uleb(0x0009))  # public static
        w.raw(uleb(code_offs[i]))
    w.pad4()

    # class_data（Main$1）：direct = <init>，virtual = onClick
    w.pad4()
    class_data_inner = w.here()
    w.raw(uleb(0))  # static fields
    w.raw(uleb(0))  # instance fields
    w.raw(uleb(1))  # direct methods：构造器
    w.raw(uleb(1))  # virtual methods：onClick
    w.raw(uleb(MI_INIT))
    w.raw(uleb(0x10001))  # public constructor
    w.raw(uleb(code_offs[len(methods)]))
    w.raw(uleb(MI_ONCLICK))  # virtual 列表从 0 起算，不是相对 direct 末尾
    w.raw(uleb(0x0001))  # public
    w.raw(uleb(code_offs[len(methods) + 1]))
    w.pad4()

    # class_data（Base）：virtual = greet
    w.pad4()
    class_data_base = w.here()
    w.raw(uleb(0))
    w.raw(uleb(0))
    w.raw(uleb(0))
    w.raw(uleb(1))
    w.raw(uleb(MBG))
    w.raw(uleb(0x0001))
    w.raw(uleb(code_offs[len(methods) + 2]))
    w.pad4()

    # class_data（Child）：direct = <init>，virtual = greet
    w.pad4()
    class_data_child = w.here()
    w.raw(uleb(0))
    w.raw(uleb(0))
    w.raw(uleb(1))
    w.raw(uleb(1))
    w.raw(uleb(MCI))
    w.raw(uleb(0x10001))
    w.raw(uleb(code_offs[len(methods) + 4]))
    w.raw(uleb(MCG))
    w.raw(uleb(0x0001))
    w.raw(uleb(code_offs[len(methods) + 3]))
    w.pad4()

    # 接口表：Main$1 implements View$OnClickListener
    w.pad4()
    iface_off = w.here()
    w.u32(1)
    w.u16(OL)
    w.pad4()

    # class_defs：Main 与 Main$1
    class_def_off = w.here()
    # Main
    w.u32(0)  # class_idx
    w.u32(0x0001)  # public
    w.u32(1)  # superclass Object
    w.u32(0)  # interfaces
    w.u32(s_index["Main.java"])  # source_file
    w.u32(0)  # annotations
    w.u32(class_data_main)
    w.u32(0)  # static_values
    # Main$1
    w.u32(MAIN1)
    w.u32(0x0001)
    w.u32(1)  # superclass Object
    w.u32(iface_off)
    w.u32(s_index["Main.java"])
    w.u32(0)
    w.u32(class_data_inner)
    w.u32(0)
    # Base
    w.u32(BASE)
    w.u32(0x0001)
    w.u32(1)  # superclass Object
    w.u32(0)
    w.u32(s_index["Base.java"])
    w.u32(0)
    w.u32(class_data_base)
    w.u32(0)
    # Child：superclass = Base
    w.u32(CHILD)
    w.u32(0x0001)
    w.u32(BASE)
    w.u32(0)
    w.u32(s_index["Child.java"])
    w.u32(0)
    w.u32(class_data_child)
    w.u32(0)

    # 文件头与表项偏移回填
    blob = bytearray(w.b)
    file_size = len(blob)
    header = bytearray(0x70)
    header[0:8] = b"dex\n035\x00"
    # 回填 string_ids 与 proto 参数表偏移
    for i, o in enumerate(str_offsets):
        struct.pack_into("<I", blob, str_off_pos + 4 * i, o)
    for pos, off in zip(proto_param_off_pos, param_lists):
        struct.pack_into("<I", blob, pos, off)

    struct.pack_into("<I", header, 32, file_size)
    struct.pack_into("<I", header, 36, 0x70)
    struct.pack_into("<I", header, 40, 0x12345678)
    struct.pack_into("<I", header, 56, len(strings))
    struct.pack_into("<I", header, 60, str_off_pos)
    struct.pack_into("<I", header, 64, len(types))
    struct.pack_into("<I", header, 68, type_off)
    struct.pack_into("<I", header, 72, len(protos))
    struct.pack_into("<I", header, 76, proto_off)
    struct.pack_into("<I", header, 80, 0)
    struct.pack_into("<I", header, 84, 0)
    struct.pack_into(
        "<I", header, 88, len(methods) + len(foreign) + len(inner_methods) + len(extra_methods) + len(tail)
    )
    struct.pack_into("<I", header, 92, method_off)
    struct.pack_into("<I", header, 96, 4)  # class_defs_size
    struct.pack_into("<I", header, 100, class_def_off)
    struct.pack_into("<I", header, 104, file_size - 0x70)  # data_size
    struct.pack_into("<I", header, 108, 0x70)  # data_off

    blob[0:0x70] = header
    digest = hashlib.sha1(bytes(blob[32:])).digest()
    blob[12:32] = digest
    checksum = zlib.adler32(bytes(blob[12:])) & 0xFFFFFFFF
    struct.pack_into("<I", blob, 8, checksum)
    return bytes(blob), {m[2]: i for i, m in enumerate(methods)}, s_index


# ---------- AXML ----------
def build_axml():
    strings = [
        "manifest",
        "package",
        "com.zgf.demo",
        "versionCode",
        "versionName",
        "1.0",
        "application",
        "label",
        "Hello",
        "activity",
        "name",
        ".Main",
        "intent-filter",
        "action",
        "android.intent.action.MAIN",
        "category",
        "android.intent.category.LAUNCHER",
    ]
    idx = {s: i for i, s in enumerate(strings)}

    def start_element(name, attrs):
        body = bytearray()
        for aname, value, dtype in attrs:
            if dtype == 3:
                raw = idx[value]
                data_type, data = 0x03, idx[value]
            else:
                raw = 0xFFFFFFFF
                data_type, data = 0x10, int(value)
            body += struct.pack("<III", 0xFFFFFFFF, idx[aname], raw)
            body += struct.pack("<HBBI", 8, 0, data_type, data)
        # header 16 = type/hs/size(8) + line(4) + comment(4)
        size = 16 + 20 + len(body)
        head = struct.pack("<HHI", 0x0102, 16, size) + struct.pack("<II", 0, 0xFFFFFFFF)
        ext = struct.pack("<IIHHHHHH", 0xFFFFFFFF, idx[name], 20, 20, len(attrs), 0, 0, 0)
        return head + ext + bytes(body)

    def end_element(name):
        return struct.pack("<HHIIIII", 0x0103, 16, 24, 0, 0xFFFFFFFF, 0xFFFFFFFF, idx[name])

    # consts
    TYPE_STRING = 3
    TYPE_INT = 0x10

    nodes = bytearray()
    nodes += start_element("manifest", [("package", "com.zgf.demo", TYPE_STRING), ("versionCode", "1", TYPE_INT), ("versionName", "1.0", TYPE_STRING)])
    nodes += start_element("application", [("label", "Hello", TYPE_STRING)])
    nodes += start_element("activity", [("name", ".Main", TYPE_STRING)])
    nodes += start_element("intent-filter", [])
    nodes += start_element("action", [("name", "android.intent.action.MAIN", TYPE_STRING)])
    nodes += end_element("action")
    nodes += start_element("category", [("name", "android.intent.category.LAUNCHER", TYPE_STRING)])
    nodes += end_element("category")
    nodes += end_element("intent-filter")
    nodes += end_element("activity")
    nodes += end_element("application")
    nodes += end_element("manifest")

    # 字符串池
    data = bytearray()
    offsets = []
    for s in strings:
        offsets.append(len(data))
        units = s.encode("utf-16-le")
        data += struct.pack("<H", len(s)) + units + b"\x00\x00"
    strings_start = 28 + 4 * len(strings)
    pool = struct.pack(
        "<HHIIIIII",
        0x0001,
        28,
        28 + 4 * len(strings) + len(data),
        len(strings),
        0,
        0,
        strings_start,
        0,
    )
    for o in offsets:
        pool += struct.pack("<I", o)
    pool += bytes(data)

    body = bytes(pool) + bytes(nodes)
    return struct.pack("<HHI", 0x0003, 8, 8 + len(body)) + body


def spool_utf8(strings):
    """RES_STRING_POOL（UTF-8 编码），用来验证解析器的 UTF-8 分支"""
    data = bytearray()
    offsets = []
    for s in strings:
        offsets.append(len(data))
        raw = s.encode("utf-8")
        chars = len(s)
        if chars > 0x7F:  # 长度高位写法
            data += bytes([0x80 | (chars >> 8), chars & 0xFF])
        else:
            data += bytes([chars])
        if len(raw) > 0x7F:
            data += bytes([0x80 | (len(raw) >> 8), len(raw) & 0xFF])
        else:
            data += bytes([len(raw)])
        data += raw + b"\x00"
    body_start = 28 + 4 * len(strings)
    total = body_start + len(data)
    pad = (-total) % 4
    pool = struct.pack(
        "<HHIIIIII", 0x0001, 28, total + pad, len(strings), 0, 0x100, body_start, 0
    )
    for o in offsets:
        pool += struct.pack("<I", o)
    return pool + bytes(data) + b"\x00" * pad


def spool_utf16(strings):
    """RES_STRING_POOL（UTF-16 编码）"""
    data = bytearray()
    offsets = []
    for s in strings:
        offsets.append(len(data))
        data += struct.pack("<H", len(s)) + s.encode("utf-16-le") + b"\x00\x00"
    body_start = 28 + 4 * len(strings)
    total = body_start + len(data)
    pad = (-total) % 4
    pool = struct.pack(
        "<HHIIIIII", 0x0001, 28, total + pad, len(strings), 0, 0, body_start, 0
    )
    for o in offsets:
        pool += struct.pack("<I", o)
    return pool + bytes(data) + b"\x00" * pad


def build_layout_axml():
    """res/layout/main.xml：LinearLayout 竖排 + 两个 TextView + 一个 Button（真实二进制 XML）"""
    strings = [
        "LinearLayout",          # 0
        "TextView",              # 1
        "Button",                # 2
        "text",                  # 3
        "id",                    # 4
        "onClick",               # 5
        "orientation",           # 6
        "vertical",              # 7
        "KiraX 2027 桌面",       # 8
        "@string/app_title",     # 9 走资源表引用，验证 @string 解析
        "点我",                  # 10
        "onBtnClick",            # 11
        "background",            # 12
        "@drawable/btn",         # 13 引用 9-patch 背景
        "textColor",             # 14
        "@color/accent",         # 15 引用颜色资源
        "style",                 # 16
        "@style/Title",          # 17 引用样式，验证 style 继承
        "padding",               # 18 尺寸属性
        "gravity",               # 19
        "center",                # 20
        "layout_height",         # 21
    ]
    pool = spool_utf16(strings)
    idx = {v: i for i, v in enumerate(strings)}

    def start(name, attrs):
        body = bytearray()
        for aname, kind, value in attrs:
            if kind == "ref":
                data_type, data = 0x01, value
            elif kind == "dim":
                num, unit = value
                bits = struct.unpack("<I", struct.pack("<f", num))[0] & 0xFFFFFF00
                data_type, data = 0x05, bits | unit
            else:
                data_type, data = 0x03, idx[value]
            body += struct.pack("<III", 0xFFFFFFFF, idx[aname], 0xFFFFFFFF)
            body += struct.pack("<HBBI", 8, 0, data_type, data)
        size = 16 + 20 + len(body)
        head = struct.pack("<HHI", 0x0102, 16, size) + struct.pack("<II", 0, 0xFFFFFFFF)
        ext = struct.pack("<IIHHHHHH", 0xFFFFFFFF, idx[name], 20, 20, len(attrs), 0, 0, 0)
        return head + ext + bytes(body)

    def end(name):
        return struct.pack("<HHIIIII", 0x0103, 16, 24, 0, 0xFFFFFFFF, 0xFFFFFFFF, idx[name])

    nodes = bytearray()
    nodes += start("LinearLayout", [("orientation", "str", "vertical")])
    nodes += start(
        "TextView",
        [
            ("id", "ref", 0x7F020001),
            ("text", "str", "KiraX 2027 桌面"),
            ("textColor", "str", "@color/accent"),
        ],
    )
    nodes += end("TextView")
    nodes += start(
        "TextView",
        [
            ("id", "ref", 0x7F020002),
            ("text", "str", "@string/app_title"),
            ("style", "str", "@style/Title"),
            ("padding", "dim", (20.0, 1)),
            ("gravity", "str", "center"),
            ("layout_height", "dim", (120.0, 1)),
        ],
    )
    nodes += end("TextView")
    nodes += start(
        "Button",
        [
            ("id", "ref", 0x7F020003),
            ("text", "str", "点我"),
            ("onClick", "str", "onBtnClick"),
            ("background", "str", "@drawable/btn"),
        ],
    )
    nodes += end("Button")
    nodes += end("LinearLayout")

    body = pool + bytes(nodes)
    return struct.pack("<HHI", 0x0003, 8, 8 + len(body)) + body


def build_arsc():
    """resources.arsc：一个包（0x7f）、一个 layout 条目指向 res/layout/main.xml"""
    PKG_ID = 0x7F
    global_pool = spool_utf8(
        ["res/layout/main.xml", "KiraX 启动页", "res/drawable-x/btn.9.png", "已从资源表取到文案"]
    )
    type_pool = spool_utf8(["layout", "array", "string", "drawable", "color", "style"])
    key_pool = spool_utf8(
        ["main", "numbers", "app_title", "btn", "accent", "Title", "btn9", "greeting"]
    )

    # typeSpec：id=1，entryCount=1，flags[0]=0
    spec = struct.pack("<HHIBBHI", 0x0202, 16, 16 + 4, 1, 0, 0, 1) + struct.pack("<I", 0)

    # type：默认配置（configSize=64 全零）
    config = struct.pack("<I", 64) + b"\x00" * 60
    hsize = 20 + len(config)
    entry_count = 1
    entries_start = hsize + 4 * entry_count
    entry = struct.pack("<HHI", 8, 0, 0) + struct.pack("<HBBI", 8, 0, 0x03, 0)
    type_size = entries_start + len(entry)
    type_chunk = struct.pack(
        "<HHIBBHI", 0x0201, hsize, type_size, 1, 0, 0, entry_count
    )
    # 注意：上面这块头只有 16 字节，entriesStart 与 config 需要按真实顺序排
    type_chunk = struct.pack("<HHIBBHII", 0x0201, hsize, type_size, 1, 0, 0, entry_count, entries_start)
    type_chunk += config + struct.pack("<I", 0) + entry

    # 第二个类型 array：一个 bag 条目 array/numbers = {1, 2}
    spec2 = struct.pack("<HHIBBHI", 0x0202, 16, 16 + 4, 2, 0, 0, 1) + struct.pack("<I", 0)
    hsize2 = hsize
    entries_start2 = hsize2 + 4
    maps = b""
    for v in (1, 2):
        maps += struct.pack("<IHBBI", 0x01000000 + v, 8, 0, 0x10, v)
    entry2 = struct.pack("<HHIIII", 16, 0x0001, 1, 0, 2, 0)[:16] + struct.pack("<II", 0, 2)[:8] + maps
    # entry: size=16, flags=1, key=1(numbers), parent=0, count=2
    entry2 = struct.pack("<HHI", 16, 0x0001, 1) + struct.pack("<II", 0, 2) + maps
    type_size2 = entries_start2 + len(entry2)
    type_chunk2 = struct.pack("<HHIBBHII", 0x0201, hsize2, type_size2, 2, 0, 0, 1, entries_start2)
    type_chunk2 += config + struct.pack("<I", 0) + entry2

    # 第三个类型 string：app_title = "KiraX 启动页"（字符串池索引 1）
    # 第三个类型 string：app_title = "KiraX 启动页"，greeting = "已从资源表取到文案"
    spec3 = struct.pack("<HHIBBHI", 0x0202, 16, 24, 3, 0, 0, 2) + struct.pack("<II", 0, 0)
    entries_start3 = hsize + 8
    entry3 = struct.pack("<HHI", 8, 0, 2) + struct.pack("<HBBI", 8, 0, 0x03, 1)
    entry3b = struct.pack("<HHI", 8, 0, 7) + struct.pack("<HBBI", 8, 0, 0x03, 3)
    type_size3 = entries_start3 + len(entry3) + len(entry3b)
    type_chunk3 = struct.pack("<HHIBBHII", 0x0201, hsize, type_size3, 3, 0, 0, 2, entries_start3)
    type_chunk3 += config + struct.pack("<II", 0, len(entry3)) + entry3 + entry3b

    # 第四个类型 drawable：btn -> res/drawable-x/btn.png（字符串池索引 2）
    spec4 = struct.pack("<HHIBBHI", 0x0202, 16, 16 + 4, 4, 0, 0, 1) + struct.pack("<I", 0)
    entry4 = struct.pack("<HHI", 8, 0, 3) + struct.pack("<HBBI", 8, 0, 0x03, 2)
    type_size4 = hsize + 4 + len(entry4)
    type_chunk4 = struct.pack("<HHIBBHII", 0x0201, hsize, type_size4, 4, 0, 0, 1, hsize + 4)
    type_chunk4 += config + struct.pack("<I", 0) + entry4

    # 第五个类型 color：accent = #ffe8b04b（ARGB）
    spec5 = struct.pack("<HHIBBHI", 0x0202, 16, 16 + 4, 5, 0, 0, 1) + struct.pack("<I", 0)


    entry5 = struct.pack("<HHI", 8, 0, 4) + struct.pack("<HBBI", 8, 0, 0x1C, 0xFFE8B04B)
    type_size5 = hsize + 4 + len(entry5)
    type_chunk5 = struct.pack("<HHIBBHII", 0x0201, hsize, type_size5, 5, 0, 0, 1, hsize + 4)
    type_chunk5 += config + struct.pack("<I", 0) + entry5

    spec6 = struct.pack("<HHIBBHI", 0x0202, 16, 16 + 4, 6, 0, 0, 1) + struct.pack("<I", 0)
    # 第六个类型 style：Title 继承上面什么都没有的父级，给出 textColor 与 textSize 18sp
    bits18 = struct.unpack("<I", struct.pack("<f", 18.0))[0] & 0xFFFFFF00
    maps = struct.pack("<I", 0x01010098) + struct.pack("<HBBI", 8, 0, 0x01, 0x7F050000)
    maps += struct.pack("<I", 0x01010095) + struct.pack("<HBBI", 8, 0, 0x05, bits18 | 0x02)
    entry6 = struct.pack("<HHI", 8, 0x0001, 5) + struct.pack("<I", 0) + struct.pack("<I", 2) + maps
    type_size6 = hsize + 4 + len(entry6)
    type_chunk6 = struct.pack("<HHIBBHII", 0x0201, hsize, type_size6, 6, 0, 0, 1, hsize + 4)
    type_chunk6 += config + struct.pack("<I", 0) + entry6


    pkg_body = (type_pool + key_pool + spec + type_chunk + spec2 + type_chunk2
                + spec3 + type_chunk3 + spec4 + type_chunk4 + spec5 + type_chunk5
                + spec6 + type_chunk6)
    pkg_hsize = 288
    pkg_size = pkg_hsize + len(pkg_body)
    pkg = struct.pack("<HHII", 0x0200, pkg_hsize, pkg_size, PKG_ID)
    pkg += "com.zgf.demo".encode("utf-16-le").ljust(256, b"\x00")
    pkg += struct.pack("<IIIII", 288, 7, 288 + len(type_pool), 7, 0)
    pkg += pkg_body

    body = global_pool + pkg
    return struct.pack("<HHII", 0x0002, 12, 12 + len(body), 1) + body


def build_png(w=8, h=8, rgb=(28, 42, 66)):
    """标准库手写一张纯色 PNG，用来验证 drawable 资源能被取出"""
    import zlib
    raw = b""
    for _ in range(h):
        raw += b"\x00" + bytes(rgb) * w
    def chunk(tag, data):
        return (struct.pack(">I", len(data)) + tag + data
                + struct.pack(">I", zlib.crc32(tag + data) & 0xFFFFFFFF))
    ihdr = struct.pack(">IIBBBBB", w, h, 8, 2, 0, 0, 0)
    return (b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", ihdr)
            + chunk(b"IDAT", zlib.compress(raw, 9)) + chunk(b"IEND", b""))


def build_png9(w=12, h=12, rgb=(28, 42, 66)):
    """9-patch：1px 黑边标记可拉伸段（左边/上边）与内容区（右边/下边）"""
    import zlib
    rows = []
    for y in range(h):
        row = []
        for x in range(w):
            if x == 0 or y == 0 or x == w - 1 or y == h - 1:
                row.append((0, 0, 0))
            else:
                row.append(rgb)
        rows.append(row)
    # 上边可拉伸段 1..w-2
    for x in range(1, w - 1):
        rows[0][x] = (0, 0, 0)
    # 左边可拉伸段 1..h-2
    for y in range(1, h - 1):
        rows[y][0] = (0, 0, 0)
    # 下边内容区 3..w-3，右边内容区 3..h-3
    for x in range(3, w - 3):
        rows[h - 1][x] = (0, 0, 0)
    for y in range(3, h - 3):
        rows[y][w - 1] = (0, 0, 0)
    raw = b""
    for row in rows:
        raw += b"\x00" + b"".join(bytes(c) for c in row)

    def chunk(tag, data):
        return (struct.pack(">I", len(data)) + tag + data
                + struct.pack(">I", zlib.crc32(tag + data) & 0xFFFFFFFF))

    ihdr = struct.pack(">IIBBBBB", w, h, 8, 2, 0, 0, 0)
    return (b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", ihdr)
            + chunk(b"IDAT", zlib.compress(raw, 9)) + chunk(b"IEND", b""))


def main():
    dex, m_idx, s = build_dex()
    axml = build_axml()
    os.makedirs(os.path.dirname(OUT), exist_ok=True)
    with zipfile.ZipFile(OUT, "w", zipfile.ZIP_DEFLATED) as z:
        z.writestr("AndroidManifest.xml", axml)
        z.writestr("classes.dex", dex)
        z.writestr("res/layout/main.xml", build_layout_axml())
        z.writestr("res/drawable-x/btn.9.png", build_png9())
        z.writestr("resources.arsc", build_arsc())
    print("wrote", os.path.abspath(OUT), os.path.getsize(OUT), "bytes")
    print("methods:", {k: v for k, v in m_idx.items()})


if __name__ == "__main__":
    main()
