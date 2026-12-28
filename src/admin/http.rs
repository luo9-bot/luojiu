//! 管理后台的最小 HTTP 服务。
//!
//! 插件卸载前必须保证没有任何线程还在执行插件代码。原先后台使用 tiny_http 的
//! `Server`：它内部会另外起 accept 线程与固定数量的线程池线程，而且这些线程
//! 没有可 join 的句柄，释放 `Server` 后仍会继续运行数秒，导致宿主卸载动态库时
//! 进程崩溃。这里改为插件自己持有监听 socket、每个连接都经 `logging::spawn`
//! 登记线程，停止时由全局退出信号唤醒并等待全部线程结束。
//!
//! 只实现管理后台实际用到的能力：HTTP/1.1 请求行与响应头、Content-Length
//! 请求体、`Method` / `Header` / `Response` 类型；每个响应都以
//! `Connection: close` 结束，调用方（浏览器 / fetch）会按需重新建立连接。

use std::io::{Cursor, Read, Write};
use std::net::TcpStream;
use std::time::{Duration, Instant};

const READ_TIMEOUT: Duration = Duration::from_millis(250);
const REQUEST_DEADLINE: Duration = Duration::from_secs(10);
const WRITE_TIMEOUT: Duration = Duration::from_secs(5);
const MAX_HEAD_BYTES: usize = 64 * 1024;
const MAX_BODY_BYTES: usize = 64 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Method {
    Get,
    Post,
    Put,
    Delete,
    Options,
    Other,
}

impl Method {
    fn parse(raw: &str) -> Self {
        match raw {
            "GET" => Self::Get,
            "POST" => Self::Post,
            "PUT" => Self::Put,
            "DELETE" => Self::Delete,
            "OPTIONS" => Self::Options,
            _ => Self::Other,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct StatusCode(pub u16);

impl From<u16> for StatusCode {
    fn from(code: u16) -> Self {
        Self(code)
    }
}

#[derive(Debug, Clone)]
pub(crate) struct HeaderField(String);

impl HeaderField {
    pub(crate) fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Debug, Clone)]
pub(crate) struct HeaderValue(String);

impl HeaderValue {
    pub(crate) fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Debug, Clone)]
pub(crate) struct Header {
    pub(crate) field: HeaderField,
    pub(crate) value: HeaderValue,
}

impl Header {
    pub(crate) fn from_bytes(name: &str, value: &str) -> Result<Self, ()> {
        if name.is_empty()
            || name
                .bytes()
                .any(|byte| byte == b'\r' || byte == b'\n' || byte == b':')
            || value.bytes().any(|byte| byte == b'\r' || byte == b'\n')
        {
            return Err(());
        }
        Ok(Self {
            field: HeaderField(name.to_string()),
            value: HeaderValue(value.to_string()),
        })
    }
}

pub(crate) struct Response<R> {
    status_code: StatusCode,
    headers: Vec<Header>,
    body: R,
}

impl Response<Cursor<Vec<u8>>> {
    pub(crate) fn from_string<S: AsRef<str>>(data: S) -> Self {
        Self {
            status_code: StatusCode(200),
            headers: Vec::new(),
            body: Cursor::new(data.as_ref().as_bytes().to_vec()),
        }
    }

    pub(crate) fn from_data<D: Into<Vec<u8>>>(data: D) -> Self {
        Self {
            status_code: StatusCode(200),
            headers: Vec::new(),
            body: Cursor::new(data.into()),
        }
    }
}

impl<R> Response<R> {
    pub(crate) fn with_status_code<S: Into<StatusCode>>(mut self, code: S) -> Self {
        self.status_code = code.into();
        self
    }

    pub(crate) fn with_header(mut self, header: Header) -> Self {
        self.headers.push(header);
        self
    }

    #[cfg(test)]
    pub(crate) fn status_code(&self) -> StatusCode {
        self.status_code
    }
}

pub(crate) struct Request {
    stream: TcpStream,
    method: Method,
    url: String,
    headers: Vec<Header>,
    body: Cursor<Vec<u8>>,
}

impl Request {
    pub(crate) fn method(&self) -> &Method {
        &self.method
    }

    pub(crate) fn url(&self) -> &str {
        &self.url
    }

    pub(crate) fn headers(&self) -> &[Header] {
        &self.headers
    }

    pub(crate) fn as_reader(&mut self) -> &mut dyn Read {
        &mut self.body
    }

    pub(crate) fn respond(mut self, response: Response<Cursor<Vec<u8>>>) -> Result<(), String> {
        let body = response.body.into_inner();
        let status = response.status_code.0;
        let mut head = format!("HTTP/1.1 {} {}\r\n", status, reason(status));
        for header in &response.headers {
            head.push_str(header.field.as_str());
            head.push_str(": ");
            head.push_str(header.value.as_str());
            head.push_str("\r\n");
        }
        head.push_str(&format!(
            "Content-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        ));
        self.stream
            .write_all(head.as_bytes())
            .map_err(|error| format!("写入响应头失败: {error}"))?;
        self.stream
            .write_all(&body)
            .map_err(|error| format!("写入响应体失败: {error}"))?;
        self.stream
            .flush()
            .map_err(|error| format!("刷新响应失败: {error}"))
    }
}

/// 读取并解析一个完整 HTTP 请求；插件退出时返回 `Ok(None)`。
pub(crate) fn read_request(mut stream: TcpStream) -> Result<Option<Request>, String> {
    stream
        .set_read_timeout(Some(READ_TIMEOUT))
        .map_err(|error| format!("设置读超时失败: {error}"))?;
    stream
        .set_write_timeout(Some(WRITE_TIMEOUT))
        .map_err(|error| format!("设置写超时失败: {error}"))?;
    let started = Instant::now();
    let mut buffer = Vec::new();
    let head_end = loop {
        if let Some(position) = find_header_end(&buffer) {
            break position;
        }
        if buffer.len() > MAX_HEAD_BYTES {
            return Err("请求头过大".to_string());
        }
        if !read_more(&mut stream, &mut buffer, started)? {
            return Ok(None);
        }
    };

    let head_text = String::from_utf8_lossy(&buffer[..head_end]);
    let mut lines = head_text.split("\r\n");
    let request_line = lines.next().ok_or_else(|| "请求行缺失".to_string())?;
    let mut parts = request_line.split_whitespace();
    let method = Method::parse(parts.next().ok_or_else(|| "请求方法缺失".to_string())?);
    let url = parts
        .next()
        .ok_or_else(|| "请求路径缺失".to_string())?
        .to_string();
    let mut headers = Vec::new();
    for line in lines {
        if line.is_empty() {
            continue;
        }
        let (name, value) = line
            .split_once(':')
            .ok_or_else(|| "请求头格式错误".to_string())?;
        let header = Header::from_bytes(name.trim(), value.trim())
            .map_err(|_| "请求头包含非法字符".to_string())?;
        headers.push(header);
    }

    if headers.iter().any(|header| {
        header
            .field
            .as_str()
            .eq_ignore_ascii_case("transfer-encoding")
    }) {
        return Err("不支持 Transfer-Encoding 请求体".to_string());
    }
    let content_length = headers
        .iter()
        .find(|header| header.field.as_str().eq_ignore_ascii_case("content-length"))
        .and_then(|header| header.value.as_str().parse::<usize>().ok())
        .unwrap_or(0);
    if content_length > MAX_BODY_BYTES {
        return Err("请求体过大".to_string());
    }

    let mut body = buffer[(head_end + 4)..].to_vec();
    while body.len() < content_length {
        if !read_more(&mut stream, &mut body, started)? {
            return Ok(None);
        }
    }
    body.truncate(content_length);

    Ok(Some(Request {
        stream,
        method,
        url,
        headers,
        body: Cursor::new(body),
    }))
}

fn read_more(
    stream: &mut TcpStream,
    buffer: &mut Vec<u8>,
    started: Instant,
) -> Result<bool, String> {
    let mut chunk = [0_u8; 4096];
    loop {
        if !crate::shutdown::is_running() {
            return Ok(false);
        }
        if started.elapsed() > REQUEST_DEADLINE {
            // 空闲连接超时视为没有请求，不当作异常记日志
            return Ok(false);
        }
        match stream.read(&mut chunk) {
            Ok(0) => {
                if buffer.is_empty() {
                    return Ok(false);
                }
                return Err("连接在请求完成前关闭".to_string());
            }
            Ok(read) => {
                buffer.extend_from_slice(&chunk[..read]);
                return Ok(true);
            }
            Err(error)
                if error.kind() == std::io::ErrorKind::WouldBlock
                    || error.kind() == std::io::ErrorKind::TimedOut =>
            {
                continue;
            }
            Err(error) => return Err(format!("读取请求失败: {error}")),
        }
    }
}

fn find_header_end(buffer: &[u8]) -> Option<usize> {
    buffer.windows(4).position(|window| window == b"\r\n\r\n")
}

fn reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        201 => "Created",
        204 => "No Content",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        409 => "Conflict",
        413 => "Payload Too Large",
        500 => "Internal Server Error",
        _ => "OK",
    }
}
