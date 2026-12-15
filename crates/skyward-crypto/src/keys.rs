//! Either the phone's key service speaks the newer layout, in which case
//! [`crate::keymint`] reaches it, or the older one, in which case
//! [`crate::keymaster`] does. What the data partition is opened with takes
//! whichever is there, so a phone of either generation opens.

use anyhow::{bail, Result};
use crate::token::Token;
use skyward_binder::driver::Binder;

use crate::keymaster::Keymaster;
use crate::keymint::KeyMint;
use crate::keystore::Decryptor;

/// The phone's key service, in either layout.
pub enum Keys<'a> {
    /// `android.hardware.security.keymint`, Android 12 and later.
    New(KeyMint<'a>),
    /// `android.hardware.keymaster@4.0`, Android 10 and 11.
    Old(Keymaster<'a>),
}

impl<'a> Keys<'a> {
    /// Reach the running key service, whichever layout it speaks: the
    /// newer first, and where none of it registers, the older.
    pub fn open(binder: &'a Binder, hardware: &'a Binder) -> Result<Keys<'a>> {
        match KeyMint::open(binder) {
            Ok(new) => Ok(Keys::New(new)),
            Err(_) => Keymaster::open(hardware).map(Keys::Old),
        }
    }

    /// Turn a key that only the storage hardware can use into the form it
    /// takes for this start of the phone. The older service has no such
    /// thing, which matters only where the phone's table wraps keys for
    /// its storage hardware; a phone of that generation does not.
    pub fn ephemeral_storage_key(&self, key: &[u8]) -> Result<Vec<u8>> {
        match self {
            Keys::New(k) => k.ephemeral_storage_key(key),
            Keys::Old(_) => bail!("the older key service cannot make a storage key for this start"),
        }
    }

    /// What the key service says a key may be used for.
    pub fn authorizations(&self, key_blob: &[u8], app_id: &[u8]) -> Result<Vec<(i32, i64)>> {
        match self {
            Keys::New(k) => k.authorizations(key_blob, app_id),
            Keys::Old(k) => k.authorizations(key_blob, app_id),
        }
    }

    /// Whether the secure world will unwrap the key at all.
    pub fn usable(&self, key_blob: &[u8], app_id: &[u8]) -> Result<()> {
        match self {
            Keys::New(k) => k.usable(key_blob, app_id),
            Keys::Old(k) => k.usable(key_blob, app_id),
        }
    }

    /// Undo an AES-GCM encryption the key service did, taking the note the
    /// secure world wrote where the key is bound to a user's answer.
    pub fn gcm_decrypt(&self, key_blob: &[u8], app_id: &[u8], nonce: &[u8], body: &[u8], note: Option<&Token>) -> Result<Vec<u8>> {
        match self {
            Keys::New(k) => k.gcm_decrypt(key_blob, app_id, nonce, body, note),
            Keys::Old(k) => k.gcm_decrypt(key_blob, app_id, nonce, body, note),
        }
    }
}

impl<'a> Decryptor for Keys<'a> {
    fn gcm_decrypt(&self, key_blob: &[u8], app_id: &[u8], nonce: &[u8], body: &[u8]) -> Result<Vec<u8>> {
        self.gcm_decrypt(key_blob, app_id, nonce, body, None)
    }
}
