//! SFTP v3 on an already authenticated SSH subsystem (draft-ietf-secsh-filexfer-02).
//! Only interactive READDIR uses batches. A cancelled or malformed exchange leaves
//! the stream unusable, even for cleanup, because its framing may have shifted.
use super::{Entry, Error, Kind, Result};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::time::timeout;

const FRAME_LIMIT: usize = 1024 * 1024;
const CHUNK_LIMIT: usize = 128 * 1024;
const DIRECTORY_LIMIT: usize = 10_000;
const READDIR_WINDOW: u32 = 8;
const DIRECTORY_BYTES: usize = 4 * 1024 * 1024;
const DEADLINE: Duration = Duration::from_secs(30);
const OPEN: u8 = 3;
const CLOSE: u8 = 4;
const READ: u8 = 5;
const WRITE: u8 = 6;
const LSTAT: u8 = 7;
const OPENDIR: u8 = 11;
const READDIR: u8 = 12;
const REMOVE: u8 = 13;
const MKDIR: u8 = 14;
const RMDIR: u8 = 15;
const REALPATH: u8 = 16;
const RENAME: u8 = 18;
const STATUS: u8 = 101;
const HANDLE: u8 = 102;
const DATA: u8 = 103;
const NAME: u8 = 104;
const ATTRS: u8 = 105;

fn message(s: &str) -> Error {
    Error::Message(s.to_owned())
}
fn invalid() -> Error {
    message("SFTP 响应无效，已停止本次操作")
}
fn too_large() -> Error {
    message("目录超过 10,000 项或 4 MiB，请直接打开子目录")
}
fn failure(code: u32) -> Error {
    match code {
        2 | 10 => Error::Missing,
        3 => message("没有访问此远程路径的权限"),
        6 | 7 => message("SFTP 连接中断"),
        8 => message("服务器不支持此 SFTP 操作"),
        11 => Error::Exists,
        _ => message("服务器未能完成 SFTP 操作"),
    }
}

fn safe_text(s: &str) -> bool {
    !s.chars().any(|c| c.is_control() || matches!(c,
        '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}'
    ))
}
pub(super) fn filename(s: &str) -> bool {
    !matches!(s, "" | "." | "..") && s.len() <= 255 && !s.contains(['/', '\\']) && safe_text(s)
}
fn check_path(s: &str) -> Result<()> {
    if s.is_empty() || s.len() > 4096 || !safe_text(s) {
        return Err(message("远程路径过长或包含不支持的字符"));
    }
    Ok(())
}

fn string(out: &mut Vec<u8>, bytes: &[u8]) {
    out.extend_from_slice(&(bytes.len() as u32).to_be_bytes());
    out.extend_from_slice(bytes);
}
// Reserve length and request ID; both are filled when sending.
fn packet(op: u8, first: &[u8]) -> Vec<u8> {
    let mut p = vec![0; 9];
    p[4] = op;
    string(&mut p, first);
    p
}
fn path_packet(op: u8, path: &str) -> Result<Vec<u8>> {
    check_path(path)?;
    Ok(packet(op, path.as_bytes()))
}

struct Decoder<'a>(&'a [u8]);
impl<'a> Decoder<'a> {
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let (bytes, rest) = self.0.split_at_checked(n)?;
        self.0 = rest;
        Some(bytes)
    }
    fn number(&mut self) -> Option<u32> {
        Some(u32::from_be_bytes(self.take(4)?.try_into().ok()?))
    }
    fn string(&mut self) -> Option<&'a [u8]> {
        let n = self.number()?;
        self.take(n as usize)
    }
    fn attrs(&mut self) -> Option<(Kind, Option<u64>)> {
        let flags = self.number()?;
        if flags & !0x8000_000f != 0 {
            return None;
        }
        let size = if flags & 1 != 0 {
            Some(u64::from_be_bytes(self.take(8)?.try_into().ok()?))
        } else {
            None
        };
        if flags & 2 != 0 {
            self.take(8)?; // uid, gid
        }
        let mode = if flags & 4 != 0 { self.number()? } else { 0 };
        if flags & 8 != 0 {
            self.take(8)?; // atime, mtime
        }
        if flags & 0x8000_0000 != 0 {
            let count = self.number()? as usize;
            if count > self.0.len() / 8 {
                return None;
            }
            for _ in 0..count {
                self.string()?;
                self.string()?;
            }
        }
        let kind = match mode & 0o170000 {
            0o040000 => Kind::Directory,
            0o100000 => Kind::File,
            0o120000 => Kind::Link,
            _ => Kind::Other,
        };
        Some((kind, size))
    }
    fn name(&mut self) -> Option<(&'a [u8], Kind, Option<u64>)> {
        let name = self.string()?;
        self.string()?; // longname is display text, never a source of file metadata.
        let (kind, size) = self.attrs()?;
        Some((name, kind, size))
    }
    fn status(&mut self) -> Result<u32> {
        let code = self.number().ok_or_else(invalid)?;
        self.string().ok_or_else(invalid)?; // Never surface untrusted status text.
        self.string().ok_or_else(invalid)?;
        if !self.0.is_empty() {
            return Err(invalid());
        }
        Ok(code)
    }
    // Report unsupported names to recursive transfers, which cannot silently
    // omit anything. The browser filters them and caps the accumulated list.
    fn entries(&mut self, out: &mut Vec<Entry>, limit: usize) -> Result<bool> {
        let count = self.number().ok_or_else(invalid)? as usize;
        if count == 0 || count > self.0.len() / 12 {
            return Err(invalid());
        }
        let mut unsupported = false;
        for _ in 0..count {
            let (name, kind, size) = self.name().ok_or_else(invalid)?;
            if matches!(name, b"." | b"..") {
                continue;
            }
            if let Ok(name) = std::str::from_utf8(name)
                && filename(name)
            {
                if out.len() >= limit {
                    return Err(too_large());
                }
                out.push(Entry {
                    name: name.to_owned(),
                    kind,
                    size,
                });
            } else {
                unsupported = true;
            }
        }
        if !self.0.is_empty() {
            return Err(invalid());
        }
        Ok(unsupported)
    }
}

#[derive(PartialEq)]
enum Listing {
    Batch,
    RetrySerial,
    Serial,
}

pub(super) struct Client<S> {
    stream: S,
    sequence: u32,
    ready: bool,
    disconnected: bool,
    listing: Listing,
}

impl<S: AsyncRead + AsyncWrite + Unpin> Client<S> {
    pub(super) async fn new(stream: S) -> Result<Self> {
        let mut client = Self {
            stream,
            sequence: 0,
            ready: false,
            disconnected: false,
            listing: Listing::Batch,
        };
        let response = client.exchange(&[0, 0, 0, 5, 1, 0, 0, 0, 3]).await?;
        let mut d = Decoder(&response);
        if d.take(1) != Some(&[2][..]) || d.number() != Some(3) {
            return Err(message("服务器未提供 SFTP v3"));
        }
        while !d.0.is_empty() {
            d.string().ok_or_else(invalid)?;
            d.string().ok_or_else(invalid)?;
        }
        client.ready = true;
        Ok(client)
    }

    pub(super) fn is_ready(&self) -> bool {
        self.ready
    }
    pub(super) fn disconnected(&self) -> bool {
        self.disconnected
    }
    pub(super) fn serial_lists(&mut self) {
        self.listing = Listing::Serial;
    }
    pub(super) fn retry_serial(&self) -> bool {
        self.listing == Listing::RetrySerial
    }

    // Empty input reads another response to the previously sent batch.
    async fn exchange(&mut self, request: &[u8]) -> Result<Vec<u8>> {
        timeout(DEADLINE, async {
            let mut io = |_| {
                self.disconnected = true;
                message("SFTP 通道已中断")
            };
            if !request.is_empty() {
                self.stream.write_all(request).await.map_err(&mut io)?;
                self.stream.flush().await.map_err(&mut io)?;
            }
            let n = self.stream.read_u32().await.map_err(&mut io)? as usize;
            if !(5..=FRAME_LIMIT).contains(&n) {
                return Err(invalid());
            }
            let mut body = vec![0; n];
            self.stream.read_exact(&mut body).await.map_err(io)?;
            Ok(body)
        })
        .await
        .map_err(|_| {
            self.disconnected = true;
            message("SFTP 请求超时")
        })?
    }

    fn number_request(&mut self, req: &mut [u8]) {
        self.sequence = self.sequence.wrapping_add(1);
        let n = (req.len() - 4) as u32;
        req[..4].copy_from_slice(&n.to_be_bytes());
        req[5..9].copy_from_slice(&self.sequence.to_be_bytes());
    }

    // None is reserved for a valid EOF on READ or READDIR.
    async fn request<T>(
        &mut self,
        mut req: Vec<u8>,
        expected: u8,
        parse: impl FnOnce(&mut Decoder<'_>) -> Option<T>,
    ) -> Result<Option<T>> {
        if !self.ready {
            return Err(message("SFTP 通道已失效"));
        }
        self.ready = false;
        self.number_request(&mut req);
        let response = self.exchange(&req).await?;
        let mut d = Decoder(&response);
        let kind = d.take(1).ok_or_else(invalid)?[0];
        if d.number() != Some(self.sequence) {
            return Err(invalid());
        }
        if kind == STATUS {
            let code = d.status()?;
            if code == 1 {
                if !matches!(req[4], READ | READDIR) {
                    return Err(invalid());
                }
                self.ready = true;
                return Ok(None);
            }
            if code != 0 {
                self.ready = !matches!(code, 5..=7);
                self.disconnected = matches!(code, 6 | 7);
                return Err(failure(code));
            }
        }
        if kind != expected {
            return Err(invalid());
        }
        let result = parse(&mut d).ok_or_else(invalid)?;
        if !d.0.is_empty() {
            return Err(invalid());
        }
        self.ready = true;
        Ok(Some(result))
    }

    async fn ack(&mut self, req: Vec<u8>) -> Result<()> {
        self.request(req, STATUS, |_| Some(()))
            .await?
            .ok_or_else(invalid)
    }
    async fn handle(&mut self, req: Vec<u8>) -> Result<Vec<u8>> {
        self.request(req, HANDLE, |d| {
            let h = d.string()?;
            (h.len() <= 256).then(|| h.to_vec())
        })
        .await?
        .ok_or_else(invalid)
    }
    pub(super) async fn realpath(&mut self, path: &str) -> Result<String> {
        self.request(path_packet(REALPATH, path)?, NAME, |d| {
            if d.number()? != 1 {
                return None;
            }
            let (bytes, _, _) = d.name()?;
            let path = std::str::from_utf8(bytes).ok()?;
            check_path(path).ok()?;
            let rest = path.strip_prefix('/')?;
            if !rest.is_empty() && !rest.split('/').all(filename) {
                return None;
            }
            Some(path.to_owned())
        })
        .await?
        .ok_or_else(invalid)
    }
    pub(super) async fn lstat(&mut self, path: &str) -> Result<Entry> {
        self.request(path_packet(LSTAT, path)?, ATTRS, |d| {
            let (kind, size) = d.attrs()?;
            Some(Entry {
                name: path.rsplit('/').next()?.to_owned(),
                kind,
                size,
            })
        })
        .await?
        .ok_or_else(invalid)
    }
    pub(super) async fn mkdir(&mut self, path: &str) -> Result<()> {
        let mut req = path_packet(MKDIR, path)?;
        req.extend_from_slice(&4u32.to_be_bytes()); // permissions
        req.extend_from_slice(&0o700u32.to_be_bytes());
        self.ack(req).await
    }
    pub(super) async fn rmdir(&mut self, path: &str) -> Result<()> {
        self.ack(path_packet(RMDIR, path)?).await
    }
    pub(super) async fn open_directory(&mut self, path: &str) -> Result<Vec<u8>> {
        self.handle(path_packet(OPENDIR, path)?).await
    }
    // A browser can hide an invalid entry. A recursive transfer must fail
    // instead, or it could silently publish an incomplete directory.
    pub(super) async fn directory_page(
        &mut self,
        dir: &[u8],
        strict: bool,
    ) -> Result<Option<(Vec<Entry>, usize)>> {
        let page = self
            .request(packet(READDIR, dir), NAME, |d| {
                let raw = d.0.len();
                let mut entries = Vec::new();
                let unsupported = d.entries(&mut entries, usize::MAX).ok()?;
                Some((entries, raw, unsupported))
            })
            .await?;
        match page {
            Some((_, _, true)) if strict => {
                Err(message("文件夹包含不支持的远端文件名，已停止下载"))
            }
            Some((entries, bytes, _)) => Ok(Some((entries, bytes))),
            None => Ok(None),
        }
    }
    // Send two reads together to cover the usual single page + EOF. Grow
    // only for larger directories. Decode one frame at a time into the final
    // list, which is sorted by the caller, so replies may arrive in any order.
    async fn read_listing(
        &mut self,
        dir: &[u8],
        cancelled: impl Fn() -> bool,
    ) -> Result<Vec<Entry>> {
        let mut entries = Vec::new();
        let mut remaining = DIRECTORY_BYTES;
        let max = if self.listing == Listing::Serial {
            1
        } else {
            READDIR_WINDOW
        };
        let mut width = max.min(2);
        let mut req = packet(READDIR, dir);
        let mut batch = Vec::with_capacity(req.len() * max as usize);
        loop {
            if cancelled() {
                return Err(Error::Cancelled);
            }
            self.ready = false;
            let first = self.sequence.wrapping_add(1);
            for _ in 0..width {
                self.number_request(&mut req);
                batch.extend_from_slice(&req);
            }
            let mut seen = [false; READDIR_WINDOW as usize];
            let mut eof = false;
            for _ in 0..width {
                let reply = self.exchange(&batch).await.inspect_err(|_| {
                    if width > 1 && self.disconnected {
                        self.listing = Listing::RetrySerial;
                    }
                })?;
                batch.clear();
                if cancelled() {
                    return Err(Error::Cancelled);
                }
                let mut d = Decoder(&reply);
                let kind = d.take(1).ok_or_else(invalid)?[0];
                let slot = d.number().ok_or_else(invalid)?.wrapping_sub(first);
                if slot >= width || seen[slot as usize] {
                    return Err(invalid());
                }
                seen[slot as usize] = true;
                match kind {
                    NAME => {
                        remaining = remaining.checked_sub(d.0.len()).ok_or_else(too_large)?;
                        d.entries(&mut entries, DIRECTORY_LIMIT)?;
                    }
                    STATUS => match d.status()? {
                        // Drain outstanding reads even when an EOF arrives first.
                        1 => eof = true,
                        0 => return Err(invalid()),
                        code => {
                            self.disconnected = matches!(code, 6 | 7);
                            if width > 1 && matches!(code, 4 | 6..=8) {
                                self.listing = Listing::RetrySerial;
                            }
                            return Err(failure(code));
                        }
                    },
                    _ => return Err(invalid()),
                }
            }
            self.ready = true;
            if eof {
                return Ok(entries);
            }
            width = (width * 2).min(max);
        }
    }

    pub(super) async fn list(
        &mut self,
        path: &str,
        cancelled: impl Fn() -> bool,
    ) -> Result<Vec<Entry>> {
        let dir = self.open_directory(path).await?;
        let result = self.read_listing(&dir, cancelled).await;
        // A partially consumed batch invalidates the stream, including CLOSE.
        // Dropping the subsystem releases the directory handle in that case.
        if self.ready
            && let Err(error) = self.close(&dir).await
        {
            self.ready = false;
            return result.and(Err(error));
        }
        result
    }
    pub(super) async fn open_read(&mut self, path: &str) -> Result<Vec<u8>> {
        let mut req = path_packet(OPEN, path)?;
        req.extend_from_slice(&1u32.to_be_bytes()); // READ
        req.extend_from_slice(&0u32.to_be_bytes());
        self.handle(req).await
    }
    pub(super) async fn create_exclusive(&mut self, path: &str) -> Result<Vec<u8>> {
        let mut req = path_packet(OPEN, path)?;
        req.extend_from_slice(&0x2au32.to_be_bytes()); // WRITE | CREAT | EXCL
        req.extend_from_slice(&4u32.to_be_bytes()); // permissions
        req.extend_from_slice(&0o600u32.to_be_bytes());
        self.handle(req).await
    }
    pub(super) async fn read(
        &mut self,
        handle: &[u8],
        offset: u64,
        len: u32,
    ) -> Result<Option<Vec<u8>>> {
        if len == 0 || len as usize > CHUNK_LIMIT {
            return Err(invalid());
        }
        let mut req = packet(READ, handle);
        req.extend_from_slice(&offset.to_be_bytes());
        req.extend_from_slice(&len.to_be_bytes());
        self.request(req, DATA, |d| {
            let data = d.string()?;
            (!data.is_empty() && data.len() <= len as usize).then(|| data.to_vec())
        })
        .await
    }
    pub(super) async fn write(&mut self, handle: &[u8], offset: u64, data: &[u8]) -> Result<()> {
        if data.len() > CHUNK_LIMIT {
            return Err(invalid());
        }
        let mut req = packet(WRITE, handle);
        req.extend_from_slice(&offset.to_be_bytes());
        string(&mut req, data);
        self.ack(req).await
    }
    pub(super) async fn close(&mut self, handle: &[u8]) -> Result<()> {
        self.ack(packet(CLOSE, handle)).await
    }
    pub(super) async fn remove(&mut self, path: &str) -> Result<()> {
        self.ack(path_packet(REMOVE, path)?).await
    }
    pub(super) async fn rename(&mut self, old: &str, new: &str) -> Result<()> {
        check_path(new)?;
        let mut req = path_packet(RENAME, old)?;
        string(&mut req, new.as_bytes());
        self.ack(req).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{DuplexStream, duplex};

    async fn reply(peer: &mut DuplexStream, kind: u8, id: u32, payload: &[u8]) {
        peer.write_u32(payload.len() as u32 + 5).await.unwrap();
        peer.write_u8(kind).await.unwrap();
        peer.write_u32(id).await.unwrap();
        peer.write_all(payload).await.unwrap();
    }
    async fn status(peer: &mut DuplexStream, id: u32, code: u32) {
        let mut p = code.to_be_bytes().to_vec();
        string(&mut p, b"untrusted\x1b[0m");
        string(&mut p, b"");
        reply(peer, STATUS, id, &p).await;
    }
    async fn request_from(peer: &mut DuplexStream, op: u8, id: u32) -> Vec<u8> {
        let n = peer.read_u32().await.unwrap() as usize;
        assert_eq!(peer.read_u8().await.unwrap(), op);
        assert_eq!(peer.read_u32().await.unwrap(), id);
        let mut p = vec![0; n - 5];
        peer.read_exact(&mut p).await.unwrap();
        p
    }
    async fn fixture() -> (Client<DuplexStream>, DuplexStream) {
        let (stream, mut peer) = duplex(4096);
        reply(&mut peer, 2, 3, b"\0\0\0\x01a\0\0\0\x01b").await;
        let client = Client::new(stream).await.unwrap();
        assert!(request_from(&mut peer, 1, 3).await.is_empty());
        (client, peer)
    }
    fn names(items: &[(&[u8], u32)]) -> Vec<u8> {
        let mut p = (items.len() as u32).to_be_bytes().to_vec();
        for (name, mode) in items {
            string(&mut p, name);
            string(&mut p, b"ignore me");
            p.extend_from_slice(&0x8000_000fu32.to_be_bytes());
            p.extend_from_slice(&123u64.to_be_bytes());
            p.extend_from_slice(&[0; 8]);
            p.extend_from_slice(&mode.to_be_bytes());
            p.extend_from_slice(&[0; 8]);
            p.extend_from_slice(&1u32.to_be_bytes());
            string(&mut p, b"attribute");
            string(&mut p, b"value");
        }
        p
    }
    #[tokio::test(flavor = "current_thread")]
    async fn lists_multiple_pages_filters_invalid_names_then_closes_directory() {
        let (mut client, mut peer) = fixture().await;
        reply(&mut peer, NAME, 1, &names(&[(b"/home", 0)])).await;
        assert_eq!(client.realpath(".").await.unwrap(), "/home");
        reply(&mut peer, HANDLE, 2, b"\0\0\0\x01d").await;
        let p = names(&[
            (b".", 0),
            (b"..", 0),
            (b"../out", 0),
            (b"/abs", 0),
            (b"\xff", 0),
            (b"line\nfeed", 0),
            ("测试 目录".as_bytes(), 0o40755),
        ]);
        reply(&mut peer, NAME, 3, &p).await;
        reply(
            &mut peer,
            NAME,
            4,
            &names(&[(b" a.fa ", 0o100644), (b"link", 0o120777)]),
        )
        .await;
        for id in 5..=8 {
            status(&mut peer, id, 1).await;
        }
        status(&mut peer, 9, 0).await;
        let items = client.list("/home", || false).await.unwrap();
        assert_eq!(items.len(), 3);
        assert_eq!(items[0].name, "测试 目录");
        assert!(items[0].kind == Kind::Directory);
        assert_eq!(items[1].name, " a.fa ");
        assert!(items[1].kind == Kind::File);
        assert_eq!(items[1].size, Some(123));
        assert!(items[2].kind == Kind::Link);
        for (i, op) in [
            REALPATH, OPENDIR, READDIR, READDIR, READDIR, READDIR, READDIR, READDIR, CLOSE,
        ]
        .into_iter()
        .enumerate()
        {
            let req = request_from(&mut peer, op, i as u32 + 1).await;
            if i >= 2 {
                assert_eq!(req, b"\0\0\0\x01d");
            }
        }
    }

    #[tokio::test(flavor = "current_thread")]
    async fn three_batches_cover_twelve_pages_and_drain_out_of_order_eofs_before_reuse() {
        let (mut client, mut peer) = fixture().await;
        // Force a wrap in the middle of the first batch.
        client.sequence = u32::MAX - 2;
        let server = async {
            request_from(&mut peer, OPENDIR, u32::MAX - 1).await;
            reply(&mut peer, HANDLE, u32::MAX - 1, b"\0\0\0\x01d").await;
            let mut first = u32::MAX;
            for width in [2, 4, 8] {
                // Withhold replies until all requests in this round have arrived.
                for i in 0..width {
                    request_from(&mut peer, READDIR, first.wrapping_add(i)).await;
                }
                for i in (0..width).rev() {
                    let id = first.wrapping_add(i);
                    if id == 11 || id == 12 {
                        status(&mut peer, id, 1).await;
                    } else {
                        let page = names(&[(id.to_string().as_bytes(), 0o100644)]);
                        reply(&mut peer, NAME, id, &page).await;
                    }
                }
                first = first.wrapping_add(width);
            }
            request_from(&mut peer, CLOSE, 13).await;
            status(&mut peer, 13, 0).await;
            request_from(&mut peer, REALPATH, 14).await;
            reply(&mut peer, NAME, 14, &names(&[(b"/", 0)])).await;
        };
        let browser = async {
            let entries = client.list("/nested", || false).await.unwrap();
            let mut ids: Vec<u32> = entries
                .into_iter()
                .map(|e| e.name.parse().unwrap())
                .collect();
            ids.sort_unstable();
            assert_eq!(ids, (0..=10).chain([u32::MAX]).collect::<Vec<_>>());
            assert!(client.is_ready());
            assert_eq!(client.realpath(".").await.unwrap(), "/");
        };
        timeout(Duration::from_secs(2), async {
            tokio::join!(server, browser);
        })
        .await
        .unwrap();
    }

    #[tokio::test(flavor = "current_thread")]
    async fn damaged_batches_and_user_cancellation_cannot_poison_the_next_listing() {
        for second_id in [2, 4, u32::MAX] {
            let (mut client, mut peer) = fixture().await;
            reply(&mut peer, HANDLE, 1, b"\0\0\0\x01d").await;
            status(&mut peer, 2, 1).await;
            status(&mut peer, second_id, 1).await;
            assert!(client.list("/", || false).await.is_err());
            assert!(!client.is_ready() && !client.retry_serial() && !client.disconnected());
            assert!(client.realpath(".").await.is_err());
        }
        let (mut client, mut peer) = fixture().await;
        reply(&mut peer, HANDLE, 1, b"\0\0\0\x01d").await;
        status(&mut peer, 2, 1).await;
        let calls = std::cell::Cell::new(0);
        let result = client.list("/", || calls.replace(1) != 0).await;
        assert!(matches!(result, Err(Error::Cancelled)));
        assert!(!client.is_ready() && !client.retry_serial());
        request_from(&mut peer, OPENDIR, 1).await;
        request_from(&mut peer, READDIR, 2).await;
        request_from(&mut peer, READDIR, 3).await;
        drop(client);
        assert_eq!(peer.read(&mut [0; 1]).await.unwrap(), 0);
    }

    #[tokio::test(flavor = "current_thread")]
    async fn serial_fallback_is_reserved_for_incompatible_servers_or_disconnects() {
        for code in [0, 2, 3, 4, 5, 6, 7, 8] {
            let (mut client, mut peer) = fixture().await;
            reply(&mut peer, HANDLE, 1, b"\0\0\0\x01d").await;
            status(&mut peer, 2, code).await;
            assert!(client.list("/", || false).await.is_err());
            assert!(!client.is_ready());
            assert_eq!(client.retry_serial(), matches!(code, 4 | 6..=8));
            assert_eq!(client.disconnected(), matches!(code, 6 | 7));
        }
        let (mut client, mut peer) = fixture().await;
        client.serial_lists();
        reply(&mut peer, HANDLE, 1, b"\0\0\0\x01d").await;
        status(&mut peer, 2, 1).await;
        status(&mut peer, 3, 0).await;
        assert!(client.list("/", || false).await.unwrap().is_empty());
        assert!(client.is_ready() && !client.retry_serial());
        request_from(&mut peer, OPENDIR, 1).await;
        request_from(&mut peer, READDIR, 2).await;
        request_from(&mut peer, CLOSE, 3).await;
        drop(peer);
        assert!(client.realpath(".").await.is_err());
        assert!(client.disconnected() && !client.retry_serial());
    }

    #[test]
    fn listing_limit_is_shared_across_pages_and_raw_frame_parsing_is_strict() {
        let mut entries = vec![];
        let mut frame = names(&[(b"a", 0)]);
        Decoder(&frame).entries(&mut entries, 1).unwrap();
        assert!(Decoder(&frame).entries(&mut entries, 1).is_err());
        assert_eq!(entries.len(), 1);
        frame.push(0);
        assert!(Decoder(&frame).entries(&mut entries, 2).is_err());
    }

    #[tokio::test(flavor = "current_thread")]
    async fn missing_and_permission_errors_are_localized_and_creation_is_exclusive() {
        let (mut client, mut peer) = fixture().await;
        status(&mut peer, 1, 2).await;
        status(&mut peer, 2, 3).await;
        reply(&mut peer, HANDLE, 3, b"\0\0\0\x01h").await;
        status(&mut peer, 4, 0).await;
        assert!(matches!(client.lstat("/new").await, Err(Error::Missing)));
        assert!(
            matches!(client.open_read("/other").await,Err(Error::Message(e)) if !e.contains("untrusted"))
        );
        let h = client.create_exclusive("/new").await.unwrap();
        client.write(&h, 1 << 40, b"\0\xff").await.unwrap();
        request_from(&mut peer, LSTAT, 1).await;
        request_from(&mut peer, OPEN, 2).await;
        let open = request_from(&mut peer, OPEN, 3).await;
        let mut d = Decoder(&open);
        assert_eq!(d.string().unwrap(), b"/new");
        assert_eq!(d.number(), Some(0x2a));
        assert_eq!(d.number(), Some(4));
        assert_eq!(d.number(), Some(0o600));
        let write = request_from(&mut peer, WRITE, 4).await;
        let mut d = Decoder(&write);
        assert_eq!(d.string().unwrap(), b"h");
        assert_eq!(d.take(8).unwrap(), &(1u64 << 40).to_be_bytes());
        assert_eq!(d.string().unwrap(), b"\0\xff");
    }

    #[tokio::test(flavor = "current_thread")]
    async fn short_reads_are_valid_but_mismatched_or_oversized_replies_poison_the_stream() {
        let (mut client, mut peer) = fixture().await;
        reply(&mut peer, DATA, 1, b"\0\0\0\x01x").await;
        assert_eq!(client.read(b"h", 0, 32).await.unwrap(), Some(vec![b'x']));
        status(&mut peer, 2, 1).await;
        assert_eq!(client.read(b"h", 1, 32).await.unwrap(), None);
        reply(&mut peer, DATA, 3, b"\0\0\0\x02xy").await;
        assert!(client.read(b"h", 2, 1).await.is_err());
        assert!(!client.ready);
        assert!(client.remove("/temp").await.is_err());
        let (mut client, mut peer) = fixture().await;
        status(&mut peer, 42, 0).await;
        assert!(client.close(b"h").await.is_err());
        assert!(!client.ready);
        let (mut client, mut peer) = fixture().await;
        peer.write_u32(u32::MAX).await.unwrap();
        assert!(client.open_read("/file").await.is_err());
        assert!(!client.ready);
    }

    #[tokio::test(flavor = "current_thread")]
    async fn preview_rejects_oversize_and_non_regular_files_before_open() {
        use crate::{files::PREVIEW_LIMIT, sftp::transfer::preview};
        for (mode, size) in [
            (0o100644u32, PREVIEW_LIMIT as u64 + 1),
            (0o040755, 64),
            (0o120777, 64),
            (0o010600, 64),
        ] {
            let (mut client, mut peer) = fixture().await;
            let mut info = 5u32.to_be_bytes().to_vec();
            info.extend(size.to_be_bytes());
            info.extend(mode.to_be_bytes());
            reply(&mut peer, ATTRS, 1, &info).await;
            status(&mut peer, 2, 3).await; // Guard against an unwanted OPEN.
            assert!(
                preview(&mut client, "/test.pdf", |_, _| Ok(()))
                    .await
                    .is_err()
            );
            assert_eq!(client.sequence, 1);
            request_from(&mut peer, LSTAT, 1).await;
        }
    }

    #[tokio::test(flavor = "current_thread")]
    async fn preview_checks_length_at_eof_and_closes_after_a_change() {
        use crate::sftp::transfer::preview;
        // No SIZE, an overlong file, a truncated file, and an exact match.
        for size in [None, Some(1u64), Some(3), Some(2)] {
            let (mut client, mut peer) = fixture().await;
            let mut info = if let Some(n) = size {
                let mut attrs = 5u32.to_be_bytes().to_vec();
                attrs.extend(n.to_be_bytes());
                attrs
            } else {
                4u32.to_be_bytes().to_vec()
            };
            info.extend(0o100644u32.to_be_bytes());
            reply(&mut peer, ATTRS, 1, &info).await;
            reply(&mut peer, HANDLE, 2, b"\0\0\0\x01h").await;
            reply(&mut peer, DATA, 3, b"\0\0\0\x02xy").await;
            let close = if size == Some(1) {
                4
            } else {
                status(&mut peer, 4, 1).await;
                5
            };
            status(&mut peer, close, 0).await;
            let data = preview(&mut client, "/test.png", |_, _| Ok(())).await;
            if matches!(size, None | Some(2)) {
                assert_eq!(data.unwrap(), b"xy");
            } else {
                assert!(data.is_err());
            }
            assert!(client.is_ready());
            request_from(&mut peer, LSTAT, 1).await;
            request_from(&mut peer, OPEN, 2).await;
            for i in 3..close {
                request_from(&mut peer, READ, i).await;
            }
            assert_eq!(request_from(&mut peer, CLOSE, close).await, b"\0\0\0\x01h");
        }
    }

    #[tokio::test(flavor = "current_thread")]
    async fn canonical_paths_are_absolute_safe_utf8() {
        for bad in [
            "relative",
            "//server",
            "/bad/../dir",
            "/bad/./dir",
            "/a\\b",
            "/a\n",
            "/bad\u{202e}",
        ] {
            let (mut client, mut peer) = fixture().await;
            reply(&mut peer, NAME, 1, &names(&[(bad.as_bytes(), 0)])).await;
            assert!(client.realpath(".").await.is_err());
            assert!(!client.ready);
        }
        let (mut client, mut peer) = fixture().await;
        reply(&mut peer, NAME, 1, &names(&[(b"/", 0)])).await;
        assert_eq!(client.realpath(".").await.unwrap(), "/");
    }

    #[tokio::test(flavor = "current_thread")]
    async fn interrupted_request_cannot_be_reused_or_send_cleanup_bytes() {
        let (mut client, mut peer) = fixture().await;
        tokio::select! {
            biased;
            _ = client.lstat("/x") => panic!("peer has not replied"),
            _ = request_from(&mut peer,LSTAT,1) => {}
        }
        assert!(client.remove("/tmp").await.is_err());
        drop(client);
        assert_eq!(peer.read(&mut [0; 1]).await.unwrap(), 0);
    }
}
