use crate::storage::{Result, Store};
use rusqlite::params;
use std::{
    collections::{HashMap, VecDeque},
    sync::Mutex,
    time::{Duration, Instant},
};

struct Entry {
    plugin: String,
    level: String,
    source: String,
    message: String,
}
struct Budget {
    tokens: f64,
    last: Instant,
    reported: Instant,
    dropped: u64,
}
#[derive(Default)]
struct Queue {
    entries: VecDeque<Entry>,
    budgets: HashMap<String, Budget>,
}
#[derive(Default)]
pub struct PluginLogs {
    queue: Mutex<Queue>,
}

impl PluginLogs {
    pub fn push(&self, plugin: &str, level: &str, source: &str, message: &str) {
        let now = Instant::now();
        let mut queue = self.queue.lock().unwrap();
        let full = queue.entries.len() >= 1000;
        let budget = queue.budgets.entry(plugin.into()).or_insert(Budget {
            tokens: 40.0,
            last: now,
            reported: now,
            dropped: 0,
        });
        budget.tokens =
            (budget.tokens + now.duration_since(budget.last).as_secs_f64() * 20.0).min(40.0);
        budget.last = now;
        if full || budget.tokens < 1.0 {
            budget.dropped += 1;
            return;
        }
        budget.tokens -= 1.0;
        queue.entries.push_back(Entry {
            plugin: plugin.into(),
            level: level.into(),
            source: source.into(),
            message: message.chars().take(4096).collect(),
        });
    }

    pub fn clear(&self, plugin: &str) {
        let mut queue = self.queue.lock().unwrap();
        queue.entries.retain(|entry| entry.plugin != plugin);
        queue.budgets.remove(plugin);
    }

    pub fn flush(&self, store: &mut Store) -> Result<()> {
        let entries = {
            let mut queue = self.queue.lock().unwrap();
            let mut entries: Vec<_> = queue.entries.drain(..).collect();
            for (plugin, budget) in &mut queue.budgets {
                if entries.len() < 1000
                    && budget.dropped > 0
                    && budget.reported.elapsed() >= Duration::from_secs(5)
                {
                    entries.push(Entry {
                        plugin: plugin.clone(),
                        level: "warn".into(),
                        source: "host".into(),
                        message: format!(
                            "日志速率超限，本轮丢弃 {} 条（20 条/秒，突发 40 条）",
                            budget.dropped
                        ),
                    });
                    budget.dropped = 0;
                    budget.reported = Instant::now();
                }
            }
            entries
        };
        if entries.is_empty() {
            return Ok(());
        }
        let tx = store.db.transaction().map_err(|error| error.to_string())?;
        let mut affected = std::collections::HashSet::new();
        for entry in entries {
            tx.execute("INSERT INTO plugin_logs(plugin_id,timestamp,level,source,message) VALUES(?1,unixepoch('subsec')*1000,?2,?3,?4)", params![entry.plugin,entry.level,entry.source,entry.message]).map_err(|error| error.to_string())?;
            affected.insert(entry.plugin);
        }
        for id in affected {
            tx.execute("DELETE FROM plugin_logs WHERE plugin_id=?1 AND id NOT IN (SELECT id FROM plugin_logs WHERE plugin_id=?1 ORDER BY id DESC LIMIT 500)", [id]).map_err(|error| error.to_string())?;
        }
        tx.commit().map_err(|error| error.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn console_sdk_and_stderr_share_budget_and_global_queue_is_bounded() {
        let logs = PluginLogs::default();
        for index in 0..10000 {
            logs.push(
                "p",
                "info",
                ["console", "sdk", "native"][index % 3],
                "sample",
            );
        }
        assert!(logs.queue.lock().unwrap().entries.len() <= 41);
        for index in 0..100 {
            for _ in 0..50 {
                logs.push(&format!("p-{index}"), "info", "sdk", "sample");
            }
        }
        assert_eq!(logs.queue.lock().unwrap().entries.len(), 1000);
        let mut store = Store::open(std::path::Path::new(":memory:")).unwrap();
        logs.flush(&mut store).unwrap();
        assert!(store.plugin_logs("p").unwrap().len() <= 41);
        logs.push("cleared", "info", "sdk", "pending");
        logs.clear("cleared");
        logs.flush(&mut store).unwrap();
        assert!(store.plugin_logs("cleared").unwrap().is_empty());
    }
}
