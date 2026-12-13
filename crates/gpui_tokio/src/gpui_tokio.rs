use gpui::{App, Task, context::*};
use gpui_util::defer;
use std::future::Future;

pub use tokio::task::JoinError;

/// Initializes the Tokio wrapper using a new Tokio runtime with 2 worker threads.
///
/// If you need more threads (or access to the runtime outside of GPUI), you can create the runtime
/// yourself and pass a Handle to `init_from_handle`.
pub fn init(cx: &mut App) {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        // Since we now have two executors, let's try to keep our footprint small
        .worker_threads(2)
        .enable_all()
        .build()
        .expect("Failed to initialize Tokio");

    let handle = runtime.handle().clone();
    let entity = cx.new(|_| GlobalTokio {
        owned_runtime: Some(runtime),
        handle,
    });
    cx.insert_global_by_type(entity);
}

/// Initializes the Tokio wrapper using a Tokio runtime handle.
pub fn init_from_handle(cx: &mut App, handle: tokio::runtime::Handle) {
    let entity = cx.new(|_| GlobalTokio {
        owned_runtime: None,
        handle,
    });
    cx.insert_global_by_type(entity);
}

struct GlobalTokio {
    owned_runtime: Option<tokio::runtime::Runtime>,
    handle: tokio::runtime::Handle,
}

impl Drop for GlobalTokio {
    fn drop(&mut self) {
        if let Some(runtime) = self.owned_runtime.take() {
            runtime.shutdown_background();
        }
    }
}

pub struct Tokio {}

impl Tokio {
    /// Spawns the given future on Tokio's thread pool, and returns it via a GPUI task
    /// Note that the Tokio task will be cancelled if the GPUI task is dropped
    pub fn spawn<C, Fut, R>(cx: &C, f: Fut) -> Task<Result<R, JoinError>>
    where
        C: AppContext,
        Fut: Future<Output = R> + Send + 'static,
        R: Send + 'static,
    {
        let entity = cx
            .get_global_by_type::<GlobalTokio>()
            .expect("tokio not initialized");
        let join_handle = entity.read_with(cx, |tokio, _| tokio.handle.spawn(f));
        let abort_handle = join_handle.abort_handle();
        let cancel = defer(move || {
            abort_handle.abort();
        });
        cx.background_spawn(async move {
            let result = join_handle.await;
            drop(cancel);
            result
        })
    }

    /// Spawns the given future on Tokio's thread pool, and returns it via a GPUI task
    /// Note that the Tokio task will be cancelled if the GPUI task is dropped
    pub fn spawn_result<C, Fut, R>(cx: &C, f: Fut) -> Task<anyhow::Result<R>>
    where
        C: AppContext,
        Fut: Future<Output = anyhow::Result<R>> + Send + 'static,
        R: Send + 'static,
    {
        let entity = cx
            .get_global_by_type::<GlobalTokio>()
            .expect("tokio not initialized");
        let join_handle = entity.read_with(cx, |tokio, _| tokio.handle.spawn(f));
        let abort_handle = join_handle.abort_handle();
        let cancel = defer(move || {
            abort_handle.abort();
        });
        cx.background_spawn(async move {
            let result = join_handle.await?;
            drop(cancel);
            result
        })
    }

    pub fn handle(cx: &App) -> tokio::runtime::Handle {
        let entity = cx
            .get_global_by_type::<GlobalTokio>()
            .expect("tokio not initialized");
        entity.read_with(cx, |tokio, _| tokio.handle.clone())
    }
}
