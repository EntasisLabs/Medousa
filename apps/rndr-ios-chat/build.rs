fn main() {
    println!("cargo:rerun-if-changed=ios/Composer.m");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("ios") {
        cc::Build::new()
            .file("ios/Composer.m")
            .flag("-fobjc-arc")
            .compile("composer");
        println!("cargo:rustc-link-lib=framework=UIKit");
        println!("cargo:rustc-link-lib=framework=Foundation");
    }
}
