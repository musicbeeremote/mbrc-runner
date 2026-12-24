fn main() -> std::io::Result<()> {
    println!("cargo:rerun-if-changed={}", file!());
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return Ok(());
    }

    let name = env!("CARGO_PKG_NAME");
    let description = match name {
        "mbrc-runner" => "MusicBee Remote Runner",
        "mbrc-tray" => "MusicBee Remote Runner Tray",
        _ => unreachable!(),
    };
    winresource::WindowsResource::new()
        .set("ProductName", "MusicBee Remote Runner")
        .set("CompanyName", "MusicBee Remote")
        .set("FileDescription", description)
        .set("OriginalFilename", &format!("{name}.exe"))
        .set("InternalName", name)
        .set("LegalCopyright", "MusicBee Remote contributors")
        .compile()
}
