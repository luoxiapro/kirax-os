//! 端到端测试：用仓库里真实的样本 APK 跑完整链路（ZIP → Manifest → DEX → 报告 → 容器）。

use std::path::PathBuf;
use zhuogongfang::package;
use zhuogongfang::report::ApkReport;
use zhuogongfang::run;

fn sample_apk() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../apps/apkcompat/testdata/sample.apk")
}

#[test]
fn parses_real_manifest_fields() {
    let (rep, _icon, raw) = ApkReport::load(sample_apk().to_str().unwrap()).expect("样本 APK 应能解析");
    assert_eq!(rep.facts.package, "com.pianshu.app");
    assert_eq!(rep.facts.min_sdk, Some(24));
    assert_eq!(rep.facts.target_sdk, Some(34));
    assert!(rep.facts.launcher.ends_with("MainActivity"), "入口: {}", rep.facts.launcher);
    assert!(rep.facts.permissions.iter().any(|p| p.ends_with("INTERNET")));
    assert!(!raw.is_empty());
    assert!(rep.dex_ok, "DEX 应能解码: {}", rep.dex_error);
    assert!(rep.classes > 0);
}

#[test]
fn report_json_is_well_formed() {
    let (rep, _icon, _raw) = ApkReport::load(sample_apk().to_str().unwrap()).unwrap();
    let json = rep.to_json();
    assert!(json.starts_with('{') && json.ends_with('}'));
    assert!(json.contains("\"package\":\"com.pianshu.app\""));
    assert!(json.contains("\"blockers\":["));
    // 括号配平，避免生成半截 JSON 给前端
    let mut depth = 0i32;
    let mut in_str = false;
    let mut esc = false;
    for c in json.chars() {
        if in_str {
            if esc {
                esc = false;
            } else if c == '\\' {
                esc = true;
            } else if c == '"' {
                in_str = false;
            }
            continue;
        }
        match c {
            '"' => in_str = true,
            '{' | '[' => depth += 1,
            '}' | ']' => depth -= 1,
            _ => {}
        }
    }
    assert_eq!(depth, 0);
}

#[test]
fn package_container_roundtrip() {
    let (rep, icon, raw) = ApkReport::load(sample_apk().to_str().unwrap()).unwrap();
    let meta = rep.to_json();
    let pkg = package::build(meta.as_bytes(), &icon, &raw);
    assert_eq!(&pkg[0..4], b"ZGF1");
    let opened = package::open(&pkg).expect("容器应能读回");
    assert_eq!(opened.meta, meta.as_bytes());
    assert_eq!(opened.icon, icon.as_slice());
    assert_eq!(opened.apk, raw.as_slice());
}

#[test]
fn corrupted_container_rejected() {
    let mut pkg = package::build(b"{}", b"", b"APKDATA");
    let last = pkg.len() - 1;
    pkg[last] ^= 0xFF;
    assert!(package::open(&pkg).is_err());
}

#[test]
fn blockers_mention_missing_runtime() {
    let (rep, _icon, _raw) = ApkReport::load(sample_apk().to_str().unwrap()).unwrap();
    let b = rep.blockers();
    assert!(b.iter().any(|x| x.contains("运行时")), "阻碍项应如实说明运行时未实现: {:?}", b);
}

#[test]
fn multi_dex_enumerated_in_order() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata");
    let (zip, _primary) = run::open_apk(dir.join("two-dex.apk").to_str().unwrap()).unwrap();
    let set = run::dex_set(&zip).unwrap();
    let names: Vec<&str> = set.iter().map(|(n, _)| n.as_str()).collect();
    assert_eq!(names, vec!["classes.dex", "classes2.dex"]);
    assert_eq!(set.len(), 2);
}

#[test]
fn primary_dex_is_lowest_ordinal() {
    use zhuogongfang::zip::dex_ordinal;
    assert_eq!(dex_ordinal("classes.dex"), 1);
    assert_eq!(dex_ordinal("classes2.dex"), 2);
    assert_eq!(dex_ordinal("classes10.dex"), 10);
    assert_eq!(dex_ordinal("classesX.dex"), u32::MAX);
}

#[test]
fn cross_dex_method_runs() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata");
    let out = run::run(
        dir.join("two-dex.apk").to_str().unwrap(),
        "com.zgf.demo.Extra",
        "extraProbe",
        "()I",
        &[],
    )
    .expect("第二个 dex 里的方法应能执行");
    assert_eq!(out.exit, "7（0x00000007）");
}

#[test]
fn arsc_bag_entry_parsed() {
    use zhuogongfang::arsc::{self, Val};
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata");
    let (zip, _) = run::open_apk(dir.join("hello.apk").to_str().unwrap()).unwrap();
    let raw = zip.read_name("resources.arsc").unwrap();
    let table = arsc::parse(&raw).unwrap();
    // 0x7f020000 = array/numbers，bag 两项，值为 1 与 2
    let e = table.get(&0x7f02_0000).expect("array/numbers 应存在");
    assert_eq!(e.type_name, "array");
    assert_eq!(e.key, "numbers");
    match &e.value {
        Val::Bag(parent, items) => {
            assert_eq!(*parent, 0);
            assert_eq!(items.len(), 2);
            assert_eq!(items[0].1, Val::Int(1));
            assert_eq!(items[1].1, Val::Int(2));
        }
        other => panic!("应是 bag，实际 {:?}", other),
    }
}

#[test]
fn string_ref_resolved_in_layout() {
    // 布局里 android:text="@string/app_title"，inflate 后应变成真实文本
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata");
    let json = run::ui(dir.join("hello.apk").to_str().unwrap(), "com.zgf.demo.Main").unwrap();
    assert!(json.contains("KiraX 启动页"), "json={}", json);
    assert!(!json.contains("@string/app_title"), "不应残留引用: {}", json);
}

#[test]
fn drawable_entry_points_to_file() {
    use zhuogongfang::arsc;
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata");
    let (zip, _) = run::open_apk(dir.join("hello.apk").to_str().unwrap()).unwrap();
    let table = arsc::parse(&zip.read_name("resources.arsc").unwrap()).unwrap();
    let v = arsc::resolve_value(&table, 0x7f04_0000).expect("drawable/btn 应存在");
    match v {
        arsc::Val::Str(p) => {
            assert_eq!(p, "res/drawable-x/btn.9.png");
            let bytes = zip.read_name(&p).unwrap();
            assert!(bytes.starts_with(b"\x89PNG"), "应是 PNG");
        }
        other => panic!("应是文件路径，实际 {:?}", other),
    }
}

#[test]
fn drawable_background_reaches_view_tree() {
    // Button 的 android:background="@drawable/btn" 应解成 png:<hex>，供渲染器铺图
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata");
    let json = run::ui(dir.join("hello.apk").to_str().unwrap(), "com.zgf.demo.Main").unwrap();
    assert!(json.contains("\"bg\":\"png9:89504e47"), "视图树里应带 9-patch 背景: {}", json);
}

#[test]
fn nine_patch_named_drawable_is_marked() {
    // 文件名 .9.png 的 drawable 走 png9 通道，交给渲染器剥标记边
    use zhuogongfang::arsc;
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata");
    let (zip, _) = run::open_apk(dir.join("hello.apk").to_str().unwrap()).unwrap();
    let table = arsc::parse(&zip.read_name("resources.arsc").unwrap()).unwrap();
    match arsc::resolve_value(&table, 0x7f04_0000).unwrap() {
        arsc::Val::Str(p) => {
            assert!(p.ends_with(".9.png"), "应是 9-patch 文件名: {}", p);
            assert!(zip.read_name(&p).unwrap().len() > 60);
        }
        other => panic!("应是文件路径，实际 {:?}", other),
    }
}

#[test]
fn color_resource_reaches_text() {
    // android:textColor="@color/accent" → fg:"#ffe8b04b"
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata");
    let json = run::ui(dir.join("hello.apk").to_str().unwrap(), "com.zgf.demo.Main").unwrap();
    assert!(json.contains("\"fg\":\"#ffe8b04b\""), "文字颜色应解出: {}", json);
}

#[test]
fn style_bag_supplies_defaults() {
    // style="@style/Title" → textColor/@color + textSize 18sp 落到控件上
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata");
    let json = run::ui(dir.join("hello.apk").to_str().unwrap(), "com.zgf.demo.Main").unwrap();
    assert!(json.contains("\"sp\":18"), "样式字号应生效: {}", json);
    assert_eq!(json.matches("\"fg\":\"#ffe8b04b\"").count(), 2, "两个文本都应为金色: {}", json);
}

#[test]
fn layout_padding_and_gravity_reach_tree() {
    // padding=20dp / gravity=center / layout_height=120dp 都要进视图树
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata");
    let json = run::ui(dir.join("hello.apk").to_str().unwrap(), "com.zgf.demo.Main").unwrap();
    assert!(json.contains("\"gravity\":\"center\""), "对齐方式应进树: {}", json);
    assert!(json.contains("\"h\":120"), "固定高度应进树: {}", json);
    assert!(json.contains("\"pad\":[20,20,20,20]"), "内边距应进树: {}", json);
}

#[test]
fn set_text_by_resource_id() {
    // Main.onCreate 里 setText(0x7f030001) 要走资源表，按钮文案变成 string/greeting
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata");
    let json = run::ui(dir.join("hello.apk").to_str().unwrap(), "com.zgf.demo.Main").unwrap();
    assert!(json.contains("已从资源表取到文案"), "按钮文案应来自资源表: {}", json);
}
