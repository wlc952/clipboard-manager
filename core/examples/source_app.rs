// 诊断工具：打印当前前台应用 bundle id 与剪切板 changeCount。
fn main() {
    let resolver = clipboard_core::monitor::default_resolver();
    match resolver.frontmost_bundle_id() {
        Some(id) => println!("frontmost app: {}", id),
        None => println!("frontmost app: (none / headless)"),
    }

    match clipboard_core::monitor::default_change_counter() {
        Some(counter) => match counter.change_count() {
            Some(cc) => println!("pasteboard changeCount: {}", cc),
            None => println!("pasteboard changeCount: (unavailable)"),
        },
        None => println!("pasteboard changeCount: (no counter on this platform)"),
    }
}
