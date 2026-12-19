//! Loopback HTTP helpers shared by the CLI and client tests.
use std::{
    io::{BufRead, BufReader, Read, Write},
    net::{TcpListener, TcpStream},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

/// Serve one response and return the complete request to the test.
pub fn serve_once(status: &str, body: &str) -> (String, JoinHandle<(String, String)>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let (status, body) = (status.to_owned(), body.to_owned());
    let server = thread::spawn(move || {
        let (stream, headers, request) = request(&listener);
        respond(stream, &status, &body);
        (headers, request)
    });
    (format!("http://{address}"), server)
}

pub fn respond(mut stream: TcpStream, status: &str, body: &str) {
    write!(stream, "HTTP/1.1 {status}\r\nContent-Length: {}\r\nX-Request-Id: request-test\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
}

/// Read the full body, even when reqwest sends it separately from the headers.
pub fn request(listener: &TcpListener) -> (TcpStream, String, String) {
    let stream = accept(listener);
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let mut reader = BufReader::new(&stream);
    let mut headers = String::new();
    while !headers.ends_with("\r\n\r\n") {
        assert_ne!(reader.read_line(&mut headers).unwrap(), 0);
    }
    let size = headers
        .to_ascii_lowercase()
        .lines()
        .find_map(|line| line.strip_prefix("content-length: "))
        .unwrap()
        .parse()
        .unwrap();
    let mut body = vec![0; size];
    reader.read_exact(&mut body).unwrap();
    (stream, headers, String::from_utf8(body).unwrap())
}

/// Fail instead of hanging when the request never arrives.
fn accept(listener: &TcpListener) -> TcpStream {
    listener.set_nonblocking(true).unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        match listener.accept() {
            Ok((stream, _)) => {
                stream.set_nonblocking(false).unwrap();
                return stream;
            }
            Err(error)
                if error.kind() == std::io::ErrorKind::WouldBlock && Instant::now() < deadline =>
            {
                thread::sleep(Duration::from_millis(10));
            }
            Err(error) => panic!("no request reached the test server ({error}); is a proxy set?"),
        }
    }
}
