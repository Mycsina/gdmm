//! Indexed, scoped candidate work. Joining in slice order keeps ties stable.

/// When called inside an existing Rayon job, remain within that job's
/// execution budget. Its caller owns parallelism at that boundary.
pub fn available_workers() -> usize {
    if rayon::current_thread_index().is_some() {
        1
    } else {
        std::thread::available_parallelism().map_or(1, usize::from)
    }
}

pub fn map_ordered<T: Sync, R: Send, E: Send, State>(
    inputs: &[T],
    workers: usize,
    init: impl Fn() -> Result<State, E> + Sync,
    map: impl Fn(&mut State, &T) -> Result<R, E> + Sync,
) -> Result<Vec<R>, E> {
    if inputs.is_empty() {
        return Ok(Vec::new());
    }
    let workers = workers.clamp(1, inputs.len());
    let run = |chunk: &[T]| {
        let mut state = init()?;
        chunk.iter().map(|input| map(&mut state, input)).collect()
    };
    if workers == 1 {
        return run(inputs);
    }
    if rayon::current_thread_index().is_some() {
        use rayon::prelude::*;
        let batches: Vec<Result<Vec<R>, E>> = inputs
            .par_chunks(inputs.len().div_ceil(workers))
            .map(run)
            .collect();
        return batches
            .into_iter()
            .collect::<Result<Vec<_>, _>>()
            .map(|batches| batches.into_iter().flatten().collect());
    }
    std::thread::scope(|scope| {
        let mut handles = Vec::with_capacity(workers);
        let mut remaining = inputs;
        for worker in 0..workers {
            let len = inputs.len() / workers + usize::from(worker < inputs.len() % workers);
            let (chunk, rest) = remaining.split_at(len);
            remaining = rest;
            let run = &run;
            handles.push(scope.spawn(move || run(chunk)));
        }
        let mut ordered = Vec::with_capacity(inputs.len());
        for handle in handles {
            let batch: Vec<R> = handle.join().expect("candidate worker panicked")?;
            ordered.extend(batch);
        }
        Ok(ordered)
    })
}
