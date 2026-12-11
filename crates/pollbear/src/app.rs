//! Which app PollBear is running in, and where on disk it keeps its files.

use std::path::PathBuf;

/// Which app this is.
///
/// The id names the app and decides where PollBear keeps its files: what it
/// has asked so far, and answers waiting to be sent. A reverse-DNS id works
/// well. The version is stored with every answer.
///
/// ```
/// use pollbear::App;
/// let app = App::new("com.example.editor", env!("CARGO_PKG_VERSION"));
/// assert_eq!(app.id(), "com.example.editor");
/// ```
#[derive(Clone, Debug)]
pub struct App {
    id: String,
    version: String,
    storage_dir: Option<PathBuf>,
}

impl App {
    /// The app called `id`, at `version`.
    pub fn new(id: impl Into<String>, version: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            version: version.into(),
            storage_dir: None,
        }
    }

    /// Keep PollBear's files in `dir` instead of the app's own data folder.
    pub fn storage_dir(mut self, dir: impl Into<PathBuf>) -> Self {
        self.storage_dir = Some(dir.into());
        self
    }

    /// The id given to [`App::new`].
    pub fn id(&self) -> &str {
        &self.id
    }

    /// The version given to [`App::new`].
    pub fn version(&self) -> &str {
        &self.version
    }

    /// The folder PollBear's files go in: the one given to
    /// [`App::storage_dir`], or `<the user's app data folder>/<app id>/pollbear`.
    /// `None` when there is neither.
    pub(crate) fn dir(&self) -> Option<PathBuf> {
        match &self.storage_dir {
            Some(dir) => Some(dir.clone()),
            None => default_storage_dir(&self.id),
        }
    }
}

/// `<the user's app data folder>/<app id>/pollbear`.
fn default_storage_dir(app_id: &str) -> Option<PathBuf> {
    let var = |name: &str| {
        std::env::var_os(name)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
    };
    let base = if cfg!(target_os = "macos") {
        var("HOME")?.join("Library").join("Application Support")
    } else if cfg!(windows) {
        var("LOCALAPPDATA").or_else(|| var("APPDATA"))?
    } else {
        var("XDG_DATA_HOME").or_else(|| Some(var("HOME")?.join(".local").join("share")))?
    };
    Some(base.join(safe_name(app_id)).join("pollbear"))
}

/// `name` with anything that is awkward in a folder name replaced.
fn safe_name(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') {
                c
            } else {
                '_'
            }
        })
        .collect();
    let trimmed = cleaned.trim_matches('.');
    if trimmed.is_empty() {
        "app".to_owned()
    } else {
        trimmed.to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folder_names_are_made_safe() {
        assert_eq!(safe_name("com.example.editor"), "com.example.editor");
        assert_eq!(safe_name("My App/2"), "My_App_2");
        assert_eq!(safe_name(".."), "app");
        assert_eq!(safe_name(""), "app");
    }

    #[test]
    fn a_given_folder_wins_over_the_default() {
        let app = App::new("com.example.editor", "1.2.0").storage_dir("/somewhere/else");
        assert_eq!(app.dir(), Some(PathBuf::from("/somewhere/else")));
    }

    #[test]
    fn the_default_folder_is_named_after_the_app() {
        // Every platform this runs on has a home or app-data folder set.
        let dir = App::new("com.example/editor", "1.2.0").dir().unwrap();
        assert!(dir.ends_with(PathBuf::from("com.example_editor").join("pollbear")));
    }
}
