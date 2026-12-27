//! Build, stage and supervise the test-only Godot extension.

mod process;
mod report;
mod server;

use crate::support::{copy_directory, workspace_root};
use clap::Args;
use report::{Case, CaseResult};
use serde::Serialize;
use server::FixtureServer;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

#[derive(Args)]
pub struct Options {
    /// Godot 4.6+ executable (use the console executable on Windows)
    #[arg(long)]
    godot: PathBuf,
    /// Complete production addon, including the helper and matching CEF runtime
    #[arg(long)]
    addon: Option<PathBuf>,
    /// Use a prebuilt native test addon instead of building gdcef_itest
    #[arg(long)]
    test_addon: Option<PathBuf>,
    /// Run one Class:case instead of the complete suite
    #[arg(long)]
    case: Option<String>,
    /// Include clipboard-writing tests; use only with an isolated/disposable clipboard
    #[arg(long)]
    allow_clipboard_writes: bool,
    /// Parent directory for retained reports, logs, projects and CEF profiles
    #[arg(long)]
    output: Option<PathBuf>,
    /// Build the test driver in release mode
    #[arg(long)]
    release: bool,
    /// Explicit native Rust target; cross-compiled tests cannot run on this host
    #[arg(long)]
    target: Option<String>,
}

pub fn run(options: Options) -> Result<()> {
    let cases = select_cases(options.case.as_deref(), options.allow_clipboard_writes)?;
    let native_target = match (std::env::consts::OS, std::env::consts::ARCH) {
        ("windows", "x86_64") => "x86_64-pc-windows-msvc",
        ("windows", "aarch64") => "aarch64-pc-windows-msvc",
        ("linux", "x86_64") => "x86_64-unknown-linux-gnu",
        ("linux", "aarch64") => "aarch64-unknown-linux-gnu",
        _ => return Err("headless integration tests currently support Linux and Windows".into()),
    };
    if let Some(target) = &options.target
        && target != native_target
    {
        return Err(format!("cannot run {target} integration tests on {native_target}").into());
    }
    let root = workspace_root();
    // Resolve caller-relative paths before spawning Cargo or Godot from the repo.
    let godot = std::path::absolute(options.godot)?;
    let addon = std::path::absolute(
        options
            .addon
            .unwrap_or_else(|| root.join("addons/godot_cef")),
    )?;
    let output = std::path::absolute(
        options
            .output
            .unwrap_or_else(|| root.join("target/integration")),
    )?;
    let test_addon = match options.test_addon {
        Some(path) => std::path::absolute(path)?,
        None => build_test_addon(&root, native_target, options.release)?,
    };
    let run_root = output.join(format!(
        "{}-{}",
        SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis(),
        random_id()?
    ));
    fs::create_dir_all(&run_root)?;
    let mut suite = Suite {
        project: run_root.join("project"),
        run_root,
        godot,
        addon,
        test_addon,
        origin: None,
        godot_headless: true,
        cef_software_rendering: true,
        fake_media_devices: true,
        fake_ui: false,
        allow_clipboard_writes: options.allow_clipboard_writes,
        requested_cases: cases.len(),
        completed_cases: 0,
        fatal_error: None,
        results: Vec::new(),
        passed: false,
    };
    if let Err(error) = suite.execute(&cases) {
        let error = error.to_string();
        eprintln!("{error}");
        suite.results.push(CaseResult::setup_failure(error.clone()));
        suite.fatal_error = Some(error);
    }
    suite.completed_cases = suite
        .results
        .iter()
        .filter(|item| item.case.class != "harness")
        .count();
    suite.passed = suite.fatal_error.is_none()
        && suite.completed_cases == suite.requested_cases
        && suite.results.iter().all(|item| item.assessment.passed);
    let summary_path = suite.run_root.join("summary.json");
    fs::write(&summary_path, serde_json::to_vec_pretty(&suite)?)?;
    fs::write(
        suite.run_root.join("junit.xml"),
        report::junit(&suite.results)?,
    )?;
    println!("Results: {}", summary_path.display());
    if !suite.passed {
        return Err("headless integration tests failed; see retained reports and logs".into());
    }
    Ok(())
}

fn build_test_addon(root: &Path, native_target: &str, release: bool) -> Result<PathBuf> {
    // Cargo metadata honors CARGO_TARGET_DIR and .cargo/config.toml. Select the
    // native target explicitly to avoid using a stale implicit cross-build.
    #[derive(serde::Deserialize)]
    struct Metadata {
        target_directory: PathBuf,
    }
    let metadata = Command::new("cargo")
        .args(["metadata", "--locked", "--no-deps", "--format-version", "1"])
        .current_dir(root)
        .output()?;
    if !metadata.status.success() {
        return Err(format!(
            "cargo metadata failed: {}",
            String::from_utf8_lossy(&metadata.stderr)
        )
        .into());
    }
    let metadata: Metadata = serde_json::from_slice(&metadata.stdout)?;
    let mut args = vec![
        "build",
        "--locked",
        "--package",
        "gdcef_itest",
        "--target",
        native_target,
    ];
    if release {
        args.push("--release");
    }
    println!("Running: cargo {}", args.join(" "));
    let status = Command::new("cargo")
        .args(args)
        .current_dir(root)
        .status()?;
    if !status.success() {
        return Err(format!("test addon build failed: {status}").into());
    }
    Ok(metadata
        .target_directory
        .join(native_target)
        .join(if release { "release" } else { "debug" })
        .join(library_name())
        .canonicalize()?)
}

const SCENARIOS: &[&str] = &[
    "permission_grant_all",
    "permission_deny_one",
    "permission_timeout",
    "permission_navigation",
    "permission_unhandled_then_listen",
    "js_ipc",
    "lifecycle",
    "dialog_js",
    "dialog_file",
    "dialog_timeout",
    "dialog_unhandled",
    "dialog_navigation",
    "dialog_policy",
    "dialog_lifecycle",
    "dialog_before_unload",
    "dialog_reentrant",
    "display_events",
    "browser_hidden",
    "keyboard_release",
    "keyboard_editing",
    "keyboard_clipboard",
    "iframe_scroll",
];

// These exercise CefTexture's embedded Window and hidden native LineEdit.
const NODE_SCENARIOS: &[&str] = &[
    "inactive_pointer",
    "iframe_ime",
    "drag_selection",
    "drag_session",
];

fn select_cases(filter: Option<&str>, allow_clipboard_writes: bool) -> Result<Vec<Case>> {
    let cases: Vec<_> = ["CefTexture", "CefTexture2D"]
        .into_iter()
        .flat_map(|class| SCENARIOS.iter().map(move |&case| Case { class, case }))
        .chain(NODE_SCENARIOS.iter().map(|&case| Case {
            class: "CefTexture",
            case,
        }))
        .collect();
    match filter {
        None => Ok(cases
            .into_iter()
            .filter(|case| allow_clipboard_writes || case.case != "keyboard_clipboard")
            .collect()),
        Some(filter) => {
            let selected: Vec<_> = cases
                .iter()
                .copied()
                .filter(|item| format!("{}:{}", item.class, item.case) == filter)
                .collect();
            if selected.is_empty() {
                return Err(format!(
                    "Unknown --case {filter}. Cases: {}",
                    cases
                        .iter()
                        .map(|item| format!("{}:{}", item.class, item.case))
                        .collect::<Vec<_>>()
                        .join(", ")
                )
                .into());
            }
            if !allow_clipboard_writes
                && selected
                    .iter()
                    .any(|case| case.case == "keyboard_clipboard")
            {
                return Err("keyboard_clipboard overwrites the clipboard and requires --allow-clipboard-writes; use an isolated/disposable clipboard".into());
            }
            Ok(selected)
        }
    }
}

fn library_name() -> &'static str {
    if cfg!(windows) {
        "gdcef_itest.dll"
    } else {
        "libgdcef_itest.so"
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Suite {
    #[serde(skip)]
    run_root: PathBuf,
    godot: PathBuf,
    addon: PathBuf,
    test_addon: PathBuf,
    origin: Option<String>,
    project: PathBuf,
    godot_headless: bool,
    cef_software_rendering: bool,
    fake_media_devices: bool,
    fake_ui: bool,
    allow_clipboard_writes: bool,
    requested_cases: usize,
    completed_cases: usize,
    fatal_error: Option<String>,
    results: Vec<CaseResult>,
    passed: bool,
}

impl Suite {
    fn stage_project(&self) -> Result<()> {
        if !self.godot.is_file() || !self.test_addon.is_file() {
            return Err("Godot executable and test addon must be existing files".into());
        }
        if !self.addon.join("godot_cef.gdextension").is_file() || !self.addon.join("bin").is_dir() {
            return Err(
                "--addon must contain godot_cef.gdextension and the complete bin bundle".into(),
            );
        }
        fs::create_dir(&self.project)?;
        fs::write(
            self.project.join("project.godot"),
            include_str!("../../tests/integration/project.godot"),
        )?;
        fs::write(
            self.project.join("main.tscn"),
            include_str!("../../tests/integration/main.tscn"),
        )?;
        copy_directory(&self.addon, &self.project.join("addons/godot_cef"))?;
        let test_dir = self.project.join("addons/gdcef_itest");
        fs::create_dir_all(test_dir.join("bin"))?;
        fs::copy(&self.test_addon, test_dir.join("bin").join(library_name()))?;
        let arch = if cfg!(target_arch = "aarch64") {
            "arm64"
        } else {
            "x86_64"
        };
        let feature = format!("{}.{arch}", std::env::consts::OS);
        let descriptor = include_str!("../../tests/integration/gdcef_itest.gdextension.in")
            .replace("@FEATURE@", &feature)
            .replace("@LIBRARY@", library_name());
        fs::write(test_dir.join("gdcef_itest.gdextension"), descriptor)?;
        // This suite starts with an installed runtime. Load its extensions before
        // renderer initialization instead of discovering them in the editor's
        // first filesystem scan (which races Godot 4.6 shutdown/documentation).
        // The separate bootstrap suite exercises a genuinely cold Store import.
        let mut extensions = Vec::new();
        for relative in [
            "addons/godot_cef/godot_cef_bootstrap.gdextension",
            "addons/godot_cef/godot_cef.gdextension",
            "addons/gdcef_itest/gdcef_itest.gdextension",
        ] {
            if self.project.join(relative).is_file() {
                extensions.push(format!("res://{relative}\n"));
            }
        }
        fs::create_dir_all(self.project.join(".godot"))?;
        fs::write(
            self.project.join(".godot/extension_list.cfg"),
            extensions.concat(),
        )?;
        Ok(())
    }

    fn execute(&mut self, cases: &[Case]) -> Result<()> {
        self.stage_project()?;
        for (name, arguments) in [
            (
                "import",
                vec!["--headless", "--editor", "--import", "--quit"],
            ),
            ("startup", vec!["--headless", "--quit-after", "3"]),
        ] {
            let mut command = self.command();
            command.args(arguments).env("GDCEF_ITEST", "0");
            let result = self.invoke(&mut command, name, None)?;
            if !self.record(name, result)? {
                return Err(format!("Godot {name} smoke failed").into());
            }
        }
        let server =
            FixtureServer::start(include_bytes!("../../tests/integration/page.html").to_vec())?;
        self.origin = Some(server.origin().to_owned());
        for &case in cases {
            let name = format!("{}-{}", case.class, case.case);
            let id = format!("{name}-{}", random_id()?);
            server.register(&id);
            server.check_health()?;
            // Files selected by CEF must be real, retained files, not mocked paths.
            // Keep them outside the profile so browser cleanup cannot remove them.
            let fixture_dir = self.run_root.join("dialog-files").join(&name);
            fs::create_dir_all(&fixture_dir)?;
            let selected_file = fixture_dir.join("selected-unicode-雪.txt");
            let second_file = fixture_dir.join("selected-second.txt");
            fs::write(&selected_file, "gdcef dialog fixture: 雪 ✓\n")?;
            fs::write(&second_file, "gdcef second file: λ\n")?;
            let mut command = self.command();
            command
                .arg("--headless")
                .env("GDCEF_ITEST", "1")
                .env("GDCEF_ITEST_CLASS", case.class)
                .env("GDCEF_ITEST_CASE", case.case)
                .env("GDCEF_ITEST_ORIGIN", server.origin())
                .env("GDCEF_ITEST_RUN", &id)
                .env("GDCEF_ITEST_DIALOG_FILE", &selected_file)
                .env("GDCEF_ITEST_DIALOG_FILE_SECOND", &second_file)
                .env(
                    "GDCEF_ITEST_PROFILE",
                    self.run_root.join(&name).join("cef-profile"),
                );
            let mut result = self.invoke(&mut command, &name, Some(case))?;
            result.browser_events = server.events(&id);
            self.record(&name, result)?;
        }
        Ok(())
    }

    fn command(&self) -> Command {
        let mut command = Command::new(&self.godot);
        command
            .current_dir(&self.project)
            .arg("--path")
            .arg(&self.project)
            // Override ambient values: only the explicit CLI flag grants access.
            .env(
                "GDCEF_ITEST_ALLOW_CLIPBOARD_WRITES",
                if self.allow_clipboard_writes {
                    "1"
                } else {
                    "0"
                },
            );
        command
    }

    fn invoke(
        &self,
        command: &mut Command,
        name: &str,
        expected: Option<Case>,
    ) -> Result<CaseResult> {
        let case_dir = self.run_root.join(name);
        fs::create_dir(&case_dir)?;
        let log = case_dir.join("godot.log");
        let outcome = process::run(command, &log, Duration::from_secs(60))?;
        let assessment = report::assess(&outcome, expected);
        // Smoke names come from the fixed list above; normal cases retain their name.
        let case = expected.unwrap_or(Case {
            class: "harness",
            case: if name == "import" {
                "import"
            } else {
                "startup"
            },
        });
        Ok(CaseResult {
            case,
            process: Some(outcome),
            assessment,
            browser_events: Vec::new(),
            log: Some(log),
        })
    }

    fn record(&mut self, name: &str, result: CaseResult) -> Result<bool> {
        fs::write(
            self.run_root.join(name).join("result.json"),
            serde_json::to_vec_pretty(&result)?,
        )?;
        let passed = result.assessment.passed;
        let checks = result
            .assessment
            .report
            .as_ref()
            .and_then(|item| item.get("checks"))
            .map(|checks| format!(" ({checks} checks)"))
            .unwrap_or_default();
        println!(
            "{} {}:{}{checks}",
            if passed { "PASS" } else { "FAIL" },
            result.case.class,
            result.case.case
        );
        for failure in &result.assessment.failures {
            eprintln!("{failure}");
        }
        self.results.push(result);
        Ok(passed)
    }
}

fn random_id() -> Result<String> {
    let mut bytes = [0_u8; 16];
    getrandom::fill(&mut bytes).map_err(|error| format!("Cannot generate run ID: {error}"))?;
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

#[cfg(test)]
// Assertions intentionally panic; Result propagates fixture setup errors.
#[allow(clippy::panic_in_result_fn)]
mod tests {
    use super::*;

    #[test]
    fn selection_preserves_full_matrix_and_rejects_unknown_cases() -> Result<()> {
        assert_eq!(
            select_cases(None, true)?.len(),
            SCENARIOS.len() * 2 + NODE_SCENARIOS.len()
        );
        let selected = select_cases(Some("CefTexture2D:permission_navigation"), false)?;
        assert_eq!(selected.len(), 1);
        assert_eq!(selected[0].class, "CefTexture2D");
        assert!(select_cases(Some("CefTexture2D:typo"), false).is_err());
        assert!(select_cases(Some("CefTexture2D:typo"), true).is_err());
        assert!(select_cases(Some("CefTexture2D:iframe_ime"), false).is_err());
        assert_eq!(
            select_cases(Some("CefTexture:inactive_pointer"), false)?.len(),
            1
        );
        assert!(select_cases(Some("CefTexture2D:drag_selection"), false).is_err());
        assert!(select_cases(Some("CefTexture2D:drag_session"), false).is_err());
        let defaults = select_cases(None, false)?;
        for class in ["CefTexture", "CefTexture2D"] {
            assert!(
                defaults
                    .iter()
                    .any(|case| case.class == class && case.case == "iframe_scroll")
            );
            assert_eq!(
                select_cases(Some(&format!("{class}:iframe_scroll")), false)?.len(),
                1
            );
        }
        Ok(())
    }

    #[test]
    fn clipboard_cases_require_explicit_opt_in_even_with_a_case_filter() -> Result<()> {
        let defaults = select_cases(None, false)?;
        assert_eq!(
            defaults.len(),
            (SCENARIOS.len() - 1) * 2 + NODE_SCENARIOS.len()
        );
        assert!(
            defaults
                .iter()
                .all(|case| case.case != "keyboard_clipboard")
        );
        assert_eq!(
            defaults
                .iter()
                .filter(|case| case.case == "keyboard_editing")
                .count(),
            2
        );
        let opted_in = select_cases(None, true)?;
        assert_eq!(
            opted_in
                .iter()
                .filter(|case| case.case == "keyboard_clipboard")
                .count(),
            2
        );
        for class in ["CefTexture", "CefTexture2D"] {
            let filter = format!("{class}:keyboard_clipboard");
            let error = select_cases(Some(&filter), false)
                .err()
                .ok_or("clipboard case ran without opt-in")?;
            assert!(error.to_string().contains("--allow-clipboard-writes"));
            let selected = select_cases(Some(&filter), true)?;
            assert_eq!(selected.len(), 1);
            assert_eq!(selected[0].class, class);
            assert_eq!(selected[0].case, "keyboard_clipboard");
        }
        Ok(())
    }
}
