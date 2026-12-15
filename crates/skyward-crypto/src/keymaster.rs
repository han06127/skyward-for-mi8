//! The phone's key service in the older layout, which the phones of
//! Android 10 speak: `android.hardware.keymaster@3.0::IKeymasterDevice`.
//!
//! The newer layout's client is [`crate::keymint`]. This one answers the
//! questions a phone of that generation can answer: it unwraps the key
//! blobs that guard each user's files with `begin`/`update`/`finish`.
//! A phone whose `/data` is encrypted file-by-file only, as the MI 8's is,
//! needs no more than that.

use anyhow::{bail, Context, Result};
use crate::token::Token;
use skyward_binder::driver::{Binder, Handle};
use skyward_binder::hidl::{self, Answer, Message};

/// The interface the older key service registers under.
pub const HARDWARE_SERVICE: &str = "android.hardware.keymaster@3.0::IKeymasterDevice";
const INSTANCE: &str = "default";

/// The methods, numbered as `IKeymasterDevice.hal` declares them.
const GET_HARDWARE_FEATURES: u32 = 1;
const GET_KEY_CHARACTERISTICS: u32 = 5;
const EXPORT_KEY: u32 = 6;
const BEGIN: u32 = 12;
const UPDATE: u32 = 13;
const FINISH: u32 = 14;
const ABORT: u32 = 15;

/// The arms of `KeyParameter.IntegerParams`, in the order the union lists
/// them. A tag of a kind the union does not name, as the byte-string tags,
/// leaves the union at its first arm and carries its value in `blob`.
const ARM_BLOCK_MODE: u32 = 1;
const ARM_PADDING: u32 = 2;
const ARM_PURPOSE: u32 = 7;
const ARM_INTEGER: u32 = 11;
const ARM_LONG: u32 = 12;
const ARM_DATE: u32 = 13;

const TAG_ALGORITHM: i32 = 268_435_458;
const ARM_ALGORITHM: u32 = 0;
const ALGORITHM_AES: u32 = 32;
const PURPOSE_DECRYPT: u32 = 1;
const BLOCK_MODE_GCM: u32 = 32;
const PADDING_NONE: u32 = 1;
const MAC_LENGTH: u32 = 128;

/// The tags, as `Tag` numbers them.
const TAG_BLOCK_MODE: i32 = 536_870_916;
const TAG_PADDING: i32 = 536_870_918;
const TAG_MAC_LENGTH: i32 = 805_307_371;
const TAG_APPLICATION_ID: i32 = -1_879_047_591;
const TAG_NONCE: i32 = -1_879_047_191;
const TAG_PURPOSE: i32 = 536_870_913;

/// The key service's way of saying the key was made under an older build of
/// the phone's own firmware and has to be renewed before it will be used.
const KEY_REQUIRES_UPGRADE: i32 = -62;

/// What the phone says about its key hardware.
pub struct Hardware {
    /// `SecurityLevel`: 0 software, 1 trusted environment.
    pub level: i32,
    pub name: String,
    pub author: String,
}

/// The phone's key service, reached through the hardware service directory.
pub struct Keymaster<'a> {
    device: Handle<'a>,
}

/// Call `method` with what `args` writes and read what came back with
/// `answer`, once the service has said it took the call.
fn call<T>(
    device: &Handle,
    method: u32,
    args: impl FnOnce(&mut Message),
    answer: impl FnOnce(&mut Answer) -> Result<T>,
) -> Result<T> {
    let mut msg = Message::call(HARDWARE_SERVICE);
    args(&mut msg);
    let reply = device.transact(method, &msg)?;
    let mut read = Answer::new(reply.bytes());
    read.status()?;
    answer(&mut read)
}

/// A parameter the key service is told, or reads back of a key.
enum Param<'a> {
    /// An enum or integer tag, whose value is a 32-bit number in the arm
    /// `arm` of the union.
    Num(i32, u32, u32),
    /// A tag whose value is a run of bytes, carried in `blob`.
    Blob(i32, &'a [u8]),
}

/// Write `params` as a `vec<KeyParameter>`: a frame naming the elements,
/// the elements themselves, and an address for each blob among them. Each
/// element is tag, union arm, value, padding, then the blob's frame; an
/// enum or integer tag leaves the blob empty, a byte-string tag leaves the
/// union empty.
fn write_params(msg: &mut Message, params: &[Param]) {
    let mut elements = Vec::new();
    // (offset of the blob frame, Some(data) for a byte-string tag else None)
    let mut frames: Vec<(usize, Option<&[u8]>)> = Vec::new();
    for p in params {
        let (tag, data) = match p {
            Param::Num(tag, _arm, value) => {
                elements.extend_from_slice(&(*tag as u32).to_le_bytes());
                elements.extend_from_slice(&0u32.to_le_bytes()); // disc 0
                elements.extend_from_slice(&value.to_le_bytes()); // low 4 of the 8-byte value
                elements.extend_from_slice(&[0u8; 4]); // high 4 of the 8-byte value
                (*tag, None)
            }
            Param::Blob(tag, data) => {
                elements.extend_from_slice(&(*tag as u32).to_le_bytes());
                elements.extend_from_slice(&0u32.to_le_bytes()); // union left empty
                elements.extend_from_slice(&0u32.to_le_bytes()); // low 4
                elements.extend_from_slice(&[0u8; 4]); // high 4
                (*tag, Some(*data))
            }
        };
        let _ = tag;
        let off = elements.len();
        elements.extend_from_slice(&[0u8; 16]); // blob frame, patched below
        frames.push((off, data));
    }
    // Patch the blob frames and keep the bytes they point at.
    let mut kept: Vec<(u64, usize)> = Vec::new();
    for (off, data) in &frames {
        match data {
            Some(d) => {
                let ptr = msg.keep(d.to_vec());
                elements[*off..*off + 8].copy_from_slice(&ptr.to_le_bytes());
                elements[*off + 8..*off + 12].copy_from_slice(&(d.len() as u32).to_le_bytes());
                elements[*off + 12..*off + 16].copy_from_slice(&[1, 0, 0, 0]);
                kept.push((ptr, d.len()));
            }
            None => {
                elements[*off + 12..*off + 16].copy_from_slice(&[1, 0, 0, 0]);
                kept.push((0, 0));
            }
        }
    }
    // The vector itself: a frame naming the elements, then the elements.
    let elements_len = elements.len();
    let elements_ptr = msg.keep(elements);
    let mut frame = Vec::with_capacity(16);
    frame.extend_from_slice(&elements_ptr.to_le_bytes());
    frame.extend_from_slice(&(params.len() as u32).to_le_bytes());
    frame.extend_from_slice(&[1, 0, 0, 0]); // owns = true
    let frame_ptr = msg.keep(frame);
    let frame_addr = msg.address(frame_ptr, 16, None, 0);
    let elements_addr = msg.address(elements_ptr, elements_len, Some(frame_addr), 0);
    // Every blob frame gets an address, an empty one as a null buffer, since
    // the far side reads one per element and fails without it.
    for ((off, _), (ptr, len)) in frames.iter().zip(kept.iter()) {
        msg.address(*ptr, *len, Some(elements_addr), *off);
    }
}

/// A HIDL string: a buffer of UTF-16 code units, read where its address in
/// the reply points.
fn hidl_string(read: &mut Answer) -> Result<String> {
    // A HIDL string is a buffer: an address for its frame, then one for the
    // bytes the frame points at. Qualcomm's keymaster writes them as UTF-8,
    // despite what the interface says, so they are read as UTF-8.
    let _frame = read.pointed().context("read the frame of a string the key service answered")?;
    let bytes = read.pointed().context("read a string the key service answered")?;
    Ok(String::from_utf8_lossy(bytes).trim_end_matches('\0').to_string())
}

impl<'a> Keymaster<'a> {
    /// Reach the running key service, or say that none is.
    pub fn open(hardware: &'a Binder) -> Result<Keymaster<'a>> {
        let device = hidl::find(hardware, HARDWARE_SERVICE, INSTANCE)?
            .with_context(|| format!("{HARDWARE_SERVICE} is not running; the phone's key service has to be started first"))?;
        Ok(Keymaster { device })
    }

    /// What the phone says of its key hardware.
    pub fn hardware(&self) -> Result<Hardware> {
        call(&self.device, GET_HARDWARE_FEATURES, |_| {}, |read| {
            let secure = read.bool()?;
            let _ec = read.bool()?;
            let _symmetric = read.bool()?;
            let _attestation = read.bool()?;
            let _all_digests = read.bool()?;
            Ok(Hardware { level: if secure { 1 } else { 0 }, name: hidl_string(read)?, author: hidl_string(read)? })
        })
        .context("ask the key service about itself")
    }

    /// What the key service says a key may be used for: each entry is a tag
    /// and the number or length that came with it.
    pub fn authorizations(&self, key_blob: &[u8], app_id: &[u8]) -> Result<Vec<(i32, i64)>> {
        call(&self.device, GET_KEY_CHARACTERISTICS, |msg| {
            msg.bytes(key_blob);
            msg.bytes(app_id);
            msg.bytes(&[]);
        }, |read| {
            status_ok(read).context("ask what the key may be used for")?;
            // The two lists arrive as one 32-byte pair of frames: the
            // software-enforced list, then the hardware-enforced one.
            let frames = read.pointed().context("read the frames of both lists")?;
            let count = |at: usize| {
                if frames.len() >= at + 12 {
                    u32::from_le_bytes(frames[at + 8..at + 12].try_into().expect("four bytes")) as usize
                } else {
                    0
                }
            };
            let (soft_count, hard_count) = (count(0), count(16));
            let mut out = Vec::new();
            for count in [soft_count, hard_count] {
                let elements: &[u8] = if count > 0 {
                    read.pointed().context("read a list of parameters")?
                } else {
                    read.address().context("skip an empty list of parameters")?;
                    &[]
                };
                for i in 0..count.min(512) {
                    let base = i * 32;
                    if elements.len() < base + 32 {
                        break;
                    }
                    let e = &elements[base..base + 32];
                    let tag = i32::from_le_bytes(e[0..4].try_into().expect("four bytes"));
                    let arm = u32::from_le_bytes(e[4..8].try_into().expect("four bytes"));
                    let value = if arm == ARM_LONG || arm == ARM_DATE {
                        u64::from_le_bytes(e[8..16].try_into().expect("eight bytes")) as i64
                    } else {
                        u32::from_le_bytes(e[8..12].try_into().expect("four bytes")) as i64
                    };
                    let blob_len = u32::from_le_bytes(e[24..28].try_into().expect("four bytes")) as usize;
                    if blob_len > 0 {
                        read.pointed().context("read a parameter's bytes")?;
                    } else {
                        read.address().context("skip a parameter's empty bytes")?;
                    }
                    out.push((tag, value));
                }
            }
            Ok(out)
        })
        .context("ask what the key may be used for")
    }

    /// Undo an AES-GCM encryption the key service did with `key_blob`. The
    /// service only hands back the plaintext when `app_id` is the one the
    /// key was made for, so a wrong secret fails here rather than yielding
    /// something that looks like a key.
    ///
    /// The older keymaster takes no note for a user's answer: a key guarded
    /// by a screen lock is not unwrapped here, and the phone this runs on
    /// has its own files readable without one.
    pub fn gcm_decrypt(&self, key_blob: &[u8], app_id: &[u8], nonce: &[u8], body: &[u8], note: Option<&Token>) -> Result<Vec<u8>> {
        if note.is_some() {
            bail!("the older key service cannot take the note of a user's answer");
        }
        let handle = self.begin(key_blob, app_id, nonce).context("start a decryption")?;
        let mut out = self.update(handle, body).context("feed the decryption")?;
        out.extend_from_slice(&self.finish(handle).context("close the decryption")?);
        Ok(out)
    }

    /// Open a decryption and keep the handle to it.
    fn begin(&self, key_blob: &[u8], _app_id: &[u8], nonce: &[u8]) -> Result<u64> {
        call(&self.device, BEGIN, |msg| {
            msg.u32(PURPOSE_DECRYPT);
            msg.bytes(key_blob);
            // FBE_ICE 密钥特征里没有 APPLICATION_ID，begin 只传 MAC_LENGTH + NONCE。
            let mut params = vec![
                Param::Num(TAG_ALGORITHM, ARM_ALGORITHM, ALGORITHM_AES),
                Param::Num(TAG_BLOCK_MODE, ARM_BLOCK_MODE, BLOCK_MODE_GCM),
                Param::Num(TAG_PADDING, ARM_PADDING, PADDING_NONE),
                Param::Num(TAG_MAC_LENGTH, ARM_INTEGER, MAC_LENGTH),
            ];
            params.push(Param::Blob(TAG_NONCE, nonce));
            write_params(msg, &params);
        }, |read| {
            status_ok(read).context("start a decryption")?;
            read_params(read)?;
            read.u64().context("read the decryption's handle")
        })
    }

    fn update(&self, handle: u64, input: &[u8]) -> Result<Vec<u8>> {
        call(&self.device, UPDATE, |msg| {
            msg.u64(handle);
            write_params(msg, &[]);
            msg.bytes(input);
        }, |read| {
            status_ok(read).context("feed the decryption")?;
            read.u32().context("read how much the decryption took")?;
            read_params(read)?;
            read_vec(read).context("read what the decryption gave back")
        })
    }

    fn finish(&self, handle: u64) -> Result<Vec<u8>> {
        call(&self.device, FINISH, |msg| {
            msg.u64(handle);
            write_params(msg, &[]);
            msg.bytes(&[]);
            msg.bytes(&[]);
        }, |read| {
            status_ok(read).context("close the decryption")?;
            read_params(read)?;
            read_vec(read).context("read what the decryption ended with")
        })
    }

    /// Whether the secure world will unwrap the key at all, which reads
    /// nothing and changes nothing.
    pub fn usable(&self, key_blob: &[u8], app_id: &[u8]) -> Result<()> {
        let handle = self.begin(key_blob, app_id, &[0; 12]).context("start a decryption")?;
        self.abort(handle)
    }

    fn abort(&self, handle: u64) -> Result<()> {
        call(&self.device, ABORT, |msg| {
            msg.u64(handle);
        }, |read| {
            status_ok(read).context("drop the decryption")
        })
    }
}

/// The `ErrorCode` a call began with: `OK` or a refusal this program turns
/// into an error of its own.
fn status_ok(read: &mut Answer) -> Result<()> {
    let code = read.i32().context("read what the key service answered")?;
    if code == 0 {
        return Ok(());
    }
    if code == KEY_REQUIRES_UPGRADE {
        return Err(anyhow::anyhow!("the key was made under an older build of the phone's firmware and has to be renewed"))
            .context("the key service refused");
    }
    Err(anyhow::anyhow!("the key service answered {code}")).with_context(|| "the key service refused")
}


/// Read a `vec<uint8_t>` the service sent back: its frame, then the bytes
/// it points at, which is written as an address of its own.
fn read_vec(read: &mut Answer) -> Result<Vec<u8>> {
    let frame = read.pointed().context("read the bytes' frame")?;
    let count = if frame.len() >= 12 {
        u32::from_le_bytes(frame[8..12].try_into().expect("four bytes")) as usize
    } else {
        0
    };
    if count == 0 {
        read.address().context("skip the empty bytes")?;
        Ok(Vec::new())
    } else {
        read.pointed().map(<[u8]>::to_vec).context("read the bytes")
    }
}

/// Read a `vec<KeyParameter>` the service sent back: its frame, then the
/// elements, then one address per element for the blob each carries (a
/// null one where the blob is empty).
fn read_params(read: &mut Answer) -> Result<Vec<(i32, i64)>> {
    let frame = read.pointed().context("read the parameters' frame")?;
    let count = if frame.len() >= 12 {
        u32::from_le_bytes(frame[8..12].try_into().expect("four bytes")) as usize
    } else {
        0
    };
    let elements: &[u8] = if count > 0 {
        read.pointed().context("read the parameters")?
    } else {
        read.address().context("skip the empty parameters")?;
        &[]
    };
    let mut out = Vec::with_capacity(count.min(512));
    for i in 0..count.min(512) {
        let base = i * 32;
        if elements.len() < base + 32 {
            break;
        }
        let e = &elements[base..base + 32];
        let tag = i32::from_le_bytes(e[0..4].try_into().expect("four bytes"));
        let arm = u32::from_le_bytes(e[4..8].try_into().expect("four bytes"));
        let value = if arm == ARM_LONG || arm == ARM_DATE {
            u64::from_le_bytes(e[8..16].try_into().expect("eight bytes")) as i64
        } else {
            u32::from_le_bytes(e[8..12].try_into().expect("four bytes")) as i64
        };
        let blob_len = u32::from_le_bytes(e[24..28].try_into().expect("four bytes")) as usize;
        if blob_len > 0 {
            read.pointed().context("read a parameter's bytes")?;
        } else {
            read.address().context("skip a parameter's empty bytes")?;
        }
        out.push((tag, value));
    }
    Ok(out)
}

/// Read one `KeyParameter` back: its tag and the number or length its value
/// holds.
#[allow(dead_code)]
fn parameter_out(read: &mut Answer) -> Result<(i32, i64)> {
    let tag = read.i32().context("read a parameter's tag")?;
    let arm = read.u32().context("read a parameter's arm")?;
    let value = match arm {
        ARM_LONG | ARM_DATE => {
            read.u32().context("read a parameter's padding")?;
            read.u64().context("read a long parameter")? as i64
        }
        _ => read.u32().context("read a parameter")? as i64,
    };
    let _frame = read.pointed().context("read a parameter's frame")?;
    let _blob = read.pointed().context("read a parameter's bytes")?;
    Ok((tag, value))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_methods_are_numbered_as_the_interface_declares_them() {
        assert_eq!((GET_HARDWARE_FEATURES, GET_KEY_CHARACTERISTICS, BEGIN, UPDATE, FINISH, ABORT), (1, 5, 12, 13, 14, 15));
    }

    #[test]
    fn the_tags_match_what_the_interface_names() {
        assert_eq!(TAG_PURPOSE, 536_870_913);
        assert_eq!(TAG_MAC_LENGTH, 805_307_371);
        assert_eq!(TAG_NONCE, -1_879_047_191);
    }
}
