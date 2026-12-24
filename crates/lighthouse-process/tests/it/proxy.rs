use std::{
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    time::{Duration, Instant},
};

use lighthouse_process::{Proxy, allows};

use crate::support::server;

fn names(list: &[&str]) -> Vec<String> {
    list.iter().map(|entry| (*entry).to_owned()).collect()
}

/// What the proxy answers to `request`, read to the end.
fn ask(proxy: &Proxy, request: &str) -> String {
    let mut connection = TcpStream::connect(("127.0.0.1", proxy.port())).unwrap();
    connection.write_all(request.as_bytes()).unwrap();
    let mut answer = String::new();
    let _ = connection.read_to_string(&mut answer);
    answer
}

#[test]
fn a_name_matches_itself_in_any_case_and_a_suffix_matches_what_is_below_it() {
    let list = names(&["api.example.com", "*.cdn.test", "127.0.0.1:8080"]);

    assert!(allows(&list, "API.example.com", 443));
    assert!(allows(&list, "API.example.com", 80));
    assert!(allows(&list, "a.cdn.test", 443));
    assert!(allows(&list, "a.b.cdn.test", 443));
    assert!(!allows(&list, "cdn.test", 443), "a suffix is what is below");
    assert!(!allows(&list, "evilcdn.test", 443));
    assert!(!allows(&list, "example.com", 443));
    assert!(allows(&list, "127.0.0.1", 8080));
    assert!(
        !allows(&list, "127.0.0.1", 8081),
        "a listed port is the only one"
    );
    assert!(
        !allows(&list, "api.example.com", 22),
        "a name alone is 80 and 443"
    );
    assert!(!allows(&list, "a.cdn.test", 8443));
}

#[test]
fn a_connect_to_a_listed_host_is_tunnelled_and_an_unlisted_one_is_refused() {
    let port = server();
    let proxy = Proxy::start(&names(&[&format!("127.0.0.1:{port}")])).unwrap();

    let through = ask(
        &proxy,
        &format!("CONNECT 127.0.0.1:{port} HTTP/1.1\r\n\r\nGET / HTTP/1.1\r\n\r\n"),
    );
    let refused = ask(
        &proxy,
        &format!("CONNECT localhost:{port} HTTP/1.1\r\n\r\n"),
    );

    assert!(
        through.starts_with("HTTP/1.1 200 Connection Established"),
        "{through}"
    );
    assert!(
        through.ends_with("ok"),
        "the tunnel carries the answer: {through}"
    );
    assert!(refused.starts_with("HTTP/1.1 403 Forbidden"), "{refused}");
    assert!(
        refused.contains("localhost"),
        "the host is named: {refused}"
    );
    assert_eq!(proxy.blocked(), ["localhost"]);
}

#[test]
fn a_connect_to_a_host_below_a_listed_suffix_passes_the_list() {
    let proxy = Proxy::start(&names(&["*.example.test"])).unwrap();

    let refused = ask(&proxy, "CONNECT other.test:443 HTTP/1.1\r\n\r\n");
    let listed = ask(&proxy, "CONNECT api.example.test:443 HTTP/1.1\r\n\r\n");

    assert!(refused.starts_with("HTTP/1.1 403"), "{refused}");
    assert!(
        listed.starts_with("HTTP/1.1 502"),
        "a listed host is let through to a connection that fails: {listed}"
    );
}

#[test]
fn a_plain_request_in_absolute_form_is_forwarded_by_host() {
    let port = server();
    let proxy = Proxy::start(&names(&[&format!("127.0.0.1:{port}")])).unwrap();

    let forwarded = ask(
        &proxy,
        &format!(
            "GET http://127.0.0.1:{port}/x HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nProxy-Connection: keep-alive\r\n\r\n"
        ),
    );
    let refused = ask(
        &proxy,
        &format!("GET http://localhost:{port}/ HTTP/1.1\r\n\r\n"),
    );

    assert!(forwarded.starts_with("HTTP/1.1 200 OK"), "{forwarded}");
    assert!(forwarded.ends_with("ok"), "{forwarded}");
    assert!(refused.starts_with("HTTP/1.1 403"), "{refused}");
}

#[test]
fn a_request_that_is_not_for_a_proxy_is_a_bad_request() {
    let proxy = Proxy::start(&names(&["127.0.0.1"])).unwrap();

    let answer = ask(&proxy, "GET /path HTTP/1.1\r\n\r\n");

    assert!(answer.starts_with("HTTP/1.1 400"), "{answer}");
}

#[test]
fn a_host_with_odd_characters_is_a_bad_request_and_is_never_recorded() {
    let proxy = Proxy::start(&names(&["*.test"])).unwrap();

    for target in [
        "a\tb.test:443",
        "a%0d.test:443",
        "a\u{e9}.test:443",
        "a_b.test:443",
    ] {
        let answer = ask(&proxy, &format!("CONNECT {target} HTTP/1.1\r\n\r\n"));
        assert!(answer.starts_with("HTTP/1.1 400"), "{target}: {answer}");
    }
    let bracketed = ask(&proxy, "CONNECT [::1]:443 HTTP/1.1\r\n\r\n");

    assert!(bracketed.starts_with("HTTP/1.1 403"), "{bracketed}");
    assert_eq!(proxy.blocked(), ["::1"]);
}

#[test]
fn a_plain_request_whose_host_header_names_another_host_is_a_bad_request() {
    let port = server();
    let proxy = Proxy::start(&names(&[&format!("127.0.0.1:{port}")])).unwrap();

    let answer = ask(
        &proxy,
        &format!("GET http://127.0.0.1:{port}/ HTTP/1.1\r\nHost: evil.test\r\n\r\n"),
    );

    assert!(answer.starts_with("HTTP/1.1 400"), "{answer}");
}

#[test]
fn the_hosts_it_refuses_are_kept_up_to_a_hundred_and_the_rest_are_counted() {
    let proxy = Proxy::start(&[]).unwrap();

    for n in 0..103 {
        ask(
            &proxy,
            &format!("CONNECT h{n:03}.test:443 HTTP/1.1\r\n\r\n"),
        );
    }

    let blocked = proxy.blocked();
    assert_eq!(blocked.len(), 101, "{blocked:?}");
    assert_eq!(blocked[0], "h000.test");
    assert_eq!(blocked[100], "and 3 more");
}

#[test]
fn clients_past_the_limit_are_turned_away_while_the_others_wait() {
    let proxy = Proxy::start(&names(&["a.test"])).unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);

    // The proxy's threads take the clients in no set order, so the one too many
    // may be taken before the last that waits: then they all connect again.
    loop {
        let _held: Vec<TcpStream> = (0..64)
            .map(|_| TcpStream::connect(("127.0.0.1", proxy.port())).unwrap())
            .collect();

        let answer = ask(&proxy, "CONNECT a.test:443 HTTP/1.1\r\n\r\n");

        if answer.starts_with("HTTP/1.1 503") {
            break;
        }
        assert!(Instant::now() < deadline, "{answer}");
    }
}

/// Answers a request with `size` bytes after reading its head, and closes.
fn big_server(size: usize) -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for mut connection in listener.incoming().flatten() {
            std::thread::spawn(move || {
                let mut seen = Vec::new();
                let mut chunk = [0u8; 1024];
                while !seen.windows(4).any(|w| w == b"\r\n\r\n") {
                    match connection.read(&mut chunk) {
                        Ok(0) | Err(_) => return,
                        Ok(n) => seen.extend_from_slice(&chunk[..n]),
                    }
                }
                let head = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {size}\r\nConnection: close\r\n\r\n"
                );
                let _ = connection.write_all(head.as_bytes());
                let _ = connection.write_all(&vec![b'x'; size]);
            });
        }
    });
    port
}

/// The length of what follows the first blank line of `answer` after `skip`
/// bytes.
fn body_after(answer: &[u8], skip: usize) -> Option<usize> {
    let at = answer[skip..].windows(4).position(|w| w == b"\r\n\r\n")?;
    Some(answer.len() - skip - at - 4)
}

#[test]
fn a_tunnel_carries_a_large_answer_to_a_client_that_has_finished_writing() {
    const SIZE: usize = 8 * 1024 * 1024;
    let port = big_server(SIZE);
    let proxy = Proxy::start(&names(&[&format!("127.0.0.1:{port}")])).unwrap();
    let mut connection = TcpStream::connect(("127.0.0.1", proxy.port())).unwrap();

    connection
        .write_all(
            format!(
                "CONNECT 127.0.0.1:{port} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nProxy-Connection: Keep-Alive\r\n\r\nGET / HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n"
            )
            .as_bytes(),
        )
        .unwrap();
    connection.shutdown(std::net::Shutdown::Write).unwrap();
    let mut answer = Vec::new();
    connection.read_to_end(&mut answer).unwrap();

    let established = b"HTTP/1.1 200 Connection Established\r\n\r\n".len();
    assert_eq!(body_after(&answer, established), Some(SIZE));
}

#[test]
fn a_plain_request_with_upgrade_headers_gets_its_large_answer_whole() {
    const SIZE: usize = 8 * 1024 * 1024;
    let port = big_server(SIZE);
    let proxy = Proxy::start(&names(&[&format!("127.0.0.1:{port}")])).unwrap();
    let mut connection = TcpStream::connect(("127.0.0.1", proxy.port())).unwrap();

    connection
        .write_all(
            format!(
                "GET http://127.0.0.1:{port}/api.json HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAccept: */*\r\nConnection: Upgrade, HTTP2-Settings\r\nUpgrade: h2c\r\nHTTP2-Settings: AAMAAABkAAQAoAAAAAIAAAAA\r\n\r\n"
            )
            .as_bytes(),
        )
        .unwrap();
    let mut answer = Vec::new();
    connection.read_to_end(&mut answer).unwrap();

    assert!(answer.starts_with(b"HTTP/1.1 200 OK"));
    assert_eq!(body_after(&answer, 0), Some(SIZE));
}
