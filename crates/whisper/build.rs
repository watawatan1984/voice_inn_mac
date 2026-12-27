//! whisper.cpp asks "is this macOS 15 or later?" at run time. The function
//! behind that question is in clang's own support library, which Rust does not
//! link by itself.

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("macos") {
        return;
    }
    let out = std::process::Command::new("clang").arg("--print-runtime-dir").output();
    let dir = out.map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string());
    match dir {
        Ok(dir) if !dir.is_empty() => {
            println!("cargo:rustc-link-search=native={dir}");
            println!("cargo:rustc-link-lib=static=clang_rt.osx");
        }
        _ => println!("cargo:warning=clang not found; install the Xcode command line tools"),
    }
}
