use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::time::Duration;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const READ_TIMEOUT: Duration = Duration::from_secs(10);
const MAXIMUM_REDIRECTS: usize = 3;
const MAXIMUM_LINE: usize = 8192;
const MAXIMUM_HEADERS: usize = 64;

#[derive(Debug, PartialEq, Eq)]
pub struct Url {
    pub host: String,
    pub port: u16,
    pub path: String,
}

fn failure(message: impl Into<String>) -> io::Error {
    io::Error::other(message.into())
}

pub fn parse(url: &str) -> io::Result<Url> {
    let Some(rest) = url.strip_prefix("http://") else {
        let scheme = url.split_once("://").map_or("", |(scheme, _)| scheme);
        return Err(failure(format!("unsupported URL scheme '{scheme}'")));
    };
    let (authority, path) = rest.find('/').map_or((rest, "/"), |index| rest.split_at(index));
    let authority = authority.rsplit_once('@').map_or(authority, |(_, host)| host);
    let (host, port) = if let Some(bracketed) = authority.strip_prefix('[') {
        let (host, after) = bracketed.split_once(']').ok_or_else(|| failure("bad IPv6 address"))?;
        (host, after.strip_prefix(':'))
    } else {
        match authority.rsplit_once(':') {
            Some((host, port)) => (host, Some(port)),
            None => (authority, None),
        }
    };
    let port = port.map_or(Ok(80), |port| port.parse::<u16>().map_err(|_| failure("bad port")))?;
    if host.is_empty() {
        return Err(failure("no host"));
    }
    Ok(Url { host: host.to_string(), port, path: path.to_string() })
}

fn read_line(reader: &mut impl BufRead) -> io::Result<String> {
    let mut line = Vec::new();
    reader.take(MAXIMUM_LINE as u64).read_until(b'\n', &mut line)?;
    if !line.ends_with(b"\n") {
        return Err(failure("bad HTTP line"));
    }
    Ok(String::from_utf8_lossy(&line).trim_end().to_string())
}

struct Response {
    status: u16,
    location: Option<String>,
    chunked: bool,
    length: Option<u64>,
}

fn read_response(reader: &mut impl BufRead) -> io::Result<Response> {
    let status_line = read_line(reader)?;
    let status = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|code| code.parse().ok())
        .filter(|_| status_line.starts_with("HTTP/1."))
        .ok_or_else(|| failure("bad HTTP status line"))?;
    let mut response = Response { status, location: None, chunked: false, length: None };
    for _ in 0..MAXIMUM_HEADERS {
        let line = read_line(reader)?;
        if line.is_empty() {
            return Ok(response);
        }
        let Some((name, value)) = line.split_once(':') else {
            continue;
        };
        let value = value.trim();
        match name.trim().to_ascii_lowercase().as_str() {
            "location" => response.location = Some(value.to_string()),
            "transfer-encoding" => response.chunked = value.to_ascii_lowercase().contains("chunked"),
            "content-length" => response.length = value.parse().ok(),
            _ => {}
        }
    }
    Err(failure("too many HTTP headers"))
}

pub struct Chunked<R> {
    inner: R,
    remaining: u64,
    started: bool,
    done: bool,
}

impl<R: BufRead> Chunked<R> {
    pub fn new(inner: R) -> Self {
        Chunked { inner, remaining: 0, started: false, done: false }
    }
}

impl<R: BufRead> Read for Chunked<R> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if self.done || buffer.is_empty() {
            return Ok(0);
        }
        if self.remaining == 0 {
            if std::mem::replace(&mut self.started, true) && !read_line(&mut self.inner)?.is_empty() {
                return Err(failure("bad chunk end"));
            }
            let line = read_line(&mut self.inner)?;
            let size = line.split(';').next().unwrap_or("").trim();
            self.remaining = u64::from_str_radix(size, 16).map_err(|_| failure("bad chunk size"))?;
            if self.remaining == 0 {
                while !read_line(&mut self.inner)?.is_empty() {}
                self.done = true;
                return Ok(0);
            }
        }
        let wanted = buffer.len().min(self.remaining.min(usize::MAX as u64) as usize);
        let read = self.inner.read(&mut buffer[..wanted])?;
        if read == 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        self.remaining -= read as u64;
        Ok(read)
    }
}

fn connect(url: &Url) -> io::Result<TcpStream> {
    let mut last = failure(format!("cannot resolve {}", url.host));
    for address in (url.host.as_str(), url.port).to_socket_addrs()? {
        match TcpStream::connect_timeout(&address, CONNECT_TIMEOUT) {
            Ok(stream) => return Ok(stream),
            Err(error) => last = error,
        }
    }
    Err(last)
}

fn host_header(url: &Url) -> String {
    let host = if url.host.contains(':') { format!("[{}]", url.host) } else { url.host.clone() };
    if url.port == 80 {
        host
    } else {
        format!("{host}:{}", url.port)
    }
}

fn resolve(base: &Url, location: &str) -> io::Result<Url> {
    if location.starts_with('/') {
        Ok(Url { host: base.host.clone(), port: base.port, path: location.to_string() })
    } else {
        parse(location)
    }
}

pub fn get(url: &str, connected: impl Fn(&TcpStream)) -> io::Result<Box<dyn Read + Send>> {
    let mut url = parse(url)?;
    for _ in 0..=MAXIMUM_REDIRECTS {
        let stream = connect(&url)?;
        stream.set_read_timeout(Some(READ_TIMEOUT))?;
        stream.set_write_timeout(Some(READ_TIMEOUT))?;
        connected(&stream);
        let request = format!(
            "GET {} HTTP/1.1\r\nHost: {}\r\nUser-Agent: WallView/{}\r\nAccept: */*\r\nConnection: close\r\n\r\n",
            url.path,
            host_header(&url),
            env!("CARGO_PKG_VERSION")
        );
        (&stream).write_all(request.as_bytes())?;
        let mut reader = BufReader::new(stream);
        let response = read_response(&mut reader)?;
        match response.status {
            200 => {
                return Ok(if response.chunked {
                    Box::new(Chunked::new(reader))
                } else if let Some(length) = response.length {
                    Box::new(reader.take(length))
                } else {
                    Box::new(reader)
                })
            }
            301 | 302 | 303 | 307 | 308 => {
                let location = response.location.ok_or_else(|| failure("redirect without a location"))?;
                url = resolve(&url, &location)?;
            }
            status => return Err(failure(format!("HTTP status {status}"))),
        }
    }
    Err(failure("too many redirects"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_http_urls() {
        assert_eq!(parse("http://ha.lan:8123/api/x.wav?a=1").unwrap(), Url { host: "ha.lan".into(), port: 8123, path: "/api/x.wav?a=1".into() });
        assert_eq!(parse("http://192.0.2.10").unwrap(), Url { host: "192.0.2.10".into(), port: 80, path: "/".into() });
        assert_eq!(parse("http://[fd00::1]:8123/a").unwrap(), Url { host: "fd00::1".into(), port: 8123, path: "/a".into() });
        assert!(parse("https://ha.lan/x").unwrap_err().to_string().contains("'https'"));
        assert!(parse("http://ha.lan:x/").is_err());
        assert!(parse("http:///x").is_err());
    }

    #[test]
    fn reads_the_status_and_headers() {
        let mut reader = "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nX: y\r\n\r\nbody".as_bytes();
        let response = read_response(&mut reader).unwrap();
        assert_eq!((response.status, response.chunked, response.length), (200, true, None));
        assert_eq!(reader, b"body");
        let response = read_response(&mut "HTTP/1.0 302 Found\r\nLocation: /next\r\nContent-Length: 0\r\n\r\n".as_bytes()).unwrap();
        assert_eq!((response.status, response.location.as_deref(), response.length), (302, Some("/next"), Some(0)));
        assert!(read_response(&mut "ICY 200 OK\r\n\r\n".as_bytes()).is_err());
    }

    #[test]
    fn decodes_chunked_bodies() {
        let mut body = String::new();
        Chunked::new("4\r\nWall\r\n5;x=1\r\nView!\r\n0\r\nTrailer: 1\r\n\r\n".as_bytes()).read_to_string(&mut body).unwrap();
        assert_eq!(body, "WallView!");
        let mut body = Vec::new();
        assert!(Chunked::new("4\r\nWa".as_bytes()).read_to_end(&mut body).is_err());
        assert!(Chunked::new("4\r\nWallXX".as_bytes()).read_to_end(&mut body).is_err());
    }

    #[test]
    fn follows_relative_and_absolute_redirects() {
        let base = parse("http://ha.lan:8123/a").unwrap();
        assert_eq!(resolve(&base, "/b").unwrap(), Url { host: "ha.lan".into(), port: 8123, path: "/b".into() });
        assert_eq!(resolve(&base, "http://other/c").unwrap(), Url { host: "other".into(), port: 80, path: "/c".into() });
        assert_eq!(host_header(&parse("http://[fd00::1]:8123/").unwrap()), "[fd00::1]:8123");
    }
}
