use serde::Serialize;
use std::{collections::HashMap, fmt, sync::Mutex};
use tokio_util::sync::CancellationToken;

#[derive(Debug, Clone, Serialize)]
pub struct Error {
    pub code: &'static str,
    pub message: String,
}
pub type Result<T> = std::result::Result<T, Error>;
impl Error {
    pub fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
    pub fn invalid(message: impl Into<String>) -> Self {
        Self::new("INVALID_ARGUMENT", message)
    }
    pub fn limit(message: impl Into<String>) -> Self {
        Self::new("LIMIT_EXCEEDED", message)
    }
    pub fn denied() -> Self {
        Self::new("PERMISSION_DENIED", "插件未获准使用此能力")
    }
    pub fn closed() -> Self {
        Self::new("SESSION_CLOSED", "插件会话已关闭")
    }
    pub fn cancelled() -> Self {
        Self::new("CANCELLED", "操作已取消")
    }
}
impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.message.fmt(f)
    }
}
impl From<String> for Error {
    fn from(message: String) -> Self {
        Self::new("IO_ERROR", message)
    }
}
impl From<&str> for Error {
    fn from(message: &str) -> Self {
        Self::invalid(message)
    }
}
impl From<std::io::Error> for Error {
    fn from(error: std::io::Error) -> Self {
        Self::new(
            if error.kind() == std::io::ErrorKind::NotFound {
                "NOT_FOUND"
            } else {
                "IO_ERROR"
            },
            error.to_string(),
        )
    }
}
struct Request {
    cancellation: CancellationToken,
    started: bool,
}
#[derive(Default)]
pub struct Requests {
    requests: Mutex<HashMap<String, Request>>,
}
impl Requests {
    pub fn prepare(&self, id: &str, session: &CancellationToken) -> Result<()> {
        if id.is_empty()
            || id.len() > 64
            || !id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
        {
            return Err(Error::invalid("请求 ID 无效"));
        }
        if session.is_cancelled() {
            return Err(Error::closed());
        }
        let mut requests = self.requests.lock().unwrap();
        if requests.contains_key(id) {
            return Err(Error::invalid("请求 ID 重复"));
        }
        if requests.len() >= 32 {
            return Err(Error::limit("待处理请求最多 32 个"));
        }
        requests.insert(
            id.into(),
            Request {
                cancellation: session.child_token(),
                started: false,
            },
        );
        Ok(())
    }
    pub fn start(&self, id: &str) -> Result<CancellationToken> {
        let mut requests = self.requests.lock().unwrap();
        let request = requests
            .get_mut(id)
            .ok_or_else(|| Error::invalid("请求未准备或已释放"))?;
        if request.started {
            return Err(Error::invalid("请求 ID 已使用"));
        }
        request.started = true;
        Ok(request.cancellation.clone())
    }
    pub fn cancel(&self, id: &str) {
        if let Some(request) = self.requests.lock().unwrap().get(id) {
            request.cancellation.cancel();
        }
    }
    pub fn release(&self, id: &str) {
        if let Some(request) = self.requests.lock().unwrap().remove(id) {
            request.cancellation.cancel();
        }
    }
    pub fn count(&self) -> usize {
        self.requests.lock().unwrap().len()
    }
    pub fn clear(&self) {
        for (_, request) in self.requests.lock().unwrap().drain() {
            request.cancellation.cancel();
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cancellation_before_start_is_retained_and_scoped() {
        let a = Requests::default();
        let b = Requests::default();
        let session = CancellationToken::new();
        a.prepare("same-id", &session).unwrap();
        b.prepare("same-id", &session).unwrap();
        a.cancel("same-id");
        assert!(a.start("same-id").unwrap().is_cancelled());
        assert!(!b.start("same-id").unwrap().is_cancelled());
        let running = b.requests.lock().unwrap()["same-id"].cancellation.clone();
        assert_eq!(b.count(), 1);
        b.clear();
        assert_eq!(b.count(), 0);
        assert!(running.is_cancelled());
        assert!(a.start("same-id").is_err());
        a.release("same-id");
        a.prepare("same-id", &session).unwrap();
        session.cancel();
        assert!(a.start("same-id").unwrap().is_cancelled());
        assert_eq!(
            a.prepare("new", &session).unwrap_err().code,
            "SESSION_CLOSED"
        );
    }
}
