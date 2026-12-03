//! Opt-in recording of actual CPU-rendered startup frames for visual verification.

use serde::Serialize;
use std::{
    fs, io,
    path::PathBuf,
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

// Longer than the normal splash and its transition into the workspace.
const RECORD_FOR: Duration = Duration::from_secs(3);
// Allow up to three seconds at the Windows host's 60 Hz render limit.
const MAX_FRAMES: usize = 180;

#[derive(Serialize)]
struct Metadata {
    width: u32,
    height: u32,
    milliseconds: u64,
    splash: bool,
}

struct Frame {
    metadata: Metadata,
    pixels: Vec<u32>,
}

pub(crate) struct Recorder {
    start: Option<Instant>,
    armed: bool,
    sender: Option<mpsc::SyncSender<Frame>>,
    writer: Option<thread::JoinHandle<io::Result<()>>>,
}

impl Recorder {
    pub(crate) fn from_env() -> io::Result<Option<Self>> {
        let Some(directory) = std::env::var_os("SPACE_SNIFFER_STARTUP_RECORD_TO") else {
            return Ok(None);
        };
        let directory = PathBuf::from(directory);
        fs::create_dir(&directory)?;
        let (sender, receiver) = mpsc::sync_channel::<Frame>(6);
        let writer = thread::Builder::new()
            .name("startup-frame-writer".into())
            .spawn(move || {
                let mut manifest = Vec::new();
                for frame in receiver.into_iter().take(MAX_FRAMES) {
                    fs::write(
                        directory.join(format!("{:03}.bgrx", manifest.len())),
                        bytemuck::cast_slice(&frame.pixels),
                    )?;
                    manifest.push(frame.metadata);
                }
                fs::write(
                    directory.join("frames.json"),
                    serde_json::to_vec_pretty(&manifest)?,
                )
            })?;
        Ok(Some(Self {
            start: None,
            armed: std::env::var_os("SPACE_SNIFFER_TEST_RECORD_OPEN").is_none(),
            sender: Some(sender),
            writer: Some(writer),
        }))
    }

    pub(crate) fn open_requested(&mut self) {
        self.armed = true;
    }

    pub(crate) fn needs_pixels(&self, now: Instant) -> bool {
        self.armed
            && self
                .start
                .is_none_or(|start| now.duration_since(start) < RECORD_FOR)
    }

    pub(crate) fn presented(
        &mut self,
        now: Instant,
        (width, height): (u32, u32),
        splash: bool,
        pixels: Vec<u32>,
    ) {
        let start = *self.start.get_or_insert(now);
        if let Some(sender) = &self.sender {
            let _ = sender.try_send(Frame {
                metadata: Metadata {
                    width,
                    height,
                    milliseconds: now.duration_since(start).as_millis() as u64,
                    splash,
                },
                pixels,
            });
        }
    }

    pub(crate) fn finish(mut self) -> io::Result<()> {
        self.sender.take();
        self.writer
            .take()
            .expect("startup recording has a writer")
            .join()
            .map_err(|_| io::Error::other("Startup recording writer failed"))?
    }
}
