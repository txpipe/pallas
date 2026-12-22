use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use serde::Deserialize;
use serde::de::DeserializeOwned;

use crate::decode::MinibfEpochParams;

const PAGE_SIZE: usize = 100;

#[derive(Deserialize)]
struct LatestEpoch {
    epoch: u64,
}

#[derive(Deserialize)]
struct TxCborEntry {
    cbor: String,
}

/// Plain HTTP/1.1 keep-alive client over `std::net::TcpStream` (no TLS deps).
pub struct HttpClient {
    addr: String,
    host_header: String,
    base_path: String,
    timeout: Duration,
    conn: Option<BufReader<TcpStream>>,
}

impl HttpClient {
    pub fn new(base_url: &str, timeout: Duration) -> Result<Self> {
        let trimmed = base_url.trim_end_matches('/');
        let rest = if let Some(r) = trimmed.strip_prefix("http://") {
            r
        } else {
            bail!("unsupported URL scheme (only http:// is supported): {base_url}");
        };
        let (authority, prefix) = match rest.find('/') {
            Some(i) => (&rest[..i], &rest[i..]),
            None => (rest, ""),
        };
        let addr = if authority.contains(':') {
            authority.to_string()
        } else {
            format!("{authority}:80")
        };
        Ok(Self {
            addr,
            host_header: authority.to_string(),
            base_path: prefix.trim_end_matches('/').to_string(),
            timeout,
            conn: None,
        })
    }

    fn connect(&mut self) -> Result<&mut BufReader<TcpStream>> {
        let mut last_err = None;
        for sock_addr in self
            .addr
            .to_socket_addrs()
            .with_context(|| format!("resolve {}", self.addr))?
        {
            match TcpStream::connect_timeout(&sock_addr, self.timeout) {
                Ok(stream) => {
                    stream.set_nodelay(true)?;
                    stream.set_read_timeout(Some(self.timeout))?;
                    stream.set_write_timeout(Some(self.timeout))?;
                    self.conn = Some(BufReader::with_capacity(64 * 1024, stream));
                    return Ok(self.conn.as_mut().expect("connection just stored"));
                }
                Err(e) => last_err = Some(e),
            }
        }
        Err(last_err
            .map(anyhow::Error::from)
            .unwrap_or_else(|| anyhow::anyhow!("no socket addresses for {}", self.addr)))
    }

    fn get_once(&mut self, path: &str) -> Result<(u16, Vec<u8>)> {
        let full_path = format!("{}{path}", self.base_path);
        let request = format!(
            "GET {full_path} HTTP/1.1\r\nHost: {}\r\nConnection: keep-alive\r\nAccept: application/json\r\n\r\n",
            self.host_header
        );

        let reader = match self.conn.as_mut() {
            Some(r) => r,
            None => self.connect()?,
        };
        reader.get_mut().write_all(request.as_bytes())?;
        reader.get_mut().flush()?;

        let mut line = String::new();
        let n = reader.read_line(&mut line)?;
        if n == 0 {
            self.conn = None;
            bail!("unexpected EOF on status line");
        }
        let status = line
            .split_whitespace()
            .nth(1)
            .and_then(|s| s.parse::<u16>().ok())
            .with_context(|| format!("invalid HTTP status line: {:?}", line.trim()))?;

        let mut content_length: Option<usize> = None;
        let mut chunked = false;
        let mut close_after = false;

        loop {
            line.clear();
            let n = reader.read_line(&mut line)?;
            if n == 0 {
                self.conn = None;
                bail!("unexpected EOF in headers");
            }
            let trimmed = line.trim_end_matches(['\r', '\n']);
            if trimmed.is_empty() {
                break;
            }
            if let Some((name, val)) = trimmed.split_once(':') {
                let name = name.trim();
                let val = val.trim();
                if name.eq_ignore_ascii_case("content-length") {
                    content_length = Some(val.parse::<usize>().context("invalid content-length")?);
                } else if name.eq_ignore_ascii_case("transfer-encoding")
                    && val.to_ascii_lowercase().contains("chunked")
                {
                    chunked = true;
                } else if name.eq_ignore_ascii_case("connection")
                    && val.eq_ignore_ascii_case("close")
                {
                    close_after = true;
                }
            }
        }

        let body = if chunked {
            read_chunked_body(reader)?
        } else if let Some(len) = content_length {
            let mut buf = vec![0u8; len];
            reader.read_exact(&mut buf)?;
            buf
        } else if status == 204 || status == 304 {
            Vec::new()
        } else {
            let mut buf = Vec::new();
            reader.read_to_end(&mut buf)?;
            close_after = true;
            buf
        };

        if close_after {
            self.conn = None;
        }
        Ok((status, body))
    }

    pub fn get_optional(&mut self, path: &str) -> Result<Option<Vec<u8>>> {
        let mut last_err = None;
        for attempt in 0..4 {
            let had_conn = self.conn.is_some();
            match self.get_once(path) {
                Ok((200..=299, body)) => return Ok(Some(body)),
                Ok((404, _)) => return Ok(None),
                Ok((status, body)) if status >= 500 && attempt < 3 => {
                    let msg = String::from_utf8_lossy(&body);
                    last_err = Some(anyhow::anyhow!("HTTP {status} for {path}: {msg}"));
                    self.conn = None;
                    thread::sleep(Duration::from_millis(50 * (attempt + 1)));
                }
                Ok((status, body)) => {
                    let msg = String::from_utf8_lossy(&body);
                    bail!("HTTP {status} for {path}: {msg}");
                }
                Err(e) => {
                    self.conn = None;
                    last_err = Some(e);
                    if attempt == 0 && had_conn {
                        continue; // transparent single reconnect on stale keep-alive
                    }
                    if attempt < 3 {
                        thread::sleep(Duration::from_millis(50 * (attempt + 1)));
                    }
                }
            }
        }
        Err(last_err.unwrap_or_else(|| anyhow::anyhow!("request failed for {path}")))
    }

    pub fn get_json<T: DeserializeOwned>(&mut self, path: &str) -> Result<Option<T>> {
        let Some(bytes) = self.get_optional(path)? else {
            return Ok(None);
        };
        let parsed = serde_json::from_slice(&bytes)
            .with_context(|| format!("decode JSON response for {path}"))?;
        Ok(Some(parsed))
    }

    pub fn get_required_json<T: DeserializeOwned>(&mut self, path: &str) -> Result<T> {
        self.get_json(path)?
            .with_context(|| format!("GET {path} returned 404"))
    }

    pub fn fetch_latest_epoch_optional(&mut self) -> Result<Option<u64>> {
        let resp: Option<LatestEpoch> = self.get_json("/epochs/latest")?;
        Ok(resp.map(|r| r.epoch))
    }

    pub fn fetch_latest_epoch(&mut self) -> Result<u64> {
        self.fetch_latest_epoch_optional()?
            .context("GET /epochs/latest returned 404")
    }

    pub fn fetch_epoch_parameters(&mut self, epoch: u64) -> Result<MinibfEpochParams> {
        self.get_required_json(&format!("/epochs/{epoch}/parameters"))
    }

    pub fn fetch_epoch_blocks(&mut self, epoch: u64) -> Result<Vec<String>> {
        let mut out = Vec::new();
        for page in 1u64.. {
            let path = format!("/epochs/{epoch}/blocks?count={PAGE_SIZE}&page={page}");
            let hashes: Vec<String> = self.get_required_json(&path)?;
            let n = hashes.len();
            out.extend(hashes);
            if n < PAGE_SIZE {
                break;
            }
        }
        Ok(out)
    }

    pub fn fetch_block_txs_cbor(&mut self, block_hash: &str) -> Result<Vec<Vec<u8>>> {
        let mut out = Vec::new();
        for page in 1u64.. {
            let path = format!("/blocks/{block_hash}/txs/cbor?count={PAGE_SIZE}&page={page}");
            let entries: Vec<TxCborEntry> = self.get_required_json(&path)?;
            let n = entries.len();
            for entry in entries {
                let bytes = hex::decode(entry.cbor.trim())
                    .with_context(|| format!("decode tx cbor hex in block {block_hash}"))?;
                out.push(bytes);
            }
            if n < PAGE_SIZE {
                break;
            }
        }
        Ok(out)
    }

    pub fn fetch_tx_cbor(&mut self, tx_hash: &str) -> Result<Option<Vec<u8>>> {
        let Some(entry): Option<TxCborEntry> = self.get_json(&format!("/txs/{tx_hash}/cbor"))?
        else {
            return Ok(None);
        };
        let bytes = hex::decode(entry.cbor.trim())
            .with_context(|| format!("decode parent tx cbor hex for {tx_hash}"))?;
        Ok(Some(bytes))
    }
}

fn read_chunked_body<R: BufRead>(reader: &mut R) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    let mut line = String::new();
    loop {
        line.clear();
        if reader.read_line(&mut line)? == 0 {
            bail!("unexpected EOF in chunk size");
        }
        let size_str = line.trim().split(';').next().unwrap_or("").trim();
        let size = usize::from_str_radix(size_str, 16)
            .with_context(|| format!("invalid chunk size: {size_str:?}"))?;
        if size == 0 {
            loop {
                line.clear();
                if reader.read_line(&mut line)? == 0 || line.trim().is_empty() {
                    break;
                }
            }
            return Ok(out);
        }
        let start = out.len();
        out.resize(start + size, 0);
        reader.read_exact(&mut out[start..start + size])?;
        line.clear();
        reader.read_line(&mut line)?;
    }
}

/// Runs `f` across `items` using up to `workers` threads, each owning one keep-alive client,
/// returning results in the same order as `items`.
pub fn fetch_parallel<T, R, F>(
    base_url: &str,
    timeout: Duration,
    workers: usize,
    items: &[T],
    f: F,
) -> Result<Vec<R>>
where
    T: Sync,
    R: Send,
    F: Fn(&mut HttpClient, &T) -> Result<R> + Sync,
{
    if items.is_empty() {
        return Ok(Vec::new());
    }
    let worker_count = workers.max(1).min(items.len());
    let next_idx = AtomicUsize::new(0);
    let results: Mutex<Vec<Option<R>>> = Mutex::new((0..items.len()).map(|_| None).collect());

    thread::scope(|s| -> Result<()> {
        let mut handles = Vec::with_capacity(worker_count);
        for _ in 0..worker_count {
            let mut client = HttpClient::new(base_url, timeout)?;
            let next_ref = &next_idx;
            let res_ref = &results;
            let f_ref = &f;
            handles.push(s.spawn(move || -> Result<()> {
                loop {
                    let idx = next_ref.fetch_add(1, Ordering::Relaxed);
                    if idx >= items.len() {
                        return Ok(());
                    }
                    let val = f_ref(&mut client, &items[idx])?;
                    res_ref.lock().expect("results lock")[idx] = Some(val);
                }
            }));
        }
        for h in handles {
            h.join().expect("http worker panicked")?;
        }
        Ok(())
    })?;

    Ok(results
        .into_inner()
        .expect("results lock")
        .into_iter()
        .map(|o| o.expect("all items populated"))
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    #[test]
    fn keep_alive_handles_content_length_chunked_and_404() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut req = String::new();
            for i in 0..3 {
                loop {
                    req.clear();
                    assert!(reader.read_line(&mut req).unwrap() > 0);
                    if req.trim().is_empty() {
                        break;
                    }
                }
                let resp = match i {
                    0 => {
                        let b = r#"{"epoch":507}"#;
                        format!(
                            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: keep-alive\r\n\r\n{b}",
                            b.len()
                        )
                    }
                    1 => "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n5;ext=1\r\nhello\r\n6\r\n world\r\n0\r\nX-Trailer: 1\r\n\r\n".to_string(),
                    _ => "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_string(),
                };
                stream.write_all(resp.as_bytes()).unwrap();
                stream.flush().unwrap();
            }
        });

        let mut client =
            HttpClient::new(&format!("http://{addr}"), Duration::from_secs(5)).unwrap();
        assert_eq!(client.fetch_latest_epoch().unwrap(), 507);
        assert_eq!(
            client.get_optional("/chunked").unwrap().unwrap(),
            b"hello world"
        );
        assert!(client.get_optional("/missing").unwrap().is_none());
        server.join().unwrap();
    }

    fn spawn_scripted_server(
        responses: Vec<(String, u16, String)>,
    ) -> (String, thread::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let handle = thread::spawn(move || {
            let mut expected = Vec::with_capacity(responses.len());
            let mut observed = Vec::with_capacity(responses.len());
            for (expected_target, status, body) in responses {
                expected.push(expected_target);
                let (mut stream, _) = listener.accept().unwrap();
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut req = String::new();
                let n = reader.read_line(&mut req).unwrap();
                let target = if n == 0 {
                    String::new()
                } else {
                    req.split_whitespace().nth(1).unwrap_or("").to_string()
                };
                observed.push(target);
                loop {
                    req.clear();
                    if reader.read_line(&mut req).unwrap() == 0 || req.trim().is_empty() {
                        break;
                    }
                }
                let reason = match status {
                    200 => "OK",
                    404 => "Not Found",
                    _ => "Error",
                };
                let resp = format!(
                    "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                stream.write_all(resp.as_bytes()).unwrap();
                stream.flush().unwrap();
            }
            assert_eq!(observed, expected, "unexpected HTTP request targets");
        });
        (format!("http://{addr}"), handle)
    }

    #[test]
    fn block_txs_cbor_errors_on_404_and_stops_on_short_page() {
        let (url, h) = spawn_scripted_server(vec![(
            format!("/blocks/blk1/txs/cbor?count={PAGE_SIZE}&page=1"),
            404,
            r#"{"error":"missing"}"#.into(),
        )]);
        let mut client = HttpClient::new(&url, Duration::from_secs(5)).unwrap();
        assert!(client.fetch_block_txs_cbor("blk1").is_err());
        h.join().unwrap();

        let full_page = serde_json::to_string(
            &(0..PAGE_SIZE)
                .map(|_| serde_json::json!({"cbor": "0102"}))
                .collect::<Vec<_>>(),
        )
        .unwrap();
        let (url, h) = spawn_scripted_server(vec![
            (
                format!("/blocks/blk2/txs/cbor?count={PAGE_SIZE}&page=1"),
                200,
                full_page.clone(),
            ),
            (
                format!("/blocks/blk2/txs/cbor?count={PAGE_SIZE}&page=2"),
                404,
                "{}".into(),
            ),
        ]);
        let mut client = HttpClient::new(&url, Duration::from_secs(5)).unwrap();
        assert!(client.fetch_block_txs_cbor("blk2").is_err());
        h.join().unwrap();

        let (url, h) = spawn_scripted_server(vec![
            (
                format!("/blocks/empty/txs/cbor?count={PAGE_SIZE}&page=1"),
                200,
                "[]".into(),
            ),
            (
                format!("/blocks/partial/txs/cbor?count={PAGE_SIZE}&page=1"),
                200,
                r#"[{"cbor":"aabb"}]"#.into(),
            ),
            (
                format!("/blocks/exact/txs/cbor?count={PAGE_SIZE}&page=1"),
                200,
                full_page,
            ),
            (
                format!("/blocks/exact/txs/cbor?count={PAGE_SIZE}&page=2"),
                200,
                "[]".into(),
            ),
        ]);
        let mut client = HttpClient::new(&url, Duration::from_secs(5)).unwrap();
        assert!(client.fetch_block_txs_cbor("empty").unwrap().is_empty());
        assert_eq!(
            client.fetch_block_txs_cbor("partial").unwrap(),
            vec![vec![0xaa, 0xbb]]
        );
        assert_eq!(
            client.fetch_block_txs_cbor("exact").unwrap().len(),
            PAGE_SIZE
        );
        h.join().unwrap();
    }

    #[test]
    fn block_txs_cbor_paginates_full_first_and_partial_second_page() {
        let page1_bytes: Vec<Vec<u8>> = (0..PAGE_SIZE)
            .map(|i| vec![0x01, u8::try_from(i).unwrap()])
            .collect();
        let page2_bytes: Vec<Vec<u8>> = (0..3)
            .map(|i| vec![0x02, u8::try_from(i).unwrap()])
            .collect();
        let page1_json = serde_json::to_string(
            &page1_bytes
                .iter()
                .map(|b| serde_json::json!({"cbor": hex::encode(b)}))
                .collect::<Vec<_>>(),
        )
        .unwrap();
        let page2_json = serde_json::to_string(
            &page2_bytes
                .iter()
                .map(|b| serde_json::json!({"cbor": hex::encode(b)}))
                .collect::<Vec<_>>(),
        )
        .unwrap();

        let (url, h) = spawn_scripted_server(vec![
            (
                format!("/blocks/multi/txs/cbor?count={PAGE_SIZE}&page=1"),
                200,
                page1_json,
            ),
            (
                format!("/blocks/multi/txs/cbor?count={PAGE_SIZE}&page=2"),
                200,
                page2_json,
            ),
        ]);
        let mut client = HttpClient::new(&url, Duration::from_secs(5)).unwrap();
        let mut expected = page1_bytes;
        expected.extend(page2_bytes);
        assert_eq!(client.fetch_block_txs_cbor("multi").unwrap(), expected);
        h.join().unwrap();
    }

    #[test]
    fn epoch_blocks_errors_on_404_and_stops_on_short_page() {
        let (url, h) = spawn_scripted_server(vec![(
            format!("/epochs/600/blocks?count={PAGE_SIZE}&page=1"),
            404,
            "{}".into(),
        )]);
        let mut client = HttpClient::new(&url, Duration::from_secs(5)).unwrap();
        assert!(client.fetch_epoch_blocks(600).is_err());
        h.join().unwrap();

        let page1_hashes: Vec<String> = (0..PAGE_SIZE).map(|i| format!("{i:064x}")).collect();
        let page2_hashes: Vec<String> = (PAGE_SIZE..PAGE_SIZE + 3)
            .map(|i| format!("{i:064x}"))
            .collect();
        let full_page = serde_json::to_string(&page1_hashes).unwrap();
        let partial_page = serde_json::to_string(&page2_hashes).unwrap();

        let (url, h) = spawn_scripted_server(vec![
            (
                format!("/epochs/600/blocks?count={PAGE_SIZE}&page=1"),
                200,
                full_page.clone(),
            ),
            (
                format!("/epochs/600/blocks?count={PAGE_SIZE}&page=2"),
                404,
                "{}".into(),
            ),
        ]);
        let mut client = HttpClient::new(&url, Duration::from_secs(5)).unwrap();
        assert!(client.fetch_epoch_blocks(600).is_err());
        h.join().unwrap();

        let (url, h) = spawn_scripted_server(vec![
            (
                format!("/epochs/600/blocks?count={PAGE_SIZE}&page=1"),
                200,
                full_page.clone(),
            ),
            (
                format!("/epochs/600/blocks?count={PAGE_SIZE}&page=2"),
                200,
                "[]".into(),
            ),
        ]);
        let mut client = HttpClient::new(&url, Duration::from_secs(5)).unwrap();
        assert_eq!(client.fetch_epoch_blocks(600).unwrap().len(), PAGE_SIZE);
        h.join().unwrap();

        let (url, h) = spawn_scripted_server(vec![
            (
                format!("/epochs/600/blocks?count={PAGE_SIZE}&page=1"),
                200,
                full_page,
            ),
            (
                format!("/epochs/600/blocks?count={PAGE_SIZE}&page=2"),
                200,
                partial_page,
            ),
        ]);
        let mut client = HttpClient::new(&url, Duration::from_secs(5)).unwrap();
        let mut expected = page1_hashes;
        expected.extend(page2_hashes);
        assert_eq!(client.fetch_epoch_blocks(600).unwrap(), expected);
        h.join().unwrap();
    }

    #[test]
    fn optional_endpoints_return_none_on_404() {
        let (url, h) = spawn_scripted_server(vec![
            ("/txs/missing/cbor".into(), 404, "{}".into()),
            ("/epochs/latest".into(), 200, r#"{"epoch":674}"#.into()),
            ("/epochs/latest".into(), 404, "{}".into()),
        ]);
        let mut client = HttpClient::new(&url, Duration::from_secs(5)).unwrap();
        assert!(client.fetch_tx_cbor("missing").unwrap().is_none());
        assert_eq!(client.fetch_latest_epoch_optional().unwrap(), Some(674));
        assert_eq!(client.fetch_latest_epoch_optional().unwrap(), None);
        h.join().unwrap();
    }
}
