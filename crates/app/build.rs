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
    // GNU 的静态库没有被引用时，链接器会整段丢掉，所以再链 resource.o。
    // MSVC 的产物是 resource.lib，没有 resource.o，再写这一行会让 link.exe 找不到文件。
    if target.contains("gnu") {
        let obj = std::path::Path::new(&std::env::var("OUT_DIR").expect("OUT_DIR")).join("resource.o");
        if obj.is_file() {
            println!("cargo:rustc-link-arg={}", obj.display());
        }
    }
}
