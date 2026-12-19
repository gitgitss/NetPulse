use std::fs;
use std::path::{Path, PathBuf};

fn mime_for(path: &Path) -> &'static str {
    match path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase().as_str() {
        "html" => "text/html; charset=utf-8",
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "json" => "application/json; charset=utf-8",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "ico" => "image/x-icon",
        "woff2" => "font/woff2",
        "woff" => "font/woff",
        "ttf" => "font/ttf",
        _ => "application/octet-stream",
    }
}

fn collect(root: &Path, dir: &Path, code: &mut String) {
    println!("cargo:rerun-if-changed={}", dir.display());
    let mut entries: Vec<_> = match fs::read_dir(dir) {
        Ok(rd) => rd.filter_map(|e| e.ok()).collect(),
        Err(_) => return,
    };
    entries.sort_by_key(|e| e.file_name());
    for entry in entries {
        let path = entry.path();
        if path.is_dir() {
            collect(root, &path, code);
        } else if path.is_file() {
            println!("cargo:rerun-if-changed={}", path.display());
            let rel = path
                .strip_prefix(root)
                .unwrap_or(&path)
                .to_string_lossy()
                .replace('\\', "/");
            let abs = path.to_string_lossy().replace('\\', "/");
            let mime = mime_for(&path);
            code.push_str(&format!(
                "    (\"/{}\", \"{}\", include_bytes!(r#\"{}\"#)),\n",
                rel, mime, abs
            ));
        }
    }
}

fn main() {
    tauri_build::build();

    // 把桌面前端构建产物（dist）同时嵌入进主程序，供网页配置端口按原样提供同一套界面
    let manifest_dir = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let dist = manifest_dir.join("..").join("dist");
    println!("cargo:rerun-if-changed={}", dist.display());

    let out_dir = PathBuf::from(std::env::var("OUT_DIR").unwrap());
    let dest = out_dir.join("web_assets.rs");
    let mut code = String::from("pub static WEB_ASSETS: &[(&str, &str, &[u8])] = &[\n");
    if dist.is_dir() {
        collect(&dist, &dist, &mut code);
    }
    code.push_str("];\n");
    fs::write(&dest, code).expect("写入 web_assets.rs 失败");
}