//! Isolated macOS checks. Run with cargo test -p wallet-app --test platform.
//! Append `-- --full-deadline` for a real 30-second timer instead of the short CI interval.
mod board;
mod exit;
mod timer;

use std::time::Duration;

fn main() {
    objc2::rc::autoreleasepool(|_| {
        objc2::MainThreadMarker::new().expect("requires the main thread");
        board::ownership();
        exit::close_request();
        exit::quit_key();
        let delay = if std::env::args().any(|arg| arg == "--full-deadline") {
            Duration::from_secs(30)
        } else {
            Duration::from_millis(500)
        };
        timer::verify(delay);
    });
}
