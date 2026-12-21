fn main() {
    // 链接 rime.lib(静态导入库,导出 rime_get_api 等符号)。
    // rime 预编译产物位于 xunyin-ime/rime(monorepo 布局)。
    let manifest_dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    // x86 目标使用 rime-x86（32 位 librime），x64 使用 rime（64 位 librime）。
    let is_x86 = std::env::var("CARGO_CFG_TARGET_POINTER_WIDTH")
        .map(|w| w == "32")
        .unwrap_or(false);
    let rime_dir = manifest_dir
        .join("..")
        .join("xunyin-ime")
        .join(if is_x86 { "rime-x86" } else { "rime" });
    println!("cargo:rustc-link-search=native={}", rime_dir.display());
    println!("cargo:rustc-link-lib=dylib=rime");

    // 把 rime.dll 复制到本 crate 的输出目录（保证运行时能按 DLL 名加载）。
    // OUT_DIR 的层级随 Cargo 版本变过：
    //   target[/{triple}]/{profile}/build/{pkg}/out
    //   target[/{triple}]/{profile}/build/{pkg}/{hash}/out
    // 所以不能固定"向上 3 级"，直接往上找名字等于 PROFILE（debug/release）的那一级。
    let out_dir = std::env::var("OUT_DIR").expect("OUT_DIR not set");
    let profile = std::env::var("PROFILE").unwrap_or_else(|_| "debug".to_string());
    let profile_dir = std::path::Path::new(&out_dir)
        .ancestors()
        .find(|p| p.file_name().map(|n| n == std::ffi::OsStr::new(&profile)).unwrap_or(false))
        .map(|p| p.to_path_buf())
        .unwrap_or_else(|| std::path::PathBuf::from(&out_dir));
    let dll_src = rime_dir.join("rime.dll");
    if dll_src.exists() {
        // 运行时 DLL 搜索只认 exe 所在目录 / PATH：
        //  - target/{profile}       -> 示例、服务、设置中心等可执行文件
        //  - target/{profile}/deps  -> 本地 cargo test 的测试 exe
        //  - OUT_DIR                -> 旧版 Cargo 布局下 CI 测试 exe 所在目录
        // 任何一处都不能静默保留旧版 rime.dll（否则升级后实际加载的仍是旧引擎，
        // 且 Windows 上被占用时 copy 会失败），所以复制失败直接让构建失败。
        for dst_dir in [
            profile_dir.clone(),
            profile_dir.join("deps"),
            std::path::PathBuf::from(&out_dir),
        ] {
            sync_dll(&dll_src, &dst_dir.join("rime.dll"));
        }
        println!("cargo:rerun-if-changed={}", dll_src.display());
    }
    println!("cargo:rerun-if-changed={}", profile_dir.join("rime.dll").display());
}

fn sync_dll(src: &std::path::Path, dst: &std::path::Path) {
    if let (Ok(src_bytes), Ok(dst_bytes)) = (std::fs::read(src), std::fs::read(dst)) {
        if src_bytes == dst_bytes {
            return;
        }
    }
    if let Some(parent) = dst.parent() {
        std::fs::create_dir_all(parent).ok();
    }
    if let Err(first_err) = std::fs::copy(src, dst) {
        // 目标可能是只读或被占用；删掉后重试一次，仍失败则终止构建。
        let _ = std::fs::remove_file(dst);
        if let Err(second_err) = std::fs::copy(src, dst) {
            panic!(
                "无法把 {} 同步到 {}: {first_err}; 重试: {second_err}（是否被正在运行的进程占用？）",
                src.display(),
                dst.display()
            );
        }
    }
}
