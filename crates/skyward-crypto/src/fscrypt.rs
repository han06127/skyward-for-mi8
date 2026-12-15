//! Letting a key into a filesystem, so the files it was used on can be
//! read. The kernel keeps the key for the filesystem, not for any one
//! file, and names it by a hash it works out itself.

use anyhow::{bail, Context, Result};
use std::path::Path;

/// How long the name the kernel gives a key is.
pub const NAME_BYTES: usize = 16;

/// Let `raw` into the filesystem holding `mount`.
///
/// Two kinds of kernel are in the world. Older ones name a key by a
/// descriptor a directory carries and keep it under the `logon` type in a
/// shared `fscrypt` keyring; newer ones take the key through an ioctl that
/// hands back an identifier. The kernel says which it is by which call
/// works, so both are tried: the ioctl first, then the keyring. A phone
/// opens its own files whichever kernel it runs.
#[cfg(target_os = "android")]
pub fn add_key(mount: &Path, raw: &[u8], wrapped: bool) -> Result<[u8; NAME_BYTES]> {
    match add_key_by_ioctl(mount, raw, wrapped) {
        Ok(name) => Ok(name),
        Err(why) => add_key_by_keyring(mount, raw).with_context(|| format!("the kernel took neither way of letting the key in ({why:#})")),
    }
}

/// The newer way: one ioctl, which names the key itself. A directory only
/// accepts this when its policy is one of the newer kind.
#[cfg(target_os = "android")]
fn add_key_by_ioctl(mount: &Path, raw: &[u8], wrapped: bool) -> Result<[u8; NAME_BYTES]> {
    use std::os::fd::AsRawFd;
    /// The request's fixed part, before the key itself.
    const HEADER_BYTES: usize = 80;
    /// The key is named by what the kernel makes of it rather than by
    /// anything this side chooses.
    const BY_IDENTIFIER: u32 = 2;
    /// The key is one only the storage hardware can unwrap.
    const HARDWARE_WRAPPED: u32 = 1;
    const ADD_KEY: u32 = 0xc050_6617;

    let mut arg = vec![0u8; HEADER_BYTES + raw.len()];
    arg[0..4].copy_from_slice(&BY_IDENTIFIER.to_ne_bytes());
    arg[40..44].copy_from_slice(&(raw.len() as u32).to_ne_bytes());
    if wrapped {
        arg[76..80].copy_from_slice(&HARDWARE_WRAPPED.to_ne_bytes());
    }
    arg[HEADER_BYTES..].copy_from_slice(raw);
    let dir = std::fs::File::open(mount).with_context(|| format!("open {}", mount.display()))?;
    if unsafe { libc::ioctl(dir.as_raw_fd(), ADD_KEY as libc::Ioctl, arg.as_mut_ptr()) } != 0 {
        return Err(std::io::Error::last_os_error()).with_context(|| format!("let a key into {}", mount.display()));
    }
    let mut name = [0u8; NAME_BYTES];
    name.copy_from_slice(&arg[8..8 + NAME_BYTES]);
    Ok(name)
}

/// The older way, by the `logon` keyring, which names keys by the
/// descriptor their directory carries.
#[cfg(target_os = "android")]
fn add_key_by_keyring(mount: &Path, raw: &[u8]) -> Result<[u8; NAME_BYTES]> {
    let named = add_fscrypt_key(mount, raw)?;
    let mut name = [0u8; NAME_BYTES];
    let bytes = named.as_bytes();
    let take = bytes.len().min(NAME_BYTES);
    name[..take].copy_from_slice(&bytes[..take]);
    Ok(name)
}

/// Whether the names and contents under `dir` read as they are: it is not
/// encrypted, or the key it is encrypted with is in the kernel. A user's
/// own files read only once that user's key is let in.
#[cfg(target_os = "android")]
pub fn unlocked(dir: &Path) -> Result<bool> {
    use std::os::fd::AsRawFd;
    const GET_POLICY: u32 = 0xc009_6616;
    const GET_KEY_STATUS: u32 = 0xc080_661a;
    /// How the first kind of policy names its key, and how the second does.
    const BY_DESCRIPTOR: u32 = 1;
    const BY_IDENTIFIER: u32 = 2;
    /// The second kind of policy is the largest: its version, three bytes
    /// of how it encrypts, four reserved, and the key's name.
    const POLICY_BYTES: usize = 24;
    const PRESENT: u32 = 2;

    let folder = std::fs::File::open(dir).with_context(|| format!("open {}", dir.display()))?;
    let mut policy = [0u8; 8 + POLICY_BYTES];
    policy[..8].copy_from_slice(&(POLICY_BYTES as u64).to_ne_bytes());
    if unsafe { libc::ioctl(folder.as_raw_fd(), GET_POLICY as libc::Ioctl, policy.as_mut_ptr()) } != 0 {
        let e = std::io::Error::last_os_error();
        // The folder is not encrypted, or its filesystem was made without
        // the means to encrypt any, as one that holds a partition the
        // phone keeps plain may be. Old kernels answer ENOTTY for an ioctl
        // they do not know (the MI 8's 4.9 does): treat it as "nothing
        // encrypted here" too.
        if matches!(e.raw_os_error(), Some(libc::ENODATA | libc::ENOTTY | libc::EOPNOTSUPP)) {
            return Ok(true);
        }
        return Err(e).with_context(|| format!("read how {} is encrypted", dir.display()));
    }
    let mut status = [0u8; 128];
    match policy[8] {
        0 => {
            status[..4].copy_from_slice(&BY_DESCRIPTOR.to_ne_bytes());
            status[8..16].copy_from_slice(&policy[12..20]);
        }
        2 => {
            status[..4].copy_from_slice(&BY_IDENTIFIER.to_ne_bytes());
            status[8..8 + NAME_BYTES].copy_from_slice(&policy[16..16 + NAME_BYTES]);
        }
        other => bail!("{} is encrypted under a policy of version {other}, which is not known here", dir.display()),
    }
    if unsafe { libc::ioctl(folder.as_raw_fd(), GET_KEY_STATUS as libc::Ioctl, status.as_mut_ptr()) } != 0 {
        return Err(std::io::Error::last_os_error()).with_context(|| format!("ask whether the key for {} is in", dir.display()));
    }
    Ok(u32::from_ne_bytes(status[64..68].try_into().expect("four bytes")) == PRESENT)
}

/// Whether what a phone says about how it encrypts its files means the
/// keys are ones only the storage hardware can unwrap.
pub fn hardware_wrapped(mode: &str) -> bool {
    mode.split(['+', ':']).any(|part| part == "wrappedkey_v0")
}

/// Read the name the phone recorded for a key it let in, to check against
/// the name the kernel works out now.
pub fn recorded_name(path: &Path) -> Result<[u8; NAME_BYTES]> {
    let raw = std::fs::read(path).with_context(|| format!("read {}", path.display()))?;
    match <[u8; NAME_BYTES]>::try_from(&raw[..]) {
        Ok(name) => Ok(name),
        Err(_) => bail!("{} holds {} bytes, and a key's name is {NAME_BYTES}", path.display(), raw.len()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_phone_says_whether_the_hardware_holds_the_keys() {
        assert!(hardware_wrapped("aes-256-xts:aes-256-cts:v2+inlinecrypt_optimized+wrappedkey_v0"));
        assert!(!hardware_wrapped("aes-256-xts:aes-256-cts:v2"));
        assert!(!hardware_wrapped("aes-256-xts:aes-256-cts:v2+wrappedkey_v1"));
    }

    #[test]
    fn a_name_is_read_back_only_at_its_own_length() {
        let dir = std::env::temp_dir().join(format!("skyward-fscrypt-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let good = dir.join("ref");
        std::fs::write(&good, [7u8; NAME_BYTES]).unwrap();
        assert_eq!(recorded_name(&good).unwrap(), [7u8; NAME_BYTES]);
        let short = dir.join("short");
        std::fs::write(&short, [7u8; 8]).unwrap();
        assert!(recorded_name(&short).is_err());
    }
}

/// Let the storage hardware hold the ICE key the data partition is
/// encrypted under, the way the phone's own `cryptfs_hw` service does on
/// the phones that encrypt through it instead of through the kernel's
/// fscrypt. `key` is the raw key, `mode` the cipher the phone named.
#[cfg(target_os = "android")]
pub fn set_ice_key(hardware: &skyward_binder::driver::Binder, key: &[u8], mode: &str) -> Result<()> {
    use skyward_binder::hidl::{self, Answer, Message};
    const SERVICE: &str = "vendor.qti.hardware.cryptfshw@1.0::ICryptfsHw";
    const SET_KEY: u32 = 1;
    let device = hidl::find(hardware, SERVICE, "default")?
        .with_context(|| format!("{SERVICE} is not running; the phone's cryptfs service has to be started first"))?;
    let hex: String = key.iter().map(|b| format!("{b:02x}")).collect();
    let mut msg = Message::call(SERVICE);
    msg.text(&hex);
    msg.text(mode);
    let reply = device.transact(SET_KEY, &msg)?;
    let mut read = Answer::new(reply.bytes());
    read.status()?;
    let ret = read.i32().context("read what the storage hardware said")?;
    if ret != 0 {
        bail!("the storage hardware refused the key with {ret}");
    }
    Ok(())
}

/// Let `key` into the filesystem holding `dir`. The kernel names a key the
/// old way, `<filesystem>:<descriptor>` under the `logon` type, in the
/// `fscrypt` keyring every key of the phone shares. The descriptor is the
/// first eight bytes of the key hashed twice with SHA-512, and the key is
/// held under the name of the cipher the policy encrypts with: this writes
/// both, so a key names the thing it opens rather than one the caller chose.
#[cfg(target_os = "android")]
pub fn add_fscrypt_key(dir: &Path, key: &[u8]) -> Result<String> {
    // The cipher a directory's policy names for its contents, so a key is
    // read the way the phone wrote its names. A directory with no policy
    // of its own is taken as the phone's own default.
    let mode = policy_mode(dir).unwrap_or(FS_ENCRYPTION_MODE_AES_256_XTS);
    add_fscrypt_key_mode(dir, key, mode)
}

/// The ciphers a key is read with, as the kernel numbers them.
#[cfg(target_os = "android")]
const FS_ENCRYPTION_MODE_AES_256_XTS: u32 = 1;
#[cfg(target_os = "android")]
const FS_ENCRYPTION_MODE_AES_256_CTS: u32 = 4;

/// The cipher the directory at `dir` encrypts with, from the policy it
/// carries, where it carries one.
#[cfg(target_os = "android")]
fn policy_mode(dir: &Path) -> Option<u32> {
    use std::os::fd::AsRawFd;
    /// The v1 policy: version, two modes, flags, descriptor.
    const GET_POLICY: u32 = 0x400c6615;
    let folder = std::fs::File::open(dir).ok()?;
    let mut policy = [0u8; 12];
    if unsafe { libc::ioctl(folder.as_raw_fd(), GET_POLICY as libc::Ioctl, policy.as_mut_ptr()) } != 0 {
        return None;
    }
    // The names a directory holds are what a key is read for first; the
    // contents cipher is the one the storage hardware takes instead.
    // The names are read with the CTS cipher; the contents cipher is the
    // one the storage hardware takes instead, and a key is read for names.
    match policy[2] {
        1 => Some(FS_ENCRYPTION_MODE_AES_256_XTS),
        _ => Some(FS_ENCRYPTION_MODE_AES_256_CTS),
    }
}

/// The same, with the cipher named outright.
#[cfg(target_os = "android")]
pub fn add_fscrypt_key_mode(dir: &Path, key: &[u8], mode: u32) -> Result<String> {
    use sha2::{Digest, Sha512};
    /// What the kernel reads for a `logon` key: the cipher, the key, its length.
    #[repr(C)]
    struct FscryptKey {
        mode: u32,
        raw: [u8; 64],
        size: u32,
    }
    /// Linux's KEY_SPEC_SESSION_KEYRING. (KEY_SPEC_PROCESS_KEYRING is -2,
    /// which is what a key added there is seen by the thread that added it
    /// and its process only.)
    const SESSION_KEYRING: i32 = -3;
    const SEARCH: libc::c_ulong = 10;

    let _ = dir;
    if key.len() > 64 {
        bail!("a key of {} bytes is longer than the kernel takes", key.len());
    }
    // The name the kernel knows the key by: SHA-512 of SHA-512 of the key.
    let once = Sha512::digest(key);
    let twice = Sha512::digest(once);
    let descriptor: String = twice[..8].iter().map(|b| format!("{b:02x}")).collect();

    // The keyring every key of the phone is kept in, made if the init that
    // normally makes it has not run.
    let name = std::ffi::CString::new("fscrypt")?;
    let type_name = std::ffi::CString::new("keyring")?;
    let found = unsafe { libc::syscall(libc::SYS_keyctl, SEARCH, SESSION_KEYRING, type_name.as_ptr(), name.as_ptr(), SESSION_KEYRING) };
    let keyring = if found >= 0 {
        found as i32
    } else {
        let made = unsafe { libc::syscall(libc::SYS_add_key, type_name.as_ptr(), name.as_ptr(), std::ptr::null::<u8>(), 0usize, SESSION_KEYRING) };
        if made < 0 {
            return Err(std::io::Error::last_os_error()).context("make the fscrypt keyring");
        }
        made as i32
    };

    // One payload for all three names, as the phone's own cryptfs writes it.
    let mut payload = FscryptKey { mode, raw: [0u8; 64], size: key.len() as u32 };
    payload.raw[..key.len()].copy_from_slice(key);

    let mut done = Vec::new();
    let mut last = String::new();
    for kind in ["ext4", "f2fs", "fscrypt"] {
        let description = std::ffi::CString::new(format!("{kind}:{descriptor}"))?;
        let logon = std::ffi::CString::new("logon")?;
        let serial = unsafe {
            libc::syscall(libc::SYS_add_key, logon.as_ptr(), description.as_ptr(), &payload as *const FscryptKey, std::mem::size_of::<FscryptKey>(), keyring)
        };
        if serial >= 0 {
            done.push(format!("{kind}:{descriptor}"));
        } else {
            last = format!("{kind}: {}", std::io::Error::last_os_error());
        }
    }
    if done.is_empty() {
        bail!("the kernel took none of the key's names ({last})")
    }
    Ok(done.join(", "))
}

/// Make sure the process has a session keyring, before any thread of it is
/// spawned. The keys fscrypt reads are linked into the session's keyring:
/// one made after the threads are made is seen only by the thread that made
/// it, and a thread of its own reads the names of an encrypted folder as
/// the scrambled ones on disk.
#[cfg(target_os = "android")]
pub fn ensure_session_keyring() {
    const GET_KEYRING_ID: libc::c_ulong = 0;
    /// KEY_SPEC_SESSION_KEYRING, made if the process has none yet.
    const SESSION_KEYRING: i32 = -3;
    let _ = unsafe { libc::syscall(libc::SYS_keyctl, GET_KEYRING_ID, SESSION_KEYRING, 1, 0, 0) };
}

/// Ask the storage service to use the key it was given for `usage`, which
/// numbers what the phone encrypts with it.
#[cfg(target_os = "android")]
pub fn set_ice_param(hardware: &skyward_binder::driver::Binder, usage: u32) -> Result<()> {
    use skyward_binder::hidl::{self, Answer, Message};
    const SERVICE: &str = "vendor.qti.hardware.cryptfshw@1.0::ICryptfsHw";
    const SET_ICE_PARAM: u32 = 3;
    let device = hidl::find(hardware, SERVICE, "default")?
        .with_context(|| format!("{SERVICE} is not running; the phone's cryptfs service has to be started first"))?;
    let mut msg = Message::call(SERVICE);
    msg.u32(usage);
    let reply = device.transact(SET_ICE_PARAM, &msg)?;
    let mut read = Answer::new(reply.bytes());
    read.status()?;
    let ret = read.i32().context("read what the storage hardware said")?;
    if ret != 0 {
        bail!("the storage hardware refused usage {usage} with {ret}");
    }
    Ok(())
}

/// Drop whatever key the storage service was given.
#[cfg(target_os = "android")]
pub fn clear_ice_key(hardware: &skyward_binder::driver::Binder) -> Result<()> {
    use skyward_binder::hidl::{self, Answer, Message};
    const SERVICE: &str = "vendor.qti.hardware.cryptfshw@1.0::ICryptfsHw";
    const CLEAR_KEY: u32 = 2;
    let device = hidl::find(hardware, SERVICE, "default")?
        .with_context(|| format!("{SERVICE} is not running"))?;
    let msg = Message::call(SERVICE);
    let reply = device.transact(CLEAR_KEY, &msg)?;
    let mut read = Answer::new(reply.bytes());
    read.status()?;
    let ret = read.i32().context("read what the storage hardware said")?;
    if ret != 0 {
        bail!("the storage hardware would not drop the key: {ret}");
    }
    Ok(())
}
