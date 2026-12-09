pub mod appearance;
pub(crate) mod backup;
pub(crate) mod storage_recovery;
pub mod capsule;
pub mod commands;
pub(crate) mod data_directory;
pub mod hooks;
pub mod setup;
pub mod system;
pub mod tray;
pub mod window_manager;
pub(crate) mod window_positions;
#[cfg(debug_assertions)]
pub(crate) mod history_diagnostics;
#[cfg(any(test, debug_assertions))]
pub(crate) mod history_fixture;
