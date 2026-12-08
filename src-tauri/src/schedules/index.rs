use super::*;

#[derive(Default)]
pub(super) struct Index {
    revision: Option<String>,
    tasks: Vec<(String, Schedule)>,
}

impl Index {
    pub(super) fn due(
        &mut self,
        store: &storage::Store,
        now: DateTime<Utc>,
    ) -> storage::Result<Vec<(String, Schedule)>> {
        let revision = store.catalog_revision()?;
        if self.revision.as_ref() != Some(&revision) {
            let mut tasks = Vec::new();
            for record in store.plugins()?.iter().filter(|record| {
                record.enabled
                    && record
                        .manifest
                        .permissions
                        .iter()
                        .any(|p| p == "schedule:manage")
            }) {
                let snapshot = store
                    .platform_catalog(&record.manifest.id)
                    .map_err(|e| e.to_string())?;
                for value in snapshot
                    .entries
                    .get("schedules")
                    .into_iter()
                    .flat_map(|items| items.values())
                {
                    let Ok(schedule) = serde_json::from_value::<Schedule>(value.clone()) else {
                        continue;
                    };
                    if schedule.enabled && schedule.approved && schedule.next.is_some() {
                        tasks.push((record.manifest.id.clone(), schedule));
                    }
                }
            }
            self.tasks = tasks;
            self.revision = Some(revision);
        }
        Ok(self
            .tasks
            .iter()
            .filter(|(_, schedule)| schedule.next.is_some_and(|next| next <= now))
            .cloned()
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deadline_checks_use_wall_clock_and_preserve_overdue_tasks() {
        let store = storage::Store::open(std::path::Path::new(":memory:")).unwrap();
        let now = Utc::now();
        let schedule: Schedule = serde_json::from_value(
            json!({"id":"later","commandId":"test", "enabled":true,"approved":true,"next":now}),
        )
        .unwrap();
        let mut index = Index {
            revision: Some(store.catalog_revision().unwrap()),
            tasks: vec![("test".into(), schedule)],
        };
        assert!(
            index
                .due(&store, now - chrono::Duration::seconds(1))
                .unwrap()
                .is_empty()
        );
        assert_eq!(index.due(&store, now).unwrap().len(), 1);
        assert_eq!(
            index
                .due(&store, now + chrono::Duration::hours(1))
                .unwrap()
                .len(),
            1
        );
        store
            .db
            .execute(
                "INSERT INTO plugins VALUES('test','{}','.',0,'directory')",
                [],
            )
            .unwrap();
        assert!(index.due(&store, now).unwrap().is_empty());
    }
}
