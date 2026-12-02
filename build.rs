fn main() {
    println!("cargo:rerun-if-changed=assets/kern.rc");
    println!("cargo:rerun-if-changed=assets/kern.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        embed_resource::compile("assets/kern.rc", embed_resource::NONE)
            .manifest_optional()
            .expect("embedding the Windows icon and manifest");
    }
}
