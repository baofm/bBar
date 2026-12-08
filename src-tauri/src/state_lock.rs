use crate::storage::Result;
use std::sync::{Mutex, MutexGuard};

// A failed mutation may have broken invariants. Report it without reusing the
// poisoned state or panicking again in every later request.
pub fn lock<'a, T>(mutex: &'a Mutex<T>, name: &str) -> Result<MutexGuard<'a, T>> {
    mutex.lock().map_err(|_| {
        crate::host_error!("核心状态锁已中毒：{name}");
        format!("{name} 状态异常，请重启 bBar 后重试")
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn poisoned_state_returns_an_error_without_cascading_panics() {
        let mutex = Mutex::new(0);
        let _ = std::panic::catch_unwind(|| {
            let _guard = mutex.lock().unwrap();
            panic!("failed mutation");
        });
        assert!(lock(&mutex, "测试").is_err());
        assert!(lock(&mutex, "测试").is_err());
    }
}
