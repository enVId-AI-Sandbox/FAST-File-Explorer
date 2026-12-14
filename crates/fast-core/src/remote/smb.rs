//! Pure-Rust SMB2/SMB3 file sharing client (works on desktop, Android, and iOS).

use super::{fail, Control, Entry, Server, Session};
use crate::error::{CoreError, Result};
use futures::StreamExt;
use smb::{
    Client, ClientConfig, ConnectionConfig, CreateOptions, DirAccessMask, Directory,
    FileAccessMask, FileAttributes, FileCreateArgs, FileDispositionInformation,
    FileFullDirectoryInformation, FileRenameInformation, Resource, UncPath,
};
use std::collections::HashSet;
use std::fs::File;
use std::io::{Read, Write};
use std::net::ToSocketAddrs;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;
use tokio::runtime::Runtime;

const TIMEOUT: Duration = Duration::from_secs(15);
const CHUNK_SIZE: usize = 512 * 1024;

struct Smb {
    rt: Runtime,
    client: Client,
    host: String,
    port: u16,
    user: String,
    password: String,
    shares: HashSet<String>,
    ipc_ready: bool,
}

/// Split `/ShareName/sub/path` into `("ShareName", "sub\\path")`, or `("", "")` for `/`.
pub(crate) fn split_smb_path(path: &str) -> (String, String) {
    let clean = super::normalize(path);
    let trimmed = clean.trim_start_matches('/');
    if trimmed.is_empty() {
        return (String::new(), String::new());
    }
    match trimmed.split_once('/') {
        Some((share, rest)) => (share.to_string(), rest.replace('/', "\\")),
        None => (trimmed.to_string(), String::new()),
    }
}

pub(super) fn connect(server: &Server) -> Result<Box<dyn Session>> {
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .enable_all()
        .build()
        .map_err(fail)?;
    let client = Client::new(ClientConfig {
        connection: ConnectionConfig {
            timeout: Some(TIMEOUT),
            allow_unsigned_guest_access: true,
            ..Default::default()
        },
        ..Default::default()
    });
    let user = if server.user.is_empty() {
        "guest".to_string()
    } else {
        server.user.clone()
    };
    let mut sess = Smb {
        rt,
        client,
        host: server.host.clone(),
        port: server.port,
        user,
        password: server.password.clone(),
        shares: HashSet::new(),
        ipc_ready: false,
    };
    // Verify reachability and credentials at connect time (list_shares tests IPC$).
    let addr = (sess.host.as_str(), sess.port)
        .to_socket_addrs()
        .map_err(|e| fail(format!("Could not find {}: {e}", sess.host)))?
        .next()
        .ok_or_else(|| fail(format!("Could not find {}.", sess.host)))?;
    let host = sess.host.clone();
    sess.rt
        .block_on(sess.client.connect_to_address(&host, addr))
        .map_err(|e| fail(format!("Could not connect to SMB server {}: {e}", sess.host)))?;
    sess.ensure_ipc()?;
    Ok(Box::new(sess))
}

impl Smb {
    fn ensure_ipc(&mut self) -> Result<()> {
        if self.ipc_ready {
            return Ok(());
        }
        let host = self.host.clone();
        let user = self.user.clone();
        let password = self.password.clone();
        self.rt
            .block_on(self.client.ipc_connect(&host, &user, password))
            .map_err(|e| fail(format!("SMB login failed for {}: {e}", self.host)))?;
        self.ipc_ready = true;
        Ok(())
    }

    fn ensure_share(&mut self, share: &str) -> Result<UncPath> {
        let unc = UncPath::new(&self.host)
            .and_then(|u| u.with_share(share))
            .map_err(|e| fail(format!("Invalid SMB share \"{share}\": {e}")))?;
        let key = share.to_ascii_lowercase();
        if !self.shares.contains(&key) {
            let user = self.user.clone();
            let password = self.password.clone();
            self.rt
                .block_on(self.client.share_connect(&unc, &user, password))
                .map_err(|e| fail(format!("Could not open SMB share \"{share}\": {e}")))?;
            self.shares.insert(key);
        }
        Ok(unc)
    }

    fn unc_for(&mut self, path: &str) -> Result<UncPath> {
        let (share, rel) = split_smb_path(path);
        if share.is_empty() {
            return Err(fail("Choose an SMB share folder first."));
        }
        let unc = self.ensure_share(&share)?;
        Ok(if rel.is_empty() { unc } else { unc.with_path(&rel) })
    }
}

impl Session for Smb {
    fn home(&mut self) -> Result<String> {
        Ok("/".into())
    }

    fn list(&mut self, path: &str) -> Result<Vec<Entry>> {
        let (share, rel) = split_smb_path(path);
        if share.is_empty() {
            self.ensure_ipc()?;
            let host = self.host.clone();
            let shares = self
                .rt
                .block_on(self.client.list_shares(&host))
                .map_err(|e| fail(format!("Could not list SMB shares on {host}: {e}")))?;
            return Ok(shares
                .into_iter()
                .filter_map(|s| {
                    let name = s.netname.as_ref()?.to_string();
                    if name.is_empty() || name.ends_with('$') {
                        return None;
                    }
                    Some(Entry {
                        name,
                        is_dir: true,
                        size: 0,
                        modified: None,
                    })
                })
                .collect());
        }

        let unc = self.ensure_share(&share)?;
        let target = if rel.is_empty() { unc } else { unc.with_path(&rel) };
        let args = FileCreateArgs::make_open_existing(
            DirAccessMask::new()
                .with_list_directory(true)
                .with_synchronize(true)
                .into(),
        );
        self.rt.block_on(async {
            let res = self
                .client
                .create_file(&target, &args)
                .await
                .map_err(|e| fail(format!("Could not open {}: {e}", path)))?;
            let dir = match res {
                Resource::Directory(d) => Arc::new(d),
                _ => return Err(fail(format!("{path} is not a folder."))),
            };
            let mut stream = Directory::query::<FileFullDirectoryInformation>(&dir, "*")
                .await
                .map_err(|e| fail(format!("Could not read {}: {e}", path)))?;
            let mut entries = Vec::new();
            while let Some(item) = stream.next().await {
                let info = item.map_err(|e| fail(format!("Could not read {}: {e}", path)))?;
                let name = info.file_name.to_string();
                if name == "." || name == ".." || name.is_empty() {
                    continue;
                }
                let is_dir = info.file_attributes.directory();
                let modified = Some(info.last_write_time.date_time().assume_utc().unix_timestamp());
                entries.push(Entry {
                    name,
                    is_dir,
                    size: if is_dir { 0 } else { info.end_of_file },
                    modified,
                });
            }
            drop(stream);
            let _ = dir.close().await;
            Ok(entries)
        })
    }

    fn download(&mut self, remote: &str, local: &Path, ctl: &Control) -> Result<u64> {
        let unc = self.unc_for(remote)?;
        let args = FileCreateArgs::make_open_existing(FileAccessMask::new().with_generic_read(true));
        self.rt.block_on(async {
            let file = match self
                .client
                .create_file(&unc, &args)
                .await
                .map_err(|e| fail(format!("Could not open {remote}: {e}")))?
            {
                Resource::File(f) => f,
                _ => return Err(fail(format!("{remote} is not a file."))),
            };
            let mut out = File::create(local).map_err(|e| CoreError::io(local, e))?;
            let mut buf = vec![0u8; CHUNK_SIZE];
            let mut offset = 0u64;
            loop {
                if let Err(e) = ctl.check() {
                    drop(out);
                    let _ = std::fs::remove_file(local);
                    let _ = file.close().await;
                    return Err(e);
                }
                let n = file
                    .read_block(&mut buf, offset, None, false)
                    .await
                    .map_err(|e| {
                        let _ = std::fs::remove_file(local);
                        fail(format!("Read error on {remote}: {e}"))
                    })?;
                if n == 0 {
                    break;
                }
                out.write_all(&buf[..n]).map_err(|e| CoreError::io(local, e))?;
                offset += n as u64;
                (ctl.on_bytes)(n as u64);
            }
            out.flush().map_err(|e| CoreError::io(local, e))?;
            let _ = file.close().await;
            Ok(offset)
        })
    }

    fn upload(&mut self, local: &Path, remote: &str, ctl: &Control) -> Result<u64> {
        let unc = self.unc_for(remote)?;
        let mut src = File::open(local).map_err(|e| CoreError::io(local, e))?;
        let args = FileCreateArgs::make_overwrite(Default::default(), Default::default());
        self.rt.block_on(async {
            let file = match self
                .client
                .create_file(&unc, &args)
                .await
                .map_err(|e| fail(format!("Could not create {remote}: {e}")))?
            {
                Resource::File(f) => f,
                _ => return Err(fail(format!("{remote} is not a file."))),
            };
            let mut buf = vec![0u8; CHUNK_SIZE];
            let mut offset = 0u64;
            loop {
                ctl.check()?;
                let n = src.read(&mut buf).map_err(|e| CoreError::io(local, e))?;
                if n == 0 {
                    break;
                }
                let mut written = 0usize;
                while written < n {
                    let w = file
                        .write_block(&buf[written..n], offset + written as u64, None)
                        .await
                        .map_err(|e| fail(format!("Write error on {remote}: {e}")))?;
                    if w == 0 {
                        return Err(fail(format!("SMB server stopped accepting bytes for {remote}.")));
                    }
                    written += w;
                }
                offset += n as u64;
                (ctl.on_bytes)(n as u64);
            }
            file.flush().await.map_err(|e| fail(format!("Flush failed for {remote}: {e}")))?;
            let _ = file.close().await;
            Ok(offset)
        })
    }

    fn read_head(&mut self, remote: &str, limit: usize) -> Result<Vec<u8>> {
        let unc = self.unc_for(remote)?;
        let args = FileCreateArgs::make_open_existing(FileAccessMask::new().with_generic_read(true));
        self.rt.block_on(async {
            let file = match self
                .client
                .create_file(&unc, &args)
                .await
                .map_err(|e| fail(format!("Could not open {remote}: {e}")))?
            {
                Resource::File(f) => f,
                _ => return Err(fail(format!("{remote} is not a file."))),
            };
            let mut buf = vec![0u8; limit.min(CHUNK_SIZE)];
            let n = file
                .read_block(&mut buf, 0, None, false)
                .await
                .map_err(|e| fail(format!("Read error on {remote}: {e}")))?;
            buf.truncate(n);
            let _ = file.close().await;
            Ok(buf)
        })
    }

    fn streams(&self) -> bool {
        true
    }

    fn read_stream(&mut self, remote: &str, sink: &mut dyn FnMut(&[u8]) -> Result<()>, ctl: &Control) -> Result<u64> {
        let unc = self.unc_for(remote)?;
        let args = FileCreateArgs::make_open_existing(FileAccessMask::new().with_generic_read(true));
        self.rt.block_on(async {
            let file = match self
                .client
                .create_file(&unc, &args)
                .await
                .map_err(|e| fail(format!("Could not open {remote}: {e}")))?
            {
                Resource::File(f) => f,
                _ => return Err(fail(format!("{remote} is not a file."))),
            };
            let mut buf = vec![0u8; CHUNK_SIZE];
            let mut offset = 0u64;
            loop {
                ctl.check()?;
                let n = file
                    .read_block(&mut buf, offset, None, false)
                    .await
                    .map_err(|e| fail(format!("Read error on {remote}: {e}")))?;
                if n == 0 {
                    break;
                }
                sink(&buf[..n])?;
                offset += n as u64;
            }
            let _ = file.close().await;
            Ok(offset)
        })
    }

    fn write_stream(&mut self, source: &mut (dyn Read + Send), _size: u64, remote: &str, ctl: &Control) -> Result<u64> {
        let unc = self.unc_for(remote)?;
        let args = FileCreateArgs::make_overwrite(Default::default(), Default::default());
        self.rt.block_on(async {
            let file = match self
                .client
                .create_file(&unc, &args)
                .await
                .map_err(|e| fail(format!("Could not create {remote}: {e}")))?
            {
                Resource::File(f) => f,
                _ => return Err(fail(format!("{remote} is not a file."))),
            };
            let mut buf = vec![0u8; CHUNK_SIZE];
            let mut offset = 0u64;
            loop {
                ctl.check()?;
                let n = source.read(&mut buf).map_err(|e| fail(format!("Read error: {e}")))?;
                if n == 0 {
                    break;
                }
                let mut written = 0usize;
                while written < n {
                    let w = file
                        .write_block(&buf[written..n], offset + written as u64, None)
                        .await
                        .map_err(|e| fail(format!("Write error on {remote}: {e}")))?;
                    if w == 0 {
                        return Err(fail(format!("SMB server stopped accepting bytes for {remote}.")));
                    }
                    written += w;
                }
                offset += n as u64;
                (ctl.on_bytes)(n as u64);
            }
            file.flush().await.map_err(|e| fail(format!("Flush failed for {remote}: {e}")))?;
            let _ = file.close().await;
            Ok(offset)
        })
    }

    fn mkdir(&mut self, path: &str) -> Result<()> {
        let unc = self.unc_for(path)?;
        let args = FileCreateArgs::make_create_new(
            FileAttributes::new().with_directory(true),
            CreateOptions::new().with_directory_file(true),
        );
        self.rt.block_on(async {
            let res = self
                .client
                .create_file(&unc, &args)
                .await
                .map_err(|e| fail(format!("Could not create folder {path}: {e}")))?;
            if let Resource::Directory(d) = res {
                let _ = d.close().await;
            }
            Ok(())
        })
    }

    fn remove(&mut self, path: &str, is_dir: bool) -> Result<()> {
        let unc = self.unc_for(path)?;
        let mut args = FileCreateArgs::make_open_existing(FileAccessMask::new().with_delete(true));
        if is_dir {
            args.options.set_directory_file(true);
        }
        self.rt.block_on(async {
            let res = self
                .client
                .create_file(&unc, &args)
                .await
                .map_err(|e| fail(format!("Could not remove {path}: {e}")))?;
            let info = FileDispositionInformation { delete_pending: true.into() };
            match res {
                Resource::File(f) => {
                    f.set_info(info).await.map_err(|e| fail(format!("Could not delete {path}: {e}")))?;
                    let _ = f.close().await;
                }
                Resource::Directory(d) => {
                    d.set_info(info).await.map_err(|e| fail(format!("Could not remove folder {path}: {e}")))?;
                    let _ = d.close().await;
                }
                Resource::Pipe(_) => return Err(fail("Cannot delete pipe resource.")),
            }
            Ok(())
        })
    }

    fn rename(&mut self, from: &str, to: &str) -> Result<()> {
        let (from_share, _) = split_smb_path(from);
        let (to_share, to_rel) = split_smb_path(to);
        if from_share.is_empty() || !from_share.eq_ignore_ascii_case(&to_share) {
            return Err(fail("Cannot move or rename across different SMB shares."));
        }
        let unc = self.unc_for(from)?;
        let args = FileCreateArgs::make_open_existing(FileAccessMask::new().with_delete(true));
        self.rt.block_on(async {
            let res = self
                .client
                .create_file(&unc, &args)
                .await
                .map_err(|e| fail(format!("Could not rename {from}: {e}")))?;
            let info = FileRenameInformation {
                replace_if_exists: false.into(),
                root_directory: 0,
                file_name: to_rel.as_str().into(),
            };
            match res {
                Resource::File(f) => {
                    f.set_info(info).await.map_err(|e| fail(format!("Could not rename {from}: {e}")))?;
                    let _ = f.close().await;
                }
                Resource::Directory(d) => {
                    d.set_info(info).await.map_err(|e| fail(format!("Could not rename folder {from}: {e}")))?;
                    let _ = d.close().await;
                }
                Resource::Pipe(_) => return Err(fail("Cannot rename pipe resource.")),
            }
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_smb_paths_cleanly() {
        assert_eq!(split_smb_path("/"), (String::new(), String::new()));
        assert_eq!(split_smb_path("/Media"), ("Media".into(), String::new()));
        assert_eq!(
            split_smb_path("/Media/Photos/2026"),
            ("Media".into(), "Photos\\2026".into())
        );
        // Dot-segments and redundant slashes normalize before backslash conversion.
        assert_eq!(split_smb_path("/../../Media/./Photos/../2026/"), ("Media".into(), "2026".into()));
        assert_eq!(split_smb_path("///Docs///"), ("Docs".into(), String::new()));
    }
}
