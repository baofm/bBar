use super::window_actions;
use crate::{
    models::{CommandItem, ExecuteResult},
    plugin_input::Selection,
    storage::Result,
};
use std::path::{Path, PathBuf};
use tauri::AppHandle;

#[derive(Clone)]
enum Operation {
    Add(Vec<PathBuf>),
    Copy(String),
    Open(window_actions::Action, String),
}

#[derive(Clone)]
pub struct Action {
    pub item: CommandItem,
    operation: Operation,
}

fn display_path(path: &Path) -> String {
    let path = path.to_string_lossy();
    if let Some(unc) = path.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{unc}")
    } else {
        path.trim_start_matches(r"\\?\").into()
    }
}

pub fn capture(selection: Option<&Selection>) -> Vec<Action> {
    let Some(selection) = selection.filter(|s| s.kind == "files" && !s.files.is_empty()) else {
        return vec![];
    };
    let paths: Vec<_> = selection
        .files
        .iter()
        .filter_map(|file| file.path.clone())
        .collect();
    if paths.len() != selection.files.len() {
        return vec![];
    }
    let names = selection
        .files
        .iter()
        .map(|file| file.info.name.as_str())
        .collect::<Vec<_>>()
        .join("\r\n");
    let copied_paths = paths
        .iter()
        .map(|path| display_path(path))
        .collect::<Vec<_>>()
        .join("\r\n");
    let mut actions = vec![];
    for (id, title, operation) in [
        ("add", "加入「本地启动」", Operation::Add(paths.clone())),
        ("copy-path", "复制路径", Operation::Copy(copied_paths)),
        ("copy-name", "复制文件名称", Operation::Copy(names)),
    ] {
        actions.push(Action {
            item: CommandItem {
                id: format!("panel:selection:{id}"),
                title: title.into(),
                subtitle: "选中的文件或文件夹".into(),
                kind: "builtin".into(),
                icon: None,
                keywords: vec![],
            },
            operation,
        });
    }
    if paths.len() == 1 && selection.files[0].info.kind == "directory" {
        let directory = display_path(&paths[0]);
        actions.extend(
            window_actions::selected_directory_actions(&directory)
                .into_iter()
                .map(|action| Action {
                    item: action.item.clone(),
                    operation: Operation::Open(action, directory.clone()),
                }),
        );
    }
    actions
}

impl Action {
    pub async fn execute(&self, app: &AppHandle) -> Result<ExecuteResult> {
        let (kind, message) = match &self.operation {
            Operation::Add(paths) => {
                crate::host_catalog::add_paths(app, paths.clone()).await?;
                ("updated", "所选项目已加入本地启动".to_owned())
            }
            Operation::Copy(text) => {
                arboard::Clipboard::new()
                    .map_err(|e| e.to_string())?
                    .set_text(text)
                    .map_err(|e| e.to_string())?;
                (
                    "copied",
                    format!(
                        "{}已复制到剪贴板",
                        if self.item.id.ends_with("copy-path") {
                            "路径"
                        } else {
                            "文件名称"
                        }
                    ),
                )
            }
            Operation::Open(action, directory) => {
                return action
                    .execute(directory)
                    .map(|_| ExecuteResult::action("launched"));
            }
        };
        if let Err(error) = crate::notifications::show_host(app, "超级面板", &message) {
            crate::host_error!("超级面板通知发送失败：{error}");
        }
        Ok(ExecuteResult::action(kind))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn actions_use_selected_paths_and_preserve_multiple_files() {
        let root = tempfile::tempdir().unwrap();
        let folder = root.path().join("子目录 & 空格 %TEST%");
        std::fs::create_dir(&folder).unwrap();
        let file = root.path().join("sample.json");
        std::fs::write(&file, "{}").unwrap();
        let selection = Selection::from_paths(vec![folder.clone(), file]).unwrap();
        let actions = capture(Some(&selection));
        assert_eq!(actions.len(), 3);
        let Operation::Copy(names) = &actions[2].operation else {
            panic!()
        };
        assert_eq!(names, "子目录 & 空格 %TEST%\r\nsample.json");
        let Operation::Copy(paths) = &actions[1].operation else {
            panic!()
        };
        assert!(!paths.contains(r"\\?\"));
        assert!(paths.ends_with("sample.json"));
        let selection = Selection::from_paths(vec![folder]).unwrap();
        let actions = capture(Some(&selection));
        #[cfg(target_os = "macos")]
        assert!(
            actions
                .iter()
                .any(|item| item.item.id == "panel:selection:terminal")
        );
        #[cfg(windows)]
        {
            let action = actions
                .iter()
                .find(|a| a.item.id == "panel:selection:cmd")
                .unwrap();
            let Operation::Open(_, directory) = &action.operation else {
                panic!()
            };
            assert!(directory.ends_with("子目录 & 空格 %TEST%"));
        }
        assert!(capture(None).is_empty());
        let image = Selection::from_image(image::RgbaImage::new(2, 2)).unwrap();
        assert!(capture(Some(&image)).is_empty());
    }
}
