pub type Labels = std::collections::HashMap<String, String>;
pub struct CreateSandboxRequest;
pub struct BeginCreateSandboxRequest;
impl CreateSandboxRequest {
    pub fn display_name(self, _: String) -> Self { self }
    pub fn labels(self, _: Labels) -> Self { self }
}
impl BeginCreateSandboxRequest {
    pub fn labels(self, _: Labels) -> Self { self }
}
mod internal {
    pub struct BeginCreateSandboxRequest;
    impl BeginCreateSandboxRequest {
        pub fn display_name(self, _: String) -> Self { self }
    }
}
#[derive(serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum SandboxStatus { Starting, Running, Finished }
