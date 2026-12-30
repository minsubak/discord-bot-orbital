pub mod auto_updater;
pub mod channel_lock;
pub mod git_manager;
pub mod handoff;
pub mod safety_guard;
pub mod session;

#[allow(unused_imports)]
pub use auto_updater::{ActiveTaskGuard, ActiveTaskTracker, AutoUpdateStatus, AutoUpdater};
#[allow(unused_imports)]
pub use channel_lock::{ActiveChannelJob, ChannelExecGuard, ChannelExecutionGate};
pub use git_manager::GitAutoCommitter;
#[allow(unused_imports)]
pub use handoff::HandoffEntry;
pub use safety_guard::SafetyGuard;
pub use session::SessionManager;
