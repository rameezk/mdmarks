use std::path::{Path, PathBuf};

use crate::config::Spaces;
use crate::normalize::{normalize_page, NormalizedUrl};
use crate::select::by_exact_url;
use crate::store::{Store, StoreError, StoredBookmark};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LaunchSpec {
    pub browser: Option<String>,
    pub profile_dir: Option<String>,
    pub url: String,
    pub reuse_tab: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenTab {
    pub window_id: String,
    pub window_rank: usize,
    pub index: usize,
    pub active: bool,
    pub url: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpenedVia {
    ExistingTab,
    Launch,
}

#[derive(Debug)]
pub struct Opened {
    pub bookmark: StoredBookmark,
    pub via: OpenedVia,
}

pub struct SpaceResolver<'a> {
    pub override_space: Option<&'a str>,
    pub default_space: Option<&'a str>,
    pub spaces: &'a Spaces,
    pub app_support: &'a Path,
}

pub fn build_argv(spec: &LaunchSpec) -> Vec<String> {
    match (&spec.browser, &spec.profile_dir) {
        (None, _) => vec!["open".to_string(), spec.url.clone()],
        (Some(browser), None) => vec![
            "open".to_string(),
            "-a".to_string(),
            browser.clone(),
            spec.url.clone(),
        ],
        (Some(browser), Some(dir)) => vec![
            "open".to_string(),
            "-na".to_string(),
            browser.clone(),
            "--args".to_string(),
            format!("--profile-directory={dir}"),
            spec.url.clone(),
        ],
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum ProfileResolveError {
    LocalStateAbsent(PathBuf),
    LocalStateUnreadable(PathBuf),
    LocalStateMalformed(PathBuf),
    NoProfileNamed { display_name: String, path: PathBuf },
    AmbiguousProfileName { display_name: String, path: PathBuf },
}

impl std::fmt::Display for ProfileResolveError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ProfileResolveError::LocalStateAbsent(path) => {
                write!(f, "browser profile state not found at {}", path.display())
            }
            ProfileResolveError::LocalStateUnreadable(path) => {
                write!(
                    f,
                    "browser profile state at {} is unreadable",
                    path.display()
                )
            }
            ProfileResolveError::LocalStateMalformed(path) => {
                write!(
                    f,
                    "browser profile state at {} is malformed",
                    path.display()
                )
            }
            ProfileResolveError::NoProfileNamed { display_name, path } => write!(
                f,
                "no browser profile named \"{display_name}\" in {}",
                path.display()
            ),
            ProfileResolveError::AmbiguousProfileName { display_name, path } => write!(
                f,
                "more than one browser profile named \"{display_name}\" in {}",
                path.display()
            ),
        }
    }
}

impl std::error::Error for ProfileResolveError {}

pub fn default_support_dir(browser: &str) -> Option<&'static str> {
    match browser {
        "Google Chrome" => Some("Google/Chrome"),
        _ => None,
    }
}

pub fn resolve_profile_dir(
    local_state_path: &Path,
    display_name: &str,
) -> Result<String, ProfileResolveError> {
    let contents = match std::fs::read_to_string(local_state_path) {
        Ok(contents) => contents,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Err(ProfileResolveError::LocalStateAbsent(
                local_state_path.to_path_buf(),
            ))
        }
        Err(_) => {
            return Err(ProfileResolveError::LocalStateUnreadable(
                local_state_path.to_path_buf(),
            ))
        }
    };

    let value: serde_json::Value = serde_json::from_str(&contents)
        .map_err(|_| ProfileResolveError::LocalStateMalformed(local_state_path.to_path_buf()))?;

    let info_cache = value
        .get("profile")
        .and_then(|p| p.get("info_cache"))
        .and_then(|c| c.as_object())
        .ok_or_else(|| ProfileResolveError::LocalStateMalformed(local_state_path.to_path_buf()))?;

    let mut matches = info_cache
        .iter()
        .filter(|(_, entry)| entry.get("name").and_then(|n| n.as_str()) == Some(display_name))
        .map(|(dir, _)| dir.clone());

    let first = matches
        .next()
        .ok_or_else(|| ProfileResolveError::NoProfileNamed {
            display_name: display_name.to_string(),
            path: local_state_path.to_path_buf(),
        })?;

    if matches.next().is_some() {
        return Err(ProfileResolveError::AmbiguousProfileName {
            display_name: display_name.to_string(),
            path: local_state_path.to_path_buf(),
        });
    }

    Ok(first)
}

pub trait Launcher {
    fn launch(&self, spec: &LaunchSpec) -> Result<(), LaunchError>;
    fn open_tabs(&self, browser: &str) -> Result<Vec<OpenTab>, LaunchError>;
    fn focus_tab(&self, browser: &str, tab: &OpenTab) -> Result<(), LaunchError>;
}

#[derive(Debug)]
pub enum LaunchError {
    Spawn(std::io::Error),
    Failed(std::process::ExitStatus),
}

pub fn pick_tab<'a>(
    tabs: &'a [OpenTab],
    url: &str,
    reuse_tab_prefix: Option<&NormalizedUrl>,
) -> Option<&'a OpenTab> {
    let target = normalize_page(url).ok()?;
    let scope = reuse_tab_prefix.filter(|prefix| target.is_within(prefix));
    tabs.iter()
        .filter_map(|tab| {
            let page = normalize_page(&tab.url).ok()?;
            if page == target {
                Some((false, tab))
            } else if scope.is_some_and(|prefix| page.is_within(prefix)) {
                Some((true, tab))
            } else {
                None
            }
        })
        .min_by_key(|(via_prefix, tab)| (*via_prefix, tab.window_rank, !tab.active, tab.index))
        .map(|(_, tab)| tab)
}

pub fn parse_tab_listing(listing: &str) -> Vec<OpenTab> {
    let mut window_ids: Vec<&str> = Vec::new();
    listing
        .lines()
        .filter_map(|line| {
            let mut fields = line.splitn(4, '\t');
            let window_id = fields.next()?;
            let active_index: usize = fields.next()?.parse().ok()?;
            let index: usize = fields.next()?.parse().ok()?;
            let url = fields.next()?;
            let window_rank = match window_ids.iter().position(|id| *id == window_id) {
                Some(rank) => rank,
                None => {
                    window_ids.push(window_id);
                    window_ids.len() - 1
                }
            };
            Some(OpenTab {
                window_id: window_id.to_string(),
                window_rank,
                index,
                active: index == active_index,
                url: url.to_string(),
            })
        })
        .collect()
}

fn applescript_string(raw: &str) -> String {
    format!("\"{}\"", raw.replace('\\', "\\\\").replace('"', "\\\""))
}

fn list_tabs_script(browser: &str) -> String {
    let app = applescript_string(browser);
    format!(
        r#"on run argv
	if application {app} is not running then return ""
	set sep to character id 9
	set out to {{}}
	tell application {app}
		repeat with w in windows
			set wid to id of w
			set ai to active tab index of w
			set urls to URL of tabs of w
			repeat with i from 1 to count of urls
				set end of out to (wid as text) & sep & (ai as text) & sep & (i as text) & sep & (item i of urls)
			end repeat
		end repeat
	end tell
	set AppleScript's text item delimiters to linefeed
	return out as text
end run"#
    )
}

fn focus_tab_script(browser: &str) -> String {
    let app = applescript_string(browser);
    format!(
        r#"on run argv
	set wid to item 1 of argv
	set ti to (item 2 of argv) as integer
	tell application {app}
		repeat with w in windows
			if (id of w as text) is wid then
				set active tab index of w to ti
				set index of w to 1
				activate
				return
			end if
		end repeat
	end tell
	error "window " & wid & " is gone"
end run"#
    )
}

impl std::fmt::Display for LaunchError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            LaunchError::Spawn(e) => write!(f, "could not launch: {e}"),
            LaunchError::Failed(status) => write!(f, "launch command failed: {status}"),
        }
    }
}

impl std::error::Error for LaunchError {}

pub struct SystemLauncher;

impl Launcher for SystemLauncher {
    fn launch(&self, spec: &LaunchSpec) -> Result<(), LaunchError> {
        let argv = build_argv(spec);
        let status = std::process::Command::new(&argv[0])
            .args(&argv[1..])
            .status()
            .map_err(LaunchError::Spawn)?;
        if status.success() {
            Ok(())
        } else {
            Err(LaunchError::Failed(status))
        }
    }

    fn open_tabs(&self, browser: &str) -> Result<Vec<OpenTab>, LaunchError> {
        let output = std::process::Command::new("osascript")
            .args(["-e", &list_tabs_script(browser)])
            .stderr(std::process::Stdio::null())
            .output()
            .map_err(LaunchError::Spawn)?;
        if !output.status.success() {
            return Err(LaunchError::Failed(output.status));
        }
        Ok(parse_tab_listing(&String::from_utf8_lossy(&output.stdout)))
    }

    fn focus_tab(&self, browser: &str, tab: &OpenTab) -> Result<(), LaunchError> {
        let status = std::process::Command::new("osascript")
            .args([
                "-e",
                &focus_tab_script(browser),
                &tab.window_id,
                &tab.index.to_string(),
            ])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .map_err(LaunchError::Spawn)?;
        if status.success() {
            Ok(())
        } else {
            Err(LaunchError::Failed(status))
        }
    }
}

#[derive(Debug)]
pub enum OpenError {
    NotFound(String),
    UnknownSpace(String),
    ProfileUnsupported {
        space: String,
        browser: String,
    },
    ProfileResolve {
        space: String,
        source: ProfileResolveError,
    },
    InvalidReuseTabPrefix {
        prefix: String,
        problem: &'static str,
    },
    Store(StoreError),
    Launch(LaunchError),
}

impl std::fmt::Display for OpenError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            OpenError::NotFound(url) => write!(f, "no bookmark with url: {url}"),
            OpenError::UnknownSpace(name) => {
                write!(f, "space \"{name}\" is not defined in config")
            }
            OpenError::ProfileUnsupported { space, browser } => write!(
                f,
                "space \"{space}\" sets a {browser} profile, which is not supported yet"
            ),
            OpenError::ProfileResolve { space, source } => {
                write!(f, "space \"{space}\": {source}")
            }
            OpenError::InvalidReuseTabPrefix { prefix, problem } => {
                write!(f, "reuse_tab_prefix \"{prefix}\" {problem}")
            }
            OpenError::Store(e) => write!(f, "{e}"),
            OpenError::Launch(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for OpenError {}

pub fn open(
    store: &Store,
    url: &str,
    resolver: &SpaceResolver,
    launcher: &dyn Launcher,
) -> Result<Opened, OpenError> {
    let target = by_exact_url(store, url)
        .map_err(OpenError::Store)?
        .ok_or_else(|| OpenError::NotFound(url.to_string()))?;
    let reuse_tab_prefix = resolve_reuse_tab_prefix(&target)?;
    let spec = resolve_launch_spec(resolver, &target)?;
    if focus_existing_tab(&spec, reuse_tab_prefix.as_ref(), launcher) {
        return Ok(Opened {
            bookmark: target,
            via: OpenedVia::ExistingTab,
        });
    }
    launcher.launch(&spec).map_err(OpenError::Launch)?;
    Ok(Opened {
        bookmark: target,
        via: OpenedVia::Launch,
    })
}

fn resolve_reuse_tab_prefix(target: &StoredBookmark) -> Result<Option<NormalizedUrl>, OpenError> {
    let Some(raw) = target.frontmatter.reuse_tab_prefix.as_deref() else {
        return Ok(None);
    };
    let invalid = |problem| OpenError::InvalidReuseTabPrefix {
        prefix: raw.to_string(),
        problem,
    };
    let prefix = normalize_page(raw).map_err(|_| invalid("is not a valid url"))?;
    let covers_bookmark = normalize_page(&target.frontmatter.url)
        .map(|page| page.is_within(&prefix))
        .unwrap_or(false);
    if !covers_bookmark {
        return Err(invalid("does not cover the bookmark url"));
    }
    Ok(Some(prefix))
}

fn focus_existing_tab(
    spec: &LaunchSpec,
    reuse_tab_prefix: Option<&NormalizedUrl>,
    launcher: &dyn Launcher,
) -> bool {
    let Some(browser) = spec.browser.as_deref().filter(|_| spec.reuse_tab) else {
        return false;
    };
    let Ok(tabs) = launcher.open_tabs(browser) else {
        return false;
    };
    pick_tab(&tabs, &spec.url, reuse_tab_prefix)
        .is_some_and(|tab| launcher.focus_tab(browser, tab).is_ok())
}

fn resolve_launch_spec(
    resolver: &SpaceResolver,
    target: &StoredBookmark,
) -> Result<LaunchSpec, OpenError> {
    let url = target.frontmatter.url.clone();
    let name = resolver
        .override_space
        .or(target.frontmatter.space.as_deref())
        .or(resolver.default_space);

    let name = match name {
        None => {
            return Ok(LaunchSpec {
                browser: None,
                profile_dir: None,
                url,
                reuse_tab: false,
            })
        }
        Some(name) => name,
    };

    let space = resolver
        .spaces
        .get(name)
        .ok_or_else(|| OpenError::UnknownSpace(name.to_string()))?;

    let chromium_support_dir = space
        .chromium_support_dir
        .as_deref()
        .or_else(|| default_support_dir(&space.browser));

    let profile_dir = match &space.profile {
        None => None,
        Some(display_name) => {
            let support_dir =
                chromium_support_dir.ok_or_else(|| OpenError::ProfileUnsupported {
                    space: name.to_string(),
                    browser: space.browser.clone(),
                })?;
            let local_state = resolver.app_support.join(support_dir).join("Local State");
            let dir = resolve_profile_dir(&local_state, display_name).map_err(|source| {
                OpenError::ProfileResolve {
                    space: name.to_string(),
                    source,
                }
            })?;
            Some(dir)
        }
    };

    Ok(LaunchSpec {
        browser: Some(space.browser.clone()),
        profile_dir,
        url,
        reuse_tab: space.reuse_tab && chromium_support_dir.is_some(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::SpaceConfig;
    use std::cell::RefCell;
    use tempfile::TempDir;

    #[derive(Default)]
    struct RecordingLauncher {
        argvs: RefCell<Vec<Vec<String>>>,
        tabs: Vec<OpenTab>,
        listing_fails: bool,
        focus_fails: bool,
        listed: RefCell<Vec<String>>,
        focused: RefCell<Vec<(String, OpenTab)>>,
    }

    fn failed_status() -> std::process::ExitStatus {
        use std::os::unix::process::ExitStatusExt;
        std::process::ExitStatus::from_raw(1 << 8)
    }

    impl Launcher for RecordingLauncher {
        fn launch(&self, spec: &LaunchSpec) -> Result<(), LaunchError> {
            self.argvs.borrow_mut().push(build_argv(spec));
            Ok(())
        }

        fn open_tabs(&self, browser: &str) -> Result<Vec<OpenTab>, LaunchError> {
            self.listed.borrow_mut().push(browser.to_string());
            if self.listing_fails {
                return Err(LaunchError::Failed(failed_status()));
            }
            Ok(self.tabs.clone())
        }

        fn focus_tab(&self, browser: &str, tab: &OpenTab) -> Result<(), LaunchError> {
            if self.focus_fails {
                return Err(LaunchError::Failed(failed_status()));
            }
            self.focused
                .borrow_mut()
                .push((browser.to_string(), tab.clone()));
            Ok(())
        }
    }

    fn seed(store: &Store, name: &str, url: &str, title: &str) {
        store.ensure_dir().unwrap();
        let content = format!("---\nurl: {url}\ntitle: {title}\n---\n\n");
        std::fs::write(store.root().join(name), content).unwrap();
    }

    fn seed_with_space(store: &Store, name: &str, url: &str, title: &str, space: &str) {
        store.ensure_dir().unwrap();
        let content = format!("---\nurl: {url}\ntitle: {title}\nspace: {space}\n---\n\n");
        std::fs::write(store.root().join(name), content).unwrap();
    }

    fn spaces(pairs: &[(&str, &str, Option<&str>)]) -> Spaces {
        pairs
            .iter()
            .map(|(name, browser, profile)| {
                (
                    name.to_string(),
                    SpaceConfig {
                        browser: browser.to_string(),
                        profile: profile.map(str::to_string),
                        chromium_support_dir: None,
                        reuse_tab: true,
                    },
                )
            })
            .collect()
    }

    fn resolver<'a>(
        override_space: Option<&'a str>,
        default_space: Option<&'a str>,
        spaces: &'a Spaces,
    ) -> SpaceResolver<'a> {
        SpaceResolver {
            override_space,
            default_space,
            spaces,
            app_support: Path::new("/nonexistent"),
        }
    }

    #[test]
    fn spaceless_bookmark_records_launchservices_default_argv() {
        let dir = TempDir::new().unwrap();
        let store = Store::new(dir.path());
        let url = "https://example.com/page?utm_source=news&id=7";
        seed(&store, "a.md", url, "Page");

        let no_spaces = spaces(&[]);
        let launcher = RecordingLauncher::default();
        let opened = open(&store, url, &resolver(None, None, &no_spaces), &launcher).unwrap();

        assert_eq!(opened.bookmark.frontmatter.url, url);
        assert_eq!(opened.via, OpenedVia::Launch);
        assert_eq!(
            *launcher.argvs.borrow(),
            vec![vec!["open".to_string(), url.to_string()]]
        );
    }

    #[test]
    fn launched_url_is_verbatim_with_tracking_params_intact() {
        let dir = TempDir::new().unwrap();
        let store = Store::new(dir.path());
        let url = "https://example.com/x?utm_campaign=spring&ref=twitter#frag";
        seed(&store, "a.md", url, "X");

        let no_spaces = spaces(&[]);
        let launcher = RecordingLauncher::default();
        open(&store, url, &resolver(None, None, &no_spaces), &launcher).unwrap();

        assert_eq!(launcher.argvs.borrow()[0][1], url);
    }

    #[test]
    fn no_match_errors_and_launches_nothing() {
        let dir = TempDir::new().unwrap();
        let store = Store::new(dir.path());
        seed(&store, "a.md", "https://example.com/a", "A");

        let no_spaces = spaces(&[]);
        let launcher = RecordingLauncher::default();
        let err = open(
            &store,
            "https://example.com/nope",
            &resolver(None, None, &no_spaces),
            &launcher,
        )
        .unwrap_err();

        assert!(matches!(err, OpenError::NotFound(_)));
        assert!(launcher.argvs.borrow().is_empty(), "nothing launched");
    }

    #[test]
    fn near_duplicate_url_does_not_match() {
        let dir = TempDir::new().unwrap();
        let store = Store::new(dir.path());
        seed(&store, "a.md", "https://example.com/page", "Page");

        let no_spaces = spaces(&[]);
        let launcher = RecordingLauncher::default();
        for near in [
            "https://example.com/page/",
            "http://example.com/page",
            "https://example.com/page?utm_source=news",
        ] {
            let err = open(&store, near, &resolver(None, None, &no_spaces), &launcher).unwrap_err();
            assert!(matches!(err, OpenError::NotFound(_)), "{near}");
        }
        assert!(launcher.argvs.borrow().is_empty());
    }

    #[test]
    fn bookmark_space_without_profile_records_open_a_browser() {
        let dir = TempDir::new().unwrap();
        let store = Store::new(dir.path());
        let url = "https://work.example.com/x?ref=t";
        seed_with_space(&store, "a.md", url, "Work", "work");
        let spaces = spaces(&[("work", "Safari", None)]);

        let launcher = RecordingLauncher::default();
        open(&store, url, &resolver(None, None, &spaces), &launcher).unwrap();

        assert_eq!(
            *launcher.argvs.borrow(),
            vec![vec![
                "open".to_string(),
                "-a".to_string(),
                "Safari".to_string(),
                url.to_string(),
            ]]
        );
    }

    #[test]
    fn flag_overrides_bookmark_space() {
        let dir = TempDir::new().unwrap();
        let store = Store::new(dir.path());
        let url = "https://example.com/x";
        seed_with_space(&store, "a.md", url, "X", "work");
        let spaces = spaces(&[("work", "Safari", None), ("home", "Firefox", None)]);

        let launcher = RecordingLauncher::default();
        open(
            &store,
            url,
            &resolver(Some("home"), None, &spaces),
            &launcher,
        )
        .unwrap();

        assert_eq!(launcher.argvs.borrow()[0][2], "Firefox");
    }

    #[test]
    fn default_space_used_when_no_flag_and_no_bookmark_space() {
        let dir = TempDir::new().unwrap();
        let store = Store::new(dir.path());
        let url = "https://example.com/x";
        seed(&store, "a.md", url, "X");
        let spaces = spaces(&[("personal", "Safari", None)]);

        let launcher = RecordingLauncher::default();
        open(
            &store,
            url,
            &resolver(None, Some("personal"), &spaces),
            &launcher,
        )
        .unwrap();

        assert_eq!(launcher.argvs.borrow()[0][2], "Safari");
    }

    #[test]
    fn bookmark_space_beats_default_space() {
        let dir = TempDir::new().unwrap();
        let store = Store::new(dir.path());
        let url = "https://example.com/x";
        seed_with_space(&store, "a.md", url, "X", "work");
        let spaces = spaces(&[("work", "Safari", None), ("personal", "Firefox", None)]);

        let launcher = RecordingLauncher::default();
        open(
            &store,
            url,
            &resolver(None, Some("personal"), &spaces),
            &launcher,
        )
        .unwrap();

        assert_eq!(launcher.argvs.borrow()[0][2], "Safari");
    }

    #[test]
    fn override_beats_default_space() {
        let dir = TempDir::new().unwrap();
        let store = Store::new(dir.path());
        let url = "https://example.com/x";
        seed(&store, "a.md", url, "X");
        let spaces = spaces(&[("work", "Safari", None), ("personal", "Firefox", None)]);

        let launcher = RecordingLauncher::default();
        open(
            &store,
            url,
            &resolver(Some("work"), Some("personal"), &spaces),
            &launcher,
        )
        .unwrap();

        assert_eq!(launcher.argvs.borrow()[0][2], "Safari");
    }

    #[test]
    fn default_space_absent_from_config_errors_and_launches_nothing() {
        let dir = TempDir::new().unwrap();
        let store = Store::new(dir.path());
        let url = "https://example.com/x";
        seed(&store, "a.md", url, "X");
        let no_spaces = spaces(&[]);

        let launcher = RecordingLauncher::default();
        let err = open(
            &store,
            url,
            &resolver(None, Some("ghost"), &no_spaces),
            &launcher,
        )
        .unwrap_err();

        assert!(matches!(err, OpenError::UnknownSpace(name) if name == "ghost"));
        assert!(launcher.argvs.borrow().is_empty());
    }

    #[test]
    fn named_space_absent_from_config_errors_and_launches_nothing() {
        let dir = TempDir::new().unwrap();
        let store = Store::new(dir.path());
        let url = "https://example.com/x";
        seed_with_space(&store, "a.md", url, "X", "ghost");
        let no_spaces = spaces(&[]);

        let launcher = RecordingLauncher::default();
        let err = open(&store, url, &resolver(None, None, &no_spaces), &launcher).unwrap_err();

        assert!(matches!(err, OpenError::UnknownSpace(name) if name == "ghost"));
        assert!(launcher.argvs.borrow().is_empty());
    }

    #[test]
    fn flag_space_absent_from_config_errors_and_launches_nothing() {
        let dir = TempDir::new().unwrap();
        let store = Store::new(dir.path());
        let url = "https://example.com/x";
        seed(&store, "a.md", url, "X");
        let spaces = spaces(&[("work", "Safari", None)]);

        let launcher = RecordingLauncher::default();
        let err = open(
            &store,
            url,
            &resolver(Some("ghost"), None, &spaces),
            &launcher,
        )
        .unwrap_err();

        assert!(matches!(err, OpenError::UnknownSpace(name) if name == "ghost"));
        assert!(launcher.argvs.borrow().is_empty());
    }

    const LOCAL_STATE: &str = r#"{
        "profile": {
            "info_cache": {
                "Default": { "name": "Personal" },
                "Profile 1": { "name": "Work" }
            }
        }
    }"#;

    fn write_local_state(app_support: &Path, support_dir: &str, contents: &str) {
        let dir = app_support.join(support_dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("Local State"), contents).unwrap();
    }

    fn resolver_with_support<'a>(spaces: &'a Spaces, app_support: &'a Path) -> SpaceResolver<'a> {
        SpaceResolver {
            override_space: None,
            default_space: None,
            spaces,
            app_support,
        }
    }

    fn chromium_space(
        name: &str,
        browser: &str,
        profile: &str,
        support_dir: Option<&str>,
    ) -> Spaces {
        let mut map = Spaces::new();
        map.insert(
            name.to_string(),
            SpaceConfig {
                browser: browser.to_string(),
                profile: Some(profile.to_string()),
                chromium_support_dir: support_dir.map(str::to_string),
                reuse_tab: true,
            },
        );
        map
    }

    #[test]
    fn chrome_profile_records_profile_directory_argv_with_verbatim_url() {
        let dir = TempDir::new().unwrap();
        let store = Store::new(dir.path());
        let url = "https://work.example.com/x?utm_source=news#frag";
        seed_with_space(&store, "a.md", url, "X", "work");

        let app_support = TempDir::new().unwrap();
        write_local_state(app_support.path(), "Google/Chrome", LOCAL_STATE);
        let spaces = chromium_space("work", "Google Chrome", "Work", None);

        let launcher = RecordingLauncher::default();
        open(
            &store,
            url,
            &resolver_with_support(&spaces, app_support.path()),
            &launcher,
        )
        .unwrap();

        assert_eq!(
            *launcher.argvs.borrow(),
            vec![vec![
                "open".to_string(),
                "-na".to_string(),
                "Google Chrome".to_string(),
                "--args".to_string(),
                "--profile-directory=Profile 1".to_string(),
                url.to_string(),
            ]]
        );
    }

    #[test]
    fn chromium_fork_uses_configured_support_dir() {
        let dir = TempDir::new().unwrap();
        let store = Store::new(dir.path());
        let url = "https://example.com/x";
        seed_with_space(&store, "a.md", url, "X", "work");

        let app_support = TempDir::new().unwrap();
        write_local_state(app_support.path(), "net.imput.helium", LOCAL_STATE);
        let spaces = chromium_space("work", "Helium", "Work", Some("net.imput.helium"));

        let launcher = RecordingLauncher::default();
        open(
            &store,
            url,
            &resolver_with_support(&spaces, app_support.path()),
            &launcher,
        )
        .unwrap();

        assert_eq!(
            *launcher.argvs.borrow(),
            vec![vec![
                "open".to_string(),
                "-na".to_string(),
                "Helium".to_string(),
                "--args".to_string(),
                "--profile-directory=Profile 1".to_string(),
                url.to_string(),
            ]]
        );
    }

    #[test]
    fn profile_on_unknown_chromium_browser_errors_and_launches_nothing() {
        let dir = TempDir::new().unwrap();
        let store = Store::new(dir.path());
        let url = "https://example.com/x";
        seed_with_space(&store, "a.md", url, "X", "work");

        let app_support = TempDir::new().unwrap();
        let spaces = chromium_space("work", "Firefox", "Work", None);

        let launcher = RecordingLauncher::default();
        let err = open(
            &store,
            url,
            &resolver_with_support(&spaces, app_support.path()),
            &launcher,
        )
        .unwrap_err();

        assert!(matches!(err, OpenError::ProfileUnsupported { .. }));
        assert!(launcher.argvs.borrow().is_empty());
    }

    #[test]
    fn absent_profile_errors_and_launches_nothing() {
        let dir = TempDir::new().unwrap();
        let store = Store::new(dir.path());
        let url = "https://example.com/x";
        seed_with_space(&store, "a.md", url, "X", "work");

        let app_support = TempDir::new().unwrap();
        write_local_state(app_support.path(), "Google/Chrome", LOCAL_STATE);
        let spaces = chromium_space("work", "Google Chrome", "Nonexistent", None);

        let launcher = RecordingLauncher::default();
        let err = open(
            &store,
            url,
            &resolver_with_support(&spaces, app_support.path()),
            &launcher,
        )
        .unwrap_err();

        assert!(matches!(
            err,
            OpenError::ProfileResolve {
                source: ProfileResolveError::NoProfileNamed { .. },
                ..
            }
        ));
        assert!(launcher.argvs.borrow().is_empty());
    }

    #[test]
    fn missing_local_state_errors_and_launches_nothing() {
        let dir = TempDir::new().unwrap();
        let store = Store::new(dir.path());
        let url = "https://example.com/x";
        seed_with_space(&store, "a.md", url, "X", "work");

        let app_support = TempDir::new().unwrap();
        let spaces = chromium_space("work", "Google Chrome", "Work", None);

        let launcher = RecordingLauncher::default();
        let err = open(
            &store,
            url,
            &resolver_with_support(&spaces, app_support.path()),
            &launcher,
        )
        .unwrap_err();

        assert!(matches!(
            err,
            OpenError::ProfileResolve {
                source: ProfileResolveError::LocalStateAbsent(_),
                ..
            }
        ));
        assert!(launcher.argvs.borrow().is_empty());
    }

    #[test]
    fn resolve_profile_dir_table() {
        let app_support = TempDir::new().unwrap();
        let present = app_support.path().join("present");
        std::fs::create_dir_all(&present).unwrap();
        let present_path = present.join("Local State");
        std::fs::write(&present_path, LOCAL_STATE).unwrap();

        let malformed = app_support.path().join("malformed");
        std::fs::create_dir_all(&malformed).unwrap();
        let malformed_path = malformed.join("Local State");
        std::fs::write(&malformed_path, "{ not valid json").unwrap();

        let absent_path = app_support.path().join("absent").join("Local State");

        let duplicate = app_support.path().join("duplicate");
        std::fs::create_dir_all(&duplicate).unwrap();
        let duplicate_path = duplicate.join("Local State");
        std::fs::write(
            &duplicate_path,
            r#"{"profile":{"info_cache":{"Default":{"name":"Work"},"Profile 1":{"name":"Work"}}}}"#,
        )
        .unwrap();

        let unreadable_dir = app_support.path().join("unreadable");
        std::fs::create_dir_all(&unreadable_dir).unwrap();

        assert_eq!(
            resolve_profile_dir(&present_path, "Work"),
            Ok("Profile 1".to_string())
        );
        assert_eq!(
            resolve_profile_dir(&present_path, "Personal"),
            Ok("Default".to_string())
        );
        assert!(matches!(
            resolve_profile_dir(&present_path, "Ghost"),
            Err(ProfileResolveError::NoProfileNamed { .. })
        ));
        assert!(matches!(
            resolve_profile_dir(&duplicate_path, "Work"),
            Err(ProfileResolveError::AmbiguousProfileName { .. })
        ));
        assert!(matches!(
            resolve_profile_dir(&malformed_path, "Work"),
            Err(ProfileResolveError::LocalStateMalformed(_))
        ));
        assert!(matches!(
            resolve_profile_dir(&absent_path, "Work"),
            Err(ProfileResolveError::LocalStateAbsent(_))
        ));
        assert!(matches!(
            resolve_profile_dir(&unreadable_dir, "Work"),
            Err(ProfileResolveError::LocalStateUnreadable(_))
        ));
    }

    fn tab(window: &str, window_rank: usize, index: usize, active: bool, url: &str) -> OpenTab {
        OpenTab {
            window_id: window.to_string(),
            window_rank,
            index,
            active,
            url: url.to_string(),
        }
    }

    fn helium_spaces(reuse_tab: bool) -> Spaces {
        let mut map = chromium_space("work", "Helium", "Work", Some("net.imput.helium"));
        map.get_mut("work").unwrap().reuse_tab = reuse_tab;
        map
    }

    fn helium_fixture(url: &str) -> (TempDir, Store, TempDir) {
        let dir = TempDir::new().unwrap();
        let store = Store::new(dir.path());
        seed_with_space(&store, "a.md", url, "X", "work");
        let app_support = TempDir::new().unwrap();
        write_local_state(app_support.path(), "net.imput.helium", LOCAL_STATE);
        (dir, store, app_support)
    }

    #[test]
    fn matching_tab_is_focused_and_nothing_launched() {
        let url = "https://example.com/docs";
        let (_dir, store, app_support) = helium_fixture(url);
        let spaces = helium_spaces(true);
        let launcher = RecordingLauncher {
            tabs: vec![
                tab("1", 0, 1, true, "https://other.example.com/"),
                tab("2", 1, 3, false, url),
            ],
            ..Default::default()
        };

        let opened = open(
            &store,
            url,
            &resolver_with_support(&spaces, app_support.path()),
            &launcher,
        )
        .unwrap();

        assert_eq!(opened.via, OpenedVia::ExistingTab);
        assert_eq!(*launcher.listed.borrow(), vec!["Helium".to_string()]);
        assert_eq!(
            *launcher.focused.borrow(),
            vec![("Helium".to_string(), tab("2", 1, 3, false, url))]
        );
        assert!(launcher.argvs.borrow().is_empty());
    }

    #[test]
    fn no_matching_tab_launches_into_the_space_profile() {
        let url = "https://example.com/docs";
        let (_dir, store, app_support) = helium_fixture(url);
        let spaces = helium_spaces(true);
        let launcher = RecordingLauncher {
            tabs: vec![tab("1", 0, 1, true, "https://example.com/docs/deeper")],
            ..Default::default()
        };

        let opened = open(
            &store,
            url,
            &resolver_with_support(&spaces, app_support.path()),
            &launcher,
        )
        .unwrap();

        assert_eq!(opened.via, OpenedVia::Launch);
        assert!(launcher.focused.borrow().is_empty());
        assert_eq!(
            launcher.argvs.borrow()[0][4],
            "--profile-directory=Profile 1"
        );
    }

    #[test]
    fn unreadable_tabs_fall_back_to_launch() {
        let url = "https://example.com/docs";
        let (_dir, store, app_support) = helium_fixture(url);
        let spaces = helium_spaces(true);
        let launcher = RecordingLauncher {
            listing_fails: true,
            ..Default::default()
        };

        let opened = open(
            &store,
            url,
            &resolver_with_support(&spaces, app_support.path()),
            &launcher,
        )
        .unwrap();

        assert_eq!(opened.via, OpenedVia::Launch);
        assert_eq!(launcher.argvs.borrow().len(), 1);
    }

    #[test]
    fn failed_focus_falls_back_to_launch() {
        let url = "https://example.com/docs";
        let (_dir, store, app_support) = helium_fixture(url);
        let spaces = helium_spaces(true);
        let launcher = RecordingLauncher {
            tabs: vec![tab("1", 0, 1, true, url)],
            focus_fails: true,
            ..Default::default()
        };

        let opened = open(
            &store,
            url,
            &resolver_with_support(&spaces, app_support.path()),
            &launcher,
        )
        .unwrap();

        assert_eq!(opened.via, OpenedVia::Launch);
        assert_eq!(launcher.argvs.borrow().len(), 1);
    }

    #[test]
    fn reuse_tab_off_never_lists_tabs() {
        let url = "https://example.com/docs";
        let (_dir, store, app_support) = helium_fixture(url);
        let spaces = helium_spaces(false);
        let launcher = RecordingLauncher {
            tabs: vec![tab("1", 0, 1, true, url)],
            ..Default::default()
        };

        let opened = open(
            &store,
            url,
            &resolver_with_support(&spaces, app_support.path()),
            &launcher,
        )
        .unwrap();

        assert_eq!(opened.via, OpenedVia::Launch);
        assert!(launcher.listed.borrow().is_empty());
    }

    #[test]
    fn non_chromium_and_spaceless_bookmarks_never_list_tabs() {
        let dir = TempDir::new().unwrap();
        let store = Store::new(dir.path());
        seed_with_space(&store, "a.md", "https://example.com/a", "A", "work");
        seed(&store, "b.md", "https://example.com/b", "B");
        let spaces = spaces(&[("work", "Safari", None)]);
        let launcher = RecordingLauncher {
            tabs: vec![tab("1", 0, 1, true, "https://example.com/a")],
            ..Default::default()
        };

        for url in ["https://example.com/a", "https://example.com/b"] {
            let opened = open(&store, url, &resolver(None, None, &spaces), &launcher).unwrap();
            assert_eq!(opened.via, OpenedVia::Launch, "{url}");
        }
        assert!(launcher.listed.borrow().is_empty());
    }

    #[test]
    fn pick_tab_matches_the_same_page_despite_cosmetic_differences() {
        let bookmark = "https://example.com/docs?id=7";
        for candidate in [
            "https://example.com/docs?id=7",
            "http://www.example.com/docs/?id=7",
            "https://example.com/docs?id=7&utm_source=news",
            "https://example.com/docs?id=7#install",
        ] {
            let tabs = [tab("1", 0, 1, true, candidate)];
            assert!(pick_tab(&tabs, bookmark, None).is_some(), "{candidate}");
        }
    }

    #[test]
    fn pick_tab_rejects_other_pages() {
        let bookmark = "https://example.com/docs?id=7";
        for candidate in [
            "https://example.com/docs/deeper?id=7",
            "https://example.com/docs?id=8",
            "https://example.com/Docs?id=7",
            "chrome://newtab/",
            "not a url",
        ] {
            let tabs = [tab("1", 0, 1, true, candidate)];
            assert!(pick_tab(&tabs, bookmark, None).is_none(), "{candidate}");
        }
    }

    #[test]
    fn pick_tab_prefers_front_window_then_its_active_tab() {
        let url = "https://example.com/a";
        let tabs = [
            tab("back", 1, 1, true, url),
            tab("front", 0, 2, false, url),
            tab("front", 0, 5, true, url),
            tab("front", 0, 7, false, url),
        ];
        assert_eq!(pick_tab(&tabs, url, None), Some(&tabs[2]));

        let no_active = [tab("back", 1, 1, true, url), tab("front", 0, 4, false, url)];
        assert_eq!(pick_tab(&no_active, url, None), Some(&no_active[1]));
    }

    #[test]
    fn parse_tab_listing_ranks_windows_in_listing_order() {
        let listing = "900\t2\t1\thttps://a.example/\n900\t2\t2\thttps://b.example/?x=1\tz\n17\t1\t1\thttps://c.example/\nbroken line\n";
        assert_eq!(
            parse_tab_listing(listing),
            vec![
                tab("900", 0, 1, false, "https://a.example/"),
                tab("900", 0, 2, true, "https://b.example/?x=1\tz"),
                tab("17", 1, 1, true, "https://c.example/"),
            ]
        );
        assert!(parse_tab_listing("").is_empty());
    }

    #[test]
    fn applescript_string_escapes_quotes_and_backslashes() {
        assert_eq!(applescript_string("Helium"), "\"Helium\"");
        assert_eq!(applescript_string(r#"a"b\c"#), r#""a\"b\\c""#);
    }

    fn prefix(raw: &str) -> NormalizedUrl {
        normalize_page(raw).unwrap()
    }

    fn seed_with_prefix(store: &Store, url: &str, reuse_tab_prefix: &str) {
        store.ensure_dir().unwrap();
        let content = format!(
            "---\nurl: {url}\ntitle: X\nspace: work\nreuse_tab_prefix: {reuse_tab_prefix}\n---\n\n"
        );
        std::fs::write(store.root().join("a.md"), content).unwrap();
    }

    #[test]
    fn pick_tab_reuses_any_tab_under_a_prefix_covering_the_bookmark() {
        let board = prefix("https://github.com/orgs/acme/projects/17");
        let bookmark = "https://github.com/orgs/acme/projects/17/views/2";
        let tabs = [tab(
            "1",
            0,
            1,
            true,
            "https://github.com/orgs/acme/projects/17/views/4?pane=issue&itemId=9",
        )];

        assert!(pick_tab(&tabs, bookmark, None).is_none());
        assert_eq!(pick_tab(&tabs, bookmark, Some(&board)), Some(&tabs[0]));
    }

    #[test]
    fn pick_tab_ignores_a_prefix_that_does_not_cover_the_bookmark() {
        let board = prefix("https://github.com/orgs/acme/projects/17");
        let bookmark = "https://github.com/orgs/acme/projects/18/views/1";
        let tabs = [tab(
            "1",
            0,
            1,
            true,
            "https://github.com/orgs/acme/projects/17/views/4",
        )];

        assert!(pick_tab(&tabs, bookmark, Some(&board)).is_none());
    }

    #[test]
    fn pick_tab_prefers_an_exact_page_over_a_prefix_match() {
        let board = prefix("https://github.com/orgs/acme/projects/17");
        let bookmark = "https://github.com/orgs/acme/projects/17/views/2";
        let tabs = [
            tab(
                "front",
                0,
                1,
                true,
                "https://github.com/orgs/acme/projects/17/views/4",
            ),
            tab("back", 1, 3, false, bookmark),
        ];

        assert_eq!(pick_tab(&tabs, bookmark, Some(&board)), Some(&tabs[1]));
    }

    #[test]
    fn open_reuses_a_tab_under_the_bookmark_prefix() {
        let dir = TempDir::new().unwrap();
        let store = Store::new(dir.path());
        let url = "https://example.com/board/views/2";
        seed_with_prefix(&store, url, "https://example.com/board");
        let app_support = TempDir::new().unwrap();
        write_local_state(app_support.path(), "net.imput.helium", LOCAL_STATE);
        let spaces = helium_spaces(true);
        let launcher = RecordingLauncher {
            tabs: vec![tab("1", 0, 1, true, "https://example.com/board/views/4")],
            ..Default::default()
        };

        let opened = open(
            &store,
            url,
            &resolver_with_support(&spaces, app_support.path()),
            &launcher,
        )
        .unwrap();

        assert_eq!(opened.via, OpenedVia::ExistingTab);
        assert!(launcher.argvs.borrow().is_empty());
    }

    #[test]
    fn open_rejects_a_bad_prefix_and_launches_nothing() {
        let url = "https://example.com/board/views/2";
        for (bad, problem) in [
            ("not a url", "is not a valid url"),
            (
                "https://example.com/other",
                "does not cover the bookmark url",
            ),
        ] {
            let dir = TempDir::new().unwrap();
            let store = Store::new(dir.path());
            seed_with_prefix(&store, url, bad);
            let spaces = helium_spaces(true);
            let launcher = RecordingLauncher::default();

            let err = open(
                &store,
                url,
                &resolver_with_support(&spaces, Path::new("/nonexistent")),
                &launcher,
            )
            .unwrap_err();

            assert_eq!(
                err.to_string(),
                format!("reuse_tab_prefix \"{bad}\" {problem}")
            );
            assert!(launcher.argvs.borrow().is_empty());
            assert!(launcher.listed.borrow().is_empty());
        }
    }
}
