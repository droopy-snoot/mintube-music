//! OS-native HTTP/TLS through the platform's `HttpURLConnection` (pooled keep-alive, system
//! certificates, transparent gzip). Same API as `mintube-core/src/http.rs`.

use std::io::{self, Read};

use crate::jni::{Env, Global, Obj};

const MAX_BODY: u64 = 16 * 1024 * 1024;
const BUF: usize = 64 * 1024;

pub struct Client;

impl Client {
    pub fn new() -> Self {
        Self
    }
    pub fn get(&self, url: &str) -> Request {
        Request { url: url.to_owned(), headers: Vec::new(), timeout_ms: 15000 }
    }
    pub fn post(&self, url: &str) -> Request {
        self.get(url)
    }
}

pub struct Request {
    url: String,
    headers: Vec<(String, String)>,
    timeout_ms: i32,
}

impl Request {
    /// Give up on a silent server sooner than the default 15 s.
    pub fn timeout(mut self, ms: i32) -> Self {
        self.timeout_ms = ms;
        self
    }

    pub fn set(mut self, name: &str, value: &str) -> Self {
        self.headers.push((name.to_owned(), value.to_owned()));
        self
    }

    pub fn call(self) -> Result<Response, String> {
        self.execute(None)
    }

    pub fn send_json(self, value: serde_json::Value) -> Result<Response, String> {
        let body = serde_json::to_vec(&value).map_err(|e| format!("json encode: {e}"))?;
        self.execute(Some(&body))
    }

    fn execute(self, body: Option<&[u8]>) -> Result<Response, String> {
        if !self.url.starts_with("https://") {
            return Err("only HTTPS is allowed".into());
        }
        let env = Env::get();
        env.frame(|| self.run(env, body))
    }

    fn run(self, env: Env, body: Option<&[u8]>) -> Result<Response, String> {
        let fail = |what: &str| match env.error() {
            Some(e) => Err(format!("{what}: {e}")),
            None => Ok(()),
        };
        let _ = env.error();
        let url = new!(env, "java/net/URL(Ljava/lang/String;)V", env.str(&self.url));
        let c = call!(env, url, "java/net/URL.openConnection()Ljava/net/URLConnection;").obj();
        fail("open")?;
        call!(env, c, "java/net/URLConnection.setConnectTimeout(I)V", 8000);
        call!(env, c, "java/net/URLConnection.setReadTimeout(I)V", self.timeout_ms);
        for (k, v) in &self.headers {
            call!(
                env,
                c,
                "java/net/URLConnection.setRequestProperty(Ljava/lang/String;Ljava/lang/String;)V",
                env.str(k),
                env.str(v)
            );
        }
        if let Some(b) = body {
            call!(env, c, "java/net/URLConnection.setDoOutput(Z)V", true);
            let out = call!(env, c, "java/net/URLConnection.getOutputStream()Ljava/io/OutputStream;").obj();
            fail("connect")?;
            call!(env, out, "java/io/OutputStream.write([B)V", env.bytes(b));
            call!(env, out, "java/io/OutputStream.close()V");
            fail("send")?;
        }
        let status = call!(env, c, "java/net/HttpURLConnection.getResponseCode()I").int();
        fail("request")?;

        let mut headers = Vec::new();
        for i in 0.. {
            let v = call!(env, c, "java/net/URLConnection.getHeaderField(I)Ljava/lang/String;", i).obj();
            if v.is_null() {
                break;
            }
            let k = call!(env, c, "java/net/URLConnection.getHeaderFieldKey(I)Ljava/lang/String;", i).obj();
            headers.push((env.string(k).to_ascii_lowercase(), env.string(v)));
        }
        let stream = if status >= 400 {
            call!(env, c, "java/net/HttpURLConnection.getErrorStream()Ljava/io/InputStream;").obj()
        } else {
            call!(env, c, "java/net/URLConnection.getInputStream()Ljava/io/InputStream;").obj()
        };
        fail("read")?;
        Ok(Response {
            status: status.clamp(0, 999) as u16,
            headers,
            reader: ResponseReader {
                stream: (!stream.is_null()).then(|| env.global(stream)),
                conn: env.global(c),
                buf: env.global(env.bytes(&[0; BUF])),
            },
        })
    }
}

pub struct Response {
    status: u16,
    headers: Vec<(String, String)>,
    reader: ResponseReader,
}

impl Response {
    pub fn status(&self) -> u16 {
        self.status
    }

    pub fn header(&self, name: &str) -> Option<String> {
        let name = name.to_ascii_lowercase();
        self.headers.iter().find(|h| h.0 == name).map(|h| h.1.clone())
    }

    pub fn set_cookies(&self) -> Vec<String> {
        self.headers.iter().filter(|h| h.0 == "set-cookie").map(|h| h.1.clone()).collect()
    }

    pub fn into_reader(self) -> ResponseReader {
        self.reader
    }

    fn body(self) -> Result<Vec<u8>, String> {
        let mut bytes = Vec::new();
        let mut r = self.reader.take(MAX_BODY);
        r.read_to_end(&mut bytes).map_err(|e| format!("read failed: {e}"))?;
        Ok(bytes)
    }

    pub fn into_string(self) -> Result<String, String> {
        String::from_utf8(self.body()?).map_err(|e| format!("invalid utf8: {e}"))
    }

    pub fn into_json<T: serde::de::DeserializeOwned>(self) -> Result<T, String> {
        serde_json::from_slice(&self.body()?).map_err(|e| format!("bad JSON: {e}"))
    }
}

/// Streams the body. Reading to the end returns the connection to the keep-alive pool; dropping it
/// early closes the socket so no unwanted bytes keep the radio awake.
pub struct ResponseReader {
    stream: Option<Global>,
    conn: Global,
    buf: Global,
}

impl Read for ResponseReader {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        let Some(stream) = &self.stream else { return Ok(0) };
        if out.is_empty() {
            return Ok(0);
        }
        let env = Env::get();
        let _ = env.error();
        let want = out.len().min(BUF) as i32;
        let n = call!(env, stream, "java/io/InputStream.read([BII)I", &self.buf, 0, want).int();
        if let Some(e) = env.error() {
            return Err(io::Error::other(e));
        }
        if n <= 0 {
            call!(env, stream, "java/io/InputStream.close()V");
            self.stream = None;
            return Ok(0);
        }
        env.read_bytes(self.buf.obj() as Obj, &mut out[..n as usize]);
        Ok(n as usize)
    }
}

impl Drop for ResponseReader {
    fn drop(&mut self) {
        if self.stream.is_some() {
            call!(Env::get(), &self.conn, "java/net/HttpURLConnection.disconnect()V");
        }
    }
}
