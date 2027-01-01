//! Makes `Datadam.app` and the zip that people and the updater download.

use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context as _, Result, bail, ensure};
use datadam_core::domain::update::Version;
use datadam_infra::{envelope, license_file};

use crate::zip_name;

const APP: &str = "Datadam.app";

/// How a 64-bit Mach-O program for Apple Silicon starts: the magic number and
/// the processor type.
const ARM64: [u8; 8] = [0xcf, 0xfa, 0xed, 0xfe, 0x0c, 0x00, 0x00, 0x01];

/// The file type of a program, at byte 12. A library has another one.
const PROGRAM: [u8; 4] = [2, 0, 0, 0];

/// Puts `binary` and the text `licenses` in a signed `Datadam.app` in `out`,
/// zips it, and gives the path of the zip. `test` allows a build with another
/// update address or key.
pub fn bundle(
    binary: &Path,
    icon: &Path,
    licenses: &str,
    out: &Path,
    version: Version,
    test: bool,
) -> Result<PathBuf> {
    let program = read(binary)?;
    ensure!(
        program.starts_with(&ARM64) && program.get(12..16) == Some(&PROGRAM[..]),
        "{} is not a program for Apple Silicon",
        binary.display()
    );
    let test_build = envelope::is_test_build(&program)
        || envelope::is_test_tool()
        || ["DATADAM_UPDATE_URL", "DATADAM_UPDATE_PUBLIC_KEY"]
            .iter()
            .any(|name| std::env::var_os(name).is_some());
    ensure!(
        test || !test_build,
        "This is a build with DATADAM_UPDATE_URL or DATADAM_UPDATE_PUBLIC_KEY set, which could \
         never install a real update. Build again without them, or give --test"
    );

    let app = out.join(APP);
    let zip = out.join(zip_name(version));
    // Never replaced: `out` may be a folder where someone keeps their Datadam.
    for path in [&app, &zip] {
        if path.symlink_metadata().is_ok() {
            bail!("{} already exists; remove it first", path.display());
        }
    }

    let icon = read(icon)?;
    std::fs::create_dir_all(out).with_context(|| format!("Creating {} failed", out.display()))?;
    // Fails when someone else just made it, so what is removed below is ours.
    std::fs::create_dir(&app).with_context(|| format!("Creating {} failed", app.display()))?;
    if let Err(error) = fill(&app, &zip, &program, &icon, licenses, version) {
        let _ = std::fs::remove_dir_all(&app);
        let _ = std::fs::remove_file(&zip);
        return Err(error);
    }
    Ok(zip)
}

/// Fills the empty `app`, signs it, and zips it.
fn fill(
    app: &Path,
    zip: &Path,
    program: &[u8],
    icon: &[u8],
    licenses: &str,
    version: Version,
) -> Result<()> {
    // Written, not copied: a copy takes extended attributes along, which end
    // up in the zip and which `codesign` refuses.
    let contents = app.join("Contents");
    let packed = contents.join("MacOS/datadam");
    write(&contents.join("Info.plist"), info_plist(version).as_bytes())?;
    write(&contents.join("Resources/datadam.icns"), icon)?;
    let file = contents.join(license_file::PLACE);
    write(&file, licenses.as_bytes())?;
    // A program for text saves by itself. One typed letter would break the
    // signature of the app.
    set_mode(&file, 0o444)?;
    write(&packed, program)?;
    set_mode(&packed, 0o755)?;

    // The linker's own signature covers only the program, not the bundle.
    run(Command::new("/usr/bin/codesign")
        .args(["--force", "--sign", "-"])
        .arg(app))?;
    run(Command::new("/usr/bin/codesign")
        .args(["--verify", "--strict"])
        .arg(app))?;
    // Without the first two flags the zip fills with `._` files.
    run(Command::new("/usr/bin/ditto")
        .args(["-c", "-k", "--norsrc", "--noextattr", "--keepParent"])
        .args([app, zip]))
}

fn info_plist(version: Version) -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleIdentifier</key>
    <string>dev.datadam.datadam</string>
    <key>CFBundleName</key>
    <string>Datadam</string>
    <key>CFBundleDisplayName</key>
    <string>Datadam</string>
    <key>CFBundleExecutable</key>
    <string>datadam</string>
    <key>CFBundleIconFile</key>
    <string>datadam</string>
    <key>CFBundlePackageType</key>
    <string>APPL</string>
    <key>CFBundleShortVersionString</key>
    <string>{version}</string>
    <key>CFBundleVersion</key>
    <string>{version}</string>
    <key>LSMinimumSystemVersion</key>
    <string>13.0</string>
    <key>NSHighResolutionCapable</key>
    <true/>
    <key>NSLocalNetworkUsageDescription</key>
    <string>Datadam connects to database servers on your network.</string>
</dict>
</plist>
"#
    )
}

fn read(path: &Path) -> Result<Vec<u8>> {
    std::fs::read(path).with_context(|| format!("Reading {} failed", path.display()))
}

/// Writes a file, and makes the folder it is in.
fn write(path: &Path, bytes: &[u8]) -> Result<()> {
    let dir = path.parent().unwrap_or(Path::new("."));
    std::fs::create_dir_all(dir)
        .and_then(|()| std::fs::write(path, bytes))
        .with_context(|| format!("Writing {} failed", path.display()))
}

#[cfg(unix)]
fn set_mode(path: &Path, mode: u32) -> Result<()> {
    use std::os::unix::fs::PermissionsExt as _;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode))
        .with_context(|| format!("Setting who may use {} failed", path.display()))
}

#[cfg(not(unix))]
fn set_mode(_path: &Path, _mode: u32) -> Result<()> {
    bail!("A Datadam.app can only be made on macOS")
}

/// Runs a system tool, and fails with what it said.
fn run(command: &mut Command) -> Result<()> {
    let program = command.get_program().to_string_lossy().into_owned();
    let output = command
        .output()
        .with_context(|| format!("Starting {program} failed; is this macOS?"))?;
    ensure!(
        output.status.success(),
        "{program} failed ({}): {}",
        output.status,
        String::from_utf8_lossy(&output.stderr).trim()
    );
    Ok(())
}
