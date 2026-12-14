pub struct Client { pub sandboxes: SandboxesClient }
pub struct CreateSandboxRequest;
impl CreateSandboxRequest {
    pub fn labels(self, labels: BTreeMap<String, String>) -> Self { self }
}
impl std::future::IntoFuture for CreateSandboxRequest {
    type Output = Result<Sandbox>;
    type IntoFuture = std::future::Ready<Self::Output>;
    fn into_future(self) -> Self::IntoFuture { todo!() }
}
pub fn list_sandboxes(cursor: Option<String>) -> Result<Page<Sandbox>> { todo!() }
pub fn create(labels: BTreeMap<String,String>) -> CreateSandboxRequest { todo!() }
pub fn begin_create() -> Result<Operation<Sandbox>> { todo!() }
