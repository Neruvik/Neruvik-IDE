fn main() {
    println!("cargo:rerun-if-changed=assets/neruvik.rc");
    println!("cargo:rerun-if-changed=assets/neruvik.ico");
    // Translations are embedded by the i18n! macro, so editing them must rebuild.
    println!("cargo:rerun-if-changed=locales");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        embed_resource::compile("assets/neruvik.rc", embed_resource::NONE)
            .manifest_optional()
            .expect("embedding the Windows icon and manifest");
    }
}
