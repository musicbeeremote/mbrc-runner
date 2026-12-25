fn main() -> std::io::Result<()> {
    println!("cargo:rerun-if-changed={}", file!());
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return Ok(());
    }

    let binaries: &[(&str, &str)] = match env!("CARGO_PKG_NAME") {
        "mbrc-runner" => &[
            ("mbrc-runner", ""),
            ("mbrc-broker", " Broker"),
            ("mbrc-builder", " Builder"),
            ("mbrc-desktop", " Desktop Listener"),
            ("mbrc-worker", " Worker"),
        ],
        "mbrc-tray" => &[
            ("mbrc-tray", " Tray Launcher"),
            ("mbrc-tray-agent", " Tray"),
        ],
        _ => unreachable!(),
    };
    for &(name, suffix) in binaries {
        let description = format!("MusicBee Remote Runner{suffix}");
        winresource::WindowsResource::new()
            .set("ProductName", "MusicBee Remote Runner")
            .set("CompanyName", "MusicBee Remote")
            .set("FileDescription", &description)
            .set("OriginalFilename", &format!("{name}.exe"))
            .set("InternalName", name)
            .set("LegalCopyright", "MusicBee Remote contributors")
            .compile_for(name)?;
    }
    Ok(())
}
