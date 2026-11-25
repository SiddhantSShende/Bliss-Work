//! Does the real client (rdkafka 0.38 / librdkafka 2.12.1 with the bundled OpenSSL) enforce a TLS 1.2 floor, given that
//! librdkafka has no protocol-floor property? Loopback only: an `openssl s_server` on 127.0.0.1 is pinned to ONE protocol
//! version and our own `SecurityConfig` drives the client. Needs the `openssl` CLI, so it is `#[ignore]`d:
//!
//!     cargo test -p bliss-kafka --test tls_floor -- --ignored --nocapture
//!
//! The s_server is not a Kafka broker: a successful TLS handshake is followed by a Kafka-level failure, which is exactly the
//! distinction the assertions use (librdkafka logs the negotiated protocol only after a good handshake).

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use bliss_config::Env;
use bliss_kafka::security::SecurityConfig;
use rdkafka::ClientConfig;
use rdkafka::client::ClientContext;
use rdkafka::config::RDKafkaLogLevel;
use rdkafka::consumer::{BaseConsumer, Consumer, ConsumerContext};

#[derive(Clone, Default)]
struct Logs(Arc<Mutex<Vec<String>>>);

impl ClientContext for Logs {
    fn log(&self, _level: RDKafkaLogLevel, fac: &str, message: &str) {
        if let Ok(mut g) = self.0.lock() {
            g.push(format!("{fac}: {message}"));
        }
    }
}
impl ConsumerContext for Logs {}

struct Server(Child);
impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0")
        .expect("bind")
        .local_addr()
        .expect("addr")
        .port()
}

fn cert(dir: &Path, san: &str) -> (PathBuf, PathBuf) {
    let (c, k) = (dir.join("cert.pem"), dir.join("key.pem"));
    let status = Command::new("openssl")
        .args([
            "req",
            "-x509",
            "-newkey",
            "rsa:2048",
            "-nodes",
            "-days",
            "2",
            "-subj",
            "/CN=localhost",
        ])
        .args(["-addext", &format!("subjectAltName={san}")])
        .arg("-keyout")
        .arg(&k)
        .arg("-out")
        .arg(&c)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .expect("openssl req");
    assert!(status.success());
    (c, k)
}

fn serve(cert: &Path, key: &Path, port: u16, only: &str) -> Server {
    let child = Command::new("openssl")
        .arg("s_server")
        .args(["-accept", &format!("127.0.0.1:{port}")])
        .arg("-cert")
        .arg(cert)
        .arg("-key")
        .arg(key)
        .arg(only)
        // Let the SERVER speak legacy versions at all; the CLIENT's policy is what is under test.
        .args(["-cipher", "ALL:@SECLEVEL=0"])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("openssl s_server");
    std::thread::sleep(Duration::from_millis(600));
    Server(child)
}

/// Try one connection with the repo's own security config; return the client's log lines.
fn attempt(port: u16, ca: &Path, hostname_target: &str) -> Vec<String> {
    let env = Env::from_pairs([
        ("KAFKA_SECURITY_PROTOCOL", "ssl"),
        ("KAFKA_SSL_CA_LOCATION", ca.to_str().expect("utf8")),
    ]);
    let security = SecurityConfig::from_env(&env).expect("security config");
    let mut config = ClientConfig::new();
    config
        .set("bootstrap.servers", format!("{hostname_target}:{port}"))
        .set("group.id", "tls-floor")
        .set("debug", "security,broker,protocol,generic")
        .set("socket.connection.setup.timeout.ms", "3000")
        .set_log_level(RDKafkaLogLevel::Debug); // rdkafka drops lines below this client-side; debug lines carry "Connected"
    security.apply_to(&mut config);
    let logs = Logs::default();
    let consumer: BaseConsumer<Logs> = config
        .create_with_context(logs.clone())
        .expect("client builds with our properties");
    let started = std::time::Instant::now();
    let outcome = consumer.fetch_metadata(None, Duration::from_secs(4));
    println!(
        "fetch_metadata after {:?}: {:?}",
        started.elapsed(),
        outcome.err()
    );
    std::thread::sleep(Duration::from_millis(500)); // let librdkafka's threads flush their log lines
    drop(consumer);
    logs.0.lock().map(|g| g.clone()).unwrap_or_default()
}

fn handshake_succeeded(logs: &[String]) -> bool {
    // TCP "Connected" is logged BEFORE the handshake, so it proves nothing. A completed TLS handshake is the broker state
    // moving on to the Kafka ApiVersion query (the s_server then never answers it, which is expected).
    logs.iter()
        .any(|l| l.contains("SSL_HANDSHAKE -> APIVERSION_QUERY"))
}

fn tls_error(logs: &[String]) -> Option<&String> {
    logs.iter().find(|l| {
        let l = l.to_ascii_lowercase();
        l.contains("ssl handshake failed")
            || l.contains("wrong version")
            || l.contains("unsupported protocol")
            || l.contains("no protocols available")
            || l.contains("alert")
    })
}

#[test]
#[ignore = "needs the openssl CLI; loopback only"]
fn the_client_refuses_tls_below_1_2_and_accepts_1_2_and_1_3() {
    let dir = std::env::temp_dir().join(format!("bliss-tls-floor-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("tmp dir");
    let (c, k) = cert(&dir, "IP:127.0.0.1,DNS:localhost");
    let mut report = Vec::new();
    for (flag, version, must_connect) in [
        ("-tls1", "TLS 1.0", false),
        ("-tls1_1", "TLS 1.1", false),
        ("-tls1_2", "TLS 1.2", true),
        ("-tls1_3", "TLS 1.3", true),
    ] {
        let port = free_port();
        let server = serve(&c, &k, port, flag);
        let logs = attempt(port, &c, "127.0.0.1");
        drop(server);
        let ok = handshake_succeeded(&logs);
        report.push(format!(
            "{version}: handshake_ok={ok} tls_error={:?}",
            tls_error(&logs)
        ));
        println!("---- {version} ----");
        for l in logs.iter().filter(|l| {
            let l = l.to_ascii_lowercase();
            l.contains("ssl") || l.contains("tls") || l.contains("connect")
        }) {
            println!("{l}");
        }
        assert_eq!(
            ok,
            must_connect,
            "{version}: expected handshake_ok={must_connect}\n{}",
            logs.join("\n")
        );
        if !must_connect {
            assert!(
                tls_error(&logs).is_some(),
                "{version}: the refusal must be a TLS error\n{}",
                logs.join("\n")
            );
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
    println!("{}", report.join("\n"));
}

#[test]
#[ignore = "needs the openssl CLI; loopback only"]
fn hostname_verification_is_on_a_certificate_for_another_name_is_refused() {
    let dir = std::env::temp_dir().join(format!("bliss-tls-host-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("tmp dir");
    // The cert is TRUSTED (it is the CA we hand the client) but names another host: the chain verifies, the NAME must not.
    let (c, k) = cert(&dir, "DNS:other.example");
    let port = free_port();
    let server = serve(&c, &k, port, "-tls1_2");
    let mismatch = attempt(port, &c, "127.0.0.1");
    drop(server);
    assert!(
        !handshake_succeeded(&mismatch),
        "a certificate for another name must be refused\n{}",
        mismatch.join("\n")
    );
    let error = tls_error(&mismatch)
        .cloned()
        .unwrap_or_default()
        .to_ascii_lowercase();
    assert!(
        error.contains("verify")
            || error.contains("mismatch")
            || error.contains("hostname")
            || error.contains("ip address"),
        "{error}"
    );
    println!("mismatch refused: {error}");

    // Control: the SAME setup with a certificate that names the dialled address connects, so the refusal above is the name
    // check and not something else in the environment.
    let (c2, k2) = cert(&dir, "IP:127.0.0.1");
    let port = free_port();
    let server = serve(&c2, &k2, port, "-tls1_2");
    let ok = attempt(port, &c2, "127.0.0.1");
    drop(server);
    assert!(
        handshake_succeeded(&ok),
        "control: a matching certificate connects\n{}",
        ok.join("\n")
    );
    let _ = std::fs::remove_dir_all(&dir);
}
