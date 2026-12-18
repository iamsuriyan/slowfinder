// Slow: asks for 100 prices, one after another. Needs wait_server.py.
use std::io::{Read, Write};
use std::net::TcpStream;

#[inline(never)]
fn price(port: &str, item: u32) -> u32 {
    let mut server = TcpStream::connect(format!("127.0.0.1:{port}")).unwrap();
    write!(server, "GET /{item} HTTP/1.0\r\n\r\n").unwrap();
    let mut text = String::new();
    server.read_to_string(&mut text).unwrap();
    text.split("\r\n\r\n").nth(1).unwrap().parse().unwrap()
}

fn main() {
    let port = std::env::args().nth(1).unwrap();
    println!("{}", (0..100).map(|item| price(&port, item)).sum::<u32>());
}
