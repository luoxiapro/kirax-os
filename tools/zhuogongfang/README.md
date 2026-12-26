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
- 兼容性阻碍项如实列出，不美化

## 用法

```bash
cd tools/zhuogongfang
cargo build --release
./target/release/zgf inspect app.apk            # 人读报告
./target/release/zgf inspect app.apk --json     # 机器读报告
./target/release/zgf convert app.apk -o app.zgf --kir app.kir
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
阻碍项必须写明「运行时未实现」。

## 顺手修的一个真 bug

`apps/apkcompat` 的字符串池偏移原先按「UTF-16 池 = u16 单位」乘 2 处理，
而 AOSP 口径是**字节偏移**（UTF-8 / UTF-16 都一样）。用自己的 APK 一试就整体越界，
报 `BadBinaryXml`。已改为字节偏移，并同步修正了它测试里手搓 AXML 的偏移算法
（fixture 原来按 u16 单位写，等于把 bug 固化进了测试）。修完 `apkcompat` 3+6+6 个测试全绿。

## 集成

- 命令行：`zgf`
- KiraX Studio：工具栏「卓工坊」面板 → 解析（`zgf_inspect`）/ 转换（`zgf_convert`）
- KiraX OS：`apps/apkcompat` 继续负责桌面上安装与展示
