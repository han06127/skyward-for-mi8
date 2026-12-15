//! Where what the pages keep between starts lives: the settings, and the
//! WLAN networks joined with their passwords, each in a file of the
//! recovery's own on /metadata, which every phone here has, which needs no
//! screen lock to open, and which is there before the data partition opens,
//! in fastboot too. Skyward keeps /metadata read-only; it is writable only
//! while a file is written.

use anyhow::{Context, Result};
use skyward_block::mount;
use skyward_net::saved::SavedNetworks;
use skyward_ui::settings::{Kept, Settings};
use std::fs::{self, File, OpenOptions};
use std::io::{ErrorKind, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

const METADATA: &str = "/metadata";
const FOLDER: &str = "/metadata/skyward";
const FILE: &str = "/metadata/skyward/settings.json";
/// The networks joined. Their passwords are in it, so it is root's alone
/// to read and to write.
const NETWORKS: &str = "/metadata/skyward/networks.json";
const NETWORKS_MODE: u32 = 0o600;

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
    match fs::read_to_string(FILE) {
        Ok(text) => match Settings::read(&text) {
            Ok(settings) => Ok(Kept::Held(Box::new(settings))),
            Err(e) => {
                skyward_sys::kmsg(&format!("{FILE} does not read as settings, and is written afresh: {e:#}"))?;
                Ok(Kept::Nothing)
            }
        },
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(Kept::Nothing),
        Err(e) => Err(e).with_context(|| format!("read {FILE}")),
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
    match fs::read_to_string(NETWORKS) {
        Ok(text) => match SavedNetworks::read(&text) {
            Ok(networks) => Ok(Kept::Held(Box::new(networks))),
            Err(e) => {
                skyward_sys::kmsg(&format!("{NETWORKS} does not read as networks, and is written afresh: {e:#}"))?;
                Ok(Kept::Nothing)
            }
        },
        // A file is written even with no network to keep, so that one
        // missing later tells of a /metadata made afresh.
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(Kept::Nothing),
        Err(e) => Err(e).with_context(|| format!("read {NETWORKS}")),
    }
}

/// Write `settings` whole: into a file beside theirs, flushed, then moved
/// over it, with /metadata writable only meanwhile.
pub fn write(settings: &Settings) -> Result<()> {
    write_whole(FILE, &settings.text(), None)
}

/// Write `networks` whole, as the settings are written, into a file no one
/// but root reads.
pub fn write_networks(networks: &SavedNetworks) -> Result<()> {
    write_whole(NETWORKS, &networks.text(), Some(NETWORKS_MODE))
}

fn write_whole(file: &str, text: &str, mode: Option<u32>) -> Result<()> {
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
fn write_file(file: &str, text: &str, mode: Option<u32>) -> Result<()> {
    let writing = format!("{file}.new");
    fs::create_dir_all(FOLDER).with_context(|| format!("make {FOLDER}"))?;
    let mut made = match mode {
        None => File::create(&writing).with_context(|| format!("make {writing}"))?,
        Some(mode) => {
            match fs::remove_file(&writing) {
                Err(e) if e.kind() != ErrorKind::NotFound => return Err(e).with_context(|| format!("take away {writing}")),
                _ => {}
            }
            OpenOptions::new().write(true).create_new(true).mode(mode).open(&writing).with_context(|| format!("make {writing}"))?
        }
    };
    made.write_all(text.as_bytes()).with_context(|| format!("write {writing}"))?;
    made.sync_all().with_context(|| format!("write {writing}"))?;
    fs::rename(&writing, file).with_context(|| format!("move {writing} over {file}"))?;
    File::open(FOLDER).and_then(|folder| folder.sync_all()).with_context(|| format!("write {FOLDER}"))
}

/// Do `work` on /metadata, mounted read-only for the moment where it is not
/// mounted, as in fastboot, and taken away again after.
/// Whether the phone has a partition of its own for what the recovery keeps
/// between starts. Android 11 and later do; the older ones get the cache
/// partition instead, mounted where they are and never remounted.
fn own_partition() -> bool {
    Path::new(skyward_block::BY_NAME).join("metadata").exists()
}

/// Point /metadata at the cache partition on a phone without one, once.
fn borrow_cache() -> Result<()> {
    let at = Path::new(METADATA);
    if fs::symlink_metadata(at).is_ok() {
        return Ok(());
    }
    std::os::unix::fs::symlink("/cache", at).with_context(|| format!("show /cache at {}", at.display()))?;
    Ok(())
}

fn with_metadata<T>(work: impl FnOnce() -> Result<T>) -> Result<T> {
    // 【已修改】没有 metadata 分区的机型（Android 10 及更早）直接用 cache：
    // /cache 已经挂着、可写，不需要再挂一次再 remount。
    if !own_partition() {
        borrow_cache()?;
        return work();
    }
    let at = Path::new(METADATA);
    if mount::is_mount_point(at)? {
        return work();
    }
    // 【已修改】Android 10 及更早的机型没有 metadata 分区，借 cache 分区存设置：
    // 它同样不受屏幕锁保护，也在 data 打开之前就在。
    // 挂载点目录不一定在 ramdisk 里，先建出来。
    fs::create_dir_all(at).with_context(|| format!("make {}", at.display()))?;
    let metadata = Path::new(skyward_block::BY_NAME).join("metadata");
    let device = if metadata.exists() { metadata } else { Path::new(skyward_block::BY_NAME).join("cache") };
    // 【已修改】分区可能已经挂着（例如别处先挂过），EBUSY 不算错；
    // 只有这一次挂上的才由这里卸下。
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
