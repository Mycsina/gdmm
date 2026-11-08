//! Exclusive ownership and cancellation of improvement operations.

use super::{ProductImproveRequest, ProductImproveResult, ProductTelemetry};
use crate::Application;
use anyhow::{Context, Result, bail};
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
    progress: Arc<Mutex<Option<ProductTelemetry>>>,
    join: Option<JoinHandle<Result<ProductImproveResult>>>,
}

impl ProductOperationHandle {
    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Release);
    }
    pub fn is_cancelled(&self) -> bool {
        self.cancel.load(Ordering::Acquire)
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
        let _lease = OperationLease::acquire(&self.busy)?;
        self.run_product(request, Arc::new(AtomicBool::new(false)), None)
    }

    pub fn start_product_improve(
        &self,
        request: ProductImproveRequest,
    ) -> Result<ProductOperationHandle> {
        let lease = OperationLease::acquire(&self.busy)?;
        let cancel = Arc::new(AtomicBool::new(false));
        let progress = Arc::new(Mutex::new(None));
        let model = Arc::clone(&self.model);
        let worker_cancel = Arc::clone(&cancel);
        let worker_progress = Arc::clone(&progress);
        let join = std::thread::Builder::new()
            .name("gdmm-improve".into())
            .spawn(move || {
                let _lease = lease;
                let app = Application {
                    model,
                    busy: Arc::new(AtomicBool::new(false)),
                };
                app.run_product(request, worker_cancel, Some(worker_progress))
            })
            .context("starting the improvement worker")?;
        Ok(ProductOperationHandle {
            cancel,
            progress,
            join: Some(join),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn operation_ownership_is_exclusive_and_available_after_unwind() {
        let busy = Arc::new(AtomicBool::new(false));
        let unwound = std::panic::catch_unwind(|| {
            let _first = OperationLease::acquire(&busy).expect("first operation");
            assert!(OperationLease::acquire(&busy).is_err());
            panic!("operation failed during evaluation");
        });
        assert!(unwound.is_err());
        let next = OperationLease::acquire(&busy).expect("next operation after unwind");
        assert!(OperationLease::acquire(&busy).is_err());
        drop(next);
        assert!(OperationLease::acquire(&busy).is_ok());
    }
}
