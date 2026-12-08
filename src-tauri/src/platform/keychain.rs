use crate::sdk::{Error, Result};
use security_framework::passwords::{
    delete_generic_password, get_generic_password, set_generic_password,
};
use serde_json::{Value, json};

const SERVICE: &str = "dev.bbar.credentials";
const ITEM_NOT_FOUND: i32 = -25300;

fn io(error: security_framework::base::Error) -> Error {
    Error::new("IO_ERROR", format!("无法访问 macOS 钥匙串：{error}"))
}

pub fn operation(target: &str, method: &str, value: Option<&str>) -> Result<Value> {
    match method {
        "credentials.set" => {
            let bytes = value
                .ok_or_else(|| Error::invalid("缺少 value"))?
                .as_bytes();
            if bytes.len() > 2560 {
                return Err(Error::limit("凭据最多2560字节"));
            }
            set_generic_password(SERVICE, target, bytes).map_err(io)?;
            Ok(Value::Null)
        }
        "credentials.get" => match get_generic_password(SERVICE, target) {
            Ok(bytes) => Ok(json!(
                String::from_utf8(bytes).map_err(|_| Error::new("IO_ERROR", "凭据编码损坏"))?
            )),
            Err(error) if error.code() == ITEM_NOT_FOUND => Ok(Value::Null),
            Err(error) => Err(io(error)),
        },
        "credentials.remove" => {
            delete_generic_password(SERVICE, target).map_err(io)?;
            Ok(Value::Null)
        }
        _ => Err(Error::new("UNSUPPORTED", "未知凭据操作")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn invalid_requests_do_not_access_the_keychain() {
        assert!(operation("unused", "credentials.set", None).is_err());
        assert!(operation("unused", "credentials.set", Some(&"a".repeat(2561))).is_err());
        assert!(operation("unused", "invalid", None).is_err());
    }
    #[test]
    #[ignore = "requires an unlocked login keychain; creates and removes only a unique test credential"]
    fn isolated_keychain_roundtrip() {
        let target = format!("bbar/test-{}/host/roundtrip", uuid::Uuid::new_v4());
        struct Cleanup(String);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                let _ = delete_generic_password(SERVICE, &self.0);
            }
        }
        let _cleanup = Cleanup(target.clone());
        assert_eq!(
            operation(&target, "credentials.get", None).unwrap(),
            Value::Null
        );
        operation(&target, "credentials.set", Some("测试-secret")).unwrap();
        assert_eq!(
            operation(&target, "credentials.get", None).unwrap(),
            json!("测试-secret")
        );
        operation(&target, "credentials.set", Some("updated")).unwrap();
        assert_eq!(
            operation(&target, "credentials.get", None).unwrap(),
            json!("updated")
        );
        operation(&target, "credentials.remove", None).unwrap();
        assert_eq!(
            operation(&target, "credentials.get", None).unwrap(),
            Value::Null
        );
    }
}
