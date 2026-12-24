fn main() {
    println!("cargo:rerun-if-changed=src/app.ico");
    println!("cargo:rerun-if-changed=src/app.rc");
    println!("cargo:rerun-if-changed=src/app.manifest");
    embed_resource::compile("src/app.rc", embed_resource::NONE)
        .manifest_required()
        .expect("Windows SDK resource compiler");
}
