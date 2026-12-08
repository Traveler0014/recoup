fn main() {
    println!("cargo:rerun-if-changed=manifest.xml");
    let target = std::env::var("TARGET").unwrap_or_default();
    if !target.contains("windows") {
        return;
    }
    let mut res = winres::WindowsResource::new();
    if target.contains("gnu") {
        res.set_windres_path("x86_64-w64-mingw32-windres");
    }
    res.set_manifest(include_str!("manifest.xml"));
    res.compile().expect("嵌入 Per-Monitor V2 清单");
    // 静态库里的资源没有被引用时，链接器会整段丢掉。直接链这个目标文件。
    let obj = std::path::Path::new(&std::env::var("OUT_DIR").expect("OUT_DIR")).join("resource.o");
    println!("cargo:rustc-link-arg={}", obj.display());
}
