use crate::{
    commands::AppState,
    models::ActivePlugin,
    sdk::{Error, Result},
    storage,
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeSet, HashMap},
    str::FromStr,
    sync::{Arc, Mutex},
    time::Duration,
};
use tauri::{AppHandle, Manager, State, Webview};
use tokio_util::sync::CancellationToken;

mod index;

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Schedule {
    pub id: String,
    pub command_id: String,
    #[serde(default)]
    pub text: String,
    pub at: Option<DateTime<Utc>>,
    pub cron: Option<String>,
    pub start: Option<DateTime<Utc>>,
    pub end: Option<DateTime<Utc>>,
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub approved: bool,
    #[serde(default)]
    pub next: Option<DateTime<Utc>>,
    #[serde(default)]
    pub last: Option<DateTime<Utc>>,
    #[serde(default)]
    pub state: String,
    #[serde(default)]
    pub message: String,
}

struct Execution {
    plugin: String,
    cancellation: CancellationToken,
}
struct Due {
    schedule: Schedule,
    execution: Arc<Execution>,
}
#[derive(Default)]
pub struct Scheduler {
    running: Mutex<HashMap<String, Arc<Execution>>>,
}
impl Scheduler {
    pub fn stop_plugin(&self, plugin: &str) {
        for execution in self
            .running
            .lock()
            .unwrap()
            .values()
            .filter(|execution| execution.plugin == plugin)
        {
            execution.cancellation.cancel();
        }
    }

    fn stop_task(&self, plugin: &str, id: &str) {
        if let Some(execution) = self.running.lock().unwrap().get(&format!("{plugin}:{id}")) {
            execution.cancellation.cancel();
        }
    }
}

fn weekday(value: &str) -> Result<u32> {
    match value.to_ascii_uppercase().as_str() {
        "SUN" => Ok(0),
        "MON" => Ok(1),
        "TUE" => Ok(2),
        "WED" => Ok(3),
        "THU" => Ok(4),
        "FRI" => Ok(5),
        "SAT" => Ok(6),
        _ => value
            .parse::<u32>()
            .ok()
            .filter(|day| *day <= 7)
            .ok_or_else(|| Error::invalid("Cron 星期使用 0–7 或 SUN–SAT；0 和 7 均为星期日")),
    }
}

// cron 0.15 uses 1=Sunday; expand Unix ranges/steps before converting to its ordinals.
fn cron_weekdays(field: &str) -> Result<String> {
    let mut days = BTreeSet::new();
    for item in field.split(',') {
        let (range, step) = match item.split_once('/') {
            Some((range, step)) => (
                range,
                step.parse::<usize>()
                    .ok()
                    .filter(|step| *step > 0)
                    .ok_or_else(|| Error::invalid("Cron 步长必须为正整数"))?,
            ),
            None => (item, 1),
        };
        let (start, end) = if range == "*" {
            (0, 6)
        } else if let Some((start, end)) = range.split_once('-') {
            (weekday(start)?, weekday(end)?)
        } else {
            let day = weekday(range)?;
            (day, if item.contains('/') { 7 } else { day })
        };
        if start > end {
            return Err(Error::invalid(
                "Cron 星期范围应由小到大；跨周请使用逗号分隔",
            ));
        }
        for day in (start..=end).step_by(step) {
            days.insert(day % 7 + 1);
        }
    }
    Ok(days
        .into_iter()
        .map(|day| day.to_string())
        .collect::<Vec<_>>()
        .join(","))
}

fn cron_next(expression: &str, after: DateTime<Utc>) -> Result<Option<DateTime<Utc>>> {
    let fields: Vec<_> = expression.split_whitespace().collect();
    if fields.len() != 5 || expression.contains('?') {
        return Err(Error::invalid(
            "Cron 采用五段：分 时 日 月 周，时区为 UTC，不支持秒或 ?",
        ));
    }
    let dow = cron_weekdays(fields[4])?;
    let parse = |dom: &str, dow: &str| {
        cron::Schedule::from_str(&format!(
            "0 {} {} {dom} {} {dow}",
            fields[0], fields[1], fields[3]
        ))
        .map_err(|error| Error::invalid(error.to_string()))
    };
    let schedules = if !fields[2].starts_with('*') && !fields[4].starts_with('*') {
        // Unix Cron combines restricted day-of-month and day-of-week fields with OR.
        vec![parse(fields[2], "*")?, parse("*", &dow)?]
    } else {
        vec![parse(fields[2], &dow)?]
    };
    if after
        .checked_add_signed(chrono::Duration::seconds(1))
        .is_none()
    {
        return Ok(None);
    }
    Ok(schedules
        .iter()
        .filter_map(|schedule| schedule.after(&after).next())
        .min())
}

fn next(schedule: &Schedule, after: DateTime<Utc>) -> Result<Option<DateTime<Utc>>> {
    let candidate = if let Some(at) = schedule.at {
        (at > after).then_some(at)
    } else {
        let lower = schedule
            .start
            .and_then(|start| start.checked_sub_signed(chrono::Duration::nanoseconds(1)))
            .map_or(after, |lower| after.max(lower));
        cron_next(
            schedule
                .cron
                .as_deref()
                .ok_or_else(|| Error::invalid("缺少 at 或 cron"))?,
            lower,
        )?
    };
    Ok(candidate.filter(|time| {
        schedule.start.is_none_or(|start| *time >= start)
            && schedule.end.is_none_or(|end| *time <= end)
    }))
}

pub(crate) fn validate(schedule: &Schedule, plugin: &str) -> Result<()> {
    if !crate::plugins::identifier(&schedule.id)
        || !schedule
            .command_id
            .starts_with(&format!("plugin:{plugin}:"))
        || schedule.text.len() > 65536
        || schedule.at.is_some() == schedule.cron.is_some()
    {
        return Err(Error::invalid("定时任务 ID、指令或触发时间无效"));
    }
    if schedule
        .start
        .zip(schedule.end)
        .is_some_and(|(start, end)| start > end)
    {
        return Err(Error::invalid("开始时间不能晚于截止时间"));
    }
    next(schedule, Utc::now())?;
    Ok(())
}

fn save(store: &storage::Store, plugin: &str, schedule: &Schedule) -> Result<()> {
    store.platform_update(plugin, None, |snapshot| {
        let entries = snapshot.entries.entry("schedules".into()).or_default();
        if entries.len() >= 100 && !entries.contains_key(&schedule.id) {
            return Err(Error::limit("每个插件最多 100 个任务"));
        }
        entries.insert(schedule.id.clone(), json!(schedule));
        Ok(())
    })?;
    Ok(())
}

fn read(store: &storage::Store, plugin: &str, id: &str) -> Result<Option<Schedule>> {
    store
        .platform_catalog(plugin)?
        .entries
        .get("schedules")
        .and_then(|tasks| tasks.get(id))
        .map(|value| {
            serde_json::from_value(value.clone()).map_err(|error| Error::invalid(error.to_string()))
        })
        .transpose()
}

// Caller holds plugin_mutation, then store: proposal, scan, start and completion use this order.
fn propose(
    store: &storage::Store,
    scheduler: &Scheduler,
    plugin: &str,
    mut schedule: Schedule,
) -> Result<Schedule> {
    validate(&schedule, plugin)?;
    schedule.approved = false;
    schedule.enabled = false;
    schedule.next = None;
    schedule.last = None;
    schedule.state = "pending".into();
    schedule.message = "等待用户在自动任务中批准".into();
    save(store, plugin, &schedule)?;
    scheduler.stop_task(plugin, &schedule.id);
    Ok(schedule)
}

fn remove(store: &storage::Store, scheduler: &Scheduler, plugin: &str, id: &str) -> Result<()> {
    store.platform_update(plugin, None, |snapshot| {
        snapshot
            .entries
            .entry("schedules".into())
            .or_default()
            .remove(id);
        Ok(())
    })?;
    scheduler.stop_task(plugin, id);
    Ok(())
}

fn act(
    store: &storage::Store,
    scheduler: &Scheduler,
    plugin: &str,
    id: &str,
    action: &str,
    now: DateTime<Utc>,
) -> Result<()> {
    let mut schedule =
        read(store, plugin, id)?.ok_or_else(|| Error::new("NOT_FOUND", "任务不存在"))?;
    match action {
        "remove" => return remove(store, scheduler, plugin, id),
        "approve" | "enable" => {
            if schedule.enabled && schedule.approved {
                return Ok(());
            }
            validate(&schedule, plugin)?;
            schedule.approved = true;
            schedule.enabled = true;
            schedule.next = next(&schedule, now)?;
            schedule.state = if schedule.next.is_some() {
                "scheduled"
            } else {
                "skipped"
            }
            .into();
            schedule.message = if schedule.next.is_some() {
                ""
            } else {
                "计划已过期或到达截止时间，无后续触发"
            }
            .into();
        }
        "disable" | "stop" => {
            schedule.enabled = false;
            schedule.next = None;
            schedule.state = "disabled".into();
            schedule.message = "已停用；正在执行的任务已请求取消".into();
        }
        _ => return Err(Error::invalid("未知任务操作")),
    }
    save(store, plugin, &schedule)?;
    scheduler.stop_task(plugin, id);
    Ok(())
}

pub fn request(
    app: &AppHandle,
    active: &ActivePlugin,
    method: &str,
    payload: Value,
) -> Result<Value> {
    if !active
        .permissions
        .iter()
        .any(|permission| permission == "schedule:manage")
    {
        return Err(Error::denied());
    }
    let state = app.state::<AppState>();
    let _mutation =
        crate::runtime::lock_session_mutation(&state.plugin_mutation, &active.cancellation)?;
    let store = state.store.lock().unwrap();
    match method {
        "schedules.list" => {
            let snapshot = store.platform_catalog(&active.plugin_id)?;
            Ok(json!(
                snapshot
                    .entries
                    .get("schedules")
                    .into_iter()
                    .flat_map(|items| items.values())
                    .collect::<Vec<_>>()
            ))
        }
        "schedules.propose" => {
            let schedule = serde_json::from_value(payload)
                .map_err(|error| Error::invalid(error.to_string()))?;
            Ok(json!(propose(
                &store,
                &state.scheduler,
                &active.plugin_id,
                schedule
            )?))
        }
        "schedules.remove" => {
            let id = payload
                .get("id")
                .and_then(Value::as_str)
                .ok_or_else(|| Error::invalid("缺少 id"))?;
            remove(&store, &state.scheduler, &active.plugin_id, id)?;
            Ok(Value::Null)
        }
        _ => Err(Error::new("UNSUPPORTED", "未知定时任务方法")),
    }
}

#[tauri::command]
pub fn get_schedules(webview: Webview, state: State<'_, AppState>) -> storage::Result<Vec<Value>> {
    crate::commands::host(&webview)?;
    let store = state.store.lock().unwrap();
    let mut values = vec![];
    for plugin in store.plugins()?.iter() {
        for value in store
            .platform_catalog(&plugin.manifest.id)
            .map_err(|error| error.to_string())?
            .entries
            .get("schedules")
            .into_iter()
            .flat_map(|items| items.values())
        {
            values.push(json!({"pluginId":plugin.manifest.id,"pluginName":plugin.manifest.name,"task":value}));
        }
    }
    Ok(values)
}

#[tauri::command]
pub async fn schedule_action(
    webview: Webview,
    state: State<'_, AppState>,
    plugin_id: String,
    id: String,
    action: String,
) -> storage::Result<()> {
    crate::commands::host(&webview)?;
    let _mutation = state.plugin_mutation.lock().unwrap();
    let store = state.store.lock().unwrap();
    act(
        &store,
        &state.scheduler,
        &plugin_id,
        &id,
        &action,
        Utc::now(),
    )
    .map_err(|error| error.to_string())
}

fn recover_schedule(schedule: &mut Schedule, now: DateTime<Utc>) -> Result<bool> {
    let interrupted = schedule.state == "running";
    let missed =
        schedule.enabled && schedule.approved && schedule.next.is_some_and(|next| next <= now);
    if !interrupted && !missed {
        return Ok(false);
    }
    schedule.next = if schedule.enabled && schedule.approved {
        next(schedule, now.max(schedule.last.unwrap_or(now)))?
    } else {
        None
    };
    schedule.state = if interrupted {
        "interrupted"
    } else {
        "skipped"
    }
    .into();
    schedule.message = if interrupted {
        "上次执行被中断，不自动重放；仅等待未来触发"
    } else {
        "宿主停止期间错过触发时间，未补跑"
    }
    .into();
    Ok(true)
}

fn recover(store: &mut storage::Store, now: DateTime<Utc>) -> Result<()> {
    for record in store.plugins()?.iter() {
        let plugin = &record.manifest.id;
        let snapshot = store.platform_catalog(plugin)?;
        for value in snapshot
            .entries
            .get("schedules")
            .into_iter()
            .flat_map(|items| items.values())
        {
            let mut schedule: Schedule = serde_json::from_value(value.clone())
                .map_err(|error| Error::invalid(error.to_string()))?;
            if recover_schedule(&mut schedule, now)? {
                save(store, plugin, &schedule)?;
                let _ = store.append_plugin_log(
                    plugin,
                    "warn",
                    "schedule",
                    &format!("{}: {}", schedule.id, schedule.message),
                );
            }
        }
    }
    Ok(())
}

fn claim_due(
    store: &mut storage::Store,
    scheduler: &Scheduler,
    plugin: &str,
    mut schedule: Schedule,
    now: DateTime<Utc>,
) -> Result<Option<Due>> {
    if !schedule.enabled || !schedule.approved {
        return Ok(None);
    }
    let Some(when) = schedule.next.filter(|when| *when <= now) else {
        return Ok(None);
    };
    let key = format!("{plugin}:{}", schedule.id);
    let mut running = scheduler.running.lock().unwrap();
    schedule.next = next(&schedule, now.max(schedule.last.unwrap_or(now)))?;
    let reason = if running.contains_key(&key) {
        Some("上一次执行尚未结束，本次触发已跳过，不补跑")
    } else if now.signed_duration_since(when) > chrono::Duration::seconds(30) {
        Some("宿主休眠或延迟超过 30 秒，错过的触发未补跑")
    } else {
        None
    };
    if let Some(reason) = reason {
        if schedule.state != "running" {
            schedule.state = "skipped".into();
        }
        schedule.message = reason.into();
        save(store, plugin, &schedule)?;
        let _ = store.append_plugin_log(
            plugin,
            "warn",
            "schedule",
            &format!("{}: skipped {} ({when})", schedule.id, reason),
        );
        return Ok(None);
    }
    schedule.last = Some(now);
    schedule.state = "running".into();
    schedule.message.clear();
    save(store, plugin, &schedule)?;
    let execution = Arc::new(Execution {
        plugin: plugin.into(),
        cancellation: CancellationToken::new(),
    });
    // Register before releasing either lock, so disable/remove/propose can cancel an unspawned run.
    running.insert(key, execution.clone());
    Ok(Some(Due {
        schedule,
        execution,
    }))
}

fn execution_allowed(store: &storage::Store, scheduler: &Scheduler, due: &Due) -> Result<bool> {
    let execution = &due.execution;
    let key = format!("{}:{}", execution.plugin, due.schedule.id);
    if execution.cancellation.is_cancelled()
        || !scheduler
            .running
            .lock()
            .unwrap()
            .get(&key)
            .is_some_and(|current| Arc::ptr_eq(current, execution))
    {
        return Ok(false);
    }
    Ok(
        read(store, &execution.plugin, &due.schedule.id)?.is_some_and(|current| {
            current.enabled
                && current.approved
                && current.state == "running"
                && current.last == due.schedule.last
        }),
    )
}

fn complete(
    store: &mut storage::Store,
    scheduler: &Scheduler,
    due: &Due,
    status: &str,
    message: &str,
    now: DateTime<Utc>,
) -> Result<()> {
    let plugin = &due.execution.plugin;
    let key = format!("{plugin}:{}", due.schedule.id);
    let mut running = scheduler.running.lock().unwrap();
    if !running
        .get(&key)
        .is_some_and(|current| Arc::ptr_eq(current, &due.execution))
    {
        return Ok(());
    }
    let result = (|| {
        if let Some(mut current) = read(store, plugin, &due.schedule.id)?
            && current.state == "running"
            && current.last == due.schedule.last
        {
            // Completion can win the mutation lock before the scanner observes an overlap.
            if let Some(when) = current.next.filter(|when| *when <= now) {
                current.next = next(&current, now.max(current.last.unwrap_or(now)))?;
                let _ = store.append_plugin_log(
                    plugin,
                    "warn",
                    "schedule",
                    &format!(
                        "{}: skipped 上一次执行期间错过触发，未补跑 ({when})",
                        current.id
                    ),
                );
            }
            current.state = status.into();
            current.message = message.into();
            save(store, plugin, &current)?;
        }
        let _ = store.append_plugin_log(
            plugin,
            if status == "failed" { "error" } else { "info" },
            "schedule",
            &format!("{}: {status} {message}", due.schedule.id),
        );
        Ok(())
    })();
    running.remove(&key);
    result
}

pub fn start(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        {
            let state = app.state::<AppState>();
            let _mutation = state.plugin_mutation.lock().unwrap();
            if let Err(error) = recover(&mut state.store.lock().unwrap(), Utc::now()) {
                crate::host_error!("定时任务恢复失败：{error}");
            }
        }
        let mut interval = tokio::time::interval(Duration::from_secs(1));
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let mut index = index::Index::default();
        loop {
            interval.tick().await;
            let app_for_poll = app.clone();
            let Ok((next_index, quitting, due)) =
                tauri::async_runtime::spawn_blocking(move || {
                    let state = app_for_poll.state::<AppState>();
                    if state.quitting.load(std::sync::atomic::Ordering::SeqCst) {
                        return (index, true, Vec::new());
                    }
                    let _mutation = state.plugin_mutation.lock().unwrap();
                    if state.quitting.load(std::sync::atomic::Ordering::SeqCst) {
                        return (index, true, Vec::new());
                    }
                    let mut store = state.store.lock().unwrap();
                    let now = Utc::now();
                    let mut due = vec![];
                    match index.due(&store, now) {
                        Ok(tasks) if !tasks.is_empty() => {
                            // Recheck resources immediately before claiming a task; an
                            // externally removed plugin need not have a DB revision.
                            let records = store.recheck_plugins().unwrap_or_default();
                            for (plugin, schedule) in tasks {
                                if !records
                                    .iter()
                                    .any(|record| record.manifest.id == plugin && record.runnable())
                                {
                                    continue;
                                }
                                match claim_due(&mut store, &state.scheduler, &plugin, schedule, now)
                                {
                                    Ok(Some(task)) => due.push(task),
                                    Ok(None) => (),
                                    Err(error) => crate::host_error!("定时任务扫描失败：{error}"),
                                }
                            }
                        }
                        Ok(_) => (),
                        Err(error) => crate::host_error!("定时任务索引失败：{error}"),
                    }
                    (index, false, due)
                })
                .await
            else {
                break;
            };
            index = next_index;
            if quitting {
                break;
            }
            for task in due {
                let app = app.clone();
                tauri::async_runtime::spawn(async move {
                    run(&app, task).await;
                });
            }
        }
    });
}

async fn run(app: &AppHandle, due: Due) {
    let state = app.state::<AppState>();
    let plugin = &due.execution.plugin;
    let schedule = &due.schedule;
    let cancel = &due.execution.cancellation;
    let result = async {
        let session = {
            let _mutation = state.plugin_mutation.lock().unwrap();
            let records = {
                let store = state.store.lock().unwrap();
                if state.quitting.load(std::sync::atomic::Ordering::SeqCst)
                    || !execution_allowed(&store, &state.scheduler, &due)?
                {
                    return Err(Error::cancelled());
                }
                store.plugins()?
            };
            let record = records
                .iter()
                .find(|record| record.manifest.id == *plugin && record.runnable())
                .ok_or_else(Error::closed)?;
            if !record
                .manifest
                .permissions
                .iter()
                .any(|permission| permission == "schedule:manage")
            {
                return Err(Error::denied());
            }
            let (feature, instruction) = crate::instructions::resolve(record, &schedule.command_id)
                .ok_or_else(|| Error::new("NOT_FOUND", "定时指令已失效"))?;
            crate::instructions::validate_invocation(&instruction, &schedule.text, None)
                .map_err(Error::invalid)?;
            crate::windows::open_background_instruction(
                app,
                record,
                feature,
                &instruction,
                &schedule.text,
                None,
                "schedule",
            )?
        };
        if cancel.is_cancelled() {
            return Err(Error::cancelled());
        }
        crate::dynamic_search::dispatch(
            app,
            &session.token,
            "schedule",
            json!({"id":schedule.id,"commandId":schedule.command_id,"text":schedule.text}),
            cancel,
            Duration::from_secs(300),
        )
        .await
    }
    .await;
    let (status, message) = match result {
        _ if cancel.is_cancelled() => ("cancelled", "操作已取消".to_string()),
        Ok(_) => ("completed", String::new()),
        Err(error) if error.code == "CANCELLED" => ("cancelled", error.to_string()),
        Err(error) => ("failed", error.to_string()),
    };
    let _mutation = state.plugin_mutation.lock().unwrap();
    if let Err(error) = complete(
        &mut state.store.lock().unwrap(),
        &state.scheduler,
        &due,
        status,
        &message,
        Utc::now(),
    ) {
        crate::host_error!("定时任务结果保存失败：{error}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn time(value: &str) -> DateTime<Utc> {
        value.parse().unwrap()
    }
    fn task(cron: &str) -> Schedule {
        serde_json::from_value(json!({"id":"task","commandId":"plugin:test:task:open","cron":cron}))
            .unwrap()
    }
    fn store() -> storage::Store {
        storage::Store::open(std::path::Path::new(":memory:")).unwrap()
    }
    fn scheduled(store: &storage::Store, scheduler: &Scheduler, now: DateTime<Utc>) -> Schedule {
        propose(store, scheduler, "test", task("* * * * *")).unwrap();
        act(store, scheduler, "test", "task", "approve", now).unwrap();
        read(store, "test", "task").unwrap().unwrap()
    }

    #[test]
    fn five_fields_and_inclusive_start_end_are_enforced() {
        let mut schedule = task("*/5 * * * *");
        assert_eq!(
            next(&schedule, time("2030-01-01T00:00:00Z")).unwrap(),
            Some(time("2030-01-01T00:05:00Z"))
        );
        schedule.start = Some(time("2030-01-01T00:10:00Z"));
        schedule.end = schedule.start;
        assert_eq!(
            next(&schedule, time("2030-01-01T00:00:00Z")).unwrap(),
            schedule.start
        );
        assert_eq!(next(&schedule, schedule.start.unwrap()).unwrap(), None);
        schedule.end = None;
        schedule.start = Some(time("2030-01-01T00:10:00.001Z"));
        assert_eq!(
            next(&schedule, time("2030-01-01T00:00:00Z")).unwrap(),
            Some(time("2030-01-01T00:15:00Z"))
        );
        for expression in [
            "* * * * * *",
            "* * ? * *",
            "* * * * 8",
            "* * * * */0",
            "* * * * 5-1",
        ] {
            schedule.cron = Some(expression.into());
            assert!(validate(&schedule, "test").is_err(), "{expression}");
        }
        schedule.cron = None;
        schedule.at = Some(time("2030-01-01T00:10:00Z"));
        assert!(
            next(&schedule, time("2030-01-01T00:00:00Z"))
                .unwrap()
                .is_none()
        );
        schedule.start = schedule.at;
        schedule.end = schedule.at;
        assert_eq!(
            next(&schedule, time("2030-01-01T00:00:00Z")).unwrap(),
            schedule.at
        );
    }

    #[test]
    fn unix_weekdays_and_ranges_use_utc() {
        let saturday = time("2030-01-05T12:00:00Z");
        for day in ["0", "7", "SUN", "sun", "6-7", "SAT,0"] {
            assert_eq!(
                next(&task(&format!("0 9 * * {day}")), saturday).unwrap(),
                Some(time("2030-01-06T09:00:00Z")),
                "{day}"
            );
        }
        for day in ["1", "MON", "1-5", "MON-FRI"] {
            assert_eq!(
                next(&task(&format!("0 9 * * {day}")), saturday).unwrap(),
                Some(time("2030-01-07T09:00:00Z")),
                "{day}"
            );
        }
        assert_eq!(
            next(&task("0 9 * * */2"), time("2030-01-06T10:00:00Z")).unwrap(),
            Some(time("2030-01-08T09:00:00Z"))
        );
        assert_eq!(
            next(&task("0 9 * * 1-5/2"), time("2030-01-07T10:00:00Z")).unwrap(),
            Some(time("2030-01-09T09:00:00Z"))
        );
    }

    #[test]
    fn restricted_day_and_weekday_match_either_field() {
        assert_eq!(
            next(&task("0 9 1 * MON"), time("2030-01-02T00:00:00Z")).unwrap(),
            Some(time("2030-01-07T09:00:00Z"))
        );
        assert_eq!(
            next(&task("0 9 1 * MON"), time("2030-01-31T00:00:00Z")).unwrap(),
            Some(time("2030-02-01T09:00:00Z"))
        );
        assert_eq!(
            next(&task("0 9 */2 * MON"), time("2030-01-08T00:00:00Z")).unwrap(),
            Some(time("2030-01-21T09:00:00Z"))
        );
    }

    #[test]
    fn disable_remove_and_reproposal_cancel_claims_before_start() {
        for action in ["disable", "remove", "propose"] {
            let mut store = store();
            let scheduler = Scheduler::default();
            let schedule = scheduled(&store, &scheduler, time("2030-01-01T00:00:00Z"));
            let due = claim_due(
                &mut store,
                &scheduler,
                "test",
                schedule,
                time("2030-01-01T00:01:00Z"),
            )
            .unwrap()
            .unwrap();
            assert!(execution_allowed(&store, &scheduler, &due).unwrap());
            if action == "propose" {
                let mut replacement = due.schedule.clone();
                replacement.text = "replacement".into();
                let replacement = propose(&store, &scheduler, "test", replacement).unwrap();
                assert!(!replacement.enabled && !replacement.approved);
                assert!(replacement.last.is_none() && replacement.next.is_none());
            } else {
                act(
                    &store,
                    &scheduler,
                    "test",
                    "task",
                    action,
                    time("2030-01-01T00:01:00Z"),
                )
                .unwrap();
            }
            assert!(due.execution.cancellation.is_cancelled(), "{action}");
            assert!(
                !execution_allowed(&store, &scheduler, &due).unwrap(),
                "{action}"
            );
            complete(
                &mut store,
                &scheduler,
                &due,
                "cancelled",
                "cancelled",
                time("2030-01-01T00:01:01Z"),
            )
            .unwrap();
            let current = read(&store, "test", "task").unwrap();
            match action {
                "remove" => assert!(current.is_none()),
                "disable" => assert_eq!(current.unwrap().state, "disabled"),
                _ => {
                    let current = current.unwrap();
                    assert_eq!(current.state, "pending");
                    assert_eq!(current.text, "replacement");
                }
            }
            assert!(scheduler.running.lock().unwrap().is_empty());
        }
    }

    #[test]
    fn overlap_advances_next_and_never_catches_up_after_completion() {
        let mut store = store();
        let scheduler = Scheduler::default();
        let schedule = scheduled(&store, &scheduler, time("2030-01-01T00:00:00Z"));
        let due = claim_due(
            &mut store,
            &scheduler,
            "test",
            schedule,
            time("2030-01-01T00:01:00Z"),
        )
        .unwrap()
        .unwrap();
        let current = read(&store, "test", "task").unwrap().unwrap();
        assert!(
            claim_due(
                &mut store,
                &scheduler,
                "test",
                current,
                time("2030-01-01T00:02:00Z")
            )
            .unwrap()
            .is_none()
        );
        let current = read(&store, "test", "task").unwrap().unwrap();
        assert_eq!(current.state, "running");
        assert_eq!(current.last, due.schedule.last);
        assert_eq!(current.next, Some(time("2030-01-01T00:03:00Z")));
        assert!(
            store
                .plugin_logs("test")
                .unwrap()
                .iter()
                .any(|entry| entry.message.contains("本次触发已跳过"))
        );
        complete(
            &mut store,
            &scheduler,
            &due,
            "completed",
            "",
            time("2030-01-01T00:02:01Z"),
        )
        .unwrap();
        let current = read(&store, "test", "task").unwrap().unwrap();
        assert!(
            claim_due(
                &mut store,
                &scheduler,
                "test",
                current,
                time("2030-01-01T00:02:01Z")
            )
            .unwrap()
            .is_none()
        );
        let current = read(&store, "test", "task").unwrap().unwrap();
        assert!(
            claim_due(
                &mut store,
                &scheduler,
                "test",
                current,
                time("2030-01-01T00:03:00Z")
            )
            .unwrap()
            .is_some()
        );
    }

    #[test]
    fn missed_trigger_is_logged_and_not_claimed() {
        let mut store = store();
        let scheduler = Scheduler::default();
        let schedule = scheduled(&store, &scheduler, time("2030-01-01T00:00:00Z"));
        assert!(
            claim_due(
                &mut store,
                &scheduler,
                "test",
                schedule,
                time("2030-01-01T00:05:31Z")
            )
            .unwrap()
            .is_none()
        );
        let current = read(&store, "test", "task").unwrap().unwrap();
        assert_eq!(current.state, "skipped");
        assert_eq!(current.next, Some(time("2030-01-01T00:06:00Z")));
        assert_eq!(current.last, None);
        assert!(scheduler.running.lock().unwrap().is_empty());
    }

    #[test]
    fn completion_skips_overlap_even_before_the_next_scan() {
        let mut store = store();
        let scheduler = Scheduler::default();
        let schedule = scheduled(&store, &scheduler, time("2030-01-01T00:00:00Z"));
        let due = claim_due(
            &mut store,
            &scheduler,
            "test",
            schedule,
            time("2030-01-01T00:01:00Z"),
        )
        .unwrap()
        .unwrap();
        complete(
            &mut store,
            &scheduler,
            &due,
            "completed",
            "",
            time("2030-01-01T00:02:01Z"),
        )
        .unwrap();
        let current = read(&store, "test", "task").unwrap().unwrap();
        assert_eq!(current.next, Some(time("2030-01-01T00:03:00Z")));
        assert_eq!(current.state, "completed");
        assert!(
            claim_due(
                &mut store,
                &scheduler,
                "test",
                current,
                time("2030-01-01T00:02:02Z")
            )
            .unwrap()
            .is_none()
        );
    }

    #[test]
    fn restart_preserves_interruption_and_only_future_triggers() {
        let now = time("2030-01-01T00:03:00Z");
        let mut schedule = task("* * * * *");
        schedule.enabled = true;
        schedule.approved = true;
        schedule.state = "running".into();
        schedule.last = Some(time("2030-01-01T00:01:00Z"));
        schedule.next = Some(time("2030-01-01T00:02:00Z"));
        assert!(recover_schedule(&mut schedule, now).unwrap());
        assert_eq!(schedule.state, "interrupted");
        assert_eq!(schedule.last, Some(time("2030-01-01T00:01:00Z")));
        assert_eq!(schedule.next, Some(time("2030-01-01T00:04:00Z")));
        assert!(!recover_schedule(&mut schedule, now).unwrap());
        schedule.state = "scheduled".into();
        schedule.next = Some(now - chrono::Duration::seconds(1));
        assert!(recover_schedule(&mut schedule, now).unwrap());
        assert_eq!(schedule.state, "skipped");
        schedule.state = "running".into();
        schedule.cron = None;
        schedule.at = Some(time("2030-01-01T00:01:00Z"));
        assert!(recover_schedule(&mut schedule, now).unwrap());
        assert_eq!(schedule.state, "interrupted");
        assert!(schedule.next.is_none());
    }

    #[test]
    fn stale_completion_cannot_remove_a_new_execution_claim() {
        let mut store = store();
        let scheduler = Scheduler::default();
        let schedule = scheduled(&store, &scheduler, time("2030-01-01T00:00:00Z"));
        let due = claim_due(
            &mut store,
            &scheduler,
            "test",
            schedule,
            time("2030-01-01T00:01:00Z"),
        )
        .unwrap()
        .unwrap();
        let replacement = Arc::new(Execution {
            plugin: "test".into(),
            cancellation: CancellationToken::new(),
        });
        scheduler
            .running
            .lock()
            .unwrap()
            .insert("test:task".into(), replacement.clone());
        assert!(!execution_allowed(&store, &scheduler, &due).unwrap());
        complete(
            &mut store,
            &scheduler,
            &due,
            "failed",
            "stale",
            time("2030-01-01T00:01:01Z"),
        )
        .unwrap();
        assert_eq!(
            read(&store, "test", "task").unwrap().unwrap().state,
            "running"
        );
        assert!(Arc::ptr_eq(
            scheduler.running.lock().unwrap().get("test:task").unwrap(),
            &replacement
        ));
    }
}
