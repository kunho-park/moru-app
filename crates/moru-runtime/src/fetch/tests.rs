use std::net::TcpListener;

use super::server::{Response, Routes, Server};
use super::*;

const CONTENT: &[u8] = b"letters letters letters letters letters";

fn get(addresses: &[String], size: usize) -> Result<Vec<u8>, String> {
    let hash = Sha1::from(CONTENT).digest().to_string();
    let file = Remote {
        addresses: addresses.to_vec(),
        limit: 1000,
        size: Some(size as u64),
        hash: Some(Hash::Sha1(&hash)),
    };
    Fetcher::new(Duration::from_secs(5), &|| false)?
        .run(async |client| file.get(client).await)
        .unwrap()
}

#[test]
fn a_packed_answer_counts_as_what_is_in_it() {
    let web = Server::start(|_| Routes::from([("/".to_owned(), Response::packed(CONTENT))]));
    let address = [web.at("/")];
    assert_eq!(get(&address, CONTENT.len()).unwrap(), CONTENT);
    let longer = get(&address, CONTENT.len() - 1).unwrap_err();
    assert!(longer.contains("exceeds the download limit"), "{longer}");
}

#[test]
fn the_next_address_counts_when_one_fails() {
    let mut other = CONTENT.to_vec();
    other[0] ^= 1;
    let web = Server::start(|_| {
        Routes::from([
            ("/other".to_owned(), Response::ok(other)),
            ("/right".to_owned(), Response::ok(CONTENT)),
        ])
    });
    let addresses = ["/gone", "/other", "/right"].map(|path| web.at(path));
    assert_eq!(get(&addresses, CONTENT.len()).unwrap(), CONTENT);
    assert_eq!(web.requests(), ["/gone", "/other", "/right"]);
    let none = get(&addresses[..2], CONTENT.len()).unwrap_err();
    assert!(none.contains("SHA-1 does not match"), "{none}");
}

#[test]
fn a_server_that_cannot_be_reached_is_told_from_one_that_refuses() {
    let closed = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("http://{}/", closed.local_addr().unwrap());
    drop(closed);
    let why = get(&[address], CONTENT.len()).unwrap_err();
    assert!(why.starts_with("no connection ("), "{why}");
    let web = Server::start(|_| Routes::new());
    let why = get(&[web.at("/gone")], CONTENT.len()).unwrap_err();
    assert!(why.starts_with("HTTP 404"), "{why}");
}
