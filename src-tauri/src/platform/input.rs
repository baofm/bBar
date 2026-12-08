use crate::sdk::{Error, Result};
use core_graphics::{
    event::{CGEvent, CGEventFlags, CGEventTapLocation, CGEventType, CGMouseButton},
    event_source::{CGEventSource, CGEventSourceStateID},
};
use serde_json::Value;

fn key(name: &str) -> Result<(u16, CGEventFlags)> {
    let modifier = match name {
        "CTRL" => (59, CGEventFlags::CGEventFlagControl),
        "SHIFT" => (56, CGEventFlags::CGEventFlagShift),
        "ALT" | "OPTION" => (58, CGEventFlags::CGEventFlagAlternate),
        "WIN" | "CMD" | "COMMAND" | "META" => (55, CGEventFlags::CGEventFlagCommand),
        _ => {
            let code = match name {
                "A" => 0,
                "S" => 1,
                "D" => 2,
                "F" => 3,
                "H" => 4,
                "G" => 5,
                "Z" => 6,
                "X" => 7,
                "C" => 8,
                "V" => 9,
                "B" => 11,
                "Q" => 12,
                "W" => 13,
                "E" => 14,
                "R" => 15,
                "Y" => 16,
                "T" => 17,
                "1" => 18,
                "2" => 19,
                "3" => 20,
                "4" => 21,
                "6" => 22,
                "5" => 23,
                "9" => 25,
                "7" => 26,
                "8" => 28,
                "0" => 29,
                "O" => 31,
                "U" => 32,
                "I" => 34,
                "P" => 35,
                "ENTER" => 36,
                "L" => 37,
                "J" => 38,
                "K" => 40,
                "N" => 45,
                "M" => 46,
                "TAB" => 48,
                "SPACE" => 49,
                "BACKSPACE" => 51,
                "ESC" => 53,
                "LEFT" => 123,
                "RIGHT" => 124,
                "DOWN" => 125,
                "UP" => 126,
                _ => return Err(Error::invalid("不支持此按键")),
            };
            (code, CGEventFlags::empty())
        }
    };
    Ok(modifier)
}
pub fn simulate(value: &Value) -> Result<()> {
    crate::platform::accessibility::require()?;
    let source = CGEventSource::new(CGEventSourceStateID::CombinedSessionState)
        .map_err(|_| Error::new("IO_ERROR", "无法创建输入事件源"))?;
    let event = |code, down| {
        CGEvent::new_keyboard_event(source.clone(), code, down)
            .map_err(|_| Error::new("IO_ERROR", "无法创建键盘事件"))
    };
    let mut events = Vec::new();
    match value.get("type").and_then(Value::as_str) {
        Some("keys") => {
            let names: Vec<String> =
                serde_json::from_value(value.get("keys").cloned().unwrap_or(Value::Null))
                    .map_err(|e| Error::invalid(e.to_string()))?;
            if names.is_empty() || names.len() > 8 {
                return Err(Error::invalid("组合键应为1～8个"));
            }
            let keys = names
                .iter()
                .map(|name| key(&name.to_ascii_uppercase()))
                .collect::<Result<Vec<_>>>()?;
            let mut flags = CGEventFlags::empty();
            for (code, modifier) in &keys {
                flags.insert(*modifier);
                let down = event(*code, true)?;
                down.set_flags(flags);
                events.push(down);
            }
            for (code, modifier) in keys.iter().rev() {
                flags.remove(*modifier);
                let up = event(*code, false)?;
                up.set_flags(flags);
                events.push(up);
            }
        }
        Some("text") => {
            let text = value
                .get("text")
                .and_then(Value::as_str)
                .ok_or_else(|| Error::invalid("缺少 text"))?;
            if text.len() > 65536 {
                return Err(Error::limit("模拟输入文本过长"));
            }
            for character in text.chars() {
                let down = event(0, true)?;
                down.set_string(&character.to_string());
                events.push(down);
                events.push(event(0, false)?);
            }
        }
        Some("mouse") => {
            let x = value
                .get("x")
                .and_then(Value::as_i64)
                .and_then(|v| i32::try_from(v).ok())
                .ok_or_else(|| Error::invalid("缺少整数 x"))?;
            let y = value
                .get("y")
                .and_then(Value::as_i64)
                .and_then(|v| i32::try_from(v).ok())
                .ok_or_else(|| Error::invalid("缺少整数 y"))?;
            let point = crate::platform::screen::logical_point(x, y)?;
            let kinds = if value.get("click").and_then(Value::as_bool) == Some(true) {
                vec![CGEventType::LeftMouseDown, CGEventType::LeftMouseUp]
            } else {
                vec![CGEventType::MouseMoved]
            };
            for kind in kinds {
                events.push(
                    CGEvent::new_mouse_event(source.clone(), kind, point, CGMouseButton::Left)
                        .map_err(|_| Error::new("IO_ERROR", "无法创建鼠标事件"))?,
                );
            }
        }
        _ => return Err(Error::invalid("未知输入类型")),
    }
    for event in events {
        event.post(CGEventTapLocation::HID);
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn command_and_control_remain_distinct() {
        assert_eq!(key("CMD").unwrap().0, 55);
        assert_eq!(key("CTRL").unwrap().0, 59);
        assert_eq!(key("V").unwrap().0, 9);
        assert!(key("INVALID").is_err());
    }
    #[test]
    fn denied_access_never_posts_input_events() {
        if !crate::platform::accessibility::allowed() {
            assert_eq!(
                simulate(&serde_json::json!({"type":"text","text":""}))
                    .unwrap_err()
                    .code,
                "PERMISSION_DENIED"
            );
        }
    }
}
