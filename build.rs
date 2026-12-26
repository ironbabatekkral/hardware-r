fn main() {
    println!("cargo:rerun-if-changed=assets");
    embed_resource::compile("assets/hardware-r.rc", embed_resource::NONE)
        .manifest_optional()
        .expect("icon resource");
}
