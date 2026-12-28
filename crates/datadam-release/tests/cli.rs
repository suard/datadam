//! Runs the release tool as CI does. No test here uses a real key.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU32, Ordering};

const TOOL: &str = env!("CARGO_BIN_EXE_datadam-release");

/// A folder that is removed after the test.
struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Self {
        // A clock is not enough: tests that run at the same time can read the
        // same time.
        static COUNT: AtomicU32 = AtomicU32::new(0);
        let count = COUNT.fetch_add(1, Ordering::Relaxed);
        let name = format!("datadam-release-cli-{}-{count}", std::process::id());
        let dir = std::env::temp_dir().join(name);
        std::fs::create_dir(&dir).unwrap();
        Self(dir)
    }

    fn join(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn tool(args: &[&str]) -> Command {
    let mut command = Command::new(TOOL);
    command
        .args(args)
        .env_remove("DATADAM_UPDATE_KEY")
        .env_remove("DATADAM_UPDATE_URL");
    command
}

fn text(path: &Path) -> &str {
    path.to_str().unwrap()
}

/// The error message of a command that must fail.
fn failure(output: Output) -> String {
    assert!(!output.status.success());
    let message = String::from_utf8(output.stderr).unwrap();
    assert!(!message.contains("panicked"), "{message}");
    message
}

#[test]
fn wrong_input_fails_with_a_message() {
    let fails = |args: &[&str]| failure(tool(args).output().unwrap());
    for args in [
        &[][..],
        &["publish"],
        &["keygen"],
        &["check", "v1"],
        &["sign", "--dist", "a", "b"],
    ] {
        assert!(fails(args).contains("Usage: datadam-release"), "{args:?}");
    }
    assert!(fails(&["check", "--tag", "v99.0.0"]).contains("needs the tag"));
    assert!(fails(&["sign", "--dist", "."]).contains("DATADAM_UPDATE_KEY is not set"));
}

#[test]
fn a_private_key_is_never_printed() {
    let dir = TempDir::new();
    let made = tool(&["keygen", "--out", text(&dir.0)]).output().unwrap();
    assert!(made.status.success());
    let key = std::fs::read_to_string(dir.join("datadam-update.key")).unwrap();
    let key = key.trim();
    assert!(!String::from_utf8(made.stdout).unwrap().contains(key));

    // A throwaway key is not in the committed file, so signing refuses it.
    let signed = tool(&["sign", "--dist", text(&dir.0)])
        .env("DATADAM_UPDATE_KEY", key)
        .output()
        .unwrap();
    assert!(!String::from_utf8_lossy(&signed.stdout).contains(key));
    let message = failure(signed);
    assert!(message.contains("update-key.pub"), "{message}");
    assert!(!message.contains(key));
}

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
mod bundle {
    use super::*;

    const VERSION: &str = env!("CARGO_PKG_VERSION");

    /// Runs a system tool that must succeed, and gives its output.
    fn system(program: &str, args: &[&str]) -> String {
        let output = Command::new(program).args(args).output().unwrap();
        assert!(output.status.success(), "{program} {args:?}: {output:?}");
        String::from_utf8(output.stdout).unwrap()
    }

    fn bundle(binary: &Path, out: &Path) -> Command {
        tool(&["bundle", "--binary", text(binary), "--out", text(out)])
    }

    fn verify(app: &Path) {
        system("/usr/bin/codesign", &["--verify", "--strict", text(app)]);
    }

    #[test]
    fn the_app_is_signed_before_and_after_the_zip() {
        let dir = TempDir::new();
        let binary = dir.join("built");
        std::fs::copy(TOOL, &binary).unwrap();
        // What a browser adds, and what would end up in `._` files.
        system(
            "/usr/bin/xattr",
            &["-w", "com.apple.quarantine", "0081;0;x;", text(&binary)],
        );
        let out = dir.join("dist");
        let made = bundle(&binary, &out).output().unwrap();
        assert!(made.status.success(), "{made:?}");

        let app = out.join("Datadam.app");
        verify(&app);
        let info = |key: &str| {
            let plist = app.join("Contents/Info.plist");
            let args = ["-extract", key, "raw", "-o", "-", text(&plist)];
            system("/usr/bin/plutil", &args).trim().to_string()
        };
        for (key, value) in [
            ("CFBundleIdentifier", "dev.datadam.datadam"),
            ("CFBundleName", "Datadam"),
            ("CFBundleDisplayName", "Datadam"),
            ("CFBundleExecutable", "datadam"),
            ("CFBundleIconFile", "datadam"),
            ("CFBundlePackageType", "APPL"),
            ("CFBundleShortVersionString", VERSION),
            ("CFBundleVersion", VERSION),
            ("LSMinimumSystemVersion", "13.0"),
            ("NSHighResolutionCapable", "true"),
            (
                "NSLocalNetworkUsageDescription",
                "Datadam connects to database servers on your network.",
            ),
        ] {
            assert_eq!(info(key), value, "{key}");
        }

        let zip = out.join(format!("Datadam-{VERSION}-macos-arm64.zip"));
        let names = system("/usr/bin/zipinfo", &["-1", text(&zip)]);
        assert!(!names.contains("._"), "{names}");
        let mut files: Vec<_> = names.lines().filter(|n| !n.ends_with('/')).collect();
        files.sort();
        assert_eq!(
            files,
            [
                "Datadam.app/Contents/Info.plist",
                "Datadam.app/Contents/MacOS/datadam",
                "Datadam.app/Contents/Resources/datadam.icns",
                "Datadam.app/Contents/_CodeSignature/CodeResources",
            ]
        );
        let unpacked = dir.join("unpacked");
        system("/usr/bin/ditto", &["-x", "-k", text(&zip), text(&unpacked)]);
        verify(&unpacked.join("Datadam.app"));
        let program = unpacked.join("Datadam.app/Contents/MacOS/datadam");
        let message = failure(Command::new(program).output().unwrap());
        assert!(message.contains("Usage"), "the packed program runs");
        let left: Vec<_> = std::fs::read_dir(&out).unwrap().collect();
        assert_eq!(left.len(), 2, "only the app and the zip: {left:?}");
    }

    #[test]
    fn what_is_already_there_is_never_replaced() {
        let dir = TempDir::new();
        let kept = dir.join("Datadam.app/kept");
        std::fs::create_dir(dir.join("Datadam.app")).unwrap();
        std::fs::write(&kept, "x").unwrap();
        let message = failure(bundle(Path::new(TOOL), &dir.0).output().unwrap());
        assert!(message.contains("already exists"), "{message}");
        assert!(kept.exists());
    }

    #[test]
    fn only_a_program_for_apple_silicon_is_accepted() {
        let dir = TempDir::new();
        let out = dir.join("dist");
        let missing = failure(bundle(&dir.join("none"), &out).output().unwrap());
        assert!(missing.contains("none"), "{missing}");
        let script = dir.join("script");
        std::fs::write(&script, "#!/bin/sh\n").unwrap();
        let message = failure(bundle(&script, &out).output().unwrap());
        assert!(message.contains("Apple Silicon"), "{message}");
        assert!(!out.exists());
    }

    #[test]
    fn a_build_with_another_update_address_needs_test() {
        let dir = TempDir::new();
        let binary = dir.join("built");
        let mut bytes = std::fs::read(TOOL).unwrap();
        bytes.extend(datadam_infra::envelope::TEST_BUILD_MARK.as_bytes());
        std::fs::write(&binary, bytes).unwrap();
        let refused = failure(bundle(&binary, &dir.join("a")).output().unwrap());
        assert!(refused.contains("--test"), "{refused}");
        assert!(!dir.join("a").exists());

        // The variable is refused too: the binary was likely built with it.
        let refused = failure(
            bundle(Path::new(TOOL), &dir.join("b"))
                .env("DATADAM_UPDATE_URL", "http://127.0.0.1:1")
                .output()
                .unwrap(),
        );
        assert!(refused.contains("--test"), "{refused}");
        let allowed = bundle(Path::new(TOOL), &dir.join("b"))
            .arg("--test")
            .env("DATADAM_UPDATE_URL", "http://127.0.0.1:1")
            .output()
            .unwrap();
        assert!(allowed.status.success(), "{allowed:?}");
    }
}
