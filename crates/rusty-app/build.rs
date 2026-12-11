fn main() {
    println!("cargo:rerun-if-changed=../../packaging/rusty-player.ico");

    // El recurso de Windows solo se compila cuando el target es Windows;
    // en Linux no hace falta windres.
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }

    let mut resource = winres::WindowsResource::new();
    resource.set_icon("../../packaging/rusty-player.ico");
    resource.set("ProductName", "Rusty Player");
    resource.set("FileDescription", "Rusty Player");
    resource.set("LegalCopyright", "MIT OR Apache-2.0");

    // Al cross-compilar desde Linux, winres busca `windres` sin el prefijo
    // del target y no lo encuentra.
    let host = std::env::var("HOST").unwrap_or_default();
    if !host.contains("windows") {
        resource.set_windres_path("x86_64-w64-mingw32-windres");
        resource.set_ar_path("x86_64-w64-mingw32-ar");
    }

    if let Err(error) = resource.compile() {
        println!("cargo:warning=No se pudo compilar el icono de Windows: {error}");
    }
}
