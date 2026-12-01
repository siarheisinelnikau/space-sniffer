//! Owns the GUI instance before it can read or write shared application state.

use eframe::egui;
use notify::{Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use std::{
    ffi::OsString,
    fs::{self, File, OpenOptions, TryLockError},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

// Secondary processes wait only while a GUI is completing startup or shutdown.
const ACTIVATION_TIMEOUT: Duration = Duration::from_secs(8);
const RETRY_INTERVAL: Duration = Duration::from_millis(25);
// Large enough for a maximum-length Windows path in UTF-16.
const MAX_REQUEST_BYTES: u64 = 128 * 1024;
const REQUEST_EXTENSION: &str = "open";

pub(crate) struct Primary {
    pub(crate) mailbox: PathBuf,
    // Closing this handle releases the OS lock, including after abrupt termination.
    _lock: File,
}

pub(crate) fn claim(directory: &Path, path: Option<&Path>) -> io::Result<Option<Primary>> {
    let mailbox = directory.join("open-requests");
    fs::create_dir_all(&mailbox)?;
    // Never truncate or unlink the lock file: existing handles must share its identity.
    let lock = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(directory.join("gui.lock"))?;
    let started = Instant::now();
    let mut request: Option<tempfile::TempPath> = None;
    loop {
        if let Some(request) = &request
            && !request.try_exists()?
        {
            return Ok(None);
        }
        match lock.try_lock() {
            Ok(()) => {
                if let Some(request) = request {
                    // The previous primary may have accepted the request just before exit.
                    if !request.try_exists()? {
                        return Ok(None);
                    }
                    request.close()?;
                }
                return Ok(Some(Primary {
                    mailbox,
                    _lock: lock,
                }));
            }
            Err(TryLockError::WouldBlock) => {}
            Err(TryLockError::Error(error)) => return Err(error),
        }
        if request.is_none() {
            // Same-directory atomic publication lets the consumer see only complete requests.
            let mut file = tempfile::NamedTempFile::new_in(&mailbox)?;
            if let Some(path) = path {
                file.write_all(&encode_path(&std::path::absolute(path)?))?;
            }
            let dest = file.path().with_extension(REQUEST_EXTENSION);
            file.into_temp_path().persist_noclobber(&dest)?;
            request = Some(tempfile::TempPath::try_from_path(dest)?);
        }
        if started.elapsed() >= ACTIVATION_TIMEOUT {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "Space Sniffer did not accept the open request",
            ));
        }
        std::thread::sleep(RETRY_INTERVAL);
    }
}

pub(crate) struct Mailbox {
    directory: PathBuf,
    pending: Arc<AtomicBool>,
    _watcher: RecommendedWatcher,
}

impl Mailbox {
    pub(crate) fn watch(directory: PathBuf, ctx: egui::Context) -> notify::Result<Self> {
        let pending = Arc::new(AtomicBool::new(true));
        let wake = pending.clone();
        let mut watcher = notify::recommended_watcher(move |event: notify::Result<Event>| {
            if event.is_ok_and(|event| {
                matches!(
                    event.kind,
                    EventKind::Create(_) | EventKind::Modify(_) | EventKind::Any
                ) && event.paths.iter().any(|path| is_request(path))
            }) {
                wake.store(true, Ordering::Release);
                ctx.request_repaint_after(Duration::from_millis(1));
            }
        })?;
        watcher.watch(&directory, RecursiveMode::NonRecursive)?;
        Ok(Self {
            directory,
            pending,
            _watcher: watcher,
        })
    }

    pub(crate) fn receive(&self) -> impl Iterator<Item = (PathBuf, Option<PathBuf>)> + use<> {
        let entries = self
            .pending
            .swap(false, Ordering::AcqRel)
            .then(|| fs::read_dir(&self.directory).ok())
            .flatten();
        entries.into_iter().flatten().filter_map(|entry| {
            let path = entry.ok()?.path();
            if !is_request(&path) {
                return None;
            }
            let result = read_request(&path);
            match result {
                Ok(root) => Some((path, root)),
                Err(_) => {
                    let _ = fs::remove_file(path);
                    None
                }
            }
        })
    }
}

fn is_request(path: &Path) -> bool {
    path.extension().is_some_and(|ext| ext == REQUEST_EXTENSION)
}

fn read_request(path: &Path) -> io::Result<Option<PathBuf>> {
    let mut bytes = Vec::new();
    File::open(path)?
        .take(MAX_REQUEST_BYTES + 1)
        .read_to_end(&mut bytes)?;
    if bytes.is_empty() {
        return Ok(None);
    }
    if bytes.len() as u64 <= MAX_REQUEST_BYTES
        && let Some(root) = decode_path(bytes).map(PathBuf::from)
        && root.is_absolute()
    {
        return Ok(Some(root));
    }
    Err(io::Error::new(
        io::ErrorKind::InvalidData,
        "Invalid Space Sniffer open request",
    ))
}

#[cfg(windows)]
fn encode_path(path: &Path) -> Vec<u8> {
    use std::os::windows::ffi::OsStrExt;
    path.as_os_str()
        .encode_wide()
        .flat_map(u16::to_le_bytes)
        .collect()
}

#[cfg(windows)]
fn decode_path(bytes: Vec<u8>) -> Option<OsString> {
    use std::os::windows::ffi::OsStringExt;
    let (words, tail) = bytes.as_chunks::<2>();
    tail.is_empty().then(|| {
        OsString::from_wide(
            &words
                .iter()
                .copied()
                .map(u16::from_le_bytes)
                .collect::<Vec<_>>(),
        )
    })
}

#[cfg(unix)]
fn encode_path(path: &Path) -> Vec<u8> {
    use std::os::unix::ffi::OsStrExt;
    path.as_os_str().as_bytes().to_vec()
}

#[cfg(unix)]
fn decode_path(bytes: Vec<u8>) -> Option<OsString> {
    use std::os::unix::ffi::OsStringExt;
    Some(OsString::from_vec(bytes))
}
