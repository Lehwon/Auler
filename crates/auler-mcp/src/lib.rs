mod broker;
pub mod stdio;

#[cfg(windows)]
mod activity;
#[cfg(windows)]
mod pipe;

#[cfg(windows)]
pub use activity::{ActivitySnapshot, RequestEvent, RequestOutcome};
pub use broker::{CatalogKind, ClientRequest, Permissions, ToolError, ToolResult};
#[cfg(windows)]
pub use pipe::{Endpoint, Host, call};
