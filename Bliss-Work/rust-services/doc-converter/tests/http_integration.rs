//! End-to-end HTTP tests: the real server, the real job pipeline, a stand-in for
//! LibreOffice. They run anywhere (no LibreOffice needed); the real-LibreOffice
//! checks are the parity suite (`tests/parity/`) run against the container image.
//!
//! The stand-in behaves according to marker text inside the uploaded document, so
//! each test selects behaviour through the (valid) zip it sends.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)] // test code

use std::io::Write as _;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use doc_converter::config::Config;
use doc_converter::server::{App, serve};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::oneshot;

const FAKE_SOFFICE: &str = r#"#!/bin/sh
# Stand-in for `soffice --headless --convert-to ... --outdir DIR INPUT`.
while [ $# -gt 0 ]; do
  case "$1" in
    --outdir) outdir="$2"; shift 2;;
    --convert-to) target="$2"; shift 2;;
    --infilter=*) infilter="${1#--infilter=}"; shift;;
    *) last="$1"; shift;;
  esac
done
grep -q MARK-FAIL "$last" && exit 1
grep -q MARK-SLOW "$last" && sleep 1
grep -q MARK-HANG "$last" && sleep 30
grep -q MARK-BIG "$last" && head -c 5000 /dev/zero | tr '\0' 'x' > "$outdir/in.pdf" && exit 0
case "$target" in
  csv:*)
    printf 'FIXTURE-SHEET-MARKER,2,3,5\n' > "$outdir/in-Zulu.csv"
    # Real LibreOffice takes milliseconds per sheet. The order is recovered from file mtimes
    # (then inode numbers, which only increase on the production tmpfs), so the stand-in must
    # not write two sheets inside one coarse filesystem timestamp tick.
    sleep 0.05
    printf '"second sheet, with comma"\n' > "$outdir/in-Beta.csv"
    ;;
  *) printf '%%PDF-1.7 stand-in for %s\n' "$infilter" > "$outdir/in.pdf";;
esac
"#;

struct Harness {
    addr: String,
    jobs: PathBuf,
    stop: Option<oneshot::Sender<()>>,
    task: tokio::task::JoinHandle<()>,
    _tmp: tempfile::TempDir,
}

struct Reply {
    status: u16,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

impl Reply {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }
    fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }
}

fn profile_template(root: &std::path::Path) -> PathBuf {
    let p = root.join("profile-template/user");
    std::fs::create_dir_all(&p).unwrap();
    std::fs::write(p.join("registrymodifications.xcu"), "<oor:items/>").unwrap();
    root.join("profile-template")
}

async fn start(tweak: impl FnOnce(&mut Config)) -> Harness {
    let tmp = tempfile::tempdir().unwrap();
    let soffice = tmp.path().join("fake-soffice.sh");
    std::fs::write(&soffice, FAKE_SOFFICE).unwrap();
    std::fs::set_permissions(&soffice, std::fs::Permissions::from_mode(0o755)).unwrap();
    // A freshly written executable can fail its first exec with ETXTBSY if another
    // test thread forked while the write handle was still open. Probe until the race
    // window is over; after one successful exec no writer can exist, so it cannot recur.
    for _ in 0..200 {
        match std::process::Command::new(&soffice).arg("--probe").output() {
            Err(e) if e.raw_os_error() == Some(26) => std::thread::sleep(Duration::from_millis(5)),
            _ => break,
        }
    }
    let jobs = tmp.path().join("jobs");
    std::fs::create_dir_all(&jobs).unwrap();

    let mut cfg = Config::from_lookup(|_| None).unwrap();
    cfg.soffice = soffice.display().to_string();
    cfg.jobs_root = jobs.clone();
    cfg.profile_template = profile_template(tmp.path());
    tweak(&mut cfg);

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap().to_string();
    let (stop, rx) = oneshot::channel::<()>();
    let app: Arc<App> = App::new(cfg);
    let task = tokio::spawn(async move {
        serve(listener, app, async {
            let _ = rx.await;
        })
        .await;
    });
    Harness {
        addr,
        jobs,
        stop: Some(stop),
        task,
        _tmp: tmp,
    }
}

impl Harness {
    async fn send(&self, head: &str, body: &[u8]) -> Reply {
        let mut s = TcpStream::connect(&self.addr).await.unwrap();
        s.write_all(head.as_bytes()).await.unwrap();
        let _ = s.write_all(body).await; // the server may answer and close first
        let mut raw = Vec::new();
        tokio::time::timeout(Duration::from_secs(30), s.read_to_end(&mut raw))
            .await
            .expect("response in time")
            .ok();
        parse(&raw)
    }

    async fn get(&self, path: &str) -> Reply {
        self.send(
            &format!("GET {path} HTTP/1.1\r\nHost: t\r\nConnection: close\r\n\r\n"),
            b"",
        )
        .await
    }

    async fn convert(&self, query: &str, body: &[u8]) -> Reply {
        let head = format!(
            "POST /convert{query} HTTP/1.1\r\nHost: t\r\nConnection: close\r\nContent-Length: {}\r\n\r\n",
            body.len()
        );
        self.send(&head, body).await
    }

    fn leftover_jobs(&self) -> usize {
        std::fs::read_dir(&self.jobs).unwrap().count()
    }

    /// Stop the server (waiting for it to drain) and hand back the temp dir so the
    /// caller can still inspect the jobs root.
    async fn stop(mut self) -> tempfile::TempDir {
        let _ = self.stop.take().unwrap().send(());
        tokio::time::timeout(Duration::from_secs(15), self.task)
            .await
            .expect("server stops")
            .unwrap();
        self._tmp
    }
}

fn parse(raw: &[u8]) -> Reply {
    let split = raw
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .expect("a response head");
    let head = String::from_utf8_lossy(&raw[..split]).into_owned();
    let mut lines = head.lines();
    let status = lines
        .next()
        .unwrap()
        .split_whitespace()
        .nth(1)
        .unwrap()
        .parse()
        .unwrap();
    let headers = lines
        .filter_map(|l| l.split_once(": "))
        .map(|(n, v)| (n.to_owned(), v.to_owned()))
        .collect();
    Reply {
        status,
        headers,
        body: raw[split + 4..].to_vec(),
    }
}

/// A valid zip (stored, so the marker is visible to the stand-in) containing `marker`.
fn zip_doc(marker: &str) -> Vec<u8> {
    let mut buf = std::io::Cursor::new(Vec::new());
    {
        let mut w = zip::ZipWriter::new(&mut buf);
        w.start_file(
            "word/document.xml",
            zip::write::SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Stored),
        )
        .unwrap();
        w.write_all(format!("<doc>{marker}</doc>").as_bytes())
            .unwrap();
        w.finish().unwrap();
    }
    buf.into_inner()
}

fn code(r: &Reply) -> String {
    let v: serde_json::Value = serde_json::from_slice(&r.body).expect("json error body");
    v["code"].as_str().unwrap().to_owned()
}

#[tokio::test]
async fn healthz_and_unknown_paths() {
    let h = start(|_| {}).await;
    let r = h.get("/healthz").await;
    assert_eq!((r.status, r.text()), (200, "ok".to_owned()));
    assert_eq!(r.header("content-type"), Some("text/plain"));
    assert_eq!(r.header("x-content-type-options"), Some("nosniff"));
    assert_eq!(h.get("/healthz?x=1").await.status, 200);
    assert_eq!(
        h.get("/healthz;p=1").await.status,
        200,
        "urlparse drops ;params"
    );
    for p in ["/healthz/", "/nope", "/", "//healthz"] {
        let r = h.get(p).await;
        assert_eq!((r.status, code(&r).as_str()), (415, "unsupported"), "{p}");
        assert_eq!(
            r.text(),
            r#"{"code": "unsupported"}"#,
            "legacy json.dumps spacing"
        );
    }
    h.stop().await;
}

#[tokio::test]
async fn unimplemented_methods_get_the_http_server_error_page() {
    let h = start(|_| {}).await;
    let r = h.send("PUT /convert?kind=docx HTTP/1.1\r\nHost: t\r\nConnection: close\r\nContent-Length: 0\r\n\r\n", b"").await;
    assert_eq!(r.status, 501);
    assert_eq!(r.header("content-type"), Some("text/html;charset=utf-8"));
    assert!(r.text().contains("Unsupported method ('PUT')."));
    h.stop().await;
}

#[tokio::test]
async fn word_document_becomes_a_pdf_and_the_workspace_is_wiped() {
    let h = start(|_| {}).await;
    let r = h.convert("?kind=docx", &zip_doc("hello")).await;
    assert_eq!(r.status, 200, "{}", r.text());
    assert_eq!(r.header("content-type"), Some("application/pdf"));
    assert_eq!(r.header("x-preview-kind"), Some("pdf"));
    assert!(
        r.header("x-preview-duration-ms")
            .unwrap()
            .parse::<u64>()
            .is_ok()
    );
    assert_eq!(
        r.header("content-length")
            .unwrap()
            .parse::<usize>()
            .unwrap(),
        r.body.len()
    );
    assert!(
        r.body
            .starts_with(b"%PDF-1.7 stand-in for MS Word 2007 XML"),
        "pinned import filter reaches soffice: {}",
        r.text()
    );
    assert!(r.header("content-disposition").is_none());
    assert_eq!(
        h.leftover_jobs(),
        0,
        "input and intermediates must be gone before the reply"
    );
    h.stop().await;
}

#[tokio::test]
async fn spreadsheet_becomes_sheets_json_in_write_order() {
    let h = start(|_| {}).await;
    let r = h.convert("?kind=xlsx", &zip_doc("x")).await;
    assert_eq!(r.status, 200, "{}", r.text());
    assert_eq!(
        (r.header("x-preview-kind"), r.header("content-type")),
        (Some("sheets"), Some("application/json"))
    );
    assert_eq!(
        r.text(),
        r#"{"sheets": [{"name": "Zulu", "csv": "FIXTURE-SHEET-MARKER,2,3,5\n", "totalRows": 1, "truncated": false}, {"name": "Beta", "csv": "\"second sheet, with comma\"\n", "totalRows": 1, "truncated": false}], "moreSheets": false}"#
    );
    h.stop().await;
}

#[tokio::test]
async fn validation_failures_use_the_closed_codes() {
    let h = start(|_| {}).await;
    let zip = zip_doc("x");
    let cases: Vec<(&str, Vec<u8>, u16, &str)> = vec![
        ("", zip.clone(), 415, "unsupported"),
        ("?kind=rtf", zip.clone(), 415, "unsupported"),
        ("?kind=DOCX", zip.clone(), 415, "unsupported"),
        (
            "?kind=docx",
            b"MZ\x90\x00 an executable".to_vec(),
            415,
            "unsupported",
        ),
        ("?kind=doc", zip.clone(), 415, "unsupported"), // ZIP under an OLE kind
        (
            "?kind=docx",
            b"PK\x03\x04 not really a zip".to_vec(),
            422,
            "unconvertible",
        ),
        ("?kind=docx", zip_doc("MARK-FAIL"), 422, "unconvertible"), // soffice exits non-zero
    ];
    for (q, body, status, c) in cases {
        let r = h.convert(q, &body).await;
        assert_eq!(
            (r.status, code(&r).as_str()),
            (status, c),
            "kind query {q:?}"
        );
        assert_eq!(r.header("connection"), Some("close"));
    }
    assert_eq!(h.leftover_jobs(), 0);
    h.stop().await;
}

#[tokio::test]
async fn content_length_rules() {
    let h = start(|c| c.max_input_bytes = 1000).await;
    let post = |extra: &str| {
        format!("POST /convert?kind=docx HTTP/1.1\r\nHost: t\r\nConnection: close\r\n{extra}\r\n")
    };
    let r = h.send(&post(""), b"").await;
    assert_eq!(
        (r.status, code(&r).as_str()),
        (415, "unsupported"),
        "missing"
    );
    let r = h.send(&post("Content-Length: 0\r\n"), b"").await;
    assert_eq!((r.status, code(&r).as_str()), (415, "unsupported"), "zero");
    let r = h.send(&post("Content-Length: 1001\r\n"), b"").await;
    assert_eq!(
        (r.status, code(&r).as_str()),
        (413, "too_large"),
        "over the cap, refused without reading the body"
    );
    h.stop().await;
}

#[tokio::test]
async fn a_full_converter_answers_busy_immediately_while_one_job_still_succeeds() {
    let h = start(|c| c.concurrency = 1).await;
    let (slow, quick) = (zip_doc("MARK-SLOW"), zip_doc("fast"));
    let first = h.convert("?kind=docx", &slow);
    let second = async {
        tokio::time::sleep(Duration::from_millis(300)).await; // while the first is sleeping
        h.convert("?kind=docx", &quick).await
    };
    let (a, b) = tokio::join!(first, second);
    assert_eq!(a.status, 200);
    assert_eq!((b.status, code(&b).as_str()), (503, "busy"));
    let m = h.get("/metrics").await.text();
    assert!(
        m.contains(r#"doc_converter_requests_total{kind="docx",result="busy"} 1"#),
        "{m}"
    );
    assert!(
        m.contains(r#"doc_converter_requests_total{kind="docx",result="ok"} 1"#),
        "{m}"
    );
    assert!(m.contains("doc_converter_jobs_in_progress 0"));
    h.stop().await;
}

#[tokio::test]
async fn output_cap_and_timeout_are_enforced() {
    let h = start(|c| c.max_output_bytes = 1000).await;
    let r = h.convert("?kind=docx", &zip_doc("MARK-BIG")).await;
    assert_eq!((r.status, code(&r).as_str()), (422, "limit"));
    assert!(!r.text().contains("xxxxx"), "nothing partial is returned");
    h.stop().await;

    let h = start(|c| c.timeout_seconds = 1).await;
    let t = std::time::Instant::now();
    let r = h.convert("?kind=docx", &zip_doc("MARK-HANG")).await;
    assert_eq!((r.status, code(&r).as_str()), (422, "timeout"));
    assert!(
        t.elapsed() < Duration::from_secs(10),
        "the hung job is killed at the budget, not left to run"
    );
    assert_eq!(h.leftover_jobs(), 0);
    h.stop().await;
}

#[tokio::test]
async fn an_upload_cut_short_is_unconvertible_and_leaves_nothing_behind() {
    let h = start(|_| {}).await;
    {
        let mut s = TcpStream::connect(&h.addr).await.unwrap();
        s.write_all(b"POST /convert?kind=docx HTTP/1.1\r\nHost: t\r\nContent-Length: 5000\r\n\r\nPK\x03\x04partial").await.unwrap();
        // dropped: the client goes away mid-body
    }
    // The job finishes on its own task; wait for it to be accounted for.
    for _ in 0..50 {
        let m = h.get("/metrics").await.text();
        if m.contains(r#"result="unconvertible"} 1"#) {
            assert!(m.contains("doc_converter_jobs_in_progress 0"));
            assert_eq!(h.leftover_jobs(), 0);
            h.stop().await;
            return;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("the aborted upload was never accounted for");
}

#[tokio::test]
async fn shutdown_lets_an_inflight_conversion_finish() {
    let h = start(|_| {}).await;
    let addr = h.addr.clone();
    let slow = tokio::spawn(async move {
        let body = zip_doc("MARK-SLOW");
        let mut s = TcpStream::connect(&addr).await.unwrap();
        s.write_all(format!("POST /convert?kind=docx HTTP/1.1\r\nHost: t\r\nConnection: close\r\nContent-Length: {}\r\n\r\n", body.len()).as_bytes()).await.unwrap();
        s.write_all(&body).await.unwrap();
        let mut raw = Vec::new();
        s.read_to_end(&mut raw).await.unwrap();
        parse(&raw).status
    });
    tokio::time::sleep(Duration::from_millis(300)).await; // the job is now sleeping inside the stand-in
    let jobs = h.jobs.clone();
    let _keep = h.stop().await; // returns only once the in-flight conversion has finished and been wiped
    assert_eq!(
        slow.await.unwrap(),
        200,
        "the in-flight request was answered, not dropped"
    );
    assert_eq!(
        std::fs::read_dir(jobs).unwrap().count(),
        0,
        "the workspace was wiped before exit"
    );
}
