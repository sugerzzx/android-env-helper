fn main() {
    #[cfg(target_os = "windows")]
    {
        embed_resource::compile("manifest/app.rc", embed_resource::NONE);
    }
}
