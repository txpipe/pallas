use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};

const BIN: &str = env!("CARGO_BIN_EXE_conway-replay");
const CONWAY1_TX: &str = include_str!("../../../test_data/conway1.tx");

static NEXT_DIR_ID: AtomicU64 = AtomicU64::new(0);

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(label: &str) -> Self {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock after epoch")
            .as_nanos();
        let id = NEXT_DIR_ID.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "conway-replay-it-{label}-{}-{nanos}-{id}",
            std::process::id()
        ));
        fs::create_dir_all(&path).expect("create temp dir");
        Self { path }
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

#[derive(Default)]
struct MockState {
    latest_epoch: u64,
    epoch_blocks: HashMap<u64, Vec<String>>,
    block_txs: HashMap<String, Vec<String>>,
    missing_blocks: HashSet<String>,
    fail_blocks: HashSet<String>,
    requests: Vec<String>,
}

struct MockServer {
    addr: String,
    state: Arc<Mutex<MockState>>,
    stop: Arc<AtomicBool>,
    handle: Option<thread::JoinHandle<()>>,
}

impl MockServer {
    fn start(initial: MockState) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind mock server");
        let addr = listener.local_addr().expect("local addr").to_string();
        let state = Arc::new(Mutex::new(initial));
        let stop = Arc::new(AtomicBool::new(false));
        let state_bg = Arc::clone(&state);
        let stop_bg = Arc::clone(&stop);

        let handle = thread::spawn(move || {
            for incoming in listener.incoming() {
                if stop_bg.load(Ordering::Relaxed) {
                    break;
                }
                let Ok(stream) = incoming else {
                    continue;
                };
                let state_conn = Arc::clone(&state_bg);
                thread::spawn(move || handle_connection(stream, state_conn));
            }
        });

        Self {
            addr,
            state,
            stop,
            handle: Some(handle),
        }
    }

    fn url(&self) -> String {
        format!("http://{}", self.addr)
    }
}

impl Drop for MockServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        let _ = TcpStream::connect(&self.addr);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

fn handle_connection(mut stream: TcpStream, state: Arc<Mutex<MockState>>) {
    let Ok(reader_stream) = stream.try_clone() else {
        return;
    };
    let mut reader = BufReader::new(reader_stream);
    let mut line = String::new();

    let Ok(n) = reader.read_line(&mut line) else {
        return;
    };
    if n == 0 {
        return;
    }
    let target = line.split_whitespace().nth(1).unwrap_or("/").to_string();
    loop {
        line.clear();
        let Ok(n) = reader.read_line(&mut line) else {
            return;
        };
        if n == 0 || line.trim().is_empty() {
            break;
        }
    }

    let (status, reason, body) = route_request(&target, &state);
    let resp = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    if stream.write_all(resp.as_bytes()).is_err() {
        return;
    }
    let _ = stream.flush();
}

fn parse_query_page(query: &str) -> usize {
    query
        .split('&')
        .find_map(|kv| kv.strip_prefix("page="))
        .and_then(|v| v.parse::<usize>().ok())
        .unwrap_or(1)
}

fn parse_query_count(query: &str) -> usize {
    query
        .split('&')
        .find_map(|kv| kv.strip_prefix("count="))
        .and_then(|v| v.parse::<usize>().ok())
        .unwrap_or(100)
}

fn paginate<T: Clone>(items: &[T], page: usize, count: usize) -> Vec<T> {
    let start = page.saturating_sub(1).saturating_mul(count);
    if start >= items.len() {
        return Vec::new();
    }
    let end = start.saturating_add(count).min(items.len());
    items[start..end].to_vec()
}

fn route_request(target: &str, state: &Arc<Mutex<MockState>>) -> (u16, &'static str, String) {
    let (path, query) = match target.split_once('?') {
        Some((p, q)) => (p, q),
        None => (target, ""),
    };
    let page = parse_query_page(query);
    let count = parse_query_count(query);

    let mut st = state.lock().expect("mock state lock");
    st.requests.push(path.to_string());

    if path == "/epochs/latest" {
        return (200, "OK", json!({ "epoch": st.latest_epoch }).to_string());
    }

    if let Some(rest) = path.strip_prefix("/epochs/") {
        if let Some(epoch_str) = rest.strip_suffix("/parameters") {
            if epoch_str.parse::<u64>().is_ok() {
                let body = json!({
                    "protocol_major_ver": 11,
                    "protocol_minor_ver": 0,
                    "cost_models_raw": {
                        "PlutusV1": null,
                        "PlutusV2": null,
                        "PlutusV3": null
                    }
                });
                return (200, "OK", body.to_string());
            }
        } else if let Some(epoch_str) = rest.strip_suffix("/blocks")
            && let Ok(epoch) = epoch_str.parse::<u64>()
        {
            let blocks = st.epoch_blocks.get(&epoch).cloned().unwrap_or_default();
            let slice = paginate(&blocks, page, count);
            return (200, "OK", serde_json::to_string(&slice).unwrap());
        }
    }

    if let Some(rest) = path.strip_prefix("/blocks/")
        && let Some(hash) = rest.strip_suffix("/txs/cbor")
    {
        if st.missing_blocks.contains(hash) {
            return (
                404,
                "Not Found",
                json!({ "error": "not indexed" }).to_string(),
            );
        }
        if st.fail_blocks.contains(hash) {
            return (
                503,
                "Service Unavailable",
                json!({ "error": "fixture epoch fetch failure" }).to_string(),
            );
        }
        let txs = st.block_txs.get(hash).cloned().unwrap_or_default();
        let slice: Vec<Value> = paginate(&txs, page, count)
            .into_iter()
            .map(|cbor| json!({ "cbor": cbor }))
            .collect();
        return (200, "OK", serde_json::to_string(&slice).unwrap());
    }

    (404, "Not Found", json!({}).to_string())
}

fn read_json(path: &PathBuf) -> Value {
    let raw = fs::read_to_string(path).expect("read json file");
    serde_json::from_str(&raw).expect("parse json file")
}

fn read_jsonl(path: &PathBuf) -> Vec<Value> {
    fs::read_to_string(path)
        .expect("read jsonl file")
        .lines()
        .map(|l| serde_json::from_str(l).expect("parse jsonl line"))
        .collect()
}

fn epoch_ids(summary: &Value) -> Vec<u64> {
    summary["epochs"]
        .as_array()
        .expect("epochs array")
        .iter()
        .map(|e| e["epoch"].as_u64().expect("epoch number"))
        .collect()
}

fn block_hash(n: usize) -> String {
    format!("{n:064x}")
}

#[test]
fn listed_block_404_fails_without_checkpointing() {
    let dir = TempDir::new("missing-block");
    let out = dir.path.join("summary.json");
    let cp = dir.path.join("checkpoint.json");
    let blk = block_hash(1);

    let mut state = MockState {
        latest_epoch: 601,
        ..MockState::default()
    };
    state.epoch_blocks.insert(600, vec![blk.clone()]);
    state.missing_blocks.insert(blk);
    let server = MockServer::start(state);

    let status = Command::new(BIN)
        .args([
            "--minibf-url",
            &server.url(),
            "--start-epoch",
            "600",
            "--end-epoch",
            "600",
            "--http-workers",
            "1",
            "--out",
            out.to_str().unwrap(),
            "--checkpoint",
            cp.to_str().unwrap(),
        ])
        .status()
        .expect("run conway-replay");

    assert!(
        !status.success(),
        "expected non-zero exit on listed block 404"
    );
    assert!(
        !out.exists(),
        "summary must not be written on acquisition failure"
    );
    assert!(
        !cp.exists(),
        "checkpoint must not be written on acquisition failure"
    );
}

#[test]
fn interrupted_epoch_resume_does_not_duplicate_mismatches() {
    let tx_hex = CONWAY1_TX.trim().to_string();

    // Multi-epoch case: epoch 599 committed, epoch 600 fails after first 500-block batch.
    {
        let dir = TempDir::new("interrupt-multi");
        let out = dir.path.join("summary.json");
        let cp = dir.path.join("checkpoint.json");
        let log = dir.path.join("mismatches.jsonl");

        let blk599 = block_hash(9999);
        let blocks600: Vec<String> = (0..501).map(block_hash).collect();
        let last_blk = blocks600.last().unwrap().clone();

        let mut state = MockState {
            latest_epoch: 601,
            ..MockState::default()
        };
        state.epoch_blocks.insert(599, vec![blk599.clone()]);
        state.block_txs.insert(blk599, vec![tx_hex.clone()]);
        state.epoch_blocks.insert(600, blocks600.clone());
        state
            .block_txs
            .insert(blocks600[0].clone(), vec![tx_hex.clone()]);
        state.fail_blocks.insert(last_blk.clone());
        let server = MockServer::start(state);

        let args = [
            "--minibf-url",
            &server.url(),
            "--start-epoch",
            "599",
            "--end-epoch",
            "600",
            "--http-workers",
            "8",
            "--out",
            out.to_str().unwrap(),
            "--checkpoint",
            cp.to_str().unwrap(),
            "--mismatches",
            log.to_str().unwrap(),
        ];

        let first = Command::new(BIN).args(args).status().expect("run 1");
        assert!(!first.success());
        let cp_after_fail = read_json(&cp);
        assert_eq!(cp_after_fail["last_completed_epoch"].as_u64(), Some(599));
        let rows_before = read_jsonl(&log);
        assert_eq!(rows_before.len(), 2);

        server.state.lock().unwrap().fail_blocks.remove(&last_blk);

        let second = Command::new(BIN)
            .args(args)
            .arg("--resume")
            .status()
            .expect("run 2");
        assert!(second.success());

        let summary = read_json(&out);
        assert_eq!(epoch_ids(&summary), vec![599, 600]);
        assert_eq!(summary["totals"]["script_txs"].as_u64(), Some(2));
        let rows_after = read_jsonl(&log);
        assert_eq!(rows_after.len(), 2);
        assert_eq!(rows_after[0]["epoch"].as_u64(), Some(599));
        assert_eq!(rows_after[1]["epoch"].as_u64(), Some(600));
        let cp_after = read_json(&cp);
        assert_eq!(
            cp_after["mismatches_bytes"].as_u64(),
            Some(fs::metadata(&log).unwrap().len())
        );
    }

    // Synthetic empty checkpoint without mismatches_bytes field.
    {
        let dir = TempDir::new("interrupt-empty-cp");
        let out = dir.path.join("summary.json");
        let cp = dir.path.join("checkpoint.json");
        let log = dir.path.join("mismatches.jsonl");

        let blocks600: Vec<String> = (0..501).map(block_hash).collect();
        let last_blk = blocks600.last().unwrap().clone();

        let mut state = MockState {
            latest_epoch: 601,
            ..MockState::default()
        };
        state.epoch_blocks.insert(600, blocks600.clone());
        state.block_txs.insert(blocks600[0].clone(), vec![tx_hex]);
        state.fail_blocks.insert(last_blk.clone());
        let server = MockServer::start(state);

        fs::write(
            &cp,
            serde_json::to_vec(&json!({
                "start_epoch": 600,
                "last_completed_epoch": 599,
                "epochs": []
            }))
            .unwrap(),
        )
        .unwrap();

        let args = [
            "--minibf-url",
            &server.url(),
            "--start-epoch",
            "600",
            "--end-epoch",
            "600",
            "--http-workers",
            "8",
            "--out",
            out.to_str().unwrap(),
            "--checkpoint",
            cp.to_str().unwrap(),
            "--mismatches",
            log.to_str().unwrap(),
            "--resume",
        ];

        let first = Command::new(BIN).args(args).status().expect("run 1");
        assert!(!first.success());
        assert_eq!(read_jsonl(&log).len(), 1);
        assert_eq!(read_json(&cp)["last_completed_epoch"].as_u64(), Some(599));

        server.state.lock().unwrap().fail_blocks.remove(&last_blk);

        let second = Command::new(BIN).args(args).status().expect("run 2");
        assert!(second.success());
        let summary = read_json(&out);
        assert_eq!(summary["totals"]["script_txs"].as_u64(), Some(1));
        assert_eq!(read_jsonl(&log).len(), 1);
    }
}

#[test]
fn open_latest_epoch_reprocesses_when_endpoint_grows_between_runs() {
    let dir = TempDir::new("open-epoch");
    let out = dir.path.join("summary.json");
    let cp = dir.path.join("checkpoint.json");
    let log = dir.path.join("mismatches.jsonl");
    let tx_hex = CONWAY1_TX.trim().to_string();

    let blk1 = block_hash(1);
    let blk2 = block_hash(2);
    let blk3 = block_hash(3);

    let mut state = MockState {
        latest_epoch: 600,
        ..MockState::default()
    };
    state.epoch_blocks.insert(600, vec![blk1.clone()]);
    state.block_txs.insert(blk1, vec![tx_hex]);
    let server = MockServer::start(state);

    let base_args = [
        "--minibf-url",
        &server.url(),
        "--start-epoch",
        "600",
        "--http-workers",
        "1",
        "--out",
        out.to_str().unwrap(),
        "--checkpoint",
        cp.to_str().unwrap(),
        "--mismatches",
        log.to_str().unwrap(),
    ];

    // Run 1: epoch 600 is open with 1 block.
    let r1 = Command::new(BIN).args(base_args).status().expect("run 1");
    assert!(r1.success());
    let s1 = read_json(&out);
    assert_eq!(epoch_ids(&s1), vec![600]);
    assert_eq!(s1["totals"]["blocks"].as_u64(), Some(1));
    assert_eq!(s1["totals"]["script_txs"].as_u64(), Some(1));
    assert_eq!(read_jsonl(&log).len(), 1);
    let cp1 = read_json(&cp);
    assert!(cp1["last_completed_epoch"].is_null());
    assert!(cp1["epochs"].as_array().unwrap().is_empty());

    // Grow epoch 600 while it remains latest.
    {
        let mut st = server.state.lock().unwrap();
        st.epoch_blocks.get_mut(&600).unwrap().push(blk2);
        st.requests.clear();
    }

    // Run 2: resume reprocesses open epoch 600 without duplicating entries or logs.
    let r2 = Command::new(BIN)
        .args(base_args)
        .arg("--resume")
        .status()
        .expect("run 2");
    assert!(r2.success());
    assert!(
        server
            .state
            .lock()
            .unwrap()
            .requests
            .iter()
            .any(|p| p == "/epochs/600/blocks"),
        "resume must re-fetch blocks for an open epoch"
    );
    let s2 = read_json(&out);
    assert_eq!(epoch_ids(&s2), vec![600]);
    assert_eq!(s2["totals"]["blocks"].as_u64(), Some(2));
    assert_eq!(s2["totals"]["script_txs"].as_u64(), Some(1));
    assert_eq!(read_jsonl(&log).len(), 1);

    // Advance latest epoch to 601 with 1 empty block.
    {
        let mut st = server.state.lock().unwrap();
        st.latest_epoch = 601;
        st.epoch_blocks.insert(601, vec![blk3]);
    }

    // Run 3: epoch 600 is now closed and finalized in checkpoint; 601 remains open.
    let r3 = Command::new(BIN)
        .args(base_args)
        .arg("--resume")
        .status()
        .expect("run 3");
    assert!(r3.success());
    let cp3 = read_json(&cp);
    assert_eq!(cp3["last_completed_epoch"].as_u64(), Some(600));
    assert_eq!(epoch_ids(&cp3), vec![600]);
    let s3 = read_json(&out);
    assert_eq!(epoch_ids(&s3), vec![600, 601]);
    assert_eq!(s3["totals"]["blocks"].as_u64(), Some(3));
    assert_eq!(s3["totals"]["script_txs"].as_u64(), Some(1));
    assert_eq!(read_jsonl(&log).len(), 1);
}

#[test]
fn explicit_end_open_epoch_reprocesses_when_endpoint_grows_between_runs() {
    let dir = TempDir::new("explicit-end-open-epoch");
    let out = dir.path.join("summary.json");
    let cp = dir.path.join("checkpoint.json");
    let log = dir.path.join("mismatches.jsonl");
    let tx_hex = CONWAY1_TX.trim().to_string();

    let blk1 = block_hash(1);
    let blk2 = block_hash(2);
    let blk3 = block_hash(3);

    let mut state = MockState {
        latest_epoch: 600,
        ..MockState::default()
    };
    state.epoch_blocks.insert(600, vec![blk1.clone()]);
    state.block_txs.insert(blk1, vec![tx_hex]);
    let server = MockServer::start(state);

    let base_args = [
        "--minibf-url",
        &server.url(),
        "--start-epoch",
        "600",
        "--end-epoch",
        "600",
        "--http-workers",
        "1",
        "--out",
        out.to_str().unwrap(),
        "--checkpoint",
        cp.to_str().unwrap(),
        "--mismatches",
        log.to_str().unwrap(),
    ];

    // Run 1: explicit --end-epoch 600 while epoch 600 is still open with 1 block.
    let r1 = Command::new(BIN).args(base_args).status().expect("run 1");
    assert!(r1.success());
    let s1 = read_json(&out);
    assert_eq!(s1["end_epoch"].as_u64(), Some(600));
    assert_eq!(epoch_ids(&s1), vec![600]);
    assert_eq!(s1["totals"]["blocks"].as_u64(), Some(1));
    assert_eq!(s1["totals"]["script_txs"].as_u64(), Some(1));
    assert_eq!(read_jsonl(&log).len(), 1);
    let cp1 = read_json(&cp);
    assert!(cp1["last_completed_epoch"].is_null());
    assert!(cp1["epochs"].as_array().unwrap().is_empty());
    assert_eq!(cp1["mismatches_bytes"].as_u64(), Some(0));

    // Grow epoch 600 while it remains latest.
    {
        let mut st = server.state.lock().unwrap();
        st.epoch_blocks.get_mut(&600).unwrap().push(blk2);
        st.requests.clear();
    }

    // Run 2: resume with explicit --end-epoch 600 reprocesses open epoch 600.
    let r2 = Command::new(BIN)
        .args(base_args)
        .arg("--resume")
        .status()
        .expect("run 2");
    assert!(r2.success());
    {
        let st = server.state.lock().unwrap();
        assert!(
            st.requests.iter().any(|p| p == "/epochs/latest"),
            "explicit-end resume must query /epochs/latest"
        );
        assert!(
            st.requests.iter().any(|p| p == "/epochs/600/blocks"),
            "explicit-end resume must re-fetch blocks for an open epoch"
        );
    }
    let s2 = read_json(&out);
    assert_eq!(s2["end_epoch"].as_u64(), Some(600));
    assert_eq!(epoch_ids(&s2), vec![600]);
    assert_eq!(s2["totals"]["blocks"].as_u64(), Some(2));
    assert_eq!(s2["totals"]["script_txs"].as_u64(), Some(1));
    assert_eq!(read_jsonl(&log).len(), 1);
    let cp2 = read_json(&cp);
    assert!(cp2["last_completed_epoch"].is_null());
    assert!(cp2["epochs"].as_array().unwrap().is_empty());
    assert_eq!(cp2["mismatches_bytes"].as_u64(), Some(0));

    // Advance latest epoch to 601 with 1 empty block.
    {
        let mut st = server.state.lock().unwrap();
        st.latest_epoch = 601;
        st.epoch_blocks.insert(601, vec![blk3]);
        st.requests.clear();
    }

    // Run 3: epoch 600 is now closed and finalized; 601 is excluded by explicit --end-epoch 600.
    let r3 = Command::new(BIN)
        .args(base_args)
        .arg("--resume")
        .status()
        .expect("run 3");
    assert!(r3.success());
    let cp3 = read_json(&cp);
    assert_eq!(cp3["last_completed_epoch"].as_u64(), Some(600));
    assert_eq!(epoch_ids(&cp3), vec![600]);
    assert_eq!(
        cp3["mismatches_bytes"].as_u64(),
        Some(fs::metadata(&log).unwrap().len())
    );
    let s3 = read_json(&out);
    assert_eq!(s3["end_epoch"].as_u64(), Some(600));
    assert_eq!(epoch_ids(&s3), vec![600]);
    assert_eq!(s3["totals"]["blocks"].as_u64(), Some(2));
    assert_eq!(s3["totals"]["script_txs"].as_u64(), Some(1));
    assert_eq!(read_jsonl(&log).len(), 1);

    // Run 4: resume after closure must not refetch epoch 600 blocks.
    server.state.lock().unwrap().requests.clear();
    let r4 = Command::new(BIN)
        .args(base_args)
        .arg("--resume")
        .status()
        .expect("run 4");
    assert!(r4.success());
    assert!(
        !server
            .state
            .lock()
            .unwrap()
            .requests
            .iter()
            .any(|p| p == "/epochs/600/blocks"),
        "closed epoch must not be re-fetched on resume"
    );
    let s4 = read_json(&out);
    assert_eq!(epoch_ids(&s4), vec![600]);
    assert_eq!(s4["totals"]["blocks"].as_u64(), Some(2));
    assert_eq!(s4["totals"]["script_txs"].as_u64(), Some(1));
    assert_eq!(read_jsonl(&log).len(), 1);
}

#[test]
fn resume_rejects_end_epoch_before_completed_checkpoint() {
    let dir = TempDir::new("shorter-range");
    let out = dir.path.join("summary.json");
    let cp = dir.path.join("checkpoint.json");
    let log = dir.path.join("mismatches.jsonl");

    let sample_epoch = |epoch: u64| {
        json!({
            "epoch": epoch,
            "protocol_major": 11,
            "protocol_minor": 0,
            "source": "minibf",
            "stats": {
                "blocks": 1,
                "txs": 0,
                "script_txs": 0,
                "valid_script_txs": 0,
                "invalid_script_txs": 0,
                "valid_ok": 0,
                "valid_over_budget": 0,
                "valid_script_fail": 0,
                "valid_eval_err": 0,
                "invalid_rejected": 0,
                "invalid_accepted": 0,
                "missing_utxo_txs": 0,
                "missing_utxo_refs": 0,
                "panics": 0,
                "redeemers_total": 0,
                "budget_exact": 0,
                "budget_under": 0,
                "budget_over": 0,
                "redeemers_by_language": {},
                "redeemers_by_tag": {},
                "failures_by_cause": {}
            },
            "timings": {
                "params_secs": 0.0,
                "block_read_secs": 0.0,
                "parent_fetch_secs": 0.0,
                "eval_secs": 0.0,
                "total_secs": 0.0
            }
        })
    };

    fs::write(
        &cp,
        serde_json::to_vec(&json!({
            "start_epoch": 600,
            "last_completed_epoch": 601,
            "mismatches_bytes": 0,
            "epochs": [sample_epoch(600), sample_epoch(601)]
        }))
        .unwrap(),
    )
    .unwrap();
    let sentinel = "sentinel-keep-me\n";
    fs::write(&log, sentinel).unwrap();

    let server = MockServer::start(MockState {
        latest_epoch: 602,
        ..MockState::default()
    });

    let status = Command::new(BIN)
        .args([
            "--minibf-url",
            &server.url(),
            "--start-epoch",
            "600",
            "--end-epoch",
            "600",
            "--http-workers",
            "1",
            "--out",
            out.to_str().unwrap(),
            "--checkpoint",
            cp.to_str().unwrap(),
            "--mismatches",
            log.to_str().unwrap(),
            "--resume",
        ])
        .status()
        .expect("run conway-replay");

    assert!(
        !status.success(),
        "expected non-zero exit for shorter range"
    );
    assert!(
        !out.exists(),
        "summary must not be written when range is invalid"
    );
    assert_eq!(
        fs::read_to_string(&log).unwrap(),
        sentinel,
        "mismatches file must remain untouched when validation fails"
    );
}
