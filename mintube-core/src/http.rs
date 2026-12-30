#[cfg(windows)]
mod win {
    use std::ffi::c_void;
    use std::io::{self, Read};
    use std::ptr::{null, null_mut};

    #[link(name = "winhttp")]
    extern "system" {
        fn WinHttpOpen(
            psz_agent_w: *const u16,
            dw_access_type: u32,
            psz_proxy_w: *const u16,
            psz_proxy_bypass_w: *const u16,
            dw_flags: u32,
        ) -> *mut c_void;
        fn WinHttpSetTimeouts(
            h_internet: *mut c_void,
            n_resolve_timeout: i32,
            n_connect_timeout: i32,
            n_send_timeout: i32,
            n_receive_timeout: i32,
        ) -> i32;
        fn WinHttpConnect(
            h_session: *mut c_void,
            pswz_server_name: *const u16,
            n_server_port: u16,
            dw_reserved: u32,
        ) -> *mut c_void;
        fn WinHttpOpenRequest(
            h_connect: *mut c_void,
            pwsz_verb: *const u16,
            pwsz_object_name: *const u16,
            pwsz_version: *const u16,
            pwsz_referrer: *const u16,
            ppwsz_accept_types: *const *const u16,
            dw_flags: u32,
        ) -> *mut c_void;
        fn WinHttpSendRequest(
            h_request: *mut c_void,
            lpsz_headers: *const u16,
            dw_headers_length: u32,
            lp_optional: *const c_void,
            dw_optional_length: u32,
            dw_total_length: u32,
            dw_context: usize,
        ) -> i32;
        fn WinHttpReceiveResponse(h_request: *mut c_void, lp_reserved: *mut c_void) -> i32;
        fn WinHttpQueryHeaders(
            h_request: *mut c_void,
            dw_info_level: u32,
            pwsz_name: *const u16,
            lp_buffer: *mut c_void,
            lpdw_buffer_length: *mut u32,
            lpdw_index: *mut u32,
        ) -> i32;
        fn WinHttpReadData(
            h_request: *mut c_void,
            lp_buffer: *mut c_void,
            dw_number_of_bytes_to_read: u32,
            lpdw_number_of_bytes_read: *mut u32,
        ) -> i32;
        fn WinHttpCloseHandle(h_internet: *mut c_void) -> i32;
    }

    const WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY: u32 = 4;
    const WINHTTP_FLAG_SECURE: u32 = 0x0080_0000;
    const WINHTTP_QUERY_STATUS_CODE: u32 = 19;
    const WINHTTP_QUERY_FLAG_NUMBER: u32 = 0x2000_0000;
    const WINHTTP_QUERY_CUSTOM: u32 = 65535;
    const WINHTTP_ADDREQ_FLAG_ADD: u32 = 0x2000_0000;

    fn to_wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    struct Handle(*mut c_void);
    impl Drop for Handle {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe {
                    WinHttpCloseHandle(self.0);
                }
            }
        }
    }
    unsafe impl Send for Handle {}
    unsafe impl Sync for Handle {}

    /// Lightweight OS-native HTTP client backed by Windows `winhttp.dll` (zero bundled TLS/certs).
    pub struct Client {
        session: Handle,
    }

    impl Client {
        pub fn new() -> Self {
            let agent = to_wide("Mozilla/5.0");
            let h = unsafe {
                let mut s = WinHttpOpen(
                    agent.as_ptr(),
                    WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
                    null(),
                    null(),
                    0,
                );
                if s.is_null() {
                    s = WinHttpOpen(agent.as_ptr(), 0, null(), null(), 0);
                }
                if !s.is_null() {
                    WinHttpSetTimeouts(s, 5000, 5000, 8000, 12000);
                }
                s
            };
            Self { session: Handle(h) }
        }

        pub fn get(&self, url: &str) -> Request<'_> {
            Request {
                client: self,
                method: "GET",
                url: url.to_owned(),
                headers: Vec::new(),
            }
        }

        pub fn post(&self, url: &str) -> Request<'_> {
            Request {
                client: self,
                method: "POST",
                url: url.to_owned(),
                headers: Vec::new(),
            }
        }
    }

    pub struct Request<'a> {
        client: &'a Client,
        method: &'static str,
        url: String,
        headers: Vec<(String, String)>,
    }

    impl<'a> Request<'a> {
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
            if self.client.session.0.is_null() {
                return Err("WinHttpOpen failed".to_owned());
            }
            let (secure, host, port, path) = super::parse_url(&self.url)?;
            if !secure {
                return Err("refusing non-HTTPS URL".to_owned());
            }
            for (k, v) in &self.headers {
                super::validate_header(k, v)?;
            }
            let host_w = to_wide(&host);
            let conn =
                Handle(unsafe { WinHttpConnect(self.client.session.0, host_w.as_ptr(), port, 0) });
            if conn.0.is_null() {
                return Err("WinHttpConnect failed".to_owned());
            }
            let verb_w = to_wide(self.method);
            let path_w = to_wide(&path);
            let flags = if secure { WINHTTP_FLAG_SECURE } else { 0 };
            let req = Handle(unsafe {
                WinHttpOpenRequest(
                    conn.0,
                    verb_w.as_ptr(),
                    path_w.as_ptr(),
                    null(),
                    null(),
                    null(),
                    flags,
                )
            });
            if req.0.is_null() {
                return Err("WinHttpOpenRequest failed".to_owned());
            }

            let mut hdr_buf = String::new();
            for (k, v) in &self.headers {
                hdr_buf.push_str(k);
                hdr_buf.push_str(": ");
                hdr_buf.push_str(v);
                hdr_buf.push_str("\r\n");
            }
            let hdr_w = if hdr_buf.is_empty() {
                None
            } else {
                Some(to_wide(&hdr_buf))
            };
            let (hptr, hlen) = match hdr_w {
                Some(ref w) => (w.as_ptr(), (w.len() - 1) as u32),
                None => (null(), 0),
            };
            let (bptr, blen) = match body {
                Some(b) if !b.is_empty() => (b.as_ptr() as *const c_void, b.len() as u32),
                _ => (null(), 0),
            };

            let ok = unsafe {
                WinHttpSendRequest(req.0, hptr, hlen, bptr, blen, blen, 0) != 0
                    && WinHttpReceiveResponse(req.0, null_mut()) != 0
            };
            if !ok {
                return Err("HTTP request failed".to_owned());
            }

            let mut status: u32 = 0;
            let mut status_len = std::mem::size_of::<u32>() as u32;
            unsafe {
                WinHttpQueryHeaders(
                    req.0,
                    WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
                    null(),
                    &mut status as *mut _ as *mut c_void,
                    &mut status_len,
                    null_mut(),
                );
            }
            let _ = WINHTTP_ADDREQ_FLAG_ADD;
            Ok(Response {
                status: status as u16,
                _conn: conn,
                req,
            })
        }
    }

    pub struct Response {
        status: u16,
        _conn: Handle,
        req: Handle,
    }

    impl Response {
        pub fn status(&self) -> u16 {
            self.status
        }

        pub fn header(&self, name: &str) -> Option<String> {
            self.header_all(name).into_iter().next()
        }

        pub fn header_all(&self, name: &str) -> Vec<String> {
            let name_w = to_wide(name);
            let mut out = Vec::new();
            let mut index: u32 = 0;
            loop {
                let mut buf = [0u16; 1024];
                let mut byte_len = (buf.len() * 2) as u32;
                let ok = unsafe {
                    WinHttpQueryHeaders(
                        self.req.0,
                        WINHTTP_QUERY_CUSTOM,
                        name_w.as_ptr(),
                        buf.as_mut_ptr() as *mut c_void,
                        &mut byte_len,
                        &mut index,
                    )
                };
                if ok == 0 {
                    break;
                }
                let units = (byte_len as usize / 2).min(buf.len());
                let s = String::from_utf16_lossy(&buf[..units]);
                let trimmed = s.trim_end_matches('\0');
                if !trimmed.is_empty() {
                    out.push(trimmed.to_owned());
                }
                if index == 0 || out.len() >= 64 {
                    break;
                }
            }
            out
        }

        pub fn set_cookies(&self) -> Vec<String> {
            self.header_all("Set-Cookie")
        }

        pub fn into_reader(self) -> ResponseReader {
            ResponseReader { resp: self }
        }

        pub fn into_string(self) -> Result<String, String> {
            let mut bytes = Vec::new();
            self.into_reader()
                .take(8 * 1024 * 1024)
                .read_to_end(&mut bytes)
                .map_err(|e| format!("read failed: {e}"))?;
            String::from_utf8(bytes).map_err(|e| format!("invalid utf8: {e}"))
        }

        pub fn into_json<T: serde::de::DeserializeOwned>(self) -> Result<T, String> {
            let mut bytes = Vec::new();
            self.into_reader()
                .take(8 * 1024 * 1024)
                .read_to_end(&mut bytes)
                .map_err(|e| format!("read failed: {e}"))?;
            serde_json::from_slice(&bytes).map_err(|e| format!("bad JSON: {e}"))
        }
    }

    pub struct ResponseReader {
        resp: Response,
    }

    impl Read for ResponseReader {
        fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
            if out.is_empty() {
                return Ok(0);
            }
            let mut got: u32 = 0;
            let ok = unsafe {
                WinHttpReadData(
                    self.resp.req.0,
                    out.as_mut_ptr() as *mut c_void,
                    out.len().min(u32::MAX as usize) as u32,
                    &mut got,
                )
            };
            if ok == 0 {
                return Err(io::Error::new(
                    io::ErrorKind::Other,
                    "WinHttpReadData failed",
                ));
            }
            Ok(got as usize)
        }
    }
}

#[cfg(not(windows))]
mod unix {
    use std::collections::HashMap;
    use std::ffi::{c_char, c_int, c_long, c_void, CStr, CString};
    use std::io::{self, Cursor, Read};
    use std::ptr::null_mut;
    use std::sync::{Mutex, Once};

    #[link(name = "curl")]
    extern "C" {
        fn curl_global_init(flags: c_long) -> c_int;
        fn curl_easy_init() -> *mut c_void;
        fn curl_easy_reset(curl: *mut c_void);
        fn curl_easy_cleanup(curl: *mut c_void);
        fn curl_easy_perform(curl: *mut c_void) -> c_int;
        fn curl_easy_strerror(code: c_int) -> *const c_char;
        fn curl_easy_setopt(curl: *mut c_void, option: c_int, ...) -> c_int;
        fn curl_easy_getinfo(curl: *mut c_void, info: c_int, ...) -> c_int;
        fn curl_slist_append(list: *mut c_void, string: *const c_char) -> *mut c_void;
        fn curl_slist_free_all(list: *mut c_void);
    }

    const CURL_GLOBAL_DEFAULT: c_long = 3; // CURL_GLOBAL_SSL | CURL_GLOBAL_WIN32
    const CURLE_OK: c_int = 0;

    const CURLOPT_WRITEDATA: c_int = 10001;
    const CURLOPT_URL: c_int = 10002;
    const CURLOPT_WRITEFUNCTION: c_int = 20011;
    const CURLOPT_POSTFIELDS: c_int = 10015;
    const CURLOPT_HTTPHEADER: c_int = 10023;
    const CURLOPT_HEADERDATA: c_int = 10029;
    const CURLOPT_POST: c_int = 47;
    const CURLOPT_FOLLOWLOCATION: c_int = 52;
    const CURLOPT_MAXREDIRS: c_int = 68;
    const CURLOPT_HEADERFUNCTION: c_int = 20079;
    const CURLOPT_NOSIGNAL: c_int = 99;
    const CURLOPT_POSTFIELDSIZE_LARGE: c_int = 30120;
    const CURLOPT_TIMEOUT_MS: c_int = 155;
    const CURLOPT_CONNECTTIMEOUT_MS: c_int = 156;
    const CURLOPT_PROTOCOLS_STR: c_int = 10318;
    const CURLOPT_REDIR_PROTOCOLS_STR: c_int = 10319;
    const CURLINFO_RESPONSE_CODE: c_int = 0x200000 + 2;

    const MAX_RESPONSE_BYTES: usize = 16 * 1024 * 1024;

    static CURL_INIT: Once = Once::new();

    struct CurlHandle(*mut c_void);
    unsafe impl Send for CurlHandle {}

    impl Drop for CurlHandle {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe {
                    curl_easy_cleanup(self.0);
                }
            }
        }
    }

    struct Slist(*mut c_void);
    impl Drop for Slist {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe {
                    curl_slist_free_all(self.0);
                }
            }
        }
    }

    struct WriteState {
        bytes: Vec<u8>,
        overflow: bool,
    }

    unsafe extern "C" fn write_cb(
        ptr: *mut c_char,
        size: usize,
        nmemb: usize,
        userdata: *mut c_void,
    ) -> usize {
        let Some(total) = size.checked_mul(nmemb) else {
            return 0;
        };
        if total == 0 || ptr.is_null() || userdata.is_null() {
            return total;
        }
        let state = &mut *(userdata as *mut WriteState);
        if state.bytes.len().saturating_add(total) > MAX_RESPONSE_BYTES {
            state.overflow = true;
            return 0;
        }
        let slice = std::slice::from_raw_parts(ptr as *const u8, total);
        state.bytes.extend_from_slice(slice);
        total
    }

    unsafe extern "C" fn header_cb(
        ptr: *mut c_char,
        size: usize,
        nmemb: usize,
        userdata: *mut c_void,
    ) -> usize {
        let Some(total) = size.checked_mul(nmemb) else {
            return 0;
        };
        if total == 0 || ptr.is_null() || userdata.is_null() {
            return total;
        }
        let headers = &mut *(userdata as *mut HashMap<String, Vec<String>>);
        let slice = std::slice::from_raw_parts(ptr as *const u8, total);
        if let Ok(line) = std::str::from_utf8(slice) {
            if let Some((k, v)) = parse_header_line(line) {
                headers.entry(k).or_default().push(v);
            }
        }
        total
    }

    pub(crate) fn parse_header_line(line: &str) -> Option<(String, String)> {
        let trimmed = line.trim_end_matches(&['\r', '\n'][..]);
        if trimmed.is_empty() || trimmed.starts_with("HTTP/") {
            return None;
        }
        let (k, v) = trimmed.split_once(':')?;
        let key = k.trim().to_ascii_lowercase();
        let val = v.trim().to_owned();
        (!key.is_empty()).then_some((key, val))
    }

    /// Lightweight OS-native HTTP/TLS client backed by system `libcurl` (zero bundled TLS/certs).
    /// Pools easy handles per `Client` so keep-alive TCP/TLS connections are reused across chunks.
    pub struct Client {
        pool: Mutex<Vec<CurlHandle>>,
    }

    impl Client {
        pub fn new() -> Self {
            CURL_INIT.call_once(|| unsafe {
                curl_global_init(CURL_GLOBAL_DEFAULT);
            });
            Self {
                pool: Mutex::new(Vec::new()),
            }
        }

        fn checkout(&self) -> Result<CurlHandle, String> {
            if let Some(h) = self.pool.lock().unwrap_or_else(|e| e.into_inner()).pop() {
                unsafe {
                    curl_easy_reset(h.0);
                }
                return Ok(h);
            }
            let raw = unsafe { curl_easy_init() };
            if raw.is_null() {
                return Err("curl_easy_init failed".to_owned());
            }
            Ok(CurlHandle(raw))
        }

        fn checkin(&self, handle: CurlHandle) {
            let mut pool = self.pool.lock().unwrap_or_else(|e| e.into_inner());
            if pool.len() < 4 {
                pool.push(handle);
            }
        }

        pub fn get(&self, url: &str) -> Request<'_> {
            Request {
                client: self,
                is_post: false,
                url: url.to_owned(),
                headers: Vec::new(),
            }
        }

        pub fn post(&self, url: &str) -> Request<'_> {
            Request {
                client: self,
                is_post: true,
                url: url.to_owned(),
                headers: Vec::new(),
            }
        }
    }

    pub struct Request<'a> {
        client: &'a Client,
        is_post: bool,
        url: String,
        headers: Vec<(String, String)>,
    }

    impl<'a> Request<'a> {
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
            let (secure, _, _, _) = super::parse_url(&self.url)?;
            if !secure {
                return Err("refusing non-HTTPS URL".to_owned());
            }
            let url_c = CString::new(self.url.as_str()).map_err(|_| "invalid URL".to_owned())?;
            let handle = self.client.checkout()?;

            let mut slist = Slist(null_mut());
            for (k, v) in &self.headers {
                super::validate_header(k, v)?;
                let line = format!("{k}: {v}");
                let c = CString::new(line).map_err(|_| "invalid header".to_owned())?;
                let next = unsafe { curl_slist_append(slist.0, c.as_ptr()) };
                if next.is_null() {
                    return Err("curl_slist_append failed".to_owned());
                }
                slist.0 = next;
            }

            let mut write_state = WriteState {
                bytes: Vec::new(),
                overflow: false,
            };
            let mut headers: HashMap<String, Vec<String>> = HashMap::new();
            let https_only = b"https\0";

            let code = unsafe {
                curl_easy_setopt(handle.0, CURLOPT_URL, url_c.as_ptr());
                curl_easy_setopt(handle.0, CURLOPT_NOSIGNAL, 1 as c_long);
                curl_easy_setopt(handle.0, CURLOPT_FOLLOWLOCATION, 1 as c_long);
                curl_easy_setopt(handle.0, CURLOPT_MAXREDIRS, 5 as c_long);
                curl_easy_setopt(handle.0, CURLOPT_PROTOCOLS_STR, https_only.as_ptr());
                curl_easy_setopt(handle.0, CURLOPT_REDIR_PROTOCOLS_STR, https_only.as_ptr());
                curl_easy_setopt(handle.0, CURLOPT_CONNECTTIMEOUT_MS, 5000 as c_long);
                curl_easy_setopt(handle.0, CURLOPT_TIMEOUT_MS, 20000 as c_long);
                if !slist.0.is_null() {
                    curl_easy_setopt(handle.0, CURLOPT_HTTPHEADER, slist.0);
                }
                if self.is_post {
                    curl_easy_setopt(handle.0, CURLOPT_POST, 1 as c_long);
                    if let Some(b) = body {
                        curl_easy_setopt(handle.0, CURLOPT_POSTFIELDS, b.as_ptr());
                        curl_easy_setopt(handle.0, CURLOPT_POSTFIELDSIZE_LARGE, b.len() as i64);
                    } else {
                        curl_easy_setopt(handle.0, CURLOPT_POSTFIELDS, b"\0".as_ptr());
                        curl_easy_setopt(handle.0, CURLOPT_POSTFIELDSIZE_LARGE, 0i64);
                    }
                }
                curl_easy_setopt(
                    handle.0,
                    CURLOPT_WRITEFUNCTION,
                    write_cb as unsafe extern "C" fn(*mut c_char, usize, usize, *mut c_void) -> usize,
                );
                curl_easy_setopt(
                    handle.0,
                    CURLOPT_WRITEDATA,
                    &mut write_state as *mut WriteState as *mut c_void,
                );
                curl_easy_setopt(
                    handle.0,
                    CURLOPT_HEADERFUNCTION,
                    header_cb
                        as unsafe extern "C" fn(*mut c_char, usize, usize, *mut c_void) -> usize,
                );
                curl_easy_setopt(
                    handle.0,
                    CURLOPT_HEADERDATA,
                    &mut headers as *mut HashMap<String, Vec<String>> as *mut c_void,
                );
                curl_easy_perform(handle.0)
            };

            let mut status: c_long = 0;
            if code == CURLE_OK {
                unsafe {
                    curl_easy_getinfo(handle.0, CURLINFO_RESPONSE_CODE, &mut status);
                }
            }
            drop(slist);

            if code != CURLE_OK {
                if write_state.overflow {
                    return Err("HTTP response exceeded 16 MB limit".to_owned());
                }
                let msg = unsafe {
                    let p = curl_easy_strerror(code);
                    if p.is_null() {
                        format!("curl error {code}")
                    } else {
                        CStr::from_ptr(p).to_string_lossy().into_owned()
                    }
                };
                return Err(format!("HTTP request failed: {msg}"));
            }

            self.client.checkin(handle);
            Ok(Response {
                status: status.clamp(0, u16::MAX as c_long) as u16,
                headers,
                body: write_state.bytes,
            })
        }
    }

    pub struct Response {
        status: u16,
        headers: HashMap<String, Vec<String>>,
        body: Vec<u8>,
    }

    impl Response {
        pub fn status(&self) -> u16 {
            self.status
        }

        pub fn header(&self, name: &str) -> Option<String> {
            self.headers
                .get(&name.to_ascii_lowercase())
                .and_then(|v| v.first())
                .cloned()
        }

        pub fn header_all(&self, name: &str) -> Vec<String> {
            self.headers
                .get(&name.to_ascii_lowercase())
                .cloned()
                .unwrap_or_default()
        }

        pub fn set_cookies(&self) -> Vec<String> {
            self.header_all("set-cookie")
        }

        pub fn into_reader(self) -> ResponseReader {
            ResponseReader {
                cursor: Cursor::new(self.body),
            }
        }

        pub fn into_string(self) -> Result<String, String> {
            let mut bytes = Vec::new();
            self.into_reader()
                .take(8 * 1024 * 1024)
                .read_to_end(&mut bytes)
                .map_err(|e| format!("read failed: {e}"))?;
            String::from_utf8(bytes).map_err(|e| format!("invalid utf8: {e}"))
        }

        pub fn into_json<T: serde::de::DeserializeOwned>(self) -> Result<T, String> {
            let mut bytes = Vec::new();
            self.into_reader()
                .take(8 * 1024 * 1024)
                .read_to_end(&mut bytes)
                .map_err(|e| format!("read failed: {e}"))?;
            serde_json::from_slice(&bytes).map_err(|e| format!("bad JSON: {e}"))
        }
    }

    pub struct ResponseReader {
        cursor: Cursor<Vec<u8>>,
    }

    impl Read for ResponseReader {
        fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
            self.cursor.read(out)
        }
    }
}

#[cfg(windows)]
pub use win::{Client, Response};

#[cfg(not(windows))]
pub use unix::{Client, Response};

pub(crate) fn validate_header(name: &str, value: &str) -> Result<(), String> {
    if name.is_empty()
        || name.chars().any(|c| c == ':' || c.is_whitespace() || c.is_control())
        || value.chars().any(|c| c == '\r' || c == '\n' || c == '\0' || (c.is_control() && c != '\t'))
    {
        return Err("invalid HTTP header".to_owned());
    }
    Ok(())
}

pub(crate) fn parse_url(url: &str) -> Result<(bool, String, u16, String), String> {
    let (secure, rest) = if let Some(r) = url.strip_prefix("https://") {
        (true, r)
    } else if let Some(r) = url.strip_prefix("http://") {
        (false, r)
    } else {
        return Err(format!("unsupported URL: {url}"));
    };
    let (authority, path) = match rest.find('/') {
        Some(idx) => (&rest[..idx], &rest[idx..]),
        None => (rest, "/"),
    };
    let (host, port) = match authority.rsplit_once(':') {
        Some((h, p)) if !h.contains(']') || authority.contains("]:") => (
            h.trim_matches(|c| c == '[' || c == ']'),
            p.parse::<u16>().map_err(|_| "bad port")?,
        ),
        _ => (authority, if secure { 443 } else { 80 }),
    };
    Ok((secure, host.to_owned(), port, path.to_owned()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_https_and_http_urls() {
        assert_eq!(
            parse_url("https://music.youtube.com/youtubei/v1/player?prettyPrint=false").unwrap(),
            (
                true,
                "music.youtube.com".to_owned(),
                443,
                "/youtubei/v1/player?prettyPrint=false".to_owned()
            )
        );
        assert_eq!(
            parse_url("http://127.0.0.1:8080/test").unwrap(),
            (false, "127.0.0.1".to_owned(), 8080, "/test".to_owned())
        );
    }

    #[cfg(not(windows))]
    #[test]
    fn parses_curl_header_lines_case_insensitively() {
        assert_eq!(
            unix::parse_header_line("Content-Range: bytes 0-1023/9999\r\n"),
            Some(("content-range".to_owned(), "bytes 0-1023/9999".to_owned()))
        );
        assert_eq!(unix::parse_header_line("HTTP/2 206\r\n"), None);
        assert_eq!(unix::parse_header_line("\r\n"), None);
    }

    #[test]
    fn rejects_header_injection_chars() {
        assert!(validate_header("User-Agent", "Mozilla/5.0").is_ok());
        assert!(validate_header("Bad:Name", "val").is_err());
        assert!(validate_header("X-Test", "ok\r\nInjected: 1").is_err());
        assert!(validate_header("X-Test", "ok\0val").is_err());
        assert!(validate_header("", "val").is_err());
    }
}
