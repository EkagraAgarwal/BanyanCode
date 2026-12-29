//! The private tokio runtime all network I/O runs on, hidden behind an executor-agnostic handle.

use std::any::Any;
use std::future::Future;
use std::panic::{AssertUnwindSafe, resume_unwind};
use std::pin::Pin;
use std::sync::LazyLock;
use std::task::{Context, Poll};

use futures::FutureExt;
use tokio::sync::oneshot;

static RUNTIME: LazyLock<tokio::runtime::Runtime> = LazyLock::new(|| {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .thread_name("banyan-net")
        .enable_all()
        .build()
        // Without threads nothing in the app can talk to the service, and no caller could recover.
        .expect("the network runtime could not start")
});

/// Work running on the network runtime. Awaiting it yields the result; dropping it does not cancel the work.
pub struct Task<T>(oneshot::Receiver<Result<T, Box<dyn Any + Send>>>);

impl<T> Future for Task<T> {
    type Output = T;

    fn poll(mut self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<T> {
        Pin::new(&mut self.0).poll(context).map(|result| match result {
            Ok(Ok(value)) => value,
            Ok(Err(panic)) => resume_unwind(panic),
            // The runtime is a static that never shuts down, so the sender cannot vanish unsent.
            Err(_) => unreachable!("the network task was dropped"),
        })
    }
}

pub fn spawn<T: Send + 'static>(future: impl Future<Output = T> + Send + 'static) -> Task<T> {
    let (sender, receiver) = oneshot::channel();
    RUNTIME.spawn(async move {
        let _ = sender.send(AssertUnwindSafe(future).catch_unwind().await);
    });
    Task(receiver)
}

#[cfg(test)]
mod tests {
    #[test]
    fn resolves_on_a_foreign_executor() {
        let value = futures::executor::block_on(super::spawn(async {
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
            std::thread::current().name().map(str::to_owned)
        }));
        assert_eq!(value.as_deref(), Some("banyan-net"));
    }
}
