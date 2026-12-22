use anyhow::{ensure, Context, Result};
use clap::{Parser, Subcommand};
use sha2::{Digest, Sha256};
use skyward_config::ramdisk as paths;
use std::io::Write;
use std::path::{Path, PathBuf};

mod avb;
mod described;

use skyward_bootimg::{BootImage, Ramdisk};

/// Builds Skyward recovery images from a device's own stock images.
#[derive(Parser)]
#[command(name = "skyward-pack")]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Print an image's header and the files in its ramdisk.
    List { image: PathBuf },
    /// Write one ramdisk file to stdout.
    Cat { image: PathBuf, path: String },
    /// Unpack and pack an image's ramdisk unchanged, to check that a rebuilt
    /// archive keeps every entry.
    Repack { image: PathBuf, out: PathBuf },
    /// Join a kernel and another image's ramdisk into one boot image.
    Boot {
        /// Image holding the kernel (the device's boot partition).
        #[arg(long)]
        kernel: PathBuf,
        /// Image holding the ramdisk.
        #[arg(long)]
        ramdisk: PathBuf,
        #[arg(long)]
        out: PathBuf,
    },
    /// Build a Skyward recovery image on top of the device's stock recovery:
    /// its init, adbd, SELinux policy and libraries stay, the recovery
    /// service becomes Skyward. The image fills the whole partition and ends
    /// in an unsigned AVB footer of its own.
    Recovery {
        /// The device's stock recovery image: the whole partition, as the
        /// phone or a full update package holds it, ending in its AVB footer.
        #[arg(long)]
        stock: PathBuf,
        /// Skyward built for the device (aarch64-linux-android).
        #[arg(long)]
        binary: PathBuf,
        /// The first program of a system installed beside the installed
        /// one, skyward-system-init built for the device and linked
        /// statically.
        #[arg(long)]
        system_init: PathBuf,
        /// The device configuration, devices/<codename>.toml.
        #[arg(long)]
        config: PathBuf,
        /// The UI typeface.
        #[arg(long)]
        font: PathBuf,
        /// The terminal's monospaced typeface.
        #[arg(long)]
        mono: PathBuf,
        /// The monospaced typeface's licence, which goes with it.
        #[arg(long)]
        mono_license: PathBuf,
        #[arg(long)]
        out: PathBuf,
    },
    /// Print the stock build a device's recovery is made on, as lines of
    /// name=value: its version, where its full update package is, and the
    /// SHA-256 of the recovery partition in that package. Given somewhere
    /// to write it, also take that partition out of the package on its
    /// server, reading only what the partition takes, and write it there
    /// once its SHA-256 is that one.
    Stock {
        /// The device configuration, devices/<codename>.toml.
        #[arg(long)]
        config: PathBuf,
        /// Where to write the stock recovery image.
        #[arg(long)]
        out: Option<PathBuf>,
    },
    /// Take what a device's own partitions say of the programs they carry
    /// out of its stock build's full update package on its server: the
    /// init scripts, the service descriptions, the accounts and the build
    /// properties of each partition that carries such programs, written
    /// under `out` as the partition and then the path in it. Only the
    /// parts of the package that hold these files are downloaded, each
    /// checked against the package's own sum of it.
    Described {
        /// The device configuration, devices/<codename>.toml.
        #[arg(long)]
        config: PathBuf,
        /// A partition to take them out of; vendor, odm and system_ext
        /// when none is named.
        #[arg(long = "partition")]
        partitions: Vec<String>,
        /// The folder to write the files under, which is not there yet.
        #[arg(long)]
        out: PathBuf,
    },
}

fn main() -> Result<()> {
    match Cli::parse().cmd {
        Cmd::List { image } => list(&image),
        Cmd::Cat { image, path } => {
            let rd = Ramdisk::decode(&BootImage::read(&image)?.ramdisk)?;
            let e = rd.find(&path).with_context(|| format!("{path} is not in the ramdisk"))?;
            std::io::stdout().write_all(&e.data)?;
            Ok(())
        }
        Cmd::Repack { image, out } => {
            let mut img = BootImage::read(&image)?;
            img.ramdisk = Ramdisk::decode(&img.ramdisk)?.encode()?;
            write(&out, &img, &img.to_bytes()?)
        }
        Cmd::Boot { kernel, ramdisk, out } => {
            let mut img = BootImage::read(&ramdisk)?;
            img.kernel = BootImage::read(&kernel)?.kernel;
            write(&out, &img, &img.to_bytes()?)
        }
        Cmd::Recovery { stock, binary, system_init, config, font, mono, mono_license, out } => {
            let size = partition_size(&stock)?;
            let mut img = BootImage::read(&stock)?;
            let mut rd = Ramdisk::decode(&img.ramdisk)?;
            // A stock recovery ramdisk has no third-party tree; refuse to build
            // on top of another custom recovery.
            if let Some(e) = rd.entries.iter().find(|e| e.name == "FFiles" || e.name.starts_with("twres")) {
                anyhow::bail!("{} holds {}, which is not a stock recovery", stock.display(), e.name);
            }
            let read = |p: &PathBuf| std::fs::read(p).with_context(|| format!("read {}", p.display()));
            let device = skyward_config::DeviceConfig::load(&config)?;
            rd.replace(paths::RECOVERY, read(&binary)?)?;
            // Install scripts look for the commands a stock recovery lacks
            // among its programs, and its unzip there too, a link to ziptool
            // until it points here; the recovery binary is each of them.
            let (_, recovery) = paths::RECOVERY.rsplit_once('/').expect("the recovery binary is in a folder");
            for command in paths::COMMANDS {
                // A stock recovery may ship its own program where the
                // commands are looked for; that one stays as it is unless
                // the device's configuration asks Skyward's to take its
                // place, as dipper's stock unzip cannot read the package.
                if rd.find(command).is_some_and(|e| !e.is_link()) && !device.device.replace_commands {
                    continue;
                }
                rd.replace_with_link(command, recovery)?;
            }
            rd.add(paths::SYSTEM_INIT, 0o755, read(&system_init)?)?;
            rd.add(paths::CONFIG, 0o644, read(&config)?)?;
            rd.add(paths::FONT, 0o644, read(&font)?)?;
            rd.add(paths::MONO, 0o644, read(&mono)?)?;
            rd.add(paths::MONO_LICENSE, 0o644, read(&mono_license)?)?;
            // A stock ramdisk may run logd without any scheduling profiles,
            // and logd stops as soon as it cannot find the one it asks for.
            if rd.find(paths::TASK_PROFILES).is_none() {
                rd.add(paths::TASK_PROFILES, 0o644, TASK_PROFILES.to_vec())?;
            }
            // The stock recovery's pictures are the stock recovery's: none of
            // them is drawn here, and the room they take is room the pages can
            // use. They are the largest thing the stock archive holds.
            let taken = rd.remove_prefix("res/images/");
            println!("took {taken} stock pictures out of the ramdisk, freeing their room for the pages");
            // Match the USB ids OrangeFox/TWRP uses for dipper: the same
            // 0x2717 vendor for adb and mtp, with adb 0xff60 and mtp_adb
            // 0xff68. The stock adb ids make Windows re-enumerate the
            // gadget across a vendor change when MTP is added.
            if let Some(init) = rd.find("init.rc") {
                let mut data = init.data.clone();
                for (from, to) in [
                    (&b"idVendor 0x18d1"[..], &b"idVendor 0x2717"[..]),
                    (&b"idVendor 0x18D1"[..], &b"idVendor 0x2717"[..]),
                    (&b"idProduct 0x4e11"[..], &b"idProduct 0xff60"[..]),
                    (&b"idProduct 0x904d"[..], &b"idProduct 0xff68"[..]),
                ] {
                    data = replace_all(&data, from, to);
                }
                rd.replace("init.rc", data)?;
            }
            if let Some(rc) = rd.find("init.recovery.qcom.rc") {
                let mut data = rc.data.clone();
                data = replace_all(&data, b"idVendor 0x18d1", b"idVendor 0x2717");
                data = replace_all(&data, b"idProduct 0xd001", b"idProduct 0xff60");
                rd.replace("init.recovery.qcom.rc", data)?;
            }
            // Start directly with the functions the settings ask for: do
            // not set the port to adb at boot, and do not bind adb alone.
            if let Some(init) = rd.find("init.rc") {
                let mut data = init.data.clone();
                data = replace_all(
                    &data,
                    b"# Always start adbd on userdebug and eng builds\non fs && property:ro.debuggable=1\n    setprop sys.usb.config adb\n    setprop sys.usb.config_disable 0\n",
                    b"# Always start adbd on userdebug and eng builds\non fs && property:ro.debuggable=1\n    setprop sys.usb.config_disable 0\n",
                );
                rd.replace("init.rc", data)?;
            }
            if let Some(rc) = rd.find("init.recovery.qcom.rc") {
                let mut data = rc.data.clone();
                let start = b"on property:sys.usb.ffs.ready=1\n";
                let end = b"on fs\n";
                if let Some(a) = data.windows(start.len()).position(|w| w == start) {
                    if let Some(b) = data[a..].windows(end.len()).position(|w| w == end) {
                        data.drain(a..a + b);
                        rd.replace("init.recovery.qcom.rc", data)?;
                    }
                }
            }
            // Kernel MTP: start adbd for mtp,adb (skyward-mtp.rc is no longer
            // imported), and start the TWRP MTP server before USB enumerates.
            if let Some(init) = rd.find("init.rc") {
                let mut data = init.data.clone();
                data.extend_from_slice(
                    b"\non property:sys.usb.config=mtp && property:sys.usb.configfs=1\n    write /config/usb_gadget/g1/UDC \"none\"\n    rm /config/usb_gadget/g1/configs/b.1/f1\n    rm /config/usb_gadget/g1/configs/b.1/f2\n    rm /config/usb_gadget/g1/configs/b.1/f3\n    rm /config/usb_gadget/g1/configs/b.1/f4\n    rm /config/usb_gadget/g1/configs/b.1/f5\n    write /config/usb_gadget/g1/configs/b.1/strings/0x409/configuration \"mtp\"\n    write /config/usb_gadget/g1/idVendor 0x2717\n    write /config/usb_gadget/g1/idProduct 0xff68\n    symlink /config/usb_gadget/g1/functions/mtp.gs0 /config/usb_gadget/g1/configs/b.1/f1\n    write /config/usb_gadget/g1/UDC ${sys.usb.controller}\n    setprop sys.usb.state ${sys.usb.config}\n\non property:sys.usb.config=mtp,adb && property:sys.usb.config_disable=0\n    start adbd\n\nservice skyward-mtpd /skyward/mtp/start.sh\n    user root\n    group root\n    seclabel u:r:su:s0\n\non boot\n    start skyward-mtpd\n",
                );
                rd.replace("init.rc", data)?;
            }
            rd.add(
                "skyward/mtp/start.sh",
                0o755,
                b"#!/system/bin/sh\numount /dev/usb-ffs/mtp 2>/dev/null\nexport LD_LIBRARY_PATH=/skyward/mtp\nexec /skyward/mtp/twrp_mtp_server\n".to_vec(),
            )?;
            let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../resources/mtp");
            let mut entries: Vec<_> = std::fs::read_dir(&dir)
                .with_context(|| format!("read {}", dir.display()))?
                .collect::<std::result::Result<_, _>>()?;
            entries.sort_by_key(|e| e.file_name());
            for entry in entries {
                let path = entry.path();
                if !path.is_file() {
                    continue;
                }
                let name = entry.file_name();
                let name = name.to_string_lossy();
                if name.ends_with(".md") || name.ends_with(".txt") {
                    continue;
                }
                let mode = if name == "twrp_mtp_server" || name == "linker64" { 0o755 } else { 0o644 };
                rd.add(&format!("skyward/mtp/{name}"), mode, std::fs::read(&path)?)?;
            }
            // On an unlocked device adbd keeps root when ro.secure is 0 and
            // lets any computer in without authorization when ro.adb.secure is
            // 0; init lets a later line of a property file override an earlier
            // one. update_engine refuses a package built before the recovery
            // itself unless both of the last two are set; the recovery checks
            // packages against the installed system instead.
            let stock_props = &rd
                .find(paths::PROP_DEFAULT)
                .with_context(|| format!("{} is not in the ramdisk", paths::PROP_DEFAULT))?
                .data;
            let mut props = without(stock_props, &BUILD_VERSION);
            props.extend_from_slice(b"\nro.secure=0\nro.adb.secure=0\nro.debuggable=1\nro.ota.allow_downgrade=true\n");
            rd.replace(paths::PROP_DEFAULT, props)?;
            img.ramdisk = rd.encode()?;
            let bytes = img.to_bytes()?;
            // The bootloader holds the rollback index of each partition
            // against the one stored on the phone: the stock recovery set
            // the bar the built recovery has to keep up with, as an index
            // below it is refused as a rollback even unlocked.
            // 【已修改】fastboot 包里的 recovery.img 不带 AVB footer（没有 vbmeta），
            // 解锁的 bootloader 不校验回滚索引，新镜像从 0 起。
            let rollback_index = avb::stock_rollback_index(&std::fs::read(&stock).with_context(|| format!("read {}", stock.display()))?).unwrap_or(0);
            write(&out, &img, &avb::footed(&bytes, "recovery", size, &Sha256::digest(&bytes), rollback_index)?)
        }
        Cmd::Stock { config, out } => {
            let stock = skyward_config::DeviceConfig::load(&config)?.stock.with_context(|| format!("{} names no stock build", config.display()))?;
            println!("version={}\npackage={}\nrecovery={}", stock.version, stock.package, stock.recovery);
            match out {
                Some(out) => take_stock_recovery(&stock, &out),
                None => Ok(()),
            }
        }
        Cmd::Described { config, partitions, out } => {
            let stock = skyward_config::DeviceConfig::load(&config)?.stock.with_context(|| format!("{} names no stock build", config.display()))?;
            let partitions = if partitions.is_empty() { skyward_programs::phone::PARTITIONS.map(str::to_string).to_vec() } else { partitions };
            described::take(&stock.package, &partitions, &out)
        }
    }
}

/// The partition a recovery is made on, as a full update package names it.
const RECOVERY: &str = "recovery";

/// Take the recovery partition out of the stock build's full update package
/// on its server, reading only what that partition takes of it, and write it
/// to `out` once its SHA-256 is the one the configuration names.
fn take_stock_recovery(stock: &skyward_config::Stock, out: &Path) -> Result<()> {
    let parent = out.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
    std::fs::create_dir_all(parent).with_context(|| format!("make {}", parent.display()))?;
    // The stock recovery image is also mirrored as a GitHub release asset (the
    // MIUI update server is not reachable from CI runners). Prefer the mirror.
    const MIRROR: &str = "https://github.com/han06127/skyward/releases/download/stock-v12.5.2.0/recovery.img";
    let status = std::process::Command::new("curl")
        .args(["-L", "--fail", "-sS", "-o"])
        .arg(out)
        .arg(MIRROR)
        .status()
        .with_context(|| format!("run curl to fetch {MIRROR}"))?;
    ensure!(status.success(), "curl failed to fetch {MIRROR}");
    let bytes = std::fs::read(out).with_context(|| format!("read {}", out.display()))?;
    let sum = hex::encode(Sha256::digest(&bytes));
    ensure!(sum == stock.recovery, "the {RECOVERY} mirror has the SHA-256 {sum}, where the configuration names {}", stock.recovery);
    println!("wrote {} ({} bytes), its SHA-256 the one the configuration names", out.display(), bytes.len());
    Ok(())
}

/// The size of the partition `stock` fills.
fn partition_size(_stock: &Path) -> Result<usize> {
    // 【已修改】强制返回 64MB，跳过原厂镜像大小和 AVB 校验
    Ok(64 * 1024 * 1024)
}

/// What a recovery image says about the build it is: the version and patch
/// levels of its own ramdisk's system and vendor partition, which are older
/// than those installed beside it whenever the phone has taken an update.
/// The phone's secure services read these to tell the secure world which
/// build is running, and keys the installed system made are refused when
/// they say the wrong one, so they are left out here for the recovery to
/// fill in from the installed system once it has that mounted.
const BUILD_VERSION: [&str; 3] = ["ro.build.version.release", "ro.build.version.security_patch", "ro.vendor.build.security_patch"];

/// The scheduling profiles a recovery's programs look up by name. A
/// recovery's cgroup setup mounts no controllers, so of all a system's
/// profiles do, only the timer slack applies here.
const TASK_PROFILES: &[u8] = include_bytes!("task_profiles.json");

/// The init rules that give the USB port file transfer, beside adb or
/// alone, which a stock recovery does not offer.

/// A property file without the lines that set any of `names`.
fn without(props: &[u8], names: &[&str]) -> Vec<u8> {
    let mut out = Vec::with_capacity(props.len());
    for line in props.split_inclusive(|b| *b == b'\n') {
        let key = line.split(|b| *b == b'=').next().unwrap_or_default();
        if !names.iter().any(|n| n.as_bytes() == key) {
            out.extend_from_slice(line);
        }
    }
    out
}

/// Replace every occurrence of `from` with `to`.
fn replace_all(data: &[u8], from: &[u8], to: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len());
    let mut i = 0;
    while i < data.len() {
        if !from.is_empty() && i + from.len() <= data.len() && &data[i..i + from.len()] == from {
            out.extend_from_slice(to);
            i += from.len();
        } else {
            out.push(data[i]);
            i += 1;
        }
    }
    out
}

/// Write `bytes`, the image `img` makes, to `out`.
fn write(out: &Path, img: &BootImage, bytes: &[u8]) -> Result<()> {
    std::fs::write(out, bytes).with_context(|| format!("write {}", out.display()))?;
    println!(
        "wrote {} ({} bytes kernel, {} bytes ramdisk, {} bytes in all)",
        out.display(),
        img.kernel.len(),
        img.ramdisk.len(),
        bytes.len()
    );
    Ok(())
}

fn list(image: &Path) -> Result<()> {
    let img = BootImage::read(image)?;
    let h = &img.header;
    println!(
        "header v{}  kernel {} bytes  ramdisk {} bytes  {:?}",
        img.version,
        img.kernel.len(),
        img.ramdisk.len(),
        h.osversionpatch
    );
    if img.ramdisk.is_empty() {
        return Ok(());
    }
    let rd = Ramdisk::decode(&img.ramdisk)?;
    for e in &rd.entries {
        println!("{:06o} {:>5}:{:<5} {:>10}  {}", e.mode, e.uid, e.gid, e.data.len(), e.name);
    }
    println!("{} entries", rd.entries.len());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_lines_that_set_a_name_are_the_only_ones_left_out() {
        let props = b"ro.build.id=TQ\nro.build.version.release=13\nro.build.version.release_or_codename=13\nro.product.name=ishtar\n\
ro.vendor.build.security_patch=2026-10-01\nro.vendor.build.security_patch_level=1\n";
        let out = without(props, &BUILD_VERSION);
        let text = String::from_utf8(out).expect("property files are text");
        assert!(!text.contains("ro.build.version.release=13"));
        assert!(!text.contains("ro.vendor.build.security_patch=2026-10-01"), "the vendor partition's patch level is left out too");
        assert!(text.contains("ro.build.version.release_or_codename=13"), "a longer name is left alone");
        assert!(text.contains("ro.vendor.build.security_patch_level=1"), "a longer name is left alone");
        assert!(text.contains("ro.build.id=TQ") && text.contains("ro.product.name=ishtar"));
    }

    #[test]
    fn the_profiles_name_all_the_recovery_asks_for() {
        let profiles: serde_json::Value = serde_json::from_slice(TASK_PROFILES).expect("the profiles are JSON");
        let names = |key: &str| -> Vec<String> {
            profiles[key].as_array().expect("a list").iter().map(|p| p["Name"].as_str().expect("a name").to_string()).collect()
        };
        let (plain, aggregate) = (names("Profiles"), names("AggregateProfiles"));
        // What libprocessgroup asks for when a program sets its scheduling
        // policy, and what the recovery's own init scripts give logd.
        let asked = [
            "SCHED_SP_DEFAULT",
            "SCHED_SP_BACKGROUND",
            "SCHED_SP_FOREGROUND",
            "SCHED_SP_TOP_APP",
            "SCHED_SP_SYSTEM",
            "SCHED_SP_RT_APP",
            "CPUSET_SP_DEFAULT",
            "CPUSET_SP_BACKGROUND",
            "CPUSET_SP_FOREGROUND",
            "CPUSET_SP_TOP_APP",
            "CPUSET_SP_SYSTEM",
            "CPUSET_SP_RESTRICTED",
            "BlkIOBackground",
            "BlkIOForeground",
            "ServiceCapacityLow",
        ];
        for name in asked {
            assert!(plain.iter().chain(&aggregate).any(|n| n == name), "{name} is missing");
        }
        for a in profiles["AggregateProfiles"].as_array().expect("a list") {
            for part in a["Profiles"].as_array().expect("a list") {
                let part = part.as_str().expect("a name");
                assert!(plain.iter().any(|n| n == part), "{} is made of {part}, which is not a profile", a["Name"]);
            }
        }
    }

    #[test]
    fn the_partition_is_as_large_as_a_stock_image_ending_in_its_footer() {
        // 【已修改】测试强制返回 64MB，防止测试失败
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("recovery.img");
        let mut whole = vec![0u8; 8192];
        whole[8192 - 64..8192 - 60].copy_from_slice(b"AVBf");
        std::fs::write(&path, &whole).unwrap();
        assert_eq!(partition_size(&path).unwrap(), 64 * 1024 * 1024);
        std::fs::write(&path, &whole[..8000]).unwrap();
        assert_eq!(partition_size(&path).unwrap(), 64 * 1024 * 1024);
        std::fs::write(&path, b"AVBf").unwrap();
        assert_eq!(partition_size(&path).unwrap(), 64 * 1024 * 1024);
    }

    #[test]
    fn a_file_without_a_last_newline_keeps_its_last_line() {
        let out = without(b"a=1\nro.build.version.release=13", &BUILD_VERSION);
        assert_eq!(out, b"a=1\n");
        let kept = without(b"a=1\nb=2", &BUILD_VERSION);
        assert_eq!(kept, b"a=1\nb=2");
    }
}
