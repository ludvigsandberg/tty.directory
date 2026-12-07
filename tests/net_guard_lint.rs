//! SPEC §7: no code outside `src/net_guard.rs` may open outbound connections or build HTTP
//! clients. This greps the source tree for the APIs that could.
//!
//! There are no exceptions: the GitHub login (M7) uses `Guard::fetch_https` like everything
//! else (D33). Don't add files to `ALLOWED`; route new outbound traffic through net_guard.

use std::path::{Path, PathBuf};

const FORBIDDEN: &[&str] = &[
    "TcpStream::connect",
    "TcpSocket",
    "UdpSocket",
    "reqwest",
    "ClientBuilder",
    "hyper::client",
    "http1::handshake",
    "tokio_rustls::TlsConnector",
    "TlsConnector",
    // russh's `client::connect` dials by itself; claim checks (M8) hand `connect_stream` a
    // connection that net_guard opened.
    "client::connect(",
];

const ALLOWED: &[&str] = &["src/net_guard.rs"];

fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            rust_files(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

#[test]
fn outbound_connections_only_in_net_guard() {
    let mut files = Vec::new();
    rust_files(Path::new("src"), &mut files);
    assert!(!files.is_empty());
    let mut violations = Vec::new();
    for file in files {
        let rel = file.to_string_lossy().replace('\\', "/");
        if ALLOWED.contains(&rel.as_str()) {
            continue;
        }
        let text = std::fs::read_to_string(&file).unwrap();
        for (n, line) in text.lines().enumerate() {
            for pat in FORBIDDEN {
                if line.contains(pat) {
                    violations.push(format!("{rel}:{}: {pat}", n + 1));
                }
            }
        }
    }
    assert!(
        violations.is_empty(),
        "outbound connection APIs outside net_guard:\n{}",
        violations.join("\n")
    );
}
