//! Runs the release tool as CI does. No test here uses a real key.

use std::path::Path;
use std::process::{Command, Output};

#[path = "../src/testing.rs"]
mod testing;

use testing::TempDir;

const TOOL: &str = env!("CARGO_BIN_EXE_datadam-release");

fn tool(args: &[&str]) -> Command {
    let mut command = Command::new(TOOL);
    command
        .args(args)
        .env("CARGO_NET_OFFLINE", "true")
        .env_remove("DATADAM_UPDATE_KEY")
        .env_remove("DATADAM_UPDATE_URL")
        .env_remove("DATADAM_UPDATE_PUBLIC_KEY");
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
        &["prepare"],
        &["sign", "--dist", "a", "b"],
    ] {
        assert!(fails(args).contains("Usage: datadam-release"), "{args:?}");
    }
    assert!(fails(&["check", "--tag", "v99.0.0"]).contains("needs the tag"));
    assert!(fails(&["prepare", "--version", "v1"]).contains("not a version"));
    assert!(fails(&["sign", "--dist", "."]).contains("DATADAM_UPDATE_KEY is not set"));
}

#[test]
fn a_private_key_is_never_printed() {
    let dir = TempDir::new();
    let made = tool(&["keygen", "--out", text(dir.path())])
        .output()
        .unwrap();
    assert!(made.status.success());
    let key = std::fs::read_to_string(dir.path().join("datadam-update.key")).unwrap();
    let key = key.trim();
    assert!(!String::from_utf8(made.stdout).unwrap().contains(key));

    // A throwaway key is not in the committed file, so signing refuses it.
    let signed = tool(&["sign", "--dist", text(dir.path())])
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
    use std::os::unix::fs::PermissionsExt as _;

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
        let binary = dir.path().join("built");
        std::fs::copy(TOOL, &binary).unwrap();
        // What a browser adds, and what would end up in `._` files.
        system(
            "/usr/bin/xattr",
            &["-w", "com.apple.quarantine", "0081;0;x;", text(&binary)],
        );
        let out = dir.path().join("dist");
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
                "Datadam.app/Contents/Resources/Licenses.txt",
                "Datadam.app/Contents/Resources/datadam.icns",
                "Datadam.app/Contents/_CodeSignature/CodeResources",
            ]
        );
        let unpacked = dir.path().join("unpacked");
        system("/usr/bin/ditto", &["-x", "-k", text(&zip), text(&unpacked)]);
        verify(&unpacked.join("Datadam.app"));
        // Nobody can change it by accident, which would break the signature.
        for app in [&app, &unpacked.join("Datadam.app")] {
            let file = app.join("Contents/Resources/Licenses.txt");
            let mode = file.metadata().unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o444, "{}", file.display());
        }
        let program = unpacked.join("Datadam.app/Contents/MacOS/datadam");
        let message = failure(Command::new(program).output().unwrap());
        assert!(message.contains("Usage"), "the packed program runs");
        let left: Vec<_> = std::fs::read_dir(&out).unwrap().collect();
        assert_eq!(left.len(), 2, "only the app and the zip: {left:?}");
    }

    #[test]
    fn the_licenses_are_in_the_app_and_under_its_signature() {
        let dir = TempDir::new();
        let made = ["a", "b"].map(|out| {
            let out = dir.path().join(out);
            let made = bundle(Path::new(TOOL), &out).output().unwrap();
            assert!(made.status.success(), "{made:?}");
            out.join("Datadam.app/Contents/Resources/Licenses.txt")
        });
        let licenses = std::fs::read_to_string(&made[0]).unwrap();
        for part in [
            "\nInter (font)\n",
            "\nJetBrainsMono (font)\n",
            "\nRust standard library 1.",
            "(in Rust's standard library)\n",
            "\ncosmic-text 0.",
            "\noption-ext 0.",
            "\nwebpki-roots ",
            "\nblock 0.",
        ] {
            assert!(licenses.contains(part), "{part:?}");
        }
        let again = std::fs::read_to_string(&made[1]).unwrap();
        assert!(licenses == again, "two runs give the same file");

        // A library that Rust links, and leaves out on its first page.
        assert!(licenses.contains("\naddr2line 0."));
        assert!(licenses.contains("Copyright (c) 2016-2018 The gimli Developers"));

        std::fs::remove_file(&made[0]).unwrap();
        std::fs::write(&made[0], licenses + "x").unwrap();
        let app = dir.path().join("a/Datadam.app");
        let args = ["--verify", "--strict", text(&app)];
        let changed = Command::new("/usr/bin/codesign").args(args).output();
        assert!(failure(changed.unwrap()).contains("sealed resource"));
    }

    #[test]
    fn what_is_already_there_is_never_replaced() {
        let dir = TempDir::new();
        let kept = dir.path().join("Datadam.app/kept");
        std::fs::create_dir(dir.path().join("Datadam.app")).unwrap();
        std::fs::write(&kept, "x").unwrap();
        let message = failure(bundle(Path::new(TOOL), dir.path()).output().unwrap());
        assert!(message.contains("already exists"), "{message}");
        assert!(kept.exists());
    }

    #[test]
    fn only_a_program_for_apple_silicon_is_accepted() {
        let dir = TempDir::new();
        let out = dir.path().join("dist");
        let missing = failure(bundle(&dir.path().join("none"), &out).output().unwrap());
        assert!(missing.contains("none"), "{missing}");
        let script = dir.path().join("script");
        std::fs::write(&script, "#!/bin/sh\n").unwrap();
        let message = failure(bundle(&script, &out).output().unwrap());
        assert!(message.contains("Apple Silicon"), "{message}");

        // A library for Apple Silicon: only the file type differs.
        let library = dir.path().join("library");
        let mut bytes = std::fs::read(TOOL).unwrap();
        bytes[12] = 6;
        std::fs::write(&library, bytes).unwrap();
        let message = failure(bundle(&library, &out).output().unwrap());
        assert!(message.contains("not a program"), "{message}");
        assert!(!out.exists());
    }

    #[test]
    fn a_failure_leaves_nothing_in_the_way_of_the_next_try() {
        let dir = TempDir::new();
        let out = dir.path().join("dist");
        std::fs::create_dir(&out).unwrap();
        std::fs::write(out.join("kept"), "x").unwrap();
        let half = dir.path().join("half");
        let bytes = std::fs::read(TOOL).unwrap();
        std::fs::write(&half, &bytes[..bytes.len() / 2]).unwrap();
        let message = failure(bundle(&half, &out).output().unwrap());
        assert!(message.contains("codesign"), "{message}");
        let left: Vec<_> = std::fs::read_dir(&out).unwrap().flatten().collect();
        assert_eq!(left.len(), 1, "only what was there: {left:?}");
        let again = bundle(Path::new(TOOL), &out).output().unwrap();
        assert!(again.status.success(), "{again:?}");
    }

    #[test]
    fn a_build_with_another_address_or_key_needs_test() {
        let dir = TempDir::new();
        let binary = dir.path().join("built");
        let mut bytes = std::fs::read(TOOL).unwrap();
        bytes.extend(datadam_infra::envelope::TEST_BUILD_MARK.as_bytes());
        std::fs::write(&binary, bytes).unwrap();
        let refused = failure(bundle(&binary, &dir.path().join("a")).output().unwrap());
        assert!(refused.contains("--test"), "{refused}");
        assert!(!dir.path().join("a").exists());

        // The variables are refused too: the binary was likely built with them.
        for (name, value) in [
            ("DATADAM_UPDATE_URL", "http://127.0.0.1:1"),
            ("DATADAM_UPDATE_PUBLIC_KEY", "AAAA"),
        ] {
            let out = dir.path().join(name);
            let mut command = bundle(Path::new(TOOL), &out);
            let refused = failure(command.env(name, value).output().unwrap());
            assert!(refused.contains("--test"), "{refused}");
            assert!(!out.exists());
            let allowed = command.arg("--test").output().unwrap();
            assert!(allowed.status.success(), "{allowed:?}");
        }
    }
}
