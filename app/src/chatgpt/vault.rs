use std::fs::{self, File, OpenOptions};
use std::path::Path;
use std::{ptr, slice};

use serde::{Deserialize, Serialize};
use uuid::Uuid;
use windows_sys::Win32::Foundation::{ERROR_NOT_FOUND, GetLastError};
use windows_sys::Win32::Security::Credentials::{
    CRED_MAX_CREDENTIAL_BLOB_SIZE, CRED_PERSIST_LOCAL_MACHINE, CRED_TYPE_GENERIC, CREDENTIALW,
    CredDeleteW, CredFree, CredReadW, CredWriteW,
};
use zeroize::{Zeroize, Zeroizing};

use super::protocol::{AuthError, Credentials, Registration};

const PREFIX: &str = "io.github.lehwon.auler/ChatGPT/v1";
const CHUNK_BYTES: usize = CRED_MAX_CREDENTIAL_BLOB_SIZE as usize;
const MAX_CHUNKS: usize = 24;

type Result<T> = std::result::Result<T, AuthError>;

#[derive(Serialize, Deserialize)]
pub(super) struct Account {
    pub host_id: String,
    pub registration: Option<Registration>,
    #[serde(default)]
    pub saved_registrations: Vec<Registration>,
    pub credentials: Option<Credentials>,
    pub welcomed: Vec<String>,
}

impl Account {
    fn new() -> Self {
        Self {
            host_id: format!("urn:uuid:{}", Uuid::new_v4()),
            registration: None,
            saved_registrations: Vec::new(),
            credentials: None,
            welcomed: Vec::new(),
        }
    }
}

/// Serializes profile updates across Auler windows. The lock file contains no account data.
pub(super) struct Vault {
    _lock: File,
    prefix: String,
    slot: Option<Slot>,
    pub account: Account,
    pub cleanup_pending: bool,
}

#[derive(Clone, Copy, Serialize, Deserialize)]
struct Slot {
    id: u8,
    count: usize,
}

impl Vault {
    pub fn open() -> Result<Self> {
        let folder = std::env::var_os("LOCALAPPDATA").ok_or(AuthError::Credentials)?;
        let folder = Path::new(&folder).join("Auler");
        fs::create_dir_all(&folder).map_err(|_| AuthError::Credentials)?;
        Self::open_at(&folder.join("chatgpt.lock"), PREFIX)
    }

    fn open_at(path: &Path, prefix: &str) -> Result<Self> {
        let lock = OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(path)
            .map_err(|_| AuthError::Credentials)?;
        lock.try_lock().map_err(|error| match error {
            std::fs::TryLockError::WouldBlock => AuthError::Busy,
            std::fs::TryLockError::Error(_) => AuthError::Credentials,
        })?;
        let (slot, account) = match read(prefix)? {
            Some(header) => {
                let slot =
                    serde_json::from_slice::<Slot>(&header).map_err(|_| AuthError::Credentials)?;
                if slot.id > 1 || slot.count == 0 || slot.count > MAX_CHUNKS {
                    return Err(AuthError::Credentials);
                }
                let mut bytes = Zeroizing::new(Vec::new());
                for index in 0..slot.count {
                    let chunk =
                        read(&target(prefix, slot.id, index))?.ok_or(AuthError::Credentials)?;
                    bytes.extend_from_slice(&chunk);
                }
                let account = serde_json::from_slice(&bytes).map_err(|_| AuthError::Credentials)?;
                (Some(slot), account)
            }
            None => (None, Account::new()),
        };
        let mut vault = Self {
            _lock: lock,
            prefix: prefix.to_owned(),
            slot,
            account,
            cleanup_pending: false,
        };
        // Clean an inactive slot left by an interrupted write before using the active record.
        let old_id = slot.map_or(1, |record| 1 - record.id);
        vault.remove_slot(old_id, MAX_CHUNKS)?;
        if slot.is_none() {
            vault.remove_slot(0, MAX_CHUNKS)?;
            vault.save()?;
        }
        Ok(vault)
    }

    pub fn save(&mut self) -> Result<()> {
        let bytes =
            Zeroizing::new(serde_json::to_vec(&self.account).map_err(|_| AuthError::Credentials)?);
        let chunks = bytes.len().div_ceil(CHUNK_BYTES);
        if chunks == 0 || chunks > MAX_CHUNKS {
            return Err(AuthError::Credentials);
        }
        let slot = Slot {
            id: self.slot.map_or(0, |slot| 1 - slot.id),
            count: chunks,
        };
        let result = (|| {
            for (index, bytes) in bytes.chunks(CHUNK_BYTES).enumerate() {
                write(&target(&self.prefix, slot.id, index), bytes)?;
            }
            // Publish the pointer only after every chunk is durable in Credential Manager.
            let header = serde_json::to_vec(&slot).map_err(|_| AuthError::Credentials)?;
            write(&self.prefix, &header)
        })();
        if result.is_err() {
            let _ = self.remove_slot(slot.id, chunks);
            return result;
        }
        if let Some(old) = self.slot.replace(slot) {
            self.cleanup_pending |= self.remove_slot(old.id, old.count).is_err();
        }
        Ok(())
    }

    fn remove_slot(&self, slot: u8, count: usize) -> Result<()> {
        for index in 0..count {
            delete(&target(&self.prefix, slot, index))?;
        }
        Ok(())
    }
}

fn target(prefix: &str, slot: u8, index: usize) -> String {
    format!("{prefix}/{slot}/{index}")
}

fn native(value: &str) -> Vec<u16> {
    value.encode_utf16().chain(Some(0)).collect()
}

fn read(target: &str) -> Result<Option<Zeroizing<Vec<u8>>>> {
    let target = native(target);
    let mut raw = ptr::null_mut();
    // SAFETY: `target` is NUL-terminated and the credential buffer is owned by this call.
    if unsafe { CredReadW(target.as_ptr(), CRED_TYPE_GENERIC, 0, &mut raw) } == 0 {
        return missing();
    }
    if raw.is_null() {
        return Err(AuthError::Credentials);
    }
    // SAFETY: Win32 returned a credential and its owned blob, which we clear before releasing.
    let value = unsafe {
        let credential = &mut *raw;
        let size = credential.CredentialBlobSize as usize;
        let output = if size > 0 && size <= CHUNK_BYTES && !credential.CredentialBlob.is_null() {
            let bytes = slice::from_raw_parts_mut(credential.CredentialBlob, size);
            let result = Some(Zeroizing::new(bytes.to_vec()));
            bytes.zeroize();
            result
        } else {
            None
        };
        CredFree(raw.cast());
        output
    };
    value.map(Some).ok_or(AuthError::Credentials)
}

fn write(target: &str, bytes: &[u8]) -> Result<()> {
    if bytes.is_empty() || bytes.len() > CHUNK_BYTES {
        return Err(AuthError::Credentials);
    }
    let mut target = native(target);
    let mut username = native("Auler");
    let mut bytes = Zeroizing::new(bytes.to_vec());
    let credential = CREDENTIALW {
        Type: CRED_TYPE_GENERIC,
        TargetName: target.as_mut_ptr(),
        CredentialBlobSize: bytes.len() as u32,
        CredentialBlob: bytes.as_mut_ptr(),
        Persist: CRED_PERSIST_LOCAL_MACHINE,
        UserName: username.as_mut_ptr(),
        ..CREDENTIALW::default()
    };
    // SAFETY: All credential pointers reference the buffers above for the duration of the call.
    if unsafe { CredWriteW(&credential, 0) } == 0 {
        Err(AuthError::Credentials)
    } else {
        Ok(())
    }
}

fn delete(target: &str) -> Result<()> {
    let target = native(target);
    // SAFETY: `target` is NUL-terminated and identifies an Auler Credential Manager entry.
    if unsafe { CredDeleteW(target.as_ptr(), CRED_TYPE_GENERIC, 0) } == 0 {
        missing::<()>()?;
    }
    Ok(())
}

fn missing<T>() -> Result<Option<T>> {
    if unsafe { GetLastError() } == ERROR_NOT_FOUND {
        Ok(None)
    } else {
        Err(AuthError::Credentials)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn credential_manager_rotates_large_records_and_uses_a_single_local_writer() {
        let dir = tempfile::tempdir().unwrap();
        let lock = dir.path().join("vault.lock");
        let name = format!("{PREFIX}/Test/{}", Uuid::new_v4());
        let host;
        {
            let mut vault = Vault::open_at(&lock, &name).unwrap();
            host = vault.account.host_id.clone();
            assert!(matches!(Vault::open_at(&lock, &name), Err(AuthError::Busy)));
            vault.account.welcomed.push("sample-only".repeat(900));
            vault.save().unwrap();
            assert!(vault.slot.unwrap().count > 1);
        }
        let mut vault = Vault::open_at(&lock, &name).unwrap();
        assert_eq!(vault.account.host_id, host);
        assert_eq!(vault.account.welcomed[0], "sample-only".repeat(900));
        let large = vault.slot.unwrap();
        vault.account.welcomed.clear();
        vault.save().unwrap();
        for index in 0..large.count {
            assert!(read(&target(&name, large.id, index)).unwrap().is_none());
        }
        vault
            .remove_slot(vault.slot.unwrap().id, vault.slot.unwrap().count)
            .unwrap();
        delete(&name).unwrap();
    }
}
