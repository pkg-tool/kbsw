//! AppKit and Text Input Sources require the process main thread.
//! The default Rust test harness would run this on a worker.

#[cfg(target_os = "macos")]
fn main() {
    let [abc, german, russian] = kbd53_macos::desktop::check_native_layouts();
    kbd53_macos::input::check_text_view(&abc, &german, &russian);
}

#[cfg(not(target_os = "macos"))]
fn main() {
    println!("AppKit tests require a native macOS host");
}
