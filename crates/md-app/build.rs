//! 构建脚本：把图标与版本信息嵌进 Windows 可执行文件。
//!
//! 资源编译器在两种工具链下名字不同（GNU 用 `windres`，MSVC 用 `rc.exe`）。
//! 找不到就跳过并给出 cargo 警告——宁可少个图标，也不要让构建在别的机器上直接失败。

fn main() {
    println!("cargo:rerun-if-changed=../../assets/icon/icon.ico");

    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }

    if !have_resource_compiler() {
        println!("cargo:warning=未找到 windres 或 rc.exe，跳过 exe 图标嵌入（程序仍可正常使用运行时图标）");
        return;
    }

    let mut res = winres::WindowsResource::new();
    res.set_icon("../../assets/icon/icon.ico");
    res.set("FileDescription", "Rust Markdown 编辑器");
    res.set("ProductName", "MarkDownEditor-rs");
    res.set("OriginalFilename", "md-app.exe");
    res.set("LegalCopyright", "MIT License");
    res.set_language(0x0804); // 简体中文
    res.set_manifest(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<assembly xmlns="urn:schemas-microsoft-com:asm.v1" manifestVersion="1.0">
  <assemblyIdentity version="1.0.0.0" processorArchitecture="*" name="MarkDownEditor.rs" type="win32"/>
  <application xmlns="urn:schemas-microsoft-com:asm.v3">
    <windowsSettings>
      <dpiAwareness xmlns="http://schemas.microsoft.com/SMI/2016/WindowsSettings">permonitorv2,permonitor</dpiAwareness>
    </windowsSettings>
  </application>
</assembly>"#,
    );

    if let Err(err) = res.compile() {
        println!("cargo:warning=exe 图标嵌入失败：{err}");
        return;
    }

    // GNU 链接器只在需要解析符号时才会从静态库里取成员，而资源对象不带任何符号，
    // 于是 `-lresource` 会被整块丢弃（表现为 exe 里没有图标，系统显示默认图标）。
    // 这里把资源对象当普通输入文件直接交给链接器，确保它被包含进来。
    if let Ok(out_dir) = std::env::var("OUT_DIR") {
        let artifact = std::path::Path::new(&out_dir).join("resource.o");
        if artifact.exists() {
            println!("cargo:rustc-link-arg={}", artifact.display());
        }
    }
}

fn have_resource_compiler() -> bool {
    for tool in ["windres", "rc"] {
        let ok = std::process::Command::new(tool)
            .arg(if tool == "rc" { "/?" } else { "--version" })
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .map(|s| s.success())
            .unwrap_or(false);
        // rc.exe 的 /? 返回非零也算存在（行为视版本而定），只要能启动即可
        let launched = std::process::Command::new(tool)
            .arg(if tool == "rc" { "/?" } else { "--version" })
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .is_ok();
        if ok || launched {
            return true;
        }
    }
    false
}
