use crate::{
    models::ActivePlugin,
    sdk::{Error, Result},
};
use serde_json::Value;

pub fn host(namespace: &str, key: &str, method: &str, value: Option<&str>) -> Result<Value> {
    operation(&format!("bbar/{namespace}/host/{key}"), method, value)
}

pub fn request(
    namespace: &str,
    active: &ActivePlugin,
    method: &str,
    payload: Value,
) -> Result<Value> {
    if !active.permissions.iter().any(|p| p == "credentials:store") {
        return Err(Error::denied());
    }
    let key = payload
        .get("key")
        .and_then(Value::as_str)
        .ok_or_else(|| Error::invalid("缺少 key"))?;
    if !crate::plugins::identifier(key) {
        return Err(Error::invalid("凭据键格式无效"));
    }
    let target = format!("bbar/{namespace}/{}/{}", active.plugin_id, key);
    operation(
        &target,
        method,
        payload.get("value").and_then(Value::as_str),
    )
}

#[cfg(windows)]
fn operation(target: &str, method: &str, value: Option<&str>) -> Result<Value> {
    use windows::{
        Win32::Security::Credentials::*,
        core::{PCWSTR, PWSTR},
    };
    let mut name = target.encode_utf16().chain([0]).collect::<Vec<_>>();
    let fail = |e: windows::core::Error| Error::new("IO_ERROR", e.to_string());
    unsafe {
        match method {
            "credentials.set" => {
                let bytes = value
                    .ok_or_else(|| Error::invalid("缺少 value"))?
                    .as_bytes();
                if bytes.len() > 2560 {
                    return Err(Error::limit("凭据最多2560字节"));
                }
                let credential = CREDENTIALW {
                    Type: CRED_TYPE_GENERIC,
                    TargetName: PWSTR(name.as_mut_ptr()),
                    CredentialBlobSize: bytes.len() as u32,
                    CredentialBlob: bytes.as_ptr() as *mut u8,
                    Persist: CRED_PERSIST_LOCAL_MACHINE,
                    ..Default::default()
                };
                CredWriteW(&credential, 0).map_err(fail)?;
                Ok(Value::Null)
            }
            "credentials.get" => {
                let mut pointer = std::ptr::null_mut();
                if let Err(error) =
                    CredReadW(PCWSTR(name.as_ptr()), CRED_TYPE_GENERIC, None, &mut pointer)
                {
                    if error.code().0 as u32 == 0x80070490 {
                        return Ok(Value::Null);
                    }
                    return Err(fail(error));
                }
                let data = if (*pointer).CredentialBlobSize == 0 {
                    Vec::new()
                } else {
                    std::slice::from_raw_parts(
                        (*pointer).CredentialBlob,
                        (*pointer).CredentialBlobSize as usize,
                    )
                    .to_vec()
                };
                CredFree(pointer.cast());
                Ok(serde_json::json!(
                    String::from_utf8(data).map_err(|_| Error::new("IO_ERROR", "凭据编码损坏"))?
                ))
            }
            "credentials.remove" => {
                CredDeleteW(PCWSTR(name.as_ptr()), CRED_TYPE_GENERIC, None).map_err(fail)?;
                Ok(Value::Null)
            }
            _ => Err(Error::new("UNSUPPORTED", "未知凭据操作")),
        }
    }
}
#[cfg(not(any(windows, target_os = "macos")))]
fn operation(_: &str, _: &str, _: Option<&str>) -> Result<Value> {
    Err(Error::new("UNSUPPORTED", "当前凭据服务仅支持Windows"))
}

#[cfg(target_os = "macos")]
fn operation(target: &str, method: &str, value: Option<&str>) -> Result<Value> {
    crate::platform::keychain::operation(target, method, value)
}
