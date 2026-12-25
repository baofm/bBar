use crate::{
    commands::AppState,
    models::ActivePlugin,
    sdk::{Error, Result},
};
use block2::{DynBlock, RcBlock};
use objc2::{
    AnyThread, DefinedClass, define_class, msg_send,
    rc::Retained,
    runtime::{Bool, ProtocolObject},
};
use objc2_foundation::{NSArray, NSError, NSObject, NSObjectProtocol, NSSet, NSString};
use objc2_user_notifications::*;
use serde::Deserialize;
use serde_json::{Value, json};
use std::{cell::RefCell, collections::HashMap, sync::Mutex, time::Duration};
use tauri::{AppHandle, Manager};

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct Action {
    id: String,
    label: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Options {
    title: String,
    body: String,
    #[serde(default)]
    actions: Vec<Action>,
}
struct Owned {
    token: String,
    actions: Vec<Action>,
}
#[derive(Default)]
pub struct Notifications {
    items: Mutex<HashMap<String, Owned>>,
}
thread_local! { static DELEGATE: RefCell<Option<Retained<Delegate>>> = const { RefCell::new(None) }; }

define_class!(
    #[unsafe(super = NSObject)]
    #[ivars = AppHandle]
    struct Delegate;
    unsafe impl NSObjectProtocol for Delegate {}
    unsafe impl UNUserNotificationCenterDelegate for Delegate {
        #[unsafe(method(userNotificationCenter:willPresentNotification:withCompletionHandler:))]
        fn present(
            &self,
            _: &UNUserNotificationCenter,
            notification: &UNNotification,
            completion: &DynBlock<dyn Fn(UNNotificationPresentationOptions)>,
        ) {
            let id = notification.request().identifier().to_string();
            let live = self
                .ivars()
                .state::<AppState>()
                .notifications
                .items
                .lock()
                .unwrap()
                .contains_key(&id);
            completion.call((if live {
                UNNotificationPresentationOptions::Banner | UNNotificationPresentationOptions::List
            } else {
                UNNotificationPresentationOptions::empty()
            },));
        }
        #[unsafe(method(userNotificationCenter:didReceiveNotificationResponse:withCompletionHandler:))]
        fn response(
            &self,
            _: &UNUserNotificationCenter,
            response: &UNNotificationResponse,
            completion: &DynBlock<dyn Fn()>,
        ) {
            let id = response.notification().request().identifier().to_string();
            let action = response.actionIdentifier().to_string();
            let app = self.ivars().clone();
            let item = app
                .state::<AppState>()
                .notifications
                .items
                .lock()
                .unwrap()
                .remove(&id);
            if let Some(item) = item {
                if action != "com.apple.UNNotificationDismissActionIdentifier" {
                    let action = if action == "com.apple.UNNotificationDefaultActionIdentifier" {
                        "default"
                    } else {
                        &action
                    };
                    if (action == "default" || item.actions.iter().any(|entry| entry.id == action))
                        && let Some(page) = app.get_webview(&item.token)
                    {
                        let _ = page.eval(format!(
                            "window.__bbarNotification?.({})",
                            json!({"id":id,"action":action})
                        ));
                    }
                }
                refresh_categories(&app.state::<AppState>().notifications.items.lock().unwrap());
            }
            completion.call(());
        }
    }
);

pub fn setup(app: &AppHandle) {
    // UNUserNotificationCenter raises an exception for unbundled command-line apps.
    if !std::env::current_exe()
        .ok()
        .is_some_and(|p| p.parent().is_some_and(|p| p.ends_with("Contents/MacOS")))
    {
        return;
    }
    let delegate: Retained<Delegate> =
        unsafe { msg_send![super(Delegate::alloc().set_ivars(app.clone())), init] };
    UNUserNotificationCenter::currentNotificationCenter()
        .setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
    DELEGATE.with(|stored| *stored.borrow_mut() = Some(delegate));
    // Called after AppState is installed so delegate callbacks can access it.
}

pub fn available() -> bool {
    std::env::current_exe()
        .ok()
        .is_some_and(|p| p.parent().is_some_and(|p| p.ends_with("Contents/MacOS")))
}
fn center() -> Result<Retained<UNUserNotificationCenter>> {
    if !std::env::current_exe()
        .ok()
        .is_some_and(|p| p.parent().is_some_and(|p| p.ends_with("Contents/MacOS")))
    {
        return Err(Error::new(
            "UNSUPPORTED",
            "系统通知需要从安装后的 bBar.app 运行",
        ));
    }
    Ok(UNUserNotificationCenter::currentNotificationCenter())
}

pub fn authorization_status() -> Result<&'static str> {
    let center = center()?;
    let (tx, rx) = std::sync::mpsc::channel();
    let callback = RcBlock::new(move |settings: std::ptr::NonNull<UNNotificationSettings>| {
        let status = unsafe { settings.as_ref() }.authorizationStatus();
        let _ = tx.send(match status {
            UNAuthorizationStatus::NotDetermined => "undetermined",
            UNAuthorizationStatus::Denied => "denied",
            UNAuthorizationStatus::Authorized => "authorized",
            UNAuthorizationStatus::Provisional => "provisional",
            UNAuthorizationStatus::Ephemeral => "ephemeral",
            _ => "unknown",
        });
    });
    center.getNotificationSettingsWithCompletionHandler(&callback);
    rx.recv_timeout(Duration::from_secs(5))
        .map_err(|_| Error::new("TIMEOUT", "通知授权状态读取超时"))
}

fn validate(options: &Options) -> Result<()> {
    let mut ids = std::collections::HashSet::new();
    if options.title.trim().is_empty()
        || options.title.len() > 200
        || options.body.len() > 4000
        || options.actions.len() > 3
        || options.actions.iter().any(|a| {
            a.id.is_empty()
                || a.id.len() > 64
                || a.label.is_empty()
                || a.label.len() > 100
                || !ids.insert(&a.id)
        })
    {
        return Err(Error::invalid("通知标题、正文或动作无效"));
    }
    Ok(())
}

fn authorize(center: &UNUserNotificationCenter) -> Result<()> {
    let (tx, rx) = std::sync::mpsc::channel();
    let block = RcBlock::new(move |allowed: Bool, error: *mut NSError| {
        let result = if !error.is_null() {
            Err(unsafe { &*error }.localizedDescription().to_string())
        } else if allowed.as_bool() {
            Ok(())
        } else {
            Err("请在系统设置 → 通知中允许 bBar 通知".into())
        };
        let _ = tx.send(result);
    });
    center.requestAuthorizationWithOptions_completionHandler(UNAuthorizationOptions::Alert, &block);
    rx.recv_timeout(Duration::from_secs(45))
        .map_err(|_| Error::new("TIMEOUT", "等待通知授权超时"))?
        .map_err(|e| Error::new("PERMISSION_DENIED", e))
}

fn refresh_categories(items: &HashMap<String, Owned>) {
    let categories: Vec<_> = items
        .iter()
        .map(|(id, item)| {
            let actions: Vec<_> = item
                .actions
                .iter()
                .map(|action| {
                    UNNotificationAction::actionWithIdentifier_title_options(
                        &NSString::from_str(&action.id),
                        &NSString::from_str(&action.label),
                        UNNotificationActionOptions::Foreground,
                    )
                })
                .collect();
            UNNotificationCategory::categoryWithIdentifier_actions_intentIdentifiers_options(
                &NSString::from_str(id),
                &NSArray::from_retained_slice(&actions),
                &NSArray::new(),
                UNNotificationCategoryOptions::CustomDismissAction,
            )
        })
        .collect();
    UNUserNotificationCenter::currentNotificationCenter()
        .setNotificationCategories(&NSSet::from_retained_slice(&categories));
}

fn dismiss(center: &UNUserNotificationCenter, id: &str) {
    let ids = NSArray::from_retained_slice(&[NSString::from_str(id)]);
    center.removePendingNotificationRequestsWithIdentifiers(&ids);
    center.removeDeliveredNotificationsWithIdentifiers(&ids);
}
impl Notifications {
    pub fn close_session(&self, token: &str) {
        let Ok(center) = center() else {
            return;
        };
        let mut items = self.items.lock().unwrap();
        items.retain(|id, item| {
            if item.token == token {
                dismiss(&center, id);
                false
            } else {
                true
            }
        });
        refresh_categories(&items);
    }
}

fn show(app: &AppHandle, token: &str, options: Options) -> Result<Value> {
    validate(&options)?;
    let center = center()?;
    authorize(&center)?;
    let state = app.state::<AppState>();
    let id = uuid::Uuid::new_v4().to_string();
    {
        let mut items = state.notifications.items.lock().unwrap();
        if token != "host"
            && !state
                .active
                .lock()
                .unwrap()
                .get(token)
                .is_some_and(|active| !active.cancellation.is_cancelled())
        {
            return Err(Error::closed());
        }
        if items.values().filter(|item| item.token == token).count() >= 8 {
            return Err(Error::limit("每个实例最多8条未结束通知"));
        }
        items.insert(
            id.clone(),
            Owned {
                token: token.into(),
                actions: options.actions,
            },
        );
        refresh_categories(&items);
    }
    let content = UNMutableNotificationContent::new();
    content.setTitle(&NSString::from_str(&options.title));
    content.setBody(&NSString::from_str(&options.body));
    content.setCategoryIdentifier(&NSString::from_str(&id));
    let request = UNNotificationRequest::requestWithIdentifier_content_trigger(
        &NSString::from_str(&id),
        &content,
        None,
    );
    let (tx, rx) = std::sync::mpsc::channel();
    let callback_app = app.clone();
    let callback_id = id.clone();
    let block = RcBlock::new(move |error: *mut NSError| {
        let live = callback_app
            .state::<AppState>()
            .notifications
            .items
            .lock()
            .unwrap()
            .contains_key(&callback_id);
        let result = if !live {
            Err("通知所属会话已关闭或请求已结束".into())
        } else if error.is_null() {
            Ok(())
        } else {
            Err(unsafe { &*error }.localizedDescription().to_string())
        };
        // The OS may finish adding after close_session or our timeout. Remove
        // that late submission as well as suppressing its foreground banner.
        if tx.send(result).is_err() || !live {
            dismiss(
                &UNUserNotificationCenter::currentNotificationCenter(),
                &callback_id,
            );
        }
    });
    center.addNotificationRequest_withCompletionHandler(&request, Some(&block));
    let result = rx
        .recv_timeout(Duration::from_secs(10))
        .map_err(|_| "通知提交超时".to_string())
        .and_then(|v| v);
    if let Err(error) = result {
        let mut items = state.notifications.items.lock().unwrap();
        items.remove(&id);
        dismiss(&center, &id);
        refresh_categories(&items);
        return Err(Error::new("IO_ERROR", error));
    }
    if !state.notifications.items.lock().unwrap().contains_key(&id) {
        dismiss(&center, &id);
        return Err(Error::closed());
    }
    Ok(json!({"id":id}))
}

pub fn show_host(app: &AppHandle, title: &str, body: &str) -> Result<()> {
    show(
        app,
        "host",
        Options {
            title: title.into(),
            body: body.into(),
            actions: vec![],
        },
    )
    .map(|_| ())
}
pub fn request(
    app: &AppHandle,
    token: &str,
    active: &ActivePlugin,
    method: &str,
    payload: Value,
) -> Result<Value> {
    if !active.permissions.iter().any(|p| p == "system:notify") {
        return Err(Error::denied());
    }
    if method == "desktop.dismissNotification" {
        let id = payload
            .get("id")
            .and_then(Value::as_str)
            .ok_or_else(|| Error::invalid("缺少通知 ID"))?;
        let state = app.state::<AppState>();
        let mut items = state.notifications.items.lock().unwrap();
        if items.get(id).is_some_and(|item| item.token != token) {
            return Err(Error::denied());
        }
        dismiss(&*center()?, id);
        items.remove(id);
        refresh_categories(&items);
        return Ok(Value::Null);
    }
    if method != "desktop.notify" {
        return Err(Error::invalid("未知通知操作"));
    }
    show(
        app,
        token,
        serde_json::from_value(payload).map_err(|e| Error::invalid(e.to_string()))?,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn invalid_notifications_are_rejected_before_os_authorization() {
        for value in [
            json!({"title":"", "body":""}),
            json!({"title":"a", "body":"x".repeat(4001)}),
            json!({"title":"a", "body":"", "actions":[{"id":"a","label":"A"},{"id":"a","label":"B"}]}),
        ] {
            assert!(validate(&serde_json::from_value(value).unwrap()).is_err());
        }
    }
}
