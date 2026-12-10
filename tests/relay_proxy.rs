//! No proxy, whatever the environment says (Decision 004, 3d): with every proxy variable
//! pointing at a listener that counts connections, a relay request goes straight to the
//! relay's origin and the listener sees nothing. In a test binary of its own, because the
//! variables are set for the whole process.

use std::{
    io::{Read, Write},
    net::TcpListener,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    },
    time::Duration,
};

use agent_inbox::{transport::Method, HttpTransport, Transport as _};

fn listen(answer: Option<&'static str>) -> (u16, Arc<AtomicUsize>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let count = Arc::new(AtomicUsize::new(0));
    let seen = count.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            seen.fetch_add(1, Ordering::SeqCst);
            let Ok(mut stream) = stream else { continue };
            if let Some(body) = answer {
                let mut request = [0u8; 4096];
                let _ = stream.read(&mut request);
                let _ = write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
            }
        }
    });
    (port, count)
}

#[tokio::test]
async fn proxy_variables_are_ignored() {
    let (proxy, proxied) = listen(None);
    let address = format!("http://127.0.0.1:{proxy}");
    for name in [
        "HTTPS_PROXY",
        "https_proxy",
        "HTTP_PROXY",
        "http_proxy",
        "ALL_PROXY",
        "all_proxy",
    ] {
        // The only test of this binary: no other thread reads the environment.
        std::env::set_var(name, &address);
    }
    std::env::remove_var("NO_PROXY");
    std::env::remove_var("no_proxy");

    // HTTPS to an origin where nothing listens: it fails, and the proxy saw nothing.
    let (closed, _) = listen(None);
    let https = HttpTransport::new(format!("https://127.0.0.1:{closed}"), "").unwrap();
    assert!(https
        .call(Method::Get, "/_matrix/client/versions", None)
        .await
        .is_err());

    // Plain HTTP to a loopback relay: answered by the relay itself, not the proxy.
    let (relay, reached) = listen(Some("{\"versions\":[\"v1.11\"]}"));
    let http = HttpTransport::new(format!("http://127.0.0.1:{relay}"), "").unwrap();
    let answer = http
        .call(Method::Get, "/_matrix/client/versions", None)
        .await
        .unwrap();
    assert_eq!(answer["versions"][0], "v1.11");
    assert_eq!(reached.load(Ordering::SeqCst), 1);

    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(
        proxied.load(Ordering::SeqCst),
        0,
        "a request went to the proxy"
    );
}
