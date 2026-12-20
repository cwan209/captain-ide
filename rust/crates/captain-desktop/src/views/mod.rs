//! The app's pages. Each page keeps its state and the daemon calls it makes in platform-free
//! modules, so Linux CI tests them; only the GPUI drawing is gated to macOS.

pub mod call;
pub mod newtask;

pub use call::Call;
