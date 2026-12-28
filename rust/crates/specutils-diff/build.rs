use std::path::PathBuf;

fn main() {
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let Some(repo_root) = manifest_dir
        .parent()
        .and_then(|p| p.parent())
        .and_then(|p| p.parent())
    else {
        return;
    };
    let build_cpp = repo_root.join("build_cpp");

    println!("cargo:rerun-if-changed=src/oracle.cpp");
    println!(
        "cargo:rerun-if-changed={}",
        build_cpp.join("libSpecUtils.a").display()
    );

    cc::Build::new()
        .cpp(true)
        .std("c++17")
        .file("src/oracle.cpp")
        .include(repo_root)
        .include(&build_cpp)
        .include(repo_root.join("3rdparty"))
        .warnings(false)
        .compile("specutils_oracle");

    println!("cargo:rustc-link-search=native={}", build_cpp.display());
    println!("cargo:rustc-link-lib=static=SpecUtils");
    println!("cargo:rustc-link-lib=dylib=stdc++");
    println!("cargo:rustc-link-lib=dylib=z");
    println!("cargo:rustc-link-lib=dylib=pthread");
}
