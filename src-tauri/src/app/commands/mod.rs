pub mod clipboard_cmd;
pub mod entry_files;
pub use entry_files::*;
pub mod favorites_cmd;
pub mod history_cmd;
pub mod hotkey_cmd;
pub mod settings_cmd;
pub mod system_cmd;
pub mod thumbnail_cmd;

async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> crate::error::AppResult<T> + Send + 'static,
) -> crate::error::AppResult<T> {
    tauri::async_runtime::spawn_blocking(work).await
        .map_err(|error| crate::error::AppError::Internal(error.to_string()))?
}

// Re-export all commands for convenience in main.rs if needed,
// though tauri usually expects them to be referenced via module path in generate_handler!
pub use clipboard_cmd::*;
pub use favorites_cmd::*;
pub use history_cmd::*;
pub use hotkey_cmd::*;
pub use settings_cmd::*;
pub use system_cmd::*;
pub use thumbnail_cmd::*;
