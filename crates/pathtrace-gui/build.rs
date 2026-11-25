fn main() {
    embed_resource::compile("assets/app.rc", embed_resource::NONE)
        .manifest_required()
        .expect("嵌入资源失败：需要 Windows SDK 的 rc.exe");

    println!("cargo:rerun-if-changed=assets/app.rc");
    println!("cargo:rerun-if-changed=assets/app.manifest");
    println!("cargo:rerun-if-changed=assets/icon.ico");
}
