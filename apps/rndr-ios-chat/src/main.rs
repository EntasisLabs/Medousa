#[cfg(target_os = "ios")]
mod mobile;
#[cfg(target_os = "ios")]
mod mobile_worker;
#[cfg(target_os = "ios")]
mod screen;
#[cfg(any(target_os = "ios", test))]
mod transcript;
#[cfg(target_os = "ios")]
fn main() {
    mobile::run()
}
#[cfg(not(target_os = "ios"))]
fn main() {
    eprintln!("Use run-simulator.sh to launch Medousa on iPhone.")
}
