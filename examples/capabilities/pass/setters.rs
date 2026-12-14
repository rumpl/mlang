use crate::{CreateSandboxRequest, BeginCreateSandboxRequest, Labels};
impl CreateSandboxRequest {
    pub fn display_name(self, _: String) -> Self { self }
    pub fn labels(self, _: Labels) -> Self { self }
}
impl BeginCreateSandboxRequest {
    pub fn display_name(self, _: String) -> Self { self }
    pub fn labels(self, _: Labels) -> Self { self }
}
impl Default for CreateSandboxRequest {
    fn default() -> Self { Self }
}
