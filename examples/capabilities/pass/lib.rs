mod builders;
mod setters;
mod internal {
    pub struct Hidden;
}
pub use builders::{Request as CreateSandboxRequest, BeginCreateSandboxRequest, Labels};
mod models {
    #[derive(serde::Serialize)]
    #[serde(rename_all = "snake_case")]
    pub enum SandboxStatus {
        Starting,
        Running,
        #[serde(rename = "stopped")]
        Finished,
    }
}
pub use models::*;
