//! Exclusive ownership and cancellation of improvement operations.

use super::{ProductImproveRequest, ProductImproveResult, ProductTelemetry};
use crate::Application;
use anyhow::{Context, Result, bail};
use std::path::{Path, PathBuf};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};
use std::thread::JoinHandle;

/// One lease permits one operation on an application's loaded model.
/// Scope exit releases the lease, including errors and panic unwinding.
struct OperationLease {
    busy: Arc<AtomicBool>,
}

impl OperationLease {
    fn acquire(busy: &Arc<AtomicBool>) -> Result<Self> {
        if busy
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            bail!("an improve operation is already running");
        }
        Ok(Self {
            busy: Arc::clone(busy),
        })
    }
}

impl Drop for OperationLease {
    fn drop(&mut self) {
        self.busy.store(false, Ordering::Release);
    }
}

/// The progress worker stops before its operation leaves scope.
pub(super) struct ProductProgressMonitor {
    stop: Arc<AtomicBool>,
    join: Option<JoinHandle<()>>,
}

impl ProductProgressMonitor {
    pub(super) fn start(
        source: Arc<Mutex<Option<gd_search::diverse::PortfolioProgress>>>,
        sink: Arc<Mutex<Option<ProductTelemetry>>>,
    ) -> Result<Self> {
        let stop = Arc::new(AtomicBool::new(false));
        let worker_stop = Arc::clone(&stop);
        let join = std::thread::Builder::new()
            .name("gdmm-improve-progress".into())
            .spawn(move || {
                let mut last_cache_flush = std::time::Instant::now();
                while !worker_stop.load(Ordering::Acquire) {
                    if let Ok(snapshot) = source.lock()
                        && let Some(snapshot) = snapshot.as_ref()
                        && let Ok(mut output) = sink.lock()
                    {
                        *output = Some(ProductTelemetry {
                            phase: "search".into(),
                            search_evals: snapshot.evals,
                            total_evaluator_requests: None,
                            evals: snapshot.evals,
                            chains_completed: snapshot.chains_completed,
                            chains_total: snapshot.chains_total,
                        });
                    }
                    if last_cache_flush.elapsed() >= std::time::Duration::from_secs(30) {
                        gd_search::flush_evaluation_cache();
                        last_cache_flush = std::time::Instant::now();
                    }
                    std::thread::sleep(std::time::Duration::from_millis(25));
                }
            })
            .context("starting improvement progress reporting")?;
        Ok(Self {
            stop,
            join: Some(join),
        })
    }
}

impl Drop for ProductProgressMonitor {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
    }
}

pub struct ProductOperationHandle {
    cancel: Arc<AtomicBool>,
    search_stop: Arc<AtomicBool>,
    progress: Arc<Mutex<Option<ProductTelemetry>>>,
    join: Option<JoinHandle<Result<ProductImproveResult>>>,
}

impl ProductOperationHandle {
    /// Abort the operation and discard partial results.
    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Release);
        self.search_stop.store(true, Ordering::Release);
    }
    /// Gracefully stop the search chains and keep the best upgrades discovered
    /// so far.
    pub fn stop_and_keep_best(&self) {
        self.search_stop.store(true, Ordering::Release);
    }
    pub fn is_cancelled(&self) -> bool {
        self.cancel.load(Ordering::Acquire)
    }
    pub fn is_stopping(&self) -> bool {
        self.search_stop.load(Ordering::Acquire)
    }
    pub fn progress(&self) -> Option<ProductTelemetry> {
        self.progress.lock().ok().and_then(|v| v.clone())
    }
    pub fn try_join(&mut self) -> Option<Result<ProductImproveResult>> {
        if self.join.as_ref().is_some_and(JoinHandle::is_finished) {
            return self.join.take().map(|j| {
                j.join()
                    .unwrap_or_else(|_| Err(anyhow::anyhow!("product improve worker panicked")))
            });
        }
        None
    }
    pub fn join(mut self) -> Result<ProductImproveResult> {
        self.join
            .take()
            .expect("operation already joined")
            .join()
            .map_err(|_| anyhow::anyhow!("product improve worker panicked"))?
    }
}

impl Application {
    /// Run the baseline-relative five-chain tradeoff portfolio.
    pub fn improve_product(&self, request: ProductImproveRequest) -> Result<ProductImproveResult> {
        self.run_product_improve(request, None)
    }

    pub fn improve_product_with_vault(
        &self,
        request: ProductImproveRequest,
        vault_path: &Path,
    ) -> Result<ProductImproveResult> {
        self.run_product_improve(request, Some(vault_path))
    }

    fn run_product_improve(
        &self,
        request: ProductImproveRequest,
        vault_path: Option<&Path>,
    ) -> Result<ProductImproveResult> {
        let _lease = OperationLease::acquire(&self.busy)?;
        let cancel = Arc::new(AtomicBool::new(false));
        let search_stop = Arc::new(AtomicBool::new(false));
        self.run_product(request, vault_path, cancel, search_stop, None)
    }

    pub fn start_product_improve(
        &self,
        request: ProductImproveRequest,
    ) -> Result<ProductOperationHandle> {
        self.spawn_product_improve(request, None)
    }

    pub fn start_product_improve_with_vault(
        &self,
        request: ProductImproveRequest,
        vault_path: PathBuf,
    ) -> Result<ProductOperationHandle> {
        self.spawn_product_improve(request, Some(vault_path))
    }

    fn spawn_product_improve(
        &self,
        request: ProductImproveRequest,
        vault_path: Option<PathBuf>,
    ) -> Result<ProductOperationHandle> {
        let lease = OperationLease::acquire(&self.busy)?;
        let cancel = Arc::new(AtomicBool::new(false));
        let search_stop = Arc::new(AtomicBool::new(false));
        let progress = Arc::new(Mutex::new(None));
        let model = Arc::clone(&self.model);
        let worker_cancel = Arc::clone(&cancel);
        let worker_search_stop = Arc::clone(&search_stop);
        let worker_progress = Arc::clone(&progress);
        let join = std::thread::Builder::new()
            .name("gdmm-improve".into())
            .spawn(move || {
                let _lease = lease;
                let app = Application {
                    model,
                    busy: Arc::new(AtomicBool::new(false)),
                };
                app.run_product(
                    request,
                    vault_path.as_deref(),
                    worker_cancel,
                    worker_search_stop,
                    Some(worker_progress),
                )
            })
            .context("starting the improvement worker")?;
        Ok(ProductOperationHandle {
            cancel,
            search_stop,
            progress,
            join: Some(join),
        })
    }
}
