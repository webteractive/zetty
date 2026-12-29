//! What the config core needs from the app it runs in: a window to ask the
//! person in (the trust prompt), and somewhere to say the file changed.

use crate::bridge::{ConfigEvent, WindowRequest};

/// Shows a question in the app's window. `ask` is answered later by a
/// `window_answer` request carrying the same number; true when it was shown.
pub trait Window: Send + Sync {
    fn ask(&self, ask: u64, request: &WindowRequest) -> bool;
}

/// Where the core says what changed.
pub trait ConfigEvents: Send + Sync {
    fn emit(&self, event: ConfigEvent);
}

/// No window: nothing can be shown, so every ask is declined.
pub struct NoWindow;

impl Window for NoWindow {
    fn ask(&self, _: u64, _: &WindowRequest) -> bool {
        false
    }
}

/// Events that go nowhere.
pub struct NoEvents;

impl ConfigEvents for NoEvents {
    fn emit(&self, _: ConfigEvent) {}
}
