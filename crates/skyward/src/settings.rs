//! Where what the pages keep between starts lives: the settings, and the
//! WLAN networks joined with their passwords, each in a file of the
//! recovery's own on /metadata, which every phone here has, which needs no
//! screen lock to open, and which is there before the data partition opens,
//! in fastboot too. Skyward keeps /metadata read-only; it is writable only
//! while a file is written.
//!
//! A phone without /metadata (dipper) keeps them on the persist partition
//! instead, mounted at /mnt/persist: clearing data or cache leaves it alone,
//! so the choices a user made survive a factory reset.

use anyhow::{Context, Result};
use skyward_block::mount;
use skyward_net::saved::SavedNetworks;
use skyward_ui::settings::{Kept, Settings};
use std::fs::{self, File, OpenOptions};
use std::io::{ErrorKind, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

const METADATA: &str = "/metadata";
/// Where a phone without /metadata keeps the files: the persist partition,
/// as the static mounts of this port put it.
const PERSIST_FOLDER: &str = "/mnt/persist/skyward";
/// The networks joined. Their passwords are in it, so it is root's alone
/// to read and to write.
const NETWORKS_MODE: u32 = 0o600;

/// The folder the keep files live in: /metadata/skyward where the phone has
/// a metadata partition, the persist partition where it does not.
fn folder() -> PathBuf {
    match own_partition() {
        true => Path::new(METADATA).join("skyward"),
        false => PathBuf::from(PERSIST_FOLDER),
    }
}

fn settings_file() -> PathBuf {
    folder().join("settings.json")
}

fn networks_file() -> PathBuf {
    folder().join("networks.json")
}

/// What the settings file holds. The recovery starts as well where it
/// cannot be read, as with /metadata damaged, so why goes to the kernel
/// log.
pub fn read() -> Result<Kept> {
    match with_metadata(read_file) {
        Ok(kept) => Ok(kept),
        Err(e) => {
            skyward_sys::kmsg(&format!("the settings were not read: {e:#}"))?;
            Ok(Kept::Unreadable)
        }
    }
}

fn read_file() -> Result<Kept> {
    let file = settings_file();
    match fs::read_to_string(&file) {
        Ok(text) => match Settings::read(&text) {
            Ok(settings) => Ok(Kept::Held(Box::new(settings))),
            Err(e) => {
                skyward_sys::kmsg(&format!("{} does not read as settings, and is written afresh: {e:#}", file.display()))?;
                Ok(Kept::Nothing)
            }
        },
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(Kept::Nothing),
        Err(e) => Err(e).with_context(|| format!("read {}", file.display())),
    }
}

/// What the file of networks holds, read as the settings are.
pub fn read_networks() -> Result<Kept<SavedNetworks>> {
    match with_metadata(read_networks_file) {
        Ok(kept) => Ok(kept),
        Err(e) => {
            skyward_sys::kmsg(&format!("the networks kept were not read: {e:#}"))?;
            Ok(Kept::Unreadable)
        }
    }
}

fn read_networks_file() -> Result<Kept<SavedNetworks>> {
    let file = networks_file();
    match fs::read_to_string(&file) {
        Ok(text) => match SavedNetworks::read(&text) {
            Ok(networks) => Ok(Kept::Held(Box::new(networks))),
            Err(e) => {
                skyward_sys::kmsg(&format!("{} does not read as networks, and is written afresh: {e:#}", file.display()))?;
                Ok(Kept::Nothing)
            }
        },
        // A file is written even with no network to keep, so that one
        // missing later tells of a /metadata made afresh.
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(Kept::Nothing),
        Err(e) => Err(e).with_context(|| format!("read {}", file.display())),
    }
}

/// Write `settings` whole: into a file beside theirs, flushed, then moved
/// over it, with /metadata writable only meanwhile.
pub fn write(settings: &Settings) -> Result<()> {
    write_whole(&settings_file(), &settings.text(), None)
}

/// Write `networks` whole, as the settings are written, into a file no one
/// but root reads.
pub fn write_networks(networks: &SavedNetworks) -> Result<()> {
    write_whole(&networks_file(), &networks.text(), Some(NETWORKS_MODE))
}

fn write_whole(file: &Path, text: &str, mode: Option<u32>) -> Result<()> {
    with_metadata(|| {
        let own = own_partition();
        if own {
            skyward_vab::metadata_writable(true)?;
        }
        let wrote = write_file(file, text, mode);
        if !own {
            return wrote;
        }
        let back = skyward_vab::metadata_writable(false);
        wrote?;
        back
    })
}

/// Write `text` into a file beside `file`, then move it over `file`. With a
/// `mode`, the file is made anew with it, so that what an earlier write
/// left behind lends it no other.
fn write_file(file: &Path, text: &str, mode: Option<u32>) -> Result<()> {
    let dir = folder();
    let writing = { let mut p = file.as_os_str().to_owned(); p.push(".new"); PathBuf::from(p) };
    fs::create_dir_all(&dir).with_context(|| format!("make {}", dir.display()))?;
    let mut made = match mode {
        None => File::create(&writing).with_context(|| format!("make {}", writing.display()))?,
        Some(mode) => {
            match fs::remove_file(&writing) {
                Err(e) if e.kind() != ErrorKind::NotFound => return Err(e).with_context(|| format!("take away {}", writing.display())),
                _ => {}
            }
            OpenOptions::new().write(true).create_new(true).mode(mode).open(&writing).with_context(|| format!("make {}", writing.display()))?
        }
    };
    made.write_all(text.as_bytes()).with_context(|| format!("write {}", writing.display()))?;
    made.sync_all().with_context(|| format!("write {}", writing.display()))?;
    fs::rename(&writing, file).with_context(|| format!("move {} over {}", writing.display(), file.display()))?;
    File::open(&dir).and_then(|folder| folder.sync_all()).with_context(|| format!("write {}", dir.display()))
}

/// Whether the phone has a partition of its own for what the recovery keeps
/// between starts. Android 11 and later do; the older ones get the persist
/// partition instead (dipper fork: was the cache partition).
fn own_partition() -> bool {
    Path::new(skyward_block::BY_NAME).join("metadata").exists()
}

fn with_metadata<T>(work: impl FnOnce() -> Result<T>) -> Result<T> {
    // dipper: no metadata partition — the files live on /mnt/persist, which
    // the static mounts bring up before the pages read the settings.
    if !own_partition() {
        return work();
    }
    let at = Path::new(METADATA);
    if mount::is_mount_point(at)? {
        return work();
    }
    fs::create_dir_all(at).with_context(|| format!("make {}", at.display()))?;
    let metadata = Path::new(skyward_block::BY_NAME).join("metadata");
    let device = if metadata.exists() { metadata } else { Path::new(skyward_block::BY_NAME).join("cache") };
    let mut mounted = true;
    if let Err(e) = mount::mount_ro(&device, at) {
        let busy = e.downcast_ref::<std::io::Error>().is_some_and(|e| e.raw_os_error() == Some(16));
        if !busy {
            return Err(e);
        }
        mounted = false;
    }
    let done = work();
    if mounted {
        mount::umount(at)?;
    }
    done
}
