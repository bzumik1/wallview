use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::time_provider::TimeProvider;
use rustls::{ClientConfig, ClientConnection, RootCertStore, StreamOwned};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const READ_TIMEOUT: Duration = Duration::from_secs(10);
const MAXIMUM_REDIRECTS: usize = 3;
const MAXIMUM_LINE: usize = 8192;
const MAXIMUM_HEADERS: usize = 64;
const TRUST_STORE: &str = "/etc/ssl/certs/ca-certificates.crt";

#[derive(Debug, PartialEq, Eq)]
pub struct Url {
    pub secure: bool,
    pub host: String,
    pub port: u16,
    pub path: String,
}

fn failure(message: impl Into<String>) -> io::Error {
    io::Error::other(message.into())
}

pub fn parse(url: &str) -> io::Result<Url> {
    let (secure, rest) = match url.split_once("://") {
        Some((scheme, rest)) if scheme.eq_ignore_ascii_case("http") => (false, rest),
        Some((scheme, rest)) if scheme.eq_ignore_ascii_case("https") => (true, rest),
        other => return Err(failure(format!("unsupported URL scheme '{}'", other.map_or("", |(scheme, _)| scheme)))),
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
    let port = port.map_or(Ok(default_port(secure)), |port| port.parse::<u16>().map_err(|_| failure("bad port")))?;
    if host.is_empty() {
        return Err(failure("no host"));
    }
    Ok(Url { secure, host: host.to_string(), port, path: path.to_string() })
}

fn default_port(secure: bool) -> u16 {
    if secure {
        443
    } else {
        80
    }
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

struct Exact<R> {
    inner: R,
    remaining: u64,
}

impl<R: Read> Read for Exact<R> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if self.remaining == 0 || buffer.is_empty() {
            return Ok(0);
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
    if url.port == default_port(url.secure) {
        host
    } else {
        format!("{host}:{}", url.port)
    }
}

fn resolve(base: &Url, location: &str) -> io::Result<Url> {
    if location.starts_with('/') {
        Ok(Url { secure: base.secure, host: base.host.clone(), port: base.port, path: location.to_string() })
    } else {
        let next = parse(location)?;
        if base.secure && !next.secure {
            return Err(failure("refusing a redirect from https to http"));
        }
        Ok(next)
    }
}

fn load_trust_store(path: &str) -> io::Result<Arc<ClientConfig>> {
    let mut roots = RootCertStore::empty();
    for certificate in CertificateDer::pem_file_iter(path).map_err(|error| failure(format!("{path}: {error}")))? {
        let certificate = certificate.map_err(|error| failure(format!("{path}: {error}")))?;
        let _ = roots.add(certificate);
    }
    if roots.is_empty() {
        return Err(failure(format!("{path}: no trusted certificates")));
    }
    client_config(roots)
}

#[allow(deprecated)]
fn crypto() -> Arc<rustls::crypto::CryptoProvider> {
    Arc::new(rustls::crypto::ring::default_provider())
}

#[derive(Debug)]
struct PanelClock;

impl TimeProvider for PanelClock {
    fn current_time(&self) -> Option<UnixTime> {
        let seconds = u64::try_from(crate::clock::real_now()?).ok()?;
        Some(UnixTime::since_unix_epoch(Duration::from_secs(seconds)))
    }
}

fn client_config(roots: RootCertStore) -> io::Result<Arc<ClientConfig>> {
    let config = ClientConfig::builder_with_details(crypto(), Arc::new(PanelClock))
        .with_safe_default_protocol_versions()
        .map_err(|error| failure(error.to_string()))?
        .with_root_certificates(roots)
        .with_no_client_auth();
    Ok(Arc::new(config))
}

fn system_tls() -> io::Result<Arc<ClientConfig>> {
    static LOADED: Mutex<Option<Arc<ClientConfig>>> = Mutex::new(None);
    let mut loaded = LOADED.lock().unwrap();
    if let Some(config) = loaded.as_ref() {
        return Ok(config.clone());
    }
    let config = load_trust_store(TRUST_STORE)?;
    *loaded = Some(config.clone());
    Ok(config)
}

trait Transport: Read + Write + Send {}

impl<T: Read + Write + Send> Transport for T {}

fn secure(stream: TcpStream, url: &Url, tls: &dyn Fn() -> io::Result<Arc<ClientConfig>>) -> io::Result<Box<dyn Transport>> {
    let name = ServerName::try_from(url.host.clone()).map_err(|_| failure(format!("bad TLS server name {}", url.host)))?;
    let connection = ClientConnection::new(tls()?, name).map_err(|error| failure(format!("TLS: {error}")))?;
    let mut stream = StreamOwned::new(connection, stream);
    stream.conn.complete_io(&mut stream.sock).map_err(|error| failure(format!("TLS handshake with {}: {error}", url.host)))?;
    Ok(Box::new(stream))
}

pub fn get(url: &str, connected: impl Fn(&TcpStream)) -> io::Result<Box<dyn Read + Send>> {
    request(url, &system_tls, connected)
}

fn request(url: &str, tls: &dyn Fn() -> io::Result<Arc<ClientConfig>>, connected: impl Fn(&TcpStream)) -> io::Result<Box<dyn Read + Send>> {
    let mut url = parse(url)?;
    for _ in 0..=MAXIMUM_REDIRECTS {
        let stream = connect(&url)?;
        stream.set_read_timeout(Some(READ_TIMEOUT))?;
        stream.set_write_timeout(Some(READ_TIMEOUT))?;
        connected(&stream);
        let mut stream: Box<dyn Transport> = if url.secure { secure(stream, &url, tls)? } else { Box::new(stream) };
        let request = format!(
            "GET {} HTTP/1.1\r\nHost: {}\r\nUser-Agent: WallView/{}\r\nAccept: */*\r\nConnection: close\r\n\r\n",
            url.path,
            host_header(&url),
            env!("CARGO_PKG_VERSION")
        );
        stream.write_all(request.as_bytes())?;
        stream.flush()?;
        let mut reader = BufReader::new(stream);
        let response = read_response(&mut reader)?;
        match response.status {
            200 => {
                return Ok(if response.chunked {
                    Box::new(Chunked::new(reader))
                } else if let Some(length) = response.length {
                    Box::new(Exact { inner: reader, remaining: length })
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
        assert_eq!(parse("http://ha.lan:8123/api/x.wav?a=1").unwrap(), Url { secure: false, host: "ha.lan".into(), port: 8123, path: "/api/x.wav?a=1".into() });
        assert_eq!(parse("http://192.0.2.10").unwrap(), Url { secure: false, host: "192.0.2.10".into(), port: 80, path: "/".into() });
        assert_eq!(parse("http://[fd00::1]:8123/a").unwrap(), Url { secure: false, host: "fd00::1".into(), port: 8123, path: "/a".into() });
        assert_eq!(parse("https://ha.example/api/x").unwrap(), Url { secure: true, host: "ha.example".into(), port: 443, path: "/api/x".into() });
        assert_eq!(parse("HTTPS://ha.example:8443").unwrap(), Url { secure: true, host: "ha.example".into(), port: 8443, path: "/".into() });
        assert!(parse("ftp://ha.lan/x").unwrap_err().to_string().contains("'ftp'"));
        assert!(parse("ha.lan/x").is_err());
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
    fn reads_exactly_the_content_length() {
        let mut body = String::new();
        Exact { inner: "WallView!".as_bytes(), remaining: 8 }.read_to_string(&mut body).unwrap();
        assert_eq!(body, "WallView");
        let mut body = String::new();
        Exact { inner: "".as_bytes(), remaining: 0 }.read_to_string(&mut body).unwrap();
        assert_eq!(body, "");
        let mut body = Vec::new();
        let error = Exact { inner: "Wall".as_bytes(), remaining: 8 }.read_to_end(&mut body).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::UnexpectedEof);
        assert_eq!(body, b"Wall");
    }

    #[test]
    fn follows_relative_and_absolute_redirects() {
        let base = parse("http://ha.lan:8123/a").unwrap();
        assert_eq!(resolve(&base, "/b").unwrap(), Url { secure: false, host: "ha.lan".into(), port: 8123, path: "/b".into() });
        assert_eq!(resolve(&base, "http://other/c").unwrap(), Url { secure: false, host: "other".into(), port: 80, path: "/c".into() });
        assert_eq!(host_header(&parse("http://[fd00::1]:8123/").unwrap()), "[fd00::1]:8123");
        let secure = parse("https://ha.example/a").unwrap();
        assert!(resolve(&secure, "/b").unwrap().secure);
        assert!(resolve(&secure, "https://other/c").unwrap().secure);
        assert!(resolve(&secure, "http://other/c").is_err());
        assert!(resolve(&base, "https://other/c").unwrap().secure);
        assert_eq!(host_header(&secure), "ha.example");
        assert_eq!(host_header(&parse("https://ha.example:8123/").unwrap()), "ha.example:8123");
        assert_eq!(host_header(&parse("http://ha.example:443/").unwrap()), "ha.example:443");
    }

    struct Authority {
        certificate: rcgen::Certificate,
        key: rcgen::KeyPair,
    }

    impl Authority {
        fn new() -> Authority {
            let key = rcgen::KeyPair::generate().unwrap();
            let mut parameters = rcgen::CertificateParams::new(Vec::<String>::new()).unwrap();
            parameters.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
            let certificate = parameters.self_signed(&key).unwrap();
            Authority { certificate, key }
        }

        fn roots(&self) -> io::Result<Arc<ClientConfig>> {
            let mut roots = RootCertStore::empty();
            roots.add(self.certificate.der().clone()).unwrap();
            client_config(roots)
        }

        fn serve(&self, name: &str, response: &'static [u8]) -> (u16, std::thread::JoinHandle<()>) {
            use rustls::pki_types::{PrivateKeyDer, PrivatePkcs8KeyDer};
            let key = rcgen::KeyPair::generate().unwrap();
            let leaf = rcgen::CertificateParams::new(vec![name.to_string()]).unwrap().signed_by(&key, &self.certificate, &self.key).unwrap();
            let config = rustls::ServerConfig::builder_with_provider(crypto())
                .with_safe_default_protocol_versions()
                .unwrap()
                .with_no_client_auth()
                .with_single_cert(vec![leaf.der().clone()], PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(key.serialize_der())))
                .unwrap();
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let port = listener.local_addr().unwrap().port();
            let server = std::thread::spawn(move || {
                let (socket, _) = listener.accept().unwrap();
                socket.set_read_timeout(Some(READ_TIMEOUT)).unwrap();
                let mut stream = StreamOwned::new(rustls::ServerConnection::new(Arc::new(config)).unwrap(), socket);
                let mut request = Vec::new();
                while !request.ends_with(b"\r\n\r\n") {
                    let mut byte = [0u8; 1];
                    if stream.read(&mut byte).unwrap_or(0) == 0 {
                        return;
                    }
                    request.push(byte[0]);
                }
                assert!(request.starts_with(b"GET /a.wav HTTP/1.1\r\nHost: localhost:"));
                stream.write_all(response).unwrap();
                stream.conn.send_close_notify();
                stream.flush().unwrap();
            });
            (port, server)
        }
    }

    fn body(reader: io::Result<Box<dyn Read + Send>>) -> io::Result<String> {
        let mut text = String::new();
        reader?.read_to_string(&mut text)?;
        Ok(text)
    }

    #[test]
    fn fetches_over_tls_from_a_trusted_server() {
        let authority = Authority::new();
        let (port, server) = authority.serve("localhost", b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n4\r\nWall\r\n4\r\nView\r\n0\r\n\r\n");
        let text = body(request(&format!("https://localhost:{port}/a.wav"), &|| authority.roots(), |_| {})).unwrap();
        server.join().unwrap();
        assert_eq!(text, "WallView");
    }

    #[test]
    fn reads_a_tls_body_until_the_server_closes() {
        let authority = Authority::new();
        let (port, server) = authority.serve("localhost", b"HTTP/1.1 200 OK\r\n\r\nWallView");
        let text = body(request(&format!("https://localhost:{port}/a.wav"), &|| authority.roots(), |_| {})).unwrap();
        server.join().unwrap();
        assert_eq!(text, "WallView");
    }

    #[test]
    fn reads_a_tls_body_of_the_announced_length() {
        let authority = Authority::new();
        let (port, server) = authority.serve("localhost", b"HTTP/1.1 200 OK\r\nContent-Length: 8\r\n\r\nWallView");
        let text = body(request(&format!("https://localhost:{port}/a.wav"), &|| authority.roots(), |_| {})).unwrap();
        server.join().unwrap();
        assert_eq!(text, "WallView");
    }

    #[test]
    fn a_tls_body_shorter_than_its_length_fails() {
        let authority = Authority::new();
        let (port, server) = authority.serve("localhost", b"HTTP/1.1 200 OK\r\nContent-Length: 16\r\n\r\nWallView");
        let error = body(request(&format!("https://localhost:{port}/a.wav"), &|| authority.roots(), |_| {})).unwrap_err();
        server.join().unwrap();
        assert_eq!(error.kind(), io::ErrorKind::UnexpectedEof);
    }

    #[test]
    fn refuses_a_certificate_from_an_untrusted_authority() {
        let authority = Authority::new();
        let (port, server) = authority.serve("localhost", b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n");
        let error = body(request(&format!("https://localhost:{port}/a.wav"), &|| Authority::new().roots(), |_| {})).unwrap_err();
        server.join().unwrap();
        assert!(error.to_string().contains("invalid peer certificate"), "{error}");
    }

    #[test]
    fn refuses_a_certificate_for_another_name() {
        let authority = Authority::new();
        let (port, server) = authority.serve("ha.example", b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n");
        let error = body(request(&format!("https://localhost:{port}/a.wav"), &|| authority.roots(), |_| {})).unwrap_err();
        server.join().unwrap();
        assert!(error.to_string().contains("not valid for name"), "{error}");
    }

    #[test]
    fn loads_the_trust_store_from_a_pem_file() {
        let directory = std::env::temp_dir().join(format!("wallview-trust-{}", std::process::id()));
        std::fs::create_dir_all(&directory).unwrap();
        let store = directory.join("ca.crt");
        std::fs::write(&store, Authority::new().certificate.pem()).unwrap();
        assert!(load_trust_store(store.to_str().unwrap()).is_ok());
        std::fs::write(&store, "").unwrap();
        assert!(load_trust_store(store.to_str().unwrap()).unwrap_err().to_string().contains("no trusted certificates"));
        assert!(load_trust_store(directory.join("missing.crt").to_str().unwrap()).is_err());
        std::fs::remove_dir_all(&directory).unwrap();
    }
}
