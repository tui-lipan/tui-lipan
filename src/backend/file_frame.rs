//! Immutable file snapshots for terminal frames. Pixels enter heap memory only for a capture,
//! composition, or a host which cannot read local files. Host uploads use bounded temporary hard
//! links, so dropping a cached frame cannot delete pixels the host has not opened yet.

use std::fs::File;
use std::io::{self, Read, Seek};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::time::{Duration, Instant};

/// Open a file that terminal output named. Opening a pipe waits for a writer and opening a device
/// can act on it, so nothing but a regular file is opened.
pub(crate) fn open_regular(path: &std::path::Path) -> io::Result<File> {
    let refused = || io::Error::other("not a regular file");
    if !std::fs::metadata(path)?.is_file() {
        return Err(refused());
    }
    let mut options = File::options();
    options.read(true);
    // Another file can take the name in between. That must not block, and is refused as well.
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NONBLOCK | libc::O_NOCTTY);
    }
    let file = options.open(path)?;
    if !file.metadata()?.is_file() {
        return Err(refused());
    }
    Ok(file)
}

/// Private directories belong to one process; handles keep their directory alive after pool drop.
/// Stale cleanup never targets a directory whose recorded process might still be alive.
fn snapshot_directory() -> io::Result<Arc<tempfile::TempDir>> {
    static DIRECTORY: Mutex<Weak<tempfile::TempDir>> = Mutex::new(Weak::new());
    static CLEANED: OnceLock<()> = OnceLock::new();
    CLEANED.get_or_init(clean_stale_directories);
    let mut directory = DIRECTORY
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(directory) = directory.upgrade() {
        return Ok(directory);
    }
    let created = Arc::new(
        tempfile::Builder::new()
            .prefix(&format!(
                "tty-graphics-protocol-owner-{}-",
                std::process::id()
            ))
            .tempdir()?,
    );
    *directory = Arc::downgrade(&created);
    Ok(created)
}

#[cfg(unix)]
fn clean_stale_directories() {
    let Ok(entries) = std::fs::read_dir(std::env::temp_dir()) else {
        return;
    };
    for entry in entries.flatten().filter(stale_owned_directory) {
        let _ = std::fs::remove_dir_all(entry.path());
    }
}

#[cfg(unix)]
#[allow(unsafe_code)]
fn stale_owned_directory(entry: &std::fs::DirEntry) -> bool {
    use std::os::unix::fs::MetadataExt;
    let name = entry.file_name();
    let Some(name) = name
        .to_str()
        .and_then(|n| n.strip_prefix("tty-graphics-protocol-owner-"))
    else {
        return false;
    };
    let Some(pid) = name
        .split('-')
        .next()
        .and_then(|pid| pid.parse::<libc::pid_t>().ok())
        .filter(|pid| *pid > 0)
    else {
        return false;
    };
    let Ok(metadata) = std::fs::symlink_metadata(entry.path()) else {
        return false;
    };
    // SAFETY: geteuid has no preconditions. kill with signal zero only checks liveness.
    let dead = unsafe {
        libc::kill(pid, 0) == -1 && io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH)
    };
    dead && metadata.is_dir()
        && metadata.uid() == unsafe { libc::geteuid() }
        && metadata.mode() & 0o777 == 0o700
}

#[cfg(not(unix))]
fn clean_stale_directories() {
    // Without a conservative cross-process liveness check, preserve possible live readers.
}

const SNAPSHOT_BUDGET: usize = 256 * 1024 * 1024;
const HOST_BUDGET: usize = 64 * 1024 * 1024;
const HOST_LINK_LIMIT: usize = 32;
const HOST_TIMEOUT: Duration = Duration::from_secs(10);
#[derive(Debug)]
struct SnapshotBudget {
    used: AtomicUsize,
    limit: usize,
    pools: Mutex<Vec<Weak<Mutex<Spares>>>>,
}

impl SnapshotBudget {
    fn new(limit: usize) -> Self {
        Self {
            used: AtomicUsize::new(0),
            limit,
            pools: Mutex::new(Vec::new()),
        }
    }

    fn register(&self, spares: &Arc<Mutex<Spares>>) {
        let mut pools = self
            .pools
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        pools.retain(|pool| pool.strong_count() != 0);
        pools.push(Arc::downgrade(spares));
    }

    fn reserve(self: &Arc<Self>, bytes: usize) -> io::Result<Reservation> {
        if bytes > self.limit {
            return Err(io::Error::other("terminal frame file budget exceeded"));
        }
        self.try_reserve(bytes)
            .or_else(|| self.reclaim_and_reserve(bytes))
            .ok_or_else(|| io::Error::other("terminal frame file budget exceeded"))
    }

    fn try_reserve(self: &Arc<Self>, bytes: usize) -> Option<Reservation> {
        let mut used = self.used.load(Ordering::Acquire);
        loop {
            let next = used.checked_add(bytes).filter(|sum| *sum <= self.limit)?;
            match self
                .used
                .compare_exchange_weak(used, next, Ordering::AcqRel, Ordering::Acquire)
            {
                Ok(_) => {
                    return Some(Reservation {
                        bytes,
                        budget: Arc::clone(self),
                    });
                }
                Err(actual) => used = actual,
            }
        }
    }

    fn reclaim_and_reserve(self: &Arc<Self>, bytes: usize) -> Option<Reservation> {
        // Only the pressure path visits other screens. Registry -> spares is the sole nested
        // lock order; a pool must release its spare lock before requesting a reservation.
        let mut pools = self
            .pools
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        pools.retain(|pool| pool.strong_count() != 0);
        if let Some(reservation) = self.try_reserve(bytes) {
            return Some(reservation);
        }
        for pool in pools.iter().filter_map(Weak::upgrade) {
            let mut spares = pool
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            while let Some(file) = spares.files.pop() {
                drop(file);
                if let Some(reservation) = self.try_reserve(bytes) {
                    return Some(reservation);
                }
            }
        }
        self.try_reserve(bytes)
    }
}

fn snapshot_budget() -> Arc<SnapshotBudget> {
    static BUDGET: OnceLock<Arc<SnapshotBudget>> = OnceLock::new();
    Arc::clone(BUDGET.get_or_init(|| Arc::new(SnapshotBudget::new(SNAPSHOT_BUDGET))))
}

#[derive(Debug)]
struct Reservation {
    bytes: usize,
    budget: Arc<SnapshotBudget>,
}

impl Drop for Reservation {
    fn drop(&mut self) {
        self.budget.used.fetch_sub(self.bytes, Ordering::AcqRel);
    }
}

// A stream keeps at most two retired allocations, still charged to the process budget. The pool
// belongs to the terminal screen, not a global cache, so closing/resetting it releases its spares.
const SPARE_LIMIT: usize = 2;
const SPARE_BUDGET: usize = 32 * 1024 * 1024;

#[derive(Debug)]
struct SnapshotFile {
    file: tempfile::NamedTempFile,
    _directory: Arc<tempfile::TempDir>,
    reservation: Reservation,
    path: Arc<std::path::Path>,
}

#[derive(Debug)]
struct Spares {
    files: Vec<SnapshotFile>,
    budget: usize,
}

impl Spares {
    fn bytes(&self) -> usize {
        self.files.iter().map(|file| file.reservation.bytes).sum()
    }

    fn put(&mut self, file: SnapshotFile) {
        if self.files.len() < SPARE_LIMIT
            && self.bytes().saturating_add(file.reservation.bytes) <= self.budget
        {
            self.files.push(file);
        }
    }
}

#[derive(Debug)]
pub(crate) struct SnapshotPool {
    spares: Arc<Mutex<Spares>>,
    snapshot_budget: Arc<SnapshotBudget>,
}

impl SnapshotPool {
    pub(crate) fn new(budget: usize) -> Self {
        Self::with_snapshot_budget(budget, snapshot_budget())
    }

    fn with_snapshot_budget(budget: usize, snapshot_budget: Arc<SnapshotBudget>) -> Self {
        let spares = Arc::new(Mutex::new(Spares {
            files: Vec::new(),
            budget: budget.min(SPARE_BUDGET),
        }));
        snapshot_budget.register(&spares);
        Self {
            spares,
            snapshot_budget,
        }
    }

    fn spares(&self) -> std::sync::MutexGuard<'_, Spares> {
        self.spares
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    pub(crate) fn set_budget(&self, budget: usize) {
        let mut spares = self.spares();
        spares.budget = budget.min(SPARE_BUDGET);
        while spares.bytes() > spares.budget {
            spares.files.pop();
        }
    }

    fn destination(&self, len: usize) -> io::Result<SnapshotFile> {
        let mut spares = self.spares();
        // Resize retires obsolete capacities instead of accumulating one pool per frame size.
        spares.files.retain(|file| file.reservation.bytes == len);
        if let Some(mut file) = spares.files.pop() {
            file.file.as_file_mut().rewind()?;
            return Ok(file);
        }
        drop(spares);
        let reservation = self.snapshot_budget.reserve(len)?;
        let directory = snapshot_directory()?;
        let file = tempfile::Builder::new()
            .prefix("frame-")
            .tempfile_in(directory.path())?;
        let path = Arc::from(file.path());
        Ok(SnapshotFile {
            file,
            _directory: directory,
            reservation,
            path,
        })
    }

    pub(crate) fn snapshot(
        self: &Arc<Self>,
        path: &std::path::Path,
        len: usize,
        format: u32,
    ) -> io::Result<FilePixels> {
        let source = open_regular(path)?;
        if source.metadata()?.len() != len as u64 {
            return Err(io::Error::other("invalid raw frame file length"));
        }
        let mut file = self.destination(len)?;
        // Do not truncate an equal-size retired destination: tmpfs can overwrite its allocated
        // pages. Bounded copying still detects a producer changing length during this operation.
        // A failed copy drops the destination, never returning partly written storage to the pool.
        let copied = io::copy(&mut source.take(len as u64 + 1), file.file.as_file_mut())?;
        if copied != len as u64 {
            return Err(io::Error::other(
                "raw frame file changed length during snapshot",
            ));
        }
        Ok(self.pixels(file, len, format))
    }

    /// Reserve storage for `len` bytes before reading a source that can only be read once.
    pub(crate) fn writer(self: &Arc<Self>, len: usize) -> io::Result<SnapshotWriter> {
        Ok(SnapshotWriter {
            file: self.destination(len)?,
            pool: Arc::clone(self),
            len,
        })
    }

    fn pixels(self: &Arc<Self>, file: SnapshotFile, len: usize, format: u32) -> FilePixels {
        FilePixels {
            path: Arc::clone(&file.path),
            len,
            storage: Arc::new(Snapshot {
                file: Some(file),
                pool: Arc::downgrade(self),
                exposed: AtomicBool::new(false),
            }),
            format,
        }
    }
}

/// Reserved snapshot storage being filled. Dropping it unfinished discards the storage.
pub(crate) struct SnapshotWriter {
    file: SnapshotFile,
    pool: Arc<SnapshotPool>,
    len: usize,
}

impl SnapshotWriter {
    /// Copy exactly the reserved length from `source`, failing on a short or long source.
    pub(crate) fn copy_from(&mut self, source: &mut impl Read) -> io::Result<()> {
        let copied = io::copy(
            &mut source.take(self.len as u64 + 1),
            self.file.file.as_file_mut(),
        )?;
        if copied != self.len as u64 {
            return Err(io::Error::other("raw frame source has the wrong length"));
        }
        Ok(())
    }

    pub(crate) fn finish(self, format: u32) -> FilePixels {
        self.pool.pixels(self.file, self.len, format)
    }
}

#[derive(Debug)]
struct Snapshot {
    file: Option<SnapshotFile>,
    pool: Weak<SnapshotPool>,
    /// Another reader was given this path, so the inode is never rewritten for a later frame.
    exposed: AtomicBool,
}

impl Drop for Snapshot {
    fn drop(&mut self) {
        // Ghostty can unlink a handoff path while still reading an open descriptor. Neither
        // disappearance of the link nor the handoff timeout proves the inode is safe to rewrite.
        // Any exposed allocation is therefore permanently excluded from reuse.
        if self.exposed.load(Ordering::Acquire) {
            return;
        }
        if let Some(pool) = self.pool.upgrade()
            && let Some(file) = self.file.take()
        {
            pool.spares().put(file);
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct FilePixels {
    path: Arc<std::path::Path>,
    len: usize,
    storage: Arc<Snapshot>,
    pub(crate) format: u32,
}

impl FilePixels {
    #[cfg(test)]
    pub(crate) fn snapshot(path: &std::path::Path, len: usize, format: u32) -> io::Result<Self> {
        Arc::new(SnapshotPool::new(SPARE_BUDGET)).snapshot(path, len, format)
    }

    pub(crate) fn import(path: &std::path::Path, len: usize, format: u32) -> io::Result<Self> {
        Self::import_with_link(path, len, format, |source, destination| {
            std::fs::hard_link(source, destination)
        })
    }

    fn import_with_link(
        path: &std::path::Path,
        len: usize,
        format: u32,
        link: impl FnOnce(&std::path::Path, &std::path::Path) -> io::Result<()>,
    ) -> io::Result<Self> {
        if !matches!(format, 24 | 32) || len == 0 || !len.is_multiple_of(format as usize / 8) {
            return Err(io::Error::other("invalid immutable pixel format or length"));
        }
        let pool = Arc::new(SnapshotPool::new(0));
        let reservation = pool.snapshot_budget.reserve(len)?;
        let directory = snapshot_directory()?;
        let name = tempfile::Builder::new()
            .prefix("import-")
            .tempfile_in(directory.path())?;
        let private = name.into_temp_path();
        std::fs::remove_file(&private)?;
        if link(path, &private).is_err() {
            drop(reservation);
            let pixels = pool.snapshot(path, len, format)?;
            pixels.expose();
            return Ok(pixels);
        }
        let metadata = std::fs::symlink_metadata(&private)?;
        if !metadata.is_file() || metadata.len() != len as u64 {
            return Err(io::Error::other("invalid immutable file type or length"));
        }
        let file = File::open(&private)?;
        let file = tempfile::NamedTempFile::from_parts(file, private);
        let path = Arc::from(file.path());
        let pixels = pool.pixels(
            SnapshotFile {
                file,
                _directory: directory,
                reservation,
                path,
            },
            len,
            format,
        );
        pixels.expose();
        Ok(pixels)
    }

    pub(crate) fn path(&self) -> &std::path::Path {
        &self.path
    }

    pub(crate) fn len(&self) -> usize {
        self.len
    }

    /// Name this snapshot to a reader outside the process. Its storage is then deleted with the
    /// last handle instead of being rewritten for a later frame, so a late reader finds either
    /// these pixels or no file, never another frame's.
    pub(crate) fn expose(&self) {
        self.storage.exposed.store(true, Ordering::Release);
    }

    pub(crate) fn read(&self) -> io::Result<Vec<u8>> {
        std::fs::read(self.path())
    }

    pub(crate) fn host_link(&self) -> io::Result<HostFile> {
        let mut pending = pending();
        pending.reap(Instant::now());
        if !pending.can_admit(self.len()) {
            return Err(io::Error::other(
                "terminal host file handoff budget exceeded",
            ));
        }
        // tempfile reserves a random name securely. Replace our empty file with a hard link to
        // the immutable snapshot. The producer's original path is never handed to the host.
        let name = tempfile::Builder::new()
            .prefix("tty-graphics-protocol-host-")
            .tempfile()?;
        let path = name.into_temp_path();
        std::fs::remove_file(&path)?;
        std::fs::hard_link(self.path(), &path)?;
        self.expose();
        let path = path.keep().map_err(|error| error.error)?;
        pending.bytes += self.len();
        pending.links.push(PendingLink {
            path: path.clone(),
            bytes: self.len(),
            handed_at: None,
        });
        Ok(HostFile {
            path,
            handed: false,
            backing: Some(self.clone()),
        })
    }
}

struct PendingLink {
    path: PathBuf,
    bytes: usize,
    handed_at: Option<Instant>,
}

#[derive(Default)]
struct Pending {
    links: Vec<PendingLink>,
    bytes: usize,
}

impl Pending {
    fn can_admit(&self, bytes: usize) -> bool {
        self.links.len() < HOST_LINK_LIMIT && self.bytes.saturating_add(bytes) <= HOST_BUDGET
    }

    fn reap(&mut self, now: Instant) {
        self.links.retain(|link| {
            if !link.path.exists()
                || link
                    .handed_at
                    .is_some_and(|at| now.duration_since(at) >= HOST_TIMEOUT)
            {
                let _ = std::fs::remove_file(&link.path);
                self.bytes -= link.bytes;
                false
            } else {
                true
            }
        });
    }
}

fn pending() -> std::sync::MutexGuard<'static, Pending> {
    static PENDING: Mutex<Pending> = Mutex::new(Pending {
        links: Vec::new(),
        bytes: 0,
    });
    PENDING
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

pub(crate) fn reap_host_links() {
    pending().reap(Instant::now());
}

pub(crate) struct HostFile {
    path: PathBuf,
    handed: bool,
    backing: Option<FilePixels>,
}

impl HostFile {
    pub(crate) fn path(&self) -> &std::path::Path {
        &self.path
    }
    pub(crate) fn renew(&mut self) -> io::Result<()> {
        // Retire the failed attempt before reserving another link, so a full budget can retry.
        let _ = std::fs::remove_file(&self.path);
        reap_host_links();
        let fresh = self
            .backing
            .as_ref()
            .ok_or_else(|| io::Error::other("file upload already handed over"))?
            .host_link()?;
        *self = fresh;
        Ok(())
    }

    pub(crate) fn handed_over(&mut self) {
        self.backing = None;
        self.handed = true;
        if let Some(link) = pending()
            .links
            .iter_mut()
            .find(|link| link.path == self.path)
        {
            link.handed_at = Some(Instant::now());
        }
    }
}

impl Drop for HostFile {
    fn drop(&mut self) {
        if !self.handed {
            let _ = std::fs::remove_file(&self.path);
        }
        reap_host_links();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    /// Opening is already too much for a device or a pipe: it can act on the one and wakes whoever
    /// waits on the other.
    #[cfg(unix)]
    #[test]
    fn a_named_pipe_is_refused_without_being_opened() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("pipe");
        let made = std::process::Command::new("mkfifo").arg(&path).status();
        assert!(made.expect("run mkfifo").success());
        let (opened, writer_opened) = std::sync::mpsc::channel();
        let writer = std::thread::spawn({
            let path = path.clone();
            // Returns once somebody opens the other end.
            move || opened.send(File::options().write(true).open(path).is_ok())
        });

        let pool = Arc::new(SnapshotPool::new(1024));
        let end = Instant::now() + Duration::from_millis(50);
        let mut woken = false;
        while !woken && Instant::now() < end {
            assert!(pool.snapshot(&path, 4, 32).is_err());
            woken = writer_opened.recv_timeout(Duration::from_millis(1)).is_ok();
        }
        if !woken {
            drop(File::open(&path).unwrap());
        }
        writer.join().unwrap().ok();
        assert!(!woken, "the pipe was opened");
    }

    #[test]
    fn immutable_import_copy_fallback_and_host_descriptor_keep_original_pixels() {
        let source = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(source.path(), [1; 4]).unwrap();
        let adopted = FilePixels::import_with_link(source.path(), 4, 32, |_, _| {
            Err(io::Error::other("forced cross-filesystem link failure"))
        })
        .unwrap();
        std::fs::write(source.path(), [2; 4]).unwrap();
        let mut host = adopted.host_link().unwrap();
        let mut reader = File::open(host.path()).unwrap();
        host.handed_over();
        std::fs::remove_file(host.path()).unwrap();
        drop(host);
        drop(adopted);
        drop(source);
        let mut pixels = Vec::new();
        reader.read_to_end(&mut pixels).unwrap();
        assert_eq!(pixels, [1; 4]);
    }

    #[test]
    fn snapshot_survives_producer_rewrite_and_removal() {
        let mut source = tempfile::NamedTempFile::new().unwrap();
        source.write_all(&[1, 2, 3, 255]).unwrap();
        let frame = FilePixels::snapshot(source.path(), 4, 32).unwrap();
        std::fs::write(source.path(), [5, 6, 7, 255]).unwrap();
        drop(source);
        assert_eq!(frame.read().unwrap(), [1, 2, 3, 255]);
        let path = frame.path().to_owned();
        drop(frame);
        assert!(!path.exists());
    }

    #[test]
    fn retired_storage_is_reused_only_after_the_last_reader() {
        let source = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(source.path(), [1; 4]).unwrap();
        let pool = Arc::new(SnapshotPool::new(8));
        let first = pool.snapshot(source.path(), 4, 32).unwrap();
        let first_path = first.path().to_owned();
        let reader = first.clone();
        drop(first);
        std::fs::write(source.path(), [2; 4]).unwrap();
        let second = pool.snapshot(source.path(), 4, 32).unwrap();
        assert_ne!(second.path(), first_path);
        assert_eq!(reader.read().unwrap(), [1; 4]);
        drop(reader);
        std::fs::write(source.path(), [3; 4]).unwrap();
        let third = pool.snapshot(source.path(), 4, 32).unwrap();
        assert_eq!(third.path(), first_path);
        assert_eq!(third.read().unwrap(), [3; 4]);
        assert_eq!(second.read().unwrap(), [2; 4]);
    }

    #[test]
    fn unlinked_host_storage_is_never_reused() {
        let source = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(source.path(), [1; 4]).unwrap();
        let pool = Arc::new(SnapshotPool::new(8));
        let frame = pool.snapshot(source.path(), 4, 32).unwrap();
        let snapshot_path = frame.path().to_owned();
        let mut link = frame.host_link().unwrap();
        let mut host_reader = File::open(link.path()).unwrap();
        link.handed_over();
        std::fs::remove_file(link.path()).unwrap();
        drop(link);
        drop(frame);
        assert!(pool.spares().files.is_empty());
        std::fs::write(source.path(), [2; 4]).unwrap();
        let next = pool.snapshot(source.path(), 4, 32).unwrap();
        assert_ne!(next.path(), snapshot_path);
        let mut pixels = Vec::new();
        host_reader.read_to_end(&mut pixels).unwrap();
        assert_eq!(pixels, [1; 4]);
        reap_host_links();
    }

    #[test]
    fn pool_drop_releases_spares_but_preserves_live_frames() {
        let source = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(source.path(), [1; 4]).unwrap();
        let pool = Arc::new(SnapshotPool::new(8));
        let live = pool.snapshot(source.path(), 4, 32).unwrap();
        let retired = pool.snapshot(source.path(), 4, 32).unwrap();
        let retired_path = retired.path().to_owned();
        let live_path = live.path().to_owned();
        drop(retired);
        assert!(retired_path.exists());
        drop(pool);
        assert!(!retired_path.exists());
        assert_eq!(live.read().unwrap(), [1; 4]);
        drop(live);
        assert!(!live_path.exists());
    }

    #[test]
    fn spares_obey_count_budget_resize_and_budget_reduction() {
        let source = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(source.path(), [1; 4]).unwrap();
        let pool = Arc::new(SnapshotPool::new(12));
        let frames: Vec<_> = (0..3)
            .map(|_| pool.snapshot(source.path(), 4, 32).unwrap())
            .collect();
        let paths: Vec<_> = frames.iter().map(|frame| frame.path().to_owned()).collect();
        drop(frames);
        assert_eq!(pool.spares().files.len(), 2);
        assert_eq!(pool.spares().bytes(), 8);
        assert_eq!(paths.iter().filter(|path| path.exists()).count(), 2);
        pool.set_budget(4);
        assert_eq!(pool.spares().bytes(), 4);
        std::fs::write(source.path(), [2; 8]).unwrap();
        let resized = pool.snapshot(source.path(), 8, 32).unwrap();
        assert!(paths.iter().all(|path| !path.exists()));
        let resized_path = resized.path().to_owned();
        drop(resized);
        assert!(!resized_path.exists());
        assert!(pool.spares().files.is_empty());
    }

    #[test]
    fn snapshot_pressure_reclaims_spares_from_independent_idle_pools() {
        // Scale the process limit down so this exercises the real admission/reclamation path
        // with several screens without allocating hundreds of MiB or changing global test state.
        let budget = Arc::new(SnapshotBudget::new(128));
        let source = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(source.path(), [1; 8]).unwrap();
        let pools: Vec<_> = (0..8)
            .map(|_| Arc::new(SnapshotPool::with_snapshot_budget(32, Arc::clone(&budget))))
            .collect();
        for pool in &pools {
            let first = pool.snapshot(source.path(), 8, 32).unwrap();
            let second = pool.snapshot(source.path(), 8, 32).unwrap();
            drop((first, second));
            assert_eq!(pool.spares().bytes(), 16);
        }
        assert_eq!(budget.used.load(Ordering::Acquire), 128);
        let active = Arc::new(SnapshotPool::with_snapshot_budget(32, Arc::clone(&budget)));
        std::fs::write(source.path(), [2; 8]).unwrap();
        let frame = active.snapshot(source.path(), 8, 32).unwrap();
        assert_eq!(frame.read().unwrap(), [2; 8]);
        assert_eq!(
            pools
                .iter()
                .map(|pool| pool.spares().bytes())
                .sum::<usize>(),
            120
        );
        assert_eq!(budget.used.load(Ordering::Acquire), 128);
        drop(active);
        drop(pools);
        assert_eq!(frame.read().unwrap(), [2; 8]);
        assert_eq!(budget.used.load(Ordering::Acquire), 8);
        drop(frame);
        assert_eq!(budget.used.load(Ordering::Acquire), 0);
    }

    #[test]
    fn concurrent_admission_reclaims_spares_without_exceeding_the_budget() {
        let budget = Arc::new(SnapshotBudget::new(64));
        let source = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(source.path(), [1; 8]).unwrap();
        let pools: Vec<_> = (0..4)
            .map(|_| Arc::new(SnapshotPool::with_snapshot_budget(32, Arc::clone(&budget))))
            .collect();
        for pool in &pools {
            let first = pool.snapshot(source.path(), 8, 32).unwrap();
            let second = pool.snapshot(source.path(), 8, 32).unwrap();
            drop((first, second));
        }
        std::fs::write(source.path(), [2; 16]).unwrap();
        let barrier = Arc::new(std::sync::Barrier::new(2));
        let threads: Vec<_> = (0..2)
            .map(|_| {
                let budget = Arc::clone(&budget);
                let barrier = Arc::clone(&barrier);
                let path = source.path().to_owned();
                std::thread::spawn(move || {
                    let pool = Arc::new(SnapshotPool::with_snapshot_budget(32, budget));
                    barrier.wait();
                    pool.snapshot(&path, 16, 32).unwrap()
                })
            })
            .collect();
        let frames: Vec<_> = threads
            .into_iter()
            .map(|thread| thread.join().unwrap())
            .collect();
        assert_eq!(budget.used.load(Ordering::Acquire), 64);
        assert_eq!(
            pools
                .iter()
                .map(|pool| pool.spares().bytes())
                .sum::<usize>(),
            32
        );
        for frame in &frames {
            assert_eq!(frame.read().unwrap(), [2; 16]);
        }
        drop(frames);
        drop(pools);
        assert_eq!(budget.used.load(Ordering::Acquire), 0);
    }

    #[test]
    fn pressure_preserves_live_readers_and_reports_live_budget_exhaustion() {
        let budget = Arc::new(SnapshotBudget::new(32));
        let source = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(source.path(), [1; 8]).unwrap();
        let live_pool = Arc::new(SnapshotPool::with_snapshot_budget(32, Arc::clone(&budget)));
        let live = live_pool.snapshot(source.path(), 8, 32).unwrap();
        let reader = live.clone();
        drop(live);
        let idle = Arc::new(SnapshotPool::with_snapshot_budget(32, Arc::clone(&budget)));
        let first = idle.snapshot(source.path(), 8, 32).unwrap();
        let second = idle.snapshot(source.path(), 8, 32).unwrap();
        drop((first, second));
        let active = Arc::new(SnapshotPool::with_snapshot_budget(32, Arc::clone(&budget)));
        std::fs::write(source.path(), [2; 24]).unwrap();
        let frame = active.snapshot(source.path(), 24, 32).unwrap();
        assert!(idle.spares().files.is_empty());
        assert_eq!(reader.read().unwrap(), [1; 8]);
        assert_eq!(frame.read().unwrap(), [2; 24]);
        assert_eq!(budget.used.load(Ordering::Acquire), 32);
        assert!(idle.snapshot(source.path(), 24, 32).is_err());
        assert_eq!(reader.read().unwrap(), [1; 8]);
        assert_eq!(frame.read().unwrap(), [2; 24]);
        // An impossible request must not evict otherwise useful spare storage.
        drop(reader);
        assert_eq!(live_pool.spares().bytes(), 8);
        std::fs::write(source.path(), [3; 40]).unwrap();
        assert!(idle.snapshot(source.path(), 40, 32).is_err());
        assert_eq!(live_pool.spares().bytes(), 8);
    }

    #[test]
    fn invalid_source_does_not_consume_retired_storage() {
        let source = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(source.path(), [1; 4]).unwrap();
        let pool = Arc::new(SnapshotPool::new(8));
        let frame = pool.snapshot(source.path(), 4, 32).unwrap();
        let path = frame.path().to_owned();
        drop(frame);
        std::fs::write(source.path(), [2; 3]).unwrap();
        assert!(pool.snapshot(source.path(), 4, 32).is_err());
        assert_eq!(pool.spares().bytes(), 4);
        assert_eq!(std::fs::read(path).unwrap(), [1; 4]);
    }

    #[test]
    fn submitted_link_survives_snapshot_and_cache_drop() {
        let mut source = tempfile::NamedTempFile::new().unwrap();
        source.write_all(&[1, 2, 3, 255]).unwrap();
        let frame = FilePixels::snapshot(source.path(), 4, 32).unwrap();
        let mut link = frame.host_link().unwrap();
        let path = link.path().to_owned();
        link.handed_over();
        drop(frame);
        drop(link);
        assert_eq!(std::fs::read(&path).unwrap(), [1, 2, 3, 255]);
        std::fs::remove_file(path).unwrap();
        reap_host_links();
    }

    #[test]
    fn unsubmitted_link_is_removed() {
        let mut source = tempfile::NamedTempFile::new().unwrap();
        source.write_all(&[1, 2, 3, 255]).unwrap();
        let frame = FilePixels::snapshot(source.path(), 4, 32).unwrap();
        let link = frame.host_link().unwrap();
        let path = link.path().to_owned();
        drop(link);
        assert!(!path.exists());
    }

    #[test]
    fn pending_links_expire_and_return_their_budget() {
        let file = tempfile::NamedTempFile::new().unwrap();
        let path = file.into_temp_path().keep().unwrap();
        let now = Instant::now();
        let mut pending = Pending {
            links: vec![PendingLink {
                path: path.clone(),
                bytes: 4,
                handed_at: Some(now - HOST_TIMEOUT),
            }],
            bytes: 4,
        };
        pending.reap(now);
        assert_eq!(pending.bytes, 0);
        assert!(pending.links.is_empty());
        assert!(!path.exists());
    }

    #[test]
    fn host_admission_bounds_bytes_and_link_count() {
        let mut pending = Pending {
            bytes: HOST_BUDGET - 4,
            links: Vec::new(),
        };
        assert!(pending.can_admit(4));
        assert!(!pending.can_admit(5));
        pending.bytes = 0;
        pending.links = (0..HOST_LINK_LIMIT)
            .map(|_| PendingLink {
                path: PathBuf::new(),
                bytes: 0,
                handed_at: None,
            })
            .collect();
        assert!(!pending.can_admit(1));
    }

    #[test]
    fn invalid_lengths_do_not_create_snapshots() {
        let source = tempfile::NamedTempFile::new().unwrap();
        assert!(FilePixels::snapshot(source.path(), 4, 32).is_err());
        assert!(FilePixels::snapshot(source.path(), SNAPSHOT_BUDGET + 1, 32).is_err());
    }
}
