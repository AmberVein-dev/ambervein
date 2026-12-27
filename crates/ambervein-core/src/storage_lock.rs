use std::fs::{self, File, OpenOptions, TryLockError};
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const DEFAULT_LOCK_TIMEOUT: Duration = Duration::from_secs(8);

/// RAII cross-process advisory file lock backed by Rust std `File::try_lock` / `File::try_lock_shared`
/// (`LockFileEx` on Windows, `flock` on Unix) with bounded timeout and Unix inode verification.
pub struct FileLockGuard {
    file: File,
}

impl FileLockGuard {
    /// Acquire an exclusive cross-process lock on `<target_path>.lock` with default bounded timeout.
    pub fn lock_exclusive(lock_path: &Path) -> io::Result<Self> {
        Self::lock_exclusive_with_timeout(lock_path, DEFAULT_LOCK_TIMEOUT)
    }

    /// Acquire a shared (read) cross-process lock on `<target_path>.lock` with default bounded timeout.
    pub fn lock_shared(lock_path: &Path) -> io::Result<Self> {
        Self::lock_shared_with_timeout(lock_path, DEFAULT_LOCK_TIMEOUT)
    }

    /// Acquire an exclusive cross-process lock with an explicit timeout to prevent indefinite hangs.
    pub fn lock_exclusive_with_timeout(lock_path: &Path, timeout: Duration) -> io::Result<Self> {
        acquire_lock(lock_path, true, timeout)
    }

    /// Acquire a shared cross-process lock with an explicit timeout to prevent indefinite hangs.
    pub fn lock_shared_with_timeout(lock_path: &Path, timeout: Duration) -> io::Result<Self> {
        acquire_lock(lock_path, false, timeout)
    }
}

impl Drop for FileLockGuard {
    fn drop(&mut self) {
        let _ = self.file.unlock();
    }
}

fn acquire_lock(lock_path: &Path, exclusive: bool, timeout: Duration) -> io::Result<FileLockGuard> {
    let deadline = Instant::now() + timeout;
    let mut sleep_ms = 2u64;

    loop {
        let file = open_lock_file(lock_path)?;
        let res = if exclusive {
            file.try_lock()
        } else {
            file.try_lock_shared()
        };

        match res {
            Ok(()) => {
                // On Unix, guard against `flock` unlink-recreate split-brain (e.g. `git clean -fdx`
                // deleting `.ambervein/.lock` while another process holds the lock on the old inode).
                #[cfg(unix)]
                {
                    use std::os::unix::fs::MetadataExt;
                    let same_inode = match (file.metadata(), fs::metadata(lock_path)) {
                        (Ok(fd_meta), Ok(path_meta)) => {
                            fd_meta.dev() == path_meta.dev() && fd_meta.ino() == path_meta.ino()
                        }
                        _ => false,
                    };
                    if !same_inode {
                        let _ = file.unlock();
                        drop(file);
                        if Instant::now() >= deadline {
                            return Err(io::Error::new(
                                io::ErrorKind::TimedOut,
                                format!(
                                    "Timed out verifying lock file inode on {}",
                                    lock_path.display()
                                ),
                            ));
                        }
                        std::thread::sleep(Duration::from_millis(2));
                        continue;
                    }
                }
                return Ok(FileLockGuard { file });
            }
            Err(TryLockError::WouldBlock) => {
                drop(file);
                let now = Instant::now();
                if now >= deadline {
                    return Err(io::Error::new(
                        io::ErrorKind::TimedOut,
                        format!(
                            "Timed out after {:?} acquiring {} lock on {}",
                            timeout,
                            if exclusive { "exclusive" } else { "shared" },
                            lock_path.display()
                        ),
                    ));
                }
                let remaining = deadline.saturating_duration_since(now);
                std::thread::sleep(Duration::from_millis(sleep_ms).min(remaining));
                sleep_ms = (sleep_ms * 2).min(50);
            }
            Err(TryLockError::Error(e)) => {
                return Err(e);
            }
        }
    }
}

/// Companion lock file path for a store file (e.g. `ambervein_store.json` -> `ambervein_store.json.lock`).
pub fn companion_lock_path(store_path: &Path) -> PathBuf {
    let mut os = store_path.as_os_str().to_os_string();
    os.push(".lock");
    PathBuf::from(os)
}

fn open_lock_file(lock_path: &Path) -> io::Result<File> {
    if let Some(parent) = lock_path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }
    OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(lock_path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Barrier};
    use std::thread;
    use uuid::Uuid;

    #[test]
    fn exclusive_and_shared_locks_respect_timeout_and_release_cleanly() {
        let dir = std::env::temp_dir().join(format!("ambervein_lock_test_{}", Uuid::new_v4()));
        fs::create_dir_all(&dir).unwrap();
        let lock_path = dir.join("store.json.lock");

        let g1 = FileLockGuard::lock_exclusive_with_timeout(&lock_path, Duration::from_millis(200))
            .unwrap();

        // Contending exclusive and shared locks must time out promptly instead of deadlocking forever
        let start = Instant::now();
        let err_ex =
            FileLockGuard::lock_exclusive_with_timeout(&lock_path, Duration::from_millis(60))
                .err()
                .expect("contending exclusive lock must time out");
        assert_eq!(err_ex.kind(), io::ErrorKind::TimedOut);
        assert!(start.elapsed() < Duration::from_secs(2));

        let err_sh =
            FileLockGuard::lock_shared_with_timeout(&lock_path, Duration::from_millis(60))
                .err()
                .expect("contending shared lock must time out while exclusive lock held");
        assert_eq!(err_sh.kind(), io::ErrorKind::TimedOut);

        drop(g1);

        // Multiple shared locks coexist once exclusive lock is released
        let s1 = FileLockGuard::lock_shared_with_timeout(&lock_path, Duration::from_millis(200))
            .unwrap();
        let s2 = FileLockGuard::lock_shared_with_timeout(&lock_path, Duration::from_millis(200))
            .unwrap();
        drop(s1);
        drop(s2);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn companion_lock_path_appends_lock_suffix_for_standard_extensionless_and_unicode_paths() {
        assert_eq!(
            companion_lock_path(Path::new("data/ambervein_store.json")),
            PathBuf::from("data/ambervein_store.json.lock")
        );
        assert_eq!(
            companion_lock_path(Path::new("store")),
            PathBuf::from("store.lock")
        );
        assert_eq!(
            companion_lock_path(Path::new("中文 目录/store.json")),
            PathBuf::from("中文 目录/store.json.lock")
        );
    }

    #[test]
    fn lock_creates_missing_nested_parent_directories() {
        let tmp = std::env::temp_dir().join(format!("ambervein_lock_dir_{}", Uuid::new_v4()));
        let nested = tmp.join("a").join("b").join("c").join("store.json.lock");
        assert!(!nested.exists());

        {
            let _guard = FileLockGuard::lock_exclusive(&nested).unwrap();
            assert!(nested.is_file());
        }
        {
            let _guard = FileLockGuard::lock_shared(&nested).unwrap();
            assert!(nested.is_file());
        }

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn shared_locks_allow_concurrent_readers_without_blocking() {
        let tmp = std::env::temp_dir().join(format!("ambervein_lock_shared_{}", Uuid::new_v4()));
        let lock_path = tmp.join("shared.lock");
        let barrier = Arc::new(Barrier::new(4));

        let mut handles = Vec::new();
        for _ in 0..4 {
            let lp = lock_path.clone();
            let b = Arc::clone(&barrier);
            handles.push(thread::spawn(move || {
                let _guard = FileLockGuard::lock_shared(&lp).expect("acquire shared lock");
                // All 4 threads must reach the barrier simultaneously while holding shared locks
                b.wait();
            }));
        }
        for h in handles {
            h.join().expect("reader thread panicked");
        }

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn exclusive_lock_blocks_other_exclusive_and_shared_locks_until_drop() {
        let tmp = std::env::temp_dir().join(format!("ambervein_lock_excl_{}", Uuid::new_v4()));
        let lock_path = tmp.join("excl.lock");

        let guard = FileLockGuard::lock_exclusive(&lock_path).unwrap();
        let writer_acquired = Arc::new(AtomicBool::new(false));
        let reader_acquired = Arc::new(AtomicBool::new(false));

        let lp_w = lock_path.clone();
        let wa = Arc::clone(&writer_acquired);
        let h_writer = thread::spawn(move || {
            let _g = FileLockGuard::lock_exclusive(&lp_w).unwrap();
            wa.store(true, Ordering::SeqCst);
        });

        let lp_r = lock_path.clone();
        let ra = Arc::clone(&reader_acquired);
        let h_reader = thread::spawn(move || {
            let _g = FileLockGuard::lock_shared(&lp_r).unwrap();
            ra.store(true, Ordering::SeqCst);
        });

        // While exclusive lock is held, neither thread may acquire the lock
        thread::sleep(Duration::from_millis(80));
        assert!(!writer_acquired.load(Ordering::SeqCst));
        assert!(!reader_acquired.load(Ordering::SeqCst));

        // Dropping the exclusive guard unlocks via RAII, allowing both to complete
        drop(guard);
        h_writer.join().unwrap();
        h_reader.join().unwrap();
        assert!(writer_acquired.load(Ordering::SeqCst));
        assert!(reader_acquired.load(Ordering::SeqCst));

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn concurrent_exclusive_writers_preserve_counter_integrity() {
        let tmp = std::env::temp_dir().join(format!("ambervein_lock_stress_{}", Uuid::new_v4()));
        fs::create_dir_all(&tmp).unwrap();
        let data_path = tmp.join("counter.txt");
        let lock_path = companion_lock_path(&data_path);
        fs::write(&data_path, "0").unwrap();

        let mut handles = Vec::new();
        for _ in 0..6 {
            let dp = data_path.clone();
            let lp = lock_path.clone();
            handles.push(thread::spawn(move || {
                for _ in 0..25 {
                    let _guard = FileLockGuard::lock_exclusive(&lp).unwrap();
                    let cur: usize = fs::read_to_string(&dp).unwrap().trim().parse().unwrap();
                    fs::write(&dp, (cur + 1).to_string()).unwrap();
                }
            }));
        }
        for h in handles {
            h.join().unwrap();
        }

        let final_val: usize = fs::read_to_string(&data_path).unwrap().trim().parse().unwrap();
        assert_eq!(final_val, 150);

        let _ = fs::remove_dir_all(&tmp);
    }
}
