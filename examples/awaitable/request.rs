use crate::{CreateSandboxRequest, Result, Sandbox};
use std::future::{Ready, ready};

impl std::future::IntoFuture for CreateSandboxRequest {
    type Output = Result<Sandbox>;
    type IntoFuture = Ready<Self::Output>;

    fn into_future(self) -> Self::IntoFuture {
        ready(Ok(Sandbox))
    }
}
