use assert_cmd::Command;
use std::os::unix::fs::PermissionsExt;
use tempfile::TempDir;

struct Harness {
    store: TempDir,
    bin_dir: TempDir,
    home: TempDir,
    log: std::path::PathBuf,
    tabs: std::path::PathBuf,
    focus_log: std::path::PathBuf,
}

fn harness() -> Harness {
    let store = TempDir::new().unwrap();
    let bin_dir = TempDir::new().unwrap();
    let home = TempDir::new().unwrap();
    let log = bin_dir.path().join("open.log");
    let fake_open = bin_dir.path().join("open");
    std::fs::write(
        &fake_open,
        format!(
            "#!/bin/sh\n: > \"{log}\"\nfor a in \"$@\"; do printf '%s\\n' \"$a\" >> \"{log}\"; done\n",
            log = log.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&fake_open, std::fs::Permissions::from_mode(0o755)).unwrap();
    let tabs = bin_dir.path().join("tabs.txt");
    let focus_log = bin_dir.path().join("focus.log");
    let fake_osascript = bin_dir.path().join("osascript");
    std::fs::write(
        &fake_osascript,
        format!(
            "#!/bin/sh\nshift 2\nif [ $# -eq 0 ]; then\n  [ -f \"{tabs}\" ] && cat \"{tabs}\"\n  exit 0\nfi\nprintf '%s\\n' \"$@\" > \"{focus_log}\"\n",
            tabs = tabs.display(),
            focus_log = focus_log.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&fake_osascript, std::fs::Permissions::from_mode(0o755)).unwrap();
    Harness {
        store,
        bin_dir,
        home,
        log,
        tabs,
        focus_log,
    }
}

impl Harness {
    fn mdmarks(&self) -> Command {
        let mut cmd = Command::cargo_bin("mdmarks").unwrap();
        cmd.env("MDMARKS_STORE", self.store.path());
        cmd.env("HOME", self.home.path());
        let path = format!(
            "{}:{}",
            self.bin_dir.path().display(),
            std::env::var("PATH").unwrap_or_default()
        );
        cmd.env("PATH", path);
        cmd
    }

    fn add(&self, url: &str, title: &str) {
        self.mdmarks()
            .args(["add", url, "--title", title])
            .assert()
            .success();
    }

    fn seed(&self, name: &str, url: &str, title: &str, space: &str) {
        let content = format!("---\nurl: {url}\ntitle: {title}\nspace: {space}\n---\n\nnotes\n");
        std::fs::write(self.store.path().join(name), content).unwrap();
    }

    fn write_config(&self, toml: &str) {
        let dir = self.home.path().join(".config/mdmarks");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("config.toml"), toml).unwrap();
    }

    fn write_local_state(&self, support_dir: &str, contents: &str) {
        let dir = self
            .home
            .path()
            .join("Library/Application Support")
            .join(support_dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("Local State"), contents).unwrap();
    }

    fn launched(&self) -> Vec<String> {
        lines_of(&self.log)
    }

    fn browser_has_tabs(&self, tabs: &[(&str, usize, usize, &str)]) {
        let listing: String = tabs
            .iter()
            .map(|(window, active, index, url)| format!("{window}\t{active}\t{index}\t{url}\n"))
            .collect();
        std::fs::write(&self.tabs, listing).unwrap();
    }

    fn focused(&self) -> Vec<String> {
        lines_of(&self.focus_log)
    }
}

fn lines_of(path: &std::path::Path) -> Vec<String> {
    match std::fs::read_to_string(path) {
        Ok(s) => s.lines().map(str::to_string).collect(),
        Err(_) => Vec::new(),
    }
}

const HELIUM_WORK: &str =
    "[spaces.work]\nbrowser = \"Helium\"\nprofile = \"Work\"\nchromium_support_dir = \"net.imput.helium\"\n";

#[test]
fn open_launches_the_verbatim_url_via_launchservices_default() {
    let h = harness();
    let url = "https://example.com/page?utm_source=news&id=7";
    h.add(url, "Page");

    h.mdmarks()
        .args(["open", url])
        .assert()
        .success()
        .stdout(predicates::str::contains("Page"));

    assert_eq!(h.launched(), vec![url.to_string()]);
}

#[test]
fn open_launches_url_verbatim_with_fragment_and_trackers_intact() {
    let h = harness();
    let url = "https://console.example.com/logs#/stream/abc?utm_campaign=x";
    h.add(url, "Console");

    h.mdmarks().args(["open", url]).assert().success();

    assert_eq!(h.launched(), vec![url.to_string()]);
}

#[test]
fn open_with_no_match_errors_and_launches_nothing() {
    let h = harness();
    h.add("https://example.com/a", "A");

    h.mdmarks()
        .args(["open", "https://example.com/nope"])
        .assert()
        .failure()
        .stderr(predicates::str::contains("https://example.com/nope"));

    assert!(h.launched().is_empty(), "nothing should have launched");
}

#[test]
fn open_is_verbatim_not_normalized() {
    for near_duplicate in [
        "https://example.com/page/",
        "https://example.com/page?utm_source=news",
        "http://example.com/page",
    ] {
        let h = harness();
        h.add("https://example.com/page", "Page");

        h.mdmarks()
            .args(["open", near_duplicate])
            .assert()
            .failure();

        assert!(
            h.launched().is_empty(),
            "near-duplicate {near_duplicate} must not launch"
        );
    }
}

#[test]
fn open_on_empty_store_errors_and_launches_nothing() {
    let h = harness();

    h.mdmarks()
        .args(["open", "https://example.com/whatever"])
        .assert()
        .failure();

    assert!(h.launched().is_empty());
}

#[test]
fn open_space_without_profile_launches_open_a_browser() {
    let h = harness();
    let url = "https://work.example.com/x?utm_source=news";
    h.seed("work.md", url, "Work", "work");
    h.write_config("[spaces.work]\nbrowser = \"Google Chrome\"\n");

    h.mdmarks().args(["open", url]).assert().success();

    assert_eq!(
        h.launched(),
        vec![
            "-a".to_string(),
            "Google Chrome".to_string(),
            url.to_string()
        ]
    );
}

#[test]
fn open_flag_overrides_bookmark_space() {
    let h = harness();
    let url = "https://example.com/x";
    h.seed("x.md", url, "X", "work");
    h.write_config(
        "[spaces.work]\nbrowser = \"Google Chrome\"\n\n[spaces.home]\nbrowser = \"Firefox\"\n",
    );

    h.mdmarks()
        .args(["open", url, "--space", "home"])
        .assert()
        .success();

    assert_eq!(
        h.launched(),
        vec!["-a".to_string(), "Firefox".to_string(), url.to_string()]
    );
}

#[test]
fn open_uses_default_space_when_bookmark_has_none() {
    let h = harness();
    let url = "https://example.com/x";
    h.add(url, "X");
    h.write_config("default_space = \"personal\"\n\n[spaces.personal]\nbrowser = \"Safari\"\n");

    h.mdmarks().args(["open", url]).assert().success();

    assert_eq!(
        h.launched(),
        vec!["-a".to_string(), "Safari".to_string(), url.to_string()]
    );
}

#[test]
fn open_unknown_space_errors_and_launches_nothing() {
    let h = harness();
    let url = "https://example.com/x";
    h.seed("x.md", url, "X", "ghost");
    h.write_config("[spaces.work]\nbrowser = \"Google Chrome\"\n");

    h.mdmarks()
        .args(["open", url])
        .assert()
        .failure()
        .stderr(predicates::str::contains("ghost"));

    assert!(h.launched().is_empty());
}

#[test]
fn open_flag_space_absent_from_config_errors_and_launches_nothing() {
    let h = harness();
    let url = "https://example.com/x";
    h.add(url, "X");
    h.write_config("[spaces.work]\nbrowser = \"Google Chrome\"\n");

    h.mdmarks()
        .args(["open", url, "--space", "ghost"])
        .assert()
        .failure()
        .stderr(predicates::str::contains("ghost"));

    assert!(h.launched().is_empty());
}

const LOCAL_STATE: &str =
    r#"{"profile":{"info_cache":{"Default":{"name":"Personal"},"Profile 1":{"name":"Work"}}}}"#;

#[test]
fn open_chrome_profile_launches_profile_directory_argv() {
    let h = harness();
    let url = "https://work.example.com/x?utm_source=news#frag";
    h.seed("x.md", url, "X", "work");
    h.write_config("[spaces.work]\nbrowser = \"Google Chrome\"\nprofile = \"Work\"\n");
    h.write_local_state("Google/Chrome", LOCAL_STATE);

    h.mdmarks().args(["open", url]).assert().success();

    assert_eq!(
        h.launched(),
        vec![
            "-na".to_string(),
            "Google Chrome".to_string(),
            "--args".to_string(),
            "--profile-directory=Profile 1".to_string(),
            url.to_string(),
        ]
    );
}

#[test]
fn open_chromium_fork_profile_uses_configured_support_dir() {
    let h = harness();
    let url = "https://example.com/x";
    h.seed("x.md", url, "X", "work");
    h.write_config(
        "[spaces.work]\nbrowser = \"Helium\"\nprofile = \"Work\"\nchromium_support_dir = \"net.imput.helium\"\n",
    );
    h.write_local_state("net.imput.helium", LOCAL_STATE);

    h.mdmarks().args(["open", url]).assert().success();

    assert_eq!(
        h.launched(),
        vec![
            "-na".to_string(),
            "Helium".to_string(),
            "--args".to_string(),
            "--profile-directory=Profile 1".to_string(),
            url.to_string(),
        ]
    );
}

#[test]
fn open_profile_absent_from_local_state_errors_and_launches_nothing() {
    let h = harness();
    let url = "https://example.com/x";
    h.seed("x.md", url, "X", "work");
    h.write_config("[spaces.work]\nbrowser = \"Google Chrome\"\nprofile = \"Ghost\"\n");
    h.write_local_state("Google/Chrome", LOCAL_STATE);

    h.mdmarks()
        .args(["open", url])
        .assert()
        .failure()
        .stderr(predicates::str::contains("Ghost"));

    assert!(h.launched().is_empty());
}

#[test]
fn open_profile_with_absent_local_state_errors_and_launches_nothing() {
    let h = harness();
    let url = "https://example.com/x";
    h.seed("x.md", url, "X", "work");
    h.write_config("[spaces.work]\nbrowser = \"Google Chrome\"\nprofile = \"Work\"\n");

    h.mdmarks().args(["open", url]).assert().failure();

    assert!(h.launched().is_empty());
}

#[test]
fn open_profile_with_malformed_local_state_errors_and_launches_nothing() {
    let h = harness();
    let url = "https://example.com/x";
    h.seed("x.md", url, "X", "work");
    h.write_config("[spaces.work]\nbrowser = \"Google Chrome\"\nprofile = \"Work\"\n");
    h.write_local_state("Google/Chrome", "{ not valid json");

    h.mdmarks().args(["open", url]).assert().failure();

    assert!(h.launched().is_empty());
}

#[test]
fn open_switches_to_an_existing_tab_instead_of_launching() {
    let h = harness();
    let url = "https://example.com/docs?utm_source=news";
    h.seed("x.md", url, "Docs", "work");
    h.write_config(HELIUM_WORK);
    h.write_local_state("net.imput.helium", LOCAL_STATE);
    h.browser_has_tabs(&[
        ("111", 1, 1, "https://other.example.com/"),
        ("222", 1, 1, "https://news.example.com/"),
        ("222", 1, 2, "https://www.example.com/docs/#intro"),
    ]);

    h.mdmarks()
        .args(["open", url])
        .assert()
        .success()
        .stdout(predicates::str::contains("Switched to \"Docs\""));

    assert_eq!(h.focused(), vec!["222".to_string(), "2".to_string()]);
    assert!(h.launched().is_empty());
}

#[test]
fn open_launches_when_no_tab_shows_the_bookmark() {
    let h = harness();
    let url = "https://example.com/docs";
    h.seed("x.md", url, "Docs", "work");
    h.write_config(HELIUM_WORK);
    h.write_local_state("net.imput.helium", LOCAL_STATE);
    h.browser_has_tabs(&[("111", 1, 1, "https://example.com/docs/getting-started")]);

    h.mdmarks()
        .args(["open", url])
        .assert()
        .success()
        .stdout(predicates::str::contains("Opening \"Docs\""));

    assert!(h.focused().is_empty());
    assert_eq!(h.launched().last().map(String::as_str), Some(url));
}

#[test]
fn open_with_reuse_tab_off_never_looks_at_tabs() {
    let h = harness();
    let url = "https://example.com/docs";
    h.seed("x.md", url, "Docs", "work");
    h.write_config(&format!("{HELIUM_WORK}reuse_tab = false\n"));
    h.write_local_state("net.imput.helium", LOCAL_STATE);
    h.browser_has_tabs(&[("111", 1, 1, url)]);

    h.mdmarks().args(["open", url]).assert().success();

    assert!(h.focused().is_empty());
    assert_eq!(h.launched().last().map(String::as_str), Some(url));
}

#[test]
fn open_reuses_a_tab_under_the_bookmark_reuse_tab_prefix() {
    let h = harness();
    let url = "https://github.com/orgs/acme/projects/17/views/2";
    std::fs::write(
        h.store.path().join("board.md"),
        format!(
            "---\nurl: {url}\ntitle: Board\nspace: work\nreuse_tab_prefix: https://github.com/orgs/acme/projects/17\n---\n\nnotes\n"
        ),
    )
    .unwrap();
    h.write_config(HELIUM_WORK);
    h.write_local_state("net.imput.helium", LOCAL_STATE);
    h.browser_has_tabs(&[(
        "111",
        1,
        1,
        "https://github.com/orgs/acme/projects/17/views/4?pane=issue&itemId=9",
    )]);

    h.mdmarks()
        .args(["open", url])
        .assert()
        .success()
        .stdout(predicates::str::contains("Switched to \"Board\""));

    assert_eq!(h.focused(), vec!["111".to_string(), "1".to_string()]);
    assert!(h.launched().is_empty());
}

#[test]
fn open_rejects_a_reuse_tab_prefix_that_does_not_cover_the_bookmark() {
    let h = harness();
    let url = "https://example.com/a";
    std::fs::write(
        h.store.path().join("a.md"),
        format!("---\nurl: {url}\nspace: work\nreuse_tab_prefix: https://example.com/b\n---\n"),
    )
    .unwrap();
    h.write_config(HELIUM_WORK);
    h.write_local_state("net.imput.helium", LOCAL_STATE);

    h.mdmarks()
        .args(["open", url])
        .assert()
        .failure()
        .stderr(predicates::str::contains("reuse_tab_prefix"))
        .stderr(predicates::str::contains("does not cover the bookmark url"));

    assert!(h.launched().is_empty());
}
