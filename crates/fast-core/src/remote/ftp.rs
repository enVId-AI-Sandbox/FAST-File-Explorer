//! FTP. Plain FTP sends the password and the files unencrypted; the
//! interface says so when connecting.

use super::{fail, pump, Batches, Control, Entry, Server, Session};
use crate::error::{CoreError, Result};
use std::fs::File;
use std::io::{BufRead, BufReader};
use std::sync::atomic::{AtomicBool, Ordering};
use std::net::ToSocketAddrs;
use std::path::Path;
use std::time::{Duration, UNIX_EPOCH};
use suppaftp::types::FileType;
use suppaftp::FtpStream;

const TIMEOUT: Duration = Duration::from_secs(15);

struct Ftp {
    stream: FtpStream,
}

pub(super) fn connect(server: &Server) -> Result<Box<dyn Session>> {
    let mut stream = if super::proxy::current().is_some() {
        // Through the proxy: the control connection, and every data connection after it.
        let tcp = super::proxy::connect(&server.host, server.port, TIMEOUT).map_err(|e| fail(format!("Could not connect to {} through the proxy: {e}", server.host)))?;
        FtpStream::connect_with_stream(tcp)
            .map_err(|e| fail(format!("Could not connect to {}: {e}", server.host)))?
            .passive_stream_builder(|addr| super::proxy::connect_addr(addr, TIMEOUT).map_err(suppaftp::FtpError::ConnectionError))
    } else {
        let addr = (server.host.as_str(), server.port)
            .to_socket_addrs()
            .map_err(|e| fail(format!("Could not find {}: {e}", server.host)))?
            .next()
            .ok_or_else(|| fail(format!("Could not find {}.", server.host)))?;
        FtpStream::connect_timeout(addr, TIMEOUT).map_err(|e| fail(format!("Could not connect to {}: {e}", server.host)))?
    };
    let user = if server.user.is_empty() { "anonymous" } else { server.user.as_str() };
    let password = if server.password.is_empty() && server.user.is_empty() { "anonymous@" } else { server.password.as_str() };
    stream.login(user, password).map_err(|e| fail(format!("The server did not accept the login: {e}")))?;
    stream.transfer_type(FileType::Binary).map_err(fail)?;
    Ok(Box::new(Ftp { stream }))
}

fn entry(f: &suppaftp::list::File) -> Entry {
    let modified = f.modified().duration_since(UNIX_EPOCH).ok().map(|d| d.as_secs() as i64);
    Entry { name: f.name().to_string(), is_dir: f.is_directory(), size: if f.is_directory() { 0 } else { f.size() as u64 }, modified }
}

impl Ftp {
    /// A whole download with no resuming (the server refused to continue a part).
    fn download_plain(&mut self, remote: &str, local: &Path, ctl: &Control) -> Result<u64> {
        let mut out = File::create(local).map_err(|e| CoreError::io(local, e))?;
        let mut data = self.stream.retr_as_stream(remote).map_err(fail)?;
        match pump(&mut data, &mut out, ctl) {
            Ok(n) => {
                data.finish().map_err(fail)?;
                Ok(n)
            }
            Err(e) => {
                let _ = self.stream.abort(data);
                drop(out);
                let _ = std::fs::remove_file(local);
                Err(e)
            }
        }
    }
}

/// Where the unfinished part of `local` is kept while the server announced `size` bytes.
fn part_path(local: &Path, size: u64) -> std::path::PathBuf {
    let mut name = local.file_name().map(|n| n.to_os_string()).unwrap_or_default();
    name.push(format!(".{size}.fastpart"));
    local.with_file_name(name)
}

/// The part is complete: it becomes the file.
fn finish_part(part: &Path, local: &Path, total: u64) -> Result<u64> {
    let _ = std::fs::remove_file(local);
    std::fs::rename(part, local).map_err(|e| CoreError::io(local, e))?;
    Ok(total)
}

impl Session for Ftp {
    fn home(&mut self) -> Result<String> {
        self.stream.pwd().map_err(fail)
    }

    fn list(&mut self, path: &str) -> Result<Vec<Entry>> {
        // MLSD is exact and unambiguous; older servers only have LIST.
        let lines = match self.stream.mlsd(Some(path)) {
            Ok(lines) => lines.iter().filter_map(|l| suppaftp::list::ListParser::parse_mlsd(l).ok()).collect::<Vec<_>>(),
            Err(_) => self.stream.list(Some(path)).map_err(fail)?.iter().filter_map(|l| suppaftp::list::File::try_from(l.as_str()).ok()).collect(),
        };
        Ok(lines.iter().filter(|f| f.name() != "." && f.name() != "..").map(entry).collect())
    }

    /// The folder's lines are read as the data connection delivers them, so a big folder starts to fill at once.
    fn list_streaming(&mut self, path: &str, cancel: &AtomicBool, sink: &mut dyn FnMut(&[Entry], crate::entry::ListProgress)) -> Result<Vec<Entry>> {
        if path.bytes().any(|b| b == b'\r' || b == b'\n' || b == 0) {
            return Err(fail("Invalid control character in FTP path."));
        }
        use suppaftp::Status;
        let wanted = [Status::AboutToSend, Status::AlreadyOpen];
        let (data, machine) = match self.stream.custom_data_command(format!("MLSD {path}"), &wanted) {
            Ok((_, d)) => (d, true),
            // Older servers only have LIST.
            Err(_) => (self.stream.custom_data_command(format!("LIST {path}"), &wanted).map_err(fail)?.1, false),
        };
        let mut reader = BufReader::new(data);
        let (mut out, mut batches, mut line) = (Vec::new(), Batches::new(sink, 0), Vec::new());
        loop {
            if cancel.load(Ordering::Relaxed) {
                let _ = self.stream.abort(reader.into_inner());
                return Err(fail("Cancelled."));
            }
            line.clear();
            match reader.read_until(b'\n', &mut line) {
                Ok(0) => break,
                Ok(_) => {}
                Err(e) => {
                    let _ = self.stream.abort(reader.into_inner());
                    return Err(fail(e));
                }
            }
            let text = String::from_utf8_lossy(&line);
            let text = text.trim_end_matches(['\r', '\n']);
            if text.is_empty() {
                continue;
            }
            let parsed = if machine { suppaftp::list::ListParser::parse_mlsd(text).ok() } else { suppaftp::list::File::try_from(text).ok() };
            let kept = parsed.filter(|f| f.name() != "." && f.name() != "..").map(|f| entry(&f));
            if let Some(e) = &kept {
                out.push(e.clone());
            }
            batches.add(kept);
        }
        reader.into_inner().finish().map_err(fail)?;
        batches.finish();
        Ok(out)
    }

    fn download(&mut self, remote: &str, local: &Path, ctl: &Control) -> Result<u64> {
        // A download that was cut off (the connection dropped) leaves its first part next to the target, named for
        // the size the server announced; the next try asks the server to continue from there (REST).
        let size = self.stream.size(remote).ok().map(|s| s as u64);
        let part = size.map(|s| part_path(local, s));
        let have = part.as_ref().and_then(|p| std::fs::metadata(p).ok()).map(|m| m.len()).unwrap_or(0);
        let resume = size.is_some_and(|s| have > 0 && have < s);
        if size.is_some_and(|s| have == s) {
            return finish_part(part.as_deref().unwrap(), local, have);
        }
        let target = part.as_deref().unwrap_or(local);
        let mut out = if resume {
            let f = std::fs::OpenOptions::new().append(true).open(target).map_err(|e| CoreError::io(target, e))?;
            self.stream.resume_transfer(have as usize).map_err(fail)?;
            f
        } else {
            File::create(target).map_err(|e| CoreError::io(target, e))?
        };
        let mut data = match self.stream.retr_as_stream(remote) {
            Ok(d) => d,
            Err(e) if resume => {
                // The server does not do REST: start over.
                let _ = e;
                drop(out);
                let _ = std::fs::remove_file(target);
                return self.download_plain(remote, local, ctl);
            }
            Err(e) => {
                drop(out);
                let _ = std::fs::remove_file(target);
                return Err(fail(e));
            }
        };
        if resume {
            (ctl.on_bytes)(have);
        }
        let result = pump(&mut data, &mut out, ctl);
        match result {
            Ok(n) => {
                data.finish().map_err(fail)?;
                drop(out);
                match part {
                    Some(p) => finish_part(&p, local, have + n),
                    None => Ok(n),
                }
            }
            Err(e) => {
                let _ = self.stream.abort(data);
                drop(out);
                // Stopped on purpose: nothing is kept. Cut off by the connection: the part stays, to be continued.
                if ctl.check().is_err() || part.is_none() {
                    let _ = std::fs::remove_file(target);
                }
                Err(e)
            }
        }
    }

    fn upload(&mut self, local: &Path, remote: &str, ctl: &Control) -> Result<u64> {
        let mut src = File::open(local).map_err(|e| CoreError::io(local, e))?;
        let mut data = self.stream.put_with_stream(remote).map_err(fail)?;
        match pump(&mut src, &mut data, ctl) {
            Ok(n) => {
                data.finish().map_err(fail)?;
                Ok(n)
            }
            Err(e) => {
                let _ = self.stream.abort(data);
                let _ = self.stream.rm(remote);
                Err(e)
            }
        }
    }

    fn streams(&self) -> bool {
        true
    }

    fn read_stream(&mut self, remote: &str, sink: &mut dyn FnMut(&[u8]) -> Result<()>, ctl: &Control) -> Result<u64> {
        let mut data = self.stream.retr_as_stream(remote).map_err(fail)?;
        let mut buf = vec![0u8; 256 * 1024];
        let mut total = 0u64;
        let result: Result<()> = (|| loop {
            ctl.check()?;
            let n = std::io::Read::read(&mut data, &mut buf).map_err(fail)?;
            if n == 0 {
                return Ok(());
            }
            sink(&buf[..n])?;
            total += n as u64;
        })();
        match result {
            Ok(()) => {
                data.finish().map_err(fail)?;
                Ok(total)
            }
            Err(e) => {
                let _ = self.stream.abort(data);
                Err(e)
            }
        }
    }

    fn write_stream(&mut self, source: &mut (dyn std::io::Read + Send), _size: u64, remote: &str, ctl: &Control) -> Result<u64> {
        let mut data = self.stream.put_with_stream(remote).map_err(fail)?;
        match pump(source, &mut data, ctl) {
            Ok(n) => {
                data.finish().map_err(fail)?;
                Ok(n)
            }
            Err(e) => {
                let _ = self.stream.abort(data);
                let _ = self.stream.rm(remote);
                Err(e)
            }
        }
    }

    fn mkdir(&mut self, path: &str) -> Result<()> {
        self.stream.mkdir(path).map_err(fail)
    }

    fn remove(&mut self, path: &str, is_dir: bool) -> Result<()> {
        if is_dir {
            self.stream.rmdir(path).map_err(fail)
        } else {
            self.stream.rm(path).map_err(fail)
        }
    }

    fn rename(&mut self, from: &str, to: &str) -> Result<()> {
        self.stream.rename(from, to).map_err(fail)
    }
}


#[cfg(test)]
#[path = "../../../../tests/rust/fast-core/unit/remote/ftp.rs"]
mod tests;
