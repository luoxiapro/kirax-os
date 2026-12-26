//! 卓工坊（ZhuoGongFang）命令行：APK 解析、兼容性评估、转换为 KiraX OS 应用包。
//!
//! 用法：
//!   zgf inspect <app.apk> [--json]
//!   zgf convert <app.apk> [-o app.zgf] [--kir app.kir]

use zhuogongfang::{package, report::ApkReport};

fn usage() {
    println!("卓工坊 0.1.0 - APK 解析与 KiraX OS 应用包转换");
    println!();
    println!("用法：");
    println!("  zgf inspect <app.apk> [--json]        解析 APK，输出清单与兼容性报告");
    println!("  zgf convert <app.apk> [-o out.zgf]    转换为卓工坊应用包（默认同名 .zgf）");
    println!("              [--kir out.kir]         同时导出 .kir 转译骨架");
    println!("  zgf --version");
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
        other => {
            eprintln!("未知命令: {}", other);
            usage();
            std::process::exit(2);
        }
    }
}
