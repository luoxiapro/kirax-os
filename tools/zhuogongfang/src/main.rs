//! 卓工坊（ZhuoGongFang）命令行：APK 解析、兼容性评估、转换为 KiraX OS 应用包。
//!
//! 用法：
//!   zgf inspect <app.apk> [--json]
//!   zgf convert <app.apk> [-o app.zgf] [--kir app.kir]
//!   zgf run <app.apk> [--list] [--class C --method M --proto (I)I] [--args 1,2]

use zhuogongfang::{arsc, package, report::ApkReport, run};

fn usage() {
    println!("卓工坊 0.1.0 - APK 解析与 KiraX OS 应用包转换");
    println!();
    println!("用法：");
    println!("  zgf inspect <app.apk> [--json]        解析 APK，输出清单与兼容性报告");
    println!("  zgf convert <app.apk> [-o out.zgf]    转换为卓工坊应用包（默认同名 .zgf）");
    println!("              [--kir out.kir]         同时导出 .kir 转译骨架");
    println!("  zgf run <app.apk> [--list]            列出可执行方法");
    println!("  zgf run <app.apk> --class C --method M [--proto (I)I] [--args 1,2]");
    println!("  zgf launch <app.apk> --activity C      走 onCreate / onResume 生命周期");
    println!("  zgf dex <app.apk>                     列出 classes*.dex 及各自类/方法数");
    println!("  zgf res <app.apk> [--id 0x7f020000]   列出资源表条目（含 bag 多值资源）");
    println!("  zgf drawable <app.apk> --id R -o f.png 取出 drawable 文件型资源");
    println!("  zgf click <app.apk> --activity C --id 0x7f020003");
    println!("                                         按资源 id 点控件，执行 XML 上的 onClick");
    println!("                                         在解释器里真正执行该方法");
    println!("  zgf --version");
}

fn parse_num(s: &str) -> u32 {
    let t = s.trim();
    if let Some(hex) = t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")) {
        u32::from_str_radix(hex, 16).unwrap_or(0)
    } else {
        t.parse().unwrap_or(0)
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.is_empty() {
        usage();
        std::process::exit(2);
    }
    match args[0].as_str() {
        "--version" | "-V" => println!("zgf 0.1.0 (ZhuoGongFang)"),
        "--help" | "-h" => usage(),
        "inspect" => {
            let Some(apk) = args.get(1) else {
                eprintln!("缺少 APK 路径");
                std::process::exit(2);
            };
            let json = args.iter().any(|a| a == "--json");
            match ApkReport::load(apk) {
                Ok((rep, _icon, _raw)) => {
                    if json {
                        println!("{}", rep.to_json());
                    } else {
                        print!("{}", rep.to_text());
                    }
                }
                Err(e) => {
                    eprintln!("解析失败: {}", e);
                    std::process::exit(1);
                }
            }
        }
        "dex" => {
            let Some(apk) = args.get(1) else {
                eprintln!("缺少 APK 路径");
                std::process::exit(2);
            };
            match run::open_apk(apk) {
                Ok((zip, _primary)) => match run::dex_set(&zip) {
                    Ok(set) => {
                        println!("dex 共 {} 个", set.len());
                        for (name, bytes) in &set {
                            match kirax_dex::dex::DexFile::parse(bytes) {
                                Ok(d) => {
                                    let with_code = d.methods.iter().filter(|m| m.code_off >= 0).count();
                                    println!(
                                        "  {}  {:>8} 字节  类 {}  方法 {}（有字节码 {}）",
                                        name,
                                        bytes.len(),
                                        d.class_count,
                                        d.methods.len(),
                                        with_code
                                    );
                                }
                                Err(e) => println!("  {}  {:?}", name, e),
                            }
                        }
                        if set.len() > 1 {
                            println!("  注：运行时目前加载第一个 dex 执行，跨 dex 调用尚未接通");
                        }
                    }
                    Err(e) => {
                        eprintln!("读取 dex 失败: {}", e);
                        std::process::exit(1);
                    }
                },
                Err(e) => {
                    eprintln!("解析失败: {}", e);
                    std::process::exit(1);
                }
            }
        }
        "res" => {
            let Some(apk) = args.get(1) else {
                eprintln!("缺少 APK 路径");
                std::process::exit(2);
            };
            match run::open_apk(apk) {
                Ok((zip, _)) => match zip.read_name("resources.arsc") {
                    Ok(raw) => match arsc::parse(&raw) {
                        Ok(table) => {
                            let want: Option<u32> = args
                                .iter()
                                .position(|a| a == "--id")
                                .and_then(|i| args.get(i + 1))
                                .map(|v| parse_num(v));
                            let mut keys: Vec<u32> = table.keys().copied().collect();
                            keys.sort();
                            println!("资源条目 {} 个", keys.len());
                            for k in keys {
                                if let Some(w) = want {
                                    if w != k {
                                        continue;
                                    }
                                }
                                let e = &table[&k];
                                println!("  #{:#010x}  {}/{} = {}", k, e.type_name, e.key, e.value.as_str());
                            }
                        }
                        Err(e) => {
                            eprintln!("资源表解析失败: {}", e);
                            std::process::exit(1);
                        }
                    },
                    Err(e) => {
                        eprintln!("没有 resources.arsc: {}", e);
                        std::process::exit(1);
                    }
                },
                Err(e) => {
                    eprintln!("解析失败: {}", e);
                    std::process::exit(1);
                }
            }
        }
        "drawable" => {
            // 把 drawable/文件型资源从 APK 里取出来落盘（不解码，交给渲染器）
            let Some(apk) = args.get(1) else {
                eprintln!("缺少 APK 路径");
                std::process::exit(2);
            };
            let id = args
                .iter()
                .position(|a| a == "--id")
                .and_then(|i| args.get(i + 1))
                .map(|v| parse_num(v))
                .unwrap_or(0x7f04_0000);
            let out = args
                .iter()
                .position(|a| a == "-o" || a == "--out")
                .and_then(|i| args.get(i + 1))
                .cloned()
                .unwrap_or_else(|| format!("drawable-{:#010x}.bin", id));
            match run::open_apk(apk) {
                Ok((zip, _)) => match zip.read_name("resources.arsc") {
                    Ok(raw) => match arsc::parse(&raw) {
                        Ok(table) => match arsc::resolve_value(&table, id) {
                            Some(arsc::Val::Str(p)) if p.starts_with("res/") => {
                                match zip.read_name(&p) {
                                    Ok(bytes) => {
                                        if let Err(e) = std::fs::write(&out, &bytes) {
                                            eprintln!("写不了 {}: {}", out, e);
                                            std::process::exit(1);
                                        }
                                        println!(
                                            "#{:#010x} {} -> {}（{} 字节，PNG 签名 {}）",
                                            id,
                                            p,
                                            out,
                                            bytes.len(),
                                            if bytes.starts_with(b"\x89PNG") { "是" } else { "否" }
                                        );
                                        if p.ends_with(".9.png") {
                                            println!("  九宫格：已识别标记边，渲染时按内容区内边距处理");
                                        }
                                    }
                                    Err(e) => {
                                        eprintln!("读不到 {}: {}", p, e);
                                        std::process::exit(1);
                                    }
                                }
                            }
                            Some(arsc::Val::Color(c)) => {
                                println!("#{:#010x} 是颜色 #{:08x}，无需取文件", id, c);
                            }
                            Some(v) => println!("#{:#010x} 不是文件型资源：{}", id, v.as_str()),
                            None => {
                                eprintln!("资源 #{:#010x} 不存在", id);
                                std::process::exit(1);
                            }
                        },
                        Err(e) => {
                            eprintln!("资源表解析失败: {}", e);
                            std::process::exit(1);
                        }
                    },
                    Err(e) => {
                        eprintln!("没有 resources.arsc: {}", e);
                        std::process::exit(1);
                    }
                },
                Err(e) => {
                    eprintln!("解析失败: {}", e);
                    std::process::exit(1);
                }
            }
        }
        "convert" => {
            let Some(apk) = args.get(1) else {
                eprintln!("缺少 APK 路径");
                std::process::exit(2);
            };
            let mut out = None;
            let mut kir = None;
            let mut i = 2;
            while i < args.len() {
                match args[i].as_str() {
                    "-o" | "--out" => {
                        out = args.get(i + 1).cloned();
                        i += 2;
                    }
                    "--kir" => {
                        kir = args.get(i + 1).cloned();
                        i += 2;
                    }
                    other => {
                        eprintln!("未知参数: {}", other);
                        std::process::exit(2);
                    }
                }
            }
            let out = out.unwrap_or_else(|| {
                let stem = std::path::Path::new(apk)
                    .file_stem()
                    .map(|s| s.to_string_lossy().into_owned())
                    .unwrap_or_else(|| "app".into());
                format!("{}.zgf", stem)
            });
            match ApkReport::load(apk) {
                Ok((rep, icon, raw)) => {
                    let meta = rep.to_json();
                    let pkg = package::build(meta.as_bytes(), &icon, &raw);
                    if let Err(e) = std::fs::write(&out, &pkg) {
                        eprintln!("写 {} 失败: {}", out, e);
                        std::process::exit(1);
                    }
                    println!("已生成 {}", out);
                    println!("  包名      {}", rep.facts.package);
                    println!("  版本      {} ({})", rep.facts.version_name, rep.facts.version_code);
                    println!("  图标      {} 字节", icon.len());
                    println!("  容器      {} 字节（meta {} / icon {} / apk {}）",
                        pkg.len(), meta.len(), icon.len(), raw.len());
                    if let Some(k) = kir {
                        let kir_res = (|| -> Result<String, String> {
                            let apk = apkcompat::Apk::parse(&raw).map_err(|e| format!("{:?}", e))?;
                            let e = apk.find("classes.dex").map_err(|e| format!("{:?}", e))?;
                            let dex = apk.extract(e).map_err(|e| format!("{:?}", e))?;
                            apkcompat::dexcompat::dex_to_kir(&dex, &rep.facts.package)
                                .map_err(|e| format!("{:?}", e))
                        })();
                        match kir_res {
                            Ok(text) => match std::fs::write(&k, text.as_bytes()) {
                                Ok(_) => println!("  转译骨架  {}（{} 行）", k, text.lines().count()),
                                Err(e) => eprintln!("写 {} 失败: {}", k, e),
                            },
                            Err(e) => eprintln!("DEX 转译失败: {}", e),
                        }
                    }
                }
                Err(e) => {
                    eprintln!("解析失败: {}", e);
                    std::process::exit(1);
                }
            }
        }
        "ui" => {
            let Some(apk) = args.get(1) else {
                eprintln!("缺少 APK 路径");
                std::process::exit(2);
            };
            let mut activity = String::new();
            let mut i = 2;
            while i < args.len() {
                match args[i].as_str() {
                    "--activity" => {
                        activity = args.get(i + 1).cloned().unwrap_or_default();
                        i += 2;
                    }
                    other => {
                        if activity.is_empty() {
                            activity = other.to_string();
                        }
                        i += 1;
                    }
                }
            }
            match zhuogongfang::run::ui(apk, if activity.is_empty() { "com.zgf.demo.Main" } else { &activity }) {
                Ok(json) => println!("{}", json),
                Err(e) => {
                    eprintln!("{}", e);
                    std::process::exit(1);
                }
            }
        }
        "click" => {
            let Some(apk) = args.get(1) else {
                eprintln!("缺少 APK 路径");
                std::process::exit(2);
            };
            let mut activity = String::new();
            let mut id: u32 = 0;
            let mut i = 2;
            while i < args.len() {
                match args[i].as_str() {
                    "--activity" => {
                        activity = args.get(i + 1).cloned().unwrap_or_default();
                        i += 2;
                    }
                    "--id" => {
                        id = parse_num(args.get(i + 1).map(|s| s.as_str()).unwrap_or(""));
                        i += 2;
                    }
                    other => {
                        if activity.is_empty() {
                            activity = other.to_string();
                        }
                        i += 1;
                    }
                }
            }
            if id == 0 {
                eprintln!("缺少控件 id（--id 0x7f020003）");
                std::process::exit(2);
            }
            match run::click(apk, &activity, id) {
                Ok((json, log)) => {
                    for l in log.iter().filter(|l| l.contains("findViewById") || l.contains("setText") || l.contains("click")) {
                        println!("  [native] {}", l);
                    }
                    println!("{}", json);
                }
                Err(e) => {
                    eprintln!("{}", e);
                    std::process::exit(1);
                }
            }
        }
        "launch" => {
            let Some(apk) = args.get(1) else {
                eprintln!("缺少 APK 路径");
                std::process::exit(2);
            };
            let mut activity = String::new();
            let mut i = 2;
            while i < args.len() {
                match args[i].as_str() {
                    "--activity" => {
                        activity = args.get(i + 1).cloned().unwrap_or_default();
                        i += 2;
                    }
                    other => {
                        if activity.is_empty() {
                            activity = other.to_string();
                        }
                        i += 1;
                    }
                }
            }
            if activity.is_empty() {
                eprintln!("缺少 Activity 类名（--activity com.zgf.demo.Main）");
                std::process::exit(2);
            }
            match run::launch(apk, &activity) {
                Ok(lines) => {
                    for l in lines {
                        println!("{}", l);
                    }
                }
                Err(e) => {
                    eprintln!("{}", e);
                    std::process::exit(1);
                }
            }
        }
        "run" => {
            let Some(apk) = args.get(1) else {
                eprintln!("缺少 APK 路径");
                std::process::exit(2);
            };
            let mut list_only = false;
            let mut class = None;
            let mut method = None;
            let mut proto = String::from("()I");
            let mut call_args: Vec<i32> = Vec::new();
            let mut i = 2;
            while i < args.len() {
                match args[i].as_str() {
                    "--list" => {
                        list_only = true;
                        i += 1;
                    }
                    "--class" => {
                        class = args.get(i + 1).cloned();
                        i += 2;
                    }
                    "--method" => {
                        method = args.get(i + 1).cloned();
                        i += 2;
                    }
                    "--proto" => {
                        proto = args.get(i + 1).cloned().unwrap_or(proto);
                        i += 2;
                    }
                    "--args" => {
                        let raw = args.get(i + 1).cloned().unwrap_or_default();
                        call_args = raw
                            .split(',')
                            .filter(|s| !s.trim().is_empty())
                            .map(|s| s.trim().parse::<i32>().unwrap_or(0))
                            .collect();
                        i += 2;
                    }
                    other => {
                        eprintln!("未知参数: {}", other);
                        std::process::exit(2);
                    }
                }
            }
            if list_only {
                match run::list(apk) {
                    Ok(rows) => {
                        println!("{:<36} {:<22} {:<12} {}", "类", "方法", "原型", "状态");
                        for r in rows.iter().filter(|r| r.is_static && r.has_code) {
                            println!(
                                "{:<36} {:<22} {:<12} 静态/有字节码",
                                r.class, r.name, r.proto
                            );
                        }
                        println!("\n共 {} 个方法，其中静态且有字节码 {} 个",
                            rows.len(),
                            rows.iter().filter(|r| r.is_static && r.has_code).count());
                    }
                    Err(e) => {
                        eprintln!("{}", e);
                        std::process::exit(1);
                    }
                }
                return;
            }
            let (cls, m, p) = match (class, method) {
                (Some(c), Some(m)) => (c, m, proto.clone()),
                _ => match run::pick_autorun(apk) {
                    Ok(Some(r)) => {
                        println!("自动选择入口：{}{}{}", r.class, r.name, r.proto);
                        (r.class, r.name, r.proto)
                    }
                    Ok(None) => {
                        eprintln!("这个 APK 里没有可自动执行的静态无参方法，请用 --class/--method/--proto 指定");
                        std::process::exit(1);
                    }
                    Err(e) => {
                        eprintln!("{}", e);
                        std::process::exit(1);
                    }
                },
            };
            match run::run(apk, &cls, &m, &p, &call_args) {
                Ok(o) => {
                    println!("执行 {}", o.class);
                    println!("  {} {}  参数 {:?}", o.method, o.proto, call_args);
                    println!("  返回 {}", o.exit);
                }
                Err(e) => {
                    eprintln!("{}", e);
                    std::process::exit(1);
                }
            }
        }
        other => {
            eprintln!("未知命令: {}", other);
            usage();
            std::process::exit(2);
        }
    }
}
