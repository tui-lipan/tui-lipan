use super::{ServiceError, ServiceResult};

/// Takes the answer to something a host was asked, whenever and on whichever thread it has one.
///
/// Answering wakes the app. A reply dropped without an answer says that the host failed.
pub struct Reply<T = ()>(Option<Box<dyn FnOnce(ServiceResult<T>) + Send>>);

impl<T> Reply<T> {
    pub(crate) fn new(answer: impl FnOnce(ServiceResult<T>) + Send + 'static) -> Self {
        Self(Some(Box::new(answer)))
    }

    /// Answer.
    pub fn answer(mut self, result: ServiceResult<T>) {
        if let Some(answer) = self.0.take() {
            answer(result);
        }
    }
}

impl<T> Drop for Reply<T> {
    fn drop(&mut self) {
        if let Some(answer) = self.0.take() {
            answer(Err(ServiceError::Failed("the host gave no answer".into())));
        }
    }
}

impl<T> std::fmt::Debug for Reply<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Reply").finish_non_exhaustive()
    }
}
