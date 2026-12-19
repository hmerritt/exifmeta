use super::*;
use std::num::NonZeroUsize;

pub(super) struct Batch {
    pub plan: WritePlan,
    pub args: WriteArgs,
    pub dry_run: bool,
    pub strip_mode: Option<StripMode>,
    pub locations: Mutex<LocationCache>,
}

fn worker_limit(jobs: Option<NonZeroUsize>, count: usize, largest: u64, available: u64) -> usize {
    let requested = jobs.map_or_else(
        || thread::available_parallelism().map_or(1, |n| n.get().min(8)),
        NonZeroUsize::get,
    );
    // Allow room for the snapshot, decoder and writer plus per-worker overhead.
    // Use half of available RAM and a conservative fallback on unknown systems.
    let budget = if available == 0 {
        256 << 20
    } else {
        available / 2
    };
    let cost = largest.saturating_mul(4).saturating_add(4 << 20);
    let by_memory = usize::try_from(budget / cost).unwrap_or(usize::MAX);
    requested.min(count).min(by_memory).max(1)
}

fn workers(jobs: Option<NonZeroUsize>, targets: &[PathBuf]) -> usize {
    if targets.len() < 2 || jobs.is_some_and(|n| n.get() == 1) {
        return 1;
    }
    let mut ids = HashSet::new();
    let mut largest = 0;
    for path in targets {
        // Distinct paths may be hard links or symlinks. Preserve the exact
        // sequential behavior of such batches, including --no-overwrite.
        let Ok(id) = file_id::get_file_id(path) else {
            return 1;
        };
        if !ids.insert(id) {
            return 1;
        }
        let Ok(meta) = fs::metadata(path) else {
            return 1;
        };
        largest = largest.max(meta.len());
    }
    let mut system = sysinfo::System::new();
    system.refresh_memory_specifics(sysinfo::MemoryRefreshKind::nothing().with_ram());
    worker_limit(jobs, targets.len(), largest, system.available_memory())
}

impl Batch {
    pub fn run(&self, targets: Vec<PathBuf>, summary: &mut WriteSummary) {
        let count = workers(self.args.jobs, &targets);
        let mut next_offset = 0;
        let work = targets.iter().enumerate().map(|(index, path)| {
            let offset = if self.args.datetime_offset && self.plan.matches(path) {
                next_offset += 1;
                Some(next_offset - 1)
            } else {
                None
            };
            (index, path, offset)
        });
        if count == 1 {
            for (_, path, offset) in work {
                let file = self.write(path, offset, true);
                report(path, file, true, summary);
            }
            return;
        }

        // Assign indices and offsets on the ordered iterator, before I/O.
        // Workers never print. Only the receiver updates the summary.
        let queue = Mutex::new(work);
        let (send, receive) = mpsc::channel();
        thread::scope(|scope| {
            for worker in 0..count {
                let send = send.clone();
                let queue = &queue;
                let spawned = thread::Builder::new().spawn_scoped(scope, move || {
                    loop {
                        let job = queue.lock().expect("write queue poisoned").next();
                        let Some((index, path, offset)) = job else {
                            break;
                        };
                        if send.send((index, self.write(path, offset, false))).is_err() {
                            break;
                        }
                    }
                });
                if spawned.is_err() {
                    // Existing workers can drain the queue. If the OS rejected
                    // the first thread, process the batch on the caller.
                    if worker == 0 {
                        for (_, path, offset) in
                            queue.lock().expect("write queue poisoned").by_ref()
                        {
                            let file = self.write(path, offset, true);
                            report(path, file, true, summary);
                        }
                        return;
                    }
                    break;
                }
            }
            drop(send);
            let mut next = 0;
            let mut ready = BTreeMap::new();
            for (index, file) in receive {
                ready.insert(index, file);
                while let Some(file) = ready.remove(&next) {
                    report(&targets[next], file, false, summary);
                    next += 1;
                }
            }
        });
    }

    fn write(
        &self,
        path: &Path,
        offset: Option<usize>,
        sequential: bool,
    ) -> Option<WriteFileOutput> {
        let frame = self.plan.frame_for_image(path)?;
        let mut file = WriteFileOutput {
            label: frame.label,
            image: path.to_owned(),
            result: WriteFileResult::default(),
            elapsed_ms: 0,
            dry_run: self.dry_run,
        };
        let started = Instant::now();
        let progress = sequential.then(|| {
            print!("{}", format_write_file_header_output(&file));
            flush_stdout();
            TerminalSpinner::start(SpinnerPreset::random(), "writing metadata".to_string())
        });
        file.result = apply_write(
            path,
            &frame.tags,
            self.dry_run,
            &self.args,
            self.strip_mode.as_ref(),
            offset,
            &self.locations,
        );
        drop(progress);
        file.elapsed_ms = started.elapsed().as_millis();
        Some(file)
    }
}

fn report(
    path: &Path,
    file: Option<WriteFileOutput>,
    header_printed: bool,
    summary: &mut WriteSummary,
) {
    if let Some(file) = file {
        summary.add(&file.result);
        if !header_printed {
            print!("{}", format_write_file_header_output(&file));
        }
        print!("{}", format_write_file_result_output(&file));
    } else {
        summary.skipped_files += 1;
        print!("{}", format_write_skipped_file_output(path));
    }
    flush_stdout();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn jobs_limits_concurrency_even_when_memory_is_plentiful() {
        assert_eq!(worker_limit(NonZeroUsize::new(4), 50, 1024, 8 << 30), 4);
        assert_eq!(worker_limit(NonZeroUsize::new(8), 2, 1024, 8 << 30), 2);
        assert_eq!(
            worker_limit(NonZeroUsize::new(8), 50, 512 << 20, 2 << 30),
            1
        );
        assert_eq!(worker_limit(None, 50, u64::MAX, 0), 1);
    }
}
