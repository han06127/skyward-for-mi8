//! Phones without A/B slots or super keep each partition where the partition
//! table puts it: no logical partitions to map, no slot to pick. The recovery
//! mounts the ones it needs straight from their block devices.

use anyhow::{bail, Context, Result};
use skyward_block::{mount, BY_NAME};
use skyward_vab::{Mounted, Mounts};
use std::fs;
use std::path::{Path, PathBuf};

/// Where the phone's own data partition is mounted once it is unlocked.
const DATA: &str = "/data";

/// The partitions a recovery mounts on such a phone, in this order: the
/// system's own read-only ones, then the writable ones it keeps settings and
/// downloads in.
// modem 是裸固件（挂在 /vendor/firmware_mnt），vendor_dlkm 在 dipper 上不存在。
pub const PARTS: [&str; 8] = ["system", "vendor", "product", "system_ext", "odm", "cust", "cache", "persist"];

/// Where a partition goes in recovery. `system` goes to `/mnt/system`, since
/// `/system` holds recovery itself; a partition whose mount point directory
/// the ramdisk already has, as `/vendor`, uses it; any other goes under
/// `/mnt`.
pub fn mount_point(base: &str) -> PathBuf {
    let root = Path::new("/").join(base);
    if base != "system" && fs::symlink_metadata(&root).is_ok_and(|m| m.is_dir()) {
        root
    } else {
        Path::new("/mnt").join(base)
    }
}

/// The partition table's own name for `base`, if the phone has such a
/// partition at all.
pub fn device(base: &str) -> Option<PathBuf> {
    let name = fs::read_link(Path::new(BY_NAME).join(base)).ok()?;
    let dev = Path::new("/dev/block").join(name.file_name()?);
    dev.exists().then_some(dev)
}

/// Mount every partition the phone has of [`PARTS`], writable where its
/// filesystem opens that way and read-only otherwise, and report the ones
/// that would not mount as damaged rather than failing the whole recovery: a
/// phone whose `cache` is broken still has to start.
pub fn mount_all() -> Mounts {
    let mut partitions = Vec::new();
    let mut damaged = Vec::new();
    for base in PARTS {
        let Some(dev) = device(base) else { continue };
        let point = mount_point(base);
        if let Err(e) = fs::create_dir_all(&point) {
            damaged.push(format!("{base}: create {}: {e}", point.display()));
            continue;
        }
        // 进程重启后这些分区可能还挂着：先看，别重复挂。
        if let Ok(Some(shown)) = mount::visible(&point) {
            partitions.push(Mounted {
                partition: base.to_string(),
                device: dev,
                mount_point: point,
                filesystem: shown.filesystem,
            });
            continue;
        }
        match mount::mount_rw(&dev, &point) {
            Ok((filesystem, writable)) => partitions.push(Mounted {
                partition: base.to_string(),
                device: dev,
                mount_point: point,
                filesystem: format!("{filesystem}{}", if writable { "" } else { " (ro)" }),
            }),
            Err(e) => damaged.push(format!("{base}: {e:#}")),
        }
    }
    // /data: 未加密时直接挂，加密的留给解锁流程。
    if let Some(dev) = device("userdata") {
        if data_encrypted() {
            damaged.push("userdata: encrypted, unlock it first".to_string());
        } else {
            let point = Path::new("/mnt/userdata").to_path_buf();
            let _ = fs::create_dir_all(&point);
            match mount::mount_rw(&dev, &point) {
                Ok((filesystem, writable)) => partitions.push(Mounted {
                    partition: "userdata".to_string(),
                    device: dev,
                    mount_point: point,
                    filesystem: format!("{filesystem}{}", if writable { "" } else { " (ro)" }),
                }),
                Err(e) => damaged.push(format!("userdata: {e:#}")),
            }
        }
    }
    Mounts { partitions, damaged }
}

/// Whether the phone's data partition is encrypted, as its own fstab says.
/// Encrypted, it is only readable through the unlock pages, which map it
/// with the key the phone's keys give; mounting the raw partition would
/// show ciphertext and could damage it.
fn data_encrypted() -> bool {
    let text = fs::read_to_string("/vendor/etc/fstab.qcom").unwrap_or_default();
    ["forceencrypt", "fileencryption", "keydirectory", "inlinecrypt"].iter().any(|k| text.contains(k))
}

/// Whether the phone's data partition is encrypted, for the mount page.
pub fn data_locked() -> bool {
    device("userdata").is_some() && data_encrypted()
}

/// Mount `base`, as the mount page asks. `/data` is refused here while it is
/// encrypted: mounting the raw partition would show ciphertext and could
/// damage it, and the unlock pages mount its decrypted form themselves.
pub fn mount_one(base: &str) -> Result<()> {
    // 解密后 /data 挂在 /data 本身：那一行是它，已经挂上了，不用再挂，
    // 更不能拿原始分区去盖它。
    if base == "userdata" && mount::is_mount_point(Path::new(DATA))? {
        return Ok(());
    }
    let dev = device(base).with_context(|| format!("the phone has no {base} partition"))?;
    if base == "userdata" && data_encrypted() {
        bail!("userdata is encrypted; unlock it first");
    }
    let point = mount_point(base);
    fs::create_dir_all(&point).with_context(|| format!("make {}", point.display()))?;
    mount::mount_rw(&dev, &point).map(|_| ()).with_context(|| format!("mount {base}"))
}

/// Unmount `base`, as the mount page asks. `userdata` comes off `/data`
/// where it was unlocked and mounted there, and off `/mnt/userdata` otherwise.
pub fn unmount_one(base: &str) -> Result<()> {
    if base == "userdata" && mount::is_mount_point(Path::new(DATA))? {
        return mount::umount(Path::new(DATA)).with_context(|| format!("unmount {base}"));
    }
    mount::umount(&mount_point(base)).with_context(|| format!("unmount {base}"))
}

/// Take the phone's own partitions off before an install writes over them,
/// as [`crate::services::pin`] keeps the programs a computer's keys hold on
/// the mounts they use: those are detached rather than taken away, and what
/// nothing holds comes off whole.
pub fn detach(services: &[skyward_config::Service]) -> Result<()> {
    let mut mounted: Vec<Mounted> = Vec::new();
    for base in PARTS {
        let point = mount_point(base);
        if let Ok(Some(shown)) = mount::visible(&point) {
            mounted.push(Mounted {
                partition: base.to_string(),
                device: device(base).unwrap_or_else(|| point.clone()),
                mount_point: point,
                filesystem: shown.filesystem,
            });
        }
    }
    let busy = crate::services::pin(services, &mounted)?;
    // Everything mounted on the partitions comes off too, and deepest first:
    // a partition with something of the phone's still mounted on it, as the
    // modem and its firmware are, will not come off before that does.
    let mut points: Vec<PathBuf> = mounted.iter().map(|m| m.mount_point.clone()).collect();
    for line in fs::read_to_string("/proc/mounts").unwrap_or_default().lines() {
        let Some(field) = line.split_whitespace().nth(1) else { continue };
        let point = PathBuf::from(field.replace("\\040", " "));
        if mounted.iter().any(|m| point != m.mount_point && point.starts_with(&m.mount_point)) {
            points.push(point);
        }
    }
    points.sort_by_key(|p| std::cmp::Reverse(p.components().count()));
    points.dedup();
    for point in points {
        if busy.contains(&point) {
            mount::umount_detach_over(&point)?;
            continue;
        }
        // Held by something else, as the phone's own services hold theirs: it
        // is detached rather than kept, so the script that writes over the
        // partition is not stopped by what the old one held.
        if mount::umount_over(&point).is_err() {
            mount::umount_detach_over(&point)?;
        }
    }
    Ok(())
}

/// The rows the mount page shows: each partition the phone has, where it
/// goes, and whether it is mounted now.
pub fn rows(services: &[skyward_config::Service]) -> Result<Vec<skyward_ui::app::MountRow>> {
    use skyward_ui::app::MountRow;
    let holders = skyward_block::mount::holders()?;
    let mut rows = Vec::new();
    for base in PARTS {
        if device(base).is_none() {
            continue;
        }
        let point = mount_point(base);
        let shown = match mount::visible(&point)? {
            Some(v) => Some(v),
            None => None,
        };
        let mut using = std::collections::BTreeSet::new();
        if let Some(v) = &shown
            && let Some(names) = holders.get(&v.device)
        {
            using.extend(names.iter().cloned());
        }
        for s in services.iter().filter(|s| !s.oneshot && s.uses(&point)) {
            if let Some(program) = Path::new(&s.path).file_name() {
                using.insert(program.to_string_lossy().into_owned());
            }
        }
        rows.push(MountRow {
            base: base.to_string(),
            point: point.display().to_string(),
            mounted: shown.is_some(),
            holders: using.into_iter().collect(),
        });
    }
    // /data 也列出来：解密后它挂在 /data 本身，没解锁时那行说它是加密的、
    // 要先解锁。
    if device("userdata").is_some() {
        let raw = Path::new("/mnt/userdata").to_path_buf();
        let data = Path::new(DATA);
        let shown = match mount::visible(data)? {
            Some(v) => Some((data.to_path_buf(), v)),
            None => mount::visible(&raw)?.map(|v| (raw.clone(), v)),
        };
        rows.push(MountRow {
            base: "userdata".to_string(),
            point: shown.as_ref().map(|(p, _)| p.display().to_string()).unwrap_or_else(|| raw.display().to_string()),
            mounted: shown.is_some(),
            holders: shown
                .as_ref()
                .and_then(|(_, v)| holders.get(&v.device))
                .map(|names| names.iter().cloned().collect())
                .unwrap_or_default(),
        });
    }
    Ok(rows)
}
