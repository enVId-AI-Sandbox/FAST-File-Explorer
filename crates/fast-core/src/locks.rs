//! In-app passcodes for folders and drives.
//!
//! A locked path asks for its passcode before this app will list it, open
//! anything in it, show its thumbnails or return its files in a search. This is
//! a privacy screen inside the app, not encryption and not an access control:
//! other programs and the operating system still see the files normally, and
//! anyone who can read the app's folder can remove the lock. Passcodes are
//! never stored; only a salted Argon2 hash is.

use crate::{CoreError, Result};
use argon2::password_hash::{PasswordHash, SaltString};
use argon2::{Argon2, PasswordHasher, PasswordVerifier};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::Path;
use std::time::{Duration, Instant};

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Lock {
    pub id: String,
    pub path: String,
    pub hash: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct LockFile {
    /// Hash of the main password, which may remove any lock.
    pub main: Option<String>,
    pub locks: Vec<Lock>,
    /// Hash of the password asked for before anything is deleted for good (when that option is on).
    pub delete_guard: Option<String>,
}

/// The locks, plus which of them are open for now.
#[derive(Default)]
pub struct Locks {
    pub file: LockFile,
    open: HashMap<String, Instant>,
}

pub fn hash(secret: &str) -> Result<String> {
    let mut salt = [0u8; 16];
    getrandom::fill(&mut salt).map_err(|e| CoreError::Invalid(format!("no random numbers available: {e}")))?;
    let salt = SaltString::encode_b64(&salt).map_err(|e| CoreError::Invalid(e.to_string()))?;
    Argon2::default()
        .hash_password(secret.as_bytes(), &salt)
        .map(|h| h.to_string())
        .map_err(|e| CoreError::Invalid(format!("could not protect the passcode: {e}")))
}

pub fn verify(secret: &str, phc: &str) -> bool {
    PasswordHash::new(phc).map(|h| Argon2::default().verify_password(secret.as_bytes(), &h).is_ok()).unwrap_or(false)
}

fn normal(path: &str) -> String {
    let raw = path.trim();
    // Unwrap archive://.../!inner so locking an archive also locks browsing inside it.
    let raw = if let Some(rest) = raw.strip_prefix("archive://") {
        rest.split_once("!/").map(|(a, _)| a).unwrap_or(rest)
    } else {
        raw
    };
    let mut t = raw.replace('\\', "/");
    // Strip Windows extended-length prefixes (\\?\UNC\server\share and \\?\C:\...).
    if let Some(rest) = t.strip_prefix("//?/UNC/").or_else(|| t.strip_prefix("//?/unc/")) {
        t = format!("//{rest}");
    } else if let Some(rest) = t.strip_prefix("//?/") {
        t = rest.to_string();
    }
    let is_unc = t.starts_with("//");
    let mut parts: Vec<&str> = Vec::new();
    for seg in t.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                if parts.len() > 1 || (parts.len() == 1 && !(parts[0].len() == 2 && parts[0].as_bytes()[1] == b':')) {
                    parts.pop();
                }
            }
            s => parts.push(s),
        }
    }
    let out = if is_unc {
        format!("//{}", parts.join("/"))
    } else if t.starts_with('/') {
        format!("/{}", parts.join("/"))
    } else if parts.is_empty() {
        "/".to_string()
    } else {
        parts.join("/")
    };
    let out = if out.is_empty() { "/".to_string() } else { out };
    // Windows, UNC, and macOS (case-insensitive APFS default) paths are folded to lowercase.
    if (out.len() > 1 && out.as_bytes()[1] == b':') || out.starts_with("//") || cfg!(target_os = "macos") {
        out.to_lowercase()
    } else {
        out
    }
}

/// Is `path` the locked path itself or inside it?
fn covers(lock: &str, path: &str) -> bool {
    let (l, p) = (normal(lock), normal(path));
    p == l || (p.starts_with(&l) && (l == "/" || p.as_bytes().get(l.len()) == Some(&b'/')))
}

impl Locks {
    pub fn load(file: &Path) -> Locks {
        let parsed = std::fs::read(file).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        Locks { file: parsed, open: HashMap::new() }
    }

    pub fn save_bytes(&self) -> Result<Vec<u8>> {
        serde_json::to_vec(&self.file).map_err(|e| CoreError::Invalid(e.to_string()))
    }

    pub fn write_save_bytes(file: &Path, bytes: &[u8]) -> Result<()> {
        if let Some(dir) = file.parent() {
            std::fs::create_dir_all(dir).map_err(|e| CoreError::io(dir, e))?;
        }
        let tmp = file.with_extension("tmp");
        std::fs::write(&tmp, bytes).map_err(|e| CoreError::io(&tmp, e))?;
        std::fs::rename(&tmp, file).map_err(|e| CoreError::io(file, e))
    }

    pub fn save(&self, file: &Path) -> Result<()> {
        crate::settings::write_json(file, &self.file)
    }

    pub fn is_empty(&self) -> bool {
        self.file.locks.is_empty()
    }

    /// The lock that covers `path` and is not currently open. `relock` is how
    /// long an unlock lasts (`None`: until the app closes).
    pub fn blocking(&self, path: &str, relock: Option<Duration>) -> Option<&Lock> {
        // The deepest (most specific) lock decides.
        self.file
            .locks
            .iter()
            .filter(|l| covers(&l.path, path))
            .max_by_key(|l| normal(&l.path).len())
            .filter(|l| match self.open.get(&l.id) {
                Some(at) => relock.is_some_and(|r| at.elapsed() > r),
                None => true,
            })
    }

    pub fn lock_for(&self, path: &str) -> Option<&Lock> {
        self.file.locks.iter().filter(|l| covers(&l.path, path)).max_by_key(|l| normal(&l.path).len())
    }

    pub fn add(&mut self, path: &str, passcode: &str) -> Result<String> {
        if passcode.chars().count() < 4 {
            return Err(CoreError::Invalid("Use at least 4 characters.".into()));
        }
        if self.file.locks.iter().any(|l| normal(&l.path) == normal(path)) {
            return Err(CoreError::Invalid("That item is already locked.".into()));
        }
        let mut id = [0u8; 8];
        getrandom::fill(&mut id).map_err(|e| CoreError::Invalid(e.to_string()))?;
        let id: String = id.iter().map(|b| format!("{b:02x}")).collect();
        self.file.locks.push(Lock { id: id.clone(), path: path.to_string(), hash: hash(passcode)? });
        self.open.insert(id.clone(), Instant::now());
        Ok(id)
    }

    /// Try a passcode for the lock covering `path`; opens it on success.
    pub fn unlock(&mut self, path: &str, passcode: &str) -> bool {
        let Some(lock) = self.lock_for(path).cloned() else { return true };
        if verify(passcode, &lock.hash) {
            self.open.insert(lock.id, Instant::now());
            true
        } else {
            false
        }
    }

    /// Close every lock again.
    pub fn relock_all(&mut self) {
        self.open.clear();
    }

    /// Remove a lock. With a main password set, that is what authorises it;
    /// without one, the lock's own passcode is.
    pub fn remove(&mut self, id: &str, secret: &str) -> Result<()> {
        let lock = self.file.locks.iter().find(|l| l.id == id).ok_or_else(|| CoreError::Invalid("No such lock.".into()))?;
        let ok = match &self.file.main {
            Some(main) => verify(secret, main),
            None => verify(secret, &lock.hash),
        };
        if !ok {
            return Err(CoreError::Invalid("That is not the right password.".into()));
        }
        self.file.locks.retain(|l| l.id != id);
        self.open.remove(id);
        Ok(())
    }

    /// Set or change the main password. When one exists, `old` must match it.
    pub fn set_main(&mut self, old: &str, new: &str) -> Result<()> {
        if let Some(main) = &self.file.main {
            if !verify(old, main) {
                return Err(CoreError::Invalid("The current main password is not right.".into()));
            }
        }
        if new.chars().count() < 6 {
            return Err(CoreError::Invalid("The main password needs at least 6 characters.".into()));
        }
        self.file.main = Some(hash(new)?);
        Ok(())
    }

    /// Set, change or (with an empty `new`) remove the password for deleting for good. When one exists, `old` must match it.
    pub fn set_delete_guard(&mut self, old: &str, new: &str) -> Result<()> {
        if let Some(current) = &self.file.delete_guard {
            if !verify(old, current) {
                return Err(CoreError::Invalid("The current password is not right.".into()));
            }
        }
        if new.is_empty() {
            self.file.delete_guard = None;
            return Ok(());
        }
        if new.chars().count() < 4 {
            return Err(CoreError::Invalid("The password needs at least 4 characters.".into()));
        }
        self.file.delete_guard = Some(hash(new)?);
        Ok(())
    }

    /// Is `secret` the password for deleting for good? (False when none is set.)
    pub fn check_delete_guard(&self, secret: &str) -> bool {
        self.file.delete_guard.as_deref().is_some_and(|h| verify(secret, h))
    }

    pub fn is_open(&self, id: &str, relock: Option<Duration>) -> bool {
        self.open.get(id).is_some_and(|at| relock.is_none_or(|r| at.elapsed() <= r))
    }
}

#[cfg(test)]
#[path = "../../../tests/rust/fast-core/unit/locks.rs"]
mod tests;
