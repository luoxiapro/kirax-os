# 卓工坊（zgf）

把 Android APK 拆开看清楚，再封成 KiraX OS 能认的应用包。名字取「安卓应用的打包工坊」，
和系统里的 APK 兼容层（`apps/apkcompat`）是同一套解析口径，不是另起一套。

## 现在能做的（都是真跑过的）

- 读 ZIP/APK：EOCD → 中心目录 → 本地头，Store 与 Deflate 都支持
- 解 AndroidManifest.xml 二进制 XML：字符串池（UTF-8/UTF-16）→ 元素与属性流，
  带 typed value（`versionCode` 这类整型属性也能取到）
- 提取：包名、版本名/版本号、minSdk/targetSdk、入口 Activity（MAIN + LAUNCHER）、
  组件数量、权限列表、ABI 列表、原生库数量、dex 清单、图标 PNG
- DEX 统计调用 `apkcompat` 的引擎（类/方法/指令数、未实现 opcode），口径与系统内一致
- 输出 JSON 报告，前端与脚本都能直接吃
- 转换：`.zgf` 应用包（`meta + icon + apk`，带 crc32 校验），可选导出 `.kir` 转译骨架
- 运行：`zgf run` 取 `classes.dex` 交给 `kirax-dex` 解释器，直接执行静态方法（下面的实测数字）
- 兼容性阻碍项如实列出，不美化

## 用法

```bash
cd tools/zhuogongfang
cargo build --release
./target/release/zgf inspect app.apk            # 人读报告
./target/release/zgf inspect app.apk --json     # 机器读报告
./target/release/zgf convert app.apk -o app.zgf --kir app.kir
./target/release/zgf run app.apk --list                     # 看有哪些可跑方法
./target/release/zgf run app.apk                            # 自动选第一个静态无参方法
./target/release/zgf run app.apk --class com.x.Main --method sumTo --proto "(I)I" --args 100
```

对 KiraX Studio 自己的 APK（18.1 MB）实测输出：

```
包名      com.spaceos.studio
版本      0.1.0 (versionCode 1000)
SDK       最低 24 / 目标 36
入口      com.spaceos.studio.MainActivity
组件      活动 1 / 服务 0 / 广播 1 / 提供者 2
原生库    3 个，ABI：arm64-v8a, armeabi-v7a, x86_64
字节码    classes.dex 1965KB
DEX 统计  类 1965 / 方法 16439 / 指令 257909
```

`.kir` 骨架导出 291347 行（每行 = 地址 | 助记符 | 原始 code units，与 baksmali 口径同构）。

## 真跑字节码（`zgf run`）

`scripts/make-fixture.py` 现场造一个 989 字节的样本 APK（`AndroidManifest.xml` 是二进制 AXML，
`classes.dex` 里 `Lcom/zgf/demo/Main;` 有五个静态方法：常量、循环、数组、packed-switch、数组读写），
只用 Python 标准库，克隆下来就能复现：

```
$ ./target/debug/zgf run testdata/hello.apk --list
Lcom/zgf/demo/Main;  answer  ()I   静态/有字节码
Lcom/zgf/demo/Main;  sumTo   (I)I  静态/有字节码

$ ./target/debug/zgf run testdata/hello.apk
自动选择入口：Main.answer()I
返回 42（0x0000002a）

$ ./target/debug/zgf run testdata/hello.apk --class com.zgf.demo.Main --method sumTo --proto "(I)I" --args 100
返回 5050（0x000013ba）
```

`sumTo` 覆盖常量、`if-gt` 分支、`add-int/2addr`、`add-int/lit8`、`goto` 回跳、`return`；
`sumArr` 额外用 `new-array` + `aput` + `aget` + `array-length` 语义（先填 `arr[i-1]=i` 再累加，
`--args 100` 也是 5050）；`pick` 用 `packed-switch`（1→100、2→200、其余 -1）；`arrProbe` 只验数组读写往返。

```
$ ./target/debug/zgf run testdata/hello.apk --class com.zgf.demo.Main --method pick --proto "(I)I" --args 2
  返回 200（0x000000c8）
$ ./target/debug/zgf run testdata/hello.apk --class com.zgf.demo.Main --method sumArr --proto "(I)I" --args 100
  返回 5050（0x000013ba）
```

同时在 `crates/kirax-dex` 里把这份 `classes.dex` 存成 `testdata/hello.dex`，
`real_apk_dex_loop` 测试直接断言 `answer()=42 / sumTo(0)=0 / sumTo(10)=55 / sumTo(100)=5050`。

### 顺带修掉的三个解释器真 bug

1. `Inst = w >> 8` 只保留 byte1，原代码多处 `inst >> 8`、`inst >> 12` 恒为 0，
   半字节解码头全错。已按 DEX 规范统一（22t/22b/22s 的 A 是高半字节、B 是低半字节；
   35c 的个数是高半字节、G 是低半字节；22b 的 BB 在下一 unit 的高字节）。
2. **入参寄存器位置**：DEX 规定入参占**最后** `ins_size` 个寄存器 `v(registers-ins)`，
   原实现从 `v0` 开始拷，于是 `sumTo(100)` 恒返回 0（参数被 `const/4` 覆盖）。
3. `0x90..` 的 int binop 表从 `0x92` 起整体错位一格（`0x92` 写成 sub、`0x93` 写成 mul…），
   导致 `mul-int` 执行成 `sub-int`。已对齐规范：`0x90 add / 0x91 sub / 0x92 mul / … / 0x9a ushr`。

## 生命周期（`zgf launch`）

`zgf launch` 造一个 Activity 实例，调 `onCreate(Landroid/os/Bundle;)V`（传 null），有 `onResume()V` 再调，
并把 native 桩的每次调用结果打出来：

```
$ ./target/debug/zgf launch testdata/hello.apk --activity com.zgf.demo.Main
Lcom/zgf/demo/Main;: 造实例 v0 = this（对象句柄 1）
onCreate(Landroid/os/Bundle;)V <- savedInstanceState = null
onCreate 返回 void
  [native] StringBuilder.append("KiraX ") -> this
  [native] Integer.toString(2027) = "2027"
  [native] StringBuilder.append("2027") -> this
  [native] StringBuilder.toString() = "KiraX 2027"
  [native] String.length("KiraX 2027") = 10
```

方法体里是真实的 DEX 字节码：`new-instance` + `invoke-direct <init>` + 两次 `invoke-virtual append`
+ `invoke-static Integer.toString` + `invoke-virtual toString` + `move-result-object` + `String.length`。

## 仍然没做的（运行时的边界）

- 没有 Activity 生命周期、`Context`、`Looper`：`run` 只调静态方法，不跑界面
- 没有 Java 核心类库（`java.lang.String` 之外基本没有）、没有 `Object` 多态分派
- `filled-new-array` / `fill-array-data`、浮点、`const-class`、`instance-of` 仍报错
- 只有 `onCreate` / `onResume` 两个生命周期点，没有 `View` 树、`Context` 服务、`Handler`/`Looper`、Binder
- `resources.arsc` 未解析，图标之外的显示名仍只有资源引用 `@0x7f...`

## .zgf 容器格式

```
0   4   magic "ZGF1"
4   4   version (u32, 现在是 1)
8   4   meta_len
12  4   icon_len
16  4   apk_len
20  4   crc32(meta || icon || apk)
24  ... meta(json) | icon(png) | apk(原始字节)
```

`zgf convert` 写出的包能被 `package::open` 读回并校验；篡改任意一个字节都会判失败（有单测）。

## 明确没做的

- **运行时**：Activity 生命周期、Java 核心类库、Binder、JNI 桥都还没有，
  所以现在的「转换」是打包 + 静态评估，不等于能把 APK 跑起来。
  真跑起来要继续做 `apps/apkcompat` 路线图里的解释器与对象模型。
- **resources.arsc**：资源表还没解析，`android:label` 只能拿到资源引用
  （形如 `@0x7f0f001c`），显示名需要等资源表解析。
- 签名校验、split APK / AAB、ZIP64 都不支持。

## 测试

```bash
cargo test        # 1 个 crc32 单测 + 5 个端到端（真实样本 APK）
```

端到端覆盖：真实 Manifest 字段、JSON 配平、容器往返、容器篡改拒绝、
阻碍项必须写明「运行时未实现」。`kirax-dex` 另有一组解释器测试，
其中 `real_apk_dex_loop` 跑的就是 `testdata/hello.apk` 里那份真实 `classes.dex`。

## 顺手修的一个真 bug

`apps/apkcompat` 的字符串池偏移原先按「UTF-16 池 = u16 单位」乘 2 处理，
而 AOSP 口径是**字节偏移**（UTF-8 / UTF-16 都一样）。用自己的 APK 一试就整体越界，
报 `BadBinaryXml`。已改为字节偏移，并同步修正了它测试里手搓 AXML 的偏移算法
（fixture 原来按 u16 单位写，等于把 bug 固化进了测试）。修完 `apkcompat` 3+6+6 个测试全绿。

## 集成

- 命令行：`zgf`
- KiraX Studio：工具栏「卓工坊」面板 → 解析（`zgf_inspect`）/ 转换（`zgf_convert`）
- KiraX OS：`apps/apkcompat` 继续负责桌面上安装与展示
