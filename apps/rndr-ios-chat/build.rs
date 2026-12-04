fn main() {
    println!("cargo:rerun-if-changed=ios/Composer.m");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("ios") {
        let mut build = cc::Build::new();
        if std::env::var_os("CARGO_FEATURE_LIVE").is_some() {
            build.define("MEDOUSA_LIVE", None).file("ios/Keychain.m");
            println!("cargo:rerun-if-changed=ios/Keychain.m");
            println!("cargo:rustc-link-lib=framework=Network");
            println!("cargo:rustc-link-lib=framework=Security");
        }
        build
            .file("ios/Composer.m")
            .flag("-fobjc-arc")
            .compile("composer");
        println!("cargo:rustc-link-lib=framework=UIKit");
        println!("cargo:rustc-link-lib=framework=Foundation");
    }
}
