mod request;

pub type Result<T> = std::result::Result<T, std::convert::Infallible>;

pub struct Sandbox;
pub struct CreateSandboxRequest;

pub async fn create() -> Result<Sandbox> {
    CreateSandboxRequest.await
}
