use crate::sdk::{Error, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum TaskState {
    Running,
    Cancelling,
    Completed,
    Cancelled,
    Failed,
}
impl TaskState {
    fn terminal(&self) -> bool {
        matches!(self, Self::Completed | Self::Cancelled | Self::Failed)
    }
}
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NativeTask {
    pub id: String,
    pub revision: u64,
    pub generation: String,
    pub cancel_overdue: bool,
    pub cancel_wait_ms: u64,
    #[serde(skip)]
    cancel_started: Option<Instant>,
    pub method: String,
    pub state: TaskState,
    pub progress: Option<f64>,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub result: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TaskUpdate {
    id: String,
    state: TaskState,
    progress: Option<f64>,
    message: Option<String>,
    result: Option<Value>,
    error: Option<String>,
}
pub struct Tasks {
    entries: VecDeque<NativeTask>,
    pub generation: String,
}
impl Default for Tasks {
    fn default() -> Self {
        Self {
            entries: VecDeque::new(),
            generation: uuid::Uuid::new_v4().to_string(),
        }
    }
}
impl Tasks {
    pub fn start(&mut self, method: String) -> Result<NativeTask> {
        if self.entries.iter().filter(|t| !t.state.terminal()).count() >= 8 {
            return Err(Error::limit("每个原生进程最多同时运行 8 个任务"));
        }
        if self.entries.len() >= 64 {
            let index = self
                .entries
                .iter()
                .position(|t| t.state.terminal())
                .unwrap();
            self.entries.remove(index);
        }
        let task = NativeTask {
            id: uuid::Uuid::new_v4().to_string(),
            revision: 1,
            generation: self.generation.clone(),
            cancel_overdue: false,
            cancel_wait_ms: 0,
            cancel_started: None,
            method,
            state: TaskState::Running,
            progress: None,
            message: String::new(),
            result: None,
            error: None,
        };
        self.entries.push_back(task.clone());
        Ok(task)
    }
    pub fn list(&self) -> Vec<NativeTask> {
        self.entries
            .iter()
            .cloned()
            .map(|mut task| {
                if task.state == TaskState::Cancelling {
                    task.cancel_wait_ms = task
                        .cancel_started
                        .map_or(0, |start| start.elapsed().as_millis() as u64);
                }
                task
            })
            .collect()
    }
    pub fn get(&self, id: &str) -> Result<NativeTask> {
        self.entries
            .iter()
            .find(|t| t.id == id)
            .cloned()
            .ok_or_else(|| Error::new("NOT_FOUND", "原生任务不存在"))
    }
    pub fn cancel(&mut self, id: &str) -> Result<Option<NativeTask>> {
        let task = self
            .entries
            .iter_mut()
            .find(|t| t.id == id)
            .ok_or_else(|| Error::new("NOT_FOUND", "原生任务不存在"))?;
        if task.state.terminal() || task.state == TaskState::Cancelling {
            return Ok(None);
        }
        task.state = TaskState::Cancelling;
        task.cancel_started = Some(Instant::now());
        task.revision += 1;
        Ok(Some(task.clone()))
    }
    pub fn overdue(&mut self) -> Vec<NativeTask> {
        self.entries
            .iter_mut()
            .filter_map(|task| {
                if task.state == TaskState::Cancelling
                    && !task.cancel_overdue
                    && task
                        .cancel_started
                        .is_some_and(|start| start.elapsed() >= Duration::from_secs(5))
                {
                    task.cancel_overdue = true;
                    task.cancel_wait_ms = task.cancel_started.unwrap().elapsed().as_millis() as u64;
                    task.revision += 1;
                    Some(task.clone())
                } else {
                    None
                }
            })
            .collect()
    }
    pub fn update(&mut self, update: TaskUpdate) -> Result<Option<NativeTask>> {
        if update
            .progress
            .is_some_and(|p| !p.is_finite() || !(0.0..=1.0).contains(&p))
            || update.message.as_ref().is_some_and(|m| m.len() > 2000)
            || update.error.as_ref().is_some_and(|m| m.len() > 2000)
        {
            return Err(Error::new("NATIVE_ERROR", "原生任务进度或消息无效"));
        }
        let Some(task) = self.entries.iter_mut().find(|t| t.id == update.id) else {
            return Ok(None);
        };
        if task.state.terminal()
            || (task.state == TaskState::Cancelling && update.state == TaskState::Running)
        {
            return Ok(None);
        }
        task.state = update.state;
        task.revision += 1;
        if update.progress.is_some() {
            task.progress = update.progress;
        }
        if let Some(message) = update.message {
            task.message = message;
        }
        if task.state == TaskState::Completed {
            task.progress = Some(1.0);
            task.result = update.result;
        }
        if task.state == TaskState::Failed {
            task.error = Some(update.error.unwrap_or_else(|| "原生任务失败".into()));
        }
        Ok(Some(task.clone()))
    }
    pub fn fail(&mut self, id: &str, message: &str) -> Option<NativeTask> {
        let task = self
            .entries
            .iter_mut()
            .find(|t| t.id == id && !t.state.terminal())?;
        task.state = TaskState::Failed;
        task.revision += 1;
        task.error = Some(message.into());
        Some(task.clone())
    }
    pub fn stop(&mut self, unexpected: bool) -> Vec<NativeTask> {
        self.entries
            .iter_mut()
            .filter(|t| !t.state.terminal())
            .map(|task| {
                task.revision += 1;
                task.state = if unexpected {
                    TaskState::Failed
                } else {
                    TaskState::Cancelled
                };
                if unexpected {
                    task.error = Some("原生辅助进程已退出".into());
                }
                task.clone()
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn cancellation_timeout_is_diagnostic_and_does_not_fake_a_terminal_state() {
        let mut tasks = Tasks::default();
        let task = tasks.start("ignore-cancel".into()).unwrap();
        tasks.cancel(&task.id).unwrap();
        tasks.entries[0].cancel_started = Some(Instant::now() - Duration::from_secs(6));
        let changed = tasks.overdue();
        assert_eq!(changed.len(), 1);
        assert_eq!(changed[0].state, TaskState::Cancelling);
        assert!(changed[0].cancel_overdue);
        assert!(changed[0].cancel_wait_ms >= 6000);
        assert!(tasks.overdue().is_empty());
        tasks
            .update(
                serde_json::from_value(json!({"id":task.id,"state":"completed","result":42}))
                    .unwrap(),
            )
            .unwrap();
        assert_eq!(tasks.get(&task.id).unwrap().state, TaskState::Completed);
    }
    #[test]
    fn task_states_preserve_cancellation_and_terminal_results() {
        let mut tasks = Tasks::default();
        let task = tasks.start("count".into()).unwrap();
        tasks.cancel(&task.id).unwrap();
        assert!(
            tasks
                .update(
                    serde_json::from_value(json!({"id":task.id,"state":"running","progress":0.5}))
                        .unwrap()
                )
                .unwrap()
                .is_none()
        );
        tasks
            .update(serde_json::from_value(json!({"id":task.id,"state":"cancelled"})).unwrap())
            .unwrap();
        assert!(
            tasks
                .update(
                    serde_json::from_value(json!({"id":task.id,"state":"completed","result":42}))
                        .unwrap()
                )
                .unwrap()
                .is_none()
        );
        assert_eq!(tasks.get(&task.id).unwrap().state, TaskState::Cancelled);
        assert_eq!(tasks.cancel("foreign-id").unwrap_err().code, "NOT_FOUND");
    }
    #[test]
    fn task_limits_and_process_failure_are_bounded() {
        let mut tasks = Tasks::default();
        for _ in 0..8 {
            tasks.start("count".into()).unwrap();
        }
        assert_eq!(
            tasks.start("overflow".into()).unwrap_err().code,
            "LIMIT_EXCEEDED"
        );
        assert_eq!(tasks.stop(true).len(), 8);
        for _ in 0..80 {
            tasks.start("count".into()).unwrap();
            tasks.stop(false);
        }
        assert_eq!(tasks.list().len(), 64);
        assert!(tasks.list().iter().all(|task| task.state.terminal()));
    }
}
